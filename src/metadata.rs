use lofty::config::ParseOptions;
use lofty::picture::{MimeType, PictureType};
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::{ItemKey, ItemValue, Tag};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AudioMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub duration: f64,
    pub embedded_lyrics: Option<String>,
}

pub(crate) fn read_metadata(path: &Path) -> Option<AudioMetadata> {
    let tagged = Probe::open(path)
        .ok()?
        .guess_file_type()
        .ok()?
        .options(ParseOptions::new().read_cover_art(false))
        .read()
        .ok()?;
    let duration = tagged.properties().duration().as_secs_f64();
    let duration = if duration.is_finite() && duration >= 0.0 {
        duration
    } else {
        0.0
    };

    let mut tags: Vec<&Tag> = Vec::new();
    if let Some(primary) = tagged.primary_tag() {
        tags.push(primary);
    }
    for tag in tagged.tags() {
        if !tags.iter().any(|existing| std::ptr::eq(*existing, tag)) {
            tags.push(tag);
        }
    }

    let mut meta = AudioMetadata {
        duration,
        ..Default::default()
    };

    for tag in &tags {
        if meta.title.is_none() {
            meta.title = non_empty(tag.title().as_deref());
        }
        if meta.artist.is_none() {
            meta.artist = non_empty(tag.artist().as_deref())
                .or_else(|| non_empty(tag.get_string(&ItemKey::AlbumArtist)))
                .or_else(|| find_unknown_text(tag, &["PERFORMER"]));
        }
        if meta.album.is_none() {
            meta.album = non_empty(tag.album().as_deref());
        }
        if meta.track_number.is_none() {
            meta.track_number = tag.track();
        }
    }

    meta.embedded_lyrics = extract_embedded_lyrics(&tags);
    Some(meta)
}

pub(crate) fn extract_embedded_cover(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    let tagged = Probe::open(path)
        .ok()?
        .guess_file_type()
        .ok()?
        .options(ParseOptions::new().read_properties(false))
        .read()
        .ok()?;
    let mut fallback = None;

    let mut tags: Vec<&Tag> = Vec::new();
    if let Some(primary) = tagged.primary_tag() {
        tags.push(primary);
    }
    for tag in tagged.tags() {
        if !tags.iter().any(|existing| std::ptr::eq(*existing, tag)) {
            tags.push(tag);
        }
    }

    for tag in tags {
        for picture in tag.pictures() {
            if picture.data().is_empty() {
                continue;
            }
            let ext = picture_extension(picture.mime_type(), picture.data());
            if picture.pic_type() == PictureType::CoverFront {
                return Some((picture.data().to_vec(), ext));
            }
            if fallback.is_none() {
                fallback = Some((picture.data().to_vec(), ext));
            }
        }
    }
    fallback
}

fn picture_extension(mime: Option<&MimeType>, data: &[u8]) -> &'static str {
    match mime {
        Some(MimeType::Jpeg) => "jpg",
        Some(MimeType::Png) => "png",
        Some(MimeType::Gif) => "gif",
        Some(MimeType::Unknown(raw)) if raw.eq_ignore_ascii_case("image/webp") => "webp",
        _ => {
            if data.starts_with(&[0x89, b'P', b'N', b'G']) {
                "png"
            } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
                "webp"
            } else if data.starts_with(b"GIF8") {
                "gif"
            } else {
                "jpg"
            }
        }
    }
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| text.replace('\0', "�"))
}

fn find_unknown_text(tag: &Tag, names: &[&str]) -> Option<String> {
    for item in tag.items() {
        if let ItemKey::Unknown(key) = item.key() {
            if names.iter().any(|wanted| key.eq_ignore_ascii_case(wanted)) {
                if let ItemValue::Text(text) = item.value() {
                    if let Some(clean) = non_empty(Some(text)) {
                        return Some(clean);
                    }
                }
            }
        }
    }
    None
}

fn extract_embedded_lyrics(tags: &[&Tag]) -> Option<String> {
    // 1. ID3v2 SYLT (binary synchronized lyrics) -> LRC
    for tag in tags {
        for item in tag.items() {
            if let ItemKey::Unknown(key) = item.key() {
                if key.eq_ignore_ascii_case("SYLT") {
                    if let ItemValue::Binary(bytes) = item.value() {
                        if let Some(lrc) = decode_sylt(bytes) {
                            return Some(lrc);
                        }
                    }
                }
            }
        }
    }

    // 2. Synced lyrics text tags (e.g. Vorbis SYNCEDLYRICS)
    for tag in tags {
        if let Some(text) = find_unknown_text(tag, &["SYNCEDLYRICS"]) {
            return Some(text);
        }
    }

    // 3. Standard USLT / Lyrics / Vorbis LYRICS / UNSYNCEDLYRICS
    for tag in tags {
        if let Some(text) = non_empty(tag.get_string(&ItemKey::Lyrics)) {
            return Some(text);
        }
        if let Some(text) = find_unknown_text(tag, &["LYRICS", "UNSYNCEDLYRICS", "USLT"]) {
            return Some(text);
        }
    }

    None
}

/// Decodes an ID3v2 `SYLT` (Synchronised lyrics/text) binary frame payload into LRC format.
pub(crate) fn decode_sylt(data: &[u8]) -> Option<String> {
    // Header: encoding (1) + language (3) + timestamp format (1) + content type (1)
    if data.len() < 7 {
        return None;
    }
    let encoding = data[0];
    if encoding > 3 {
        return None;
    }
    let timestamp_format = data[4];
    // 2 = milliseconds; 1 = MPEG frames (cannot convert without frame rate)
    if timestamp_format != 2 {
        return None;
    }

    let wide = matches!(encoding, 1 | 2);
    let mut cursor = 6;

    // Skip content descriptor (null-terminated)
    let (_, after_descriptor) = split_terminated(&data[cursor..], wide)?;
    cursor += after_descriptor;

    let mut lines = Vec::new();
    while cursor < data.len() {
        let Some((raw_text, consumed)) = split_terminated(&data[cursor..], wide) else {
            break;
        };
        cursor += consumed;
        if cursor + 4 > data.len() {
            break;
        }
        let ms = u32::from_be_bytes([
            data[cursor],
            data[cursor + 1],
            data[cursor + 2],
            data[cursor + 3],
        ]);
        cursor += 4;

        let text = decode_id3_string(encoding, raw_text);
        let cleaned = text.replace('\r', "").trim().to_string();
        if cleaned.is_empty() {
            continue;
        }
        let total_cs = (u64::from(ms) + 5) / 10;
        let minutes = total_cs / 6000;
        let seconds = (total_cs % 6000) / 100;
        let centis = total_cs % 100;
        lines.push(format!("[{minutes:02}:{seconds:02}.{centis:02}]{cleaned}"));
    }

    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn split_terminated(bytes: &[u8], wide: bool) -> Option<(&[u8], usize)> {
    if !wide {
        let pos = bytes.iter().position(|&b| b == 0)?;
        Some((&bytes[..pos], pos + 1))
    } else {
        let mut i = 0;
        while i + 1 < bytes.len() {
            if bytes[i] == 0 && bytes[i + 1] == 0 {
                return Some((&bytes[..i], i + 2));
            }
            i += 2;
        }
        None
    }
}

fn decode_id3_string(encoding: u8, bytes: &[u8]) -> String {
    match encoding {
        0 => bytes.iter().map(|&b| char::from(b)).collect(),
        1 => {
            let (le, payload) = if bytes.starts_with(&[0xFF, 0xFE]) {
                (true, &bytes[2..])
            } else if bytes.starts_with(&[0xFE, 0xFF]) {
                (false, &bytes[2..])
            } else {
                (true, bytes)
            };
            decode_utf16(payload, le)
        }
        2 => decode_utf16(bytes, false),
        3 => String::from_utf8_lossy(bytes).into_owned(),
        _ => String::new(),
    }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| {
            if little_endian {
                u16::from_le_bytes(*chunk)
            } else {
                u16::from_be_bytes(*chunk)
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::config::WriteOptions;
    use lofty::picture::Picture;
    use lofty::tag::{Tag, TagType};
    use std::fs;
    use std::path::PathBuf;

    fn write_test_wav(path: &Path, sample_rate: u32, num_samples: u32) {
        let data_size = num_samples * 2;
        let riff_size = 36 + data_size;
        let mut buf = Vec::with_capacity((44 + data_size) as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&riff_size.to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&1u16.to_le_bytes()); // mono
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
        buf.extend_from_slice(&2u16.to_le_bytes()); // block align
        buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_size.to_le_bytes());
        buf.resize((44 + data_size) as usize, 0);
        fs::write(path, buf).unwrap();
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("veyra-meta-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_wav_duration_tags_and_embedded_cover() {
        let dir = temp_dir("wav-tags");
        let path = dir.join("song.wav");
        write_test_wav(&path, 8000, 8000); // 1.0 second

        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title("Midnight".into());
        tag.set_artist("Veyra Band".into());
        tag.set_album("Night Album".into());
        tag.set_track(3);
        tag.insert_text(ItemKey::Lyrics, "[00:01.00]Hello world".into());
        let png_bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
        tag.push_picture(Picture::new_unchecked(
            PictureType::CoverFront,
            Some(MimeType::Png),
            None,
            png_bytes.clone(),
        ));
        tag.save_to_path(&path, WriteOptions::default()).unwrap();

        let meta = read_metadata(&path).expect("metadata should load");
        assert_eq!(meta.title.as_deref(), Some("Midnight"));
        assert_eq!(meta.artist.as_deref(), Some("Veyra Band"));
        assert_eq!(meta.album.as_deref(), Some("Night Album"));
        assert_eq!(meta.track_number, Some(3));
        assert!((meta.duration - 1.0).abs() < 0.05);
        assert_eq!(
            meta.embedded_lyrics.as_deref(),
            Some("[00:01.00]Hello world")
        );

        let (cover, ext) = extract_embedded_cover(&path).expect("cover should extract");
        assert_eq!(ext, "png");
        assert_eq!(cover, png_bytes);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupted_file_returns_none_without_panicking() {
        let dir = temp_dir("corrupt");
        let path = dir.join("broken.mp3");
        fs::write(&path, b"not a valid audio file at all").unwrap();
        assert!(read_metadata(&path).is_none());
        assert!(extract_embedded_cover(&path).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decodes_sylt_utf8_and_utf16_bom() {
        // UTF-8 SYLT frame
        let mut utf8_frame = vec![3, b'r', b'u', b's', 2, 1, 0];
        utf8_frame.extend_from_slice("Первая строка\0".as_bytes());
        utf8_frame.extend_from_slice(&1250u32.to_be_bytes());
        utf8_frame.extend_from_slice("\nВторая строка\0".as_bytes());
        utf8_frame.extend_from_slice(&65_000u32.to_be_bytes());
        assert_eq!(
            decode_sylt(&utf8_frame).as_deref(),
            Some("[00:01.25]Первая строка\n[01:05.00]Вторая строка")
        );

        // UTF-16LE with BOM SYLT frame
        let mut utf16_frame = vec![1, b'e', b'n', b'g', 2, 1, 0, 0];
        utf16_frame.extend_from_slice(&[0xFF, 0xFE]);
        for unit in "Hi".encode_utf16() {
            utf16_frame.extend_from_slice(&unit.to_le_bytes());
        }
        utf16_frame.extend_from_slice(&[0, 0]);
        utf16_frame.extend_from_slice(&3400u32.to_be_bytes());
        assert_eq!(decode_sylt(&utf16_frame).as_deref(), Some("[00:03.40]Hi"));
    }

    #[test]
    fn rejects_invalid_sylt_frames() {
        assert!(decode_sylt(&[]).is_none());
        assert!(decode_sylt(&[3, b'e', b'n', b'g', 1, 1, 0]).is_none()); // MPEG frames unsupported
        assert!(decode_sylt(&[9, b'e', b'n', b'g', 2, 1, 0]).is_none()); // invalid encoding
    }
}
