# AGENTS.md

## Strict Dependency Policy (User Review Required)

All workspace dependencies have been reviewed, initialized, and locked in `Cargo.toml` and `Cargo.lock`.

- **FORBIDDEN without explicit user review and approval:**
  - Adding any new crate to `[workspace.dependencies]`, `[dependencies]`, `[dev-dependencies]`, or `[build-dependencies]` in any `Cargo.toml`.
  - Updating, upgrading, downgrading, or changing version specifiers or feature flags of any existing dependency.
  - Running `cargo add`, `cargo remove`, `cargo update`, or otherwise modifying `Cargo.lock` to pull new or updated crates.
  - Removing pre-initialized workspace dependencies during stub/early phases (unused-dependency compiler warnings on stub crates are expected until Stage 1 and Stage 2 implementation progresses).
- **If you believe a dependency change is needed:**
  1. Stop and explain to the user why the existing locked dependencies cannot satisfy the requirement.
  2. Propose the exact crate name, version, features, and rationale.
  3. Wait for explicit user approval before editing any `Cargo.toml` or `Cargo.lock`.
- Always use `--locked` when running `cargo check`, `cargo build`, or `cargo test` once implementation starts, to ensure `Cargo.lock` is never modified silently.

## Workspace Architecture & Rules

- `crates/polyglot-core`: Core Fluent parser (`fluent-syntax`), IR, compiler warnings/diagnostics, TOML config (`polyglot.toml`), and target format emitters. Must remain independent of `clap` and `gpui-kit`.
- `crates/polyglot-cli`: Command-line interface using `clap` and `tokio`.
- `crates/polyglot-gui`: Cross-platform desktop GUI using Longbridge `gpui-kit`.
- **Source of Truth**: Project Fluent (`.ftl`) is always the source of truth. Emit explicit compiler warnings whenever a Fluent feature is unsupported or lossily represented in a target format.

## Verification

Before reporting any implementation step complete, run:
- `cargo check --workspace --locked --all-targets`
- `cargo test --workspace --locked`
- `cargo clippy --workspace --locked --all-targets`
