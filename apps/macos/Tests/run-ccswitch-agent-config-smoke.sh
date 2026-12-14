#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/kite-ccswitch-agent-config.XXXXXX")"
TARGET="$(uname -m)-apple-macos13.0"
trap 'rm -rf "$WORK_DIR"' EXIT

xcrun swiftc \
    -parse-as-library \
    -warnings-as-errors \
    -strict-concurrency=complete \
    -target "$TARGET" \
    -sdk "$(xcrun --sdk macosx --show-sdk-path)" \
    -framework Foundation \
    -framework CryptoKit \
    "$ROOT/apps/macos/Sources/KiteCCSwitchAgentConfig.swift" \
    "$ROOT/apps/macos/Tests/KiteCCSwitchAgentConfigSmoke.swift" \
    -o "$WORK_DIR/ccswitch-agent-config-smoke"

"$WORK_DIR/ccswitch-agent-config-smoke"
