#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-gtk_smoke}" in
  gtk_smoke|gtk_word_timing|gtk_queue_benchmark|gtk_background_order) ;;
  *) echo "Unknown GTK test" >&2; exit 2 ;;
esac
fixture=$(mktemp -d /tmp/own-player-ui.XXXXXX)
server_pid=""
cleanup() {
  if [[ -n "$server_pid" ]]; then
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
  fi
  rm -rf "$fixture"
}
trap cleanup EXIT
export VEYRA_UI_FIXTURE="$fixture"
export GDK_BACKEND=x11
export GTK_THEME="${GTK_THEME:-Adwaita:dark}"
export XDG_DATA_HOME="$fixture/data"
export XDG_CACHE_HOME="$fixture/cache"
export OWN_PLAYER_SCREENSHOTS="${OWN_PLAYER_SCREENSHOTS:-$(pwd)/artifacts/ui}"
mkdir -p "$XDG_DATA_HOME/own-player" "$OWN_PLAYER_SCREENSHOTS"
# Deterministic local LRCLIB HTTP fixture: UI tests never contact the internet.
python3 - "$fixture/lrclib.port" <<'PYHTTP' &
import http.server, json, sys, urllib.parse
port_file = sys.argv[1]

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        parsed = urllib.parse.urlparse(self.path)
        params = urllib.parse.parse_qs(parsed.query)
        title = params.get('track_name', ['Song'])[0]
        artist = params.get('artist_name', [''])[0]
        result = dict(trackName=title, artistName=artist, duration=20, syncedLyrics='[00:00]' + title)
        payload = json.dumps(result if parsed.path.endswith('/get') else [result]).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)
    def log_message(self, format, *args):
        pass

server = http.server.HTTPServer(('127.0.0.1', 0), Handler)
with open(port_file, 'w') as fh:
    fh.write(str(server.server_address[1]))
server.serve_forever()
PYHTTP
server_pid=$!
for _ in $(seq 1 50); do
  [[ -s "$fixture/lrclib.port" ]] && break
  sleep 0.05
done
VEYRA_LRCLIB_BASE_URL="http://127.0.0.1:$(cat "$fixture/lrclib.port")/api"
export VEYRA_LRCLIB_BASE_URL
ffmpeg -v error -f lavfi -i anullsrc=r=8000:cl=mono -t 20 \
  -metadata title='Там, где тихо' -metadata artist='Северный берег' -metadata album='Комната с видом' "$fixture/track.wav"
printf '[00:00]Город засыпает за окном\n[00:04]Свет ложится на ладони\n[00:08]Мы останемся вдвоём\n[00:12]В этом тихом разговоре\n' > "$fixture/track.lrc"
ffmpeg -v error -f lavfi -i 'color=c=0x344b40:s=80x80' -vf 'drawbox=x=15:y=15:w=50:h=50:color=0xbdd3a8:t=2' -frames:v 1 "$fixture/cover.png"
python3 - "$fixture" <<'PY'
import json, os, sys
from pathlib import Path
root = Path(sys.argv[1])
track = str(root / 'track.wav')
tracks = [track]
import wave
with wave.open(track) as audio:
    params, frames = audio.getparams(), audio.readframes(audio.getnframes())
for name in ['Тихий океан - Медленный свет', 'Вторая комната - После дождя', 'Маяк - До утра', 'Линии - Между нами', 'Север - Последний трамвай']:
    path = root / (name + '.wav')
    with wave.open(str(path), "wb") as audio:
        audio.setparams(params)
        audio.writeframes(frames)
    tracks.append(str(path))
(root / 'data/own-player/session.json').write_text(json.dumps(dict(paths=tracks, current_path=track, shuffle=False, repeat=0, online_covers=False, volume=0, speed=1)))
PY
xvfb-run -e "$fixture/xvfb.log" -a -s "-screen 0 ${OWN_PLAYER_XVFB_SCREEN:-1920x1080x24}" cargo test --offline --locked --bin veyra "${1:-gtk_smoke}" -- --ignored --test-threads=1 --nocapture
