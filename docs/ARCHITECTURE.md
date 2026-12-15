# Polyglot Localization Architecture

Polyglot is a cross-platform localization compiler, CLI, and desktop studio inspired by [`langcodec`](https://github.com/oops-rs/langcodec). Projects can use **ICU MessageFormat v2 (`.mf2`, default)** parsed via `mf2-syntax` / `mf2-model` or **Project Fluent (`.ftl`)** parsed via `fluent-syntax`. Both frontends lower into a shared strongly-typed Intermediate Representation (IR), analyze feature compatibility per target format, emit explicit compiler warnings whenever a source feature cannot be represented losslessly, and compile outputs for Fluent (`.ftl`), Rust, Apple (macOS/iOS), Android, Flutter ARB, CSV/TSV, ICU MessageFormat v1/v2, and GNU gettext (`.po`).

---

## Workspace Layout

```text
polyglot/
├── Cargo.toml                 # Workspace & locked dependency manifest
├── AGENTS.md                  # Dependency lock & verification policy
├── docs/
│   └── ARCHITECTURE.md        # Architecture, implementation plan & feature matrix
└── crates/
    ├── polyglot-core/         # Pure library: config, parser, IR, warnings, emitters
    ├── polyglot-cli/          # clap + tokio CLI (`polyglot`)
    └── polyglot-gui/          # Longbridge gpui-kit desktop editor & live compiler
```

### Design Principles

1. **Strict Separation of Concerns**: `polyglot-core` has zero dependency on `clap` or `gpui-kit`. Both `polyglot-cli` and `polyglot-gui` drive the exact same project loader (`polyglot.toml`), parser, IR, warning engine, and emitters.
2. **In-Memory First Compilation**: Emitters return in-memory `CompiledFile` artifacts (`relative_path` + `content`) alongside `CompilerDiagnostic`s. The CLI writes them to disk (unless `--dry-run`), while the GUI renders them live in the output pane after debounced auto-save.
3. **Explicit Lossiness Diagnostics**: Whenever a target format lacks native support for a Fluent construct (e.g., Terms, Attributes, BiDi isolation marks, parameterized terms, or non-plural selectors), the compiler emits a structured warning (`WarningCode`) identifying the file, line, column, message ID, and target format.
4. **Deterministic Output**: All maps use `IndexMap` preserving source order (or deterministic locale sorting), guaranteeing clean, minimal diffs in version control.

---

## On-Disk Project Layout (`tree(1)`)

A Polyglot localization project stores its source files under `project.source_dir` (supporting both directory-per-locale `locales/<locale>/**/*.{mf2,ftl}` and single-file-per-locale `locales/<locale>.{mf2,ftl}` according to `project.source_format`) and writes compiled target outputs to each target's configured `output` path:

```text
my-app/
├── polyglot.toml                        # Shared CLI & GUI project configuration
├── locales/                             # Source of truth (project.source_dir = "locales")
│   ├── en/                              # Directory-per-locale layout (supports nested .mf2 or .ftl)
│   │   ├── main.mf2
│   │   └── errors.mf2
│   ├── es/
│   │   ├── main.mf2
│   │   └── errors.mf2
│   └── fr.mf2                           # Optional single-file-per-locale layout
└── build/                               # Compiled outputs (per [[targets]] configuration)
    ├── fluent/                          # format = "fluent"
    │   ├── en.ftl
    │   ├── es.ftl
    │   └── fr.ftl
    ├── rust/                            # format = "rust_keys" (single-file or directory)
    │   └── rust_keys.rs
    ├── apple/                           # format = "apple_xcstrings"
    │   └── Localizable.xcstrings
    ├── apple-legacy/                    # format = "apple_strings"
    │   ├── en.lproj/
    │   │   ├── Localizable.strings
    │   │   └── Localizable.stringsdict  # Emitted when plural messages exist
    │   └── es.lproj/
    │       ├── Localizable.strings
    │       └── Localizable.stringsdict
    ├── android/                         # format = "android_xml"
    │   └── res/
    │       ├── values/                  # project.source_locale (e.g. "en")
    │       │   └── strings.xml
    │       ├── values-es/               # Language-only locale
    │       │   └── strings.xml
    │       ├── values-pt-rBR/           # Language + region locale (e.g. "pt-BR")
    │       │   └── strings.xml
    │       └── values-b+zh+Hans+CN/     # BCP-47 script + region locale (e.g. "zh-Hans-CN")
    │           └── strings.xml
    ├── arb/                             # format = "flutter_arb"
    │   ├── app_en.arb
    │   └── app_es.arb
    ├── export/                          # format = "csv" / "tsv"
    │   ├── strings.csv
    │   └── strings.tsv
    ├── icu1/                            # format = "icu_v1"
    │   ├── en.json
    │   └── es.json
    ├── icu2/                            # format = "icu_v2"
    │   ├── en.json
    │   └── es.json
    ├── i18next/                         # format = "i18next"
    │   ├── en/translation.json
    │   └── es/translation.json
    ├── next_intl/                       # format = "next_intl"
    │   ├── en.json
    │   └── es.json
    ├── po/                              # format = "gettext_po"
    │   ├── en.po
    │   └── es.po
    └── xliff/                           # format = "xliff_v2"
        ├── en.xlf
        └── es.xlf
```

---

## Configuration Format (`polyglot.toml`)

Both `polyglot-cli` (`--config <path>`) and `polyglot-gui` load the same `polyglot.toml` manifest. Paths inside `polyglot.toml` are resolved relative to the directory containing `polyglot.toml`.

### Example `polyglot.toml`

```toml
version = 1

[project]
name = "MyApp"
source_format = "icu_v2"     # "icu_v2" (default) | "fluent"
source_locale = "en"
locales = ["en", "es", "pt-BR"]
source_dir = "locales"
include = ["**/*.mf2"]
strict = false

[[targets]]
id = "apple"
format = "apple_xcstrings"
output = "build/apple/Localizable.xcstrings"
include_comments = true

[[targets]]
id = "android"
format = "android_xml"
output = "build/android/res"
plural_style = "icu"          # "icu" (API 24+ MessageFormat) | "plurals_xml"
include_comments = true

[[targets]]
id = "csv"
format = "csv"
output = "build/export/strings.csv"

[[targets]]
id = "icu_v2"
format = "icu_v2"
output = "build/icu2"

[[targets]]
id = "i18next"
format = "i18next"
output = "build/i18next"

[[targets]]
id = "next_intl"
format = "next_intl"
output = "build/next_intl"

[[targets]]
id = "gettext"
format = "gettext_po"
output = "build/po"

[[targets]]
id = "xliff"
format = "xliff_v2"
output = "build/xliff"

[[targets]]
id = "qt_ts_id"
format = "qt_ts_id"
output = "build/qt_id"

[[targets]]
id = "qt_ts_context"
format = "qt_ts_context"
output = "build/qt_context"

[[targets]]
id = "rust"
format = "rust_keys"
output = "build/rust/rust_keys.rs"
```

### Schema Reference

#### Top-Level
| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `version` | `u32` | `1` | Configuration schema version (must be `1`). |

#### `[project]`
| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `name` | `string` | *(required)* | Human-readable project name displayed in CLI/GUI. |
| `source_format` | `enum` | `"icu_v2"` | Source format: `"icu_v2"` (Fluent-style `.mf2` files, default) or `"fluent"` (`.ftl` files). |
| `source_locale` | `string` | *(required)* | Primary BCP-47 locale (e.g. `"en"`). Used as Apple `sourceLanguage`, Android `values/`, gettext `msgid`, and XLIFF `srcLang`. |
| `locales` | `string[]` | `[source_locale]` | Ordered list of BCP-47 locales to discover and compile. `source_locale` is prepended automatically if omitted. |
| `source_dir` | `path` | `"locales"` | Root directory containing `.mf2` or `.ftl` source files (`<locale>/*` or `<locale>.<ext>`). |
| `include` | `string[]` | `["**/*.mf2"]` / `["**/*.ftl"]` | Glob patterns matched relative to each locale directory (defaults from `source_format` if omitted). |
| `strict` | `bool` | `false` | When `true`, compiler warnings cause `build` and `check` to fail with a non-zero exit code. |

#### `[[targets]]`
| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `id` | `string` | *(required)* | Unique target identifier (used with `--target <id>` and GUI target tabs). |
| `format` | `enum` | *(required)* | Target format: `fluent`, `rust_keys`, `apple_xcstrings`, `apple_strings`, `android_xml`, `flutter_arb`, `csv`, `tsv`, `icu_v1`, `icu_v2`, `i18next`, `next_intl`, `gettext_po`, `xliff_v2`, `qt_ts_id`, or `qt_ts_context`. |
| `output` | `path` | *(required)* | Output path. For single-file formats (`apple_xcstrings`, `csv`, `tsv`, `rust_keys`), a path with a file extension writes directly to that file; otherwise it is treated as an output directory. |
| `plural_style` | `enum` | `"icu"` | `android_xml` only: `"icu"` embeds ICU `MessageFormat` in `<string>`; `"plurals_xml"` emits `<plurals><item>` tags. |
| `include_comments` | `bool` | `true` | Emit Fluent `#` comments into target comments/metadata where supported (or warn if unsupported). |

---

## Compiler Pipeline

```mermaid
flowchart LR
    SRC["Source (.mf2 / .ftl) Files"] --> Parser["SourceParser (IcuMf2 / Fluent) & Error Recovery"]
    TOML["polyglot.toml"] --> Config["Config & Locale Discovery"]
    Parser --> IR["Polyglot IR (Catalog / MessageEntry / TermEntry)"]
    Config --> IR
    IR --> Resolver["Reference & Term Resolver"]
    Resolver --> Diagnostics["Compiler Warnings & Error Diagnostics"]
    Resolver --> Emitters["Target Format Emitters"]
    Emitters --> FluentRust["Fluent (.ftl) / Rust Keys (.rs)"]
    Emitters --> Apple["Apple (.xcstrings / .strings + .stringsdict)"]
    Emitters --> Android["Android (strings.xml: ICU / <plurals>)"]
    Emitters --> Tabular["CSV / TSV"]
    Emitters --> ICU["ICU MessageFormat v1 & v2"]
    Emitters --> Gettext["GNU gettext (.po)"]
```

---

## Fluent Feature Compatibility Matrix

This table summarizes every major Project Fluent feature and how it maps to each supported output target, including when Polyglot emits compiler warnings.

| Fluent Feature | Example | Fluent / Rust (`fluent` / `rust_keys`) | Apple (`.xcstrings` / `.stringsdict`) | Android (`strings.xml` ICU / `<plurals>`) | CSV / TSV | ICU MessageFormat v1 | ICU MessageFormat v2 | GNU gettext (`.po`) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Simple Messages** | `hello = Hello!` | **Full** | **Full** | **Full** | **Full** | **Full** | **Full** | **Full** |
| **Variables** | `{ $name }` | **Full** | **Full** (`%@` / `%1$@` in `.strings`, `{ $name }` normalized to Apple format specifiers) | **Full** (`%1$s` or `{name}` in ICU mode) | **Full** (preserved as `{ $name }` or `{name}`) | **Full** (`{name}`) | **Full** (`{$name}`) | **Full** (`{name}` / `%(name)s` preserved) |
| **Plural Selectors (CLDR)** | `{ $n -> [one] ... *[other] ... }` | **Full** | **Full** (`variations.plural` / `.stringsdict`) | **Full** (ICU `{n, plural, ...}` or `<plurals>`) | **Lossy (Warn)**: flattened into `key[one]` / `key[other]` rows | **Full** (`{n, plural, ...}`) | **Full** (`.input {$n :number} .match $n`) | **Lossy (Warn)** if >2 forms or custom keys; maps to `msgid_plural` + `msgstr[N]` |
| **Exact Numeric Variants** | `[0] None` / `[1] One` | **Full** | **Lossy (Warn)**: `.xcstrings` / `.stringsdict` only support CLDR keywords (`zero`, `one`, `two`, `few`, `many`, `other`) | **Full** in ICU mode (`=0`); **Lossy (Warn)** in `<plurals>` mode (dropped) | **Lossy (Warn)**: flattened as `key[0]` row | **Full** (`=0`) | **Full** (`0 {{...}}`) | **Unsupported (Warn)**: dropped outside `msgstr[N]` |
| **String / Enum Selectors** | `{ $gender -> [female] ... *[other] ... }` | **Full** | **Unsupported (Warn)**: falls back to `*` default variant | **Full** in ICU mode (`{gender, select, ...}`); **Unsupported (Warn)** in `<plurals>` mode | **Lossy (Warn)**: flattened as `key[female]` rows | **Full** (`{gender, select, ...}`) | **Full** (`.match $gender`) | **Unsupported (Warn)**: falls back to `*` default variant |
| **Nested / Multi Selectors** | Select inside select | **Full** | **Unsupported (Warn)**: flattened to default branch | **Full** in ICU mode; **Unsupported (Warn)** in `<plurals>` mode | **Lossy (Warn)**: flattened to default branch | **Full** (nested `{..., select/plural, ...}`) | **Full** (multi-key `.match $a $b`) | **Unsupported (Warn)**: falls back to default branch |
| **Message Attributes** | `.tooltip = Save` | **Full** (`.ftl` native; `KEY_TOOLTIP` in `rust_keys`) | **Lossy (Warn)**: flattened to `key.tooltip` | **Lossy (Warn)**: flattened to `key_tooltip` | **Lossy (Warn)**: flattened to `key.tooltip` | **Lossy (Warn)**: flattened to `key.tooltip` | **Lossy (Warn)**: flattened to `key.tooltip` | **Lossy (Warn)**: mapped via `msgctxt "key.tooltip"` |
| **Terms** | `-brand = Polyglot` | **Full** in `.ftl`; omitted from `rust_keys` | **Lossy (Warn)**: statically inlined; standalone term omitted | **Lossy (Warn)**: statically inlined; standalone term omitted | **Lossy (Warn)**: statically inlined; standalone term omitted | **Lossy (Warn)**: statically inlined; standalone term omitted | **Lossy (Warn)**: statically inlined; standalone term omitted | **Lossy (Warn)**: statically inlined; standalone term omitted |
| **Parameterized Terms** | `{ -brand(case: "gen") }` | **Full** in `.ftl` | **Lossy (Warn)**: falls back to term's default value (arguments ignored) | **Lossy (Warn)**: falls back to term's default value | **Lossy (Warn)**: falls back to term's default value | **Lossy (Warn)**: falls back to term's default value | **Lossy (Warn)**: falls back to term's default value | **Lossy (Warn)**: falls back to term's default value |
| **Message References** | `{ other-msg }` | **Full** in `.ftl` | **Lossy (Warn)**: statically inlined where resolvable | **Lossy (Warn)**: statically inlined where resolvable | **Lossy (Warn)**: statically inlined where resolvable | **Lossy (Warn)**: statically inlined where resolvable | **Lossy (Warn)**: statically inlined where resolvable | **Lossy (Warn)**: statically inlined where resolvable |
| **Built-in Functions** | `NUMBER($n)` / `DATETIME($d)` | **Full** | **Lossy (Warn)**: custom Fluent options stripped, mapped to numeric/string placeholder | **Lossy (Warn)**: mapped to `{n, number}` / `{d, date}` in ICU or `%s` | **Lossy (Warn)**: preserved/flattened with warning if options present | **Lossy (Warn)**: `NUMBER`/`DATETIME` options partially mapped | **Lossy (Warn)**: mapped to `:number` / `:datetime` with warning for unmapped options | **Unsupported (Warn)**: mapped to `{var}` placeholder |
| **BiDi Isolation Marks** | Automatic `\u{2068}` / `\u{2069}` around placeables | **Full** (native in Fluent runtime) | **Unsupported (Warn)**: not emitted into target strings | **Unsupported (Warn)**: not emitted into target strings | **Unsupported (Warn)**: not emitted | **Unsupported (Warn)**: not emitted | **Partial**: `:bidi` / isolation differs; **Warn** on explicit FSI/PDI chars | **Unsupported (Warn)**: not emitted |
| **Comments** | `#`, `##`, `###` | **Full** | **Partial**: entry `#` comments emitted to `comment` | **Partial**: XML `<!-- ... -->` comments | **Partial**: `comment` column | **Unsupported (Warn)** in plain JSON map | **Unsupported (Warn)** in plain JSON map | **Full**: translator/extracted comments `#.` |
| **Multiline & Syntax Junk** | Indented blocks / `Entry::Junk` | **Full**; `Junk` emits error diagnostic | Multiline preserved; `Junk` skipped with error | Multiline escaped (`\n`); `Junk` skipped with error | Multiline preserved; `Junk` skipped with error | Multiline preserved; `Junk` skipped with error | Multiline preserved; `Junk` skipped with error | Multiline wrapped; `Junk` skipped with error |

---

## Implementation Plan

### Stage 1: Core Library (`polyglot-core`) & CLI (`polyglot-cli`)
1. **Configuration (`polyglot.toml`)**: Parse project name, source locale, target locales, Fluent source directory/globs, strictness, and per-target output settings.
2. **Parser & IR**: Parse `.ftl` files via `fluent-syntax`, capture spans for diagnostics, validate bundles via `fluent-bundle`, and build `ProjectCatalog`.
3. **Resolver & Diagnostics**: Inline static `-term` and message references with cycle detection; generate structured `CompilerDiagnostic` warnings for every lossy/unsupported feature.
4. **Target Emitters**: Implement emitters for `fluent`, `rust_keys`, `apple_xcstrings`, `apple_strings` (`.strings` + `.stringsdict`), `android_xml` (ICU & `<plurals>`), `csv`, `tsv`, `icu_v1`, `icu_v2`, `i18next`, `next_intl`, `gettext_po`, and `xliff_v2`.
5. **CLI (`polyglot`)**: Implement `init`, `build`, `check`, `watch`, and `inspect` subcommands using `clap` and `tokio`.
6. **Tests**: Unit tests for parser/IR/warnings, `insta` snapshot tests for all output formats, and `assert_cmd` integration tests for CLI workflows.

### Stage 2: Desktop GUI (`polyglot-gui` with Longbridge `gpui-kit`)
1. **Workspace Shell**: Resizable 3-pane layout (`h_resizable` / `v_resizable`):
   - **Toolbar**: Open project folder, active project badge, manual compile button, and status indicator icon (`UpToDate`, `Dirty`, `Compiling`, `Warnings`, `Error`).
   - **Left Pane**: Project & locale tree listing `polyglot.toml` and `.ftl` source files.
   - **Center Pane**: Fluent source editor with auto-save on edit and debounced automatic compilation (`tokio`).
   - **Right Pane**: Target/locale selector + live compiled output preview and diagnostics/warnings list.
2. **Verification**: Manual verification on macOS first, followed by automated GPUI tests (`#[gpui::test]`) in a subsequent phase.
