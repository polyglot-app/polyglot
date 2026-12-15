use polyglot_core::{TargetFormat, compile_project};
use std::path::{Path, PathBuf};

fn main() {
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"));
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR must be set"));
    let config_path = manifest_dir.join("polyglot.toml");

    println!("cargo:rerun-if-changed={}", config_path.display());
    emit_rerun_for_dir(&manifest_dir.join("locales"));

    let (_, _, report) = compile_project(&config_path, None)
        .unwrap_or_else(|err| panic!("failed to compile {}: {err}", config_path.display()));
    if report.error_count() > 0 {
        for diag in report.all_diagnostics() {
            println!("cargo:warning={diag}");
        }
        panic!(
            "polyglot-cli i18n catalog compiled with {} error(s)",
            report.error_count()
        );
    }

    let i18n_out = out_dir.join("i18n");
    for target in &report.targets {
        match target.format {
            TargetFormat::Fluent => {
                let fluent_dir = i18n_out.join("fluent");
                for file in &target.files {
                    let dest = fluent_dir.join(&file.relative_path);
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent).expect("create OUT_DIR fluent dir");
                    }
                    std::fs::write(&dest, &file.content)
                        .unwrap_or_else(|err| panic!("failed to write {}: {err}", dest.display()));
                }
            }
            TargetFormat::RustKeys => {
                if let Some(file) = target.files.first() {
                    let raw_dest = i18n_out.join("keys.rs");
                    let items_dest = i18n_out.join("keys_items.rs");
                    if let Some(parent) = raw_dest.parent() {
                        std::fs::create_dir_all(parent).expect("create OUT_DIR i18n dir");
                    }
                    std::fs::write(&raw_dest, &file.content).unwrap_or_else(|err| {
                        panic!("failed to write {}: {err}", raw_dest.display())
                    });
                    // Strip inner `#![allow(dead_code)]` so `include!()` can be used inside `pub mod keys { ... }`.
                    let items = file.content.replacen("#![allow(dead_code)]\n", "", 1);
                    std::fs::write(&items_dest, items).unwrap_or_else(|err| {
                        panic!("failed to write {}: {err}", items_dest.display())
                    });
                }
            }
            _ => {}
        }
    }
}

fn emit_rerun_for_dir(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            emit_rerun_for_dir(&path);
        } else {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}
