# Changelog

## [1.1.0](https://github.com/68RTF/veyra/releases/tag/v1.1.0) · 2026-12-12

### Playback and lyrics

- Enhanced LRC highlights each word at its timestamp. Seeking, pausing and changing speed now reset the playback clock correctly.
- Double-click a timed line to jump to it. Veyra applies both the file offset and your adjustment when seeking.
- Pick a local text file to override automatic lookup. Veyra keeps a copy and the timing adjustment in the user data directory. It can still read older copies from the cache.
- Veyra preloads the next track for gapless playback and supports ReplayGain by track or album. Desktop controls use MPRIS. Open files from a second launch or drop a folder into the current window.

### Library and reliability

- Folder scanning, sorting and metadata reads run in the background. A bounded channel replaces the old limit of 32 results every 100 ms. GTK gets regular time to handle input.
- The tag reader skips embedded artwork until the player needs it. Veyra uses lofty for metadata and ureq for HTTP. Playback no longer requires separate ffprobe, FFmpeg or curl commands.
- Background jobs track each request and file path. A late reply can no longer replace a newer selection or restore a removed track.
- Session writes and manual lyrics updates share one writer. If the saved session is malformed, Veyra tries to preserve a copy before replacing it.

### Measurements

These comparisons use the same local development snapshot before and after optimization. The previous public release was 0.8.0. It was not the benchmark baseline.

| GTK queue import | Before | After |
| --- | ---: | ---: |
| 1,000 WAV paths | 3.38 s | 0.177 s |
| 10,000 WAV paths | 31.638 s | 0.410 s |

Medians of three release runs on an Intel Core i5-13420H under Xvfb. The test uses hard links to synthetic WAV files on tmpfs, a warm OS file cache and an empty application cache. It waits for the first page and all metadata, then allows 60 ms for events and flushes the session. Playback is disabled. Disk speed and file contents affect real libraries.

In a separate GTK test at 2× playback, the player displayed 30 of 30 word changes, up from 24. The 95th percentile delay among displayed changes fell from 88.3 to 4.3 ms on the track timeline. The test measures label changes against the interpolated mpv position, with a null audio output. It does not measure speaker or display latency.

On 100,000 mixed WAV, MP3 and FLAC paths, repeat reads of cached tracks took 911 ms, up from 768 ms. The current reader also checks cached timing data and looks for manual lyrics in both storage locations.

Run the checks from the repository root with Rust, GTK 3 development files, mpv, Python 3, FFmpeg, ImageMagick, D-Bus and Xvfb installed.

```sh
cargo test --locked
scripts/check-ui.sh
scripts/check-ui.sh gtk_word_timing
scripts/check-import.sh 10000
scripts/bench.sh
```

## [0.8.0](https://github.com/68RTF/veyra/releases/tag/v0.8.0) · 2026-11-19

Added the spinning vinyl record and a lyrics view that follows the current line. Removed the SoundCloud downloader.
