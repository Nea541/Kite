#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

echo "==> Markdown live engine tests"
cargo test --locked --lib markdown_live

echo "==> Mermaid diagram engine tests"
cargo test --locked --lib markdown_diagram

echo "==> GPUI integration clippy"
cargo clippy --locked --features gpui-preview --bin kite-explorer -- -D warnings

echo "==> Formatting and diff checks"
cargo fmt --all -- --check
git diff --check

echo "Markdown live regression passed."
