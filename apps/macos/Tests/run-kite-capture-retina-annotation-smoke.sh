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
    echo "swiftc is required for the capture Retina/annotation smoke" >&2
    exit 2
fi

"${SWIFTC[@]}" \
    -parse-as-library \
    "$ROOT/apps/macos/Sources/CaptureUI/KiteCaptureModels.swift" \
    "$ROOT/apps/macos/Sources/CaptureUI/KiteCaptureOperationModels.swift" \
    "$ROOT/apps/macos/Sources/CaptureUI/KiteCaptureDocumentSession.swift" \
    "$ROOT/apps/macos/Tests/KiteCaptureRetinaAnnotationSmoke.swift" \
    -o "$WORK_DIR/kite-capture-retina-annotation-smoke"

"$WORK_DIR/kite-capture-retina-annotation-smoke"
