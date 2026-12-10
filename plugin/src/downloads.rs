//! "Meine Medien": the files the Downloader can prove it created for a user's requests,
//! with a preview and a background deletion of exactly those files.

use crate::client::Downloader;
use crate::config;
use crate::db::{int, json, p_int, p_json, text};
use crate::error::{R, err};
use crate::library::normalize_language;
use crate::ownership::{self, Intent};
use crate::util::{random_hex, read_str};
use crate::worker;
use fliks_plugin_sdk::db;
use fliks_plugin_sdk::rt;
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct Artifact {
    pub id: String,
    pub request_key: String,
    pub name: String,
    pub media_type: String,
    pub language: String,
    pub size: i64,
    pub state: String,
    pub streams: Value,
}

fn missing() -> crate::error::AppError {
    err(404, "Der Download wurde nicht gefunden oder gehört nicht zu dir.")
}

fn is_guid(value: &str) -> bool {
    value.len() == 32 && value.chars().all(|c| c.is_ascii_hexdigit())
}

async fn artifacts(dl: &Downloader, keys: &[String]) -> R<Vec<Artifact>> {
    let mut out = Vec::new();
    for batch in keys.chunks(20) {
        let response = dl.post("api/connector/artifacts/query", &json!({ "request_keys": batch })).await?;
        let items = response
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| err(502, "Ungültige Dateinachweise vom Downloader."))?;
        for item in items {
            let artifact = Artifact {
                id: read_str(item, "id", 64),
                request_key: read_str(item, "request_key", 64),
                name: read_str(item, "name", 1000),
                media_type: read_str(item, "media_type", 20),
                language: read_str(item, "language", 100),
                size: item.get("size").and_then(Value::as_i64).unwrap_or(0),
                state: read_str(item, "state", 20),
                streams: item.get("streams").cloned().unwrap_or(Value::Null),
            };
            if !batch.contains(&artifact.request_key) || !is_guid(&artifact.id) {
                return Err(err(502, "Die Dateinachweise passen nicht zu den Anfragen."));
            }
            out.push(artifact);
        }
    }
    Ok(out)
}

/// The intents of this Downloader instance and their files.
async fn read(dl: &Downloader, user: i64, admin: bool) -> R<(Vec<Intent>, Vec<Artifact>)> {
    let intents = ownership::list(user, admin)?;
    if intents.is_empty() {
        return Ok((intents, Vec::new()));
    }
    let caps = worker::capabilities(dl).await?;
    let intents: Vec<Intent> = intents.into_iter().filter(|i| i.instance_id.eq_ignore_ascii_case(&caps.instance_id)).collect();
    let keys: Vec<String> = intents.iter().map(|i| i.request_key.clone()).collect();
    let files = artifacts(dl, &keys).await?;
    Ok((intents, files))
}

fn languages_of(streams: &Value, kind: &str) -> Vec<&'static str> {
    streams
        .as_array()
        .map(|list| {
            list.iter()
                .filter(|s| s.get("codec_type").and_then(Value::as_str) == Some(kind))
                .filter_map(|s| s.get("tags").and_then(|t| t.get("language")).and_then(Value::as_str))
                .map(normalize_language)
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the audio tracks hold the requested language.
fn verify(language: &str, streams: &Value) -> &'static str {
    let lower = language.to_lowercase();
    let expected = if lower == "german dub" {
        "deu"
    } else if lower == "english dub" {
        "eng"
    } else if lower.contains("sub") || lower == "japanese" {
        "jpn"
    } else {
        return "unknown";
    };
    let audio = languages_of(streams, "audio");
    if audio.is_empty() {
        "unknown"
    } else if audio.contains(&expected) {
        "verified"
    } else {
        "mismatch"
    }
}

fn verify_subtitle(subtitle: &str, streams: &Value) -> &'static str {
    if subtitle == "none" {
        return "not_requested";
    }
    if !streams.is_array() {
        return "unknown";
    }
    if languages_of(streams, "subtitle").contains(&normalize_language(subtitle)) { "verified" } else { "missing" }
}

fn running_keys() -> R<Vec<String>> {
    let rows = db::query("SELECT keys::text AS keys FROM delete_jobs WHERE state = 'running'", &[])?;
    Ok((0..rows.len())
        .flat_map(|i| serde_json::from_value::<Vec<String>>(json(&rows, i, "keys")).unwrap_or_default())
        .collect())
}

fn group_keys(intents: &[Intent], selected: &Intent) -> Vec<String> {
    intents
        .iter()
        .filter(|i| i.owner_id == selected.owner_id && i.source == selected.source && i.series_url == selected.series_url)
        .map(|i| i.request_key.clone())
        .collect()
}

pub fn list(user: i64, admin: bool) -> R<Value> {
    let dl = Downloader::new(&config::load())?;
    let (intents, files) = rt::block_on(read(&dl, user, admin))?;
    let running = running_keys()?;
    let mut groups: Vec<Value> = Vec::new();
    let mut done: Vec<(i64, String, String)> = Vec::new();
    for first in &intents {
        let identity = (first.owner_id, first.source.clone(), first.series_url.clone());
        if done.contains(&identity) {
            continue;
        }
        done.push(identity);
        let keys = group_keys(&intents, first);
        let subtitle_of = |key: &str| {
            intents.iter().find(|i| i.request_key == key).map_or("none".to_owned(), |i| i.subtitle_language.clone())
        };
        let own: Vec<&Artifact> = files.iter().filter(|f| keys.contains(&f.request_key) && f.state != "deleted").collect();
        if own.is_empty() {
            continue;
        }
        let file_rows: Vec<Value> = own
            .iter()
            .map(|f| {
                let subtitle = subtitle_of(&f.request_key);
                json!({
                    "id": f.id, "name": f.name, "language": f.language, "state": f.state, "size": f.size,
                    "mediaType": f.media_type, "streams": f.streams, "verification": verify(&f.language, &f.streams),
                    "subtitleLanguage": subtitle, "subtitleVerification": verify_subtitle(&subtitle, &f.streams),
                })
            })
            .collect();
        groups.push(json!({
            "id": first.request_key,
            "title": first.title,
            "mediaType": first.media_type,
            "ownerId": if admin { Some(first.owner_id.to_string()) } else { None },
            "files": file_rows,
            "deleting": keys.iter().any(|k| running.contains(k)),
            "canDelete": own.iter().any(|f| f.state == "owned" || f.state == "missing"),
        }));
    }
    Ok(Value::Array(groups))
}

pub fn preview(user: i64, admin: bool, request_key: &str) -> R<Value> {
    let dl = Downloader::new(&config::load())?;
    let (intents, files) = rt::block_on(read(&dl, user, admin))?;
    let selected = intents.iter().find(|i| i.request_key == request_key).ok_or_else(missing)?;
    let keys = group_keys(&intents, selected);
    if running_keys()?.iter().any(|k| keys.contains(k)) {
        return Err(err(409, "Dieser Titel wird bereits gelöscht."));
    }
    let chosen: Vec<&Artifact> = files
        .iter()
        .filter(|f| keys.contains(&f.request_key) && (f.state == "owned" || f.state == "missing"))
        .collect();
    if chosen.is_empty() || chosen.len() > 20_000 {
        return Err(err(409, "Bitte zwischen 1 und 20000 eigene Dateien pro Löschvorgang auswählen."));
    }
    let token = random_hex();
    let ids: Vec<&str> = chosen.iter().map(|f| f.id.as_str()).collect();
    db::execute(
        "INSERT INTO delete_previews (token, user_id, admin, title, ids, keys, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, now() + interval '2 minutes')",
        &[token.as_str().into(), p_int(user), admin.into(), selected.title.as_str().into(), p_json(&json!(ids)), p_json(&json!(keys))],
    )?;
    let message = if admin {
        "Admin: Nur die aufgelisteten zugeordneten Dateien werden entfernt. Andere Dateien bleiben erhalten."
    } else {
        "Nur die aufgelisteten eigenen Dateien werden entfernt. Andere Dateien bleiben erhalten."
    };
    Ok(json!({
        "token": token,
        "title": selected.title,
        "files": chosen.iter().map(|f| json!({"id": f.id, "name": f.name, "size": f.size})).collect::<Vec<_>>(),
        "count": chosen.len(),
        "message": message,
    }))
}

/// Confirms a preview: the deletion runs in the background as a durable scheduled call.
pub fn start_delete(user: i64, admin: bool, token: &str) -> R<Value> {
    let rows = db::query(
        "DELETE FROM delete_previews WHERE token = $1 AND user_id = $2 AND admin = $3 AND expires_at > now()
         RETURNING title, ids::text AS ids, keys::text AS keys",
        &[token.into(), p_int(user), admin.into()],
    )?;
    if rows.is_empty() {
        return Err(err(400, "Die Löschvorschau ist abgelaufen. Bitte erneut öffnen."));
    }
    let (title, ids, keys) = (text(&rows, 0, "title"), json(&rows, 0, "ids"), json(&rows, 0, "keys"));
    let wanted: Vec<String> = serde_json::from_value(keys.clone()).unwrap_or_default();
    if running_keys()?.iter().any(|k| wanted.contains(k)) {
        return Err(err(409, "Dieser Titel wird bereits gelöscht."));
    }
    let id = random_hex();
    db::execute(
        "INSERT INTO delete_jobs (id, user_id, title, ids, keys) VALUES ($1, $2, $3, $4, $5)",
        &[id.as_str().into(), p_int(user), title.as_str().into(), p_json(&ids), p_json(&keys)],
    )?;
    let admin_flag = if admin { "1" } else { "0" };
    if let Err(e) = fliks_plugin_sdk::scheduled::schedule(&format!("delete:{id}:{admin_flag}"), 0, &json!({})) {
        db::execute("UPDATE delete_jobs SET state = 'failed', message = $2, finished_at = now() WHERE id = $1",
            &[id.as_str().into(), e.message.as_str().into()])?;
        return Err(err(503, "Der Löschauftrag konnte nicht gestartet werden."));
    }
    Ok(json!({ "jobId": id, "title": title, "state": "running" }))
}

/// The background half of a deletion; every ownership check is repeated here.
pub fn run_delete(job: &str, admin: bool) -> R<()> {
    let rows = db::query(
        "SELECT user_id, ids::text AS ids, keys::text AS keys FROM delete_jobs WHERE id = $1 AND state = 'running'",
        &[job.into()],
    )?;
    if rows.is_empty() {
        return Ok(());
    }
    let user = int(&rows, 0, "user_id");
    let ids: Vec<String> = serde_json::from_value(json(&rows, 0, "ids")).unwrap_or_default();
    let keys: Vec<String> = serde_json::from_value(json(&rows, 0, "keys")).unwrap_or_default();
    let result = (|| -> R<(usize, usize)> {
        let dl = Downloader::new(&config::load())?;
        rt::block_on(async {
            let (intents, files) = read(&dl, user, admin).await?;
            let allowed = keys.iter().all(|k| intents.iter().any(|i| &i.request_key == k));
            let provable = ids.iter().all(|id| {
                files.iter().any(|f| &f.id == id && keys.contains(&f.request_key) && matches!(f.state.as_str(), "owned" | "missing" | "deleted"))
            });
            if !allowed || !provable {
                return Err(missing());
            }
            let (mut deleted, mut conflicts) = (0, 0);
            for batch in ids.chunks(500) {
                let response = dl.post("api/connector/artifacts/delete", &json!({ "ids": batch })).await?;
                let items = response.get("items").and_then(Value::as_array).filter(|list| list.len() == batch.len()).ok_or_else(|| {
                    err(502, "Der Downloader hat die Dateilöschung nicht vollständig bestätigt. Bitte den Bestand aktualisieren.")
                })?;
                for item in items {
                    if item.get("status").and_then(Value::as_str) == Some("deleted") {
                        deleted += 1;
                    } else {
                        conflicts += 1;
                    }
                }
            }
            Ok((deleted, conflicts))
        })
    })();
    match result {
        Ok((deleted, conflicts)) => db::execute(
            "UPDATE delete_jobs SET state = 'done', deleted = $2, conflicts = $3, finished_at = now() WHERE id = $1",
            &[job.into(), p_int(deleted as i64), p_int(conflicts as i64)],
        )?,
        Err(e) => db::execute(
            "UPDATE delete_jobs SET state = 'failed', message = $2, finished_at = now() WHERE id = $1",
            &[job.into(), e.message.as_str().into()],
        )?,
    };
    Ok(())
}

pub fn deletions(user: i64) -> R<Value> {
    let rows = db::query(
        "SELECT id, title, state, deleted, conflicts, coalesce(message, '') AS message FROM delete_jobs
         WHERE user_id = $1 ORDER BY started_at",
        &[p_int(user)],
    )?;
    Ok(Value::Array(
        (0..rows.len())
            .map(|i| {
                let message = text(&rows, i, "message");
                json!({
                    "id": text(&rows, i, "id"), "title": text(&rows, i, "title"), "state": text(&rows, i, "state"),
                    "deleted": int(&rows, i, "deleted"), "conflicts": int(&rows, i, "conflicts"),
                    "message": if message.is_empty() { Value::Null } else { Value::String(message) },
                })
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_languages() {
        let streams = json!([{"codec_type": "audio", "tags": {"language": "ger"}}, {"codec_type": "subtitle", "tags": {"language": "de"}}]);
        assert_eq!(verify("German Dub", &streams), "verified");
        assert_eq!(verify("German Sub", &streams), "mismatch");
        assert_eq!(verify("German Dub", &Value::Null), "unknown");
        assert_eq!(verify_subtitle("deu", &streams), "verified");
        assert_eq!(verify_subtitle("none", &streams), "not_requested");
    }
}
