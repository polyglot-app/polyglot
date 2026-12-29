#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
VERSION="${VERSION:-$("$ROOT_DIR/scripts/workspace-version.sh")}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist/linux}"
TARGET_ARCH="${TARGET_ARCH:-}"
CLI_TARGET="${CLI_TARGET:-}"
MAX_GLIBC_VERSION="${MAX_GLIBC_VERSION:-2.35}"
HOST_OS="$(uname -s)"

verify_glibc_ceiling() {
    local bin="$1"
    local max_ver="$2"
    if ! command -v readelf >/dev/null 2>&1; then
        return 0
    fi
    local highest
    highest="$(
        readelf --version-info "$bin" 2>/dev/null \
            | grep -oE 'GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?' \
            | sed 's/^GLIBC_//' \
            | sort -Vu \
            | tail -n 1 || true
    )"
    if [[ -z "$highest" ]]; then
        echo "==> $(basename "$bin"): no GLIBC version symbols required (static)"
        return 0
    fi
    echo "==> $(basename "$bin"): max GLIBC symbol version = ${highest} (ceiling: ${max_ver})"
    local top
    top="$(printf '%s\n%s\n' "$max_ver" "$highest" | sort -V | tail -n 1)"
    if [[ "$top" != "$max_ver" ]]; then
        echo "error: $(basename "$bin") requires GLIBC_${highest}, exceeding ceiling GLIBC_${max_ver}" >&2
        exit 1
    fi
}

verify_static_binary() {
    local bin="$1"
    if ! command -v readelf >/dev/null 2>&1; then
        return 0
    fi
    if readelf -d "$bin" 2>/dev/null | grep -q '(NEEDED)'; then
        echo "error: $(basename "$bin") was expected to be statically linked (musl), but has dynamic NEEDED entries:" >&2
        readelf -d "$bin" | grep '(NEEDED)' >&2
        exit 1
    fi
    echo "==> $(basename "$bin"): verified static binary (zero dynamic library dependencies)"
}

cd "$ROOT_DIR"
mkdir -p "$OUT_DIR/bin"

echo "==> Compiling i18n catalogs (GUI & CLI)"
cargo run --locked -p polyglot-cli -- build --config crates/polyglot-gui/polyglot.toml
cargo run --locked -p polyglot-cli -- build --config crates/polyglot-cli/polyglot.toml

if [[ -n "$TARGET_ARCH" ]]; then
    ARCH="${TARGET_ARCH%%-*}"
    echo "==> Building Linux release GUI executable ($TARGET_ARCH)"
    cargo build --locked --release --target "$TARGET_ARCH" -p polyglot-gui
    GUI_BUILD_DIR="target/$TARGET_ARCH/release"
else
    ARCH="$(uname -m)"
    if [[ "$HOST_OS" != "Linux" ]]; then
        echo "warning: running package-linux.sh on $HOST_OS without TARGET_ARCH; compiled binaries target host ($HOST_OS/$ARCH)" >&2
    fi
    echo "==> Building Linux release GUI executable ($ARCH)"
    cargo build --locked --release -p polyglot-gui
    GUI_BUILD_DIR="target/release"
fi

if [[ -n "$CLI_TARGET" ]]; then
    echo "==> Building Linux release CLI executable ($CLI_TARGET)"
    cargo build --locked --release --target "$CLI_TARGET" -p polyglot-cli
    CLI_BUILD_DIR="target/$CLI_TARGET/release"
    mkdir -p target/release
    cp -f "$CLI_BUILD_DIR/polyglot" "target/release/polyglot"
elif [[ -n "$TARGET_ARCH" ]]; then
    echo "==> Building Linux release CLI executable ($TARGET_ARCH)"
    cargo build --locked --release --target "$TARGET_ARCH" -p polyglot-cli
    CLI_BUILD_DIR="target/$TARGET_ARCH/release"
else
    echo "==> Building Linux release CLI executable ($ARCH)"
    cargo build --locked --release -p polyglot-cli
    CLI_BUILD_DIR="target/release"
fi

cp -f "$GUI_BUILD_DIR/polyglot-gui" "$OUT_DIR/bin/polyglot-gui"
cp -f "$CLI_BUILD_DIR/polyglot" "$OUT_DIR/bin/polyglot"
chmod +x "$OUT_DIR/bin/polyglot-gui" "$OUT_DIR/bin/polyglot"

if [[ "$HOST_OS" == "Linux" ]]; then
    verify_glibc_ceiling "$OUT_DIR/bin/polyglot-gui" "$MAX_GLIBC_VERSION"
    if [[ "$CLI_TARGET" == *-musl ]]; then
        verify_static_binary "$OUT_DIR/bin/polyglot"
    else
        verify_glibc_ceiling "$OUT_DIR/bin/polyglot" "$MAX_GLIBC_VERSION"
    fi
fi

cp -f "$OUT_DIR/bin/polyglot-gui" "$OUT_DIR/polyglot-gui-$VERSION-linux-$ARCH-ce"
cp -f "$OUT_DIR/bin/polyglot" "$OUT_DIR/polyglot-cli-$VERSION-linux-$ARCH-ce"

# Tarballs with standalone executables (combined + CLI-only for mise/tooling)
tar -C "$OUT_DIR/bin" -czf "$OUT_DIR/polyglot-$VERSION-linux-$ARCH-ce.tar.gz" polyglot-gui polyglot
tar -C "$OUT_DIR/bin" -czf "$OUT_DIR/polyglot-cli-$VERSION-linux-$ARCH-ce.tar.gz" polyglot

# RPM package via cargo-generate-rpm (if installed) or rpmbuild
if command -v cargo-generate-rpm >/dev/null 2>&1 || cargo generate-rpm --version >/dev/null 2>&1; then
    echo "==> Building .rpm package via cargo-generate-rpm (version $VERSION)"
    cargo generate-rpm -p crates/polyglot-gui -s "version = \"$VERSION\"" -o "$OUT_DIR/"
    cargo generate-rpm -p crates/polyglot-cli -s "version = \"$VERSION\"" -o "$OUT_DIR/"
    for rpm_file in "$OUT_DIR"/*.rpm; do
        [[ -e "$rpm_file" ]] || continue
        if [[ "$rpm_file" != *-ce.rpm ]]; then
            mv -f "$rpm_file" "${rpm_file%.rpm}-ce.rpm"
            rpm_file="${rpm_file%.rpm}-ce.rpm"
        fi
        if command -v rpm >/dev/null 2>&1; then
            echo "==> RPM requires for $(basename "$rpm_file"):"
            rpm -qpR "$rpm_file" || true
        fi
    done
else
    echo "note: cargo-generate-rpm not installed; install with: cargo install cargo-generate-rpm"
fi

# Linux .deb / .AppImage / pacman bundles via cargo-packager (Linux hosts only)
if [[ "$HOST_OS" == "Linux" ]] && command -v cargo-packager >/dev/null 2>&1; then
    echo "==> Building Linux packages via cargo-packager (version $VERSION)"
    PACKAGER_CFG="$OUT_DIR/Packager.release.toml"
    sed -E \
        -e "s/^version[[:space:]]*=[[:space:]]*\"[^\"]*\"/version = \"${VERSION}\"/" \
        -e "s|^binaries-dir[[:space:]]*=.*|binaries-dir = \"${OUT_DIR}/bin\"|" \
        -e "/^before-packaging-command[[:space:]]*=/d" \
        "$ROOT_DIR/Packager.toml" > "$PACKAGER_CFG"
    BASE_PACKAGER_ARGS=(--config "$PACKAGER_CFG" --out-dir "$OUT_DIR")
    if [[ -n "$TARGET_ARCH" ]]; then
        BASE_PACKAGER_ARGS+=(--target "$TARGET_ARCH")
    fi
    cargo packager "${BASE_PACKAGER_ARGS[@]}" --formats deb
    export APPIMAGE_EXTRACT_AND_RUN=1
    cargo packager "${BASE_PACKAGER_ARGS[@]}" --formats appimage,pacman || true
    rm -f "$PACKAGER_CFG"
    for deb_file in "$OUT_DIR"/*.deb; do
        [[ -e "$deb_file" ]] || continue
        if [[ "$deb_file" != *-ce.deb ]]; then
            mv -f "$deb_file" "${deb_file%.deb}-ce.deb"
            deb_file="${deb_file%.deb}-ce.deb"
        fi
        if command -v dpkg-deb >/dev/null 2>&1; then
            echo "==> DEB metadata for $(basename "$deb_file"):"
            dpkg-deb -f "$deb_file" Package Version Architecture Depends || true
        fi
    done
    for appimage_file in "$OUT_DIR"/*.AppImage; do
        [[ -e "$appimage_file" ]] || continue
        [[ "$appimage_file" == *-ce.AppImage ]] && continue
        mv -f "$appimage_file" "${appimage_file%.AppImage}-ce.AppImage"
    done
    for pkg_file in "$OUT_DIR"/*.pkg.tar.zst; do
        [[ -e "$pkg_file" ]] || continue
        [[ "$pkg_file" == *-ce.pkg.tar.zst ]] && continue
        mv -f "$pkg_file" "${pkg_file%.pkg.tar.zst}-ce.pkg.tar.zst"
    done
elif command -v cargo-packager >/dev/null 2>&1; then
    echo "note: skipping cargo-packager Linux formats (deb/appimage/pacman require a Linux host)"
fi

if ! compgen -G "$OUT_DIR/*-ce.pkg.tar.zst" >/dev/null && command -v zstd >/dev/null 2>&1; then
    echo "==> Building Arch Linux .pkg.tar.zst package"
    PKG_ARCH="$ARCH"
    STAGE="$OUT_DIR/arch-pkg-root"
    rm -rf "$STAGE"
    mkdir -p "$STAGE/usr/bin" "$STAGE/usr/share/applications" "$STAGE/usr/share/icons/hicolor/512x512/apps"
    cp -f "$OUT_DIR/bin/polyglot-gui" "$STAGE/usr/bin/polyglot-gui"
    cp -f "$OUT_DIR/bin/polyglot" "$STAGE/usr/bin/polyglot"
    cp -f "$ROOT_DIR/scripts/packaging/linux/polyglot.desktop" "$STAGE/usr/share/applications/polyglot.desktop"
    if [[ -f "$ROOT_DIR/icons/icon.png" ]]; then
        cp -f "$ROOT_DIR/icons/icon.png" "$STAGE/usr/share/icons/hicolor/512x512/apps/polyglot.png"
    elif [[ -f "$ROOT_DIR/icons/logo.png" ]]; then
        cp -f "$ROOT_DIR/icons/logo.png" "$STAGE/usr/share/icons/hicolor/512x512/apps/polyglot.png"
    fi
    if SIZE_BYTES=$(du -sb "$STAGE/usr" 2>/dev/null | awk '{print $1}') && [[ -n "$SIZE_BYTES" ]]; then
        :
    else
        SIZE_BYTES=$(( $(du -sk "$STAGE/usr" | awk '{print $1}') * 1024 ))
    fi
    cat > "$STAGE/.PKGINFO" << PKGINFO
pkgname = polyglot
pkgbase = polyglot
pkgver = ${VERSION}-1
pkgdesc = Localization compiler and studio for ICU MessageFormat v2
url = https://github.com/polyglot-app/polyglot
builddate = $(date -u +%s)
packager = Polyglot Release Builder
size = ${SIZE_BYTES}
arch = ${PKG_ARCH}
license = AGPL-3.0-or-later
depend = glibc
depend = gcc-libs
depend = fontconfig
depend = libx11
depend = libxcb
depend = libxkbcommon
depend = libxkbcommon-x11
depend = wayland
depend = vulkan-icd-loader
depend = alsa-lib
optdepend = vulkan-driver: GPU acceleration for Polyglot Studio
optdepend = org.freedesktop.secrets: OS keyring storage for AI provider keys
PKGINFO
    tar --zstd -C "$STAGE" -cf "$OUT_DIR/polyglot-${VERSION}-1-${PKG_ARCH}-ce.pkg.tar.zst" .PKGINFO usr
    rm -rf "$STAGE"
elif ! compgen -G "$OUT_DIR/*-ce.pkg.tar.zst" >/dev/null; then
    echo "note: zstd not installed; install zstd to generate .pkg.tar.zst"
fi

echo "==> Linux release artifacts in $OUT_DIR:"
ls -lh "$OUT_DIR"
