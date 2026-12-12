#!/usr/bin/env bash
# Measure queue population under Xvfb without touching the user's library or session.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
export GDK_BACKEND=x11 GTK_THEME=Adwaita:dark VEYRA_LRCLIB_BASE_URL=http://127.0.0.1:1
export XDG_DATA_HOME="$root/data" XDG_CACHE_HOME="$root/cache"
export VEYRA_BENCH_LIBRARY="$root/music" VEYRA_BENCH_COUNT=${1:-10000}
python3 - <<'PY'
import os, wave
from pathlib import Path
root = Path(os.environ["VEYRA_BENCH_LIBRARY"])
count = int(os.environ["VEYRA_BENCH_COUNT"])
if not 1 <= count <= 100000:
    raise SystemExit("Expected 1..100000 tracks")
for i in range(count):
    path = root / str(i // 500) / f"Тест - Song {i:06}.wav"
    path.parent.mkdir(parents=True, exist_ok=True)
    if i % 10000 == 0:
        with wave.open(str(path), "w") as wav:
            wav.setparams((1, 2, 8000, 0, "NONE", ""))
            wav.writeframes(bytes(1600))
        source = path
    else:
        os.link(source, path)
PY
xvfb-run -a cargo test --release --offline --locked --bin veyra gtk_import_benchmark -- --ignored --nocapture --test-threads=1
