#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -O \
    -framework AppKit \
    -framework ApplicationServices \
    "$ROOT/scripts/performance/macos_mindmap_input_driver.swift" \
    -o "$WORK_DIR/macos-mindmap-input-driver"

"$WORK_DIR/macos-mindmap-input-driver" \
    --self-test \
    --frames 320 \
    --output "$WORK_DIR/self-test.json"

python3 - "$WORK_DIR/self-test.json" <<'PY'
import json
import sys
from pathlib import Path

report = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
assert report["status"] == "self-test-passed", report
assert report["pan_gestures"] >= 32, report
assert report["pan_move_events"] >= 320, report
assert report["expected_zoom_samples"] >= 20, report
print("macOS Mindmap input driver self-test passed")
PY

bash -n "$ROOT/scripts/performance/mindmap_ui_macos.sh"
python3 -m py_compile "$ROOT/scripts/performance/mindmap_ui_perf_contract.py"
echo "macOS Mindmap performance driver static checks passed"
