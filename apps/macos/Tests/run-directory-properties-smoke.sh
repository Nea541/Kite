#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
SDK_PATH="$(xcrun --sdk macosx --show-sdk-path)"
SWIFT_TARGET="$(uname -m)-apple-macos13.0"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/kite-directory-properties-smoke.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -typecheck \
    -target "$SWIFT_TARGET" \
    -sdk "$SDK_PATH" \
    -framework Foundation \
    -framework CoreGraphics \
    "$ROOT/apps/macos/Sources/KiteDirectoryPropertiesModel.swift"

xcrun swiftc \
    -O \
    -target "$SWIFT_TARGET" \
    -sdk "$SDK_PATH" \
    -framework Foundation \
    -framework CoreGraphics \
    "$ROOT/apps/macos/Sources/KiteDirectoryPropertiesModel.swift" \
    "$ROOT/apps/macos/Tests/DirectoryPropertiesSmoke.swift" \
    -o "$WORK_DIR/directory-properties-smoke"

"$WORK_DIR/directory-properties-smoke"
