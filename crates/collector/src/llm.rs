//! LLM-steget: rå data inn, strukturert JSON ut. Leverandøruavhengig — hver
//! oppgave beskrives én gang (prompt + JSON Schema generert fra Rust-typene)
//! og kjøres mot leverandørene i prioritert rekkefølge (`LLM_PROVIDERS`,
//! f.eks. "openai,anthropic"). Feiler én (tom kreditt, 429, ugyldig svar),
//! prøves neste. Uten nøkler finnes en fallback som viser originaltekst.

use anyhow::{bail, Context, Result};
use schema::{Category, NewsBatch, NewsEntry, NewsItem};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use sources::{env_nonempty, truncate_chars, RawItem};
use std::time::Duration;
use tracing::{info, warn};

const ANTHROPIC_MODEL: &str = "claude-haiku-4-5-20251001";
/// OpenAIs anbefalte lille modell for volumoppgaver (des 2026):
/// $0.10 inn / $0.50 ut per 1M tokens. Overstyres med OPENAI_MODEL.
const OPENAI_DEFAULT_MODEL: &str = "gpt-6-luna";
/// gpt-6-luna støtter none/low/medium/high/xhigh/max — low holder for
/// oppsummering/klassifisering og sparer resonneringstokens.
const OPENAI_DEFAULT_EFFORT: &str = "low";

enum Provider {
    Anthropic { key: String },
    OpenAi { key: String, model: String, effort: String },
}

impl Provider {
    fn name(&self) -> &'static str {
        match self {
            Provider::Anthropic { .. } => "anthropic",
            Provider::OpenAi { .. } => "openai",
        }
    }
}

/// Én strukturert LLM-oppgave, uavhengig av leverandør.
struct Task<'a> {
    /// Tool-navn (Anthropic) / schema-navn (OpenAI): [a-zA-Z0-9_]
    name: &'a str,
    description: &'a str,
    system: Option<&'a str>,
    prompt: String,
    schema: Value,
    max_tokens: u32,
    timeout: Duration,
}

pub struct Llm {
    providers: Vec<Provider>,
}

impl Llm {
    /// Leverandører i rekkefølgen fra LLM_PROVIDERS (standard
    /// "openai,anthropic"). De uten API-nøkkel hoppes over; ingen nøkler
    /// i det hele tatt gir None (= vis originaltekst).
    pub fn from_env() -> Option<Self> {
        let order = env_nonempty("LLM_PROVIDERS").unwrap_or_else(|| "openai,anthropic".into());
        let mut providers = vec![];
        for name in order.split(',').map(|s| s.trim().to_lowercase()) {
            match name.as_str() {
                "anthropic" | "claude" => {
                    if let Some(key) = env_nonempty("ANTHROPIC_API_KEY") {
                        providers.push(Provider::Anthropic { key });
                    }
                }
                "openai" | "gpt" => {
                    if let Some(key) = env_nonempty("OPENAI_API_KEY") {
                        providers.push(Provider::OpenAi {
                            key,
                            model: env_nonempty("OPENAI_MODEL").unwrap_or_else(|| OPENAI_DEFAULT_MODEL.into()),
                            effort: env_nonempty("OPENAI_REASONING_EFFORT")
                                .unwrap_or_else(|| OPENAI_DEFAULT_EFFORT.into()),
                        });
                    }
                }
                "" => {}
                other => warn!("ukjent leverandør i LLM_PROVIDERS: {other}"),
            }
        }
        if providers.is_empty() {
            warn!("ingen LLM-nøkkel satt — viser originaltekst uten AI");
            return None;
        }
        let names: Vec<_> = providers.iter().map(Provider::name).collect();
        info!(providers = %names.join(","), "LLM-leverandører i prioritert rekkefølge");
        Some(Self { providers })
    }

    /// Kjør oppgaven mot leverandørene i rekkefølge. Parse-feil teller som
    /// feil, så et ubrukelig svar også faller videre til neste leverandør.
    async fn run<T: DeserializeOwned>(&self, client: &reqwest::Client, task: &Task<'_>) -> Result<T> {
        let mut errors = vec![];
        for (i, provider) in self.providers.iter().enumerate() {
            let result = match provider {
                Provider::Anthropic { key } => call_anthropic(client, key, task).await,
                Provider::OpenAi { key, model, effort } => {
                    call_openai(client, key, model, effort, task).await
                }
            }
            .and_then(|value| serde_json::from_value::<T>(value).with_context(|| format!("parse {}", task.name)));
            match result {
                Ok(parsed) => return Ok(parsed),
                Err(e) => {
                    if let Some(next) = self.providers.get(i + 1) {
                        warn!(task = task.name, "{} feilet, prøver {}: {e:#}", provider.name(), next.name());
                    }
                    errors.push(format!("{}: {e:#}", provider.name()));
                }
            }
        }
        bail!("{}", errors.join(" | "))
    }
}

fn schema_for<T: schemars::JsonSchema>() -> Result<Value> {
    let settings = schemars::gen::SchemaSettings::draft07().with(|s| {
        s.inline_subschemas = true;
    });
    Ok(serde_json::to_value(settings.into_generator().into_root_schema_for::<T>())?)
}

/// Kort feilmelding fra et API-feilsvar (hele JSON-en hvis formen er ukjent).
fn api_error(value: &Value) -> String {
    value["error"]["message"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string())
}

async fn call_anthropic(client: &reqwest::Client, key: &str, task: &Task<'_>) -> Result<Value> {
    let mut body = json!({
        "model": ANTHROPIC_MODEL,
        "max_tokens": task.max_tokens,
        "messages": [{"role": "user", "content": task.prompt}],
        "tools": [{
            "name": task.name,
            "description": task.description,
            "input_schema": task.schema,
        }],
        "tool_choice": {"type": "tool", "name": task.name},
    });
    if let Some(system) = task.system {
        body["system"] = json!(system);
    }
    let resp = client
        .post("https://api.anthropic.com/v1/messages")
        .timeout(task.timeout)
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .context("POST til Anthropic")?;
    let status = resp.status();
    let value: Value = resp.json().await.context("les Anthropic-svar")?;
    if !status.is_success() {
        bail!("Anthropic ga {status}: {}", api_error(&value));
    }
    value["content"]
        .as_array()
        .and_then(|blocks| blocks.iter().find(|b| b["type"] == "tool_use"))
        .map(|b| b["input"].clone())
        .context("ingen tool_use-blokk i Anthropic-svaret")
}

async fn call_openai(
    client: &reqwest::Client,
    key: &str,
    model: &str,
    effort: &str,
    task: &Task<'_>,
) -> Result<Value> {
    let mut input = vec![];
    if let Some(system) = task.system {
        input.push(json!({"role": "system", "content": system}));
    }
    input.push(json!({"role": "user", "content": task.prompt}));
    let body = json!({
        "model": model,
        "input": input,
        "reasoning": {"effort": effort},
        // Taket inkluderer resonneringstokens — romslig, det faktureres
        // bare for det som brukes
        "max_output_tokens": task.max_tokens * 2,
        "text": {"format": {
            "type": "json_schema",
            "name": task.name,
            "description": task.description,
            "schema": openai_strict_schema(task.schema.clone()),
            "strict": true,
        }},
    });
    let resp = client
        .post("https://api.openai.com/v1/responses")
        .timeout(task.timeout)
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .context("POST til OpenAI")?;
    let status = resp.status();
    let value: Value = resp.json().await.context("les OpenAI-svar")?;
    if !status.is_success() {
        bail!("OpenAI ga {status}: {}", api_error(&value));
    }
    parse_openai_output(&value)
}

/// Responses API: JSON-teksten ligger i output[].content[] med type
/// output_text. Ufullstendig svar (tokentak) og avslag er feil.
fn parse_openai_output(value: &Value) -> Result<Value> {
    if value["status"] == "incomplete" {
        bail!("OpenAI-svaret er ufullstendig: {}", value["incomplete_details"]);
    }
    let mut text = String::new();
    let messages = value["output"].as_array().into_iter().flatten().filter(|i| i["type"] == "message");
    for item in messages {
        for content in item["content"].as_array().into_iter().flatten() {
            match content["type"].as_str() {
                Some("refusal") => bail!("OpenAI avslo: {}", content["refusal"]),
                Some("output_text") => text.push_str(content["text"].as_str().unwrap_or_default()),
                _ => {}
            }
        }
    }
    if text.is_empty() {
        bail!("ingen output_text i OpenAI-svaret");
    }
    serde_json::from_str(&text).context("OpenAI-output er ikke gyldig JSON")
}

/// OpenAI strict mode krever at hvert objekt har additionalProperties:
/// false og ALLE felter i required, og avviser `format` (schemars skriver
/// f.eks. "uint8") og `default`. Metadata-nøkler fjernes bare på
/// schema-nivå — aldri inne i `properties`, der de er feltnavn (Concert.title).
fn openai_strict_schema(mut schema: Value) -> Value {
    fn walk(schema: &mut Value) {
        let Value::Object(map) = schema else { return };
        for key in ["$schema", "title", "format", "default"] {
            map.remove(key);
        }
        let required = match map.get_mut("properties") {
            Some(Value::Object(props)) => {
                props.values_mut().for_each(walk);
                Some(props.keys().cloned().map(Value::String).collect::<Vec<_>>())
            }
            _ => None,
        };
        if let Some(required) = required {
            map.insert("required".into(), Value::Array(required));
            map.insert("additionalProperties".into(), Value::Bool(false));
        }
        match map.get_mut("items") {
            Some(Value::Array(items)) => items.iter_mut().for_each(walk),
            Some(items) => walk(items),
            None => {}
        }
        // oneOf er ikke dokumentert som støttet i strict mode, anyOf er det —
        // og for disjunkte varianter (som enum-splitter) er de ekvivalente
        if let Some(variants) = map.remove("oneOf") {
            map.insert("anyOf".into(), variants);
        }
        if let Some(Value::Array(variants)) = map.get_mut("anyOf") {
            variants.iter_mut().for_each(walk);
        }
        for key in ["definitions", "$defs"] {
            if let Some(Value::Object(defs)) = map.get_mut(key) {
                defs.values_mut().for_each(walk);
            }
        }
    }
    walk(&mut schema);
    schema
}

const SYSTEM: &str = "You write news summaries for a wall dashboard used by \
two Norwegian MBA students in Green Point, Cape Town. Write in clear, concise \
English. Urgency 5 = acute danger/major Cape Town incident, 1 = trivia. \
Western Cape and Cape Town stories matter more than national ones.";

pub async fn summarize(client: &reqwest::Client, llm: &Llm, batch: &[RawItem]) -> Result<Vec<NewsEntry>> {
    let mut prompt = String::from(
        "Summarize and classify each story below, in English. Keep source_url \
         exactly as given. One output item per input story. summary: max 2 \
         sentences for the overview. detail: a rich 4-8 sentence summary based \
         on the full article text where available — include concrete facts: \
         who, what, where, numbers, quotes.\n",
    );
    for (i, item) in batch.iter().enumerate() {
        prompt.push_str(&format!(
            "\n## Sak {} (kilde: {})\nTittel: {}\nIngress: {}\n",
            i + 1,
            item.source,
            item.title,
            item.summary,
        ));
        if let Some(text) = &item.full_text {
            prompt.push_str(&format!("Artikkeltekst: {text}\n"));
        }
        prompt.push_str(&format!("source_url: {}\n", item.url));
    }

    let task = Task {
        name: "emit_news",
        description: "Lever de ferdige nyhetssammendragene",
        system: Some(SYSTEM),
        prompt,
        schema: schema_for::<NewsBatch>()?,
        max_tokens: 8000,
        // Batcher med full artikkeltekst tar godt over den globale
        // 30s-timeouten som er ment for feed-/API-henting
        timeout: Duration::from_secs(180),
    };
    let parsed: NewsBatch = llm.run(client, &task).await?;

    // Koble source/published tilbake fra råvarene via URL
    Ok(parsed
        .items
        .into_iter()
        .filter_map(|item| {
            let raw = batch.iter().find(|r| r.url == item.source_url)?;
            Some(NewsEntry {
                item,
                source: raw.source.clone(),
                published_at: raw.published,
            })
        })
        .collect())
}

const SURF_SYSTEM: &str = "Du er surfguide for to nybegynnere/lett øvede i \
Cape Town. Vurder forholdene per spot for de neste 48 timene. Viktigst: \
vindretning mot spotens offshore-retning — pålandsvind og strøm som presser \
mot land gjør det nesten umulig å padle ut, spesielt på Muizenberg \
(nybegynnerspot, offshore = NV). Big Bay: offshore ≈ ØSØ. Llandudno: \
offshore ≈ Ø, krevende spot for øvede. Cape Doctor (frisk SØ) ødelegger \
Muizenberg men gir offshore på Big Bay. Pek på konkrete tidsvinduer \
(dag + klokkeslett), svellstørrelse/periode og padleforhold. Vanntemp \
betyr våtdrakttykkelse. Vær konkret og ærlig — si «skip it» når det er dårlig. SVAR PÅ ENGELSK. Ren tekst uten markdown.";

/// Tolkning av surfforholdene. Kalles kun når varselet har endret seg
/// (hash-cache i redb) — open-meteo oppdaterer modellen ca. hver 6. time.
pub async fn analyze_surf(
    client: &reqwest::Client,
    llm: &Llm,
    spots: &[schema::SurfSpot],
) -> Result<schema::SurfAnalysisBatch> {
    let mut prompt = String::from(
        "Varsel per spot (hver 3. time). Format: tid | svell m @ s fra retning | \
         vind m/s fra retning | tidevann m | strøm km/t fra retning\n",
    );
    for spot in spots {
        prompt.push_str(&format!(
            "\n## {} (vanntemp {})\n",
            spot.name,
            spot.water_temp_c
                .map(|t| format!("{t:.0}°C"))
                .unwrap_or_else(|| "ukjent".into())
        ));
        for h in spot.hourly.iter().step_by(3) {
            prompt.push_str(&format!(
                "{} | {:.1}m @ {:.0}s fra {:.0}° | {:.0} m/s fra {:.0}° | {} | {}\n",
                h.time,
                h.swell_height_m,
                h.swell_period_s,
                h.swell_direction_deg,
                h.wind_ms,
                h.wind_direction_deg,
                h.tide_m.map(|t| format!("{t:+.1}m")).unwrap_or_else(|| "-".into()),
                match (h.current_kmh, h.current_direction_deg) {
                    (Some(v), Some(d)) => format!("{v:.1} fra {d:.0}°"),
                    _ => "-".into(),
                },
            ));
        }
    }
    prompt.push_str("\nGive summary (2-3 sentences: best spot/window ahead) and analysis per spot. Write in English.");

    let task = Task {
        name: "emit_surf_analysis",
        description: "Lever surfvurderingen",
        system: Some(SURF_SYSTEM),
        prompt,
        schema: schema_for::<schema::SurfAnalysisBatch>()?,
        max_tokens: 2000,
        timeout: Duration::from_secs(120),
    };
    llm.run(client, &task).await
}

/// Interesseprofilen kurateringen vurderer mot. Rediger fritt.
const EVENT_PROFILE: &str = "To norske menn, 29 år, MBA-studenter i Green Point, \
Cape Town, med bredt spekter: uteliv og fester (First Thursdays var et høydepunkt), \
DJ-opplevelser og klubbkvelder — spesielt amapiano, afrobeats og afro-house \
(Black Coffee, Burna Boy, Fireboy DML, Tyla og lignende er ekstremt aktuelt). \
Konserter og musikkfestivaler generelt. Sport: rugby er kritisk (Springboks/All \
Blacks = relevans 5), løping/run clubs, surfing. Mat- og nattmarkeder, \
matopplevelser. Kunstutstillinger og kultur. Både små lettbeinte ting og store \
hovedeventer teller — det viktige er at det gir liv og røre eller en ekte \
opplevelse. EKSTRA VIKTIG: events der man møter og blir kjent med unge folk \
(20-30) — lokale, expats og tilreisende. De vil sosialisere seg og bygge \
nettverk i byen, så sosiale settinger med mingling (uteliv, fester, run clubs, \
sosiale markeder, quiz/spillkvelder med ung profil) skal vektes opp. OGSÅ \
RELEVANT: teknologi og business — begge jobber med IT/AI/utvikling og studerer \
MBA, så tech-konferanser, AI/utvikler-meetups, startup- og entreprenørevents \
og seriøse businessarrangementer er midt i blinken (og nyttige nettverksarenaer). IKKE aktuelt: barnearrangementer, religiøse møter, bedriftsseminarer, \
pensjonistarrangementer.";

/// Scorer hvert event mot profilen. Kalles kun når event-listen endrer seg
/// (hash-cache i redb).
pub async fn curate_events(
    client: &reqwest::Client,
    llm: &Llm,
    events: &[schema::EventItem],
    votes: &[(String, String)],
) -> Result<schema::EventCurationBatch> {
    let mut prompt = format!(
        "Interesseprofil:\n{EVENT_PROFILE}\n\nVurder relevansen (1-5) for hvert \
         event under. Sikt på 10-14 events med 4-5 når utvalget gir grunnlag for \
         det — 5 er «dit MÅ vi», 4 er «klart aktuelt». Er flere events nesten \
         like (samme festival/serie), gi kun det beste av dem 4+, resten 3. \
         why: kun for relevans 4-5, én kort setning PÅ ENGELSK om hvorfor dette \
         treffer (tom streng ellers). Ett output-item per event, url uendret.\n\n"
    );
    if !votes.is_empty() {
        prompt.push_str(
            "VIKTIGST — lær av deres faktiske stemmer på tidligere events \
             (👍 = mer av dette, 👎 = mindre av dette). Vekt likende events \
             deretter:\n",
        );
        for (title, vote) in votes.iter().rev().take(60) {
            prompt.push_str(&format!(
                "{} {}\n",
                if vote == "up" { "👍" } else { "👎" },
                title
            ));
        }
        prompt.push('\n');
    }
    for e in events {
        prompt.push_str(&format!("- {} | {} | {}\n  url: {}\n", e.title, e.start, e.venue, e.url));
    }

    let task = Task {
        name: "emit_curation",
        description: "Lever event-vurderingen",
        system: None,
        prompt,
        schema: schema_for::<schema::EventCurationBatch>()?,
        max_tokens: 4000,
        timeout: Duration::from_secs(120),
    };
    llm.run(client, &task).await
}

/// Strukturerer whatsonincapetown-artikkelen til konsertliste. Kalles kun
/// når sideinnholdet endrer seg (ukentlig oppdatert side, hash-cache).
pub async fn extract_concerts(
    client: &reqwest::Client,
    llm: &Llm,
    article_text: &str,
) -> Result<schema::ConcertBatch> {
    let prompt = format!(
        "Under er en redaksjonell artikkel om kommende konserter i Sør-Afrika.          Trekk ut HVER konsert som eget objekt: title (artist/eventnavn), start          som ISO-dato YYYY-MM-DD (artikkelen skriver datoer som «27 August 2026»),          venue, price_from (f.eks. «R495», tom hvis ukjent), ticket_url (fra          «(billett: …)»-markørene der de finnes, ellers tom), city («Cape Town»          eller «Johannesburg» — GrandWest/Kirstenbosch/V&A/Green Point er Cape          Town, FNB Stadium/Nasrec er Johannesburg). Hopp over utsolgte og events          uten konkret dato.

{article_text}"
    );

    let task = Task {
        name: "emit_concerts",
        description: "Lever konsertlisten",
        system: None,
        prompt,
        schema: schema_for::<schema::ConcertBatch>()?,
        max_tokens: 4000,
        timeout: Duration::from_secs(120),
    };
    llm.run(client, &task).await
}

/// Uten LLM (eller ved feilet kall): vis originaltekst.
/// Disse skal IKKE inn i cachen — de skal oppsummeres neste gang det går.
pub fn fallback(raw: &RawItem) -> NewsEntry {
    let mut summary = raw.summary.clone();
    truncate_chars(&mut summary, 200);
    NewsEntry {
        item: NewsItem {
            headline: raw.title.clone(),
            summary,
            detail: raw.full_text.clone().unwrap_or_default(),
            category: Category::Other,
            urgency: 2,
            source_url: raw.url.clone(),
        },
        source: raw.source.clone(),
        published_at: raw.published,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Alle objekter i et strict-schema må ha additionalProperties: false og
    /// required = alle felter, og ingen nøkler OpenAI avviser.
    fn assert_strict(schema: &Value, path: &str) {
        let Value::Object(map) = schema else { return };
        for banned in ["format", "default", "$schema", "oneOf"] {
            assert!(!map.contains_key(banned), "{path}: har `{banned}`");
        }
        if let Some(Value::Object(props)) = map.get("properties") {
            assert_eq!(map["additionalProperties"], Value::Bool(false), "{path}");
            let mut required: Vec<_> = map["required"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            let mut keys: Vec<_> = props.keys().map(String::as_str).collect();
            required.sort();
            keys.sort();
            assert_eq!(required, keys, "{path}: required må dekke alle felter");
            for (k, v) in props {
                assert_strict(v, &format!("{path}.{k}"));
            }
        }
        if let Some(items) = map.get("items") {
            assert_strict(items, &format!("{path}[]"));
        }
        for variant in map.get("anyOf").and_then(Value::as_array).into_iter().flatten() {
            assert_strict(variant, &format!("{path}|"));
        }
    }

    #[test]
    fn alle_oppgaveskjemaer_er_openai_strict() {
        for (name, schema) in [
            ("news", schema_for::<NewsBatch>().unwrap()),
            ("surf", schema_for::<schema::SurfAnalysisBatch>().unwrap()),
            ("events", schema_for::<schema::EventCurationBatch>().unwrap()),
            ("concerts", schema_for::<schema::ConcertBatch>().unwrap()),
        ] {
            assert_strict(&openai_strict_schema(schema), name);
        }
    }

    #[test]
    fn concert_title_overlever_metadatarensing() {
        // `title` er både schema-metadata og et felt i Concert — feltet skal bli
        let strict = openai_strict_schema(schema_for::<schema::ConcertBatch>().unwrap());
        let props = &strict["properties"]["concerts"]["items"]["properties"];
        assert!(props.get("title").is_some(), "Concert.title forsvant: {strict}");
        assert!(strict.get("title").is_none(), "rot-title skal fjernes");
    }

    #[test]
    fn openai_svar_parses_og_feil_avvises() {
        let ok = json!({
            "status": "completed",
            "output": [
                {"type": "reasoning", "summary": []},
                {"type": "message", "content": [
                    {"type": "output_text", "text": "{\"summary\":\"Go Big Bay\",\"spots\":[]}"}
                ]}
            ]
        });
        let parsed: schema::SurfAnalysisBatch = serde_json::from_value(parse_openai_output(&ok).unwrap()).unwrap();
        assert_eq!(parsed.summary, "Go Big Bay");

        let refusal = json!({"status": "completed", "output": [
            {"type": "message", "content": [{"type": "refusal", "refusal": "nei"}]}
        ]});
        assert!(parse_openai_output(&refusal).is_err());

        let incomplete = json!({"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}, "output": []});
        assert!(parse_openai_output(&incomplete).is_err());
    }
}
