#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
VERSION="${VERSION:-0.1.0}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist/macos}"
APP_NAME="Polyglot.app"
APP_DIR="$OUT_DIR/$APP_NAME"
CONTENTS_DIR="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"
MACOS_ICONS_DIR="$ROOT_DIR/icons/macos"
MACOS_ICNS="$MACOS_ICONS_DIR/Polyglot.icns"
TARGET_ARCH="aarch64-apple-darwin"
ARCH_LABEL="$TARGET_ARCH"

cd "$ROOT_DIR"
mkdir -p "$OUT_DIR"

echo "==> Compiling i18n catalogs (GUI & CLI)"
cargo run --locked -p polyglot-cli -- build --config crates/polyglot-gui/polyglot.toml
cargo run --locked -p polyglot-cli -- build --config crates/polyglot-cli/polyglot.toml

echo "==> Building release binaries (macOS Apple Silicon: $TARGET_ARCH)"
cargo build --locked --release --target "$TARGET_ARCH" -p polyglot-gui -p polyglot-cli
GUI_BIN="target/$TARGET_ARCH/release/polyglot-gui"
CLI_BIN="target/$TARGET_ARCH/release/polyglot"

echo "==> Assembling $APP_NAME"
rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"
cp -f "$GUI_BIN" "$MACOS_DIR/Polyglot"
chmod +x "$MACOS_DIR/Polyglot"

sed "s/@VERSION@/$VERSION/g" "$ROOT_DIR/scripts/packaging/macos/Info.plist.template" > "$CONTENTS_DIR/Info.plist"
plutil -lint "$CONTENTS_DIR/Info.plist"

if [[ ! -f "$MACOS_ICNS" || ! -d "$MACOS_ICONS_DIR/AppIcon.xcassets/AppIcon.appiconset" ]] || \
   [[ -f "$ROOT_DIR/icons/logo.png" && "$ROOT_DIR/icons/logo.png" -nt "$MACOS_ICNS" ]] || \
   [[ -f "$ROOT_DIR/icons/icon.png" && "$ROOT_DIR/icons/icon.png" -nt "$MACOS_ICNS" ]]; then
    echo "==> Generating macOS icon set in icons/macos"
    "$ROOT_DIR/scripts/macos/generate-icons.sh"
fi

echo "==> Installing Polyglot.icns into $APP_NAME"
cp -f "$MACOS_ICNS" "$RESOURCES_DIR/Polyglot.icns"

IDENTITY="${APPLE_SIGNING_IDENTITY:--}"
echo "==> Signing $APP_NAME (identity: $IDENTITY)"
if [[ "$IDENTITY" == "-" ]]; then
    codesign --force --deep --sign - "$APP_DIR"
else
    codesign --force --options runtime --timestamp --sign "$IDENTITY" "$MACOS_DIR/Polyglot"
    codesign --force --deep --options runtime --timestamp --sign "$IDENTITY" "$APP_DIR"
fi
codesign --verify --deep --strict "$APP_DIR"

ZIP_PATH="$OUT_DIR/Polyglot-$VERSION-$ARCH_LABEL.app.zip"
CLI_TAR_PATH="$OUT_DIR/polyglot-cli-$VERSION-$ARCH_LABEL.tar.gz"
CLI_STAGE="$OUT_DIR/cli-staging"
DMG_PATH="$OUT_DIR/Polyglot-$VERSION-$ARCH_LABEL.dmg"
DMG_STAGE="$OUT_DIR/dmg-staging"

rm -rf "$CLI_STAGE"
mkdir -p "$CLI_STAGE"
cp -f "$CLI_BIN" "$CLI_STAGE/polyglot"
chmod +x "$CLI_STAGE/polyglot"
if [[ "$IDENTITY" == "-" ]]; then
    codesign --force --sign - "$CLI_STAGE/polyglot"
else
    codesign --force --options runtime --timestamp --sign "$IDENTITY" "$CLI_STAGE/polyglot"
fi

rm -f "$ZIP_PATH" "$CLI_TAR_PATH" "$DMG_PATH"
ditto -c -k --keepParent "$APP_DIR" "$ZIP_PATH"
tar -C "$CLI_STAGE" -czf "$CLI_TAR_PATH" polyglot
rm -rf "$CLI_STAGE"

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
