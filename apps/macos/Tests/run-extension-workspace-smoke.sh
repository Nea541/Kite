#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

SDK_PATH="$(xcrun --sdk macosx --show-sdk-path)"
TARGET="$(uname -m)-apple-macos13.0"
SOURCES=(
    "$ROOT/apps/macos/Sources/GlassSurface.swift"
    "$ROOT/apps/macos/Sources/KiteFileDragProvider.swift"
    "$ROOT/apps/macos/Sources/KiteExtensionWorkspaceModel.swift"
    "$ROOT/apps/macos/Sources/KiteExtensionWorkspaceView.swift"
)

xcrun swiftc \
    -swift-version 5 \
    -warnings-as-errors \
    -target "$TARGET" \
    -sdk "$SDK_PATH" \
    -parse-as-library \
    -framework AppKit \
    -framework SwiftUI \
    -framework UniformTypeIdentifiers \
    -typecheck \
    "${SOURCES[@]}"

xcrun swiftc \
    -swift-version 5 \
    -warnings-as-errors \
    -target "$TARGET" \
    -sdk "$SDK_PATH" \
    -parse-as-library \
    -framework AppKit \
    -framework SwiftUI \
    -framework UniformTypeIdentifiers \
    "${SOURCES[@]}" \
    "$ROOT/apps/macos/Tests/KiteExtensionWorkspaceSmoke.swift" \
    -o "$WORK_DIR/extension-workspace-smoke"

"$WORK_DIR/extension-workspace-smoke"
