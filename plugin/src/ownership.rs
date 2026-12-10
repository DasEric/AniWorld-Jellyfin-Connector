//! Which user owns which Downloader job (by its request key); the basis of "Meine Medien".

use crate::db::{int, p_int, text};
use crate::error::{R, err};
use crate::store::Request;
use fliks_plugin_sdk::db;

#[derive(Debug, Clone)]
pub struct Intent {
    pub request_key: String,
    pub owner_id: i64,
    pub instance_id: String,
    pub series_url: String,
    pub source: String,
    pub title: String,
    pub media_type: String,
    pub subtitle_language: String,
}

/// Records the owner before the job is sent; a key can never move to another user or Downloader.
pub fn register(request: &Request, instance_id: &str) -> R<()> {
    let rows = db::query(
        "SELECT owner_id, instance_id, series_url, source, media_type, subtitle_language FROM ownership WHERE request_key = $1",
        &[request.submission_key.as_str().into()],
    )?;
    if !rows.is_empty() {
        let same = int(&rows, 0, "owner_id") == request.user_id
            && text(&rows, 0, "instance_id") == instance_id
            && text(&rows, 0, "series_url") == request.series_url
            && text(&rows, 0, "source") == request.source
            && text(&rows, 0, "subtitle_language") == request.subtitle_language;
        return if same {
            Ok(())
        } else {
            Err(err(409, "Eine Downloadidentität darf nicht auf einen anderen Benutzer oder Downloader übertragen werden."))
        };
    }
    db::execute(
        "INSERT INTO ownership (request_key, owner_id, instance_id, series_url, source, title, media_type, subtitle_language)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT (request_key) DO NOTHING",
        &[
            request.submission_key.as_str().into(),
            p_int(request.user_id),
            instance_id.into(),
            request.series_url.as_str().into(),
            request.source.as_str().into(),
            request.title.as_str().into(),
            request.media_type.as_str().into(),
            request.subtitle_language.as_str().into(),
        ],
    )?;
    Ok(())
}

pub fn list(user: i64, admin: bool) -> R<Vec<Intent>> {
    let rows = db::query(
        "SELECT request_key, owner_id, instance_id, series_url, source, title, media_type, subtitle_language
         FROM ownership WHERE $2 OR owner_id = $1 ORDER BY title",
        &[p_int(user), admin.into()],
    )?;
    Ok((0..rows.len())
        .map(|i| Intent {
            request_key: text(&rows, i, "request_key"),
            owner_id: int(&rows, i, "owner_id"),
            instance_id: text(&rows, i, "instance_id"),
            series_url: text(&rows, i, "series_url"),
            source: text(&rows, i, "source"),
            title: text(&rows, i, "title"),
            media_type: text(&rows, i, "media_type"),
            subtitle_language: text(&rows, i, "subtitle_language"),
        })
        .collect())
}
