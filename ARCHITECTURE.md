# Polyglot Localization Architecture

Polyglot is a cross-platform localization compiler, CLI, and desktop studio inspired by [`langcodec`](https://github.com/oops-rs/langcodec). **Project Fluent (`.ftl`)** is the single source of truth for all translations; Polyglot parses `.ftl` files via `fluent-syntax`, lowers them into a strongly-typed Intermediate Representation (IR), analyzes feature compatibility per target format, emits explicit compiler warnings whenever a Fluent feature cannot be represented losslessly, and compiles outputs for Rust, Apple (macOS/iOS), Android, CSV/TSV, ICU MessageFormat v1/v2, and GNU gettext (`.po`).

---

## Workspace Layout

```text
polyglot/
├── Cargo.toml                 # Workspace & locked dependency manifest
├── AGENTS.md                  # Dependency lock & verification policy
├── ARCHITECTURE.md            # Architecture, implementation plan & feature matrix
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

## Compiler Pipeline

```mermaid
flowchart LR
    FTL["Fluent (.ftl) Sources"] --> Parser["fluent-syntax Parser & Error Recovery"]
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
4. **Target Emitters**: Implement emitters for `fluent`, `rust_keys`, `apple_xcstrings`, `apple_strings` (`.strings` + `.stringsdict`), `android_xml` (ICU & `<plurals>`), `csv`, `tsv`, `icu_v1`, `icu_v2`, and `gettext_po`.
5. **CLI (`polyglot`)**: Implement `init`, `build`, `check`, `watch`, and `inspect` subcommands using `clap` and `tokio`.
6. **Tests**: Unit tests for parser/IR/warnings, `insta` snapshot tests for all output formats, and `assert_cmd` integration tests for CLI workflows.

### Stage 2: Desktop GUI (`polyglot-gui` with Longbridge `gpui-kit`)
1. **Workspace Shell**: Resizable 3-pane layout (`h_resizable` / `v_resizable`):
   - **Toolbar**: Open project folder, active project badge, manual compile button, and status indicator icon (`UpToDate`, `Dirty`, `Compiling`, `Warnings`, `Error`).
   - **Left Pane**: Project & locale tree listing `polyglot.toml` and `.ftl` source files.
   - **Center Pane**: Fluent source editor with auto-save on edit and debounced automatic compilation (`tokio`).
   - **Right Pane**: Target/locale selector + live compiled output preview and diagnostics/warnings list.
2. **Verification**: Manual verification on macOS first, followed by automated GPUI tests (`#[gpui::test]`) in a subsequent phase.
