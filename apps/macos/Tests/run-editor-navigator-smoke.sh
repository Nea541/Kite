#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
SWIFT_TARGET="$(uname -m)-apple-macos13.0"
trap 'rm -rf "$WORK_DIR"' EXIT

cd "$ROOT"
cargo build --locked --lib
cargo run --locked --features uniffi-bindgen --bin uniffi-bindgen -- \
    generate \
    --library "$ROOT/target/debug/libkite_core.dylib" \
    --language swift \
    --metadata-no-deps \
    --out-dir "$WORK_DIR/Generated"

echo "Type-checking shared Editor Navigator SwiftUI/AppKit component..."
xcrun swiftc \
    -parse-as-library \
    -warnings-as-errors \
    -strict-concurrency=complete \
    -typecheck \
    -target "$SWIFT_TARGET" \
    -framework Foundation \
    -framework Combine \
    -framework AppKit \
    -framework SwiftUI \
    -framework QuickLookUI \
    -framework UniformTypeIdentifiers \
    -I "$WORK_DIR/Generated" \
    -Xcc -fmodule-map-file="$WORK_DIR/Generated/kite_coreFFI.modulemap" \
    -Xcc -I"$WORK_DIR/Generated" \
    "$ROOT/apps/macos/Sources/GlassSurface.swift" \
    "$ROOT/apps/macos/Sources/EditorNavigatorModel.swift" \
    "$ROOT/apps/macos/Sources/EditorNavigatorView.swift" \
    "$WORK_DIR/Generated/kite_core.swift"

echo "Running Editor Navigator model and routing smoke test..."
xcrun swiftc \
    -parse-as-library \
    -warnings-as-errors \
    -strict-concurrency=complete \
    -target "$SWIFT_TARGET" \
    -framework Foundation \
    -framework Combine \
    "$ROOT/apps/macos/Sources/EditorNavigatorModel.swift" \
    "$ROOT/apps/macos/Tests/EditorNavigatorSmoke.swift" \
    -o "$WORK_DIR/editor-navigator-smoke"

"$WORK_DIR/editor-navigator-smoke"
