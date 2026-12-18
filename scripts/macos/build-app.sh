#!/usr/bin/env bash
# Unified macOS Polyglot.app builder powered by Cargo + XcodeGen + xcodebuild.
# Used by `just run-gui`, `just xcode`, `just package-macos`, and GitHub Release CI so
# dev and release builds share the exact same icon sets, Info.plist, and entitlements.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

CONFIG="Debug"
VERSION="${VERSION:-$("$ROOT_DIR/scripts/workspace-version.sh")}"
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

# 2. Resolve Apple Development Team ID (explicit DEVELOPMENT_TEAM, parsed from APPLE_SIGNING_IDENTITY,
# or auto-detected if a single Apple Development signing identity exists in the login keychain).
TEAM_ID="${DEVELOPMENT_TEAM:-}"
if [[ -z "$TEAM_ID" && -n "${APPLE_SIGNING_IDENTITY:-}" && "${APPLE_SIGNING_IDENTITY}" != "-" ]]; then
    if [[ "$APPLE_SIGNING_IDENTITY" =~ \(([A-Z0-9]{10})\)$ ]]; then
        TEAM_ID="${BASH_REMATCH[1]}"
    fi
fi
if [[ -z "$TEAM_ID" && "${CODE_SIGNING_ALLOWED:-}" != "NO" && "${APPLE_SIGNING_IDENTITY:-}" != "-" ]]; then
    DETECTED_TEAMS="$(security find-identity -v -p codesigning 2>/dev/null \
        | grep 'Apple Development:' \
        | sed -nE 's/.*\(([A-Z0-9]{10})\)"$/\1/p' \
        | sort -u || true)"
    if [[ -n "$DETECTED_TEAMS" && "$(printf '%s\n' "$DETECTED_TEAMS" | wc -l | tr -d ' ')" -eq 1 ]]; then
        TEAM_ID="$DETECTED_TEAMS"
    fi
fi
BUNDLE_ID="${PRODUCT_BUNDLE_IDENTIFIER:-app.polyglot}"

# 2b. Optional pre-downloaded provisioning profile (used for manual Developer ID signing on CI).
PROFILE_UUID=""
PROFILE_NAME=""
XCODE_SIGN_STYLE="Automatic"
if [[ "$CONFIG" == "Release" && -n "${APPLE_PROVISIONING_PROFILE_PATH:-}" ]]; then
    if [[ ! -f "$APPLE_PROVISIONING_PROFILE_PATH" ]]; then
        echo "error: APPLE_PROVISIONING_PROFILE_PATH does not exist: $APPLE_PROVISIONING_PROFILE_PATH" >&2
        exit 1
    fi
    PROFILE_PLIST="$(mktemp)"
    security cms -D -i "$APPLE_PROVISIONING_PROFILE_PATH" > "$PROFILE_PLIST"
    PROFILE_UUID="$(/usr/libexec/PlistBuddy -c 'Print :UUID' "$PROFILE_PLIST")"
    PROFILE_NAME="$(/usr/libexec/PlistBuddy -c 'Print :Name' "$PROFILE_PLIST")"
    if [[ -z "$TEAM_ID" ]]; then
        TEAM_ID="$(/usr/libexec/PlistBuddy -c 'Print :TeamIdentifier:0' "$PROFILE_PLIST" 2>/dev/null || true)"
    fi
    rm -f "$PROFILE_PLIST"

    # Install into both legacy (Xcode <=15) and modern (Xcode 16+) provisioning profile locations.
    for PROFILE_DIR in \
        "$HOME/Library/MobileDevice/Provisioning Profiles" \
        "$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"; do
        mkdir -p "$PROFILE_DIR"
        cp -f "$APPLE_PROVISIONING_PROFILE_PATH" "$PROFILE_DIR/${PROFILE_UUID}.provisionprofile"
    done
    echo "==> Installed provisioning profile '$PROFILE_NAME' ($PROFILE_UUID)"
    XCODE_SIGN_STYLE="Manual"
fi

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

DEVELOPMENT_TEAM="$TEAM_ID" CODE_SIGN_STYLE="$XCODE_SIGN_STYLE" xcodegen generate --quiet \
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
    STAGED_APP="$DERIVED_DATA/Build/Products/$CONFIG/Polyglot.app"
    rm -rf "$STAGED_APP/Contents/_CodeSignature" "$STAGED_APP/Contents/MacOS/Polyglot"
    xcodebuild "${COMMON_XCODE_ARGS[@]}" CODE_SIGNING_ALLOWED=NO build
    BUILT_APP="$STAGED_APP"
    codesign --force --deep --sign - "$BUILT_APP"
elif [[ "$CONFIG" == "Release" ]]; then
    ARCHIVE_PATH="$XCODE_DIR/Polyglot.xcarchive"
    EXPORT_DIR="$XCODE_DIR/export"
    EXPORT_PLIST="$XCODE_DIR/ExportOptions.plist"
    EXPORT_METHOD="${APPLE_EXPORT_METHOD:-developer-id}"
    rm -rf "$ARCHIVE_PATH" "$EXPORT_DIR" "$EXPORT_PLIST"

    if [[ "$XCODE_SIGN_STYLE" == "Manual" ]]; then
        SIGN_CERT="${APPLE_SIGNING_IDENTITY:-Developer ID Application}"
        xcodebuild "${COMMON_XCODE_ARGS[@]}" \
            -archivePath "$ARCHIVE_PATH" \
            "DEVELOPMENT_TEAM=$TEAM_ID" \
            "CODE_SIGN_STYLE=Manual" \
            "CODE_SIGN_IDENTITY=$SIGN_CERT" \
            "PROVISIONING_PROFILE_SPECIFIER=$PROFILE_NAME" \
            archive

        /usr/libexec/PlistBuddy -c "Add :method string \"${EXPORT_METHOD}\"" "$EXPORT_PLIST"
        /usr/libexec/PlistBuddy -c "Add :signingStyle string manual" "$EXPORT_PLIST"
        /usr/libexec/PlistBuddy -c "Add :teamID string \"${TEAM_ID}\"" "$EXPORT_PLIST"
        /usr/libexec/PlistBuddy -c "Add :signingCertificate string \"${SIGN_CERT}\"" "$EXPORT_PLIST"
        /usr/libexec/PlistBuddy -c "Add :provisioningProfiles dict" "$EXPORT_PLIST"
        /usr/libexec/PlistBuddy -c "Add :provisioningProfiles:${BUNDLE_ID} string \"${PROFILE_UUID}\"" "$EXPORT_PLIST"

        xcodebuild -exportArchive \
            -archivePath "$ARCHIVE_PATH" \
            -exportPath "$EXPORT_DIR" \
            -exportOptionsPlist "$EXPORT_PLIST"
    else
        xcodebuild "${COMMON_XCODE_ARGS[@]}" \
            -archivePath "$ARCHIVE_PATH" \
            -allowProvisioningUpdates \
            "${AUTH_FLAGS[@]}" \
            "DEVELOPMENT_TEAM=$TEAM_ID" \
            archive

        /usr/libexec/PlistBuddy -c "Add :method string \"${EXPORT_METHOD}\"" "$EXPORT_PLIST"
        /usr/libexec/PlistBuddy -c "Add :signingStyle string automatic" "$EXPORT_PLIST"
        /usr/libexec/PlistBuddy -c "Add :teamID string \"${TEAM_ID}\"" "$EXPORT_PLIST"

        xcodebuild -exportArchive \
            -archivePath "$ARCHIVE_PATH" \
            -exportPath "$EXPORT_DIR" \
            -exportOptionsPlist "$EXPORT_PLIST" \
            -allowProvisioningUpdates \
            "${AUTH_FLAGS[@]}"
    fi

    BUILT_APP="$EXPORT_DIR/Polyglot.app"
else
    # Always remove the prior executable and code signature before incremental Debug builds.
    # Otherwise, Xcode skips Ld & CodeSign when only Rust sources changed, leaving the
    # unsigned/ad-hoc Rust binary copied by "Install Rust Binary" without keychain entitlements.
    STAGED_APP="$DERIVED_DATA/Build/Products/$CONFIG/Polyglot.app"
    rm -rf "$STAGED_APP/Contents/_CodeSignature" "$STAGED_APP/Contents/MacOS/Polyglot"

    xcodebuild "${COMMON_XCODE_ARGS[@]}" \
        -allowProvisioningUpdates \
        "${AUTH_FLAGS[@]}" \
        "DEVELOPMENT_TEAM=$TEAM_ID" \
        build
    BUILT_APP="$STAGED_APP"
fi

if [[ ! -d "$BUILT_APP" ]]; then
    echo "error: expected built app bundle at $BUILT_APP" >&2
    exit 1
fi

# 5. Enforce signing, provisioning profile, and Data Protection Keychain entitlements on signed builds.
if [[ "$FORCE_UNSIGNED" -eq 0 ]]; then
    codesign --verify --deep --strict "$BUILT_APP"
    CS_INFO="$(codesign -dvv "$BUILT_APP" 2>&1)"
    if printf '%s\n' "$CS_INFO" | grep -q '^Signature=adhoc$'; then
        echo "error: $BUILT_APP ended up ad-hoc signed instead of team-signed ($TEAM_ID)" >&2
        exit 1
    fi
    ENTITLEMENTS_XML="$(codesign -d --entitlements - --xml "$BUILT_APP" 2>/dev/null || true)"
    if ! printf '%s\n' "$ENTITLEMENTS_XML" | grep -q 'keychain-access-groups'; then
        echo "error: $BUILT_APP is missing the keychain-access-groups entitlement (required for Data Protection Keychain / Touch ID)" >&2
        exit 1
    fi
    if [[ ! -f "$BUILT_APP/Contents/embedded.provisionprofile" ]]; then
        echo "error: $BUILT_APP is missing Contents/embedded.provisionprofile (required for Data Protection Keychain on macOS)" >&2
        exit 1
    fi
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
