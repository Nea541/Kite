#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APP_EXE="${KITE_MINDMAP_ACCEPTANCE_APP:-$ROOT/apps/macos/build/Kite.app/Contents/MacOS/KiteMindmapDev}"
SAMPLE="$ROOT/tests/fixtures/mindmap/acceptance/kite-mindmap-format-v1.xmind"
MARKDOWN="$ROOT/tests/fixtures/mindmap/import/markdown-normal.md"
TEXT="$ROOT/tests/fixtures/mindmap/acceptance/low-confidence.txt"
OUT="${KITE_MINDMAP_ACCEPTANCE_OUT:-$ROOT/target/mindmap-acceptance/macos}"
LOG_DIR="$OUT/logs"
CURRENT_PID=""

cleanup() {
    if [[ -n "$CURRENT_PID" ]] && kill -0 "$CURRENT_PID" 2>/dev/null; then
        kill "$CURRENT_PID" 2>/dev/null || true
        wait "$CURRENT_PID" 2>/dev/null || true
    fi
}
trap cleanup EXIT INT TERM

require_file() {
    if [[ ! -f "$1" ]]; then
        echo "missing required file: $1" >&2
        exit 1
    fi
}

wait_for_ready() {
    local ready_file="$1"
    local log_file="$2"
    local pid="$3"
    local deadline=$((SECONDS + 20))
    while (( SECONDS < deadline )); do
        if [[ -s "$ready_file" ]]; then
            local status
            status="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1], encoding="utf-8")).get("status", ""))' "$ready_file")"
            if [[ "$status" == "failed" ]]; then
                cat "$ready_file" >&2
                return 1
            fi
            if [[ "$status" == "ready" ]]; then
                return 0
            fi
        fi
        if ! kill -0 "$pid" 2>/dev/null; then
            echo "acceptance app exited before ready; log follows" >&2
            cat "$log_file" >&2 || true
            return 1
        fi
        sleep 0.2
    done
    echo "timed out waiting for acceptance app ready file" >&2
    cat "$log_file" >&2 || true
    return 1
}

capture_window() {
    local mode="$1"
    local input="$2"
    local output="$3"
    local label="$4"
    local ready="$OUT/$label.ready.json"
    local cache="$OUT/$label.cache-display.png"
    local backend_file="$OUT/$(basename "$output" .png).backend"
    local log="$LOG_DIR/$label.log"
    local pid window_id backend

    rm -f "$ready" "$cache" "$backend_file" "$output" "$log"
    KITE_MINDMAP_ACCEPTANCE="$mode" \
    KITE_MINDMAP_ACCEPTANCE_PATH="$input" \
    KITE_MINDMAP_ACCEPTANCE_READY_FILE="$ready" \
    KITE_MINDMAP_ACCEPTANCE_SCREENSHOT="$cache" \
        "$APP_EXE" >"$log" 2>&1 &
    pid=$!
    CURRENT_PID="$pid"

    if ! wait_for_ready "$ready" "$log" "$pid"; then
        return 1
    fi
    window_id="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["windowNumber"])' "$ready")"
    if /usr/sbin/screencapture -x -o -l "$window_id" "$output"; then
        backend="screencapture"
    elif [[ -s "$cache" ]]; then
        cp "$cache" "$output"
        backend="cacheDisplay"
    else
        echo "screencapture failed and no cacheDisplay fallback was produced" >&2
        cat "$ready" >&2 || true
        return 1
    fi
    echo "$backend" > "$backend_file"
    test -s "$output"

    local width height
    width="$(sips -g pixelWidth "$output" | awk '/pixelWidth/ {print $2}')"
    height="$(sips -g pixelHeight "$output" | awk '/pixelHeight/ {print $2}')"
    if (( width < 600 || height < 400 )); then
        echo "capture $output is unexpectedly small: ${width}x${height}" >&2
        return 1
    fi

    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    CURRENT_PID=""
    echo "$output"
}

require_file "$APP_EXE"
require_file "$SAMPLE"
require_file "$MARKDOWN"
require_file "$TEXT"
mkdir -p "$OUT" "$LOG_DIR"

capture_window editor "$SAMPLE" "$OUT/macos-mindmap-editor.png" "editor"
capture_window import "$MARKDOWN" "$OUT/macos-conversion-preview.png" "preview"
capture_window import "$TEXT" "$OUT/macos-text-preview.png" "text-preview"

python3 - "$OUT" <<'PY'
import hashlib
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
rows = []
for mode, name in (
    ("editor", "macos-mindmap-editor.png"),
    ("import", "macos-conversion-preview.png"),
    ("import", "macos-text-preview.png"),
):
    path = out / name
    backend_path = out / (name.removesuffix(".png") + ".backend")
    rows.append(
        {
            "mode": mode,
            "capture_backend": backend_path.read_text(encoding="utf-8").strip(),
            "path": str(path),
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
        }
    )
(out / "manifest.json").write_text(
    json.dumps({"schema_version": 1, "captures": rows}, indent=2) + "\n",
    encoding="utf-8",
)
PY

echo "$OUT/manifest.json"
