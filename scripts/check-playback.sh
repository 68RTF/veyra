#!/usr/bin/env bash
# Full release process + null audio output, private session bus, synthetic local files.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --offline --locked --release --bin veyra
scripts/test-session.sh xvfb-run -a -s '-screen 0 1600x900x24' python3 - "${1:-350}" <<'PY'
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import time
import wave

from gi.repository import Gio, GLib

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
root = "org.mpris.MediaPlayer2"
player = root + ".Player"


def call(method, signature="", args=(), interface=player):
    return bus.call_sync(
        root + ".veyra", "/org/mpris/MediaPlayer2", interface, method,
        GLib.Variant(f"({signature})", args), None, Gio.DBusCallFlags.NONE, 3000, None,
    ).unpack()


def get(name):
    return call("Get", "ss", (player, name), "org.freedesktop.DBus.Properties")[0]


def change(name, kind, value):
    call("Set", "ssv", (player, name, GLib.Variant(kind, value)), "org.freedesktop.DBus.Properties")


def wait_until(ready):
    deadline = time.monotonic() + 6
    while time.monotonic() < deadline:
        try:
            if ready():
                return
        except GLib.Error:
            pass
        time.sleep(0.01)
    raise RuntimeError("Timed out waiting for Veyra")


def sample(label):
    for name, process in processes.items():
        fields = {}
        for line in (process / "smaps_rollup").read_text().splitlines()[1:]:
            key, value = line.split(":", 1)
            fields[key] = int(value.split()[0])
        private = fields["Private_Clean"] + fields["Private_Dirty"]
        threads = len(list((process / "task").iterdir()))
        fds = len(list((process / "fd").iterdir()))
        print(f"{label} {name} RSS={fields['Rss']} PSS={fields['Pss']} private={private} KiB "
              f"threads={threads} fd={fds}", flush=True)


rounds = int(sys.argv[1])
if rounds < 1:
    sys.exit("Expected a positive round count")
data = Path(os.environ["XDG_DATA_HOME"])
(data / "own-player").mkdir(parents=True)
mpv = shutil.which("mpv")
if not mpv:
    sys.exit("mpv is required")
wrapper = data / "mpv"
wrapper.write_text(f'#!/bin/sh\nexec {shlex.quote(mpv)} --ao=null "$@"\n')
wrapper.chmod(0o700)
os.environ["PATH"] = str(data) + ":" + os.environ["PATH"]
os.environ["VEYRA_LRCLIB_BASE_URL"] = "http://127.0.0.1:1"
files = [data / f"Песня № {n} #%.wav" for n in range(8)]
for n, path in enumerate(files):
    with wave.open(str(path), "w") as wav:
        wav.setparams((1, 2, 8000, 0, "NONE", ""))
        wav.writeframes(bytes(16000 * 60))
    path.with_suffix(".lrc").write_text(f"[00:00]<00:00>Трек <00:01>{n}\n[00:03]Проверка")
    # Distinct local artwork exercises the bounded image cache without a network.
    path.with_suffix(".png").write_bytes(
        subprocess.check_output(["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
                                 f"color=0x{0x223344 + n*0x110000:06x}:s=768x768",
                                 "-frames:v", "1", "-f", "image2pipe", "-vcodec", "png", "-"])
    )
session = data / "own-player/session.json"
session.write_text(json.dumps(dict(paths=list(map(str, files)), current_path=str(files[0]),
                                   shuffle=False, repeat=1, online_covers=False, volume=0, speed=1)))
binary = "target/release/veyra"
app = subprocess.Popen([binary])
try:
    wait_until(lambda: get("CanPlay") and "mpris:artUrl" in get("Metadata"))
    child = int(subprocess.check_output(["pgrep", "-P", str(app.pid), "-x", "mpv"]))
    processes = {"veyra": Path(f"/proc/{app.pid}"), "mpv": Path(f"/proc/{child}")}
    sample("idle")
    call("Play")
    wait_until(lambda: get("Position") > 100000)
    change("Shuffle", "b", True)
    wait_until(lambda: get("Shuffle"))
    change("Shuffle", "b", False)
    wait_until(lambda: not get("Shuffle"))
    for i in range(rounds):
        call("Next")
        time.sleep(0.035)
        call("Seek", "x", (500000,))
        call("Pause")
        change("Rate", "d", (0.5, 1.0, 1.5, 2.0)[i % 4])
        change("Volume", "d", (i % 100) / 100)
        call("Play")
        if (i + 1) % 50 == 0:
            time.sleep(0.3)
            sample(str(i + 1))
    wait_until(lambda: get("PlaybackStatus") == "Playing" and get("Position") > 0)
    subprocess.run([binary, str(files[2]), str(files[4])], check=True, timeout=5)
    wait_until(lambda: get("Metadata").get("xesam:title") == files[2].stem)
    wait_until(lambda: get("Metadata").get("mpris:artUrl") == files[2].with_suffix(".png").as_uri())
    call("Pause")
    wait_until(lambda: get("PlaybackStatus") == "Paused")
    time.sleep(1)
    sample("paused")
    call("Quit", interface=root)
    assert app.wait(timeout=5) == 0 and not processes["mpv"].exists()
    assert json.loads(session.read_text())["current_path"] == str(files[2])
    print(f"{rounds * 6} MPRIS actions sent, single instance and shutdown verified")
finally:
    if app.poll() is None:
        app.terminate()
        app.wait(timeout=5)
PY
