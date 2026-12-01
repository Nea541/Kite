#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -framework AppKit \
    "$ROOT/apps/macos/Sources/MindmapExportRenderer.swift" \
    "$ROOT/apps/macos/Sources/MindmapFileLifecycle.swift" \
    "$ROOT/apps/macos/Sources/MindmapPathIdentity.swift" \
    "$ROOT/apps/macos/Tests/MindmapExportSmoke.swift" \
    -o "$WORK_DIR/mindmap-export-smoke"

"$WORK_DIR/mindmap-export-smoke"
