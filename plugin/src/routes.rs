//! The plugin's HTTP API under `/api/plugins/aniworld.requests/`, used by the request page.

use crate::client::{Downloader, valid_base_url};
use crate::config::{self, Config};
use crate::error::{AppError, R, bad_request, err, not_found};
use crate::library::Library;
use crate::sources::{self, Source, normalize_type};
use crate::store::{self, Added, NewRequest, Withdraw};
use crate::util::{normalize_url, random_hex, read_str, safe_text};
use crate::{downloads, grants, plan, relevance, worker};
use fliks_plugin_sdk::db::{self, Param};
use fliks_plugin_sdk::router::{Request, Response, Router};
use fliks_plugin_sdk::rt;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub const APP_JS: &str = include_str!("../web/app.js");
pub const PAGE_HTML: &str = include_str!("../web/page.html");

type Handler = fn(&Request) -> Result<Response, String>;

macro_rules! handler {
    ($f:path) => {{
        fn wrapped(r: &Request) -> Result<Response, String> {
            Ok(match $f(r) {
                Ok(response) => response,
                Err(e) => e.response(),
            })
        }
        wrapped as Handler
    }};
}

/// `(method, path, handler)`; the same list as `routes` in plugin.template.json.
pub fn table() -> Vec<(&'static str, &'static str, Handler)> {
    vec![
        ("GET", "/ui/app.js", handler!(ui_script)),
        ("GET", "/ui/page.html", handler!(ui_page)),
        ("GET", "/status", handler!(status)),
        ("GET", "/sources", handler!(list_sources)),
        ("GET", "/discover", handler!(discover)),
        ("GET", "/search", handler!(search)),
        ("GET", "/image", handler!(image)),
        ("POST", "/requests/plan", handler!(plan_request)),
        ("POST", "/requests/automatic", handler!(submit)),
        ("GET", "/requests/mine", handler!(mine)),
        ("GET", "/requests/progress", handler!(progress)),
        ("DELETE", "/requests/:id", handler!(withdraw)),
        ("GET", "/downloads/mine", handler!(downloads_mine)),
        ("POST", "/downloads/:id/preview", handler!(downloads_preview)),
        ("POST", "/downloads/delete", handler!(downloads_delete)),
        ("GET", "/downloads/deletions", handler!(downloads_deletions)),
        ("GET", "/admin/requests", handler!(admin_requests)),
        ("POST", "/admin/requests/:id/approve", handler!(admin_approve)),
        ("POST", "/admin/requests/:id/reject", handler!(admin_reject)),
        ("POST", "/admin/test", handler!(admin_test)),
        ("GET", "/admin/downloads", handler!(admin_downloads)),
        ("POST", "/admin/downloads/:id/preview", handler!(admin_downloads_preview)),
        ("POST", "/admin/downloads/delete", handler!(admin_downloads_delete)),
    ]
}

pub static ROUTER: LazyLock<Router> =
    LazyLock::new(|| table().into_iter().fold(Router::new(), |r, (m, p, h)| r.route(m, p, h)));

fn user(r: &Request) -> R<u32> {
    r.user().ok_or_else(|| err(401, "Nicht angemeldet."))
}

fn body(r: &Request) -> R<Value> {
    if r.body.is_empty() {
        return Ok(json!({}));
    }
    r.json::<Value>().map_err(|_| bad_request("Ungültige Anfrage."))
}

fn id_param(r: &Request) -> R<i64> {
    r.param("id").and_then(|v| v.parse().ok()).filter(|v| *v > 0).ok_or_else(not_found)
}

fn ok(value: &Value) -> R<Response> {
    Ok(Response::json(200, value))
}

fn downloader(config: &Config) -> R<Downloader> {
    Downloader::new(config)
}

fn maintenance(config: &Config) -> AppError {
    err(503, safe_text(&config.maintenance_message, 500, "Anfragen sind derzeit deaktiviert."))
}

fn ui_script(_: &Request) -> R<Response> {
    Ok(Response::empty(200)
        .with_header("content-type", "text/javascript; charset=utf-8")
        .with_body(APP_JS.as_bytes().to_vec()))
}

fn ui_page(_: &Request) -> R<Response> {
    Ok(Response::empty(200)
        .with_header("content-type", "text/html; charset=utf-8")
        .with_body(PAGE_HTML.as_bytes().to_vec()))
}

fn status(_: &Request) -> R<Response> {
    let config = config::load();
    ok(&json!({
        "configured": valid_base_url(&config.url) && !config.api_key.is_empty(),
        "mode": if config.auto_approve { "automatic" } else { "approval" },
        "maintenance": config.maintenance,
        "maintenanceMessage": if config.maintenance { safe_text(&config.maintenance_message, 500, "Anfragen sind derzeit deaktiviert.") } else { String::new() },
        "defaultLanguage": config.default_language,
        "defaultProvider": config.default_provider,
        "maxSearchSources": config.max_search_sources,
        "categories": [{ "id": "video", "label": "Serien & Filme", "media_types": ["movie", "series"] }],
    }))
}

fn allowed_sources(config: &Config) -> R<Vec<Source>> {
    let dl = downloader(config)?;
    rt::block_on(sources::allowed(&dl, config))
}

fn list_sources(_: &Request) -> R<Response> {
    let config = config::load();
    ok(&json!({ "sources": allowed_sources(&config)? }))
}

/// `video` (films and series), `movie` or `series`.
fn category_types(value: Option<&str>) -> R<Vec<String>> {
    match value.unwrap_or("video").trim().to_lowercase().as_str() {
        "video" | "" => Ok(vec!["movie".into(), "series".into()]),
        other => normalize_type(other).map(|t| vec![t.to_owned()]).ok_or_else(|| bad_request("Ungültige Kategorie.")),
    }
}

fn discover(r: &Request) -> R<Response> {
    let user = user(r)?;
    let config = config::load();
    let types = category_types(r.query("mediaType"))?;
    let wanted = r.query("source").unwrap_or("all").trim().to_lowercase();
    let dl = downloader(&config)?;
    let list: Vec<Source> = rt::block_on(sources::allowed(&dl, &config))?
        .into_iter()
        .filter(|s| s.media_types.iter().any(|t| types.contains(t)) && (wanted == "all" || s.id == wanted))
        .collect();
    let mut sections = Vec::new();
    for source in list {
        let mut items: Vec<Value> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut granted: Vec<String> = Vec::new();
        for path in &source.browse_paths {
            let data = match rt::block_on(dl.send(
                fliks_plugin_sdk::bindings::wasi::http::types::Method::Get,
                path,
                None,
                crate::client::SEARCH_TIMEOUT,
            )) {
                Ok(data) => data,
                Err(e) => {
                    errors.push(e.message);
                    continue;
                }
            };
            let Some(values) = data.get("results").and_then(Value::as_array) else {
                errors.push("Die Quelle hat keine gültige Inhaltsliste geliefert.".into());
                continue;
            };
            for value in values.iter().filter(|v| v.is_object()) {
                if read_str(value, "title", 300).is_empty() && read_str(value, "name", 300).is_empty() {
                    continue;
                }
                let mut kind = read_str(value, "media_type", 20);
                kind = normalize_type(&kind).unwrap_or("").to_owned();
                if kind.is_empty() && source.media_types.len() == 1 {
                    kind = source.media_types[0].clone();
                }
                if !kind.is_empty() && (!types.contains(&kind) || !source.media_types.contains(&kind)) {
                    continue;
                }
                let Some(url) = normalize_url(&read_str(value, "url", 2048)) else { continue };
                if items.iter().any(|i| i["url"] == url) {
                    continue;
                }
                let mut fields = value.as_object().cloned().unwrap_or_default();
                fields.insert("source".into(), json!(source.id));
                fields.insert("source_label".into(), json!(source.label));
                fields.insert("media_type".into(), json!(kind));
                fields.insert("url".into(), json!(url));
                granted.push(url);
                items.push(Value::Object(fields));
            }
        }
        items.truncate(18);
        granted.truncate(18);
        grants::grant(user, &source.id, &granted)?;
        errors.dedup();
        sections.push(json!({
            "source": source.id,
            "label": source.label,
            "items": items,
            "error": if errors.is_empty() { Value::Null } else { Value::String(errors.join(" ")) },
        }));
    }
    ok(&json!({ "sections": sections }))
}

fn search(r: &Request) -> R<Response> {
    let user = user(r)?;
    let config = config::load();
    let query = r.query("query").unwrap_or("").trim().to_owned();
    if !(2..=120).contains(&query.chars().count()) || query.chars().any(char::is_control) {
        return Err(bad_request("Der Suchbegriff ist ungültig."));
    }
    let types = category_types(r.query("mediaType"))?;
    let wanted = r.query("source").unwrap_or("all").trim().to_lowercase();
    let dl = downloader(&config)?;
    let list: Vec<Source> = rt::block_on(sources::allowed(&dl, &config))?
        .into_iter()
        .filter(|s| s.media_types.iter().any(|t| types.contains(t)) && (wanted == "all" || s.id == wanted))
        .collect();
    if list.is_empty() {
        return Err(bad_request("Die ausgewählte Quelle ist für diesen Medientyp nicht freigegeben oder deaktiviert."));
    }
    let width = config.max_search_sources.clamp(1, 32) as usize;
    let mut groups = Vec::new();
    for chunk in list.chunks(width) {
        let answers = rt::block_on(rt::join_all(chunk.iter().map(|s| dl.search(&query, &s.id))));
        for (source, answer) in chunk.iter().zip(answers) {
            let source_types: Vec<String> = source.media_types.iter().filter(|t| types.contains(t)).cloned().collect();
            let filtered = answer.and_then(|data| {
                relevance::filter(&data, &query, &source.id, &source_types).map_err(|m| err(502, m))
            });
            match filtered {
                Ok(data) => {
                    grants::grant_from_json(user, &source.id, &data)?;
                    groups.push(json!({ "source": source.id, "label": source.label, "data": data, "error": null }));
                }
                Err(e) => groups.push(json!({ "source": source.id, "label": source.label, "data": null, "error": e.message })),
            }
        }
    }
    ok(&json!({ "groups": groups }))
}

fn image(r: &Request) -> R<Response> {
    let config = config::load();
    let poster = r.query("url").unwrap_or("").trim().to_owned();
    if poster.is_empty() || poster.len() > 4096 {
        return Err(bad_request("Ungültige Bildadresse."));
    }
    let (bytes, kind) = downloader(&config)?.image(&poster)?;
    Ok(Response::empty(200)
        .with_header("content-type", &kind)
        .with_header("cache-control", "private, max-age=86400")
        .with_body(bytes))
}

/// The fields of a plan or submit body, trimmed and checked like before.
struct Input {
    title: String,
    series_url: String,
    source: String,
    media_type: String,
    language: String,
    provider: String,
    subtitle: String,
    plan_token: String,
    library: Library,
    username: String,
}

fn input(r: &Request, require_options: bool) -> R<Input> {
    let b = body(r)?;
    let text = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let subtitle = match text("subtitleLanguage").to_lowercase() {
        s if s.is_empty() => "none".to_owned(),
        s => s,
    };
    let input = Input {
        title: text("title"),
        series_url: text("seriesUrl"),
        source: text("source").to_lowercase(),
        media_type: normalize_type(&text("mediaType")).unwrap_or("").to_owned(),
        language: text("language"),
        provider: text("provider"),
        subtitle,
        plan_token: text("planToken"),
        library: Library::parse(b.get("library").unwrap_or(&Value::Null)),
        username: safe_text(&text("username"), 100, ""),
    };
    if input.subtitle != "none" && input.subtitle != "deu" {
        return Err(bad_request("Untertitel müssen 'none' oder 'deu' sein."));
    }
    if input.subtitle != "none" && !(input.source == "zdf" || input.source == "sto" && input.media_type == "series") {
        return Err(bad_request("Zusätzliche Untertitel sind hier nur für SerienStream-Serien und ZDF verfügbar."));
    }
    if input.media_type.is_empty() {
        return Err(bad_request("Ungültige Kategorie."));
    }
    if input.title.is_empty()
        || input.series_url.is_empty()
        || input.source.is_empty()
        || (require_options && (input.language.is_empty() || input.provider.is_empty()))
    {
        return Err(bad_request(if require_options {
            "Titel, URL, Quelle, Sprache und Provider werden benötigt."
        } else {
            "Titel, URL und Quelle werden benötigt."
        }));
    }
    if input.title.chars().count() > 300
        || input.source.len() > 80
        || input.language.chars().count() > 100
        || input.provider.chars().count() > 100
        || input.plan_token.len() > 128
    {
        return Err(bad_request("Die Anfrage enthält ungültige Werte."));
    }
    let Some(url) = normalize_url(&input.series_url) else { return Err(bad_request("Die Anfrage enthält ungültige Werte.")) };
    Ok(Input { series_url: url, ..input })
}

fn require_grant(user: u32, input: &Input) -> R<()> {
    if grants::is_granted(user, &input.series_url, &input.source)? {
        Ok(())
    } else {
        Err(bad_request("Bitte den Titel erneut über die Suche öffnen."))
    }
}

fn plan_request(r: &Request) -> R<Response> {
    let user = user(r)?;
    let input = input(r, false)?;
    let config = config::load();
    let dl = downloader(&config)?;
    rt::block_on(sources::require(&dl, &config, &input.source, &input.media_type))?;
    require_grant(user, &input)?;
    let built = rt::block_on(plan::build(&dl, &input.series_url, &input.title, &input.subtitle, &input.library, false))?;
    let token = random_hex();
    db::execute(
        "INSERT INTO plan_tokens (token, user_id, source, url, subtitle_language, media_type, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, now() + interval '5 minutes')",
        &[
            token.as_str().into(),
            Param::Int(user.into()),
            input.source.as_str().into(),
            input.series_url.as_str().into(),
            input.subtitle.as_str().into(),
            (if built.is_movie { "movie" } else { "series" }).into(),
        ],
    )?;
    ok(&built.to_json(&token, &config.default_language))
}

fn submit(r: &Request) -> R<Response> {
    let user = user(r)?;
    let input = input(r, true)?;
    let config = config::load();
    if config.maintenance {
        return Err(maintenance(&config));
    }
    if !config.source_allowed(&input.source) {
        return Err(bad_request("Die angegebene Quelle ist nicht freigegeben oder deaktiviert."));
    }
    require_grant(user, &input)?;
    // A shown plan is advisory (the request covers new episodes too), but it must be this user's.
    if !input.plan_token.is_empty() {
        let used = db::execute(
            "DELETE FROM plan_tokens WHERE token = $1 AND user_id = $2 AND source = $3 AND url = $4
             AND subtitle_language = $5 AND expires_at > now()",
            &[
                input.plan_token.as_str().into(),
                Param::Int(user.into()),
                input.source.as_str().into(),
                input.series_url.as_str().into(),
                input.subtitle.as_str().into(),
            ],
        )?;
        if used == 0 {
            return Err(bad_request("Die Vorschau ist abgelaufen. Bitte den Titel schließen und erneut öffnen."));
        }
    }
    let library = input.library.to_json();
    let username = if input.username.is_empty() { format!("Benutzer {user}") } else { input.username.clone() };
    let added = store::add(
        &NewRequest {
            user: user.into(),
            username: &username,
            title: &input.title,
            series_url: &input.series_url,
            source: &input.source,
            media_type: &input.media_type,
            language: &input.language,
            subtitle_language: &input.subtitle,
            provider: &input.provider,
            library: &library,
        },
        if config.auto_approve { "ready" } else { "pending" },
        config.max_pending,
    )?;
    match added {
        Added::Stored(request) => {
            if request.status == "ready" {
                worker::schedule_process(0);
            }
            Ok(Response::json(202, &request.to_json()))
        }
        Added::Duplicate(request) => Ok(Response::json(
            409,
            &json!({ "error": "Dieser Titel ist in dieser Sprache bereits angefragt.", "request": request.to_json() }),
        )),
        Added::LimitReached => Err(err(
            429,
            format!("Du hast bereits {} offene Anfragen. Bitte warte, bis eine davon erledigt ist.", config.max_pending),
        )),
    }
}

fn mine(r: &Request) -> R<Response> {
    let user = user(r)?;
    let list: Vec<Value> = store::list_for_user(user.into(), 100)?.iter().map(store::Request::to_json).collect();
    ok(&Value::Array(list))
}

fn progress(r: &Request) -> R<Response> {
    let user = user(r)?;
    ok(&json!({ "items": worker::sync(Some(user.into()))? }))
}

fn withdraw(r: &Request) -> R<Response> {
    let user = user(r)?;
    let id = id_param(r)?;
    match store::withdraw(id, user.into(), &format!("Benutzer {user}"))? {
        Withdraw::NotFound => Err(not_found()),
        Withdraw::NotPending => Err(err(409, "Nur noch nicht freigegebene Anfragen können zurückgezogen werden.")),
        Withdraw::Withdrawn => Ok(Response::empty(204)),
    }
}

fn downloads_mine(r: &Request) -> R<Response> {
    ok(&downloads::list(user(r)?.into(), false)?)
}

fn downloads_preview(r: &Request) -> R<Response> {
    let key = r.param("id").unwrap_or_default();
    ok(&downloads::preview(user(r)?.into(), false, &key)?)
}

fn delete_token(r: &Request) -> R<String> {
    let b = body(r)?;
    b.get("token").and_then(Value::as_str).map(str::to_owned).filter(|t| !t.is_empty()).ok_or_else(|| bad_request("Ungültige Löschvorschau."))
}

fn downloads_delete(r: &Request) -> R<Response> {
    let token = delete_token(r)?;
    Ok(Response::json(202, &downloads::start_delete(user(r)?.into(), false, &token)?))
}

fn downloads_deletions(r: &Request) -> R<Response> {
    ok(&downloads::deletions(user(r)?.into())?)
}

fn admin_requests(_: &Request) -> R<Response> {
    let list: Vec<Value> = store::list_all(500)?.iter().map(store::Request::to_json).collect();
    ok(&Value::Array(list))
}

fn admin_approve(r: &Request) -> R<Response> {
    let user = user(r)?;
    let config = config::load();
    if config.maintenance {
        return Err(maintenance(&config));
    }
    let id = id_param(r)?;
    let request = store::schedule(id, &format!("Admin {user}"))?.ok_or_else(not_found)?;
    if request.status != "ready" {
        return Err(err(409, "Diese Anfrage kann nicht mehr freigegeben werden."));
    }
    worker::schedule_process(0);
    ok(&request.to_json())
}

fn admin_reject(r: &Request) -> R<Response> {
    let user = user(r)?;
    let id = id_param(r)?;
    let b = body(r)?;
    let reason = safe_text(b.get("reason").and_then(Value::as_str).unwrap_or(""), 500, "Vom Administrator abgelehnt.");
    if !store::reject(id, &reason, &format!("Admin {user}"))? {
        return Err(err(409, "Diese Anfrage kann nicht mehr abgelehnt werden."));
    }
    ok(&json!({ "ok": true }))
}

fn admin_test(_: &Request) -> R<Response> {
    let config = config::load();
    Downloader::forget_cache();
    let result = downloader(&config).and_then(|dl| rt::block_on(dl.get("api/ping")));
    ok(&match result {
        Ok(identity) => json!({
            "ok": true,
            "version": read_str(&identity, "version", 50),
            "scope": read_str(&identity, "scope", 20).to_lowercase(),
        }),
        Err(e) => json!({ "ok": false, "error": e.message }),
    })
}

fn admin_downloads(r: &Request) -> R<Response> {
    ok(&downloads::list(user(r)?.into(), true)?)
}

fn admin_downloads_preview(r: &Request) -> R<Response> {
    let key = r.param("id").unwrap_or_default();
    ok(&downloads::preview(user(r)?.into(), true, &key)?)
}

fn admin_downloads_delete(r: &Request) -> R<Response> {
    let token = delete_token(r)?;
    Ok(Response::json(202, &downloads::start_delete(user(r)?.into(), true, &token)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every route the plugin serves is declared in the manifest with a policy, and vice versa.
    #[test]
    fn manifest_routes_match() {
        let manifest: Value = serde_json::from_str(include_str!("../plugin.template.json")).unwrap();
        let declared: Vec<(String, String)> = manifest["routes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["method"].as_str().unwrap().to_owned(), r["path"].as_str().unwrap().to_owned()))
            .collect();
        let served: Vec<(String, String)> = table().iter().map(|(m, p, _)| ((*m).to_owned(), (*p).to_owned())).collect();
        assert_eq!(declared, served);
        for route in manifest["routes"].as_array().unwrap() {
            let policy = route["policy"].as_str().unwrap();
            let admin = route["path"].as_str().unwrap().starts_with("/admin/");
            assert_eq!(policy == "manage:plugin:aniworld.requests:admin", admin, "{route}");
        }
    }
}
