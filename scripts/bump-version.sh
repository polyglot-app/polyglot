#!/usr/bin/env bash
# Bump the workspace release version in root Cargo.toml (both [workspace.package].version
# and the internal polyglot-lib workspace dependency) and sync workspace entries in Cargo.lock.
set -euo pipefail

if [ $# -ne 1 ]; then
    echo "Usage: $0 <version>  (e.g. 0.5.0)" >&2
    exit 1
fi

NEW_VERSION="${1#v}"
if ! printf '%s\n' "$NEW_VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$'; then
    echo "Error: invalid semver version '$NEW_VERSION'" >&2
    exit 1
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO_TOML="$ROOT_DIR/Cargo.toml"

python3 - "$CARGO_TOML" "$NEW_VERSION" <<'PY'
import re
import sys
from pathlib import Path

path = Path(sys.argv[1])
version = sys.argv[2]
text = path.read_text(encoding="utf-8")

updated, n1 = re.subn(
    r'(?ms)^(\[workspace\.package\]\n(?:[^\[]*?\n)?version\s*=\s*")[^"]+(")',
    rf'\g<1>{version}\g<2>',
    text,
    count=1,
)
if n1 != 1:
    sys.exit("Error: failed to locate [workspace.package] version in Cargo.toml")

updated, n2 = re.subn(
    r'(?m)^(polyglot-lib\s*=\s*\{[^}\n]*\bversion\s*=\s*")[^"]+(")',
    rf'\g<1>{version}\g<2>',
    updated,
    count=1,
)
if n2 != 1:
    sys.exit("Error: failed to locate polyglot-lib workspace dependency version in Cargo.toml")

path.write_text(updated, encoding="utf-8")
PY

(cd "$ROOT_DIR" && cargo update --workspace)
echo "Bumped workspace version to $NEW_VERSION"
