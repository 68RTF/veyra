use crate::lyrics_parser::{LyricLine, LyricWord};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    #[serde(default)]
    pub track_number: Option<u32>,
    pub duration: f64,
    pub cover_path: Option<PathBuf>,
    pub lyrics: Vec<Lyric>,
    #[serde(default)]
    pub lyrics_offset_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Lyric {
    pub time: Option<f64>,
    pub text: String,
    #[serde(default)]
    pub words: Vec<LyricWord>,
}

impl Lyric {
    pub(crate) fn from_parsed(line: LyricLine, timed: bool) -> Self {
        Self {
            time: timed.then_some(line.start_ms as f64 / 1000.0),
            text: line.text,
            words: line.words,
        }
    }

    fn start_ms(&self) -> u64 {
        self.time
            .filter(|t| t.is_finite() && *t >= 0.0)
            .map_or(0, |t| (t * 1000.0).round() as u64)
    }

    pub(crate) fn matches_line(&self, line: &LyricLine) -> bool {
        self.start_ms() == line.start_ms && self.text == line.text && self.words == line.words
    }

    pub(crate) fn to_lyric_line(&self) -> LyricLine {
        LyricLine {
            start_ms: self.start_ms(),
            end_ms: None,
            text: self.text.clone(),
            words: self.words.clone(),
        }
    }
}

pub(crate) fn next_index(
    current: usize,
    count: usize,
    direction: isize,
    repeat: usize,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    if direction < 0 {
        return Some(if current == 0 && repeat == 1 {
            count - 1
        } else {
            current.saturating_sub(1)
        });
    }
    if current + 1 < count {
        Some(current + 1)
    } else if repeat == 1 {
        Some(0)
    } else {
        None
    }
}

pub(crate) fn peek_next_index(
    tracks: &[Track],
    current: Option<usize>,
    repeat: usize,
    shuffle: bool,
    play_next: Option<&Path>,
) -> Option<usize> {
    if tracks.is_empty() || repeat == 2 {
        return None;
    }
    if let Some(path) = play_next {
        if let Some(index) = tracks.iter().position(|track| track.path == path) {
            return Some(index);
        }
    }
    if shuffle {
        return None;
    }
    let current = current?;
    next_index(current, tracks.len(), 1, repeat)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(name: &str) -> Track {
        Track {
            path: PathBuf::from(format!("/music/{name}.mp3")),
            title: name.into(),
            artist: "Artist".into(),
            album: String::new(),
            track_number: None,
            duration: 120.0,
            cover_path: None,
            lyrics: Vec::new(),
            lyrics_offset_ms: 0,
        }
    }

    #[test]
    fn next_index_handles_bounds_and_repeat() {
        assert_eq!(next_index(0, 0, 1, 0), None);
        assert_eq!(next_index(0, 3, 1, 0), Some(1));
        assert_eq!(next_index(2, 3, 1, 0), None);
        assert_eq!(next_index(2, 3, 1, 1), Some(0));
        assert_eq!(next_index(0, 3, -1, 0), Some(0));
        assert_eq!(next_index(0, 3, -1, 1), Some(2));
        assert_eq!(next_index(2, 3, -1, 0), Some(1));
    }

    #[test]
    fn peek_next_respects_play_next_repeat_track_and_shuffle() {
        let tracks = vec![sample_track("a"), sample_track("b"), sample_track("c")];
        assert_eq!(peek_next_index(&tracks, Some(0), 0, false, None), Some(1));
        assert_eq!(
            peek_next_index(&tracks, Some(0), 0, false, Some(Path::new("/music/c.mp3"))),
            Some(2)
        );
        assert_eq!(peek_next_index(&tracks, Some(0), 2, false, None), None);
        assert_eq!(peek_next_index(&tracks, Some(0), 0, true, None), None);
        assert_eq!(peek_next_index(&tracks, Some(2), 1, false, None), Some(0));
    }
}
