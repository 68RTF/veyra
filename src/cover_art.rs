use crate::cache::{covers_dir, write_atomic};
use crate::http;

use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

const MAX_ALBUM_JSON_BYTES: usize = 512 * 1024;
const MAX_COVER_BYTES: usize = 2 * 1024 * 1024;

static ALBUM_DOWNLOADS: [Mutex<()>; 32] = [const { Mutex::new(()) }; 32];
static ALBUM_INDEX: Mutex<Option<AlbumIndex>> = Mutex::new(None);

struct AlbumIndex {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    albums: HashMap<(String, String), String>,
}

fn index_path() -> Option<PathBuf> {
    Some(crate::cache::data_root()?.join("playlist.csv"))
}

pub(crate) fn has_index() -> bool {
    index_path().is_some_and(|path| path.is_file())
}

pub(crate) fn install_index(source: &Path) -> Result<(), String> {
    let content =
        fs::read_to_string(source).map_err(|error| format!("Не удалось прочитать CSV: {error}"))?;
    let rows = parse_csv(&content);
    let valid_header = rows.first().is_some_and(|row| {
        row.get(1).is_some_and(|cell| cell == "title")
            && row.get(2).is_some_and(|cell| cell == "artists")
            && row.get(6).is_some_and(|cell| cell == "album_id")
    });
    if !valid_header || rows.iter().skip(1).all(|row| row.len() < 7) {
        return Err("CSV не содержит данных экспорта Яндекс Музыки.".into());
    }
    let target = index_path().ok_or("Не найден домашний каталог")?;
    write_atomic(&target, content.as_bytes()).map_err(|error| error.to_string())?;
    if let Ok(mut index) = ALBUM_INDEX.lock() {
        *index = None;
    }
    Ok(())
}

pub(crate) fn online_cover(title: &str, artist: &str) -> Option<PathBuf> {
    let album_id = album_for_track(title, artist)?;
    let cache = covers_dir()?.join(format!("online-{album_id}.jpg"));
    if cache.is_file() {
        return Some(cache);
    }
    // Keep parallel requests for the same album from downloading or writing it twice.
    let slot = album_id.bytes().fold(0usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(usize::from(byte))
    }) % ALBUM_DOWNLOADS.len();
    let _download = ALBUM_DOWNLOADS[slot].lock().ok()?;
    if cache.is_file() {
        return Some(cache);
    }
    let album_url = format!("https://api.music.yandex.net/albums/{album_id}");
    let response = http::get(
        &album_url,
        &[],
        Some(Duration::from_secs(10)),
        MAX_ALBUM_JSON_BYTES,
    )
    .ok()?;
    if response.status != 200 {
        return None;
    }
    let data: Value = serde_json::from_slice(&response.body).ok()?;
    let uri = data["result"]["coverUri"].as_str()?;
    if !uri.starts_with("avatars.yandex.net/") || !uri.contains("%%") {
        return None;
    }
    let url = format!("https://{}", uri.replace("%%", "600x600"));
    let image = http::get(&url, &[], Some(Duration::from_secs(12)), MAX_COVER_BYTES).ok()?;
    if image.status != 200 || !image.body.starts_with(&[0xff, 0xd8, 0xff]) {
        return None;
    }
    write_atomic(&cache, &image.body).ok()?;
    Some(cache)
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|ch| ch.is_alphanumeric())
        .collect()
}

fn album_for_track(title: &str, artist: &str) -> Option<String> {
    let key = (normalize(title), normalize(artist));
    if key.0.is_empty() || key.1.is_empty() {
        return None;
    }
    let path = index_path()?;
    let mut cached = ALBUM_INDEX.lock().ok()?;
    let metadata = fs::metadata(&path).ok()?;
    let modified = metadata.modified().ok()?;
    let len = metadata.len();
    if cached
        .as_ref()
        .is_none_or(|index| index.path != path || index.modified != modified || index.len != len)
    {
        let csv = fs::read_to_string(&path).ok()?;
        *cached = Some(AlbumIndex {
            path,
            modified,
            len,
            albums: index_albums(&csv),
        });
    }
    cached.as_ref()?.albums.get(&key).cloned()
}

fn index_albums(csv: &str) -> HashMap<(String, String), String> {
    let mut albums = HashMap::new();
    for row in parse_csv(csv)
        .into_iter()
        .skip(1)
        .filter(|row| row.len() >= 7)
    {
        let id = row[6].trim();
        if id.len() <= 20 && !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) {
            albums
                .entry((normalize(&row[1]), normalize(&row[2])))
                .or_insert_with(|| id.to_string());
        }
    }
    albums
}

fn parse_csv(input: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = input.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\n' if !quoted => {
                if field.ends_with('\r') {
                    field.pop();
                }
                row.push(std::mem::take(&mut field));
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
            }
            _ => field.push(ch),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::{index_albums, normalize, parse_csv};

    #[test]
    fn csv_handles_quoted_fields_and_matches_album() {
        let csv = "position,title,artists,album,duration,track_id,album_id,url\n1,Song,Artist,Album,200,1,42,url\n2,\"Other, Song\",\"A, B\",Album,180,2,43,url\n";
        assert_eq!(parse_csv(csv).len(), 3);
        let albums = index_albums(csv);
        let find = |title, artist| {
            albums
                .get(&(normalize(title), normalize(artist)))
                .map(String::as_str)
        };
        assert_eq!(find("Song", "Artist"), Some("42"));
        assert_eq!(find("Other, Song", "A, B"), Some("43"));
        assert_eq!(find("Song", "Different"), None);
    }

    #[test]
    #[ignore = "требует доступ к Яндекс Музыке и подключённый CSV"]
    fn live_album_cover_downloads() {
        let track = crate::queue::Track {
            path: "/tmp/own-player-cover-test.mp3".into(),
            title: "Splinter Cell".into(),
            artist: "YUNG TRAPPA".into(),
            album: String::new(),
            track_number: None,
            duration: 0.0,
            cover_path: None,
            lyrics: Vec::new(),
            lyrics_offset_ms: 0,
        };
        let path =
            super::online_cover(&track.title, &track.artist).expect("обложка должна загрузиться");
        let bytes = std::fs::read(path).unwrap();
        assert!(bytes.starts_with(&[0xff, 0xd8, 0xff]));
    }
}
