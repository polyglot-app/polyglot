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

# Build all workspace binaries and libraries (release)
build-release:
    cargo build --workspace --locked --release

# Run the polyglot CLI with optional arguments
run-cli *args:
    cargo run --locked -p polyglot-cli -- {{args}}

# Run the polyglot-gui desktop application with optional arguments
run-gui *args:
    cargo run --locked -p polyglot-gui -- {{args}}

# Run full verification suite (check, test, clippy)
verify: check test clippy

# Remove Cargo build artifacts
clean:
    cargo clean
