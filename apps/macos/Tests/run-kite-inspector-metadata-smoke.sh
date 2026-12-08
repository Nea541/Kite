#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -framework Foundation \
    "$ROOT/apps/macos/Sources/KiteInspectorMetadata.swift" \
    "$ROOT/apps/macos/Tests/KiteInspectorMetadataSmoke.swift" \
    -o "$WORK_DIR/kite-inspector-metadata-smoke"

"$WORK_DIR/kite-inspector-metadata-smoke"
