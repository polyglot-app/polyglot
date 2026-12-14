# Polyglot Localization

We are building a Rust localization tool inspired by [langcodec](https://github.com/oops-rs/langcodec) that will feature both a CLI and GUI built with GPUI-KIT.

The source of truth for localizations will be fluent files and we will use [fluent-syntax](https://docs.rs/fluent-syntax/latest/fluent_syntax/) to parse those files and convert to other supported formats.

If we need async, use tokio. For CLI argument parsing using clap.

* Fluent is the source of truth and can be used in Rust localizations
* Generate localizations for MacOS and iOS from the fluent
* Generate localizations for Android using the latest modern format
* Generate CSV, TSV and ICU MessageFormat v1 and v2
* Generate gettext .po files

## Document and langcodec

Create an ARCHITECTURE.md file that describes the architecture, plan for implementation and presents a table of the features available in Fluent that may not exist in the other formats.

When the compiler converts print warnings when we encounter fluent features not supported by the target type.

## Parser and Conversion

The first stage should build the parser and conversion libraries and CLI, we should write extensive tests to verify the output.

## GPUI KIT GUI

Use the Longbridge GPUI kit components to create a desktop app for Linux, Windows and MacOS that let's us edit the fluent files and build all the target conversions. Different projects will need different conversions so we should support a configuration format read by the CLI and GUI, let's write it in TOML.

The GUI will be tested on MacOS, initially we will do testing and then we will implement automated GUI testing in a follow up.

We should show a tree view of projects on the left hand side listing localizations, the central area can be the editor for fluent source files and the right hand side can show output. Source files should be saved automatically on edit and compilation will happen automatiically on edit after a short debounce.

A toolbar icon can indicate state, eg: dirty or up to date.
