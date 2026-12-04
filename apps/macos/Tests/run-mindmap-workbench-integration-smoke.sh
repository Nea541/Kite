#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
GEN="$ROOT/apps/macos/Generated"
CORE="$ROOT/target/debug"
test -f "$GEN/kite_core.swift" && test -f "$CORE/libkite_core.dylib" || {
    echo 'Run KITE_BUILD_PROFILE=debug bash apps/macos/build.sh first.' >&2
    exit 1
}
WORK="$(mktemp -d "${KITE_SMOKE_TMPDIR:-${TMPDIR:-/tmp}}/kite-mindmap.XXXXXXXX")"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/home" "$WORK/fixtures"
WORK="$(cd "$WORK" && pwd -P)"
cp -R "$GEN" "$WORK/Generated"
GEN="$WORK/Generated"
python3 - "$ROOT/tests/fixtures/mindmap/xmind-zen-multisheet.xmind" "$WORK/fixtures" <<'PY'
import copy
import json
import pathlib
import sys
import zipfile

content = [
    {"id": "first", "title": "Detached", "rootTopic": {
        "id": "root", "title": "Base", "children": {
            "attached": [{"id": "attached", "title": "Attached"}],
            "detached": [{"id": "floating", "title": "Free", "children": {
                "attached": [{"id": "floating-child", "title": "Child"}]
            }}],
        }
    }},
    {"id": "second", "title": "Second", "rootTopic": {"id": "second-root", "title": "Sheet two"}},
]
bad_tree = copy.deepcopy(content)
bad_tree[0]["rootTopic"]["children"]["detached"][0]["id"] = "attached"
bad_core = copy.deepcopy(content)
del bad_core[1]["id"]
with zipfile.ZipFile(sys.argv[1]) as template:
    for name, sheets in [("detached", content), ("invalid-tree", bad_tree), ("invalid-core", bad_core)]:
        with zipfile.ZipFile(pathlib.Path(sys.argv[2]) / f"{name}.xmind", "w") as output:
            for member in template.infolist():
                output.writestr(copy.copy(member), json.dumps(sheets) if member.filename == "content.json" else template.read(member))
PY
if [[ -n "${KITE_SMOKE_EVIDENCE_DIR:-}" ]]; then
    mkdir -p "$KITE_SMOKE_EVIDENCE_DIR"
    cp "$WORK/fixtures/detached.xmind" "$KITE_SMOKE_EVIDENCE_DIR/"
fi

# Compile the real app models, with the smoke executable replacing only the app entry point.
sources=()
while IFS= read -r -d '' source; do
    if [[ "$(basename "$source")" == KiteMacApp.swift ]]; then
        sed '/^@main$/d' "$source" > "$WORK/KiteMacApp.swift"
        sources+=("$WORK/KiteMacApp.swift")
    else
        sources+=("$source")
    fi
done < <(find "$ROOT/apps/macos/Sources" -name '*.swift' ! -path '*/CaptureBackend/*' -print0)
xcrun swiftc -parse-as-library -whole-module-optimization -target arm64-apple-macos13.0 \
    -I "$GEN" -Xcc -fmodule-map-file="$GEN/kite_coreFFI.modulemap" -Xcc -I"$GEN" \
    -L "$CORE" -lkite_core -Xlinker -rpath -Xlinker "$CORE" \
    -framework AppKit -framework CryptoKit -framework QuickLookUI -framework WebKit -framework Carbon \
    "${sources[@]}" "$GEN/kite_core.swift" "$ROOT/apps/macos/Tests/MindmapWorkbenchIntegrationSmoke.swift" \
    -o "$WORK/smoke"

HOME="$WORK/home" CFFIXED_USER_HOME="$WORK/home" \
KITE_UI_PREFERENCES_PATH="$WORK/settings.json" KITE_SESSION_PATH="$WORK/session.json" \
KITE_WINDOW_STATE_PATH="$WORK/window.json" KITE_FAVORITES_PATH="$WORK/favorites.json" \
KITE_NAME_INDEX_DIR="$WORK/name-index" KITE_PERF_START_PATH="$WORK/fixtures" \
"$WORK/smoke" "$WORK/fixtures"
