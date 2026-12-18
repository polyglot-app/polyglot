#!/usr/bin/env bash
# Shared helpers for website scripts.

WEBSITE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

read_release_tag() {
    local version="${RELEASE_VERSION:-}"
    if [[ -z "$version" ]]; then
        version="$(sed -nE 's/^[[:space:]]*version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "${WEBSITE_DIR}/release-version.toml" | head -n 1)"
    fi
    if [[ -z "$version" ]]; then
        echo "error: could not read version from release-version.toml" >&2
        exit 1
    fi
    printf 'v%s\n' "${version#v}"
}

sha256_file() {
    local filepath="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$filepath" | awk '{print $1}'
    else
        shasum -a 256 "$filepath" | awk '{print $1}'
    fi
}

run_wrangler() {
    if pnpm exec wrangler --version >/dev/null 2>&1; then
        pnpm exec wrangler "$@"
    else
        wrangler "$@"
    fi
}
