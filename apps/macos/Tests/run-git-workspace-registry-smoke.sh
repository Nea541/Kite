#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -framework Foundation \
    -framework SwiftUI \
    -framework AppKit \
    "$ROOT/apps/macos/Sources/KiteGitWorkspaceRegistry.swift" \
    "$ROOT/apps/macos/Sources/KiteGitWorkspaceModel.swift" \
    "$ROOT/apps/macos/Tests/KiteGitWorkspaceRegistrySmoke.swift" \
    -o "$WORK_DIR/git-workspace-registry-smoke"

"$WORK_DIR/git-workspace-registry-smoke"
