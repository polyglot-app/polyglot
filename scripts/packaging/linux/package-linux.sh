#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
VERSION="${VERSION:-$("$ROOT_DIR/scripts/workspace-version.sh")}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist/linux}"
TARGET_ARCH="${TARGET_ARCH:-}"
HOST_OS="$(uname -s)"

cd "$ROOT_DIR"
mkdir -p "$OUT_DIR/bin"

echo "==> Compiling i18n catalogs (GUI & CLI)"
cargo run --locked -p polyglot-cli -- build --config crates/polyglot-gui/polyglot.toml
cargo run --locked -p polyglot-cli -- build --config crates/polyglot-cli/polyglot.toml

if [[ -n "$TARGET_ARCH" ]]; then
    ARCH="${TARGET_ARCH%%-*}"
    echo "==> Building Linux release executables ($TARGET_ARCH)"
    cargo build --locked --release --target "$TARGET_ARCH" -p polyglot-gui -p polyglot-cli
    BUILD_DIR="target/$TARGET_ARCH/release"
else
    ARCH="$(uname -m)"
    if [[ "$HOST_OS" != "Linux" ]]; then
        echo "warning: running package-linux.sh on $HOST_OS without TARGET_ARCH; compiled binaries target host ($HOST_OS/$ARCH)" >&2
    fi
    echo "==> Building Linux release executables ($ARCH)"
    cargo build --locked --release -p polyglot-gui -p polyglot-cli
    BUILD_DIR="target/release"
fi

cp -f "$BUILD_DIR/polyglot-gui" "$OUT_DIR/bin/polyglot-gui"
cp -f "$BUILD_DIR/polyglot" "$OUT_DIR/bin/polyglot"
chmod +x "$OUT_DIR/bin/polyglot-gui" "$OUT_DIR/bin/polyglot"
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
        [[ "$rpm_file" == *-ce.rpm ]] && continue
        mv -f "$rpm_file" "${rpm_file%.rpm}-ce.rpm"
    done
else
    echo "note: cargo-generate-rpm not installed; install with: cargo install cargo-generate-rpm"
fi

# Linux .deb / .AppImage / pacman bundles via cargo-packager (Linux hosts only)
if [[ "$HOST_OS" == "Linux" ]] && command -v cargo-packager >/dev/null 2>&1; then
    echo "==> Building Linux packages via cargo-packager (version $VERSION)"
    PACKAGER_CFG="$OUT_DIR/Packager.release.toml"
    sed -E "s/^version[[:space:]]*=[[:space:]]*\"[^\"]*\"/version = \"${VERSION}\"/" \
        "$ROOT_DIR/Packager.toml" > "$PACKAGER_CFG"
    PACKAGER_ARGS=(--config "$PACKAGER_CFG" --formats deb,appimage,pacman --binaries-dir "$OUT_DIR/bin" --out-dir "$OUT_DIR")
    if [[ -n "$TARGET_ARCH" ]]; then
        PACKAGER_ARGS+=(--target "$TARGET_ARCH")
    fi
    cargo packager "${PACKAGER_ARGS[@]}" || true
    rm -f "$PACKAGER_CFG"
    for deb_file in "$OUT_DIR"/*.deb; do
        [[ -e "$deb_file" ]] || continue
        [[ "$deb_file" == *-ce.deb ]] && continue
        mv -f "$deb_file" "${deb_file%.deb}-ce.deb"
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
pkgdesc = Localization compiler and studio for ICU MessageFormat v2 and Fluent
url = https://github.com/polyglot-app/polyglot
builddate = $(date -u +%s)
packager = Polyglot Release Builder
size = ${SIZE_BYTES}
arch = ${PKG_ARCH}
license = AGPL-3.0-or-later
PKGINFO
    tar --zstd -C "$STAGE" -cf "$OUT_DIR/polyglot-${VERSION}-1-${PKG_ARCH}-ce.pkg.tar.zst" .PKGINFO usr
    rm -rf "$STAGE"
elif ! compgen -G "$OUT_DIR/*-ce.pkg.tar.zst" >/dev/null; then
    echo "note: zstd not installed; install zstd to generate .pkg.tar.zst"
fi

echo "==> Linux release artifacts in $OUT_DIR:"
ls -lh "$OUT_DIR"
