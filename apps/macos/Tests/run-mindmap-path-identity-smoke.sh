#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -framework Foundation \
    "$ROOT/apps/macos/Sources/MindmapPathIdentity.swift" \
    "$ROOT/apps/macos/Sources/MindmapTabPolicy.swift" \
    "$ROOT/apps/macos/Tests/MindmapPathIdentitySmoke.swift" \
    -o "$WORK_DIR/mindmap-path-identity-smoke"

"$WORK_DIR/mindmap-path-identity-smoke"
