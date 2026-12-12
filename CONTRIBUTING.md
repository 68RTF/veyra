# Working on Veyra

Issues and pull requests are welcome in English or Russian. For a bug, include the shortest sequence that reproduces it, the Veyra version and your distribution. Remove personal paths, playlist links and account details from screenshots and logs.

## Build and run

Use stable Rust with Cargo, rustfmt and Clippy. Install the native dependencies for your distribution.

**Arch Linux**

```sh
sudo pacman -S --needed base-devel gtk3 mpv
```

**Debian 13 or Ubuntu 24.04**

```sh
sudo apt install build-essential pkg-config libgtk-3-dev mpv
```

From the repository root, build both the player and the playlist metadata exporter.

```sh
cargo build --locked --bins
./target/debug/veyra
```

Launching a second copy can send files to the running player. For an isolated test session on X11, use `scripts/test-session.sh ./target/debug/veyra`. It creates temporary data and cache directories and starts a private D-Bus session.

## Checks

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The default suite skips tests that need a display, external services or playback. Run the relevant checks below after Cargo has fetched the dependencies. They use synthetic tracks. The GTK checks need Bash, Python 3, FFmpeg, ImageMagick, Xvfb, xauth and D-Bus. The playback stress test also needs PyGObject and `pgrep`.

| Change | Check |
| --- | --- |
| Window, queue or settings | `scripts/test-session.sh scripts/check-ui.sh` |
| Order of background results | `scripts/test-session.sh scripts/check-ui.sh gtk_background_order` |
| Word timing | `scripts/test-session.sh scripts/check-ui.sh gtk_word_timing` |
| mpv IPC and playback | `cargo test --locked --bin veyra mpv::tests:: -- --include-ignored --test-threads=1` |
| MPRIS and second launch | `scripts/check-playback.sh` |
| Desktop entry | `desktop-file-validate veyra.desktop` |

The GTK smoke test writes screenshots to `artifacts/ui/`. The timing check compares GTK label updates with the mpv track position. Audio output goes to a null device.

## Measurements

```sh
scripts/test-session.sh scripts/check-import.sh 10000
BENCH_TRACKS=100000 BENCH_RUNS=3 scripts/bench.sh
```

The first command measures the GTK queue. The second measures file scanning, tags, covers and cache reads separately. Both use hard links under the temporary directory. To measure your own library, pass its path to `scripts/bench.sh`. Keep file names and paths out of public results.

For performance changes, compare release builds on the same machine and filesystem. Report the track count, formats, cache state, run count and median. Distinguish the first visible page from the full import. See the [1.1.0 measurements](CHANGELOG.md#measurements).

## Pull requests

Describe what changes for the listener, how to reproduce the old behavior and which checks you ran. Include a regression test when possible. For a visual change, show the affected view with sample data.

[GitHub Actions](.github/workflows/build.yml) builds packages for Arch Linux, Debian 13 and Ubuntu 24.04, plus a source archive with vendored Rust crates. To check a package locally, run the matching command on its target distribution as a regular user.

```sh
scripts/build-arch.sh
scripts/build-deb.sh debian13
scripts/build-deb.sh ubuntu24.04
scripts/build-source.sh
```

Packages go to `dist/`. The Arch build uses `makepkg`. Debian packages use `dpkg-deb`. Both require Python 3 and the Rust standard library license files.
