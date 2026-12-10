//! The Downloader's video sources that are enabled there, allowed here and offer films or series.

use crate::client::Downloader;
use crate::config::Config;
use crate::error::{AppError, R, err};
use crate::util::read_str;
use serde::Serialize;
use serde_json::Value;

const MAX_SOURCES: usize = 32;

#[derive(Debug, Clone, Serialize)]
pub struct Source {
    pub id: String,
    pub label: String,
    pub media_types: Vec<String>,
    pub backend: String,
    pub browse_paths: Vec<String>,
}

/// The connector's request types; this version requests films and series only.
pub fn normalize_type(value: &str) -> Option<&'static str> {
    match value.trim().to_lowercase().as_str() {
        "movie" | "movies" | "film" | "filme" => Some("movie"),
        "series" | "tv" | "serie" | "serien" => Some("series"),
        _ => None,
    }
}

fn known_sites() -> Vec<Source> {
    let site = |id: &str, label: &str, types: &[&str], paths: &[&str]| Source {
        id: id.into(),
        label: label.into(),
        media_types: types.iter().map(|s| (*s).to_owned()).collect(),
        backend: "video".into(),
        browse_paths: paths.iter().map(|s| (*s).to_owned()).collect(),
    };
    vec![
        site("aniworld", "AniWorld", &["movie", "series"], &["api/new-animes", "api/popular-animes"]),
        site("sto", "Serienstream", &["series"], &["api/new-series", "api/popular-series"]),
        site("megakino", "MegaKino", &["movie", "series"], &["api/popular-movies"]),
        site("filmpalast", "FilmPalast", &["movie", "series"], &["api/filmpalast-movies"]),
        site("filmo", "Filmo", &["movie", "series"], &["api/filmo-movies"]),
        site("moflix", "Moflix", &["movie", "series"], &["api/moflix-movies"]),
        site("zdf", "ZDF", &["movie", "series"], &["api/zdf-preview"]),
        site("dmax", "DMAX", &["movie", "series"], &["api/dmax-preview"]),
        site("htv", "HanimeTV", &["series"], &["api/htv-trending"]),
    ]
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn valid_browse_path(path: &str) -> bool {
    path.strip_prefix("api/")
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
}

/// `enable_<id>` is true in the Downloader settings (and the site is advertised, when it lists any).
fn enabled_in_settings(settings: &Value, id: &str) -> bool {
    let advertised: Vec<String> = settings
        .get("available_sites")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(|s| s.get("key").and_then(Value::as_str)).map(|s| s.trim().to_lowercase()).collect())
        .unwrap_or_default();
    (advertised.is_empty() || advertised.iter().any(|a| a == id))
        && settings.get(format!("enable_{id}")).and_then(Value::as_bool) == Some(true)
}

pub fn from_capabilities(settings: &Value, response: &Value, config: &Config) -> R<Vec<Source>> {
    let invalid = || err(502, "Die Quellenbeschreibung des Downloaders ist ungültig. Bitte beide Komponenten aktualisieren.");
    if response.get("schema_version").and_then(Value::as_i64) != Some(1) {
        return Err(invalid());
    }
    let list = response.get("sources").and_then(Value::as_array).ok_or_else(invalid)?;
    let mut out: Vec<Source> = Vec::new();
    for item in list.iter().take(MAX_SOURCES) {
        let id = read_str(item, "id", 80);
        let label = read_str(item, "label", 200);
        if !valid_id(&id)
            || out.iter().any(|s| s.id == id)
            || read_str(item, "backend", 20) != "video"
            || label.is_empty()
            || !config.source_allowed(&id)
            || item.get("enabled").and_then(Value::as_bool) != Some(true)
        {
            continue;
        }
        let mut types: Vec<String> = Vec::new();
        for kind in item.get("media_types").and_then(Value::as_array).into_iter().flatten() {
            if let Some(kind) = kind.as_str().and_then(normalize_type)
                && !types.iter().any(|t| t == kind)
            {
                types.push(kind.to_owned());
            }
        }
        if types.is_empty() || !enabled_in_settings(settings, &id) {
            continue;
        }
        let browse_paths = item
            .get("browse_paths")
            .and_then(Value::as_array)
            .map(|p| p.iter().filter_map(Value::as_str).filter(|p| valid_browse_path(p)).take(4).map(str::to_owned).collect())
            .unwrap_or_default();
        out.push(Source { id, label, media_types: types, backend: "video".into(), browse_paths });
    }
    Ok(out)
}

pub fn from_settings(settings: &Value, config: &Config) -> Vec<Source> {
    known_sites()
        .into_iter()
        .filter(|s| config.source_allowed(&s.id) && enabled_in_settings(settings, &s.id))
        .collect()
}

pub async fn allowed(downloader: &Downloader, config: &Config) -> R<Vec<Source>> {
    let settings = downloader.get_cached("api/settings").await.map_err(|e| AppError {
        status: if matches!(e.upstream, Some(401 | 403)) { 502 } else { e.status },
        message: match e.upstream {
            Some(403) => "Der API-Key des Downloaders benötigt Admin-Rechte, damit nur die dort aktivierten Quellen angezeigt werden.".into(),
            Some(401) => "Der API-Key des Downloaders ist ungültig oder abgelaufen. Es werden keine Quellen angezeigt.".into(),
            _ if e.upstream.is_none() => e.message,
            _ => "Die aktivierten Quellen des Downloaders konnten nicht gelesen werden. Es werden vorsorglich keine Quellen angezeigt.".into(),
        },
        upstream: e.upstream,
    })?;
    if !settings.is_object() {
        return Err(err(502, "Der Downloader hat keine gültigen Quelleinstellungen geliefert."));
    }
    match downloader.get_cached("api/sources").await {
        Ok(capabilities) => from_capabilities(&settings, &capabilities, config),
        Err(e) if e.upstream == Some(404) => Ok(from_settings(&settings, config)),
        Err(e) => Err(e),
    }
}

pub async fn require(downloader: &Downloader, config: &Config, source: &str, media_type: &str) -> R<Source> {
    allowed(downloader, config)
        .await?
        .into_iter()
        .find(|s| s.id.eq_ignore_ascii_case(source) && s.media_types.iter().any(|t| t == media_type))
        .ok_or_else(|| err(400, "Die angegebene Quelle ist nicht freigegeben oder im Downloader deaktiviert."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_capabilities() {
        let config = crate::config::from_pairs(&[]);
        let settings = json!({"enable_sto": true, "enable_aniworld": false, "enable_mangafire": true});
        let response = json!({"schema_version": 1, "sources": [
            {"id": "sto", "label": "Serienstream", "backend": "video", "enabled": true, "media_types": ["series"], "browse_paths": ["api/new-series", "../x"]},
            {"id": "aniworld", "label": "AniWorld", "backend": "video", "enabled": true, "media_types": ["series", "movie"]},
            {"id": "mangafire", "label": "MangaFire", "backend": "video", "enabled": true, "media_types": ["manga"]},
        ]});
        let sources = from_capabilities(&settings, &response, &config).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].id, "sto");
        assert_eq!(sources[0].browse_paths, vec!["api/new-series"]);
    }
}
