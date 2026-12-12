// Run through scripts/bench.sh for repeated measurements and optional ffprobe checks.
#![allow(dead_code)]
#[path = "../src/cache.rs"]
mod cache;
#[path = "../src/http.rs"]
mod http;
#[path = "../src/library.rs"]
mod library;
#[path = "../src/lyrics.rs"]
mod lyrics;
#[path = "../src/lyrics_parser.rs"]
mod lyrics_parser;
#[path = "../src/metadata.rs"]
mod metadata;
#[path = "../src/queue.rs"]
mod queue;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Serialize, Deserialize)]
struct CachedEntry {
    path: PathBuf,
    title: String,
    artist: String,
    album: String,
    track_number: Option<u32>,
    duration: f64,
}

fn elapsed(label: &str, start: Instant) {
    println!("{label}_MS={:.4}", start.elapsed().as_secs_f64() * 1000.0);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = env::args_os()
        .nth(1)
        .ok_or("Usage: bench_scan <music_dir>")?;
    let scratch = glib::mkdtemp(env::temp_dir().canonicalize()?.join("veyra-bench-XXXXXX"))
        .ok_or("Cannot create isolated cache directory")?;
    env::set_var("XDG_CACHE_HOME", &scratch);
    env::set_var("XDG_DATA_HOME", &scratch);
    let result = scan(Path::new(&dir), &scratch);
    fs::remove_dir_all(scratch)?;
    result
}

fn scan(dir: &Path, scratch: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut files = Vec::new();
    let start = Instant::now();
    library::collect_audio(dir, &mut files);
    elapsed("WALK", start);
    let start = Instant::now();
    files.sort();
    files.dedup();
    let count = files.len();
    files.retain(|p| p.to_str().is_some());
    elapsed("SORT_DEDUP", start);
    println!("NON_UTF8={}", count - files.len());
    println!("COUNT={}", files.len());
    if files.is_empty() {
        return Err("No audio files found".into());
    }

    let start = Instant::now();
    let queue: Vec<_> = files.iter().cloned().map(library::preview_track).collect();
    elapsed("PREVIEW", start);
    drop(std::hint::black_box(queue));

    for label in ["READ_TRACK_EMPTY", "READ_TRACK_REPEAT"] {
        let start = Instant::now();
        for path in &files {
            std::hint::black_box(library::read_track(path.clone()));
        }
        elapsed(label, start);
    }
    let metadata_dir = cache::metadata_dir().ok_or("No metadata directory")?;
    let cached = fs::read_dir(&metadata_dir).map_or(0, |entries| entries.flatten().count());
    println!("METADATA_FILES={cached}");
    // Bound scratch usage before the second batch of JSON files.
    if metadata_dir.exists() {
        fs::remove_dir_all(metadata_dir)?;
    }

    let start = Instant::now();
    let mut entries = Vec::with_capacity(files.len());
    for path in &files {
        if let Some(meta) = metadata::read_metadata(path) {
            entries.push(CachedEntry {
                path: path.clone(),
                title: meta.title.unwrap_or_default(),
                artist: meta.artist.unwrap_or_default(),
                album: meta.album.unwrap_or_default(),
                track_number: meta.track_number,
                duration: meta.duration,
            });
        }
    }
    elapsed("LOFTY", start);
    println!("LOFTY_ERRORS={}", files.len() - entries.len());
    println!(
        "MISSING_DURATION={}",
        entries.iter().filter(|e| e.duration <= 0.0).count()
    );
    println!(
        "MISSING_TITLE={}",
        entries.iter().filter(|e| e.title.is_empty()).count()
    );

    let start = Instant::now();
    let covers = files
        .iter()
        .filter_map(|p| metadata::extract_embedded_cover(p))
        .count();
    elapsed("COVER_PROBE", start);
    println!("COVERS={covers}");

    // Keep the original small JSON workload separate from read_track and its full cache schema.
    let json_dir = scratch.join("json");
    fs::create_dir(&json_dir)?;
    let mut paths = Vec::with_capacity(entries.len());
    let start = Instant::now();
    for entry in &entries {
        let key = cache::fnv1a_64(entry.path.to_string_lossy().as_bytes());
        let path = json_dir.join(format!("{key:016x}.json"));
        cache::write_atomic(&path, &serde_json::to_vec(entry)?)?;
        paths.push(path);
    }
    elapsed("JSON_WRITE", start);
    let start = Instant::now();
    for (path, expected) in paths.iter().zip(&entries) {
        let entry: CachedEntry = serde_json::from_slice(&fs::read(path)?)?;
        if entry.path != expected.path
            || entry.title != expected.title
            || entry.artist != expected.artist
            || entry.album != expected.album
            || entry.track_number != expected.track_number
            || (entry.duration - expected.duration).abs() > 0.000001
        {
            return Err("Cache round trip failed".into());
        }
    }
    elapsed("JSON_READ", start);

    if env::var("BENCH_FFPROBE").as_deref() == Ok("1") && files.len() <= 100 {
        compare_ffprobe(&files, &entries)?;
    }
    Ok(())
}

fn compare_ffprobe(files: &[PathBuf], entries: &[CachedEntry]) -> std::io::Result<()> {
    // Includes process startup and JSON. Only compare fields available from both readers.
    let mut errors = 0;
    let mut mismatches = 0;
    let mut max_delta_ms = 0.0_f64;
    let mut matched = 0;
    let start = Instant::now();
    for path in files {
        let output = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-show_entries",
                "format=duration:format_tags=title,artist,album,track",
                "-of",
                "json",
            ])
            .arg(path)
            .output()?;
        let Some(format) = serde_json::from_slice::<Value>(&output.stdout)
            .ok()
            .filter(|_| output.status.success())
            .and_then(|mut data| data.get_mut("format").map(Value::take))
        else {
            errors += 1;
            continue;
        };
        let Some(meta) = entries.iter().find(|entry| &entry.path == path) else {
            continue;
        };
        matched += 1;
        let tags = &format["tags"];
        let track = tags["track"]
            .as_str()
            .and_then(|t| t.split('/').next()?.parse().ok());
        if tags["title"].as_str().unwrap_or_default() != meta.title
            || tags["artist"].as_str().unwrap_or_default() != meta.artist
            || tags["album"].as_str().unwrap_or_default() != meta.album
            || track != meta.track_number
        {
            mismatches += 1;
        }
        if let Some(duration) = format["duration"]
            .as_str()
            .and_then(|v| v.parse::<f64>().ok())
        {
            max_delta_ms = max_delta_ms.max((duration - meta.duration).abs() * 1000.0);
        } else {
            errors += 1;
        }
    }
    elapsed("FFPROBE", start);
    println!("FFPROBE_ERRORS={errors}");
    println!("COMPARED={matched}");
    println!("TAG_MISMATCHES={mismatches}");
    println!("MAX_DURATION_DELTA_MS={max_delta_ms:.3}");
    let start = Instant::now();
    for _ in 0..10 {
        if !Command::new("ffprobe")
            .arg("-version")
            .output()?
            .status
            .success()
        {
            return Err(std::io::Error::other("ffprobe -version failed"));
        }
    }
    elapsed("FFPROBE_VERSION_X10", start);
    Ok(())
}
