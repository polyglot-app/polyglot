#!/usr/bin/env bash
# Package Polyglot's workspace (strictly the members declared in root polyglot.toml)
# into a self-contained source-only polyglot-sandbox-<version>.zip archive using `polyglot archive export`.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:-$("$ROOT_DIR/scripts/workspace-version.sh")}"
VERSION="${VERSION#v}"
OUT_DIR="${2:-$ROOT_DIR/dist}"

mkdir -p "$OUT_DIR"
OUT_ZIP="$(cd "$OUT_DIR" && pwd)/polyglot-sandbox-${VERSION}.zip"

cd "$ROOT_DIR"

if [[ -n "${POLYGLOT_CLI_BIN:-}" && -x "${POLYGLOT_CLI_BIN}" ]]; then
    "$POLYGLOT_CLI_BIN" archive export \
        --config "$ROOT_DIR/polyglot.toml" \
        --output "$OUT_ZIP"
else
    cargo run --locked -p polyglot-cli -- archive export \
        --config "$ROOT_DIR/polyglot.toml" \
        --output "$OUT_ZIP"
fi

ls -lh "$OUT_ZIP"
