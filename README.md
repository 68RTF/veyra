**English** · [Русский](README.ru.md)

# Veyra

A local music player for Linux. Drop a folder into the queue, open the lyrics and double-click a line to hear it again.

![Linux · Rust · GTK 3 · mpv](assets/readme-stack.svg)

[Download Veyra 1.1.0](https://github.com/68RTF/veyra/releases/tag/v1.1.0) · [Installation](#installation) · [Build from source](#build-from-source)

![Veyra playing a track with album art and a vinyl record](docs/player.png)

## Installation

Download the package for your distribution and run the matching command from the download directory.

| Linux distribution | Install on x86-64 |
| --- | --- |
| Arch Linux | `sudo pacman -U ./veyra-1.1.0-1-x86_64.pkg.tar.zst` |
| Ubuntu 24.04 | `sudo apt install ./veyra_1.1.0_ubuntu24.04_amd64.deb` |
| Debian 13 | `sudo apt install ./veyra_1.1.0_debian13_amd64.deb` |

Open Veyra from your applications menu or run `veyra ~/Music`. Opening another file sends it to the same window. The queue and playback settings survive a restart.

## What's new in 1.1.0

Large folders start filling the queue while Veyra reads tags in the background. In a release build under Xvfb, importing 10,000 synthetic WAV paths took **0.41 s**, down from **31.64 s** in the same test before optimization. Both figures are medians of three runs on tmpfs with hard links, a warm OS file cache and an empty Veyra cache. [More results and test commands](CHANGELOG.md)

Enhanced LRC follows individual words, including after a seek or speed change. You can also use regular LRC or plain text. The player preloads the next track for gapless playback, supports ReplayGain by track or album and works with MPRIS desktop controls.

## Lyrics and covers

For `Song.flac`, put `Song.lrc` or `Song.txt` in the same folder. A file you choose in the lyrics view takes priority. Veyra then checks nearby files, embedded lyrics and cached results. If none are available, it sends track details to LRCLIB.

If the lyrics appear late, click `+0.1s`. If they appear early, click `−0.1s`. The middle button resets the adjustment. Veyra saves the adjustment and a copy of your chosen lyrics per track path in `$XDG_DATA_HOME/own-player/lyrics`, normally `~/.local/share/own-player/lyrics`.

Scroll to read ahead. Automatic scrolling resumes after five seconds. The `•••` indicator marks long instrumental breaks.

Veyra picks up nearby and embedded artwork. For optional Yandex Music artwork lookup, export playlist metadata with `ym-export 'PLAYLIST_URL' -o playlist.csv` and select the CSV in Settings. The export contains no audio.

## Shortcuts

| Keys | Action |
| --- | --- |
| Space · M | Play or pause · Mute or unmute |
| ← / → · Shift + ← / → | Seek five seconds · Previous or next track |
| ↑ / ↓ | Adjust volume by 5% |
| Ctrl + F or / · Esc | Search the queue · Leave search or close Settings |
| Ctrl + O · Ctrl + Shift + O | Add files · Add a folder |

## Build from source

Use a current stable Rust toolchain, GTK 3 development files and `pkg-config`. Playback requires mpv. Veyra reads tags with lofty and makes HTTP requests with ureq.

```sh
cargo build --release --locked --bins
./target/release/veyra
```

The [source archive with Rust dependencies](https://github.com/68RTF/veyra/releases/download/v1.1.0/veyra-1.1.0-source.tar.gz) also supports `cargo build --release --frozen --bins`.

## License

Copyright © 2026 68RTF. [GPL-3.0-only](LICENSE). Third-party components retain their own licenses.
