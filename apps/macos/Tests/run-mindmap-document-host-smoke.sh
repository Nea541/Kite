#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT
PROFILE="${KITE_BUILD_PROFILE:-release}"
GEN_DIR="$WORK_DIR/Generated"
cp -R "$ROOT/apps/macos/Generated" "$GEN_DIR"
TARGET_DIR="$ROOT/target/$PROFILE"
SOURCES=()
for source in "$ROOT"/apps/macos/Sources/*.swift; do
    [[ "$source" == */KiteMacApp.swift ]] || SOURCES+=("$source")
done

# Reuse the dylib and bindings from apps/macos/build.sh.
xcrun swiftc -parse-as-library -whole-module-optimization -target arm64-apple-macos13.0 \
    -I "$GEN_DIR" -Xcc -fmodule-map-file="$GEN_DIR/kite_coreFFI.modulemap" -Xcc -I"$GEN_DIR" \
    -L "$TARGET_DIR" -lkite_core -Xlinker -rpath -Xlinker "$TARGET_DIR" \
    -framework AppKit -framework CryptoKit -framework QuickLookUI -framework WebKit \
    "${SOURCES[@]}" "$GEN_DIR/kite_core.swift" \
    "$ROOT/apps/macos/Tests/MindmapDocumentHostSmoke.swift" -o "$WORK_DIR/host-smoke"

KITE_SESSION_PATH="$WORK_DIR/session.json" "$WORK_DIR/host-smoke"
