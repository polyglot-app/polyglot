#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
version="$(awk '
    /^\[workspace\.package\]/ { in_section = 1; next }
    /^\[/ { in_section = 0 }
    in_section && /^[[:space:]]*version[[:space:]]*=/ {
        if (match($0, /"[^"]+"/)) {
            print substr($0, RSTART + 1, RLENGTH - 2)
            exit
        }
    }
' "${ROOT_DIR}/Cargo.toml")"

if [[ -z "$version" ]]; then
    echo "error: could not read [workspace.package].version from Cargo.toml" >&2
    exit 1
fi

printf '%s\n' "$version"
