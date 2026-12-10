//! Small helpers: URL normalisation, JSON field readers, ids and time.

use serde_json::Value;

/// An http(s) URL with a host and no credentials, at most 2048 chars. Fragments are dropped,
/// except MegaKino's `#mkep=<n>` episode selector, which the Downloader needs.
pub fn normalize_url(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 2048 {
        return None;
    }
    let mut url = url::Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    if url.host_str().is_none_or(str::is_empty) || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    match url.fragment() {
        Some(fragment) if fragment.starts_with("mkep=") => {
            let number = &fragment[5..];
            let valid = !number.is_empty()
                && number.len() <= 6
                && !number.starts_with('0')
                && number.chars().all(|c| c.is_ascii_digit());
            if !valid {
                return None;
            }
        }
        _ => url.set_fragment(None),
    }
    Some(url.to_string())
}

/// A string or number field, trimmed; empty when missing, too long or holding control chars.
pub fn read_str(item: &Value, name: &str, max: usize) -> String {
    let text = match item.get(name) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return String::new(),
    };
    if text.chars().count() > max || text.chars().any(char::is_control) {
        return String::new();
    }
    text.trim().to_owned()
}

/// A whole number from a number or a numeric string, 0..=100000.
pub fn read_int(item: &Value, name: &str) -> Option<i64> {
    let n = match item.get(name)? {
        Value::Number(n) => n.as_i64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    (0..=100_000).contains(&n).then_some(n)
}

pub fn read_bool(item: &Value, name: &str) -> Option<bool> {
    item.get(name)?.as_bool()
}

/// 32 lowercase hex chars from the host's secure random source (a GUID in "N" form).
pub fn random_hex() -> String {
    let bytes = random_bytes();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(target_arch = "wasm32")]
fn random_bytes() -> Vec<u8> {
    fliks_plugin_sdk::bindings::wasi::random::random::get_random_bytes(16)
}

#[cfg(not(target_arch = "wasm32"))]
fn random_bytes() -> Vec<u8> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed) ^ now_ms() as u64;
    let mut out = n.to_le_bytes().to_vec();
    out.extend_from_slice(&n.rotate_left(17).to_le_bytes());
    out
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub fn iso(ms: i64) -> String {
    fliks_plugin_sdk::time::rfc3339(ms)
}

/// Percent-encodes a query value.
pub fn enc(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// Text for the page, cut to `max` chars, without control chars.
pub fn safe_text(value: &str, max: usize, fallback: &str) -> String {
    let text: String = value.trim().chars().filter(|c| !c.is_control()).take(max).collect();
    if text.is_empty() { fallback.to_owned() } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(normalize_url("https://aniworld.to/anime/stream/x#top").unwrap(), "https://aniworld.to/anime/stream/x");
        assert_eq!(normalize_url(" https://megakino.to/film/1#mkep=3 ").unwrap(), "https://megakino.to/film/1#mkep=3");
        assert!(normalize_url("https://megakino.to/film/1#mkep=0").is_none());
        assert!(normalize_url("https://u:p@aniworld.to/x").is_none());
        assert!(normalize_url("ftp://aniworld.to/x").is_none());
        assert!(normalize_url("/relative").is_none());
    }

    #[test]
    fn readers() {
        let v = serde_json::json!({"a": " x ", "n": 5, "s": "7", "bad": "a\u{0}b", "neg": -1});
        assert_eq!(read_str(&v, "a", 10), "x");
        assert_eq!(read_str(&v, "n", 10), "5");
        assert_eq!(read_str(&v, "bad", 10), "");
        assert_eq!(read_int(&v, "s"), Some(7));
        assert_eq!(read_int(&v, "neg"), None);
    }
}
