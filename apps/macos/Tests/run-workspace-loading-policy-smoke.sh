#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    "$ROOT/apps/macos/Sources/KiteWorkspaceLoadingPolicy.swift" \
    "$ROOT/apps/macos/Tests/WorkspaceLoadingPolicySmoke.swift" \
    -o "$WORK_DIR/workspace-loading-policy-smoke"

"$WORK_DIR/workspace-loading-policy-smoke"
