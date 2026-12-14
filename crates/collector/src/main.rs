//! Orkestrering: hent alle kilder parallelt, dedup mot cache, send nye
//! artikler til Claude, skriv data/latest.json. Ved feil i én kilde brukes
//! forrige kjørings data for den delen — én død feed svarter aldri skjermen.

mod dedup;
mod llm;

use anyhow::Result;
use futures::future::join_all;
use schema::{DashboardData, NewsEntry, SurfSpot};
use sources::{article, calendar, currency, eventbrite, events, linear, loadshedding, marine, rss::RssSource, ticketmaster, weather, whatson, RawItem, Source};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;
use tracing::{info, warn};

const FEEDS: &[(&str, &str)] = &[
    // EWN droppet RSS ved siste redesign — derfor ikke med (verifisert 2026-08)
    ("groundup", "https://www.groundup.org.za/sitenews/rss/"),
    ("dailymaverick", "https://www.dailymaverick.co.za/dmrss/"),
    // rss.iol.io ga 410 Gone fra 2026-10-13 — nå 301 til iol.co.za
    ("iol", "https://iol.co.za/rss/iol/news/south-africa/western-cape/"),
];

const MAX_NEWS: usize = 20;
// Mindre batcher enn før — full artikkeltekst gjør hvert kall større
const LLM_BATCH: usize = 6;

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let client = reqwest::Client::builder()
        // MET Norway krever identifiserende UA med kontaktpunkt
        .user_agent("Mozilla/5.0 (compatible; capegent/0.3; +https://github.com/larsemtu/capegent)")
        .timeout(Duration::from_secs(30))
        .build()?;

    let out_path = Path::new("data/latest.json");
    let previous: DashboardData = std::fs::read_to_string(out_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let cache = dedup::Cache::open(Path::new(".cache/dedup.redb"))?;

    let (weather_res, surf, loadshedding_res, calendar_res, events_res, eb_res, tm_res, todos_res, currency_res, whatson_res, raw_news) = tokio::join!(
        weather::fetch(&client),
        fetch_surf(&client, &previous.surf),
        loadshedding::fetch(&client, previous.load_shedding.as_ref().is_some_and(|ls| ls.stage > 0)),
        calendar::fetch(&client),
        events::fetch(&client),
        eventbrite::fetch(&client),
        ticketmaster::fetch(&client),
        linear::fetch(&client),
        currency::fetch(&client),
        whatson::fetch_text(&client),
        fetch_news(&client),
    );

    let news = process_news(&client, &cache, raw_news).await;
    let surf = attach_surf_analysis(&client, &cache, surf, &previous).await;
    let concerts = extract_concerts_cached(&client, &cache, whatson_res, &previous).await;

    let curated_events = {
        let mut all = match events_res {
            Ok(events) => events,
            Err(e) => {
                warn!("events feilet: {e:#}");
                vec![]
            }
        };
        match eb_res {
            Ok(mut eb) => all.append(&mut eb),
            Err(e) => warn!("eventbrite feilet: {e:#}"),
        }
        match tm_res {
            Ok(mut tm) => all.append(&mut tm),
            Err(e) => warn!("ticketmaster feilet: {e:#}"),
        }
        if all.is_empty() {
            // Alle kilder nede: vis forrige liste, men uten passerte events
            // (ellers henger gamle events igjen i ukevis — skjedde høsten 2026)
            let cutoff = chrono::Utc::now() - chrono::Duration::hours(12);
            previous
                .events
                .iter()
                .filter(|e| {
                    chrono::DateTime::parse_from_rfc3339(&e.start)
                        .is_ok_and(|dt| dt.with_timezone(&chrono::Utc) >= cutoff)
                })
                .cloned()
                .collect()
        } else {
            all.sort_by(|a, b| a.start.cmp(&b.start));
            all.dedup_by(|a, b| a.url == b.url);
            curate_events(&client, &cache, all, &previous).await
        }
    };

    let surf_summary = if surf.iter().any(|s| s.analysis.is_some()) {
        cache.get_meta("surf_summary").or(previous.surf_summary.clone())
    } else {
        None
    };

    let data = DashboardData {
        generated_at: chrono::Utc::now().to_rfc3339(),
        weather: match weather_res {
            Ok(w) => Some(w),
            Err(e) => {
                warn!("vær feilet, bruker forrige: {e:#}");
                previous.weather
            }
        },
        surf: if surf.is_empty() { previous.surf } else { surf },
        news: if news.is_empty() { previous.news } else { news },
        load_shedding: match loadshedding_res {
            Ok(ls) => ls.or(previous.load_shedding),
            Err(e) => {
                warn!("load shedding feilet, bruker forrige: {e:#}");
                previous.load_shedding
            }
        },
        calendar: match calendar_res {
            Ok(events) => events,
            Err(e) => {
                warn!("kalender feilet, bruker forrige: {e:#}");
                previous.calendar
            }
        },
        events: curated_events,
        todos: match todos_res {
            Ok(todos) => todos,
            Err(e) => {
                warn!("linear feilet, bruker forrige: {e:#}");
                previous.todos
            }
        },
        // Oppsummeringen hører til samme varsel som per-spot-analysene: er de
        // borte (analysen feilet på nytt varsel), er oppsummeringen også
        // utdatert — ellers sto «Tuesday 14 Oct» på tavlen i ukevis
        surf_summary,
        concerts,
        currency: match currency_res {
            Ok(c) => Some(c),
            Err(e) => {
                warn!("valutakurs feilet, bruker forrige: {e:#}");
                previous.currency.clone()
            }
        },
    };

    std::fs::create_dir_all("data")?;
    let mut json = serde_json::to_string_pretty(&data)?;
    json.push('\n');
    std::fs::write(out_path, json)?;
    info!(
        news = data.news.len(),
        surf = data.surf.len(),
        "skrev data/latest.json"
    );
    Ok(())
}

async fn fetch_surf(client: &reqwest::Client, previous: &[SurfSpot]) -> Vec<SurfSpot> {
    let results = join_all(
        marine::SPOTS
            .iter()
            .map(|spot| marine::fetch_spot(client, spot)),
    )
    .await;
    // Open-Meteo-timene er lokal SA-tid uten offset (UTC+2, ingen sommertid)
    let now_local = (chrono::Utc::now() + chrono::Duration::hours(2))
        .format("%Y-%m-%dT%H:00")
        .to_string();
    marine::SPOTS
        .iter()
        .zip(results)
        .filter_map(|(def, res)| match res {
            Ok(spot) => Some(spot),
            Err(e) => {
                warn!("surf-spot feilet, prøver forrige varsel: {e:#}");
                reuse_previous_spot(previous, def.name, &now_local)
            }
        })
        .collect()
}

/// Gjenbruk forrige kjørings 48t-varsel for en spot som feilet, så den ikke
/// forsvinner fra tavlen. Passerte timer kuttes og «nå»-verdiene hentes fra
/// inneværende time, så ingenting utdatert vises som nåtid.
fn reuse_previous_spot(previous: &[SurfSpot], name: &str, now_local: &str) -> Option<SurfSpot> {
    let mut spot = previous.iter().find(|p| p.name == name)?.clone();
    spot.hourly.retain(|h| h.time.as_str() >= now_local);
    let now = spot.hourly.first()?.clone();
    spot.swell_height_m = now.swell_height_m;
    spot.swell_period_s = now.swell_period_s;
    spot.swell_direction_deg = now.swell_direction_deg;
    spot.wind_ms = now.wind_ms;
    spot.wind_direction_deg = now.wind_direction_deg;
    spot.rating = now.rating;
    // attach_surf_analysis gjenoppretter analysen ved uendret varsel-hash;
    // feiler en ny analyse, skal ikke gammel tekst henge igjen
    spot.analysis = None;
    Some(spot)
}

/// AI-tolkning av surfforholdene, cachet på innholds-hash så Claude bare
/// kalles når varselet faktisk har endret seg (~4-8 ganger i døgnet).
async fn attach_surf_analysis(
    client: &reqwest::Client,
    cache: &dedup::Cache,
    mut spots: Vec<SurfSpot>,
    previous: &DashboardData,
) -> Vec<SurfSpot> {
    if spots.is_empty() {
        return spots;
    }
    let mut fingerprint = String::from("en-v1;");
    for s in &spots {
        for h in s.hourly.iter().step_by(3) {
            fingerprint.push_str(&format!(
                "{}|{:.1}|{:.0}|{:.0}|{:.0};",
                h.time, h.swell_height_m, h.swell_period_s, h.wind_ms, h.wind_direction_deg
            ));
        }
    }
    let hash = blake3::hash(fingerprint.as_bytes()).to_hex().to_string();

    if cache.get_meta("surf_hash").as_deref() == Some(hash.as_str()) {
        // Uendret varsel — gjenbruk forrige analyse fra latest.json
        for spot in &mut spots {
            spot.analysis = previous
                .surf
                .iter()
                .find(|p| p.name == spot.name)
                .and_then(|p| p.analysis.clone());
        }
        return spots;
    }

    let Some(api_key) = sources::env_nonempty("ANTHROPIC_API_KEY") else {
        return spots;
    };
    match llm::analyze_surf(client, &api_key, &spots).await {
        Ok(batch) => {
            for spot in &mut spots {
                spot.analysis = batch
                    .spots
                    .iter()
                    .find(|a| a.name == spot.name)
                    .map(|a| a.analysis.clone());
            }
            let _ = cache.put_meta("surf_hash", &hash);
            let _ = cache.put_meta("surf_summary", &batch.summary);
            info!("ny surf-analyse generert");
        }
        Err(e) => warn!("surf-analyse feilet: {e:#}"),
    }
    spots
}

/// Stemmer fra tavlen (👍/👎) — lagret i KV av vote-funksjonen.
async fn fetch_votes(client: &reqwest::Client) -> Vec<(String, String)> {
    let (Some(token), Some(account), Some(ns)) = (
        sources::env_nonempty("CLOUDFLARE_API_TOKEN"),
        sources::env_nonempty("CLOUDFLARE_ACCOUNT_ID"),
        sources::env_nonempty("CLOUDFLARE_KV_NAMESPACE_ID"),
    ) else {
        return vec![];
    };
    let url = format!(
        "https://api.cloudflare.com/client/v4/accounts/{account}/storage/kv/namespaces/{ns}/values/votes.json"
    );
    let Ok(resp) = client.get(&url).bearer_auth(token).send().await else {
        return vec![];
    };
    let Ok(votes) = resp.json::<Vec<serde_json::Value>>().await else {
        return vec![];
    };
    votes
        .into_iter()
        .filter_map(|v| {
            Some((
                v["title"].as_str()?.to_string(),
                v["vote"].as_str()?.to_string(),
            ))
        })
        .collect()
}

/// AI-kuratering av events mot interesseprofilen, hash-cachet på url-settet.
async fn curate_events(
    client: &reqwest::Client,
    cache: &dedup::Cache,
    mut events: Vec<schema::EventItem>,
    previous: &DashboardData,
) -> Vec<schema::EventItem> {
    let votes = fetch_votes(client).await;
    let mut urls: Vec<&str> = events.iter().map(|e| e.url.as_str()).collect();
    urls.sort();
    let vote_sig: String = votes.iter().map(|(t, v)| format!("{t}={v};")).collect();
    let hash = blake3::hash(format!("curation-v5;{};votes:{}", urls.join(";"), vote_sig).as_bytes())
        .to_hex()
        .to_string();

    if cache.get_meta("events_hash").as_deref() == Some(hash.as_str()) {
        for e in &mut events {
            if let Some(prev) = previous.events.iter().find(|p| p.url == e.url) {
                e.relevance = prev.relevance;
                e.why = prev.why.clone();
            }
        }
        return events;
    }
    let Some(api_key) = sources::env_nonempty("ANTHROPIC_API_KEY") else {
        return events;
    };
    match llm::curate_events(client, &api_key, &events, &votes).await {
        Ok(batch) => {
            for e in &mut events {
                if let Some(c) = batch.items.iter().find(|c| c.url == e.url) {
                    e.relevance = Some(c.relevance.clamp(1, 5));
                    e.why = (!c.why.trim().is_empty()).then(|| c.why.clone());
                }
            }
            let _ = cache.put_meta("events_hash", &hash);
            info!("ny event-kuratering generert");
        }
        Err(e) => warn!("event-kuratering feilet: {e:#}"),
    }
    events
}

/// Konserter fra whatsonincapetown: LLM-strukturering, hash-cachet på
/// sideinnholdet (siden oppdateres ~ukentlig). Ekstrahert JSON lagres i
/// meta-cachen så uendret side aldri koster et Claude-kall.
async fn extract_concerts_cached(
    client: &reqwest::Client,
    cache: &dedup::Cache,
    whatson_res: anyhow::Result<String>,
    previous: &DashboardData,
) -> Vec<schema::Concert> {
    let text = match whatson_res {
        Ok(t) if t.len() > 500 => t,
        Ok(_) => {
            warn!("whatson-tekst for kort, bruker forrige konsertliste");
            return previous.concerts.clone();
        }
        Err(e) => {
            warn!("whatson feilet, bruker forrige konsertliste: {e:#}");
            return previous.concerts.clone();
        }
    };
    let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
    if cache.get_meta("concerts_hash").as_deref() == Some(hash.as_str()) {
        if let Some(json) = cache.get_meta("concerts_json") {
            if let Ok(concerts) = serde_json::from_str(&json) {
                return concerts;
            }
        }
        return previous.concerts.clone();
    }
    let Some(api_key) = sources::env_nonempty("ANTHROPIC_API_KEY") else {
        return previous.concerts.clone();
    };
    match llm::extract_concerts(client, &api_key, &text).await {
        Ok(batch) => {
            let mut concerts = batch.concerts;
            concerts.sort_by(|a, b| a.start.cmp(&b.start));
            let _ = cache.put_meta("concerts_hash", &hash);
            if let Ok(json) = serde_json::to_string(&concerts) {
                let _ = cache.put_meta("concerts_json", &json);
            }
            info!(antall = concerts.len(), "ny konsertliste ekstrahert");
            concerts
        }
        Err(e) => {
            warn!("konsert-ekstraksjon feilet: {e:#}");
            previous.concerts.clone()
        }
    }
}

async fn fetch_news(client: &reqwest::Client) -> Vec<RawItem> {
    let sources: Vec<Box<dyn Source>> = FEEDS
        .iter()
        .map(|(id, url)| Box::new(RssSource::new(id, url)) as Box<dyn Source>)
        .collect();

    let results = join_all(sources.iter().map(|s| s.fetch(client))).await;

    let mut items = vec![];
    for (source, result) in sources.iter().zip(results) {
        match result {
            Ok(mut fetched) => {
                info!(source = source.id(), count = fetched.len(), "hentet feed");
                items.append(&mut fetched);
            }
            Err(e) => warn!(source = source.id(), "feed feilet: {e:#}"),
        }
    }
    items
}

async fn process_news(
    client: &reqwest::Client,
    cache: &dedup::Cache,
    mut raw: Vec<RawItem>,
) -> Vec<NewsEntry> {
    let mut seen = HashSet::new();
    raw.retain(|r| seen.insert(r.url.clone()));
    raw.sort_by(|a, b| b.published.cmp(&a.published));
    raw.truncate(MAX_NEWS + 10);

    let mut entries = vec![];
    let mut fresh = vec![];
    for item in raw {
        match cache.get(&item.url) {
            Some(entry) => entries.push(entry),
            None => fresh.push(item),
        }
    }
    info!(cached = entries.len(), new = fresh.len(), "dedup mot cache");

    // Hent full artikkeltekst for nye saker uten (IOL/GroundUp har bare
    // ingress i feeden). Best effort — ingressen er fallback.
    let article_texts = join_all(fresh.iter().map(|item| async {
        match &item.full_text {
            Some(_) => None,
            None => article::fetch_text(client, &item.url).await.ok(),
        }
    }))
    .await;
    for (item, text) in fresh.iter_mut().zip(article_texts) {
        if let Some(text) = text {
            if text.len() > 300 {
                item.full_text = Some(text);
            }
        }
    }

    let api_key = sources::env_nonempty("ANTHROPIC_API_KEY");
    for chunk in fresh.chunks(LLM_BATCH) {
        match &api_key {
            Some(key) => match llm::summarize(client, key, chunk).await {
                Ok(processed) => {
                    if let Err(e) = cache.put(&processed) {
                        warn!("cache-skriving feilet: {e:#}");
                    }
                    entries.extend(processed);
                }
                Err(e) => {
                    // Fallback vises, men caches ikke — prøves igjen neste kjøring
                    warn!("Claude-kall feilet, viser uoversatt: {e:#}");
                    entries.extend(chunk.iter().map(llm::fallback));
                }
            },
            None => entries.extend(chunk.iter().map(llm::fallback)),
        }
    }

    // Behold de nyeste, vis deretter etter prioritet:
    // krim først, så politikk/infrastruktur, så resten — innen samme
    // kategori-rang teller hastegrad og ferskhet
    entries.sort_by(|a, b| b.published_at.cmp(&a.published_at));
    entries.truncate(MAX_NEWS);
    entries.sort_by(|a, b| {
        a.item
            .category
            .rank()
            .cmp(&b.item.category.rank())
            .then(b.item.urgency.cmp(&a.item.urgency))
            .then(b.published_at.cmp(&a.published_at))
    });
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hour(time: &str, swell: f64, rating: &str) -> serde_json::Value {
        serde_json::json!({
            "time": time, "swell_height_m": swell, "swell_period_s": 10.0,
            "swell_direction_deg": 220.0, "wind_ms": 3.0, "wind_direction_deg": 120.0,
            "rating": rating
        })
    }

    #[test]
    fn feilet_spot_gjenbruker_forrige_varsel_fra_naatid() {
        let prev: SurfSpot = serde_json::from_value(serde_json::json!({
            "name": "Big Bay", "wave_height_m": 9.9, "swell_height_m": 9.9,
            "swell_period_s": 9.9, "swell_direction_deg": 0.0, "wind_ms": 9.9,
            "wind_direction_deg": 0.0, "rating": "poor",
            "hourly": [
                hour("2026-12-14T08:00", 0.5, "poor"),
                hour("2026-12-14T09:00", 1.2, "fair"),
                hour("2026-12-14T10:00", 1.4, "good"),
            ]
        }))
        .unwrap();
        let spot = reuse_previous_spot(&[prev.clone()], "Big Bay", "2026-12-14T09:00").unwrap();
        assert_eq!(spot.hourly.len(), 2, "passerte timer skal kuttes");
        assert_eq!(spot.swell_height_m, 1.2, "nå-verdier fra inneværende time");
        assert_eq!(spot.rating, schema::SurfRating::Fair);
        // Helt utløpt varsel gjenbrukes ikke
        assert!(reuse_previous_spot(&[prev], "Big Bay", "2026-12-15T00:00").is_none());
    }
}
