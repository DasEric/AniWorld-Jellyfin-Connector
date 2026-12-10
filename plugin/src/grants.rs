//! Per-user URL grants: a title can be requested only after search or discover showed it.

use crate::error::R;
use crate::util::normalize_url;
use fliks_plugin_sdk::db::{self, Param};
use serde_json::Value;

const MAX_PER_CALL: usize = 2_000;

/// Grants every `url`, `link` and `series_url` found in a JSON answer (nested), for 30 minutes.
pub fn grant_from_json(user: u32, source: &str, data: &Value) -> R<()> {
    let mut urls = Vec::new();
    collect(data, &mut urls, 0);
    grant(user, source, &urls)
}

fn collect(value: &Value, out: &mut Vec<String>, depth: usize) {
    if depth > 8 || out.len() >= MAX_PER_CALL {
        return;
    }
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                if matches!(key.as_str(), "url" | "link" | "series_url")
                    && let Some(url) = item.as_str().and_then(normalize_url)
                {
                    out.push(url);
                } else {
                    collect(item, out, depth + 1);
                }
            }
        }
        Value::Array(list) => list.iter().for_each(|item| collect(item, out, depth + 1)),
        _ => {}
    }
}

pub fn grant(user: u32, source: &str, urls: &[String]) -> R<()> {
    if urls.is_empty() {
        return Ok(());
    }
    let mut unique: Vec<String> = urls.to_vec();
    unique.sort();
    unique.dedup();
    db::execute(
        "INSERT INTO grants (user_id, url, source, expires_at)
         SELECT $1, u, $2, now() + interval '30 minutes' FROM unnest($3::text[]) AS u
         ON CONFLICT (user_id, url) DO UPDATE SET source = EXCLUDED.source, expires_at = EXCLUDED.expires_at",
        &[Param::Int(user.into()), Param::Text(source.into()), Param::TextList(unique)],
    )?;
    Ok(())
}

pub fn is_granted(user: u32, url: &str, source: &str) -> R<bool> {
    let rows = db::query(
        "SELECT 1 AS ok FROM grants WHERE user_id = $1 AND url = $2 AND source = $3 AND expires_at > now()",
        &[Param::Int(user.into()), Param::Text(url.into()), Param::Text(source.into())],
    )?;
    Ok(!rows.is_empty())
}

pub fn prune() -> R<()> {
    db::execute("DELETE FROM grants WHERE expires_at < now()", &[])?;
    db::execute("DELETE FROM plan_tokens WHERE expires_at < now()", &[])?;
    db::execute("DELETE FROM delete_previews WHERE expires_at < now()", &[])?;
    db::execute("DELETE FROM delete_jobs WHERE finished_at < now() - interval '15 minutes'", &[])?;
    Ok(())
}
