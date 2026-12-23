#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APP_DIR="$ROOT/apps/macos/build/Kite.app"
CONTENTS="$APP_DIR/Contents"
GEN_DIR="$ROOT/apps/macos/Generated"
SDK_PATH="$(xcrun --sdk macosx --show-sdk-path)"
PROFILE="${KITE_BUILD_PROFILE:-release}"
APP_EXECUTABLE="Kite"
MACOS_ARCH="${KITE_MACOS_ARCH:-$(uname -m)}"
SWIFT_TARGET="$MACOS_ARCH-apple-macos13.0"

if [[ -z "${KITE_RELEASE_TAG:-}" && "$PROFILE" == "release" ]]; then
    if exact_tag="$(git -C "$ROOT" describe --tags --exact-match 2>/dev/null)"; then
        export KITE_RELEASE_TAG="$exact_tag"
    fi
fi
BUILD_VERSION="${KITE_RELEASE_TAG:-}"
BUILD_VERSION="${BUILD_VERSION#v}"
if [[ -z "$BUILD_VERSION" ]]; then
    BUILD_VERSION="$(awk -F'"' '/^version = / { print $2; exit }' "$ROOT/Cargo.toml")"
fi

case "$PROFILE" in
    release)
        TARGET_DIR="$ROOT/target/release"
        ;;
    debug)
        TARGET_DIR="$ROOT/target/debug"
        APP_EXECUTABLE="KiteMindmapDev"
        ;;
    *)
        echo "Unsupported KITE_BUILD_PROFILE: $PROFILE" >&2
        exit 2
        ;;
esac

cd "$ROOT"
if [[ "$PROFILE" == "release" ]]; then
    cargo build --release --locked --lib
else
    cargo build --locked --lib
fi

rm -rf "$GEN_DIR" "$APP_DIR"
mkdir -p "$GEN_DIR" "$CONTENTS/MacOS" "$CONTENTS/Frameworks" "$CONTENTS/Resources"

if [[ "$PROFILE" == "release" ]]; then
    cargo run --release --locked --features uniffi-bindgen --bin uniffi-bindgen -- \
        generate \
        --library "$TARGET_DIR/libkite_core.dylib" \
        --language swift \
        --out-dir "$GEN_DIR"
else
    cargo run --locked --features uniffi-bindgen --bin uniffi-bindgen -- \
        generate \
        --library "$TARGET_DIR/libkite_core.dylib" \
        --language swift \
        --out-dir "$GEN_DIR"
fi

APP_SWIFT_SOURCES=()
while IFS= read -r -d '' source; do
    APP_SWIFT_SOURCES+=("$source")
done < <(find "$ROOT/apps/macos/Sources" -name '*.swift' ! -path '*/CaptureBackend/*' -print0)

HELPER_SWIFT_SOURCES=()
while IFS= read -r -d '' source; do
    HELPER_SWIFT_SOURCES+=("$source")
done < <(find "$ROOT/apps/macos/Sources/CaptureBackend" -name '*.swift' -print0)
HELPER_SWIFT_SOURCES+=("$ROOT/apps/macos/CaptureCLI/KiteCaptureCLI.swift")

xcrun swiftc \
    -O \
    -target "$SWIFT_TARGET" \
    -parse-as-library \
    -framework AppKit \
    -framework ApplicationServices \
    -framework ScreenCaptureKit \
    -framework CoreGraphics \
    -framework CoreMedia \
    -framework CoreImage \
    -framework ImageIO \
    -framework Vision \
    -framework UniformTypeIdentifiers \
    "${HELPER_SWIFT_SOURCES[@]}" \
    -o "$TARGET_DIR/kite-capture-macos"

xcrun swiftc \
    -O \
    -target "$SWIFT_TARGET" \
    -parse-as-library \
    -sdk "$SDK_PATH" \
    -I "$GEN_DIR" \
    -Xcc -fmodule-map-file="$GEN_DIR/kite_coreFFI.modulemap" \
    -Xcc -I"$GEN_DIR" \
    -L "$TARGET_DIR" \
    -lkite_core \
    -framework AppKit \
    -framework CryptoKit \
    -framework QuickLookUI \
    -framework WebKit \
    -framework Carbon \
    -Xlinker -rpath \
    -Xlinker @executable_path/../Frameworks \
    "${APP_SWIFT_SOURCES[@]}" \
    "$GEN_DIR"/kite_core.swift \
    -o "$CONTENTS/MacOS/$APP_EXECUTABLE"

cp "$ROOT/apps/macos/Info.plist" "$CONTENTS/Info.plist"
/usr/libexec/PlistBuddy -c "Set :KiteBuildVersion $BUILD_VERSION" "$CONTENTS/Info.plist"
if [[ "$PROFILE" == "debug" ]]; then
    /usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier com.wyz541.kite.mindmapdev" "$CONTENTS/Info.plist"
    /usr/libexec/PlistBuddy -c "Set :CFBundleName Kite Mindmap Dev" "$CONTENTS/Info.plist"
    /usr/libexec/PlistBuddy -c "Set :CFBundleExecutable $APP_EXECUTABLE" "$CONTENTS/Info.plist"
fi
cp "$ROOT/assets/kite.icns" "$CONTENTS/Resources/AppIcon.icns"
cp "$ROOT/tests/fixtures/mindmap/kite-rust-gpui-capability.xmind" "$CONTENTS/Resources/"
cp "$TARGET_DIR/libkite_core.dylib" "$CONTENTS/Frameworks/"
cp "$TARGET_DIR/kite-capture-macos" "$CONTENTS/MacOS/kite-capture-macos"
chmod +x "$CONTENTS/MacOS/kite-capture-macos"
install_name_tool -id @rpath/libkite_core.dylib "$CONTENTS/Frameworks/libkite_core.dylib"

CORE_LINK="$(otool -L "$CONTENTS/MacOS/$APP_EXECUTABLE" | awk '/libkite_core\.dylib/ { print $1; exit }')"
if [ -n "$CORE_LINK" ] && [ "$CORE_LINK" != "@rpath/libkite_core.dylib" ]; then
    install_name_tool -change "$CORE_LINK" @rpath/libkite_core.dylib "$CONTENTS/MacOS/$APP_EXECUTABLE"
fi

codesign --force --deep --sign - "$APP_DIR"

echo "$APP_DIR"