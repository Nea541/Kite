#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APP_EXE="${KITE_MINDMAP_ACCEPTANCE_APP:-$ROOT/apps/macos/build/Kite.app/Contents/MacOS/KiteMindmapDev}"
FIXTURE="${KITE_MINDMAP_PERF_FIXTURE:-$ROOT/tests/fixtures/mindmap/kite-rust-gpui-capability.xmind}"
OUT="${KITE_MINDMAP_PERF_OUT:-$ROOT/target/mindmap-performance/macos}"
LOG="$OUT/macos-editor.log"
READY="$OUT/macos-editor.ready.json"
PID=""

cleanup() {
    if [[ -n "$PID" ]] && kill -0 "$PID" 2>/dev/null; then
        kill "$PID" 2>/dev/null || true
        wait "$PID" 2>/dev/null || true
    fi
}
trap cleanup EXIT INT TERM

test -x "$APP_EXE" || { echo "missing app executable: $APP_EXE" >&2; exit 1; }
test -f "$FIXTURE" || { echo "missing fixture: $FIXTURE" >&2; exit 1; }
mkdir -p "$OUT"
rm -f "$LOG" "$READY"

KITE_MINDMAP_ACCEPTANCE=editor \
KITE_MINDMAP_ACCEPTANCE_PATH="$FIXTURE" \
KITE_MINDMAP_ACCEPTANCE_READY_FILE="$READY" \
KITE_MINDMAP_PERF_TRACE=1 \
    "$APP_EXE" >"$LOG" 2>&1 &
PID=$!

for _ in $(seq 1 150); do
    [[ -s "$READY" ]] && break
    kill -0 "$PID" 2>/dev/null || { echo "app exited before ready" >&2; cat "$LOG" >&2; exit 1; }
    sleep 0.2
done
[[ -s "$READY" ]] || { echo "timed out waiting for ready file" >&2; cat "$LOG" >&2; exit 1; }

echo "Kite Mindmap is open. Pan and zoom for at least 3 seconds, then press Return."
read -r _
sleep 1
cleanup
PID=""

python3 - "$LOG" "$OUT/mindmap-ui-macos.json" "$FIXTURE" <<'PY'
import hashlib
import json
import pathlib
import sys

log = pathlib.Path(sys.argv[1])
out = pathlib.Path(sys.argv[2])
fixture = pathlib.Path(sys.argv[3])
events = []
if log.is_file():
    for line in log.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if event.get("event") in {"mindmap_ready", "mindmap_frame"}:
            events.append(event)
ready = next((event for event in events if event.get("event") == "mindmap_ready"), None)
frames = [event for event in events if event.get("event") == "mindmap_frame"]
def p95(interaction, key="total_ms"):
    values = sorted(
        float(event[key])
        for event in frames
        if event.get("interaction") == interaction and key in event
    )
    if not values:
        return None
    return values[(len(values) * 95 + 99) // 100 - 1]
report = {
    "schema_version": 1,
    "fixture": str(fixture),
    "fixture_sha256": hashlib.sha256(fixture.read_bytes()).hexdigest(),
    "ready": ready,
    "frame_count": len(frames),
    "pan_p95_ms": p95("pan"),
    "zoom_p95_ms": p95("zoom"),
    "rendered_nodes_peak": max((int(event.get("rendered_nodes", 0)) for event in frames), default=0),
    "rendered_edges_peak": max((int(event.get("rendered_edges", 0)) for event in frames), default=0),
}
out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
print(out)
PY
