# Polyglot

Polyglot is a cross-platform localization compiler and desktop studio written in Rust, inspired by [langcodec](https://github.com/oops-rs/langcodec). It compiles **ICU MessageFormat v2** (`.mf2`, default) or **Project Fluent** (`.ftl`) source catalogs configured via `polyglot.toml` into native localization formats, emitting explicit compiler diagnostics whenever a source feature cannot be represented losslessly by a target.

## Desktop App

Built with Longbridge [gpui-kit](https://github.com/longbridge/gpui-component) for **macOS**, **Windows**, and **Linux**, the Polyglot desktop app provides a live localization workspace:

- **Multi-project tabs**: Keep multiple localization projects open side by side in the window toolbar, open existing project folders, or spin up starter MF2 / Fluent sample projects.
- **Live three-pane studio**: Browse project files and locales on the left, edit `.mf2` or `.ftl` sources in a syntax-highlighted editor with automatic debounced saving and live recompilation, and inspect syntax-highlighted compiled output on the right.
- **Diagnostics & native menus**: Review per-target compiler warnings and errors in a toggleable diagnostics panel, toggle output/diagnostics panes via the native `View` menu, and customize appearance (`System` / `Light` / `Dark`) across 10 built-in color palettes (including Tokyo Night).

## Supported Output Targets

- **Rust**: Typed message key modules + normalized catalog
- **Fluent**: `.ftl` files (can be generated from `.mf2` sources)
- **Apple (macOS / iOS)**: String Catalogs (`.xcstrings`) and legacy `.strings` / `.stringsdict`
- **Android**: `strings.xml` (ICU / plurals XML modes)
- **Flutter**: ARB (`.arb`) with placeholder metadata and descriptions
- **ICU**: MessageFormat v1 and v2 JSON
- **Web**: i18next JSON v4 and next-intl JSON
- **Qt**: Qt 6 Linguist `.ts` (ID-based and context-based)
- **Exchange & Tabular**: XLIFF 2.0 (`.xlf`), GNU gettext (`.po`), `.csv`, and `.tsv`

## CLI

```bash
polyglot init          # Scaffold polyglot.toml and starter localization files
polyglot check         # Validate sources and target compatibility without writing files
polyglot build         # Compile configured output targets
polyglot inspect       # Inspect locales, source files, and configured targets
polyglot watch         # Watch sources and rebuild automatically on changes
```

## Development

All Cargo tasks run via [`just`](https://github.com/casey/just) with `--locked` dependencies (see [`AGENTS.md`](AGENTS.md) for workspace rules):

```bash
just verify            # Run check, tests, and clippy
just run-gui           # Launch the desktop app
just run-cli -- --help # Run the CLI
```

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for the compiler pipeline, on-disk layouts, `polyglot.toml` schema, and target compatibility matrix.

## License

Polyglot is licensed under the [GNU Affero General Public License v3.0 or later (AGPL-3.0-or-later)](LICENSE).
