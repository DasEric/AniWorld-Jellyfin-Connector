//! Search relevance (0..1, typo tolerant): once a source returned a real title match,
//! unrelated filler is dropped and the best matches come first.

use serde_json::{Map, Value};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

const STOP_WORDS: [&str; 12] = ["the", "a", "an", "der", "die", "das", "ein", "eine", "film", "movie", "serie", "series"];
pub const STRONG_MATCH: f64 = 0.75;
pub const KEEP_MATCH: f64 = 0.7;

fn strip_tags(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_tag = false;
    for c in value.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

/// Lowercase letters and digits without accents, every other char a single space.
pub fn normalize(value: &str) -> String {
    let text = strip_tags(value);
    let mut out = String::with_capacity(text.len());
    for c in text.nfd() {
        if is_combining_mark(c) {
            continue;
        }
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_year(word: &str) -> bool {
    word.len() == 4 && (word.starts_with("19") || word.starts_with("20")) && word.chars().all(|c| c.is_ascii_digit())
}

fn year_in(text: &str) -> Option<String> {
    let bytes: Vec<char> = text.chars().collect();
    for i in 0..bytes.len().saturating_sub(3) {
        let candidate: String = bytes[i..i + 4].iter().collect();
        let before = i == 0 || !bytes[i - 1].is_alphanumeric();
        let after = i + 4 >= bytes.len() || !bytes[i + 4].is_alphanumeric();
        if before && after && is_year(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn field(item: &Value, name: &str) -> String {
    match item.get(name) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Optimal string alignment distance: a swapped letter pair counts as one typo.
fn osa(left: &[char], right: &[char]) -> usize {
    let (n, m) = (left.len(), right.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=m {
        d[0][j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(left[i - 1] != right[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && left[i - 1] == right[j - 2] && left[i - 2] == right[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[n][m]
}

fn similarity(left: &str, right: &str) -> f64 {
    let (l, r): (Vec<char>, Vec<char>) = (left.chars().collect(), right.chars().collect());
    let longest = l.len().max(r.len());
    if longest == 0 {
        return 1.0;
    }
    1.0 - osa(&l, &r) as f64 / longest as f64
}

fn word_similarity(word: &str, token: &str) -> f64 {
    if word == token {
        return 1.0;
    }
    let length = word.chars().count();
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    // Numbers and very short words must match exactly: "2" is no hint for "2 Broke Girls".
    if length <= 2 || digits(word) || digits(token) {
        return 0.0;
    }
    if token.starts_with(word) {
        return 0.9;
    }
    if length < 4 {
        return 0.0;
    }
    let allowed = if length >= 8 { 2 } else { 1 };
    let (w, t): (Vec<char>, Vec<char>) = (word.chars().collect(), token.chars().collect());
    if osa(&w, &t) <= allowed { similarity(word, token) } else { 0.0 }
}

pub fn relevance(item: &Value, query: &str) -> f64 {
    if !item.is_object() {
        return 0.0;
    }
    let mut words: Vec<String> = normalize(query).split(' ').filter(|w| !w.is_empty()).map(str::to_owned).collect();
    if words.is_empty() {
        return 0.0;
    }
    let year = if words.len() > 1 { words.iter().find(|w| is_year(w)).cloned() } else { None };
    if let Some(year) = &year {
        let mut known = field(item, "year");
        if known.is_empty() {
            known = field(item, "release_year");
        }
        if known.is_empty() {
            known = year_in(&field(item, "title")).unwrap_or_default();
        }
        if known.len() >= 4 && &known[..4] != year {
            return 0.0;
        }
        if let Some(i) = words.iter().position(|w| w == year) {
            words.remove(i);
        }
    }
    let mut significant: Vec<String> = words.iter().filter(|w| !STOP_WORDS.contains(&w.as_str())).cloned().collect();
    if significant.is_empty() {
        significant = words.clone();
    }
    if significant.is_empty() {
        return if year.is_some() { 1.0 } else { 0.0 };
    }
    let mut titles = vec![field(item, "title"), field(item, "name"), field(item, "original_title")];
    match item.get("alternative_titles") {
        Some(Value::String(s)) => titles.push(s.clone()),
        Some(Value::Array(list)) => titles.extend(list.iter().filter_map(Value::as_str).map(str::to_owned)),
        _ => {}
    }
    let compact_query: String = significant.concat();
    let mut best = 0.0f64;
    for title in titles {
        let text = normalize(&title);
        if text.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = text.split(' ').collect();
        let mut score = significant
            .iter()
            .map(|w| tokens.iter().map(|t| word_similarity(w, t)).fold(0.0, f64::max))
            .sum::<f64>()
            / significant.len() as f64;
        // "brokegirls" or "2broke girls": compare the joined spelling as well.
        let compact_title: String = tokens.iter().filter(|t| !STOP_WORDS.contains(t)).copied().collect();
        let title_length = compact_title.chars().count();
        if compact_query.chars().count() >= 5 && title_length > 0 && title_length <= 60 {
            let whole = similarity(&compact_query, &compact_title);
            if whole >= 0.8 {
                score = score.max(whole);
            }
        }
        best = best.max(score);
    }
    best
}

/// Keeps the source's hits of the wanted media types, tags each with its source, type and
/// rounded relevance, and drops filler once one hit really matches.
pub fn filter(response: &Value, query: &str, source: &str, source_types: &[String]) -> Result<Value, String> {
    let items = response
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| "Die Quelle hat keine gültige Trefferliste geliefert.".to_owned())?;
    if response.get("error").and_then(Value::as_str).is_some_and(|e| !e.trim().is_empty()) {
        return Err("Die Quellensuche ist fehlgeschlagen.".to_owned());
    }
    let mut kept: Vec<(Map<String, Value>, usize, f64)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Some(object) = item.as_object() else { continue };
        let raw = object.get("media_type").and_then(Value::as_str).and_then(crate::sources::normalize_type);
        let kind = match raw {
            Some(kind) => kind.to_owned(),
            None if source_types.len() == 1 => source_types[0].clone(),
            None => String::new(),
        };
        if !kind.is_empty() && !source_types.iter().any(|t| *t == kind) {
            continue;
        }
        let mut fields = object.clone();
        fields.insert("media_type".into(), Value::String(kind));
        fields.insert("source".into(), Value::String(source.to_owned()));
        let score = relevance(item, query);
        kept.push((fields, index, score));
    }
    if kept.iter().any(|(_, _, s)| *s >= STRONG_MATCH) {
        kept.retain(|(_, _, s)| *s >= KEEP_MATCH);
        kept.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    }
    let results: Vec<Value> = kept
        .into_iter()
        .map(|(mut fields, _, score)| {
            fields.insert("relevance".into(), serde_json::json!((score * 1000.0).round() / 1000.0));
            Value::Object(fields)
        })
        .collect();
    Ok(serde_json::json!({ "results": results }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes() {
        assert_eq!(normalize("<b>Café</b>  Über-Größe!"), "cafe uber große");
    }

    #[test]
    fn typos_and_filler() {
        let girls = json!({"title": "2 Broke Girls"});
        assert!(relevance(&girls, "2 broke grils") >= STRONG_MATCH);
        assert!(relevance(&json!({"title": "Two and a Half Men"}), "2 broke girls") < KEEP_MATCH);
        assert!(relevance(&json!({"title": "Brokegirls"}), "broke girls") >= 0.8);
        assert_eq!(relevance(&json!({"title": "Dune", "year": "1984"}), "dune 2021"), 0.0);
    }

    #[test]
    fn filters_filler_once_strong() {
        let response = json!({"results": [
            {"title": "Two Weeks", "url": "https://a/1"},
            {"title": "2 Broke Girls", "url": "https://a/2"},
        ]});
        let out = filter(&response, "2 broke girls", "sto", &["series".into()]).unwrap();
        let results = out["results"].as_array().unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["source"], "sto");
        assert_eq!(results[0]["media_type"], "series");
    }
}
