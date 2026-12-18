#!/usr/bin/env bash
# Shared helpers for website scripts.

WEBSITE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

read_release_tag() {
    local version
    version="$(sed -nE 's/^[[:space:]]*version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "${WEBSITE_DIR}/release-version.toml" | head -n 1)"
    if [[ -z "$version" ]]; then
        echo "error: could not read version from release-version.toml" >&2
        exit 1
    fi
    printf 'v%s\n' "${version#v}"
}
