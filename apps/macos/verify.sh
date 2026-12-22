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

echo "Testing CC Switch Codex Agent configuration..."
bash apps/macos/Tests/run-ccswitch-agent-config-smoke.sh

echo "Testing Agent permission presentation..."
bash apps/macos/Tests/run-agent-permission-presentation-smoke.sh

echo "Testing canonical context-menu plan..."
bash apps/macos/Tests/run-context-menu-plan-smoke.sh

echo "Testing shared Editor Navigator..."
bash apps/macos/Tests/run-editor-navigator-smoke.sh

echo "Testing file-session tabs and recent-directory curtain..."
bash apps/macos/Tests/run-file-session-tabs-smoke.sh

echo "Testing reusable Extension Workspace and staging..."
bash apps/macos/Tests/run-extension-workspace-smoke.sh

echo "Testing document presentation and four-mode policy..."
bash apps/macos/Tests/run-kite-document-presentation-smoke.sh

echo "Testing document syntax highlighting and definition navigation..."
bash apps/macos/Tests/run-kite-code-intelligence-smoke.sh

echo "Testing inspector metadata and routing..."
bash apps/macos/Tests/run-kite-inspector-metadata-smoke.sh

echo "Testing tab context menu..."
bash apps/macos/Tests/run-kite-tab-context-menu-smoke.sh

echo "Testing path-scoped Agent workspace..."
bash apps/macos/Tests/run-agent-workspace-smoke.sh

echo "Testing Nested Treemap directory properties..."
bash apps/macos/Tests/run-directory-properties-smoke.sh

echo "Testing Interaction V2 demo routing, layout matrix, media preferences, keyboard, dirty state and live Markdown..."
bash apps/macos/Tests/run-interaction-v2-demo-smoke.sh
echo "Testing Workbench shell routing and close plan..."
bash apps/macos/Tests/run-workbench-shell-smoke.sh

echo "Testing Git workspace shared model..."
bash apps/macos/Tests/run-git-workspace-registry-smoke.sh

echo "Testing document external-change recovery state..."
bash apps/macos/Tests/run-kite-document-state-smoke.sh

echo "Testing shared updater settings and capability client..."
bash apps/macos/Tests/run-kite-capability-client-smoke.sh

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
