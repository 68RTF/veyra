use serde::{Deserialize, Serialize};

const MAX_AUTO_WORD_DURATION_MS: u64 = 2000;
// Multiple timestamps expand one source line into many GTK rows and word lists.
pub(crate) const MAX_LINES: usize = 16_384;
const MAX_EXPANDED_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const INSTRUMENTAL_GAP_THRESHOLD_MS: u64 = 6500;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct LyricWord {
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct LyricLine {
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub text: String,
    #[serde(default)]
    pub words: Vec<LyricWord>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) enum LyricsKind {
    WordSynced,
    LineSynced,
    Plain,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct ParsedLyrics {
    pub kind: LyricsKind,
    #[serde(default)]
    pub lrc_offset_ms: i64,
    pub lines: Vec<LyricLine>,
}

impl Default for ParsedLyrics {
    fn default() -> Self {
        Self {
            kind: LyricsKind::Plain,
            lrc_offset_ms: 0,
            lines: Vec::new(),
        }
    }
}

pub(crate) fn parse_lrc(input: &str) -> ParsedLyrics {
    let mut lrc_offset_ms: i64 = 0;
    let mut timed: Vec<LyricLine> = Vec::new();
    let mut plain: Vec<LyricLine> = Vec::new();

    let mut budget = MAX_EXPANDED_BYTES;
    for raw in input.trim_start_matches('\u{feff}').split(['\r', '\n']) {
        let cleaned;
        let mut rest = raw.trim();
        if rest.contains('\0') {
            cleaned = rest.replace('\0', "�");
            rest = &cleaned;
        }
        if rest.is_empty() {
            continue;
        }

        // Check for [offset:±ms] header
        if let Some(offset) = parse_offset_header(rest) {
            lrc_offset_ms = offset;
            continue;
        }

        let mut stamps: Vec<u64> = Vec::new();
        while let Some(after_open) = rest.strip_prefix('[') {
            let Some((stamp, after)) = after_open.split_once(']') else {
                break;
            };
            let Some(ms) = parse_timestamp_ms(stamp) else {
                break;
            };
            if stamps.len() == MAX_LINES {
                return ParsedLyrics::default();
            }
            stamps.push(ms);
            rest = after.trim_start();
        }

        if !stamps.is_empty() {
            let (plain_text, base_words) = parse_enhanced_words(rest, stamps[0]);
            let base_start = stamps[0];
            stamps.sort_unstable();
            stamps.dedup();
            let expanded = plain_text.len()
                + std::mem::size_of_val(base_words.as_slice())
                + base_words.iter().map(|w| w.text.len()).sum::<usize>();
            let Some(remaining) = budget.checked_sub(expanded.saturating_mul(stamps.len())) else {
                return ParsedLyrics::default();
            };
            if timed.len() + stamps.len() > MAX_LINES {
                return ParsedLyrics::default();
            }
            budget = remaining;
            if stamps.len() == 1 {
                timed.push(LyricLine {
                    start_ms: base_start,
                    end_ms: None,
                    text: plain_text,
                    words: base_words,
                });
                continue;
            }
            for &line_start in &stamps {
                let delta = line_start as i128 - base_start as i128;
                let words = base_words
                    .iter()
                    .map(|w| LyricWord {
                        start_ms: shift_ms(w.start_ms, delta),
                        end_ms: w.end_ms.map(|e| shift_ms(e, delta)),
                        text: w.text.clone(),
                    })
                    .collect();
                timed.push(LyricLine {
                    start_ms: line_start,
                    end_ms: None,
                    text: plain_text.clone(),
                    words,
                });
            }
        } else if timed.is_empty()
            && !(rest.starts_with('[') && rest.contains(':') && rest.ends_with(']'))
        {
            if plain.len() == MAX_LINES || rest.len() > budget {
                return ParsedLyrics::default();
            }
            budget -= rest.len();
            plain.push(LyricLine {
                start_ms: 0,
                end_ms: None,
                text: rest.to_string(),
                words: Vec::new(),
            });
        }
    }

    if !timed.is_empty() {
        timed.sort_by_key(|line| line.start_ms);
        timed.dedup();
        fill_estimated_end_times(&mut timed);
        let has_words = timed.iter().any(|line| !line.words.is_empty());
        ParsedLyrics {
            kind: if has_words {
                LyricsKind::WordSynced
            } else {
                LyricsKind::LineSynced
            },
            lrc_offset_ms,
            lines: timed,
        }
    } else {
        ParsedLyrics {
            kind: LyricsKind::Plain,
            lrc_offset_ms: 0,
            lines: plain,
        }
    }
}

fn shift_ms(base: u64, delta: i128) -> u64 {
    let shifted = i128::from(base) + delta;
    shifted.clamp(0, i128::from(u64::MAX)) as u64
}

fn parse_offset_header(line: &str) -> Option<i64> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let (key, val) = inner.split_once(':')?;
    if !key.trim().eq_ignore_ascii_case("offset") {
        return None;
    }
    val.trim().parse::<i64>().ok()
}

pub(crate) fn parse_timestamp_ms(stamp: &str) -> Option<u64> {
    fn decimal(value: &str) -> Option<u64> {
        if !value.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        value.parse().ok()
    }
    let (minutes, seconds) = stamp.trim().split_once(':')?;
    let (seconds, fraction) = seconds.split_once(['.', ',']).unwrap_or((seconds, ""));
    let seconds = decimal(seconds)?;
    if seconds >= 60 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Round at the fourth decimal digit without floating point or allocation.
    let mut digits = fraction
        .bytes()
        .map(|b| u64::from(b - b'0'))
        .chain(std::iter::repeat(0));
    let millis = digits
        .by_ref()
        .take(3)
        .fold(0, |acc, digit| acc * 10 + digit)
        + u64::from(digits.next()? >= 5);
    decimal(minutes)?
        .checked_mul(60_000)?
        .checked_add(seconds * 1000 + millis)
}

fn parse_enhanced_words(body: &str, line_start_ms: u64) -> (String, Vec<LyricWord>) {
    if !body.contains('<') {
        return (body.to_owned(), Vec::new());
    }

    let mut words: Vec<LyricWord> = Vec::new();
    let mut rest = body;
    let mut start = line_start_ms;
    let mut ordered = true;
    while let Some((before, after_open)) = rest.split_once('<') {
        let Some((tag, after)) = after_open.split_once('>') else {
            break;
        };
        let Some(ts) = parse_timestamp_ms(tag) else {
            return (body.to_owned(), Vec::new());
        };
        ordered &= ts >= start;
        if !before.trim().is_empty() {
            words.push(LyricWord {
                start_ms: start,
                end_ms: Some(ts),
                text: before.to_owned(),
            });
        } else if let Some(prev) = words.last_mut() {
            prev.text.push_str(before);
        }
        start = ts;
        rest = after;
    }
    if rest.len() == body.len() {
        return (body.to_owned(), Vec::new());
    }
    if !rest.trim().is_empty() {
        words.push(LyricWord {
            start_ms: start,
            end_ms: None,
            text: rest.to_owned(),
        });
    }

    // Tags may delimit syllables. Keep exact source spacing and text order.
    let text: String = words.iter().map(|w| w.text.as_str()).collect();
    if !ordered {
        words.clear();
    }
    (text, words)
}

fn fill_estimated_end_times(lines: &mut [LyricLine]) {
    let mut rest = lines;
    while let Some(first) = rest.first() {
        let count = rest
            .iter()
            .take_while(|line| line.start_ms == first.start_ms)
            .count();
        let (group, later) = rest.split_at_mut(count);
        let next_start = later.first().map(|line| line.start_ms);
        for line in group {
            line.end_ms = next_start;
            let limit = next_start.unwrap_or(u64::MAX);
            if line.words.last().is_some_and(|word| word.start_ms >= limit) {
                // Inconsistent tags cannot be indexed without crossing the next line.
                line.words.clear();
                continue;
            }
            for word in &mut line.words {
                let end = word
                    .end_ms
                    .unwrap_or_else(|| word.start_ms.saturating_add(MAX_AUTO_WORD_DURATION_MS));
                word.end_ms = Some(end.min(limit));
            }
        }
        rest = later;
    }
}

// Keep negative pre-roll distinct from the very first timestamp at zero.
fn effective_time_ms(position_ms: u64, lrc_offset_ms: i64, user_offset_ms: i64) -> i128 {
    i128::from(position_ms) + i128::from(lrc_offset_ms) + i128::from(user_offset_ms)
}

pub(crate) fn seek_target_secs(line_start_ms: u64, lrc_offset_ms: i64, user_offset_ms: i64) -> f64 {
    let target = i128::from(line_start_ms) - i128::from(lrc_offset_ms) - i128::from(user_offset_ms);
    target.max(0) as f64 / 1000.0
}

pub(crate) fn active_line_index(
    lines: &[LyricLine],
    position_ms: u64,
    lrc_offset_ms: i64,
    user_offset_ms: i64,
) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let effective = effective_time_ms(position_ms, lrc_offset_ms, user_offset_ms);
    lines
        .partition_point(|line| i128::from(line.start_ms) <= effective)
        .checked_sub(1)
}

/// Last word whose onset has passed. A sung word stays highlighted through gaps.
pub(crate) fn active_word_index(
    line: &LyricLine,
    position_ms: u64,
    lrc_offset_ms: i64,
    user_offset_ms: i64,
) -> Option<usize> {
    if line.words.is_empty() {
        return None;
    }
    let effective = effective_time_ms(position_ms, lrc_offset_ms, user_offset_ms);
    line.words
        .partition_point(|word| i128::from(word.start_ms) <= effective)
        .checked_sub(1)
}

/// Returns remaining ms if playback is currently inside a long instrumental pause (> 6.5s).
pub(crate) fn instrumental_pause_gap_ms(
    lines: &[LyricLine],
    active: Option<usize>,
    position_ms: u64,
    lrc_offset_ms: i64,
    user_offset_ms: i64,
) -> Option<u64> {
    if lines.is_empty() {
        return None;
    }
    let effective = effective_time_ms(position_ms, lrc_offset_ms, user_offset_ms);
    match active {
        None => {
            let first_start = lines[0].start_ms;
            if first_start >= INSTRUMENTAL_GAP_THRESHOLD_MS && effective < i128::from(first_start) {
                let remaining =
                    u64::try_from(i128::from(first_start) - effective).unwrap_or(u64::MAX);
                (remaining >= 1000).then_some(remaining)
            } else {
                None
            }
        }
        Some(idx) => {
            let current = lines.get(idx)?;
            let next = lines.get(idx + 1)?;
            let gap = next.start_ms.saturating_sub(current.start_ms);
            if gap < INSTRUMENTAL_GAP_THRESHOLD_MS {
                return None;
            }
            let current_spoken_end = current
                .words
                .last()
                .and_then(|w| w.end_ms)
                .unwrap_or_else(|| current.start_ms.saturating_add(3500));
            if effective >= i128::from(current_spoken_end) && effective < i128::from(next.start_ms)
            {
                let remaining = next.start_ms - effective as u64;
                (remaining >= 1000).then_some(remaining)
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_lrc_repeated_timestamps_and_offset() {
        let input = "\u{feff}[ar:Artist]\n[offset:+250]\n[00:20.50]Later line\n[00:02.25][00:10.00]Chorus\n[00:NaN]Bad\n[00:-1]Bad2";
        let parsed = parse_lrc(input);
        assert_eq!(parsed.kind, LyricsKind::LineSynced);
        assert_eq!(parsed.lrc_offset_ms, 250);
        assert_eq!(parsed.lines.len(), 3);
        assert_eq!(parsed.lines[0].start_ms, 2250);
        assert_eq!(parsed.lines[0].text, "Chorus");
        assert_eq!(parsed.lines[0].end_ms, Some(10_000));
        assert_eq!(parsed.lines[1].start_ms, 10_000);
        assert_eq!(parsed.lines[1].text, "Chorus");
        assert_eq!(parsed.lines[2].start_ms, 20_500);
        assert_eq!(parsed.lines[2].text, "Later line");
        assert_eq!(parsed.lines[2].end_ms, None);
    }

    #[test]
    fn parses_enhanced_lrc_and_estimates_word_end_ms() {
        let input =
            "[00:01.00]<00:01.00>Hello <00:01.50>world <00:02.00>today\n[00:10.00]Next line";
        let parsed = parse_lrc(input);
        assert_eq!(parsed.kind, LyricsKind::WordSynced);
        assert_eq!(parsed.lines.len(), 2);
        let line = &parsed.lines[0];
        assert_eq!(line.text, "Hello world today");
        assert_eq!(line.words.len(), 3);
        assert_eq!(line.words[0].start_ms, 1000);
        assert_eq!(line.words[0].end_ms, Some(1500));
        assert_eq!(line.words[1].start_ms, 1500);
        assert_eq!(line.words[1].end_ms, Some(2000));
        assert_eq!(line.words[2].start_ms, 2000);
        // Capped at MAX_AUTO_WORD_DURATION_MS (2000ms) since next line is 8s away
        assert_eq!(line.words[2].end_ms, Some(4000));
    }

    #[test]
    fn falls_back_to_plain_text_when_no_timestamps() {
        let parsed = parse_lrc("[ar:Artist]\nLine one\nLine two");
        assert_eq!(parsed.kind, LyricsKind::Plain);
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].text, "Line one");
        assert_eq!(parsed.lines[1].text, "Line two");
    }

    #[test]
    fn partition_point_finds_active_line_and_word_with_offsets_and_seeking() {
        let input =
            "[offset:100]\n[00:02.00]<00:02.00>One <00:02.50>two <00:03.20>three\n[00:05.00]Second";
        let parsed = parse_lrc(input);

        // Before first line
        assert_eq!(active_line_index(&parsed.lines, 500, 100, 0), None);
        // At 1900ms + 100ms lrc_offset = 2000ms -> line 0, word 0
        assert_eq!(active_line_index(&parsed.lines, 1900, 100, 0), Some(0));
        assert_eq!(active_word_index(&parsed.lines[0], 1900, 100, 0), Some(0));
        // Forward to word 2
        assert_eq!(active_word_index(&parsed.lines[0], 3150, 100, 0), Some(2));
        // User offset shifts backward (-300ms): 3150 + 100 - 300 = 2950 -> word 1
        assert_eq!(
            active_word_index(&parsed.lines[0], 3150, 100, -300),
            Some(1)
        );
        // Forward to line 1
        assert_eq!(active_line_index(&parsed.lines, 4950, 100, 0), Some(1));
        // Seek backward to line 0
        assert_eq!(active_line_index(&parsed.lines, 2400, 100, 0), Some(0));
    }

    #[test]
    fn detects_long_instrumental_pause() {
        let parsed = parse_lrc("[00:10.00]Intro done\n[00:22.00]After solo");
        // Intro > 6.5s
        assert!(instrumental_pause_gap_ms(&parsed.lines, None, 2000, 0, 0).is_some());
        // Mid-interlude after line 0
        assert!(instrumental_pause_gap_ms(&parsed.lines, Some(0), 15_000, 0, 0).is_some());
        // Right before next line (< 1s left)
        assert!(instrumental_pause_gap_ms(&parsed.lines, Some(0), 21_500, 0, 0).is_none());
    }
    #[test]
    fn exact_boundaries_and_negative_preroll_survive_seek_roundtrip() {
        let parsed = parse_lrc("[00:00]<00:00>один <00:01>два<00:01.5>\n[00:02]три");
        for (embedded, manual) in [(0, -100), (-350, 50), (100, -500)] {
            let at = |t| (seek_target_secs(t, embedded, manual) * 1000.).round() as u64;
            for (idx, line) in parsed.lines.iter().enumerate() {
                let t = at(line.start_ms);
                assert_eq!(
                    active_line_index(&parsed.lines, t - 1, embedded, manual),
                    idx.checked_sub(1)
                );
                assert_eq!(
                    active_line_index(&parsed.lines, t, embedded, manual),
                    Some(idx)
                );
            }
            let word_at = |t| active_word_index(&parsed.lines[0], t, embedded, manual);
            assert_eq!(word_at(at(0) - 1), None);
            assert_eq!(word_at(at(1000) - 1), Some(0));
            assert_eq!(word_at(at(1000)), Some(1));
            assert_eq!(word_at(at(1800)), Some(1));
        }
    }

    #[test]
    fn preserves_unicode_spacing_and_repeats_on_cr_only_lines() {
        let parsed = parse_lrc("\u{feff}[offset:-80]\r[00:04][00:01]<00:04>星<00:04.2>空<00:04.3> <00:04.4>🌙\r[00:08]конец\r\n");
        assert_eq!(parsed.lrc_offset_ms, -80);
        assert_eq!(parsed.lines.len(), 3);
        for line in &parsed.lines[..2] {
            assert_eq!(line.text, "星空 🌙");
            assert_eq!(
                line.words
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<String>(),
                line.text
            );
            assert_eq!(line.words[1].start_ms, line.start_ms + 200);
            assert_eq!(line.words[1].end_ms, Some(line.start_ms + 300));
            assert_eq!(line.words[2].start_ms, line.start_ms + 400);
        }
    }

    #[test]
    fn malformed_word_order_falls_back_to_text_and_ends_respect_next_line() {
        let parsed = parse_lrc(
            "[00:01]<00:01>one <00:03>two <00:02>three\n[00:04]<00:04>ok<00:09>\n[00:05]next",
        );
        assert_eq!(parsed.lines[0].text, "one two three");
        assert!(parsed.lines[0].words.is_empty());
        assert_eq!(parsed.lines[1].words[0].end_ms, Some(5000));
    }

    #[test]
    fn decimal_timestamps_reject_overflow_and_scientific_notation() {
        assert_eq!(parse_timestamp_ms("01:02,0055"), Some(62006));
        assert_eq!(parse_timestamp_ms("03:59.9999"), Some(240000));
        for stamp in ["00:1e1", "18446744073709551615:59", "00:60", "00:2..0"] {
            assert_eq!(parse_timestamp_ms(stamp), None);
        }
    }

    #[test]
    fn repeated_line_expansion_is_bounded() {
        let raw = "[00:01]".repeat(512) + &"歌".repeat(16_384);
        let parsed = parse_lrc(&raw);
        assert_eq!(parsed.lines.len(), 1);
        let stamps = (0..512).map(|i| format!("[{i}:00]")).collect::<String>();
        assert!(parse_lrc(&(stamps + &"歌".repeat(16_384))).lines.is_empty());
    }
    #[test]
    fn binary_search_matches_linear_scan_during_seeks_with_duplicate_stamps() {
        let parsed = parse_lrc("[00:05]конец\n[00:00]начало\n[00:02]вариант\n[00:02]<00:02>раз <00:02>два <00:03.125>три");
        let mut seed = 41_u64;
        for _ in 0..10_000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let position = seed % 8_000;
            let embedded = ((seed >> 24) % 4001) as i64 - 2000;
            let manual = ((seed >> 40) % 4001) as i64 - 2000;
            let time = position as i64 + embedded + manual;
            let expected = parsed
                .lines
                .iter()
                .rposition(|line| line.start_ms as i64 <= time);
            assert_eq!(
                active_line_index(&parsed.lines, position, embedded, manual),
                expected
            );
            if let Some(idx) = expected {
                let line = &parsed.lines[idx];
                let word = line
                    .words
                    .iter()
                    .rposition(|word| word.start_ms as i64 <= time);
                assert_eq!(active_word_index(line, position, embedded, manual), word);
            }
        }
    }
}
