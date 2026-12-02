#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -D KITE_WORKBENCH_SMOKE \
    -framework AppKit \
    "$ROOT/apps/macos/Sources/KiteWorkbenchCommandRouter.swift" \
    "$ROOT/apps/macos/Sources/KiteWorkbenchWindowBridge.swift" \
    "$ROOT/apps/macos/Tests/WorkbenchShellSmoke.swift" \
    -o "$WORK_DIR/workbench-shell-smoke"

"$WORK_DIR/workbench-shell-smoke"
