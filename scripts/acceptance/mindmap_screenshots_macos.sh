#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APP_EXE="${KITE_MINDMAP_ACCEPTANCE_APP:-$ROOT/apps/macos/build/Kite.app/Contents/MacOS/KiteMindmapDev}"
SAMPLE="$ROOT/tests/fixtures/mindmap/acceptance/kite-mindmap-format-v1.xmind"
CAPABILITY="$ROOT/tests/fixtures/mindmap/kite-rust-gpui-capability.xmind"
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
    local secondary="${5:-}"
    local sheet="${6:-}"
    local edit="${7:-0}"
    local tertiary="${8:-}"
    local missing="${9:-}"
    local ready="$OUT/$label.ready.json"
    local cache="$OUT/$label.cache-display.png"
    local backend_file="$OUT/$(basename "$output" .png).backend"
    local log="$LOG_DIR/$label.log"
    local pid window_id backend

    rm -f "$ready" "$cache" "$backend_file" "$output" "$log"
    KITE_MINDMAP_ACCEPTANCE="$mode" \
    KITE_MINDMAP_ACCEPTANCE_PATH="$input" \
    KITE_MINDMAP_ACCEPTANCE_SECONDARY_PATH="$secondary" \
    KITE_MINDMAP_ACCEPTANCE_TERTIARY_PATH="$tertiary" \
    KITE_MINDMAP_ACCEPTANCE_MISSING_PATH="$missing" \
    KITE_MINDMAP_ACCEPTANCE_SHEET="$sheet" \
    KITE_MINDMAP_ACCEPTANCE_EDIT="$edit" \
    KITE_MINDMAP_ACCEPTANCE_READY_FILE="$ready" \
    KITE_MINDMAP_ACCEPTANCE_SCREENSHOT="$cache" \
    KITE_MINDMAP_ACCEPTANCE_REPORT="$OUT/$label.report.json" \
        "$APP_EXE" >"$log" 2>&1 &
    pid=$!
    CURRENT_PID="$pid"

    if ! wait_for_ready "$ready" "$log" "$pid"; then
        return 1
    fi
    window_id="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["windowNumber"])' "$ready")"
    if [[ "$mode" == "editor-tabs" || "$mode" == "editor-tabs-3" || "$mode" == "editor-restore" ]]; then
        local tab_count
        tab_count="$(python3 -c 'import json, sys; data=json.load(open(sys.argv[1], encoding="utf-8")); print(data.get("documentTabCount", data.get("tabbedWindowCount", 1)))' "$ready")"
        local required_tabs=2
        [[ "$mode" == "editor-tabs-3" || "$mode" == "editor-restore" ]] && required_tabs=3
        if (( tab_count < required_tabs )); then
            echo "editor-tabs acceptance did not create content-scoped document tabs (count=$tab_count)" >&2
            return 1
        fi
        if [[ "$mode" == "editor-tabs-3" ]]; then
            python3 - "$OUT/$label.report.json" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report.get("status") == "passed", report
assert report.get("window_tab_count") == 3, report
checks = report.get("checks") or {}
for key, value in checks.items():
    assert value is True, (key, report)
print("issue 295 macOS isolation report passed")
PY
        fi
        if [[ "$mode" == "editor-restore" ]]; then
            python3 - "$OUT/$label.report.json" "$missing" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report.get("status") == "passed", report
assert report.get("window_tab_count") == 3, report
assert report.get("restored_tabs") and len(report["restored_tabs"]) == 3, report
assert report.get("missing_paths") == [sys.argv[2]], report
for key, value in (report.get("checks") or {}).items():
    assert value is True, (key, report)
print("issue 295 macOS restore report passed")
PY
        fi
    fi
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
require_file "$CAPABILITY"
require_file "$MARKDOWN"
require_file "$TEXT"
mkdir -p "$OUT" "$LOG_DIR"

MULTI_SHEET="$OUT/kite-mindmap-two-sheets.xmind"
python3 - "$SAMPLE" "$MULTI_SHEET" <<'PY'
import copy
import json
import pathlib
import sys
import zipfile

source = pathlib.Path(sys.argv[1])
destination = pathlib.Path(sys.argv[2])
with zipfile.ZipFile(source) as archive:
    entries = {name: archive.read(name) for name in archive.namelist()}
content = json.loads(entries["content.json"])
second = copy.deepcopy(content[0])
second["id"] = "kite-acceptance-sheet-2"
second["title"] = "Delivery"
second["rootTopic"]["title"] = "Delivery plan"
second["rootTopic"]["structureClass"] = "org.xmind.ui.logic.right"
def retag(topic, prefix):
    topic["id"] = f"kite-acceptance-sheet-2-{prefix}"
    topics = ((topic.get("children") or {}).get("attached") or [])
    for index, child in enumerate(topics):
        retag(child, f"{prefix}-{index}")
retag(second["rootTopic"], "root")
content.append(second)
entries["content.json"] = json.dumps(content, ensure_ascii=False, separators=(",", ":")).encode()
with zipfile.ZipFile(destination, "w", compression=zipfile.ZIP_DEFLATED) as archive:
    for name, data in entries.items():
        archive.writestr(name, data)
PY

capture_window editor "$SAMPLE" "$OUT/macos-mindmap-editor.png" "editor"
capture_window editor-tabs "$SAMPLE" "$OUT/macos-mindmap-tabs.png" "tabs" "$CAPABILITY"
TABS_PRIMARY="$OUT/issue-295-primary.xmind"
TABS_SECONDARY="$OUT/issue-295-secondary.xmind"
TABS_TERTIARY="$OUT/issue-295-tertiary.xmind"
cp -f "$MULTI_SHEET" "$TABS_PRIMARY"
cp -f "$SAMPLE" "$TABS_SECONDARY"
cp -f "$CAPABILITY" "$TABS_TERTIARY"
capture_window editor-tabs-3 "$TABS_PRIMARY" "$OUT/macos-mindmap-tabs-3.png" "tabs-3" "$TABS_SECONDARY" "" "0" "$TABS_TERTIARY"
MISSING_PATH="$OUT/kite-mindmap-missing-$$.xmind"
rm -f "$MISSING_PATH"
capture_window editor-restore "$TABS_PRIMARY" "$OUT/macos-mindmap-restore-tabs.png" "restore" "$TABS_SECONDARY" "" "0" "$TABS_TERTIARY" "$MISSING_PATH"
capture_window editor-sheet "$MULTI_SHEET" "$OUT/macos-mindmap-sheets.png" "sheets" "" "1"
capture_window editor-edit "$SAMPLE" "$OUT/macos-mindmap-native-text-overlay.png" "native-text-overlay" "" "" "1"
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
    ("editor-tabs", "macos-mindmap-tabs.png"),
    ("editor-tabs-3", "macos-mindmap-tabs-3.png"),
    ("editor-restore", "macos-mindmap-restore-tabs.png"),
    ("editor-sheet", "macos-mindmap-sheets.png"),
    ("editor-edit", "macos-mindmap-native-text-overlay.png"),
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
