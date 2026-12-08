#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
exec node "$ROOT/apps/macos/Tests/interaction-v2-demo-smoke.mjs"
