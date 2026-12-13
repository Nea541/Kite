#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/kite-code-intelligence-smoke.XXXXXX")"
SWIFT_TARGET="$(uname -m)-apple-macos13.0"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -warnings-as-errors \
    -strict-concurrency=complete \
    -target "$SWIFT_TARGET" \
    -framework AppKit \
    -framework Foundation \
    "$ROOT/apps/macos/Sources/KiteCodeIntelligence.swift" \
    "$ROOT/apps/macos/Tests/KiteCodeIntelligenceSmoke.swift" \
    -o "$WORK_DIR/kite-code-intelligence-smoke"

"$WORK_DIR/kite-code-intelligence-smoke"
