//! Source-only ZIP archive export and import for Polyglot projects and workspaces.
//!
//! Exports only Polyglot configuration files (`polyglot.toml`), source message catalogs
//! (`.mf2` / `.ftl`), localized plain-text documents (`.md`, `.txt`, etc.) and materialized
//! glossaries (`glossaries/*.json`). Compiled target output directories and files are never
//! included.

use crate::compiler::{discover_plain_text_files, discover_source_files};
use crate::config::{PolyglotConfig, PolyglotManifest, resolve_config_path};
use crate::error::PolyglotError;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Live progress event reported during archive export or import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveProgress {
    /// Number of entries processed so far.
    pub current: usize,
    /// Total number of entries to process.
    pub total: usize,
    /// POSIX-normalized archive path of the entry currently being processed, if any.
    pub current_path: Option<String>,
}

/// Summary returned by [`export_archive`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveExportReport {
    /// Final path of the written `.zip` archive.
    pub output_path: PathBuf,
    /// Total number of files written into the archive.
    pub files_exported: usize,
    /// Total size of the written `.zip` file in bytes.
    pub bytes_written: u64,
    /// Number of Polyglot projects included (1 for a single project, N for a workspace).
    pub projects_included: usize,
}

/// Summary returned by [`import_archive_from_path`] and [`import_archive_from_bytes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveImportReport {
    /// Destination directory where the archive was extracted.
    pub dest_dir: PathBuf,
    /// Total number of archive entries extracted.
    pub files_extracted: usize,
    /// Path to the validated root `polyglot.toml` inside `dest_dir`.
    pub manifest_path: PathBuf,
    /// Whether the imported manifest is a multi-project workspace (`true`) or single project (`false`).
    pub is_workspace: bool,
}

fn io_err(path: &Path, source: std::io::Error) -> PolyglotError {
    PolyglotError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn archive_err(msg: impl Into<String>) -> PolyglotError {
    PolyglotError::Archive(msg.into())
}

fn normalize_archive_rel_path(rel: &Path) -> Result<String, PolyglotError> {
    let mut segments = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => segments.push(seg.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return Err(archive_err(format!("non-relative path: {}", rel.display()))),
        }
    }
    if segments.is_empty() {
        return Err(archive_err("archive entry path cannot be empty"));
    }
    Ok(segments.join("/"))
}

fn canonical_or_absolute(path: &Path) -> PathBuf {
    fs::canonicalize(path)
        .unwrap_or_else(|_| std::path::absolute(path).unwrap_or(path.to_path_buf()))
}

fn strip_under<'a>(path: &'a Path, root: &Path) -> Result<&'a Path, PolyglotError> {
    path.strip_prefix(root)
        .map_err(|_| archive_err(format!("{} is outside {}", path.display(), root.display())))
}

fn target_output_roots(project_root: &Path, config: &PolyglotConfig) -> Vec<PathBuf> {
    config
        .targets
        .iter()
        .map(|target| {
            let out = if target.output.is_absolute() {
                target.output.clone()
            } else {
                project_root.join(&target.output)
            };
            canonical_or_absolute(&out)
        })
        .collect()
}

fn is_under_any_output(path: &Path, output_roots: &[PathBuf]) -> bool {
    if output_roots.is_empty() {
        return false;
    }
    let canon = canonical_or_absolute(path);
    output_roots.iter().any(|out| canon.starts_with(out))
}

fn collect_glossaries(
    base_root: &Path,
    glossaries_dir: &Path,
    prefix: &Path,
    entries: &mut BTreeMap<String, PathBuf>,
) -> Result<(), PolyglotError> {
    let resolved = if glossaries_dir.is_absolute() {
        glossaries_dir.to_path_buf()
    } else {
        base_root.join(glossaries_dir)
    };
    if !resolved.is_dir() {
        return Ok(());
    }
    for entry in WalkDir::new(&resolved).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let rel = strip_under(path, base_root)?;
        entries.insert(
            normalize_archive_rel_path(&prefix.join(rel))?,
            path.to_path_buf(),
        );
    }
    Ok(())
}

fn collect_project_entries(
    project_root: &Path,
    config_path: &Path,
    config: &PolyglotConfig,
    prefix: &Path,
    entries: &mut BTreeMap<String, PathBuf>,
) -> Result<(), PolyglotError> {
    let outputs = target_output_roots(project_root, config);
    let cfg_name = config_path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("polyglot.toml"));
    entries.insert(
        normalize_archive_rel_path(&prefix.join(cfg_name))?,
        config_path.to_path_buf(),
    );

    let msg_files = discover_source_files(project_root, config)?;
    let doc_files = discover_plain_text_files(project_root, config)?;
    for path in msg_files
        .into_values()
        .chain(doc_files.into_values())
        .flatten()
    {
        if is_under_any_output(&path, &outputs) {
            continue;
        }
        let rel = strip_under(&path, project_root)?;
        entries.insert(normalize_archive_rel_path(&prefix.join(rel))?, path);
    }

    let glossaries_dir = config.project.effective_glossaries_dir();
    collect_glossaries(project_root, &glossaries_dir, prefix, entries)
}

/// Collects deterministic `(archive_path, disk_path)` pairs for a Polyglot project or workspace
/// manifest, strictly excluding compiled target output files.
pub fn collect_archive_entries(
    config_path: &Path,
) -> Result<(Vec<(String, PathBuf)>, usize), PolyglotError> {
    let manifest = PolyglotManifest::load(config_path)?;
    let mut entries: BTreeMap<String, PathBuf> = BTreeMap::new();

    match manifest {
        PolyglotManifest::Project(_) => {
            let (project_root, resolved_cfg) = resolve_config_path(config_path);
            let config = PolyglotConfig::load(&resolved_cfg)?;
            collect_project_entries(
                &project_root,
                &resolved_cfg,
                &config,
                Path::new(""),
                &mut entries,
            )?;
            Ok((entries.into_iter().collect(), 1))
        }
        PolyglotManifest::Workspace(ws) => {
            let ws_cfg_name = ws
                .config_path
                .file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("polyglot.toml"));
            entries.insert(
                normalize_archive_rel_path(Path::new(ws_cfg_name))?,
                ws.config_path.clone(),
            );
            let ws_glossaries = ws.config.workspace.effective_glossaries_dir();
            collect_glossaries(&ws.root_dir, &ws_glossaries, Path::new(""), &mut entries)?;

            for member_cfg_path in &ws.member_configs {
                let (member_root, resolved_member_cfg) = resolve_config_path(member_cfg_path);
                let rel_member = strip_under(&member_root, &ws.root_dir)?;
                let member_cfg = PolyglotConfig::load(&resolved_member_cfg)?;
                collect_project_entries(
                    &member_root,
                    &resolved_member_cfg,
                    &member_cfg,
                    rel_member,
                    &mut entries,
                )?;
            }
            Ok((entries.into_iter().collect(), ws.member_configs.len()))
        }
    }
}

/// Exports a Polyglot project or workspace (manifests, source messages, source documents and
/// glossaries — never compiled target outputs) into a `.zip` archive at `output_zip`.
pub fn export_archive(
    config_path: &Path,
    output_zip: &Path,
    mut on_progress: impl FnMut(ArchiveProgress),
) -> Result<ArchiveExportReport, PolyglotError> {
    let (entries, projects_included) = collect_archive_entries(config_path)?;
    let total = entries.len();
    on_progress(ArchiveProgress {
        current: 0,
        total,
        current_path: None,
    });

    if let Some(parent) = output_zip.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| io_err(parent, e))?;
    }

    let file_name = output_zip
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive.zip".to_string());
    let staging_zip = output_zip
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{file_name}.tmp.{}", std::process::id()));

    if let Err(err) = write_zip_entries(&staging_zip, &entries, &mut on_progress) {
        let _ = fs::remove_file(&staging_zip);
        return Err(err);
    }

    if output_zip.exists() {
        fs::remove_file(output_zip).map_err(|e| io_err(output_zip, e))?;
    }
    fs::rename(&staging_zip, output_zip).map_err(|e| io_err(output_zip, e))?;
    let bytes_written = fs::metadata(output_zip)
        .map_err(|e| io_err(output_zip, e))?
        .len();

    Ok(ArchiveExportReport {
        output_path: output_zip.to_path_buf(),
        files_exported: total,
        bytes_written,
        projects_included,
    })
}

fn write_zip_entries(
    staging_zip: &Path,
    entries: &[(String, PathBuf)],
    on_progress: &mut impl FnMut(ArchiveProgress),
) -> Result<(), PolyglotError> {
    let file = fs::File::create(staging_zip).map_err(|e| io_err(staging_zip, e))?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let total = entries.len();

    for (idx, (archive_path, disk_path)) in entries.iter().enumerate() {
        zip.start_file(archive_path, options)
            .map_err(|e| archive_err(format!("failed to start zip entry {archive_path}: {e}")))?;
        let mut src = fs::File::open(disk_path).map_err(|e| io_err(disk_path, e))?;
        std::io::copy(&mut src, &mut zip).map_err(|e| io_err(disk_path, e))?;
        on_progress(ArchiveProgress {
            current: idx + 1,
            total,
            current_path: Some(archive_path.clone()),
        });
    }

    let mut inner = zip
        .finish()
        .map_err(|e| archive_err(format!("failed to finalize zip archive: {e}")))?;
    inner.flush().map_err(|e| io_err(staging_zip, e))
}

/// Imports and validates a Polyglot `.zip` archive from `archive_path` into `dest_dir`.
///
/// Refuses to overwrite a non-empty `dest_dir` unless `overwrite` is `true`.
pub fn import_archive_from_path(
    archive_path: &Path,
    dest_dir: &Path,
    overwrite: bool,
    on_progress: impl FnMut(ArchiveProgress),
) -> Result<ArchiveImportReport, PolyglotError> {
    let file = fs::File::open(archive_path).map_err(|e| io_err(archive_path, e))?;
    import_archive_from_reader(file, dest_dir, overwrite, on_progress)
}

/// Imports and validates a Polyglot `.zip` archive from in-memory `bytes` into `dest_dir`.
///
/// Refuses to overwrite a non-empty `dest_dir` unless `overwrite` is `true`.
pub fn import_archive_from_bytes(
    bytes: &[u8],
    dest_dir: &Path,
    overwrite: bool,
    on_progress: impl FnMut(ArchiveProgress),
) -> Result<ArchiveImportReport, PolyglotError> {
    import_archive_from_reader(Cursor::new(bytes), dest_dir, overwrite, on_progress)
}

fn dir_is_non_empty(path: &Path) -> Result<bool, PolyglotError> {
    if !path.exists() {
        return Ok(false);
    }
    if !path.is_dir() {
        return Ok(true);
    }
    Ok(fs::read_dir(path)
        .map_err(|e| io_err(path, e))?
        .next()
        .is_some())
}

fn import_archive_from_reader<R: Read + Seek>(
    reader: R,
    dest_dir: &Path,
    overwrite: bool,
    mut on_progress: impl FnMut(ArchiveProgress),
) -> Result<ArchiveImportReport, PolyglotError> {
    if !overwrite && dir_is_non_empty(dest_dir)? {
        return Err(archive_err(format!(
            "destination directory {} is not empty (pass overwrite/force to replace it)",
            dest_dir.display()
        )));
    }

    let abs_dest = std::path::absolute(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    let parent = abs_dest
        .parent()
        .ok_or_else(|| archive_err(format!("destination {} has no parent", dest_dir.display())))?;
    fs::create_dir_all(parent).map_err(|e| io_err(parent, e))?;

    let staging_dir = parent.join(format!(".polyglot-archive-staging-{}", std::process::id()));
    if staging_dir.exists() {
        fs::remove_dir_all(&staging_dir).map_err(|e| io_err(&staging_dir, e))?;
    }
    fs::create_dir_all(&staging_dir).map_err(|e| io_err(&staging_dir, e))?;

    let (files_extracted, is_workspace) =
        match extract_and_validate_staging(reader, &staging_dir, &mut on_progress) {
            Ok(res) => res,
            Err(err) => {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(err);
            }
        };

    if dest_dir.exists() {
        if dest_dir.is_dir() {
            fs::remove_dir_all(dest_dir).map_err(|e| io_err(dest_dir, e))?;
        } else {
            fs::remove_file(dest_dir).map_err(|e| io_err(dest_dir, e))?;
        }
    }
    fs::rename(&staging_dir, dest_dir).map_err(|e| io_err(dest_dir, e))?;

    Ok(ArchiveImportReport {
        dest_dir: dest_dir.to_path_buf(),
        files_extracted,
        manifest_path: dest_dir.join("polyglot.toml"),
        is_workspace,
    })
}

fn extract_and_validate_staging<R: Read + Seek>(
    reader: R,
    staging_dir: &Path,
    on_progress: &mut impl FnMut(ArchiveProgress),
) -> Result<(usize, bool), PolyglotError> {
    let mut archive =
        ZipArchive::new(reader).map_err(|e| archive_err(format!("invalid zip archive: {e}")))?;
    let total = archive.len();
    on_progress(ArchiveProgress {
        current: 0,
        total,
        current_path: None,
    });

    for idx in 0..total {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| archive_err(format!("failed to read zip entry {idx}: {e}")))?;
        let entry_name = entry
            .name()
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| format!("entry-{idx}"));
        let Some(rel_path) = entry.enclosed_name() else {
            return Err(archive_err(format!(
                "archive contains unsafe path: {entry_name:?}"
            )));
        };
        let out_path = staging_dir.join(rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| io_err(&out_path, e))?;
        } else {
            if let Some(p) = out_path.parent() {
                fs::create_dir_all(p).map_err(|e| io_err(p, e))?;
            }
            let mut out_file = fs::File::create(&out_path).map_err(|e| io_err(&out_path, e))?;
            std::io::copy(&mut entry, &mut out_file).map_err(|e| io_err(&out_path, e))?;
        }
        on_progress(ArchiveProgress {
            current: idx + 1,
            total,
            current_path: Some(entry_name),
        });
    }

    let manifest_path = staging_dir.join("polyglot.toml");
    if !manifest_path.is_file() {
        return Err(archive_err(
            "archive does not contain a root polyglot.toml manifest",
        ));
    }
    let manifest = PolyglotManifest::load(&manifest_path)?;
    Ok((total, matches!(manifest, PolyglotManifest::Workspace(_))))
}
