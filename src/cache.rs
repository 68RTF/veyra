use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn cache_root() -> Option<PathBuf> {
    cache_root_from(
        std::env::var_os("XDG_CACHE_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn cache_root_from(xdg_cache: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    let base = xdg_cache
        .filter(|value| Path::new(value).is_absolute())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|value| Path::new(value).is_absolute())
                .map(|home| PathBuf::from(home).join(".cache"))
        })?;
    Some(base.join("veyra"))
}

pub(crate) fn covers_dir() -> Option<PathBuf> {
    Some(cache_root()?.join("covers"))
}

pub(crate) fn lyrics_dir() -> Option<PathBuf> {
    Some(cache_root()?.join("lyrics"))
}

pub(crate) fn metadata_dir() -> Option<PathBuf> {
    Some(cache_root()?.join("metadata"))
}

pub(crate) fn fnv1a_64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(14695981039346656037u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(1099511628211)
    })
}

pub(crate) fn read_limited(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Слишком большой файл",
        ));
    }
    Ok(bytes)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, |file| file.write_all(bytes))
}

pub(crate) fn write_atomic_with(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Некорректный путь"))?;
    fs::create_dir_all(parent)?;
    let (temporary, mut file) = loop {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(".veyra.tmp-{}-{seq}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = write(&mut file)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

pub(crate) fn data_root() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|home| home.join(".local/share"))
        })
        .map(|root| root.join("own-player"))
}

fn user_lyrics_dir() -> io::Result<PathBuf> {
    data_root()
        .map(|root| root.join("lyrics"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Не найден каталог данных"))
}

pub(crate) fn read_lyrics_file(path: &Path) -> io::Result<String> {
    let bytes = read_limited(path, 4 * 1024 * 1024)?;
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(crate) fn file_uri(path: &Path) -> Option<String> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut uri = String::from("file://");
    for &byte in absolute.as_os_str().as_bytes() {
        let unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~');
        if unreserved {
            uri.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    Some(uri)
}

pub(crate) fn lyrics_offset_path_in(dir: &Path, track_path: &Path) -> PathBuf {
    let key = fnv1a_64(track_path.to_string_lossy().as_bytes());
    dir.join(format!("{key:016x}-offset.json"))
}

pub(crate) fn read_lyrics_offset_in(dir: &Path, track_path: &Path) -> i64 {
    let path = lyrics_offset_path_in(dir, track_path);
    read_limited(&path, 64)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<i64>(&bytes).ok())
        .unwrap_or(0)
        .clamp(-30_000, 30_000)
}

pub(crate) fn write_lyrics_offset_in(
    dir: &Path,
    track_path: &Path,
    offset_ms: i64,
) -> io::Result<()> {
    let path = lyrics_offset_path_in(dir, track_path);
    // An explicit zero also overrides a legacy offset in XDG_CACHE_HOME.
    let bytes = serde_json::to_vec(&offset_ms)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    write_atomic(&path, &bytes)
}

pub(crate) fn read_lyrics_offset(track_path: &Path) -> i64 {
    if let Ok(dir) = user_lyrics_dir() {
        if lyrics_offset_path_in(&dir, track_path).exists() {
            return read_lyrics_offset_in(&dir, track_path);
        }
    }
    lyrics_dir().map_or(0, |dir| read_lyrics_offset_in(&dir, track_path))
}

pub(crate) fn write_lyrics_offset(track_path: &Path, offset_ms: i64) -> io::Result<()> {
    write_lyrics_offset_in(&user_lyrics_dir()?, track_path, offset_ms)
}

fn manual_path(dir: &Path, track_path: &Path) -> PathBuf {
    let key = fnv1a_64(track_path.as_os_str().as_bytes());
    dir.join(format!("{key:016x}-manual.lrc"))
}

pub(crate) fn read_manual_lyrics(track_path: &Path) -> Option<String> {
    [user_lyrics_dir().ok(), lyrics_dir()]
        .into_iter()
        .flatten()
        .find_map(|dir| {
            read_lyrics_file(&manual_path(&dir, track_path))
                .ok()
                .filter(|text| !text.trim().is_empty())
        })
}

pub(crate) fn write_manual_lyrics(track_path: &Path, content: &str) -> io::Result<()> {
    write_atomic(
        &manual_path(&user_lyrics_dir()?, track_path),
        content.as_bytes(),
    )
}

#[cfg(test)]
pub(crate) fn remove_test_manual(track_path: &Path) {
    fs::remove_file(manual_path(&user_lyrics_dir().unwrap(), track_path)).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_xdg_cache_with_home_fallback() {
        assert_eq!(
            cache_root_from(
                Some(OsStr::new("/tmp/xdg-cache")),
                Some(OsStr::new("/home/u"))
            ),
            Some(PathBuf::from("/tmp/xdg-cache/veyra"))
        );
        assert_eq!(
            cache_root_from(Some(OsStr::new("")), Some(OsStr::new("/home/u"))),
            Some(PathBuf::from("/home/u/.cache/veyra"))
        );
        assert_eq!(
            cache_root_from(None, Some(OsStr::new("/home/u"))),
            Some(PathBuf::from("/home/u/.cache/veyra"))
        );
        assert_eq!(cache_root_from(None, None), None);
    }

    #[test]
    fn write_atomic_creates_replaces_and_leaves_no_temp_files() {
        let dir = std::env::temp_dir().join(format!("veyra-cache-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let target = dir.join("covers/cover.jpg");

        write_atomic(&target, b"first").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first");

        write_atomic(&target, b"second").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");

        let entries: Vec<_> = fs::read_dir(dir.join("covers"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(entries, vec![OsStr::new("cover.jpg")]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_uri_encodes_spaces_hash_and_unicode() {
        let path = Path::new("/tmp/Обложка #1.jpg");
        let uri = file_uri(path).unwrap();
        assert!(uri.starts_with("file:///tmp/"));
        assert!(uri.contains("%20%231.jpg"));
        assert!(!uri.contains(' '));
        assert!(!uri.contains('#'));
        assert_eq!(glib::filename_from_uri(&uri).unwrap().0, path);
    }

    #[test]
    fn lyrics_offset_persists_and_resets_in_disk_cache() {
        let dir =
            std::env::temp_dir().join(format!("veyra-offset-cache-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let track = Path::new("/music/artist/song.flac");

        assert_eq!(read_lyrics_offset_in(&dir, track), 0);
        write_lyrics_offset_in(&dir, track, 300).unwrap();
        assert_eq!(read_lyrics_offset_in(&dir, track), 300);

        write_lyrics_offset_in(&dir, track, -200).unwrap();
        assert_eq!(read_lyrics_offset_in(&dir, track), -200);

        write_lyrics_offset_in(&dir, track, 0).unwrap();
        assert_eq!(read_lyrics_offset_in(&dir, track), 0);

        let _ = fs::remove_dir_all(&dir);
    }
}
