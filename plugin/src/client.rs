//! HTTP client for the H0melab Downloader API (`X-API-Key`), with its German error texts.

use crate::config::Config;
use crate::error::{AppError, R, err};
use crate::util::enc;
use fliks_plugin_sdk::bindings::wasi::http::types::Method;
use fliks_plugin_sdk::http::{self, Error as HttpError};
use serde_json::Value;
use std::cell::RefCell;
use std::time::Duration;

const MAX_RESPONSE: usize = 16 << 20;
const MAX_IMAGE: usize = 8 << 20;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(90);
pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(15);
const IMAGE_TYPES: [&str; 5] = ["image/jpeg", "image/png", "image/webp", "image/gif", "image/avif"];

#[derive(Clone)]
pub struct Downloader {
    base: String,
    key: String,
}

thread_local! {
    /// `api/settings`, `api/sources` and the connector capabilities, kept for 5 s per instance.
    static CACHE: RefCell<Vec<(String, i64, Value)>> = const { RefCell::new(Vec::new()) };
}

pub fn valid_base_url(value: &str) -> bool {
    url::Url::parse(value.trim()).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some_and(|h| !h.is_empty())
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    })
}

impl Downloader {
    pub fn new(config: &Config) -> R<Downloader> {
        if !valid_base_url(&config.url) {
            return Err(err(503, "Die Downloader-Adresse in den Plugin-Einstellungen ist ungültig."));
        }
        Ok(Downloader {
            base: config.url.trim().trim_end_matches('/').to_owned(),
            key: config.api_key.clone(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base, path.trim_start_matches('/'))
    }

    fn request(&self, method: Method, path: &str, timeout: Duration) -> http::Request {
        http::Request::new(method, self.url(path))
            .header("X-API-Key", &self.key)
            .header("Accept", "application/json")
            .timeout(timeout)
            .deadline(timeout)
            .body_cap(MAX_RESPONSE)
    }

    pub async fn send(&self, method: Method, path: &str, body: Option<&Value>, timeout: Duration) -> R<Value> {
        let label = method_label(&method);
        let mut request = self.request(method, path, timeout);
        if let Some(body) = body {
            request = request
                .header("Content-Type", "application/json")
                .body(serde_json::to_vec(body).unwrap_or_default());
        }
        let response = request.send_async().await.map_err(transport_error)?;
        if !(200..300).contains(&response.status) {
            return Err(status_error(response.status, label, path, &response.body));
        }
        if response.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&response.body)
            .map_err(|_| err(502, "Der H0melab Downloader hat eine ungültige Antwort geliefert."))
    }

    pub async fn get(&self, path: &str) -> R<Value> {
        self.send(Method::Get, path, None, DEFAULT_TIMEOUT).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> R<Value> {
        self.send(Method::Post, path, Some(body), DEFAULT_TIMEOUT).await
    }

    /// Settings, sources and capabilities change rarely; one page load asks for them often.
    pub async fn get_cached(&self, path: &str) -> R<Value> {
        let identity = format!("{}\n{}\n{}", self.base, self.key, path);
        let now = crate::util::now_ms();
        let hit = CACHE.with(|c| {
            c.borrow()
                .iter()
                .find(|(k, at, _)| *k == identity && now - at < 5_000)
                .map(|(_, _, v)| v.clone())
        });
        if let Some(value) = hit {
            return Ok(value);
        }
        let value = self.get(path).await?;
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            c.retain(|(k, _, _)| *k != identity);
            c.push((identity, now, value.clone()));
        });
        Ok(value)
    }

    pub fn forget_cache() {
        CACHE.with(|c| c.borrow_mut().clear());
    }

    /// A source search. A source that found nothing answers 502 with a fixed text: no hits.
    pub async fn search(&self, keyword: &str, site: &str) -> R<Value> {
        let body = serde_json::json!({ "keyword": keyword, "site": site });
        let response = self
            .request(Method::Post, "api/search", SEARCH_TIMEOUT)
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&body).unwrap_or_default())
            .send_async()
            .await
            .map_err(transport_error)?;
        if response.status == 502 {
            let text = serde_json::from_slice::<Value>(&response.body).ok();
            let message = text.as_ref().and_then(|v| v.get("error")).and_then(Value::as_str).unwrap_or("");
            if message.starts_with("Search on ") && message.ends_with(" returned no valid response") {
                return Ok(serde_json::json!({ "results": [] }));
            }
        }
        if !(200..300).contains(&response.status) {
            return Err(status_error(response.status, "POST", "api/search", &response.body));
        }
        serde_json::from_slice(&response.body)
            .map_err(|_| err(502, "Der H0melab Downloader hat eine ungültige Antwort geliefert."))
    }

    /// A poster through the Downloader's image proxy: only real images up to 8 MB.
    pub fn image(&self, poster: &str) -> R<(Vec<u8>, String)> {
        let path = if let Some(rest) = poster.strip_prefix('/') {
            if !rest.starts_with("api/proxy-image?url=") {
                return Err(err(400, "Ungültige Bildadresse."));
            }
            rest.to_owned()
        } else if crate::util::normalize_url(poster).is_some() {
            format!("api/proxy-image?url={}", enc(poster.trim()))
        } else {
            return Err(err(400, "Ungültige Bildadresse."));
        };
        let response = http::Request::new(Method::Get, self.url(&path))
            .header("X-API-Key", &self.key)
            .timeout(Duration::from_secs(30))
            .deadline(Duration::from_secs(30))
            .body_cap(MAX_IMAGE + 1)
            .send()
            .map_err(transport_error)?;
        if !(200..300).contains(&response.status) {
            return Err(status_error(response.status, "GET", "api/proxy-image", &response.body));
        }
        let kind = response
            .header("content-type")
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if !IMAGE_TYPES.contains(&kind.as_str()) || response.body.len() > MAX_IMAGE {
            return Err(err(502, "AniWorld hat keine gültige Bildantwort geliefert."));
        }
        Ok((response.body, kind))
    }
}

fn method_label(method: &Method) -> &'static str {
    match method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
        _ => "HTTP",
    }
}

fn transport_error(e: HttpError) -> AppError {
    match e {
        HttpError::Timeout => err(504, "Der H0melab Downloader hat nicht rechtzeitig geantwortet."),
        HttpError::Denied => err(
            503,
            "Fliks erlaubt dem Plugin keine Verbindung zu dieser Adresse. Bitte beim Plugin den Zugriff auf das lokale Netzwerk freigeben.",
        ),
        HttpError::InvalidUrl => err(503, "Die Downloader-Adresse in den Plugin-Einstellungen ist ungültig."),
        other => {
            warn!("downloader: {other}");
            err(503, "Der H0melab Downloader ist nicht erreichbar. Bitte Adresse und Container prüfen.")
        }
    }
}

fn status_error(status: u16, method: &str, path: &str, body: &[u8]) -> AppError {
    let endpoint = path.split('?').next().unwrap_or(path);
    let detail = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    if !detail.is_empty() {
        info!("downloader {method} /{endpoint}: HTTP {status}: {detail}");
    }
    let (code, message) = match status {
        400 => (400, "AniWorld hat die Anfrage abgelehnt.".to_owned()),
        401 | 403 => (502, "AniWorld-Authentifizierung ist ungültig. Bitte API-Key prüfen.".to_owned()),
        404 => (404, "Der angeforderte Inhalt wurde in AniWorld nicht gefunden.".to_owned()),
        409 if !detail.is_empty() => (409, crate::util::safe_text(&detail, 500, "Konflikt im Downloader.")),
        429 => (429, "Der H0melab Downloader ist ausgelastet. Bitte kurz warten.".to_owned()),
        503 => (503, "Der H0melab Downloader ist vorübergehend nicht verfügbar.".to_owned()),
        _ => (
            502,
            format!("H0melab Downloader meldet HTTP {status} bei {method} /{endpoint}. Details stehen im Downloader-Protokoll."),
        ),
    };
    AppError {
        status: code,
        message,
        upstream: Some(status),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_urls() {
        assert!(valid_base_url("http://192.168.1.5:8080"));
        assert!(valid_base_url("https://dl.example.org/"));
        assert!(!valid_base_url("http://u:p@host"));
        assert!(!valid_base_url("http://host/?a=1"));
        assert!(!valid_base_url("file:///x"));
    }

    #[test]
    fn errors() {
        assert_eq!(status_error(401, "GET", "api/ping", b"").status, 502);
        assert_eq!(status_error(401, "GET", "api/ping", b"").upstream, Some(401));
        let e = status_error(500, "POST", "api/download?x=1", b"");
        assert!(e.message.contains("HTTP 500 bei POST /api/download"));
    }
}
