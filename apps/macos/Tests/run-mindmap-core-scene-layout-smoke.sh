#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -framework Foundation \
    "$ROOT/apps/macos/Sources/MindmapCoreSceneLayout.swift" \
    "$ROOT/apps/macos/Sources/MindmapTreeCanonicalizer.swift" \
    "$ROOT/apps/macos/Tests/MindmapCoreSceneLayoutSmoke.swift" \
    -o "$WORK_DIR/mindmap-core-scene-layout-smoke"

"$WORK_DIR/mindmap-core-scene-layout-smoke"
