//! One error type for every route: an HTTP status and a German message for the page.

use fliks_plugin_sdk::db::DbError;
use fliks_plugin_sdk::router::Response;
use serde_json::json;

#[derive(Debug, Clone)]
pub struct AppError {
    pub status: u16,
    pub message: String,
    /// The Downloader's own HTTP status, when the error came from it.
    pub upstream: Option<u16>,
}

pub type R<T> = Result<T, AppError>;

pub fn err(status: u16, message: impl Into<String>) -> AppError {
    AppError {
        status,
        message: message.into(),
        upstream: None,
    }
}

impl AppError {
    pub fn response(&self) -> Response {
        Response::json(self.status, &json!({ "error": self.message }))
    }

    /// Errors after which the worker tries the same request again later.
    pub fn retryable(&self) -> bool {
        matches!(self.status, 408 | 429 | 500 | 502 | 503 | 504)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<DbError> for AppError {
    fn from(e: DbError) -> Self {
        error!("database: {}: {}", e.code, e.message);
        err(500, "Die Datenbank des Plugins ist nicht erreichbar.")
    }
}

pub fn bad_request(message: impl Into<String>) -> AppError {
    err(400, message)
}

pub fn not_found() -> AppError {
    err(404, "Anfrage nicht gefunden.")
}
