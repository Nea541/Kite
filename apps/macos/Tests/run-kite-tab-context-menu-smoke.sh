#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/kite-tab-context-menu-smoke.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -framework AppKit \
    "$ROOT/apps/macos/Sources/KiteTabContextMenu.swift" \
    "$ROOT/apps/macos/Tests/KiteTabContextMenuSmoke.swift" \
    -o "$WORK_DIR/kite-tab-context-menu-smoke"

"$WORK_DIR/kite-tab-context-menu-smoke"
