//! The durable request store in the plugin's Postgres schema.

use crate::db::{boolean, int, json, opt_int, opt_text, p_int, p_json, text};
use crate::error::R;
use crate::plan::Item;
use crate::util::{iso, random_hex};
use fliks_plugin_sdk::db::{self, Param, Rows};
use serde_json::{Value, json};

pub const OPEN: &str = "('pending','ready','processing','queued')";
const MAX_ATTEMPTS: i64 = 5;
const LEASE: &str = "interval '60 minutes'";

const COLUMNS: &str = "id, user_id, username, title, series_url, source, media_type, selection_label,
    episodes::text AS episodes, language, subtitle_language, provider, status,
    (extract(epoch FROM created_at) * 1000)::bigint AS created_ms,
    (extract(epoch FROM decided_at) * 1000)::bigint AS decided_ms, decided_by, queue_id, error,
    preparation_complete, unavailable_count, attempt_count,
    (extract(epoch FROM next_attempt_at) * 1000)::bigint AS next_ms, submission_key, library::text AS library";

#[derive(Debug, Clone)]
pub struct Request {
    pub id: i64,
    pub user_id: i64,
    pub username: String,
    pub title: String,
    pub series_url: String,
    pub source: String,
    pub media_type: String,
    pub selection_label: String,
    pub episodes: Vec<Item>,
    pub language: String,
    pub subtitle_language: String,
    pub provider: String,
    pub status: String,
    pub created_ms: i64,
    pub decided_ms: Option<i64>,
    pub decided_by: Option<String>,
    pub queue_id: Option<i64>,
    pub error: Option<String>,
    pub preparation_complete: bool,
    pub unavailable_count: i64,
    pub attempt_count: i64,
    pub next_ms: Option<i64>,
    pub submission_key: String,
    pub library: Value,
}

impl Request {
    /// The request as the page reads it (camelCase, like the Jellyfin version).
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "userId": self.user_id.to_string(),
            "username": self.username,
            "title": self.title,
            "seriesUrl": self.series_url,
            "source": self.source,
            "mediaType": self.media_type,
            "backend": "video",
            "selectionLabel": self.selection_label,
            "episodes": self.episodes,
            "language": self.language,
            "subtitleLanguage": self.subtitle_language,
            "provider": self.provider,
            "status": self.status,
            "createdUtc": iso(self.created_ms),
            "decidedUtc": self.decided_ms.map(iso),
            "decidedBy": self.decided_by,
            "aniWorldQueueId": self.queue_id,
            "error": self.error,
            "fullSeries": true,
            "preparationComplete": self.preparation_complete,
            "unavailableCount": self.unavailable_count,
            "attemptCount": self.attempt_count,
            "nextAttemptUtc": self.next_ms.map(iso),
        })
    }
}

fn read(rows: &Rows) -> Vec<Request> {
    (0..rows.len())
        .map(|i| Request {
            id: int(rows, i, "id"),
            user_id: int(rows, i, "user_id"),
            username: text(rows, i, "username"),
            title: text(rows, i, "title"),
            series_url: text(rows, i, "series_url"),
            source: text(rows, i, "source"),
            media_type: text(rows, i, "media_type"),
            selection_label: text(rows, i, "selection_label"),
            episodes: serde_json::from_value(json(rows, i, "episodes")).unwrap_or_default(),
            language: text(rows, i, "language"),
            subtitle_language: text(rows, i, "subtitle_language"),
            provider: text(rows, i, "provider"),
            status: text(rows, i, "status"),
            created_ms: int(rows, i, "created_ms"),
            decided_ms: opt_int(rows, i, "decided_ms"),
            decided_by: opt_text(rows, i, "decided_by"),
            queue_id: opt_int(rows, i, "queue_id"),
            error: opt_text(rows, i, "error"),
            preparation_complete: boolean(rows, i, "preparation_complete"),
            unavailable_count: int(rows, i, "unavailable_count"),
            attempt_count: int(rows, i, "attempt_count"),
            next_ms: opt_int(rows, i, "next_ms"),
            submission_key: text(rows, i, "submission_key"),
            library: json(rows, i, "library"),
        })
        .collect()
}

fn select(filter: &str, params: &[Param]) -> R<Vec<Request>> {
    Ok(read(&db::query(&format!("SELECT {COLUMNS} FROM requests {filter}"), params)?))
}

pub fn get(id: i64) -> R<Option<Request>> {
    Ok(select("WHERE id = $1", &[p_int(id)])?.into_iter().next())
}

pub fn list_for_user(user: i64, limit: i64) -> R<Vec<Request>> {
    select("WHERE user_id = $1 ORDER BY id DESC LIMIT $2", &[p_int(user), p_int(limit)])
}

pub fn list_all(limit: i64) -> R<Vec<Request>> {
    select("ORDER BY id DESC LIMIT $1", &[p_int(limit)])
}

pub struct NewRequest<'a> {
    pub user: i64,
    pub username: &'a str,
    pub title: &'a str,
    pub series_url: &'a str,
    pub source: &'a str,
    pub media_type: &'a str,
    pub language: &'a str,
    pub subtitle_language: &'a str,
    pub provider: &'a str,
    pub library: &'a Value,
}

pub enum Added {
    Stored(Request),
    Duplicate(Request),
    LimitReached,
}

/// Duplicate and per-user limit checks, then the insert.
pub fn add(new: &NewRequest, status: &str, max_open: i64) -> R<Added> {
    let duplicate = select(
        &format!(
            "WHERE user_id = $1 AND source = $2 AND series_url = $3 AND language = $4 AND subtitle_language = $5
             AND status IN {OPEN} ORDER BY id DESC LIMIT 1"
        ),
        &[p_int(new.user), new.source.into(), new.series_url.into(), new.language.into(), new.subtitle_language.into()],
    )?;
    if let Some(existing) = duplicate.into_iter().next() {
        return Ok(Added::Duplicate(existing));
    }
    let open = db::query(
        &format!("SELECT count(*)::bigint AS n FROM requests WHERE user_id = $1 AND status IN {OPEN}"),
        &[p_int(new.user)],
    )?;
    if int(&open, 0, "n") >= max_open {
        return Ok(Added::LimitReached);
    }
    let rows = db::query(
        &format!(
            "INSERT INTO requests (user_id, username, title, series_url, source, media_type, selection_label, language,
                subtitle_language, provider, status, submission_key, library)
             VALUES ($1, $2, $3, $4, $5, $6, 'Alle verfügbaren fehlenden Inhalte in der gewählten Sprache', $7, $8, $9, $10, $11, $12)
             RETURNING {COLUMNS}"
        ),
        &[
            p_int(new.user),
            new.username.into(),
            new.title.into(),
            new.series_url.into(),
            new.source.into(),
            new.media_type.into(),
            new.language.into(),
            new.subtitle_language.into(),
            new.provider.into(),
            status.into(),
            random_hex().into(),
            p_json(new.library),
        ],
    )?;
    Ok(read(&rows).into_iter().next().map_or(Added::LimitReached, Added::Stored))
}

/// Approve (or retry) a pending, failed or partial request.
pub fn schedule(id: i64, decided_by: &str) -> R<Option<Request>> {
    db::execute(
        "UPDATE requests SET
            submission_key = CASE WHEN queue_id IS NULL THEN submission_key ELSE $3 END,
            preparation_complete = CASE WHEN queue_id IS NULL THEN preparation_complete ELSE false END,
            queue_id = NULL, status = 'ready', decided_by = $2, decided_at = now(),
            attempt_count = 0, next_attempt_at = NULL, lease_until = NULL, error = NULL
         WHERE id = $1 AND status IN ('pending','failed','partial')",
        &[p_int(id), decided_by.into(), random_hex().into()],
    )?;
    get(id)
}

pub fn reject(id: i64, reason: &str, decided_by: &str) -> R<bool> {
    Ok(db::execute(
        "UPDATE requests SET status = 'rejected', error = $2, decided_by = $3, decided_at = now(), queue_id = NULL
         WHERE id = $1 AND status IN ('pending','failed')",
        &[p_int(id), reason.into(), decided_by.into()],
    )? > 0)
}

pub enum Withdraw {
    NotFound,
    NotPending,
    Withdrawn,
}

pub fn withdraw(id: i64, user: i64, username: &str) -> R<Withdraw> {
    let Some(current) = get(id)?.filter(|r| r.user_id == user) else { return Ok(Withdraw::NotFound) };
    if current.status != "pending" {
        return Ok(Withdraw::NotPending);
    }
    let changed = db::execute(
        "UPDATE requests SET status = 'withdrawn', decided_by = $2, decided_at = now() WHERE id = $1 AND status = 'pending'",
        &[p_int(id), username.into()],
    )?;
    Ok(if changed > 0 { Withdraw::Withdrawn } else { Withdraw::NotPending })
}

/// Requests the worker may take now: ready and due, or processing with an expired lease.
pub fn due(limit: i64) -> R<Vec<i64>> {
    let rows = db::query(
        "SELECT id FROM requests
         WHERE (status = 'ready' AND (next_attempt_at IS NULL OR next_attempt_at <= now()))
            OR (status = 'processing' AND lease_until < now())
         ORDER BY id LIMIT $1",
        &[p_int(limit)],
    )?;
    Ok((0..rows.len()).map(|i| int(&rows, i, "id")).collect())
}

/// Seconds until the next retry is due, if any request waits for one.
pub fn next_retry_seconds() -> R<Option<i64>> {
    let rows = db::query(
        "SELECT greatest(0, ceil(extract(epoch FROM min(next_attempt_at) - now())))::bigint AS s
         FROM requests WHERE status = 'ready' AND next_attempt_at IS NOT NULL",
        &[],
    )?;
    Ok(opt_int(&rows, 0, "s"))
}

pub fn claim(id: i64) -> R<bool> {
    Ok(db::execute(
        &format!(
            "UPDATE requests SET status = 'processing', attempt_count = attempt_count + 1, next_attempt_at = NULL,
                error = NULL, lease_until = now() + {LEASE}
             WHERE id = $1 AND ((status = 'ready' AND (next_attempt_at IS NULL OR next_attempt_at <= now()))
                OR (status = 'processing' AND lease_until < now()))"
        ),
        &[p_int(id)],
    )? > 0)
}

pub fn update_plan(id: i64, title: &str, media_type: &str, label: &str, episodes: &[Item], unavailable: usize) -> R<bool> {
    Ok(db::execute(
        "UPDATE requests SET title = $2, media_type = $3, selection_label = $4, episodes = $5,
            unavailable_count = $6, preparation_complete = true
         WHERE id = $1 AND status = 'processing'",
        &[
            p_int(id),
            title.into(),
            media_type.into(),
            label.into(),
            p_json(&serde_json::to_value(episodes).unwrap_or(Value::Array(Vec::new()))),
            p_int(unavailable as i64),
        ],
    )? > 0)
}

pub fn mark_queued(id: i64, queue_id: Option<i64>, decided_by: &str, warning: Option<&str>) -> R<()> {
    db::execute(
        "UPDATE requests SET status = 'queued', queue_id = $2, decided_by = $3, decided_at = now(), error = $4, lease_until = NULL
         WHERE id = $1",
        &[p_int(id), queue_id.into(), decided_by.into(), warning.into()],
    )?;
    Ok(())
}

pub fn mark_available(id: i64, decided_by: &str) -> R<()> {
    db::execute(
        "UPDATE requests SET status = 'available', queue_id = NULL, decided_by = $2, decided_at = now(), error = NULL, lease_until = NULL
         WHERE id = $1",
        &[p_int(id), decided_by.into()],
    )?;
    Ok(())
}

/// A retryable failure waits 5 s, 10 s, 20 s … (at most 5 min) for at most five attempts.
pub fn record_failure(id: i64, error: &str, retry: bool) -> R<()> {
    db::execute(
        &format!(
            "UPDATE requests SET
                status = CASE WHEN $3 AND attempt_count < {MAX_ATTEMPTS} THEN 'ready' ELSE 'failed' END,
                next_attempt_at = CASE WHEN $3 AND attempt_count < {MAX_ATTEMPTS}
                    THEN now() + make_interval(secs => least(300, 5 * power(2, greatest(attempt_count - 1, 0)))) ELSE NULL END,
                error = $2, lease_until = NULL
             WHERE id = $1 AND status = 'processing'"
        ),
        &[p_int(id), error.into(), retry.into()],
    )?;
    Ok(())
}

/// `(id, queue id, unavailable count)` of every request the Downloader is working on.
pub fn queued(user: Option<i64>) -> R<Vec<(i64, i64, i64)>> {
    let rows = db::query(
        "SELECT id, queue_id, unavailable_count FROM requests
         WHERE status = 'queued' AND queue_id IS NOT NULL AND ($1::bigint IS NULL OR user_id = $1)
         ORDER BY id DESC LIMIT 500",
        &[user.into()],
    )?;
    Ok((0..rows.len())
        .map(|i| (int(&rows, i, "id"), int(&rows, i, "queue_id"), int(&rows, i, "unavailable_count")))
        .collect())
}

/// Moves queued requests to their final state once the Downloader finished their job.
pub fn sync_states(states: &[(i64, String)], user: Option<i64>) -> R<()> {
    for (id, queue_id, unavailable) in queued(user)? {
        let Some((_, state)) = states.iter().find(|(q, _)| *q == queue_id) else { continue };
        let (status, error): (&str, Option<String>) = match state.as_str() {
            "completed" if unavailable > 0 => ("partial", Some(format!("{unavailable} Inhalte fehlen weiterhin in der gewählten Sprache."))),
            "completed" => ("completed", None),
            "partial" => ("partial", Some("Der Downloader hat den Download nur teilweise abgeschlossen.".into())),
            "failed" => ("failed", Some("Der Downloader konnte den Download nicht abschließen.".into())),
            "cancelled" => ("cancelled", Some("Der Download wurde außerhalb von Fliks abgebrochen.".into())),
            _ => continue,
        };
        db::execute(
            "UPDATE requests SET status = $2, error = $3 WHERE id = $1 AND status = 'queued'",
            &[p_int(id), status.into(), error.into()],
        )?;
    }
    Ok(())
}
