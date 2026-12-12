use crate::cache::{covers_dir, fnv1a_64, metadata_dir, read_manual_lyrics, write_atomic};
use crate::lyrics_parser::{parse_lrc, LyricsKind};
use crate::metadata::{extract_embedded_cover, read_metadata};
use crate::queue::{Lyric, Track};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub(crate) fn collect_audio(path: &Path, out: &mut Vec<PathBuf>) {
    // Canonical directory identities prevent cycles through symbolic links.
    let Ok(root) = path.canonicalize() else {
        return;
    };
    if !root.is_dir() {
        if root.is_file() && is_audio(&root) {
            out.push(root);
        }
        return;
    }
    let mut pending = vec![root];
    let mut visited = std::collections::HashSet::new();
    while let Some(dir) = pending.pop() {
        if !visited.insert(dir.clone()) {
            continue;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() && is_audio(&path) {
                out.push(path);
            } else if kind.is_symlink() {
                let Ok(target) = path.canonicalize() else {
                    continue;
                };
                if target.is_dir() {
                    pending.push(target);
                } else if target.is_file() && is_audio(&target) {
                    out.push(target);
                }
            }
        }
    }
}

fn is_audio(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "mp3"
            | "m4a"
            | "flac"
            | "wav"
            | "ogg"
            | "opus"
            | "aac"
            | "aiff"
            | "ape"
            | "oga"
            | "wma"
            | "webm"
    )
}

pub(crate) fn preview_track(path: PathBuf) -> Track {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Без названия");
    let (artist, title) = parse_filename(stem);
    Track {
        path,
        title,
        artist: artist.unwrap_or_else(|| "Неизвестный исполнитель".to_string()),
        album: String::new(),
        track_number: None,
        duration: 0.0,
        cover_path: None,
        lyrics: Vec::new(),
        lyrics_offset_ms: 0,
    }
}

pub(crate) fn read_track(path: PathBuf) -> Track {
    let cache = metadata_cache_key(&path);
    let mut track = cache
        .as_ref()
        .and_then(|(file, version)| {
            let bytes = crate::cache::read_limited(file, 16 * 1024 * 1024).ok()?;
            let (cached, track) = serde_json::from_slice::<(u64, Track)>(&bytes).ok()?;
            (cached == *version).then_some(track)
        })
        .filter(|t| {
            t.path == path
                && ![&t.title, &t.artist, &t.album]
                    .iter()
                    .any(|field| field.contains('\0'))
                && t.duration >= 0.0
                && t.cover_path.is_none()
                && crate::lyrics::valid_lyrics(&t.lyrics)
        })
        .unwrap_or_else(|| read_local_track(path, cache.as_ref()));
    // A user choice always wins. Never bake it or a network response into the tag cache.
    if let Some(manual) = read_manual_lyrics(&track.path) {
        let (lines, offset) = parse_lyrics_full(&manual);
        if !lines.is_empty() {
            track.lyrics = lines;
            track.lyrics_offset_ms = offset;
        }
    }
    if track.lyrics.is_empty() {
        if let Some((lines, offset)) = crate::lyrics::read_cache(&track) {
            track.lyrics = lines;
            track.lyrics_offset_ms = offset;
        }
    }
    track
}

fn read_local_track(path: PathBuf, cache: Option<&(PathBuf, u64)>) -> Track {
    let preview = preview_track(path.clone());
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Без названия");
    let metadata = read_metadata(&path);
    let metadata_ok = metadata.is_some();
    let mut title = preview.title;
    let mut artist = preview.artist;
    let mut album = String::new();
    let mut track_number = None;
    let mut duration = 0.0;
    let mut embedded_lyrics = String::new();
    if let Some(meta) = metadata {
        duration = meta.duration;
        if let Some(tag_title) = meta.title {
            if tag_title.trim() != stem && !tag_title.trim().is_empty() {
                title = tag_title;
            }
        }
        if let Some(tag_artist) = meta.artist {
            artist = tag_artist;
        }
        if let Some(tag_album) = meta.album {
            album = tag_album;
        }
        track_number = meta.track_number;
        if let Some(lyrics) = meta.embedded_lyrics {
            embedded_lyrics = lyrics;
        }
    }
    let (lyrics, lyrics_offset_ms) = ["lrc", "txt"]
        .into_iter()
        .filter_map(|ext| crate::cache::read_lyrics_file(&path.with_extension(ext)).ok())
        .chain(std::iter::once(embedded_lyrics))
        .map(|text| parse_lyrics_full(&text))
        .find(|(lines, _)| !lines.is_empty())
        .unwrap_or_default();
    let track = Track {
        path,
        title,
        artist,
        album,
        track_number,
        duration,
        cover_path: None,
        lyrics,
        lyrics_offset_ms,
    };
    if metadata_ok {
        write_metadata_cache(cache, &track);
    }
    track
}

fn metadata_cache_key(path: &Path) -> Option<(PathBuf, u64)> {
    let dir = metadata_dir()?;
    let mut signature = format!("v3:{}", path.to_string_lossy());
    for candidate in [
        path.to_path_buf(),
        path.with_extension("lrc"),
        path.with_extension("txt"),
    ] {
        if let Ok(metadata) = fs::metadata(candidate) {
            let modified = metadata
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_nanos();
            signature.push_str(&format!("|{}:{modified}", metadata.len()));
        } else {
            signature.push_str("|missing");
        }
    }
    // Keep a single slot per path even when tags and sidecars change frequently.
    let key = fnv1a_64(path.as_os_str().as_encoded_bytes());
    Some((
        dir.join(format!("v3-{key:016x}.json")),
        fnv1a_64(signature.as_bytes()),
    ))
}

fn write_metadata_cache(cache: Option<&(PathBuf, u64)>, track: &Track) {
    let Some((path, version)) = cache else {
        return;
    };
    let Ok(data) = serde_json::to_vec(&(version, track)) else {
        return;
    };
    if data.len() <= 16 * 1024 * 1024 {
        let _ = write_atomic(path, &data);
    }
}

fn parse_filename(stem: &str) -> (Option<String>, String) {
    let mut name = stem.trim();
    let digits = name.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=3).contains(&digits) {
        let tail = name[digits..].trim_start();
        let after_number = tail
            .strip_prefix('-')
            .or_else(|| tail.strip_prefix(". "))
            .or_else(|| tail.strip_prefix(") "));
        if let Some(rest) = after_number.filter(|rest| !rest.trim().is_empty()) {
            name = rest.trim();
        }
    }
    let separator = [" - ", " – ", " — "]
        .iter()
        .filter_map(|separator| name.find(separator).map(|index| (index, *separator)))
        .min_by_key(|(index, _)| *index);
    if let Some((index, separator)) = separator {
        let artist = &name[..index];
        let title = &name[index + separator.len()..];
        if !artist.trim().is_empty() && !title.trim().is_empty() {
            return (Some(artist.trim().to_string()), title.trim().to_string());
        }
    }
    (None, name.to_string())
}

pub(crate) fn extract_cover(path: &Path) -> Option<PathBuf> {
    for name in [
        "cover.jpg",
        "cover.jpeg",
        "cover.png",
        "cover.webp",
        "folder.jpg",
        "front.jpg",
    ] {
        let candidate = path.parent()?.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    for extension in ["jpg", "jpeg", "png", "webp"] {
        let candidate = path.with_extension(extension);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let cache = covers_dir()?;
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let key = fnv1a_64(path.to_string_lossy().as_bytes());
    let prefix = format!("{key:016x}-{}-{modified}", metadata.len());
    for ext in ["jpg", "png", "webp", "gif"] {
        let existing = cache.join(format!("{prefix}.{ext}"));
        if fs::metadata(&existing).is_ok_and(|meta| meta.len() > 0) {
            return Some(existing);
        }
    }
    let (bytes, ext) = extract_embedded_cover(path)?;
    let output = cache.join(format!("{prefix}.{ext}"));
    write_atomic(&output, &bytes).ok()?;
    Some(output)
}

pub(crate) fn parse_lyrics_full(text: &str) -> (Vec<Lyric>, i64) {
    let parsed = parse_lrc(text);
    let timed = parsed.kind != LyricsKind::Plain;
    let lines = parsed
        .lines
        .into_iter()
        .map(|line| Lyric::from_parsed(line, timed))
        .collect();
    (lines, parsed.lrc_offset_ms)
}

#[cfg(test)]
pub(crate) fn parse_lyrics(text: &str) -> Vec<Lyric> {
    parse_lyrics_full(text).0
}

#[cfg(test)]
mod tests {
    use super::{metadata_cache_key, parse_filename, parse_lyrics, read_track};

    fn write_silence_wav(path: &std::path::Path, sample_rate: u32, samples: u32) {
        let data_size = samples * 2;
        let riff_size = 36 + data_size;
        let mut buf = Vec::with_capacity((44 + data_size) as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&riff_size.to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_size.to_le_bytes());
        buf.resize((44 + data_size) as usize, 0);
        std::fs::write(path, buf).unwrap();
    }

    #[test]
    fn directory_import_handles_symlink_cycles() {
        let root = std::env::temp_dir().join(format!("own-player-cycle-{}", std::process::id()));
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("song.MP3"), b"fixture").unwrap();
        std::os::unix::fs::symlink(&root, root.join("nested/loop")).unwrap();
        let mut tracks = Vec::new();
        super::collect_audio(&root, &mut tracks);
        assert_eq!(tracks, vec![root.join("song.MP3").canonicalize().unwrap()]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_non_finite_and_negative_timestamps() {
        let lines = parse_lyrics("[00:NaN]bad\n[00:-1]bad\n[00:inf]bad\n[00:02]good");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].time, Some(2.0));
    }

    #[test]
    fn parses_multiple_timestamps_and_sorts_lines() {
        let lines = parse_lyrics("[00:20.50]later\n[00:02.25][00:04.50]hello\n[ar:Artist]");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time, Some(2.25));
        assert_eq!(lines[1].time, Some(4.5));
        assert_eq!(lines[2].text, "later");
    }

    #[test]
    fn keeps_plain_lyrics_without_lrc_metadata() {
        let lines = parse_lyrics("\u{feff}[ar:Artist]\nFirst line\nSecond line");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[1].time, None);
    }

    #[test]
    fn filename_separates_number_artist_and_title() {
        assert_eq!(
            parse_filename("01 - YUNG TRAPPA - Splinter Cell"),
            (Some("YUNG TRAPPA".into()), "Splinter Cell".into())
        );
        assert_eq!(
            parse_filename("YUNG TRAPPA - Splinter Cell"),
            (Some("YUNG TRAPPA".into()), "Splinter Cell".into())
        );
        assert_eq!(
            parse_filename("01 - Splinter Cell"),
            (None, "Splinter Cell".into())
        );
        assert_eq!(
            parse_filename("02. Artist — Song"),
            (Some("Artist".into()), "Song".into())
        );
        assert_eq!(
            parse_filename("Artist – Song"),
            (Some("Artist".into()), "Song".into())
        );
        assert_eq!(
            parse_filename("1979 - Song"),
            (Some("1979".into()), "Song".into())
        );
    }

    #[test]
    fn imports_untagged_audio_with_searchable_metadata() {
        let directory =
            std::env::temp_dir().join(format!("own-player-filename-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("01 - YUNG TRAPPA - Splinter Cell.wav");
        write_silence_wav(&path, 8000, 800);
        let cache = metadata_cache_key(&path);
        let track = read_track(path);
        assert_eq!(track.title, "Splinter Cell");
        assert_eq!(track.artist, "YUNG TRAPPA");
        assert!(track.duration > 0.0);
        if let Some((cache, _)) = cache {
            let _ = std::fs::remove_file(cache);
        }
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn metadata_cache_invalidates_when_sidecar_changes() {
        let directory =
            std::env::temp_dir().join(format!("own-player-cache-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let audio = directory.join("song.mp3");
        std::fs::write(&audio, b"audio").unwrap();
        let before = metadata_cache_key(&audio).unwrap();
        std::fs::write(audio.with_extension("lrc"), b"[00:01]line").unwrap();
        let after = metadata_cache_key(&audio).unwrap();
        assert_eq!(before.0, after.0);
        assert_ne!(before.1, after.1);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn manual_choice_survives_cold_and_warm_reads_and_corrupt_metadata() {
        let dir = std::env::temp_dir().join(format!("veyra-priority-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("song.wav");
        write_silence_wav(&audio, 8000, 800);
        std::fs::write(audio.with_extension("lrc"), "[00:01]sidecar").unwrap();
        crate::cache::write_manual_lyrics(&audio, "[offset:-70]\n[00:03]manual").unwrap();
        let (cache, _) = metadata_cache_key(&audio).unwrap();
        for n in 0..3 {
            if n == 2 {
                std::fs::write(&cache, b"{").unwrap();
            }
            let track = read_track(audio.clone());
            assert_eq!(track.lyrics[0].text, "manual");
            assert_eq!(track.lyrics_offset_ms, -70);
        }
        crate::cache::remove_test_manual(&audio);
        let _ = std::fs::remove_file(cache);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
