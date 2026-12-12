use crate::cache::{fnv1a_64, lyrics_dir, read_limited, write_atomic};
use crate::http;
use crate::library::parse_lyrics_full;
use crate::queue::{Lyric, Track};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

const MAX_LRCLIB_BYTES: usize = 2 * 1024 * 1024;
const MAX_CACHED_LYRICS_BYTES: usize = 16 * 1024 * 1024;

type Lyrics = (Vec<Lyric>, i64);

pub(crate) fn online_lyrics(track: &Track) -> Result<Lyrics, String> {
    // Capture the file version before doing I/O. A late reply must not acquire
    // the cache key of a replacement file at the same path.
    let cache = cache_path(track);
    if let Some(lines) = cache.as_deref().and_then(read_cache_at) {
        return Ok(lines);
    }
    // Reserve one read budget for all fallbacks, not a fresh one per query.
    let deadline = Instant::now() + Duration::from_secs(12);
    let title = track.title.trim();
    if title.is_empty() {
        return Err("У трека нет названия для поиска текста.".into());
    }
    let artist = track.artist.trim();
    let known_artist = !artist.is_empty() && artist != "Неизвестный исполнитель";

    if known_artist && !track.album.trim().is_empty() && track.duration > 0.0 {
        let duration = track.duration.round().to_string();
        let params = [
            ("track_name", title),
            ("artist_name", artist),
            ("album_name", track.album.trim()),
            ("duration", &duration),
        ];
        if let Some(value) = request("get", &params, deadline)? {
            if let Some(lines) = lyric_lines(&value) {
                write_cache(cache.as_deref(), &lines);
                return Ok(lines);
            }
        }
    }

    let short = short_title(title);
    let clean_title = normalize_tag(title);
    let clean_artist = normalize_tag(artist);
    let broad = format!("{artist} {short}");
    let clean_broad = format!("{clean_artist} {clean_title}");
    let mut queries: Vec<Vec<(&str, &str)>> = Vec::new();
    if known_artist {
        queries.push(vec![("track_name", title), ("artist_name", artist)]);
        if (clean_title != title || clean_artist != artist)
            && !clean_title.is_empty()
            && !clean_artist.is_empty()
        {
            queries.push(vec![
                ("track_name", clean_title.as_str()),
                ("artist_name", clean_artist.as_str()),
            ]);
        }
    }
    queries.push(vec![("track_name", title)]);
    if !clean_title.is_empty() && clean_title != title {
        queries.push(vec![("track_name", clean_title.as_str())]);
    }
    if short != title && short != clean_title {
        queries.push(vec![("track_name", short)]);
    }
    if known_artist {
        queries.push(vec![("q", broad.as_str())]);
        if clean_broad != broad && !clean_title.is_empty() {
            queries.push(vec![("q", clean_broad.as_str())]);
        }
    }
    queries.push(vec![("q", short)]);
    let mut sent = std::collections::HashSet::new();
    for params in &queries {
        if !sent.insert(params) {
            continue;
        }
        let Some(Value::Array(found)) = request("search", params, deadline)? else {
            continue;
        };
        // Earlier replies have already been checked against the same criteria.
        if let Some(lines) = choose_candidate(&found, title, artist, track.duration) {
            write_cache(cache.as_deref(), &lines);
            return Ok(lines);
        }
    }
    Err("В LRCLIB нет подходящего текста для этого трека. Проверь теги или добавь .lrc рядом с аудиофайлом.".into())
}

fn request(
    endpoint: &str,
    params: &[(&str, &str)],
    deadline: Instant,
) -> Result<Option<Value>, String> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or("Время поиска текста истекло. Попробуй позже.")?;
    let base = std::env::var("VEYRA_LRCLIB_BASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "https://lrclib.net/api".to_string());
    let url = format!("{}/{endpoint}", base.trim_end_matches('/'));
    let response = http::get(&url, params, Some(remaining), MAX_LRCLIB_BYTES)
        .map_err(|error| format!("Нет связи с LRCLIB: {error}"))?;
    match response.status {
        200 => serde_json::from_slice(&response.body)
            .map(Some)
            .map_err(|error| format!("Не удалось прочитать ответ LRCLIB: {error}")),
        404 => Ok(None),
        429 => Err("LRCLIB временно ограничил запросы. Попробуй позже.".into()),
        code => Err(format!("LRCLIB ответил с ошибкой HTTP {code}.")),
    }
}

fn lyric_lines(value: &Value) -> Option<Lyrics> {
    ["syncedLyrics", "plainLyrics"].into_iter().find_map(|key| {
        let lyrics = parse_lyrics_full(value[key].as_str()?);
        lyrics
            .0
            .iter()
            .any(|line| !line.text.trim().is_empty())
            .then_some(lyrics)
    })
}

pub(crate) fn normalize_tag(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(open) = rest.find(['(', '[']) {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let close = if rest.starts_with('(') { ')' } else { ']' };
        let Some(end) = rest.find(close) else { break };
        if !is_noise_suffix(&rest[1..end]) {
            out.push_str(&rest[..=end]);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);

    // ASCII markers need byte-preserving case folding. Unicode lowercasing
    // changes byte offsets for e.g. İ and K.
    let lower = out.to_ascii_lowercase();
    if let Some(pos) = [" feat. ", " feat ", " ft. ", " ft "]
        .iter()
        .filter_map(|marker| lower.find(marker))
        .min()
    {
        out.truncate(pos);
    }

    // Collapse extra whitespace
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_noise_suffix(inner: &str) -> bool {
    let lower = inner.trim().to_lowercase();
    if lower.is_empty() {
        return true;
    }
    const NOISE_KEYWORDS: &[&str] = &[
        "official",
        "audio",
        "video",
        "lyric",
        "remaster",
        "feat.",
        "feat ",
        "ft.",
        "ft ",
        "explicit",
        "deluxe",
        "bonus track",
        "hd",
        "hq",
        "4k",
        "visualizer",
    ];
    NOISE_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn short_title(title: &str) -> &str {
    let cut = title
        .find(" (")
        .or_else(|| title.find(" ["))
        .unwrap_or(title.len());
    title[..cut].trim()
}

fn normalized(value: &str) -> String {
    glib::normalize(value, glib::NormalizeMode::DefaultCompose)
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|ch| ch.is_alphanumeric())
        .collect()
}

fn choose_candidate(
    candidates: &[Value],
    title: &str,
    artist: &str,
    duration: f64,
) -> Option<Lyrics> {
    let wanted_title = normalized(&normalize_tag(title));
    if wanted_title.is_empty() {
        return None;
    }
    let wanted_artist = normalized(&normalize_tag(artist));
    let known_artist =
        !wanted_artist.is_empty() && wanted_artist != normalized("Неизвестный исполнитель");
    let mut best: Option<(f64, Lyrics)> = None;
    for candidate in candidates {
        let Some(name) = candidate["trackName"].as_str() else {
            continue;
        };
        if normalized(&normalize_tag(name)) != wanted_title {
            continue;
        }
        let artists = candidate["artistName"].as_str().unwrap_or("");
        if known_artist
            && normalized(&normalize_tag(artists)) != wanted_artist
            && !artists
                .split([',', ';', '&'])
                .any(|s| normalized(s) == wanted_artist)
        {
            continue;
        }
        let difference = candidate["duration"]
            .as_f64()
            .filter(|_| duration > 0.0)
            .map_or(f64::INFINITY, |other| (other - duration).abs());
        if best.as_ref().is_some_and(|(score, _)| difference >= *score) {
            continue;
        }
        if let Some(lyrics) = lyric_lines(candidate) {
            best = Some((difference, lyrics));
        }
    }
    best.map(|(_, lyrics)| lyrics)
}

fn cache_path(track: &Track) -> Option<PathBuf> {
    let dir = lyrics_dir()?;
    let metadata = fs::metadata(&track.path).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let key = fnv1a_64(track.path.to_string_lossy().as_bytes());
    Some(dir.join(format!("{key:016x}-{}-{modified}.json", metadata.len())))
}

/// Binary search and GTK require sorted, nonnegative times and NUL-free labels.
pub(crate) fn valid_lyrics(lines: &[Lyric]) -> bool {
    if lines.len() > crate::lyrics_parser::MAX_LINES {
        return false;
    }
    let timed = lines.first().is_some_and(|line| line.time.is_some());
    let mut previous = 0.0;
    let mut previous_end = 0;
    for line in lines {
        if line.text.contains('\0') || timed != line.time.is_some() {
            return false;
        }
        let Some(time) = line.time else {
            if !line.words.is_empty() {
                return false;
            }
            continue;
        };
        if !time.is_finite() || time < previous {
            return false;
        }
        let mut end = (time * 1000.0).round() as u64;
        if time > previous && previous_end > end {
            return false;
        }
        previous = time;
        for word in &line.words {
            if word.text.contains('\0') || word.start_ms < end {
                return false;
            }
            end = word.end_ms.unwrap_or(word.start_ms);
            if end < word.start_ms {
                return false;
            }
        }
        previous_end = previous_end.max(end);
    }
    true
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CachedLyrics<T> {
    lines: T,
    offset_ms: i64,
}

pub(crate) fn read_cache(track: &Track) -> Option<Lyrics> {
    read_cache_at(&cache_path(track)?)
}

fn read_cache_at(path: &Path) -> Option<Lyrics> {
    let data = read_limited(path, MAX_CACHED_LYRICS_BYTES).ok()?;
    let (lines, offset) = if data.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'[') {
        // Legacy entries contained just the lines.
        (serde_json::from_slice::<Vec<Lyric>>(&data).ok()?, 0)
    } else {
        let entry: CachedLyrics<Vec<Lyric>> = serde_json::from_slice(&data).ok()?;
        (entry.lines, entry.offset_ms)
    };
    (!lines.is_empty() && valid_lyrics(&lines)).then_some((lines, offset))
}

fn write_cache(path: Option<&Path>, (lines, offset): &Lyrics) {
    if let Some(path) = path {
        let entry = CachedLyrics {
            lines,
            offset_ms: *offset,
        };
        if let Ok(data) = serde_json::to_vec(&entry) {
            if data.len() <= MAX_CACHED_LYRICS_BYTES {
                let _ = write_atomic(path, &data);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{choose_candidate, online_lyrics, short_title};
    use crate::queue::Track;
    use serde_json::json;

    #[test]
    fn rejects_wrong_artist_even_with_matching_duration() {
        let candidates = vec![
            json!({"trackName":"Song", "artistName":"Someone else", "duration":200, "plainLyrics":"wrong"}),
        ];
        assert!(choose_candidate(&candidates, "Song", "Artist", 200.0).is_none());
        let missing_title = vec![
            json!({"trackName":"", "artistName":"Artist", "duration":200, "plainLyrics":"wrong"}),
        ];
        assert!(choose_candidate(&missing_title, "Song", "Artist", 200.0).is_none());
    }

    #[test]
    fn title_fallback_finds_lyrics_and_ignores_unrelated_result() {
        let candidates = vec![
            json!({"trackName":"Different", "artistName":"Artist", "duration":200, "plainLyrics":"wrong"}),
            json!({"trackName":"Song", "artistName":"Artist", "duration":201, "syncedLyrics":"[00:01.00]right"}),
        ];
        let result = choose_candidate(&candidates, "Song (Remastered)", "Artist", 200.0).unwrap();
        assert_eq!(result.0[0].text, "right");
        assert_eq!(short_title("Song (Remastered)"), "Song");
    }

    #[test]
    #[ignore = "требует доступ к LRCLIB"]
    fn live_lrclib_search_returns_lyrics() {
        let track = Track {
            path: "/tmp/own-player-nonexistent-test.mp3".into(),
            title: "Never Gonna Give You Up".into(),
            artist: "Rick Astley".into(),
            album: String::new(),
            track_number: None,
            duration: 0.0,
            cover_path: None,
            lyrics: Vec::new(),
            lyrics_offset_ms: 0,
        };
        assert!(!online_lyrics(&track).unwrap().0.is_empty());
    }

    #[test]
    fn normalizes_dirty_track_and_artist_tags() {
        assert_eq!(
            super::normalize_tag("Numb (Official Video) [2011 Remaster]"),
            "Numb"
        );
        assert_eq!(
            super::normalize_tag("Song Title   (Official Audio) (feat. Guest)"),
            "Song Title"
        );
        assert_eq!(
            super::normalize_tag("Artist Name feat. Other Artist"),
            "Artist Name"
        );
        assert_eq!(
            super::normalize_tag("Track (Remastered) [Explicit]"),
            "Track"
        );
        assert_eq!(super::normalize_tag("Keep (Acoustic)"), "Keep (Acoustic)");
    }

    #[test]
    #[ignore = "требует доступ к LRCLIB"]
    fn live_title_only_fallback_returns_lyrics() {
        let track = Track {
            path: "/tmp/own-player-nonexistent-title-test.mp3".into(),
            title: "Never Gonna Give You Up".into(),
            artist: "Неизвестный исполнитель".into(),
            album: String::new(),
            track_number: None,
            duration: 0.0,
            cover_path: None,
            lyrics: Vec::new(),
            lyrics_offset_ms: 0,
        };
        assert!(!online_lyrics(&track).unwrap().0.is_empty());
    }

    #[test]
    #[ignore = "требует доступ к LRCLIB"]
    fn live_reported_track_returns_plain_lyrics() {
        let track = Track {
            path: "/tmp/own-player-nonexistent-reported-test.mp3".into(),
            title: "Splinter Cell".into(),
            artist: "YUNG TRAPPA".into(),
            album: String::new(),
            track_number: None,
            duration: 0.0,
            cover_path: None,
            lyrics: Vec::new(),
            lyrics_offset_ms: 0,
        };
        let (lines, _) = online_lyrics(&track).unwrap();
        assert!(!lines.is_empty());
        assert!(lines.iter().all(|line| line.time.is_none()));
    }

    #[test]
    fn strips_guest_artists_on_original_utf8_boundaries() {
        assert_eq!(super::normalize_tag("İİ feat. 星"), "İİ");
        assert_eq!(super::normalize_tag("Kx FT. Test"), "Kx");
    }

    #[test]
    fn rejects_partial_artist_or_title_matches() {
        let candidates =
            [json!({"trackName":"Song", "artistName":"Echoes", "plainLyrics":"wrong"})];
        assert!(choose_candidate(&candidates, "Song", "Echo", 0.).is_none());
        assert!(choose_candidate(&candidates, "Songs", "Echoes", 0.).is_none());
    }

    #[test]
    fn online_offset_roundtrips_and_invalid_legacy_timing_is_rejected() {
        let dir = std::env::temp_dir().join(format!("veyra-lyrics-cache-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("lyrics.json");
        let lyrics = super::lyric_lines(&json!({"syncedLyrics":"[offset:-325]\n[00:01]<00:01>first <00:02>second\n[00:03]last"})).unwrap();
        assert_eq!(lyrics.1, -325);
        super::write_cache(Some(&path), &lyrics);
        assert_eq!(super::read_cache_at(&path).as_ref(), Some(&lyrics));
        let mut lines = lyrics.0;
        std::fs::write(&path, serde_json::to_vec(&lines).unwrap()).unwrap();
        assert_eq!(super::read_cache_at(&path).unwrap().1, 0);
        lines.reverse();
        assert!(!super::valid_lyrics(&lines));
        lines.reverse();
        lines[0].words.reverse();
        std::fs::write(&path, serde_json::to_vec(&lines).unwrap()).unwrap();
        assert!(super::read_cache_at(&path).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn search_uses_canonical_spelling_and_keeps_version_markers() {
        let candidates = [
            json!({"trackName":"Café", "artistName":"Echo", "duration":120, "plainLyrics":"studio"}),
            json!({"trackName":"Café (Live)", "artistName":"Echo & Guest", "duration":122, "plainLyrics":"live"}),
        ];
        let (lines, _) = choose_candidate(&candidates, "Cafe\u{301} (Live)", "Echo", 120.).unwrap();
        assert_eq!(lines[0].text, "live");
    }
}
