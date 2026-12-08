#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
SWIFT_TARGET="$(uname -m)-apple-macos13.0"
trap 'rm -rf "$WORK_DIR"' EXIT

echo "Type-checking path-scoped Agent workspace store..."
xcrun swiftc \
    -parse-as-library \
    -warnings-as-errors \
    -typecheck \
    -target "$SWIFT_TARGET" \
    -framework Foundation \
    -framework Combine \
    "$ROOT/apps/macos/Sources/KiteAgentWorkspaceStore.swift"

echo "Running path-scoped Agent workspace smoke test..."
xcrun swiftc \
    -parse-as-library \
    -warnings-as-errors \
    -target "$SWIFT_TARGET" \
    -framework Foundation \
    -framework Combine \
    "$ROOT/apps/macos/Sources/KiteAgentWorkspaceStore.swift" \
    "$ROOT/apps/macos/Tests/KiteAgentWorkspaceSmoke.swift" \
    -o "$WORK_DIR/agent-workspace-smoke"

"$WORK_DIR/agent-workspace-smoke"
