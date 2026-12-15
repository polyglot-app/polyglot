#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

cargo build --locked -p polyglot-gui

if [[ ! -f "icons/macos/Polyglot.icns" ]]; then
    ./scripts/macos/generate-icons.sh
fi

ARCH="$(uname -m)"
XCODE_DIR="$ROOT_DIR/target/xcode"
XCODE_PROJ="$XCODE_DIR/Polyglot.xcodeproj"
DERIVED_DATA="$XCODE_DIR/DerivedData"
APP_BIN="$DERIVED_DATA/Build/Products/Debug/Polyglot.app/Contents/MacOS/Polyglot"

if [[ -n "${DEVELOPMENT_TEAM:-}" ]] && command -v xcodegen >/dev/null 2>&1 && command -v xcodebuild >/dev/null 2>&1; then
    mkdir -p "$XCODE_DIR"
    xcodegen generate --quiet \
        --spec "$ROOT_DIR/macos/project.yml" \
        --project "$XCODE_DIR" \
        --project-root "$XCODE_DIR"

    xcodebuild \
        -project "$XCODE_PROJ" \
        -scheme Polyglot \
        -configuration Debug \
        -destination "platform=macOS,arch=$ARCH" \
        -derivedDataPath "$DERIVED_DATA" \
        -allowProvisioningUpdates \
        DEVELOPMENT_TEAM="$DEVELOPMENT_TEAM" \
        PRODUCT_BUNDLE_IDENTIFIER="${PRODUCT_BUNDLE_IDENTIFIER:-app.polyglot}" \
        POLYGLOT_PREBUILT_BIN="$ROOT_DIR/target/debug/polyglot-gui" \
        build

    exec "$APP_BIN" "$@"
fi

if [[ -z "${DEVELOPMENT_TEAM:-}" ]]; then
    echo "note: DEVELOPMENT_TEAM is not set; launching unsigned dev bundle (Data Protection Keychain / Touch ID requires signing)." >&2
else
    echo "note: xcodegen/xcodebuild not found; launching unsigned dev bundle." >&2
fi

bundle="$ROOT_DIR/target/debug/Polyglot.app/Contents"
mkdir -p "$bundle/MacOS" "$bundle/Resources"
cp -f "$ROOT_DIR/icons/macos/Polyglot.icns" "$bundle/Resources/Polyglot.icns"
cat > "$bundle/Info.plist" << 'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>Polyglot</string>
    <key>CFBundleExecutable</key>
    <string>Polyglot</string>
    <key>CFBundleIconFile</key>
    <string>Polyglot</string>
    <key>CFBundleIdentifier</key>
    <string>app.polyglot</string>
    <key>CFBundleName</key>
    <string>Polyglot</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST
cp -f "$ROOT_DIR/target/debug/polyglot-gui" "$bundle/MacOS/Polyglot"
exec "$bundle/MacOS/Polyglot" "$@"
