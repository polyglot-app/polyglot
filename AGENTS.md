# AGENTS.md

## Status

**Not Yet Shipped (Pre-Release)**: Polyglot has not shipped yet. Until this `Status` section is updated, configuration schemas (`polyglot.toml`), source/output layouts, and internal IR types may be changed in-place without backwards-compatibility shims or migrations.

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
- All Cargo tasks MUST always be run via the repository `justfile` (`just <task>`), rather than invoking `cargo` directly. Run `just --list` to view available tasks and descriptions.
- All `justfile` Cargo recipes enforce `--locked` so `Cargo.lock` is never modified silently.
- **Third-Party License Inventory (`THIRD_PARTY_LICENSES`)**: Whenever any dependency is added, updated or removed (after explicit user approval), you MUST regenerate `THIRD_PARTY_LICENSES` via `just third-party-licenses` and verify `just deny` passes in the same change so the third-party license inventory stays in sync with `Cargo.lock`.

## Workspace Architecture & Rules

- `crates/polyglot-lib`: Core ICU MessageFormat v2 parser (`mf2-syntax` / `mf2-model`), Fluent `.ftl` importer (`fluent-syntax`), IR, compiler warnings/diagnostics, TOML config (`polyglot.toml`), and target format emitters. Must remain independent of `clap` and `gpui-kit`.
- `crates/polyglot-cli`: Command-line interface using `clap` and `tokio`.
- `crates/polyglot-gui`: Cross-platform desktop GUI using Longbridge `gpui-kit`.
- **Source of Truth**: ICU MessageFormat v2 (`.mf2`) is always the source of truth. Emit explicit compiler warnings whenever an MF2 feature is unsupported or lossily represented in a target format.
- **Fixture Output Directory**: All fixtures under `fixtures/` MUST use `build/` (e.g. `output = "build/android"`) for compiled target outputs so they are ignored by `.gitignore` (`/fixtures/**/build/`). Do NOT use `dist/` or other output directory names in fixture `polyglot.toml` files.
- **Version Source of Truth**: `[workspace.package].version` in the root `Cargo.toml` is the single source of truth for Polyglot's release version across Rust crates, packaging scripts, the website and CI workflows. Do NOT reintroduce separate version manifest files; read the workspace version via `scripts/workspace-version.sh` (or `just version`) or directly from root `Cargo.toml`.
- **Native File Dialogs**: Do NOT customize native file/folder dialog button labels (always leave `PathPromptOptions::prompt` as `None` so the OS uses its standard default button label).
- **GUI Accessibility Identifiers & Localized Tooltips**: Every interactive GUI component (buttons, inputs, textareas, editors, selects, switches, tabs, list items, and clickable cards/rows) MUST have a globally unique `accessibility_id` (using hierarchical dot-separated naming such as `toolbar.open-project`, `sidebar.project.<ix>.add-locale`, or `config.project.strict`) and an accessible label (`accessibility_label` / `aria_label`), plus a sensible tooltip sourced from `crates/polyglot-gui/locales/en/ui.mf2` (never hardcoded English strings) on controls/actions where helpful (omitting distracting tooltips on tree view rows), so screen readers and UI automation tools work reliably.
- **Dialog & Button Keyboard Accessibility**: All interactive buttons and dialog actions MUST be keyboard-focusable and activatable via Return (`enter`) and Space (`space`). Always initialize `gpui-kit` via `polyglot_gui::init_gui_kit(cx)` (which unbinds `gpui-base`'s `Dialog` `"enter" -> Confirm` keybinding so Return triggers the currently focused button's `on_click` handler instead of being swallowed by the dialog), and never capture/consume `enter` or `space` in a dialog or modal overlay in a way that blocks a keyboard-focused button from firing its action.
- **Modal Dialogs & Mouse Event Isolation**: Every full-screen modal overlay/backdrop in `crates/polyglot-gui` MUST include `.absolute().inset_0().size_full().occlude()`, call `cx.stop_propagation()` in `.on_mouse_down(MouseButton::Left, ...)`, `.on_mouse_down(MouseButton::Right, ...)` and `.on_scroll(...)` on the backdrop (and stop left-click/right-click/scroll propagation on the modal card container) so mouse clicks, hover hits and scroll-wheel events never leak or bubble to views behind the modal.
- **Virtualized Lists**: All scrollable lists in `crates/polyglot-gui` MUST use a virtualized list container (such as GPUI's `list` with `ListState` and `.vertical_scrollbar(&list_state)`, or `uniform_list`) for maximum performance. Do NOT eagerly render list items into a plain `v_flex()` with `.overflow_y_scroll()` or `.overflow_y_scrollbar()`.

## Documentation

- **Canonical Location**: `website/docs` (served at `/docs` on the website) is the canonical location for all project documentation.
- **Canonical Automerge Document Structure**: `website/docs/content/docs/technical/document-structure.mdx` (and its localized `.mf2` source files under `website/docs/locales/*/technical-document-structure.mf2`) is the canonical reference for Polyglot's per-locale Automerge document structure. Whenever `crates/polyglot-lib/src/storage/automerge_doc.rs` changes the document schema, you MUST update this documentation in the same change so it stays in sync.
- **Canonical Compiler Diagnostics Reference**: `website/docs/content/docs/technical/diagnostics.mdx` (and its localized `.mf2` source files under `website/docs/locales/*/technical-diagnostics.mf2`) is the canonical reference for Polyglot's compiler errors and warnings. Whenever compiler diagnostics, warning codes or their semantics change in `crates/polyglot-lib/src/diagnostics.rs` or emitters, you MUST update this documentation in the same change so it stays in sync.
- **Canonical CLI Reference**: `website/docs/content/docs/cli/` (and its localized `.mf2` source files under `website/docs/locales/*/cli*.mf2`) is the canonical documentation for `polyglot-cli`. Whenever CLI commands, subcommands, flags, arguments or `--help` output change in `crates/polyglot-cli/src/main.rs` or `crates/polyglot-cli/locales/`, you MUST update this documentation section (including examples, example output and `--help` reference blocks) in the same change so it stays in sync.
- **Polyglot Message Strings**: All documentation copy (page titles, descriptions, navigation labels, headings, prose, lists and table text) MUST be stored in the Polyglot `.mf2` source files under `website/docs/locales/` so it can be localized. Never hardcode user-facing strings directly in `.mdx` files or `meta.json`.
- **Simplified Technical English (STE)**: Write all technical documentation source copy in Simplified Technical English (STE) — short, direct, unambiguous sentences in active voice and present tense, imperative mood for instructions and consistent terminology.
- **Website Acronyms (`<abbr>`)**: On the website (`website/` and `website/docs/`), always wrap acronyms in `<abbr title="...">` elements with the full expansion of the acronym (for example, `<abbr title="Command-Line Interface">CLI</abbr>`). For navigation menu links that display an acronym, put the expansion in the link's `title` attribute instead of nesting an `<abbr>` element.

## Prose

- **No trailing (Oxford) comma**: Do not place a comma before "and", "or" or the final item in a list (for example, write "macOS, Linux and Windows", not "macOS, Linux, and Windows").
- **Avoid over-using commas**: Prefer direct, concise phrasing and split long multi-clause sentences instead of stringing clauses together with commas.

## Task Execution & Verification

- **MANDATORY**: All Cargo tasks (checking, building, testing, linting, formatting and running CLI/GUI binaries) **MUST** be executed via `justfile` recipes (`just <recipe>`). Do not run raw `cargo` commands directly.
- **Test Organization**: Keep tests in each crate's `tests/` directory rather than interspersed in `src/`.
- **Code Coverage**: Line coverage MUST remain at or above `95%` for `polyglot-lib` (`just coverage-core-check`), at or above `95%` for `polyglot-cli` (`just coverage-cli-check`) and at or above `75%` for `polyglot-gui` (`just coverage-gui-check`). Only run these coverage checks when the corresponding crate's Rust source code changes (`crates/polyglot-lib`, `crates/polyglot-cli/src` or `crates/polyglot-gui/src`).
- Before reporting any implementation step that modifies Rust code complete, run:
  - `just verify` (runs `just check`, `just test` and `just clippy`)
  - Or individually: `just check`, `just test`, `just clippy`
  - Coverage checks when the corresponding crate's Rust source changes: `just coverage-core-check` (for `polyglot-lib` changes), `just coverage-cli-check` (for `polyglot-cli` source changes) and `just coverage-gui-check` (for `polyglot-gui` source changes)
- Skip Rust verification and coverage checks for changes that do not modify Rust code (such as website, documentation, configuration or script updates).
