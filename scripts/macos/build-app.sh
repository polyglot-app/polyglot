#!/usr/bin/env bash
# Unified macOS Polyglot.app builder powered by Cargo + XcodeGen + xcodebuild.
# Used by `just run-gui`, `just xcode`, `just package-macos`, and GitHub Release CI so
# dev and release builds share the exact same icon sets, Info.plist, and entitlements.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

CONFIG="Debug"
VERSION="${VERSION:-0.1.0}"
RUST_TARGET=""
PREBUILT_BIN=""
OUT_APP=""
GENERATE_ONLY=0
RUN_APP=0
APP_ARGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --config)
            CONFIG="$2"
            shift 2
            ;;
        --version)
            VERSION="$2"
            shift 2
            ;;
        --target)
            RUST_TARGET="$2"
            shift 2
            ;;
        --prebuilt-bin)
            PREBUILT_BIN="$2"
            shift 2
            ;;
        --out)
            OUT_APP="$2"
            shift 2
            ;;
        --generate-only)
            GENERATE_ONLY=1
            shift
            ;;
        --run)
            RUN_APP=1
            shift
            ;;
        --)
            shift
            APP_ARGS=("$@")
            break
            ;;
        *)
            APP_ARGS+=("$1")
            shift
            ;;
    esac
done

if [[ "$CONFIG" != "Debug" && "$CONFIG" != "Release" ]]; then
    echo "error: --config must be Debug or Release (got '$CONFIG')" >&2
    exit 1
fi

# 1. Always ensure both AppIcon.xcassets and Polyglot.icns are up to date.
MACOS_ICONS_DIR="$ROOT_DIR/icons/macos"
MACOS_ICNS="$MACOS_ICONS_DIR/Polyglot.icns"
if [[ ! -f "$MACOS_ICNS" || ! -d "$MACOS_ICONS_DIR/AppIcon.xcassets/AppIcon.appiconset" ]] || \
   [[ -f "$ROOT_DIR/icons/logo.png" && "$ROOT_DIR/icons/logo.png" -nt "$MACOS_ICNS" ]] || \
   [[ -f "$ROOT_DIR/icons/icon.png" && "$ROOT_DIR/icons/icon.png" -nt "$MACOS_ICNS" ]]; then
    echo "==> Generating macOS icon sets (AppIcon.xcassets & Polyglot.icns)"
    "$ROOT_DIR/scripts/macos/generate-icons.sh"
fi

# 2. Resolve Apple Development Team ID (explicit DEVELOPMENT_TEAM or parsed from APPLE_SIGNING_IDENTITY).
TEAM_ID="${DEVELOPMENT_TEAM:-}"
if [[ -z "$TEAM_ID" && -n "${APPLE_SIGNING_IDENTITY:-}" && "${APPLE_SIGNING_IDENTITY}" != "-" ]]; then
    if [[ "$APPLE_SIGNING_IDENTITY" =~ \(([A-Z0-9]{10})\)$ ]]; then
        TEAM_ID="${BASH_REMATCH[1]}"
    fi
fi
BUNDLE_ID="${PRODUCT_BUNDLE_IDENTIFIER:-app.polyglot}"

# 3. Generate target/xcode/Polyglot.xcodeproj via XcodeGen.
if ! command -v xcodegen >/dev/null 2>&1; then
    echo "error: xcodegen is required (install via 'brew install xcodegen')" >&2
    exit 1
fi
if ! command -v xcodebuild >/dev/null 2>&1; then
    echo "error: xcodebuild is required (install Xcode)" >&2
    exit 1
fi

XCODE_DIR="$ROOT_DIR/target/xcode"
XCODE_PROJ="$XCODE_DIR/Polyglot.xcodeproj"
DERIVED_DATA="$XCODE_DIR/DerivedData"
mkdir -p "$XCODE_DIR"

DEVELOPMENT_TEAM="$TEAM_ID" xcodegen generate --quiet \
    --spec "$ROOT_DIR/macos/project.yml" \
    --project "$XCODE_DIR" \
    --project-root "$XCODE_DIR"

if [[ "$GENERATE_ONLY" -eq 1 ]]; then
    echo "Generated $XCODE_PROJ"
    exit 0
fi

# 4. Build the Rust GUI binary with Cargo (--locked) unless caller passed --prebuilt-bin.
if [[ -z "$PREBUILT_BIN" ]]; then
    CARGO_ARGS=(build --locked -p polyglot-gui)
    PROFILE_DIR="debug"
    if [[ "$CONFIG" == "Release" ]]; then
        CARGO_ARGS+=(--release)
        PROFILE_DIR="release"
    fi
    if [[ -n "$RUST_TARGET" ]]; then
        CARGO_ARGS+=(--target "$RUST_TARGET")
        PREBUILT_BIN="$ROOT_DIR/target/$RUST_TARGET/$PROFILE_DIR/polyglot-gui"
    else
        PREBUILT_BIN="$ROOT_DIR/target/$PROFILE_DIR/polyglot-gui"
    fi
    cargo "${CARGO_ARGS[@]}"
fi

if [[ ! -x "$PREBUILT_BIN" ]]; then
    echo "error: expected built Rust binary at $PREBUILT_BIN" >&2
    exit 1
fi

# Resolve macOS arch for xcodebuild destination.
case "$RUST_TARGET" in
    aarch64-apple-darwin) XCODE_ARCH="arm64" ;;
    x86_64-apple-darwin) XCODE_ARCH="x86_64" ;;
    "") XCODE_ARCH="$(uname -m)" ;;
    *) XCODE_ARCH="$(uname -m)" ;;
esac

# Optional App Store Connect API key auth flags for headless CI provisioning.
AUTH_FLAGS=()
if [[ -n "${APPLE_API_KEY:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ]]; then
    AUTH_FLAGS+=(
        -authenticationKeyPath "$APPLE_API_KEY"
        -authenticationKeyID "$APPLE_API_KEY_ID"
        -authenticationKeyIssuerID "$APPLE_API_ISSUER"
    )
fi

COMMON_XCODE_ARGS=(
    -project "$XCODE_PROJ"
    -scheme Polyglot
    -configuration "$CONFIG"
    -destination "platform=macOS,arch=$XCODE_ARCH"
    -derivedDataPath "$DERIVED_DATA"
    "PRODUCT_BUNDLE_IDENTIFIER=$BUNDLE_ID"
    "MARKETING_VERSION=$VERSION"
    "CURRENT_PROJECT_VERSION=$VERSION"
    "POLYGLOT_PREBUILT_BIN=$PREBUILT_BIN"
)

FORCE_UNSIGNED=0
if [[ "${CODE_SIGNING_ALLOWED:-}" == "NO" || "${APPLE_SIGNING_IDENTITY:-}" == "-" || -z "$TEAM_ID" ]]; then
    FORCE_UNSIGNED=1
fi

BUILT_APP=""
if [[ "$FORCE_UNSIGNED" -eq 1 ]]; then
    if [[ -z "$TEAM_ID" && "${APPLE_SIGNING_IDENTITY:-}" != "-" ]]; then
        echo "note: DEVELOPMENT_TEAM is not set; building ad-hoc signed Polyglot.app (Data Protection Keychain / Touch ID requires signing)." >&2
    fi
    xcodebuild "${COMMON_XCODE_ARGS[@]}" CODE_SIGNING_ALLOWED=NO build
    BUILT_APP="$DERIVED_DATA/Build/Products/$CONFIG/Polyglot.app"
    codesign --force --deep --sign - "$BUILT_APP"
elif [[ "$CONFIG" == "Release" ]]; then
    ARCHIVE_PATH="$XCODE_DIR/Polyglot.xcarchive"
    EXPORT_DIR="$XCODE_DIR/export"
    EXPORT_PLIST="$XCODE_DIR/ExportOptions.plist"
    EXPORT_METHOD="${APPLE_EXPORT_METHOD:-developer-id}"
    rm -rf "$ARCHIVE_PATH" "$EXPORT_DIR"

    xcodebuild "${COMMON_XCODE_ARGS[@]}" \
        -archivePath "$ARCHIVE_PATH" \
        -allowProvisioningUpdates \
        "${AUTH_FLAGS[@]}" \
        "DEVELOPMENT_TEAM=$TEAM_ID" \
        archive

    cat > "$EXPORT_PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>method</key>
    <string>${EXPORT_METHOD}</string>
    <key>signingStyle</key>
    <string>automatic</string>
    <key>teamID</key>
    <string>${TEAM_ID}</string>
</dict>
</plist>
PLIST

    xcodebuild -exportArchive \
        -archivePath "$ARCHIVE_PATH" \
        -exportPath "$EXPORT_DIR" \
        -exportOptionsPlist "$EXPORT_PLIST" \
        -allowProvisioningUpdates \
        "${AUTH_FLAGS[@]}"

    BUILT_APP="$EXPORT_DIR/Polyglot.app"
else
    xcodebuild "${COMMON_XCODE_ARGS[@]}" \
        -allowProvisioningUpdates \
        "${AUTH_FLAGS[@]}" \
        "DEVELOPMENT_TEAM=$TEAM_ID" \
        build
    BUILT_APP="$DERIVED_DATA/Build/Products/$CONFIG/Polyglot.app"
fi

if [[ ! -d "$BUILT_APP" ]]; then
    echo "error: expected built app bundle at $BUILT_APP" >&2
    exit 1
fi

if [[ -n "$OUT_APP" ]]; then
    mkdir -p "$(dirname "$OUT_APP")"
    rm -rf "$OUT_APP"
    cp -R "$BUILT_APP" "$OUT_APP"
    BUILT_APP="$OUT_APP"
fi

if [[ "$RUN_APP" -eq 1 ]]; then
    if [[ ${#APP_ARGS[@]} -gt 0 ]]; then
        exec "$BUILT_APP/Contents/MacOS/Polyglot" "${APP_ARGS[@]}"
    else
        exec "$BUILT_APP/Contents/MacOS/Polyglot"
    fi
fi

echo "Built $BUILT_APP"
