#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -framework AppKit \
    -framework SwiftUI \
    "$ROOT/apps/macos/Sources/MindmapInlineEditSession.swift" \
    "$ROOT/apps/macos/Sources/MindmapShortcutRouting.swift" \
    "$ROOT/apps/macos/Sources/MindmapNativeTextView.swift" \
    "$ROOT/apps/macos/Tests/MindmapEditorLifecycleSmoke.swift" \
    -o "$WORK_DIR/mindmap-editor-lifecycle-smoke"

"$WORK_DIR/mindmap-editor-lifecycle-smoke"
