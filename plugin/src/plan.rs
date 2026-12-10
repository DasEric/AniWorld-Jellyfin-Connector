//! The download plan of a title: every available episode or film, which of them Fliks already
//! holds in each language, and which are missing with the hosters offering them.

use crate::client::{Downloader, SEARCH_TIMEOUT};
use crate::error::{R, err};
use crate::library::Library;
use crate::util::{enc, normalize_url, read_bool, read_int, read_str};
use fliks_plugin_sdk::bindings::wasi::http::types::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const MAX_EPISODES: usize = 20_000;
const PROVIDER_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub url: String,
    pub language: String,
    pub provider: String,
    pub media_type: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub custom_path_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub target_root: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Variant {
    pub available: usize,
    pub existing: usize,
    pub unavailable: usize,
    pub items: Vec<Item>,
    pub providers: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub title: String,
    pub description: String,
    pub is_movie: bool,
    pub total: usize,
    pub languages: Vec<String>,
    /// Kept in `languages` order; looked up case-insensitively.
    pub variants: Vec<(String, Variant)>,
}

pub struct Target {
    url: String,
    season: Option<i64>,
    episode: Option<i64>,
    is_movie: bool,
}

pub fn options_changed() -> crate::error::AppError {
    err(400, "Die gewählte Sprache oder der Provider ist nicht mehr verfügbar. Bitte die Auswahl neu öffnen.")
}

pub fn no_provider() -> crate::error::AppError {
    err(502, "Für die fehlenden Inhalte ist aktuell kein Download-Provider verfügbar.")
}

fn invalid_seasons() -> crate::error::AppError {
    err(502, "Der Downloader hat eine unvollständige oder ungültige Staffelliste geliefert. Es wurde nichts eingereiht.")
}

fn invalid_episodes() -> crate::error::AppError {
    err(502, "Der Downloader hat eine unvollständige oder ungültige Episodenliste geliefert. Es wurde nichts eingereiht.")
}

impl Plan {
    pub fn variant(&self, language: &str) -> Option<&Variant> {
        self.variants.iter().find(|(l, _)| l.eq_ignore_ascii_case(language)).map(|(_, v)| v)
    }

    pub fn all_missing(&self) -> Vec<&Item> {
        let mut seen = std::collections::HashSet::new();
        self.variants
            .iter()
            .flat_map(|(_, v)| v.items.iter())
            .filter(|i| seen.insert(i.url.clone()))
            .collect()
    }

    /// The plan's answer for the page (`Requests/Plan`).
    pub fn to_json(&self, plan_token: &str, preferred: &str) -> Value {
        let mut providers = Map::new();
        let mut coverage = Map::new();
        for (language, v) in &self.variants {
            providers.insert(language.clone(), json!(v.providers));
            coverage.insert(
                language.clone(),
                json!({
                    "available_count": v.available,
                    "existing_count": v.existing,
                    "missing_count": v.items.len(),
                    "unavailable_count": v.unavailable,
                }),
            );
        }
        let missing = self.all_missing().len();
        let chosen = self.variant(preferred);
        json!({
            "title": self.title,
            "description": self.description,
            "is_movie": self.is_movie,
            "total_count": self.total,
            "existing_count": chosen.map_or(0, |v| v.existing),
            "missing_count": missing,
            "selection_label": format!("{missing} fehlende Inhalte"),
            "languages": self.languages,
            "providers": providers,
            "coverage": coverage,
            "plan_token": plan_token,
            "unavailable_count": chosen.map_or(0, |v| v.unavailable),
        })
    }
}

/// `{providers: {lang: [names]}}` or a flat `{lang: [names]}`; at most 32 of each.
pub fn read_provider_options(response: &Value) -> Vec<(String, Vec<String>)> {
    let root = match response.get("providers") {
        Some(Value::Object(_)) => &response["providers"],
        Some(_) => return Vec::new(),
        None => response,
    };
    let Some(map) = root.as_object() else { return Vec::new() };
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (key, value) in map.iter().take(32) {
        let language = key.trim().to_owned();
        if language.is_empty() || language.chars().count() > 100 || language.chars().any(char::is_control) {
            continue;
        }
        let Some(list) = value.as_array() else { continue };
        let mut names: Vec<String> = Vec::new();
        for name in list.iter().filter_map(Value::as_str) {
            let name = name.trim();
            if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
                continue;
            }
            if !names.iter().any(|n| n.eq_ignore_ascii_case(name)) && names.len() < 32 {
                names.push(name.to_owned());
            }
        }
        if !names.is_empty() && !out.iter().any(|(l, _)| l.eq_ignore_ascii_case(&language)) {
            out.push((language, names));
        }
    }
    out
}

fn parse_episodes(response: &Value, fallback_season: Option<i64>) -> R<Vec<(String, Option<i64>, Option<i64>)>> {
    let list = response.get("episodes").and_then(Value::as_array).ok_or_else(invalid_episodes)?;
    let mut out = Vec::with_capacity(list.len());
    let mut seen = std::collections::HashSet::new();
    for episode in list {
        let url = episode.get("url").and_then(Value::as_str).and_then(normalize_url).ok_or_else(invalid_episodes)?;
        if !seen.insert(url.clone()) {
            return Err(invalid_episodes());
        }
        let season = read_int(episode, "season_number").or(fallback_season);
        out.push((url, season, read_int(episode, "episode_number")));
    }
    Ok(out)
}

async fn fetch_episodes(dl: &Downloader, season_url: &str, series_url: &str, season: Option<i64>, expected: Option<i64>) -> R<Vec<(String, Option<i64>, Option<i64>)>> {
    let path = format!("api/episodes?url={}&series_url={}", enc(season_url), enc(series_url));
    let mut actual = 0;
    for attempt in 0..2 {
        let response = dl.get(&path).await?;
        match parse_episodes(&response, season) {
            Ok(episodes) => {
                actual = episodes.len();
                if expected.is_none_or(|e| e <= 0 || actual as i64 >= e) {
                    return Ok(episodes);
                }
            }
            Err(e) if attempt == 1 => return Err(e),
            Err(_) => {}
        }
    }
    Err(err(
        502,
        format!(
            "Der Downloader hat nur {actual} von {} erwarteten Episoden geliefert. Es wurde nichts eingereiht; bitte erneut versuchen.",
            expected.unwrap_or_default()
        ),
    ))
}

async fn provider_options(dl: &Downloader, episode_url: &str, refresh: bool) -> R<Vec<(String, Vec<String>)>> {
    let mut path = format!("api/providers?url={}&cache=1", enc(episode_url));
    if refresh {
        path.push_str("&refresh=1");
    }
    let response = dl
        .send(Method::Get, &path, None, SEARCH_TIMEOUT)
        .await
        .map_err(|_| err(502, "Der Downloader konnte die verfügbaren Download-Provider nicht ermitteln."))?;
    let options = read_provider_options(&response);
    if options.is_empty() {
        return Err(no_provider());
    }
    Ok(options)
}

/// Builds the plan. Without `language` every language variant is returned.
pub async fn build(dl: &Downloader, series_url: &str, fallback_title: &str, subtitle: &str, library: &Library, refresh: bool) -> R<Plan> {
    let detail_path = format!("api/series?url={}", enc(series_url));
    let seasons_path = format!("api/seasons?url={}", enc(series_url));
    let (detail, seasons) = futures_join(dl.get(&detail_path), dl.get(&seasons_path)).await;
    let (detail, seasons) = (detail?, seasons?);
    let seasons = seasons.get("seasons").and_then(Value::as_array).ok_or_else(invalid_seasons)?;
    if seasons.is_empty() || seasons.len() > 1000 {
        return Err(invalid_seasons());
    }
    let mut title = read_str(&detail, "title", 300);
    if title.is_empty() {
        title = fallback_title.to_owned();
    }
    let explicit_movie = read_bool(&detail, "is_movie");
    let mut targets: Vec<Target> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for season in seasons {
        let season_url = season.get("url").and_then(Value::as_str).and_then(normalize_url).ok_or_else(invalid_seasons)?;
        let is_movie = read_bool(season, "are_movies").or(explicit_movie).ok_or_else(|| {
            err(409, "Der Inhaltstyp ist unbekannt. Bitte die Quelle prüfen; es wurde kein Downloadziel geraten.")
        })?;
        let number = read_int(season, "season_number");
        let expected = match season.get("episode_count") {
            Some(Value::Number(n)) if n.as_i64().is_some_and(|n| n < 0) => return Err(invalid_seasons()),
            _ => read_int(season, "episode_count"),
        };
        for (url, s, e) in fetch_episodes(dl, &season_url, series_url, number, expected).await? {
            if !seen.insert(url.clone()) {
                return Err(invalid_seasons());
            }
            if !is_movie && (s.is_none_or(|s| s < 0) || e.is_none_or(|e| e <= 0)) {
                return Err(invalid_seasons());
            }
            if targets.len() >= MAX_EPISODES {
                return Err(err(400, format!("Bitte höchstens {MAX_EPISODES} Inhalte gleichzeitig auswählen.")));
            }
            targets.push(Target { url, season: s, episode: e, is_movie });
        }
    }
    if targets.is_empty() {
        return Err(err(404, "Keine verfügbaren Inhalte gefunden."));
    }

    // Provider options per episode, four at a time. An upstream error is no proof that an
    // episode lacks a language, so the whole preparation fails and is retried instead.
    let mut offers: Vec<Vec<(String, Vec<String>)>> = Vec::with_capacity(targets.len());
    for chunk in targets.chunks(PROVIDER_CONCURRENCY) {
        let futures: Vec<_> = chunk.iter().map(|t| provider_options(dl, &t.url, refresh)).collect();
        for result in fliks_plugin_sdk::rt::join_all(futures).await {
            offers.push(result?);
        }
    }

    let mut languages: Vec<String> = Vec::new();
    for offer in &offers {
        for (language, _) in offer {
            if !languages.iter().any(|l| l.eq_ignore_ascii_case(language)) {
                languages.push(language.clone());
            }
        }
    }
    languages.sort_by_key(|l| l.to_lowercase());

    // Only a single film can be matched against a Fliks film; films inside a series
    // (a franchise's movie season) are never assumed present.
    let single_movie = targets.len() == 1 && targets[0].is_movie;
    let mut variants = Vec::new();
    for language in &languages {
        let present = library.episodes_in(language, subtitle);
        let movie_present = single_movie && library.movie_exists(language, subtitle);
        let mut v = Variant::default();
        let mut common: Option<Vec<String>> = None;
        for (index, target) in targets.iter().enumerate() {
            let exists = if target.is_movie {
                movie_present
            } else {
                present.contains(&(target.season.unwrap_or(-1), target.episode.unwrap_or(-1)))
            };
            let option = offers[index].iter().find(|(l, _)| l.eq_ignore_ascii_case(language));
            if option.is_some() {
                v.available += 1;
            }
            if exists {
                v.existing += 1;
                continue;
            }
            let Some((offered_language, names)) = option else {
                v.unavailable += 1;
                continue;
            };
            common = Some(match common {
                None => names.clone(),
                Some(c) => c.into_iter().filter(|p| names.iter().any(|n| n.eq_ignore_ascii_case(p))).collect(),
            });
            v.items.push(Item {
                url: target.url.clone(),
                language: offered_language.clone(),
                provider: names[0].clone(),
                media_type: if target.is_movie { "movie" } else { "series" }.into(),
                custom_path_id: None,
                target_root: None,
            });
        }
        let mut providers = common.unwrap_or_default();
        providers.sort_by_key(|p| p.to_lowercase());
        if !v.items.is_empty() {
            providers.push("Automatic".into());
        }
        v.providers = providers;
        variants.push((language.clone(), v));
    }

    Ok(Plan {
        title,
        description: read_str(&detail, "description", 4000),
        is_movie: targets.iter().all(|t| t.is_movie),
        total: targets.len(),
        languages,
        variants,
    })
}

/// The missing items of one language with the chosen hoster ("Automatic" keeps each item's first).
pub fn select(plan: &Plan, language: &str, provider: &str) -> R<(Vec<Item>, String, usize)> {
    let v = plan.variant(language).ok_or_else(options_changed)?;
    let explicit = !provider.is_empty() && !provider.eq_ignore_ascii_case("Automatic");
    if explicit && !v.providers.iter().any(|p| p.eq_ignore_ascii_case(provider)) {
        return Err(options_changed());
    }
    let items: Vec<Item> = v
        .items
        .iter()
        .map(|i| Item {
            provider: if explicit { provider.to_owned() } else { i.provider.clone() },
            ..i.clone()
        })
        .collect();
    let mut label = if items.len() == 1 { "1 fehlender Inhalt".to_owned() } else { format!("{} fehlende Inhalte", items.len()) };
    if items.len() > 500 {
        label.push_str(&format!(" · {} Arbeitsabschnitte", items.len().div_ceil(500)));
    }
    Ok((items, label, v.unavailable))
}

async fn futures_join<A, B>(a: impl std::future::Future<Output = A>, b: impl std::future::Future<Output = B>) -> (A, B) {
    futures_util::future::join(a, b).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_shapes() {
        let wrapped = json!({"providers": {"German Dub": ["VOE", "voe", "Doodstream"], "": ["x"], "Bad": "VOE"}});
        assert_eq!(read_provider_options(&wrapped), vec![("German Dub".to_owned(), vec!["VOE".to_owned(), "Doodstream".to_owned()])]);
        let flat = json!({"German Sub": ["VOE"]});
        assert_eq!(read_provider_options(&flat).len(), 1);
        assert!(read_provider_options(&json!({"providers": []})).is_empty());
    }

    #[test]
    fn selects_variant() {
        let item = |u: &str| Item { url: u.into(), language: "German Dub".into(), provider: "VOE".into(), media_type: "series".into(), custom_path_id: None, target_root: None };
        let plan = Plan {
            title: "T".into(),
            description: String::new(),
            is_movie: false,
            total: 3,
            languages: vec!["German Dub".into()],
            variants: vec![("German Dub".into(), Variant { available: 3, existing: 1, unavailable: 0, items: vec![item("https://a/1"), item("https://a/2")], providers: vec!["Doodstream".into(), "VOE".into(), "Automatic".into()] })],
        };
        let (items, label, _) = select(&plan, "german dub", "Doodstream").unwrap();
        assert_eq!(items[0].provider, "Doodstream");
        assert_eq!(label, "2 fehlende Inhalte");
        assert!(select(&plan, "German Dub", "Streamtape").is_err());
        assert!(select(&plan, "English Dub", "VOE").is_err());
        assert_eq!(select(&plan, "German Dub", "Automatic").unwrap().0[1].provider, "VOE");
    }
}
