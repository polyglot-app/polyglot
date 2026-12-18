#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=./common.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/common.sh"
cd "$WEBSITE_DIR"

bucket="${1:-polyglot-downloads}"
tag="$(read_release_tag)"

shopt -s nullglob
files=(public/downloads/*)
if [[ ${#files[@]} -eq 0 ]]; then
    echo "error: no files found in public/downloads" >&2
    exit 1
fi

uploaded=0
for filepath in "${files[@]}"; do
    [[ -f "$filepath" ]] || continue
    filename="$(basename "$filepath")"
    content_type="application/octet-stream"
    if [[ "$filename" == *.txt ]]; then
        content_type="text/plain; charset=utf-8"
    fi
    echo "Uploading ${filename} -> r2://${bucket}/${tag}/${filename}..."
    pnpm exec wrangler r2 object put "${bucket}/${tag}/${filename}" \
        --file "$filepath" \
        --content-type "$content_type" \
        --cache-control "public, max-age=31536000, immutable" \
        --remote
    uploaded=$((uploaded + 1))
done

echo "Uploaded ${uploaded} file(s) to https://downloads.polyglotstudio.app/${tag}/"
