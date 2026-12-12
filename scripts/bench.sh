#!/usr/bin/env bash
# scripts/bench.sh [music_dir] or BENCH_TRACKS=100000 BENCH_RUNS=5 scripts/bench.sh
set -euo pipefail

MUSIC_DIR=${1:-}
if [[ -n "$MUSIC_DIR" ]]; then
  MUSIC_DIR=$(realpath -e -- "$MUSIC_DIR")
  [[ -d "$MUSIC_DIR" ]] || { echo "Expected a music directory" >&2; exit 1; }
fi
cd "$(dirname "$0")/.."
TMP_DIR=$(realpath -- "$(mktemp -d)")
trap 'rm -rf -- "$TMP_DIR"' EXIT
export TMPDIR="$TMP_DIR"

if [[ -z "$MUSIC_DIR" ]]; then
  MUSIC_DIR="$TMP_DIR/music"
  mkdir "$MUSIC_DIR"
  # Reuse a few inodes so 100k paths fit on tmpfs. This measures a warm OS file cache.
  audio=(-v error -f lavfi -i "sine=frequency=440:duration=2")
  tags=(-metadata title="Benchmark Track" -metadata artist="Veyra" -metadata album="Album" -metadata track=1)
  ffmpeg "${audio[@]}" "${tags[@]}" "$TMP_DIR/song.flac"
  if ! ffmpeg "${audio[@]}" -c:a libmp3lame "${tags[@]}" "$TMP_DIR/song.mp3"; then
    echo "MP3 encoder unavailable, using FLAC and WAV" >&2
    rm -f -- "$TMP_DIR/song.mp3"
  fi
  ffmpeg "${audio[@]}" "$TMP_DIR/song.wav"
  image=(testsrc=size=2048x2048:duration=1)
  if [[ "${BENCH_LARGE_ART:-0}" == 1 ]]; then
    image=(testsrc2=size=2048x2048:duration=1 -vf noise=alls=60:allf=u:all_seed=1)
  fi
  ffmpeg -v error -f lavfi -i "${image[@]}" -frames:v 1 "$TMP_DIR/cover.png"
  ffmpeg -v error -i "$TMP_DIR/song.flac" -i "$TMP_DIR/cover.png" -map 0:a -map 1:v \
    -c copy -disposition:v attached_pic "$TMP_DIR/art.flac"
  python3 - "$TMP_DIR" "${BENCH_TRACKS:-100}" <<'PY'
import os, sys
from pathlib import Path
root, n = Path(sys.argv[1]), int(sys.argv[2])
if not 1 <= n <= 100000:
    sys.exit("BENCH_TRACKS must be in 1..100000")
songs = [root / name for name in ('song.flac', 'song.mp3', 'song.wav') if (root / name).exists()]
art = root / 'art.flac'
if os.getenv('BENCH_LARGE_ART') == '1':
    songs = [art]
print(f"Synthetic library: {n} hard links, {', '.join(p.name for p in songs)}, "
      f"embedded 2048px PNG ({(root / 'cover.png').stat().st_size} bytes)")
for i in range(n):
    directory = root / 'music' / str(i // 1000) / f'Альбом {i // 100}'
    if i % 100 == 0:
        directory.mkdir(parents=True)
    source = art if i % 100 == 0 else songs[i % len(songs)]
    os.link(source, directory / f'Track #{i % 100:03d}{source.suffix}')
PY
fi

cargo build --offline --release --locked --bin veyra --example bench_scan
printf 'Release binary: %s bytes\n' "$(stat -c%s target/release/veyra)"
printf 'Scratch filesystem: %s. OS page cache is not cleared.\n' "$(stat -f -c %T "$TMP_DIR")"
python3 - "$MUSIC_DIR" "${BENCH_RUNS:-3}" <<'PY'
import math, os, shutil, statistics, subprocess, sys
runs = int(sys.argv[2])
if runs < 1:
    sys.exit("BENCH_RUNS must be positive")
os.environ.setdefault('BENCH_FFPROBE', '1' if shutil.which('ffprobe') else '0')
results = []
for _ in range(runs):
    out = subprocess.check_output(['target/release/examples/bench_scan', sys.argv[1]], text=True)
    results.append(dict(line.split('=', 1) for line in out.splitlines()))
if any(row.keys() != results[0].keys() or row['COUNT'] != results[0]['COUNT'] for row in results):
    sys.exit("File count or measurements changed during benchmark")
print(f"{runs} runs, times in ms. READ_TRACK includes file checks, tags/lyrics and cache.")
print("JSON uses simplified records with sync_all + rename, without directory fsync.")
print("No GTK, playback or network requests in scan timings.")
if 'FFPROBE_MS' in results[0]:
    print("ffprobe includes one process per file and JSON. VERSION_X10 is a separate launch proxy.")
else:
    print("ffprobe skipped (disabled, unavailable or more than 100 files).")
print(f"{'Phase':<24} {'median':>10} {'p95':>10} {'min':>10} {'max':>10}")
for key in results[0]:
    values = sorted(float(row[key]) for row in results)
    if key.endswith('_MS') and key != 'MAX_DURATION_DELTA_MS':
        print(f"{key[:-3]:<24} {statistics.median(values):10.3f} {values[math.ceil(0.95*runs)-1]:10.3f}"
              f" {values[0]:10.3f} {values[-1]:10.3f}")
    else:
        print(f"{key:<24} {values[0]:g}" + (f" to {values[-1]:g}" if values[-1] != values[0] else ""))
PY

# Use a private session bus so a running desktop instance cannot receive the activation.
if command -v xvfb-run >/dev/null && command -v dbus-run-session >/dev/null; then
  scripts/test-session.sh xvfb-run -a bash -euc '
    ./target/release/veyra >/dev/null 2>&1 &
    pid=$!
    trap "kill $pid 2>/dev/null || true; wait $pid || true" EXIT
    sleep 2
    awk "/^VmRSS:/ {printf \"Idle VmRSS (Xvfb, private bus, single sample at 2s): %.2f MiB\\n\", \$2/1024}" "/proc/$pid/status"
    if gdbus call --session --dest org.mpris.MediaPlayer2.veyra --object-path /org/mpris/MediaPlayer2 \
        --method org.mpris.MediaPlayer2.Quit >/dev/null 2>&1; then
      for _ in {1..20}; do
        kill -0 "$pid" 2>/dev/null || break
        sleep 0.05
      done
    fi
  '
else
  echo "Idle VmRSS unavailable (requires xvfb-run and dbus-run-session)."
fi
