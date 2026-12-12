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

The baseline was a local build before optimization. The previous public release was 0.8.0.

**Queue import.** Median of three release runs per build on an Intel Core i5-13420H. GTK ran under Xvfb at 900 × 620 with playback disabled. Each run started with an empty Veyra cache and a warm OS file cache. The test used hard links to synthetic 8 kHz WAV files on tmpfs.

| WAV paths | First page, before → after | Full import, before → after |
| ---: | ---: | ---: |
| 100 | 185 → 80 ms | 565 → 142 ms |
| 1,000 | 217 → 110 ms | 3,380 → 177 ms |
| 10,000 | 241 → 108 ms | 31,638 → 410 ms |

The first page holds up to 120 tracks. Full import includes that page, all metadata, 60 ms for pending events and a session flush. A library of distinct files on disk can take longer.

**Word timing.** At 2× speed, GTK registered 30 of 30 word changes, up from 24. The 95th percentile delay for observed changes fell from 88.3 to 4.3 ms on the track timeline. Each build ran once in debug mode under Xvfb with words spaced 120 ms apart. The test compares GTK label changes with the interpolated mpv position using null audio output. It excludes speaker and display latency.

**Cache reads.** In a separate test of 100,000 WAV, MP3 and FLAC paths, the median time for repeat reads increased from 768 to 911 ms. Both builds ran three times on the same logical CPU with a warm OS cache on tmpfs. The reader now validates timing data and checks both locations for manually selected lyrics.

[Run the checks](CONTRIBUTING.md#measurements) · [Download 1.1.0](https://github.com/68RTF/veyra/releases/tag/v1.1.0)

## [0.8.0](https://github.com/68RTF/veyra/releases/tag/v0.8.0) · 2026-11-19

Added the spinning vinyl record and a lyrics view that follows the current line. Removed the SoundCloud downloader.
