#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -framework Foundation \
    "$ROOT/apps/macos/Sources/MindmapWindowSession.swift" \
    "$ROOT/apps/macos/Tests/MindmapWindowSessionSmoke.swift" \
    -o "$WORK_DIR/mindmap-window-session-smoke"

"$WORK_DIR/mindmap-window-session-smoke"
