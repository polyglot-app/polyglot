#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=./common.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/common.sh"
cd "$WEBSITE_DIR"

env_name="${1:-}"
case "$env_name" in
    staging)
        site_url="https://staging.polyglotstudio.app"
        ;;
    production)
        site_url="https://polyglotstudio.app"
        ;;
    *)
        echo "usage: $0 <staging|production>" >&2
        exit 1
        ;;
esac

tag="$(read_release_tag)"
version_num="${tag#v}"
download_base="https://downloads.polyglotstudio.app/${tag}"

PUBLIC_RELEASE_VERSION="$version_num" just build-deploy "$site_url" "$download_base"

if [[ "$env_name" == "staging" ]]; then
    cat > dist/_headers <<'EOF'
/*
  X-Robots-Tag: noindex, nofollow
EOF
else
    rm -f dist/_headers
fi

run_wrangler deploy --env "$env_name"
