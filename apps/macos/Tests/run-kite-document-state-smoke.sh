#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    "$ROOT/apps/macos/Sources/KiteDocumentPresentation.swift" \
    "$ROOT/apps/macos/Sources/KiteDocumentState.swift" \
    "$ROOT/apps/macos/Tests/KiteDocumentStateSmoke.swift" \
    -o "$WORK_DIR/kite-document-state-smoke"

"$WORK_DIR/kite-document-state-smoke"
