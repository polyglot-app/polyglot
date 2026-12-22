# List all available tasks
default:
    @just --list

# Print the workspace version from root Cargo.toml
version:
    @./scripts/workspace-version.sh

# Bump the workspace version in Cargo.toml and sync workspace entries in Cargo.lock
bump-version version:
    ./scripts/bump-version.sh {{version}}

# Type-check all workspace targets with Cargo.lock locked
check:
    cargo check --workspace --locked --all-targets

# Run all workspace unit, snapshot, and integration tests
test:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${POLYGLOT_DATA_DIR:-}" ]]; then
        tmp_dir="$(mktemp -d)"
        trap 'rm -rf "$tmp_dir"' EXIT
        export POLYGLOT_DATA_DIR="$tmp_dir"
    fi
    cargo test --workspace --locked

# Run tests for polyglot-lib only
test-core:
    cargo test -p polyglot-lib --locked

# Run polyglot-lib test suite and print line/region/function coverage summary
coverage-core *args:
    cargo llvm-cov --package polyglot-lib --locked --summary-only {{args}}

# Generate and open an HTML coverage report for polyglot-lib
coverage-core-html *args:
    cargo llvm-cov --package polyglot-lib --locked --html --open {{args}}

# Run polyglot-lib tests and fail if line coverage is below 95%
coverage-core-check *args:
    cargo llvm-cov --package polyglot-lib --locked --summary-only --fail-under-lines 95 {{args}}

# Run tests for polyglot-cli only
test-cli:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${POLYGLOT_DATA_DIR:-}" ]]; then
        tmp_dir="$(mktemp -d)"
        trap 'rm -rf "$tmp_dir"' EXIT
        export POLYGLOT_DATA_DIR="$tmp_dir"
    fi
    cargo test -p polyglot-cli --locked

# Run polyglot-cli test suite and print line/region/function coverage summary
coverage-cli *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${POLYGLOT_DATA_DIR:-}" ]]; then
        tmp_dir="$(mktemp -d)"
        trap 'rm -rf "$tmp_dir"' EXIT
        export POLYGLOT_DATA_DIR="$tmp_dir"
    fi
    cargo llvm-cov --package polyglot-cli --locked --summary-only {{args}}

# Generate and open an HTML coverage report for polyglot-cli
coverage-cli-html *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${POLYGLOT_DATA_DIR:-}" ]]; then
        tmp_dir="$(mktemp -d)"
        trap 'rm -rf "$tmp_dir"' EXIT
        export POLYGLOT_DATA_DIR="$tmp_dir"
    fi
    cargo llvm-cov --package polyglot-cli --locked --html --open {{args}}

# Run polyglot-cli tests and fail if line coverage is below 95%
coverage-cli-check *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${POLYGLOT_DATA_DIR:-}" ]]; then
        tmp_dir="$(mktemp -d)"
        trap 'rm -rf "$tmp_dir"' EXIT
        export POLYGLOT_DATA_DIR="$tmp_dir"
    fi
    cargo llvm-cov --package polyglot-cli --locked --summary-only --fail-under-lines 95 {{args}}

# Run tests for polyglot-gui only (unit + headless GUI tests)
test-gui:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${POLYGLOT_DATA_DIR:-}" ]]; then
        tmp_dir="$(mktemp -d)"
        trap 'rm -rf "$tmp_dir"' EXIT
        export POLYGLOT_DATA_DIR="$tmp_dir"
    fi
    cargo test -p polyglot-gui --locked

# Run polyglot-gui test suite and print line/region/function coverage summary
coverage-gui *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${POLYGLOT_DATA_DIR:-}" ]]; then
        tmp_dir="$(mktemp -d)"
        trap 'rm -rf "$tmp_dir"' EXIT
        export POLYGLOT_DATA_DIR="$tmp_dir"
    fi
    cargo llvm-cov --package polyglot-gui --locked --summary-only {{args}}

# Generate and open an HTML coverage report for polyglot-gui
coverage-gui-html *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${POLYGLOT_DATA_DIR:-}" ]]; then
        tmp_dir="$(mktemp -d)"
        trap 'rm -rf "$tmp_dir"' EXIT
        export POLYGLOT_DATA_DIR="$tmp_dir"
    fi
    cargo llvm-cov --package polyglot-gui --locked --html --open {{args}}

# Run polyglot-gui tests and fail if line coverage is below 75%
coverage-gui-check *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${POLYGLOT_DATA_DIR:-}" ]]; then
        tmp_dir="$(mktemp -d)"
        trap 'rm -rf "$tmp_dir"' EXIT
        export POLYGLOT_DATA_DIR="$tmp_dir"
    fi
    cargo llvm-cov --package polyglot-gui --locked --summary-only --fail-under-lines 75 {{args}}

# Run real-window desktop GUI tests via gpui-kit driver (non-intrusive by default)
test-gui-desktop *args:
    cargo test --locked -p polyglot-gui --features driver --test desktop_launch -- {{args}}

# Run real-window desktop GUI tests visibly in the foreground
test-gui-desktop-visible *args:
    GPUI_KIT_DRIVER_FOREGROUND=1 cargo test --locked -p polyglot-gui --features driver --test desktop_launch -- {{args}}

# Run clippy lints across all workspace targets (treating warnings as errors)
clippy:
    cargo clippy --workspace --locked --all-targets -- -D warnings

# Format all Rust source files in the workspace
fmt:
    cargo fmt --all

# Check formatting without modifying files
fmt-check:
    cargo fmt --all --check

# Build all workspace binaries and libraries (debug)
build:
    cargo build --workspace --locked

# Build all workspace binaries and libraries (release)
build-release:
    cargo build --workspace --locked --release

# Run the polyglot CLI with optional arguments
run-cli *args:
    cargo run --locked -p polyglot-cli -- {{args}}

# Run the polyglot-gui desktop application with optional arguments
# On macOS, builds and signs Polyglot.app via XcodeGen + xcodebuild (with Touch ID / Data Protection Keychain when DEVELOPMENT_TEAM is set).
run-gui *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "$(uname -s)" == "Darwin" ]]; then
        exec ./scripts/macos/build-app.sh --config Debug --run -- {{args}}
    else
        cargo run --locked -p polyglot-gui -- {{args}}
    fi

# Build macOS Polyglot.app via the unified XcodeGen + xcodebuild pipeline (config: Debug or Release)
build-macos-app config="Debug":
    ./scripts/macos/build-app.sh --config {{config}}

# Generate and open the macOS Xcode project in target/xcode/Polyglot.xcodeproj (for signing/debugging)
xcode:
    ./scripts/macos/build-app.sh --generate-only
    open target/xcode/Polyglot.xcodeproj

# Compile polyglot-gui's own .mf2 catalog into generated Fluent (.ftl) and Rust keys
build-gui-i18n:
    cargo run --locked -p polyglot-cli -- build --config crates/polyglot-gui/polyglot.toml

# Compile polyglot-cli's own .mf2 catalog into generated Fluent (.ftl) and Rust keys
build-cli-i18n:
    cargo run --locked -p polyglot-cli -- build --config crates/polyglot-cli/polyglot.toml

# Compile both GUI and CLI .mf2 catalogs into generated Fluent (.ftl) and Rust keys
build-i18n: build-gui-i18n build-cli-i18n

# Capture real app screenshots headlessly for the repository README (no visible windows)
capture-readme-screenshots *args:
    cargo test --locked -p polyglot-gui --test capture_screenshots -- --scene overview --out-dir docs/screenshots {{args}}

# Run full verification suite (check, test, clippy)
verify: check test clippy

# Run cargo-deny checks (bans, licenses, advisories, sources) with Cargo.lock locked
deny *args:
    cargo deny --locked check {{args}}

# Print a report of all dependency licenses with Cargo.lock locked
licenses *args:
    cargo deny --locked list {{args}}

# Regenerate THIRD_PARTY_LICENSES from Cargo.lock (pass --check to verify it is in sync)
third-party-licenses *args:
    python3 scripts/generate-third-party-licenses.py {{args}}

# Generate macOS icon assets in icons/macos from icons/logo.png (or icons/icon.png)
icons-macos:
    ./scripts/macos/generate-icons.sh

# Build release macOS Polyglot.app bundle & .dmg (sign/notarize if Apple env vars are set)
package-macos:
    ./scripts/packaging/macos/package-macos.sh

# Build release Linux executables plus .rpm / .pkg.tar.zst installers
package-linux:
    ./scripts/packaging/linux/package-linux.sh

# Package Polyglot's 4-project localization workspace into dist/polyglot-sandbox-<version>.zip
package-sandbox *args:
    ./scripts/package-sandbox.sh {{args}}

# Download GitHub Release CE assets for the workspace version into dist/downloads (pass --force to re-download)
fetch-downloads *args:
    ./scripts/fetch-downloads.sh {{args}}

# Upload CE release assets from dist/downloads into Cloudflare R2 under v<version>/ (pass --force to re-download first)
upload-downloads bucket="polyglot-downloads" *args: (fetch-downloads args)
    ./scripts/upload-downloads.sh "{{bucket}}"

# Remove Cargo build artifacts
clean:
    cargo clean

# Remove llvm-cov coverage artifacts
clean-coverage:
    cargo llvm-cov clean --workspace
