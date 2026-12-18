# Polyglot

Polyglot is a cross-platform localization studio and CLI inspired by [langcodec](https://github.com/oops-rs/langcodec). Keep your translations in **ICU MessageFormat v2** (`.mf2`, default) or **Project Fluent** (`.ftl`), then compile them into native formats for Apple, Android, web, desktop, and backend apps—with clear compiler warnings whenever a feature cannot convert cleanly.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/studio-overview-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/studio-overview-light.png" />
  <img alt="Polyglot desktop app showing the workspace project tree, syntax-highlighted .mf2 editor, live diagnostics panel, and AI translation sidebar." src="docs/screenshots/studio-overview-dark.png" />
</picture>

## Features

- **Project status overview**: See message counts, overall translation coverage, and per-locale progress bars as soon as you open a project. Value hashing surfaces untranslated copies right next to missing, duplicate, and extraneous keys, with click-to-jump directly to the definition line.
- **Live editor & diagnostics**: Edit `.mf2` or `.ftl` files with syntax highlighting, multi-project tabs, and live recompilation as you type. Whenever a plural rule, term, or formatting option cannot map cleanly to one of your targets, the diagnostics panel points straight to the line.
- **Workspaces & visual config**: Group multiple apps under a single workspace `polyglot.toml` to open and compile them together. Manage source formats, BCP 47 locales, and output targets in the visual config editor or directly from the sidebar tree.
- **Built-in AI assistant**: Connect Anthropic, OpenAI, Gemini, OpenRouter, or a local Ollama server to draft missing translations or review wording while Polyglot keeps your files in sync. API keys stay in your operating system keyring and are never written to disk.
- **Native desktop & themes**: Fast native app for **macOS**, **Windows**, and **Linux** built with [gpui-kit](https://github.com/longbridge/gpui-kit), featuring native menus, keyboard shortcuts, and system/light/dark appearance across 11 built-in color palettes (Polyglot, Tokyo Night, Catppuccin, Nord, Everforest, and more).
- **Same engine in the CLI**: Validate translations on pull requests with `--strict`, inspect catalogs, watch folders during local development, or run builds in CI using the exact same compiler library.

## Supported Output Formats

One source catalog compiles to 29 native output formats:

- **Apple (macOS / iOS)**: String Catalogs (`.xcstrings`), `.strings` / `.stringsdict`, Xcode Localization Catalogs (`.xcloc`), and Property Lists (XML `.plist`)
- **Android & Kotlin Multiplatform**: Android `strings.xml` (ICU `MessageFormat` or `<plurals>` XML) and Compose Resources (`values/strings.xml`)
- **Windows & .NET**: Windows RESJSON (`.resjson`), Native Win32 RC (`.rc` + `resource.h`), WiX Localization (`.wxl`), and WPF XAML ResourceDictionary (`.xaml`)
- **Web**: i18next JSON v4 (`.json`), next-intl JSON (`.json`), and Vue I18n (`.json` & `.yaml`)
- **Flutter**: ARB (`.arb`) with placeholder metadata and descriptions
- **Qt**: Qt 6 Linguist `.ts` — both ID-based (`qt_ts_id`) and context-based (`qt_ts_context`)
- **Go**: `go-i18n` v2 (`.json` & `.toml`)
- **Rust**: Typed message key modules (`.rs`)
- **ICU & Fluent**: ICU MessageFormat v2, ICU MessageFormat v1, and Project Fluent (`.ftl`)
- **Mozilla**: Legacy Mozilla DTD (`.dtd`)
- **Exchange & Tabular**: XLIFF 1.2 & 2.0 (`.xlf`), GNU gettext (`.po`), CSV (`.csv`), and TSV (`.tsv`)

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

## Contributing

External contributions to Polyglot Community Edition are welcome. Before a pull request can be merged, contributors must sign our [Contributor License Agreement](CLA.md) via the automated CLA check on the pull request.

## License

Polyglot is available under a dual-licensing model:

- **Polyglot Community Edition** (this repository) is licensed under the [GNU Affero General Public License v3.0 or later (AGPL-3.0-or-later)](LICENSE).
- **Polyglot Pro** is licensed under the [Polyglot Pro Commercial License](LICENSE-PRO).
