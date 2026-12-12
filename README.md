<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo-light.svg" width="216" alt="Veyra">
  </picture>
</p>

<p align="center">A local music player for Linux with word-by-word lyrics.</p>

<p align="center">
  <a href="https://github.com/68RTF/veyra/releases/tag/v1.1.0">Download 1.1.0</a> ·
  <a href="#installation">Installation</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <b>English</b> · <a href="README.ru.md">Русский</a>
</p>

![Veyra playing a track from a local album](docs/player.png)

<p align="center">
  <a href="docs/lyrics.png"><img src="docs/lyrics.png" width="49%" alt="Word highlighting and timing controls"></a>
  <a href="docs/queue.png"><img src="docs/queue.png" width="49%" alt="Queue with search and album artwork"></a>
</p>

## Installation

Choose your x86-64 package and run the command in the download directory. The package manager also installs GTK 3 and mpv.

| Download · x86-64 | Install |
| --- | --- |
| [Arch Linux](https://github.com/68RTF/veyra/releases/download/v1.1.0/veyra-1.1.0-1-x86_64.pkg.tar.zst) | `sudo pacman -U ./veyra-1.1.0-1-x86_64.pkg.tar.zst` |
| [Ubuntu 24.04](https://github.com/68RTF/veyra/releases/download/v1.1.0/veyra_1.1.0_ubuntu24.04_amd64.deb) | `sudo apt install ./veyra_1.1.0_ubuntu24.04_amd64.deb` |
| [Debian 13](https://github.com/68RTF/veyra/releases/download/v1.1.0/veyra_1.1.0_debian13_amd64.deb) | `sudo apt install ./veyra_1.1.0_debian13_amd64.deb` |

Launch Veyra from the applications menu or run `veyra ~/Music`. Drop a folder into the window to add it to the queue. Open **Текст песни** and double-click a timed line to play it again. The interface is in Russian.

Veyra remembers the queue between sessions. It preloads the next track for gapless playback, supports ReplayGain by track or album and works with MPRIS desktop controls.

## Lyrics and covers

Enhanced LRC follows each word. Regular LRC follows each line. For `Song.flac`, put `Song.lrc` or `Song.txt` in the same folder. A file you choose in the lyrics view takes priority. Veyra then checks nearby files, embedded lyrics and cached results. If none are available, it sends track details to LRCLIB.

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

## Queue performance

The first page appears while Veyra reads the rest of the tags. Times below are in milliseconds, before and after the 1.1.0 optimizations.

| WAV paths | First page | Full import |
| ---: | ---: | ---: |
| 100 | 185 → 80 | 565 → 142 |
| 1,000 | 217 → 110 | 3,380 → 177 |
| 10,000 | 241 → 108 | 31,638 → 410 |

Medians of three release runs per build on an Intel Core i5-13420H under Xvfb, without playback. The test used hard links to synthetic WAV files on tmpfs, a warm OS file cache and an empty Veyra cache. [Method, word timing and cache results](CHANGELOG.md#measurements)

## Build from source

Install stable Rust, a C compiler, `pkg-config`, GTK 3 development files and mpv. From the repository root, run

```sh
cargo build --release --locked --bins
./target/release/veyra
```

The [source archive](https://github.com/68RTF/veyra/releases/download/v1.1.0/veyra-1.1.0-source.tar.gz) includes Rust dependencies. Unpack it and run `cargo build --release --frozen --bins` inside `veyra-1.1.0` to build offline.

[Development and tests](CONTRIBUTING.md) · [Report an issue](https://github.com/68RTF/veyra/issues/new/choose)

## License

Copyright © 2026 68RTF. [GPL-3.0-only](LICENSE). Third-party components retain their own licenses.
