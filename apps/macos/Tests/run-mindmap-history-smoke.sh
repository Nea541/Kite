#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT
MACOS="$ROOT/apps/macos"
GEN_DIR="$WORK_DIR/Generated"
TARGET_DIR="$ROOT/target/debug"

if [[ ! -f "$MACOS/Generated/kite_core.swift" || ! -f "$TARGET_DIR/libkite_core.dylib" ]]; then
    echo 'First build the debug app with KITE_BUILD_PROFILE=debug bash apps/macos/build.sh' >&2
    exit 1
fi
cp -R "$MACOS/Generated" "$GEN_DIR"

# Use the real macOS editor and capability client, but give the test executable its own entry point.
sed '/^@main$/d' "$MACOS/Sources/KiteMacApp.swift" > "$WORK_DIR/KiteMacApp.swift"
sources=("$WORK_DIR/KiteMacApp.swift")
while IFS= read -r -d '' source; do
    [[ "$source" == "$MACOS/Sources/KiteMacApp.swift" ]] || sources+=("$source")
done < <(find "$MACOS/Sources" -name '*.swift' ! -path '*/CaptureBackend/*' -print0)

xcrun swiftc -parse-as-library -whole-module-optimization -target arm64-apple-macos13.0 \
    -I "$GEN_DIR" -Xcc -fmodule-map-file="$GEN_DIR/kite_coreFFI.modulemap" -Xcc -I"$GEN_DIR" \
    -L "$TARGET_DIR" -lkite_core -Xlinker -rpath -Xlinker "$TARGET_DIR" \
    -framework AppKit -framework CryptoKit -framework QuickLookUI -framework WebKit -framework Carbon \
    "${sources[@]}" "$GEN_DIR/kite_core.swift" "$MACOS/Tests/MindmapHistorySmoke.swift" \
    -o "$WORK_DIR/mindmap-history-smoke"

python3 - "$WORK_DIR" <<'PY'
import json
import pathlib
import sys
import zipfile

sheets = [
    {"id": "overview", "title": "Overview", "rootTopic": {
        "id": "overview-root", "title": "Overview root", "structureClass": "org.xmind.ui.org-chart.down",
    }},
    {"id": "delivery", "title": "Delivery", "rootTopic": {
        "id": "delivery-root", "title": "Delivery root", "structureClass": "org.xmind.ui.logic.right",
        "children": {"attached": [
            {"id": "draft", "title": "Draft", "notes": {"plain": {"content": "Notes"}}},
            {"id": "review", "title": "Review"},
            {"id": "archive", "title": "Archive"},
        ]},
    }},
]
for name in ("standalone", "embedded"):
    with zipfile.ZipFile(pathlib.Path(sys.argv[1]) / (name + ".xmind"), "w") as package:
        package.writestr("content.json", json.dumps(sheets, separators=(",", ":")))
PY

"$WORK_DIR/mindmap-history-smoke" "$WORK_DIR"
