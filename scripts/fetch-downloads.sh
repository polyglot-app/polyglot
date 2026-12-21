#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

force=0
for arg in "$@"; do
    if [[ "$arg" == "--force" || "$arg" == "-f" ]]; then
        force=1
    fi
done

version="${RELEASE_VERSION:-$("$ROOT_DIR/scripts/workspace-version.sh")}"
tag="v${version#v}"
stamp_key="${tag}-ce"
out_dir="$ROOT_DIR/dist/downloads"
stamp_file="$out_dir/.downloads-version"

if [[ "$force" -eq 0 && -f "$stamp_file" && "$(cat "$stamp_file")" == "$stamp_key" && -f "$out_dir/SHA256SUMS.txt" ]]; then
    all_present=1
    while read -r _hash filename; do
        [[ -z "${filename:-}" ]] && continue
        [[ "$filename" == *-ce || "$filename" == *-ce.* || "$filename" == *.cdx.json || "$filename" == polyglot-sandbox-*.zip || "$filename" == LICENSE || "$filename" == LICENSE-PRO ]] || continue
        [[ "$filename" == polyglot-cli-*-linux-*-ce.tar.gz || "$filename" == polyglot-cli-*-pc-windows-*-ce.zip ]] && continue
        if [[ ! -f "$out_dir/${filename}" ]]; then
            all_present=0
            break
        fi
    done < "$out_dir/SHA256SUMS.txt"

    if [[ "$all_present" -eq 1 ]]; then
        echo "Downloads for ${tag} (CE) are already up to date in dist/downloads."
        exit 0
    fi
fi

rm -rf "$out_dir"
mkdir -p "$out_dir"
echo "Downloading Polyglot ${tag} (CE) release assets into dist/downloads..."
gh release download "${tag}" \
    --repo "${GH_REPO:-polyglot-app/polyglot}" \
    --dir "$out_dir" \
    --pattern '*-ce' \
    --pattern '*-ce.*' \
    --pattern '*.cdx.json' \
    --pattern 'polyglot-sandbox-*.zip' \
    --pattern 'LICENSE' \
    --pattern 'LICENSE-PRO' \
    --pattern 'SHA256SUMS.txt' \
    --clobber
rm -f "$out_dir"/polyglot-website-*.zip \
      "$out_dir"/polyglot-cli-*-linux-*-ce.tar.gz \
      "$out_dir"/polyglot-cli-*-pc-windows-*-ce.zip
printf '%s\n' "${stamp_key}" > "$stamp_file"
ls -lh "$out_dir"
