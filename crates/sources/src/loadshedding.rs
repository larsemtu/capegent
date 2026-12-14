use anyhow::{Context, Result};
use schema::LoadShedding;
use serde::Deserialize;

#[derive(Deserialize)]
struct StatusResp {
    status: Status,
}

#[derive(Deserialize)]
struct Status {
    capetown: AreaStatus,
}

#[derive(Deserialize)]
struct AreaStatus {
    stage: String,
    #[serde(default)]
    stage_updated: Option<String>,
}

/// EskomSePush-status for Cape Town (API 3.1 — v2.0 ble pensjonert høsten 2026;
/// samme responsform, kvote leses fra x-ratelimit-*-headere). Returnerer Ok(None) uten token,
/// slik at lokal kjøring fungerer uten oppsett.
/// Kalles på hver kjøring: med innsamling to ganger i døgnet (des 2026) er
/// det 2 av 50 gratis kall. (Tidligere klokkeslett-gating ved */30-cron
/// ville nesten aldri truffet med to kjøringer.) Ok(None) = gjenbruk forrige.
pub async fn fetch(client: &reqwest::Client) -> Result<Option<LoadShedding>> {
    let Some(token) = crate::env_nonempty("SEPUSH_TOKEN") else {
        return Ok(None);
    };
    let resp: StatusResp = client
        .get("https://developer.sepush.co.za/business/3.1/status")
        .header("token", token)
        .send()
        .await
        .context("GET sepush status")?
        .error_for_status()?
        .json()
        .await
        .context("parse sepush status")?;

    let stage: i32 = resp.status.capetown.stage.parse().unwrap_or(0);
    let note = match resp.status.capetown.stage_updated {
        Some(ts) => format!("last change {}", &ts[..10.min(ts.len())]),
        None => String::new(),
    };
    Ok(Some(LoadShedding { stage, note }))
}
