#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
VERSION="${VERSION:-0.1.0}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist/linux}"
ARCH="$(uname -m)"

cd "$ROOT_DIR"
mkdir -p "$OUT_DIR/bin"

echo "==> Building Linux release executables"
cargo build --locked --release -p polyglot-gui -p polyglot-cli

cp -f "target/release/polyglot-gui" "$OUT_DIR/bin/polyglot-gui"
cp -f "target/release/polyglot" "$OUT_DIR/bin/polyglot"
chmod +x "$OUT_DIR/bin/polyglot-gui" "$OUT_DIR/bin/polyglot"
cp -f "$OUT_DIR/bin/polyglot-gui" "$OUT_DIR/polyglot-gui-$VERSION-linux-$ARCH"
cp -f "$OUT_DIR/bin/polyglot" "$OUT_DIR/polyglot-cli-$VERSION-linux-$ARCH"

# Tarball with standalone executables
tar -C "$OUT_DIR/bin" -czf "$OUT_DIR/polyglot-$VERSION-linux-$ARCH.tar.gz" polyglot-gui polyglot

# RPM package via cargo-generate-rpm (if installed) or rpmbuild
if command -v cargo-generate-rpm >/dev/null 2>&1 || cargo generate-rpm --version >/dev/null 2>&1; then
    echo "==> Building .rpm package via cargo-generate-rpm"
    cargo generate-rpm -p crates/polyglot-gui -o "$OUT_DIR/"
    cargo generate-rpm -p crates/polyglot-cli -o "$OUT_DIR/"
else
    echo "note: cargo-generate-rpm not installed; install with: cargo install cargo-generate-rpm"
fi

# Arch Linux .pkg.tar.zst (plus .deb / .AppImage) via cargo-packager or zstd fallback
if command -v cargo-packager >/dev/null 2>&1; then
    echo "==> Building Linux packages via cargo-packager"
    cargo packager --release --config "$ROOT_DIR/Packager.toml" --formats deb,appimage,pacman --out-dir "$OUT_DIR" || true
fi

if ! compgen -G "$OUT_DIR/*.pkg.tar.zst" >/dev/null && command -v zstd >/dev/null 2>&1; then
    echo "==> Building Arch Linux .pkg.tar.zst package"
    PKG_ARCH="$ARCH"
    STAGE="$OUT_DIR/arch-pkg-root"
    rm -rf "$STAGE"
    mkdir -p "$STAGE/usr/bin" "$STAGE/usr/share/applications" "$STAGE/usr/share/icons/hicolor/512x512/apps"
    cp -f "$OUT_DIR/bin/polyglot-gui" "$STAGE/usr/bin/polyglot-gui"
    cp -f "$OUT_DIR/bin/polyglot" "$STAGE/usr/bin/polyglot"
    cp -f "$ROOT_DIR/scripts/packaging/linux/polyglot.desktop" "$STAGE/usr/share/applications/polyglot.desktop"
    if [[ -f "$ROOT_DIR/icons/polyglot-icon.png" ]]; then
        cp -f "$ROOT_DIR/icons/polyglot-icon.png" "$STAGE/usr/share/icons/hicolor/512x512/apps/polyglot.png"
    fi
    SIZE_BYTES=$(du -sb "$STAGE/usr" | awk '{print $1}')
    cat > "$STAGE/.PKGINFO" << PKGINFO
pkgname = polyglot
pkgbase = polyglot
pkgver = ${VERSION}-1
pkgdesc = Localization compiler and studio for ICU MessageFormat v2 and Fluent
url = https://github.com/polyglot/polyglot
builddate = $(date -u +%s)
packager = Polyglot Release Builder
size = ${SIZE_BYTES}
arch = ${PKG_ARCH}
license = MIT
license = Apache-2.0
PKGINFO
    tar --zstd -C "$STAGE" -cf "$OUT_DIR/polyglot-${VERSION}-1-${PKG_ARCH}.pkg.tar.zst" .PKGINFO usr
    rm -rf "$STAGE"
else
    echo "note: neither cargo-packager nor zstd found for .pkg.tar.zst"
fi

echo "==> Linux release artifacts in $OUT_DIR:"
ls -lh "$OUT_DIR"
