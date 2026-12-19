#!/usr/bin/env bash
# Package Polyglot's own 4-project localization workspace into a self-contained
# polyglot-sandbox-<version>.zip archive for users to explore in the GUI or CLI.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:-$("$ROOT_DIR/scripts/workspace-version.sh")}"
VERSION="${VERSION#v}"
OUT_DIR="${2:-$ROOT_DIR/dist}"

mkdir -p "$OUT_DIR"
OUT_ZIP="$(cd "$OUT_DIR" && pwd)/polyglot-sandbox-${VERSION}.zip"

STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT

cd "$ROOT_DIR"

# Copy workspace manifest, optional workspace glossaries, and each member's polyglot.toml + locales/*.mf2 + optional glossaries/
cp polyglot.toml "$STAGING/polyglot.toml"
if [ -d "glossaries" ]; then
    cp -R glossaries "$STAGING/glossaries"
fi

for member in crates/polyglot-gui crates/polyglot-cli website website/docs; do
    mkdir -p "$STAGING/$member"
    cp "$member/polyglot.toml" "$STAGING/$member/polyglot.toml"
    cp -R "$member/locales" "$STAGING/$member/locales"
    if [ -d "$member/glossaries" ]; then
        cp -R "$member/glossaries" "$STAGING/$member/glossaries"
    fi
done

rm -f "$OUT_ZIP"
(cd "$STAGING" && zip -qr "$OUT_ZIP" .)
ls -lh "$OUT_ZIP"
