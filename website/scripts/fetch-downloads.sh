#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=./common.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/common.sh"
cd "$WEBSITE_DIR"

force=0
for arg in "$@"; do
    if [[ "$arg" == "--force" || "$arg" == "-f" ]]; then
        force=1
    fi
done

tag="$(read_release_tag)"
stamp_key="${tag}-ce"
stamp_file=".astro/downloads-version"

if [[ "$force" -eq 0 && -f "$stamp_file" && "$(cat "$stamp_file")" == "$stamp_key" && -f "public/downloads/SHA256SUMS.txt" ]]; then
    all_present=1
    while read -r _hash filename; do
        [[ -z "${filename:-}" ]] && continue
        [[ "$filename" == *-ce || "$filename" == *-ce.* || "$filename" == *.cdx.json || "$filename" == polyglot-sandbox-*.zip || "$filename" == LICENSE || "$filename" == LICENSE-PRO ]] || continue
        # Skip mise-only CLI archives (Linux/Windows); macOS CLI .tar.gz is linked from the website.
        [[ "$filename" == polyglot-cli-*-linux-*-ce.tar.gz || "$filename" == polyglot-cli-*-pc-windows-*-ce.zip ]] && continue
        if [[ ! -f "public/downloads/${filename}" ]]; then
            all_present=0
            break
        fi
    done < "public/downloads/SHA256SUMS.txt"

    if [[ "$all_present" -eq 1 ]]; then
        echo "Downloads for ${tag} (CE) are already up to date in public/downloads."
        exit 0
    fi
fi

rm -rf public/downloads
mkdir -p public/downloads
echo "Downloading Polyglot ${tag} (CE) release assets into public/downloads..."
gh release download "${tag}" \
    --repo "${GH_REPO:-polyglot-app/polyglot}" \
    --dir public/downloads \
    --pattern '*-ce' \
    --pattern '*-ce.*' \
    --pattern '*.cdx.json' \
    --pattern 'polyglot-sandbox-*.zip' \
    --pattern 'LICENSE' \
    --pattern 'LICENSE-PRO' \
    --pattern 'SHA256SUMS.txt' \
    --clobber
rm -f public/downloads/polyglot-website-*.zip \
      public/downloads/polyglot-cli-*-linux-*-ce.tar.gz \
      public/downloads/polyglot-cli-*-pc-windows-*-ce.zip
mkdir -p "$(dirname "$stamp_file")"
printf '%s\n' "${stamp_key}" > "$stamp_file"
ls -lh public/downloads
