#!/usr/bin/env python3
"""Generate THIRD_PARTY_LICENSES from the locked Cargo dependency graph.

Run via `just third-party-licenses`.
"""

from __future__ import annotations

import collections
import json
import pathlib
import subprocess
import sys


def load_third_party_packages() -> list[dict]:
    raw = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1"],
        text=True,
    )
    meta = json.loads(raw)
    workspace_ids = set(meta.get("workspace_members", []))
    packages = [
        pkg for pkg in meta["packages"] if pkg["id"] not in workspace_ids
    ]
    packages.sort(key=lambda p: (p["name"].lower(), p["name"], p["version"]))
    return packages


def render_licenses(packages: list[dict]) -> str:
    by_expr: collections.Counter[str] = collections.Counter()
    for pkg in packages:
        expr = pkg.get("license") or pkg.get("license_file") or "UNKNOWN"
        by_expr[expr] += 1

    lines: list[str] = [
        "# Third-Party Licenses",
        "",
        "Polyglot incorporates open-source third-party Rust crates governed by their",
        "respective licenses. This file is generated from `Cargo.lock` via",
        "`just third-party-licenses` and must be kept in sync whenever dependencies are",
        "added, updated or removed.",
        "",
        f"Total third-party crate versions: {len(packages)}",
        "",
        "## License Summary",
        "",
        "| License Expression | Crates |",
        "| --- | ---: |",
    ]
    for expr, count in sorted(by_expr.items(), key=lambda kv: (-kv[1], kv[0])):
        lines.append(f"| `{expr}` | {count} |")

    lines.extend(
        [
            "",
            "## Dependencies",
            "",
        ]
    )

    for pkg in packages:
        name = pkg["name"]
        version = pkg["version"]
        expr = pkg.get("license") or pkg.get("license_file") or "UNKNOWN"
        repo = pkg.get("repository") or pkg.get("homepage") or ""
        if repo:
            lines.append(f"- **{name} {version}** — `{expr}` — {repo}")
        else:
            lines.append(f"- **{name} {version}** — `{expr}`")

    lines.append("")
    return "\n".join(lines)


def main() -> int:
    repo_root = pathlib.Path(__file__).resolve().parent.parent
    out_path = repo_root / "THIRD_PARTY_LICENSES"
    packages = load_third_party_packages()
    content = render_licenses(packages)

    if "--check" in sys.argv[1:]:
        existing = out_path.read_text(encoding="utf-8") if out_path.exists() else ""
        if existing != content:
            print(
                "error: THIRD_PARTY_LICENSES is out of sync with Cargo.lock. "
                "Run `just third-party-licenses` to update it.",
                file=sys.stderr,
            )
            return 1
        print(f"THIRD_PARTY_LICENSES is up to date ({len(packages)} crates).")
        return 0

    out_path.write_text(content, encoding="utf-8")
    print(f"Wrote {out_path} ({len(packages)} third-party crate versions).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
