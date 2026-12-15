# List all available tasks
default:
    @just --list

# Type-check all workspace targets with Cargo.lock locked
check:
    cargo check --workspace --locked --all-targets

# Run all workspace unit, snapshot, and integration tests
test:
    cargo test --workspace --locked

# Run tests for polyglot-core only
test-core:
    cargo test -p polyglot-core --locked

# Run tests for polyglot-cli only
test-cli:
    cargo test -p polyglot-cli --locked

# Run tests for polyglot-gui only
test-gui:
    cargo test -p polyglot-gui --locked

# Run clippy lints across all workspace targets
clippy:
    cargo clippy --workspace --locked --all-targets

# Format all Rust source files in the workspace
fmt:
    cargo fmt --all

# Check formatting without modifying files
fmt-check:
    cargo fmt --all --check

# Build all workspace binaries and libraries (debug)
build:
    cargo build --workspace --locked

# Build all workspace binaries and libraries (release, after compiling i18n catalogs)
build-release: build-i18n
    cargo build --workspace --locked --release

# Run the polyglot CLI with optional arguments
run-cli *args: build-i18n
    cargo run --locked -p polyglot-cli -- {{args}}

# Run the polyglot-gui desktop application with optional arguments
run-gui *args: build-i18n
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "$(uname -s)" == "Darwin" ]]; then
        cargo build --locked -p polyglot-gui
        bundle="target/debug/Polyglot.app/Contents"
        mkdir -p "$bundle/MacOS" "$bundle/Resources"
        if [[ ! -f "icons/macos/Polyglot.icns" ]]; then
            ./scripts/macos/generate-icons.sh
        fi
        cp -f "icons/macos/Polyglot.icns" "$bundle/Resources/Polyglot.icns"
        cat > "$bundle/Info.plist" << 'PLIST'
    <?xml version="1.0" encoding="UTF-8"?>
    <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
    <plist version="1.0">
    <dict>
        <key>CFBundleDevelopmentRegion</key>
        <string>en</string>
        <key>CFBundleDisplayName</key>
        <string>Polyglot</string>
        <key>CFBundleExecutable</key>
        <string>Polyglot</string>
        <key>CFBundleIconFile</key>
        <string>Polyglot</string>
        <key>CFBundleIdentifier</key>
        <string>app.polyglot</string>
        <key>CFBundleName</key>
        <string>Polyglot</string>
        <key>CFBundlePackageType</key>
        <string>APPL</string>
        <key>CFBundleShortVersionString</key>
        <string>0.1.0</string>
        <key>LSMinimumSystemVersion</key>
        <string>11.0</string>
        <key>NSHighResolutionCapable</key>
        <true/>
    </dict>
    </plist>
    PLIST
        cp -f "target/debug/polyglot-gui" "$bundle/MacOS/Polyglot"
        exec "$bundle/MacOS/Polyglot" {{args}}
    else
        cargo run --locked -p polyglot-gui -- {{args}}
    fi

# Compile polyglot-gui's own .mf2 catalog into generated Fluent (.ftl) and Rust keys
build-gui-i18n:
    cargo run --locked -p polyglot-cli -- build --config crates/polyglot-gui/polyglot.toml

# Compile polyglot-cli's own .mf2 catalog into generated Fluent (.ftl) and Rust keys
build-cli-i18n:
    cargo run --locked -p polyglot-cli -- build --config crates/polyglot-cli/polyglot.toml

# Compile both GUI and CLI .mf2 catalogs into generated Fluent (.ftl) and Rust keys
build-i18n: build-gui-i18n build-cli-i18n

# Run full verification suite (check, test, clippy)
verify: check test clippy

# Generate macOS icon assets in icons/macos from icons/logo.png (or icons/icon.png)
icons-macos:
    ./scripts/macos/generate-icons.sh

# Build release macOS Polyglot.app bundle & .dmg (sign/notarize if Apple env vars are set)
package-macos:
    ./scripts/packaging/macos/package-macos.sh

# Build release Linux executables plus .rpm / .pkg.tar.zst installers
package-linux:
    ./scripts/packaging/linux/package-linux.sh

# Remove Cargo build artifacts
clean:
    cargo clean
