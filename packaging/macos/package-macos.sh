#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="${VERSION:-0.1.0}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist/macos}"
APP_NAME="Polyglot.app"
APP_DIR="$OUT_DIR/$APP_NAME"
CONTENTS_DIR="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"
ICON_PNG="${ICON_PNG:-$ROOT_DIR/icons/polyglot-icon.png}"
TARGET_ARCH="${TARGET_ARCH:-}"

cd "$ROOT_DIR"
mkdir -p "$OUT_DIR"

echo "==> Building release binaries (macOS)"
if [[ "${UNIVERSAL:-0}" == "1" ]]; then
    cargo build --locked --release --target aarch64-apple-darwin -p polyglot-gui -p polyglot-cli
    cargo build --locked --release --target x86_64-apple-darwin -p polyglot-gui -p polyglot-cli
    GUI_BIN="$OUT_DIR/polyglot-gui-universal"
    CLI_BIN="$OUT_DIR/polyglot-universal"
    lipo -create \
        "target/aarch64-apple-darwin/release/polyglot-gui" \
        "target/x86_64-apple-darwin/release/polyglot-gui" \
        -output "$GUI_BIN"
    lipo -create \
        "target/aarch64-apple-darwin/release/polyglot" \
        "target/x86_64-apple-darwin/release/polyglot" \
        -output "$CLI_BIN"
    ARCH_LABEL="universal"
elif [[ -n "$TARGET_ARCH" ]]; then
    cargo build --locked --release --target "$TARGET_ARCH" -p polyglot-gui -p polyglot-cli
    GUI_BIN="target/$TARGET_ARCH/release/polyglot-gui"
    CLI_BIN="target/$TARGET_ARCH/release/polyglot"
    ARCH_LABEL="$TARGET_ARCH"
else
    cargo build --locked --release -p polyglot-gui -p polyglot-cli
    GUI_BIN="target/release/polyglot-gui"
    CLI_BIN="target/release/polyglot"
    ARCH_LABEL="$(uname -m)-apple-darwin"
fi

echo "==> Assembling $APP_NAME"
rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"
cp -f "$GUI_BIN" "$MACOS_DIR/Polyglot"
cp -f "$CLI_BIN" "$MACOS_DIR/polyglot"
chmod +x "$MACOS_DIR/Polyglot" "$MACOS_DIR/polyglot"

sed "s/@VERSION@/$VERSION/g" "$ROOT_DIR/packaging/macos/Info.plist.template" > "$CONTENTS_DIR/Info.plist"
plutil -lint "$CONTENTS_DIR/Info.plist"

if [[ -f "$ICON_PNG" ]]; then
    echo "==> Generating Polyglot.icns from $ICON_PNG"
    ICONSET_DIR="$OUT_DIR/Polyglot.iconset"
    rm -rf "$ICONSET_DIR"
    mkdir -p "$ICONSET_DIR"
    for size in 16 32 128 256 512; do
        sips -z "$size" "$size" "$ICON_PNG" --out "$ICONSET_DIR/icon_${size}x${size}.png" >/dev/null
        size2x=$((size * 2))
        sips -z "$size2x" "$size2x" "$ICON_PNG" --out "$ICONSET_DIR/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$ICONSET_DIR" -o "$RESOURCES_DIR/Polyglot.icns"
    rm -rf "$ICONSET_DIR"
else
    echo "note: $ICON_PNG not found yet; packaging without custom icon"
fi

IDENTITY="${APPLE_SIGNING_IDENTITY:--}"
echo "==> Signing $APP_NAME (identity: $IDENTITY)"
if [[ "$IDENTITY" == "-" ]]; then
    codesign --force --deep --sign - "$APP_DIR"
else
    codesign --force --options runtime --timestamp --sign "$IDENTITY" "$MACOS_DIR/polyglot"
    codesign --force --options runtime --timestamp --sign "$IDENTITY" "$MACOS_DIR/Polyglot"
    codesign --force --deep --options runtime --timestamp --sign "$IDENTITY" "$APP_DIR"
fi
codesign --verify --deep --strict "$APP_DIR"

ZIP_PATH="$OUT_DIR/Polyglot-$VERSION-$ARCH_LABEL.app.zip"
DMG_PATH="$OUT_DIR/Polyglot-$VERSION-$ARCH_LABEL.dmg"
DMG_STAGE="$OUT_DIR/dmg-staging"

rm -f "$ZIP_PATH" "$DMG_PATH"
ditto -c -k --keepParent "$APP_DIR" "$ZIP_PATH"

notarize_artifact() {
    local artifact="$1"
    if [[ -n "${APPLE_KEYCHAIN_PROFILE:-}" ]]; then
        xcrun notarytool submit "$artifact" --keychain-profile "$APPLE_KEYCHAIN_PROFILE" --wait
        return 0
    elif [[ -n "${APPLE_API_KEY:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ]]; then
        xcrun notarytool submit "$artifact" \
            --key "$APPLE_API_KEY" \
            --key-id "$APPLE_API_KEY_ID" \
            --issuer "$APPLE_API_ISSUER" \
            --wait
        return 0
    fi
    return 1
}

if [[ "$IDENTITY" != "-" ]]; then
    if notarize_artifact "$ZIP_PATH"; then
        echo "==> Stapling notarization ticket to $APP_NAME"
        xcrun stapler staple "$APP_DIR"
        rm -f "$ZIP_PATH"
        ditto -c -k --keepParent "$APP_DIR" "$ZIP_PATH"
    else
        echo "note: Developer ID signed, skipping notarization (set APPLE_KEYCHAIN_PROFILE or APPLE_API_KEY / APPLE_API_KEY_ID / APPLE_API_ISSUER)"
    fi
fi

echo "==> Creating drag-and-drop DMG ($DMG_PATH)"
rm -rf "$DMG_STAGE"
mkdir -p "$DMG_STAGE"
cp -R "$APP_DIR" "$DMG_STAGE/"
ln -s /Applications "$DMG_STAGE/Applications"
hdiutil create -volname "Polyglot" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_PATH" >/dev/null
rm -rf "$DMG_STAGE"

if [[ "$IDENTITY" != "-" ]]; then
    codesign --force --timestamp --sign "$IDENTITY" "$DMG_PATH"
    if notarize_artifact "$DMG_PATH"; then
        xcrun stapler staple "$DMG_PATH"
    fi
fi

echo "==> macOS packages ready in $OUT_DIR:"
ls -lh "$OUT_DIR"
