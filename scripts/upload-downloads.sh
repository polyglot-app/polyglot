#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

bucket="${1:-polyglot-downloads}"
version="${RELEASE_VERSION:-$("$ROOT_DIR/scripts/workspace-version.sh")}"
tag="v${version#v}"
out_dir="$ROOT_DIR/dist/downloads"

sha256_file() {
    local filepath="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$filepath" | awk '{print $1}'
    else
        shasum -a 256 "$filepath" | awk '{print $1}'
    fi
}

shopt -s nullglob
files=("$out_dir"/*)
if [[ ${#files[@]} -eq 0 ]]; then
    echo "error: no files found in $out_dir" >&2
    exit 1
fi

remote_sums="$(mktemp)"
trap 'rm -f "$remote_sums"' EXIT

has_remote_sums=0
if wrangler r2 object get "${bucket}/${tag}/SHA256SUMS.txt" --file "$remote_sums" --remote >/dev/null 2>&1; then
    has_remote_sums=1
    echo "Found existing ${tag}/SHA256SUMS.txt in r2://${bucket}; checking SHA-256 hashes to skip unchanged files."
else
    rm -f "$remote_sums"
    touch "$remote_sums"
fi

remote_hash_for() {
    local target="$1"
    awk -v name="$target" '$2 == name { print $1; exit }' "$remote_sums"
}

uploaded=0
skipped=0

# Upload release binaries first (skipping any whose local SHA-256 matches R2's SHA256SUMS.txt).
for filepath in "${files[@]}"; do
    [[ -f "$filepath" ]] || continue
    filename="$(basename "$filepath")"
    [[ "$filename" == "SHA256SUMS.txt" ]] && continue

    if [[ "$has_remote_sums" -eq 1 ]]; then
        local_hash="$(sha256_file "$filepath")"
        expected_hash="$(remote_hash_for "$filename")"
        if [[ -n "$expected_hash" && "$local_hash" == "$expected_hash" ]]; then
            echo "Skipping ${filename} (unchanged, sha256 matches R2)."
            skipped=$((skipped + 1))
            continue
        fi
    fi

    content_type="application/octet-stream"
    if [[ "$filename" == *.cdx.json ]]; then
        content_type="application/vnd.cyclonedx+json; charset=utf-8"
    elif [[ "$filename" == *.json ]]; then
        content_type="application/json; charset=utf-8"
    elif [[ "$filename" == *.zip ]]; then
        content_type="application/zip"
    elif [[ "$filename" == "LICENSE" || "$filename" == "LICENSE-PRO" ]]; then
        content_type="text/plain; charset=utf-8"
    fi

    echo "Uploading ${filename} -> r2://${bucket}/${tag}/${filename}..."
    wrangler r2 object put "${bucket}/${tag}/${filename}" \
        --file "$filepath" \
        --content-type "$content_type" \
        --cache-control "public, max-age=31536000, immutable" \
        --remote
    uploaded=$((uploaded + 1))
done

# Upload SHA256SUMS.txt last if missing, changed or if any artifact was updated.
if [[ -f "$out_dir/SHA256SUMS.txt" ]]; then
    local_sums_hash="$(sha256_file "$out_dir/SHA256SUMS.txt")"
    remote_sums_hash=""
    if [[ "$has_remote_sums" -eq 1 ]]; then
        remote_sums_hash="$(sha256_file "$remote_sums")"
    fi

    if [[ "$has_remote_sums" -eq 1 && "$uploaded" -eq 0 && "$local_sums_hash" == "$remote_sums_hash" ]]; then
        echo "Skipping SHA256SUMS.txt (unchanged, sha256 matches R2)."
        skipped=$((skipped + 1))
    else
        echo "Uploading SHA256SUMS.txt -> r2://${bucket}/${tag}/SHA256SUMS.txt..."
        wrangler r2 object put "${bucket}/${tag}/SHA256SUMS.txt" \
            --file "$out_dir/SHA256SUMS.txt" \
            --content-type "text/plain; charset=utf-8" \
            --cache-control "public, max-age=31536000, immutable" \
            --remote
        uploaded=$((uploaded + 1))
    fi
fi

echo "R2 sync complete for https://downloads.polyglotstudio.app/${tag}/ (CE): uploaded ${uploaded} file(s), skipped ${skipped} unchanged file(s)."
