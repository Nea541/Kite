#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -framework AppKit \
    "$ROOT/apps/macos/Sources/KiteWindowWorkspaceExpansionPlanner.swift" \
    "$ROOT/apps/macos/Tests/WindowWorkspaceExpansionSmoke.swift" \
    -o "$WORK_DIR/window-workspace-expansion-smoke"

"$WORK_DIR/window-workspace-expansion-smoke"
