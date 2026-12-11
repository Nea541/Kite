#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/kite-file-session-tabs.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

SDK_PATH="$(xcrun --sdk macosx --show-sdk-path)"
TARGET_ARCH="$(uname -m)"

xcrun swiftc \
    -parse-as-library \
    -target "${TARGET_ARCH}-apple-macos13.0" \
    -sdk "$SDK_PATH" \
    -framework AppKit \
    -framework Combine \
    -framework SwiftUI \
    "$ROOT/apps/macos/Sources/KiteFileSessionTabs.swift" \
    "$ROOT/apps/macos/Sources/KiteRecentDirectoryCurtain.swift" \
    "$ROOT/apps/macos/Tests/KiteFileSessionTabsSmoke.swift" \
    -o "$WORK_DIR/kite-file-session-tabs-smoke"

"$WORK_DIR/kite-file-session-tabs-smoke"
