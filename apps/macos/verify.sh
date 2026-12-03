#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

echo "Checking Rust formatting..."
cargo fmt --all -- --check

echo "Running core tests..."
cargo test --locked --lib

echo "Running Clippy..."
cargo clippy --locked --all-targets -- -D warnings

echo "Testing directory watcher..."
bash apps/macos/test-directory-watcher.sh

echo "Testing file drag provider..."
bash apps/macos/test-file-drag.sh

echo "Testing Agent permission presentation..."
bash apps/macos/Tests/run-agent-permission-presentation-smoke.sh

echo "Testing canonical context-menu plan..."
bash apps/macos/Tests/run-context-menu-plan-smoke.sh
echo "Testing Workbench shell routing and close plan..."
bash apps/macos/Tests/run-workbench-shell-smoke.sh

echo "Testing Git workspace shared model..."
bash apps/macos/Tests/run-git-workspace-registry-smoke.sh

echo "Testing document external-change recovery state..."
bash apps/macos/Tests/run-kite-document-state-smoke.sh

echo "Testing Open With catalog..."
bash apps/macos/Tests/run-open-with-smoke.sh

echo "Testing tool registry..."
bash apps/macos/Tests/run-tool-registry-smoke.sh

echo "Testing Mindmap UI tree parity..."
bash apps/macos/Tests/run-mindmap-tree-parity-smoke.sh

echo "Testing Mindmap PNG/SVG export..."
bash apps/macos/Tests/run-mindmap-export-smoke.sh

echo "Testing Mindmap editor lifecycle and responder routing..."
bash apps/macos/Tests/run-mindmap-editor-lifecycle-smoke.sh

echo "Testing Mindmap path identity..."
bash apps/macos/Tests/run-mindmap-path-identity-smoke.sh

echo "Testing Mindmap window session..."
bash apps/macos/Tests/run-mindmap-window-session-smoke.sh

echo "Testing Mindmap Core scene layout..."
bash apps/macos/Tests/run-mindmap-core-scene-layout-smoke.sh

echo "Building release app..."
bash apps/macos/build.sh

echo "Testing Mindmap Workbench document host save and close..."
bash apps/macos/Tests/run-mindmap-document-host-smoke.sh

echo "macOS verification passed."
