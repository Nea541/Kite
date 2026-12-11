#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    "$ROOT/apps/macos/Sources/KiteDocumentPresentation.swift" \
    "$ROOT/apps/macos/Tests/KiteDocumentPresentationSmoke.swift" \
    -o "$WORK_DIR/kite-document-presentation-smoke"

"$WORK_DIR/kite-document-presentation-smoke"
