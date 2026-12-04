#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

if command -v xcrun >/dev/null 2>&1; then
    SWIFTC=(xcrun swiftc)
elif command -v swiftc >/dev/null 2>&1; then
    SWIFTC=(swiftc)
else
    echo "swiftc is required for the capture output lifecycle smoke" >&2
    exit 2
fi

"${SWIFTC[@]}" \
    -parse-as-library \
    "$ROOT/apps/macos/Sources/CaptureUI/KiteCaptureOutputModels.swift" \
    "$ROOT/apps/macos/Tests/KiteCaptureOutputLifecycleSmoke.swift" \
    -o "$WORK_DIR/kite-capture-output-lifecycle-smoke"

"$WORK_DIR/kite-capture-output-lifecycle-smoke"
