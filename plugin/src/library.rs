//! What Fliks already holds of a title, per audio language. The page reads it from the Fliks
//! API (the plugin host offers no title lookup) and sends it with the plan and the request.

use serde_json::Value;
use std::collections::HashSet;

const MAX_FILES: usize = 20_000;

#[derive(Debug, Clone, Default)]
pub struct Tracks {
    pub audio: Vec<String>,
    pub subtitles: Vec<String>,
    /// Languages tagged on the video stream: burned-in subtitles.
    pub video: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Library {
    /// Files of the matching film, `None` when Fliks has no such film.
    pub movie: Option<Vec<Tracks>>,
    /// `(season, first episode, last episode, tracks)` of the matching series' files.
    pub episodes: Vec<(i64, i64, i64, Tracks)>,
}

/// `de`, `ger`, `deu`, `de-DE`, `German` → `deu`; likewise English and Japanese.
pub fn normalize_language(value: &str) -> &'static str {
    let lower = value.trim().to_lowercase().replace('_', "-");
    let primary = lower.split('-').next().unwrap_or("");
    match primary {
        "de" | "ger" | "deu" | "german" | "deutsch" => "deu",
        "en" | "eng" | "english" | "englisch" => "eng",
        "ja" | "jpn" | "japanese" | "japanisch" => "jpn",
        _ => "",
    }
}

fn languages(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(normalize_language)
                .filter(|code| !code.is_empty())
                .map(str::to_owned)
                .take(32)
                .collect()
        })
        .unwrap_or_default()
}

fn tracks(value: &Value) -> Tracks {
    Tracks {
        audio: languages(value.get(0)),
        subtitles: languages(value.get(1)),
        video: languages(value.get(2)),
    }
}

impl Library {
    /// `{"movie": [[audio, subtitles, video], …] | null, "episodes": [[season, first, last, audio, subtitles, video], …]}`.
    pub fn parse(value: &Value) -> Library {
        let movie = value
            .get("movie")
            .and_then(Value::as_array)
            .map(|files| files.iter().take(MAX_FILES).map(tracks).collect());
        let mut episodes = Vec::new();
        for entry in value.get("episodes").and_then(Value::as_array).into_iter().flatten().take(MAX_FILES) {
            let Some(row) = entry.as_array() else { continue };
            let number = |i: usize| row.get(i).and_then(Value::as_i64);
            let (Some(season), Some(first)) = (number(0), number(1)) else { continue };
            let last = number(2).unwrap_or(first);
            if season < 0 || first < 0 || last < first || last - first > 1000 {
                continue;
            }
            let rest = Value::Array(row.iter().skip(3).cloned().collect());
            episodes.push((season, first, last, tracks(&rest)));
        }
        Library { movie, episodes }
    }

    pub fn to_json(&self) -> Value {
        let t = |t: &Tracks| serde_json::json!([t.audio, t.subtitles, t.video]);
        serde_json::json!({
            "movie": self.movie.as_ref().map(|files| files.iter().map(t).collect::<Vec<_>>()),
            "episodes": self.episodes.iter().map(|(s, a, b, tr)| {
                serde_json::json!([s, a, b, tr.audio, tr.subtitles, tr.video])
            }).collect::<Vec<_>>(),
        })
    }

    /// Whether the film exists in this language variant.
    pub fn movie_exists(&self, variant: &str, subtitle: &str) -> bool {
        self.movie.as_ref().is_some_and(|files| files.iter().any(|f| matches(f, variant, subtitle)))
    }

    /// The `(season, episode)` pairs present in this language variant.
    pub fn episodes_in(&self, variant: &str, subtitle: &str) -> HashSet<(i64, i64)> {
        let mut out = HashSet::new();
        for (season, first, last, t) in &self.episodes {
            if matches(t, variant, subtitle) {
                for n in *first..=*last {
                    out.insert((*season, n));
                }
            }
        }
        out
    }
}

/// An audio track (and for "Sub" variants a subtitle) in the language the variant names.
pub fn matches(t: &Tracks, variant: &str, subtitle: &str) -> bool {
    let (audio, subs) = match variant.trim().to_lowercase().as_str() {
        "german dub" => ("deu", ""),
        "english dub" => ("eng", ""),
        "german sub" => ("jpn", "deu"),
        "english sub" => ("jpn", "eng"),
        "japanese" => ("jpn", ""),
        _ => ("", ""),
    };
    let has = |list: &[String], code: &str| list.iter().any(|l| l == code);
    !audio.is_empty()
        && has(&t.audio, audio)
        && (subs.is_empty() || has(&t.subtitles, subs) || has(&t.video, subs))
        && (subtitle == "none" || has(&t.subtitles, subtitle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn languages_by_variant() {
        let lib = Library::parse(&json!({
            "movie": null,
            "episodes": [[1, 1, 2, ["ger"], []], [1, 3, 3, ["ja"], ["de-DE"]], [2, 1, 1, ["en"], []]],
        }));
        let german = lib.episodes_in("German Dub", "none");
        assert!(german.contains(&(1, 1)) && german.contains(&(1, 2)) && !german.contains(&(1, 3)));
        assert_eq!(lib.episodes_in("German Sub", "none").len(), 1);
        assert!(lib.episodes_in("German Dub", "deu").is_empty());
        assert!(!lib.movie_exists("German Dub", "none"));
        let again = Library::parse(&lib.to_json());
        assert_eq!(again.episodes.len(), 3);
    }
}
