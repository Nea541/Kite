#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DMG="${XMIND_DMG:-$HOME/Library/Caches/Homebrew/Cask/xmind--27.01.05089-202611160640.dmg}"
FIXTURE="${1:-$ROOT/tests/fixtures/mindmap/kite-rust-gpui-capability.xmind}"
OUTPUT="${2:-$ROOT/target/mindmap-acceptance/xmind27-readback.png}"
MOUNT="$(mktemp -d /tmp/kite-xmind-capture.XXXXXX)"
HELPER_DIR="$(mktemp -d /tmp/kite-xmind-helper.XXXXXX)"
APP=""
BEFORE_PIDS=""
NEW_WINDOW_PID=""

cleanup() {
    if [[ -n "$APP" ]]; then
        while read -r pid; do
            [[ -z "$pid" ]] && continue
            if ! printf '%s\n' "$BEFORE_PIDS" | grep -qx "$pid"; then
                kill "$pid" 2>/dev/null || true
            fi
        done < <(pgrep -f "$APP/Contents/MacOS/Xmind" 2>/dev/null || true)
    fi
    if hdiutil detach "$MOUNT" >/dev/null 2>&1; then
        rm -rf "$MOUNT"
    fi
    rm -rf "$HELPER_DIR"
}
trap cleanup EXIT INT TERM

if [[ "$(uname -s)" != Darwin ]]; then
    echo "xmind_capture_macos.sh requires macOS" >&2
    exit 2
fi
if [[ "$(sysctl -n kern.hv_vmm_present 2>/dev/null || echo 1)" != "0" ]]; then
    echo "XMind release-gate capture requires physical macOS" >&2
    exit 2
fi
if [[ ! -f "$DMG" ]]; then
    echo "missing XMind DMG: $DMG" >&2
    exit 1
fi
if [[ ! -f "$FIXTURE" ]]; then
    echo "missing fixture: $FIXTURE" >&2
    exit 1
fi
ACTUAL_DMG_SHA="$(shasum -a 256 "$DMG" | awk '{print $1}')"
EXPECTED_DMG_SHA="c0e0b60650659ef5ebee67b9c76e8c7c94a822d730cb69d075f3af40a32a9382"
if [[ "$ACTUAL_DMG_SHA" != "$EXPECTED_DMG_SHA" ]]; then
    echo "XMind DMG hash mismatch: $ACTUAL_DMG_SHA" >&2
    exit 1
fi

hdiutil attach -readonly -nobrowse -mountpoint "$MOUNT" "$DMG" >/dev/null
APP="$(find "$MOUNT" -maxdepth 1 -name '*.app' -print -quit)"
if [[ -z "$APP" ]]; then
    echo "XMind app not found in DMG" >&2
    exit 1
fi
VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")"
BUILD="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$APP/Contents/Info.plist")"
APP_SHA="$(shasum -a 256 "$APP/Contents/MacOS/Xmind" | awk '{print $1}')"
if [[ "$VERSION" != "27.01.05089" || "$BUILD" != "2026111606400" ]]; then
    echo "unexpected XMind version/build: $VERSION ($BUILD)" >&2
    exit 1
fi
if [[ "$APP_SHA" != "104accf266c705cbe99867cac1a61eaa49e52cc7297a1dc22a0186f67f4c5369" ]]; then
    echo "XMind app hash mismatch: $APP_SHA" >&2
    exit 1
fi

# Electron cannot reliably initialize its profile while the app bundle is on a
# read-only DMG. Copy the already hash-verified app to a writable temp directory
# before launching it.
COPY="$HELPER_DIR/Xmind.app"
ditto "$APP" "$COPY"
APP="$COPY"
hdiutil detach "$MOUNT" >/dev/null
rm -rf "$MOUNT"

WINDOW_HELPER="$HELPER_DIR/kite-window-id"
swiftc "$ROOT/scripts/acceptance/macos_window_id.swift" -o "$WINDOW_HELPER"
BEFORE="$HELPER_DIR/before-windows.json"
"$WINDOW_HELPER" Xmind > "$BEFORE"
BEFORE_PIDS="$(pgrep -f "$APP/Contents/MacOS/Xmind" 2>/dev/null || true)"
open -n -a "$APP" "$FIXTURE"
DEADLINE=$((SECONDS + 90))
WINDOW_JSON=""
while (( SECONDS < DEADLINE )); do
    CURRENT="$("$WINDOW_HELPER" Xmind 2>/dev/null || echo '[]')"
    WINDOW_JSON="$(python3 - "$BEFORE" "$CURRENT" <<'PY'
import json, sys
before = {row["window_number"] for row in json.load(open(sys.argv[1], encoding="utf-8"))}
rows = [row for row in json.loads(sys.argv[2]) if row["window_number"] not in before]
rows.sort(key=lambda row: row["width"] * row["height"], reverse=True)
print(json.dumps(rows[0] if rows else {}))
PY
)"
    if [[ "$WINDOW_JSON" != "{}" ]]; then
        break
    fi
    sleep 0.5
done
if [[ -z "$WINDOW_JSON" || "$WINDOW_JSON" == "{}" ]]; then
    echo "timed out waiting for a new XMind window" >&2
    exit 1
fi

WINDOW_ID="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["window_number"])' "$WINDOW_JSON")"
NEW_WINDOW_PID="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["owner_pid"])' "$WINDOW_JSON")"
mkdir -p "$(dirname "$OUTPUT")"
/usr/sbin/screencapture -x -o -l "$WINDOW_ID" "$OUTPUT"
test -s "$OUTPUT"
echo "$OUTPUT"
echo "sha256=$(shasum -a 256 "$OUTPUT" | awk '{print $1}')"
echo "xmind_version=$VERSION"
echo "xmind_build=$BUILD"
echo "xmind_app_sha256=$APP_SHA"
