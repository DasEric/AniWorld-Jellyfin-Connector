//! The admin settings (`plugin.aniworld.requests.<key>`), read on every use.

use fliks_plugin_sdk::host;

pub const DEFAULT_URL: &str = "http://127.0.0.1:8080";
pub const DEFAULT_MAINTENANCE: &str = "Anfragen sind derzeit vorübergehend deaktiviert.";

#[derive(Debug, Clone)]
pub struct Config {
    pub url: String,
    pub api_key: String,
    pub auto_approve: bool,
    pub maintenance: bool,
    pub maintenance_message: String,
    pub max_pending: i64,
    pub allowed_sources: Vec<String>,
    pub default_language: String,
    pub default_provider: String,
    pub max_search_sources: i64,
}

const KEYS: [&str; 10] = [
    "downloader_url",
    "api_key",
    "auto_approve",
    "maintenance_mode",
    "maintenance_message",
    "max_pending_requests",
    "allowed_sources",
    "default_language",
    "default_provider",
    "max_search_sources",
];

pub fn load() -> Config {
    let keys: Vec<String> = KEYS.iter().map(|k| (*k).to_owned()).collect();
    let kv = host::config_get(Some(&keys)).unwrap_or_else(|e| {
        warn!("config: {}", e.message);
        Vec::new()
    });
    from_pairs(&kv)
}

pub fn from_pairs(kv: &[(String, String)]) -> Config {
    let get = |key: &str| {
        kv.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.trim().trim_matches('"').to_owned())
            .filter(|v| !v.is_empty())
    };
    let flag = |key: &str, default: bool| get(key).map_or(default, |v| v == "true");
    let number = |key: &str, default: i64, min: i64, max: i64| {
        get(key)
            .and_then(|v| v.parse::<f64>().ok())
            .map_or(default, |v| v as i64)
            .clamp(min, max)
    };
    Config {
        url: get("downloader_url").unwrap_or_else(|| DEFAULT_URL.to_owned()),
        api_key: get("api_key").unwrap_or_default(),
        auto_approve: flag("auto_approve", true),
        maintenance: flag("maintenance_mode", false),
        maintenance_message: get("maintenance_message").unwrap_or_else(|| DEFAULT_MAINTENANCE.to_owned()),
        max_pending: number("max_pending_requests", 10, 1, 100),
        allowed_sources: get("allowed_sources")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        default_language: get("default_language").unwrap_or_else(|| "German Dub".to_owned()),
        default_provider: get("default_provider").unwrap_or_else(|| "VOE".to_owned()),
        max_search_sources: number("max_search_sources", 8, 1, 32),
    }
}

impl Config {
    pub fn source_allowed(&self, id: &str) -> bool {
        self.allowed_sources.is_empty() || self.allowed_sources.iter().any(|s| s.eq_ignore_ascii_case(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_clamps() {
        let c = from_pairs(&[]);
        assert_eq!(c.url, DEFAULT_URL);
        assert!(c.auto_approve);
        assert_eq!(c.max_pending, 10);
        let c = from_pairs(&[
            ("max_pending_requests".into(), "500".into()),
            ("allowed_sources".into(), "AniWorld, sto,".into()),
            ("auto_approve".into(), "false".into()),
        ]);
        assert_eq!(c.max_pending, 100);
        assert_eq!(c.allowed_sources, vec!["aniworld", "sto"]);
        assert!(!c.auto_approve);
        assert!(c.source_allowed("STO") && !c.source_allowed("zdf"));
    }
}
