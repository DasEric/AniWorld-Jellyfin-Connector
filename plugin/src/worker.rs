//! Hands ready requests to the Downloader and follows its queue, independent of any open page.

use crate::client::Downloader;
use crate::config::{self, Config};
use crate::error::{R, err};
use crate::library::Library;
use crate::plan::{self, Item};
use crate::store::{self, Request};
use crate::util::{read_int, read_str};
use crate::{ownership, sources};
use fliks_plugin_sdk::rt;
use serde::Serialize;
use serde_json::{Value, json};

/// Takes every due request, one after another, until none is left or the budget runs low.
pub fn process_due(budget: &rt::Budget) -> R<()> {
    let config = config::load();
    if config.maintenance {
        return Ok(());
    }
    let mut done = std::collections::HashSet::new();
    while budget.remaining() > std::time::Duration::from_secs(60) {
        let Some(id) = store::due(5)?.into_iter().find(|id| !done.contains(id)) else { break };
        done.insert(id);
        process(&config, id)?;
    }
    // A request waiting for its retry gets its own wake-up instead of waiting for the next job run.
    if let Some(seconds) = store::next_retry_seconds()? {
        schedule_process(seconds.max(1) as u64 * 1000);
    }
    Ok(())
}

pub fn schedule_process(delay_ms: u64) {
    if let Err(e) = fliks_plugin_sdk::scheduled::schedule("process", delay_ms, &json!({})) {
        warn!("could not schedule request processing: {}", e.message);
    }
}

fn process(config: &Config, id: i64) -> R<()> {
    if !store::claim(id)? {
        return Ok(());
    }
    let Some(request) = store::get(id)? else { return Ok(()) };
    let decided_by = request.decided_by.clone().unwrap_or_else(|| "automatic".into());
    let result = Downloader::new(config).and_then(|dl| rt::block_on(prepare_and_queue(config, &dl, request, &decided_by)));
    if let Err(e) = result {
        warn!("request {id}: {}", e.message);
        store::record_failure(id, &e.message, e.retryable())?;
    }
    Ok(())
}

async fn prepare_and_queue(config: &Config, dl: &Downloader, mut request: Request, decided_by: &str) -> R<()> {
    sources::require(dl, config, &request.source, &request.media_type).await?;
    if !request.preparation_complete {
        let library = Library::parse(&request.library);
        let built = plan::build(dl, &request.series_url, &request.title, &request.subtitle_language, &library, true).await?;
        let (items, label, unavailable) = plan::select(&built, &request.language, &request.provider)?;
        if items.is_empty() && unavailable > 0 {
            return Err(plan::no_provider());
        }
        if items.is_empty() {
            store::mark_available(request.id, decided_by)?;
            return Ok(());
        }
        let media_type = if built.is_movie { "movie" } else { "series" };
        if !store::update_plan(request.id, &built.title, media_type, &label, &items, unavailable)? {
            return Ok(());
        }
        request = store::get(request.id)?.ok_or_else(crate::error::not_found)?;
    }
    let (queue_id, accepted) = queue(dl, &request).await?;
    let warning = accepted.filter(|n| *n != request.episodes.len() as i64).map(|n| {
        format!(
            "Der Downloader hat {n} von {} geplanten Episoden bestätigt. Die Warteschlange wurde nicht erneut gesendet.",
            request.episodes.len()
        )
    });
    store::mark_queued(request.id, queue_id, decided_by, warning.as_deref())
}

#[derive(Debug, Clone)]
pub struct Capabilities {
    pub instance_id: String,
    pub max_entries: i64,
    pub paths: Vec<(i64, String)>,
    pub movie: Option<i64>,
    pub series: Option<i64>,
    pub targets_enabled: bool,
}

pub async fn capabilities(dl: &Downloader) -> R<Capabilities> {
    let value = dl.get_cached("api/connector/capabilities").await.map_err(|e| {
        if e.upstream == Some(404) {
            err(503, "Der H0melab Downloader bietet keine Connector-Schnittstelle. Bitte H0melab Downloader 2.5.0 oder neuer installieren.")
        } else {
            e
        }
    })?;
    let invalid = || err(502, "Bitte H0melab Downloader 2.5.0 oder neuer mit Seriengruppen und zentralen Medienzielen installieren.");
    let instance_id = read_str(&value, "instance_id", 64);
    let paths: Vec<(i64, String)> = value
        .get("paths")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|p| Some((p.get("id")?.as_i64()?, read_str(p, "path", 4096))))
                .collect()
        })
        .unwrap_or_default();
    let mut ids: Vec<i64> = paths.iter().map(|p| p.0).collect();
    ids.sort_unstable();
    ids.dedup();
    let valid = value.get("protocol").and_then(Value::as_i64) == Some(1)
        && instance_id.len() == 32
        && instance_id.chars().all(|c| c.is_ascii_hexdigit())
        && value.get("file_receipts").and_then(Value::as_bool) == Some(true)
        && value.get("entry_options").and_then(Value::as_bool) == Some(true)
        && value.get("video_groups").and_then(Value::as_i64).unwrap_or(0) >= 1
        && value.get("max_entries").and_then(Value::as_i64).unwrap_or(0) >= 500
        && !paths.is_empty()
        && ids.len() == paths.len()
        && paths.iter().all(|p| !p.1.is_empty());
    if !valid {
        return Err(invalid());
    }
    let targets = value.get("media_targets").cloned().unwrap_or(Value::Null);
    Ok(Capabilities {
        instance_id: instance_id.to_lowercase(),
        max_entries: value.get("max_entries").and_then(Value::as_i64).unwrap_or(500),
        paths,
        movie: targets.get("movie").and_then(Value::as_i64),
        series: targets.get("series").and_then(Value::as_i64),
        targets_enabled: targets.get("enabled").and_then(Value::as_bool) == Some(true),
    })
}

/// Sends the planned items with their central film/series destinations to `api/download`.
async fn queue(dl: &Downloader, request: &Request) -> R<(Option<i64>, Option<i64>)> {
    let caps = capabilities(dl).await?;
    if request.episodes.len() as i64 > caps.max_entries {
        return Err(err(409, "Die Auswahl überschreitet die vom Downloader bestätigte Auftragsgröße. Bitte den Downloader aktualisieren."));
    }
    let (Some(movie), Some(series)) = (caps.movie, caps.series) else {
        return Err(missing_targets());
    };
    if !caps.targets_enabled {
        return Err(missing_targets());
    }
    let mut items: Vec<Item> = Vec::with_capacity(request.episodes.len());
    for item in &request.episodes {
        let path_id = if item.media_type == "movie" { movie } else { series };
        let root = caps
            .paths
            .iter()
            .find(|p| p.0 == path_id)
            .ok_or_else(|| err(409, "Das Downloadziel existiert nicht mehr."))?;
        items.push(Item { custom_path_id: Some(path_id), target_root: Some(root.1.clone()), ..item.clone() });
    }
    let mut path_ids: Vec<i64> = items.iter().filter_map(|i| i.custom_path_id).collect();
    path_ids.dedup();
    let custom_path_id = if path_ids.len() == 1 { Some(path_ids[0]) } else { None };
    ownership::register(request, &caps.instance_id)?;
    let payload = json!({
        "episodes": items,
        "language": request.language,
        "subtitle_language": request.subtitle_language,
        "provider": request.provider,
        "title": request.title,
        "series_url": request.series_url,
        "custom_path_id": custom_path_id,
        "request_key": request.submission_key,
        "connector_protocol": 1,
    });
    let response = dl.post("api/download", &payload).await?;
    let queue_id = match response.get("queue_id") {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|n| *n > 0);
    let accepted = response.get("accepted_episode_count").and_then(Value::as_i64);
    Ok((queue_id, accepted))
}

fn missing_targets() -> crate::error::AppError {
    err(
        409,
        "Im H0melab Downloader sind keine getrennten Film- und Serienziele eingerichtet. Bitte dort unter Einstellungen die Medienziele festlegen.",
    )
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Progress {
    pub queue_id: i64,
    pub status: String,
    pub current_episode: i64,
    pub total_episodes: i64,
    pub percent: f64,
    pub phase: String,
}

fn queue_errors(item: &Value) -> Option<bool> {
    match item.get("errors")? {
        Value::Array(list) => Some(!list.is_empty()),
        Value::String(text) => match serde_json::from_str::<Value>(text).ok()? {
            Value::Array(list) => Some(!list.is_empty()),
            _ => None,
        },
        _ => None,
    }
}

/// Progress of the given queue ids from `api/queue` (an array, or `{items: […]}`).
pub fn read_progress(response: &Value, ids: &[i64]) -> Vec<Progress> {
    let items = match response {
        Value::Array(list) => list,
        Value::Object(_) => match response.get("items").and_then(Value::as_array) {
            Some(list) => list,
            None => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    let ffmpeg = response
        .get("ffmpeg_progress")
        .filter(|p| p.get("active").and_then(Value::as_bool) == Some(true))
        .and_then(|p| p.get("percent").and_then(Value::as_f64))
        .unwrap_or(0.0);
    let mut out: Vec<Progress> = Vec::new();
    for item in items {
        let queue_id = match item.get("queue_id").or_else(|| item.get("id")) {
            Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
            Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
            _ => 0,
        };
        if queue_id <= 0 || !ids.contains(&queue_id) || out.iter().any(|p| p.queue_id == queue_id) {
            continue;
        }
        let Some(mut status) = item.get("status").and_then(Value::as_str).map(str::to_owned) else { continue };
        if !matches!(status.as_str(), "queued" | "running" | "completed" | "partial" | "failed" | "cancelled" | "paused") {
            continue;
        }
        // "completed" with errors means only some episodes arrived.
        if status == "completed" {
            match queue_errors(item) {
                Some(true) => status = "partial".into(),
                Some(false) => {}
                None => continue,
            }
        }
        let total = read_int(item, "total_episodes").unwrap_or(0).clamp(0, plan::MAX_EPISODES as i64);
        let current = read_int(item, "current_episode").unwrap_or(0).clamp(0, if total > 0 { total } else { plan::MAX_EPISODES as i64 });
        let percent = match status.as_str() {
            "completed" => 100.0,
            "running" => (((current as f64 + ffmpeg / 100.0) / total.max(1) as f64) * 100.0).round().min(100.0),
            _ => 0.0,
        };
        let phase = match item.get("phase").and_then(Value::as_str) {
            Some("ffmpeg") => "ffmpeg",
            _ => "download",
        };
        out.push(Progress { queue_id, status, current_episode: current, total_episodes: total, percent, phase: phase.into() });
    }
    out
}

/// Reads the Downloader queue and settles finished requests (all users, or one).
pub fn sync(user: Option<i64>) -> R<Vec<Progress>> {
    let queued = store::queued(user)?;
    if queued.is_empty() {
        return Ok(Vec::new());
    }
    let config = config::load();
    let dl = Downloader::new(&config)?;
    let ids: Vec<i64> = queued.iter().map(|q| q.1).collect();
    let upstream = rt::block_on(dl.get("api/queue"))?;
    let progress = read_progress(&upstream, &ids);
    let states: Vec<(i64, String)> = progress.iter().map(|p| (p.queue_id, p.status.clone())).collect();
    store::sync_states(&states, user)?;
    Ok(progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress() {
        let queue = json!({"items": [
            {"queue_id": 4, "status": "running", "current_episode": 1, "total_episodes": 4, "phase": "ffmpeg"},
            {"id": "5", "status": "completed", "errors": "[\"x\"]"},
            {"queue_id": 6, "status": "completed", "errors": []},
            {"queue_id": 7, "status": "completed"},
            {"queue_id": 99, "status": "running"},
        ], "ffmpeg_progress": {"active": true, "percent": 50}});
        let out = read_progress(&queue, &[4, 5, 6, 7]);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].percent, 38.0);
        assert_eq!(out[0].phase, "ffmpeg");
        assert_eq!(out[1].status, "partial");
        assert_eq!(out[2].percent, 100.0);
    }
}
