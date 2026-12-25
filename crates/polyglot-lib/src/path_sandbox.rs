//! Strict filesystem path containment for project-scoped operations.
//!
//! [`PathSandbox`] guarantees that every resolved read or write target stays strictly inside a
//! canonicalized project root directory, rejecting path traversal (`..`), absolute paths,
//! Windows drive/UNC prefixes, NUL bytes, dangling symlinks and symlinks resolving outside the
//! project root.

use crate::config::PolyglotConfig;
use crate::error::PolyglotError;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use unic_langid::LanguageIdentifier;

/// Access mode controlling how symlinks are handled by [`PathSandbox::ensure_within_root`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxMode {
    /// Read access: rejects dangling symlinks and any symlink resolving outside the project root.
    Read,
    /// Write access: rejects all symlinks along the path (including dangling symlinks and
    /// existing symlink targets) so writes never follow a link outside the project root.
    Write,
}

/// Filesystem sandbox pinned to a single canonicalized project root directory.
#[derive(Debug, Clone)]
pub struct PathSandbox {
    root_dir: PathBuf,
    canonical_root: PathBuf,
}

impl PathSandbox {
    /// Creates a new sandbox rooted at `root_dir`, canonicalizing it immediately.
    pub fn new(root_dir: &Path) -> Result<Self, PolyglotError> {
        let canonical_root = std::fs::canonicalize(root_dir).map_err(|err| {
            PolyglotError::InvalidConfig(format!(
                "failed to resolve project root '{}': {err}",
                root_dir.display()
            ))
        })?;
        Ok(Self {
            root_dir: root_dir.to_path_buf(),
            canonical_root,
        })
    }

    /// Returns the canonicalized project root path.
    pub fn canonical_root(&self) -> &Path {
        &self.canonical_root
    }

    /// Validates `raw_rel` as a safe relative path and resolves it for reading inside the root.
    pub fn resolve_read(&self, raw_rel: &str) -> Result<PathBuf, PolyglotError> {
        let rel = validate_relative_path(raw_rel)?;
        self.ensure_within_root(&self.canonical_root.join(rel), SandboxMode::Read)
    }

    /// Validates `raw_rel` as a safe relative path and resolves it for writing inside the root.
    pub fn resolve_write(&self, raw_rel: &str) -> Result<PathBuf, PolyglotError> {
        let rel = validate_relative_path(raw_rel)?;
        self.ensure_within_root(&self.canonical_root.join(rel), SandboxMode::Write)
    }

    /// Verifies that `target` stays strictly within [`Self::canonical_root`] under `mode`,
    /// inspecting every path component with `symlink_metadata` so dangling symlinks cannot bypass
    /// containment.
    pub fn ensure_within_root(
        &self,
        target: &Path,
        mode: SandboxMode,
    ) -> Result<PathBuf, PolyglotError> {
        let rel = self.extract_relative_under_root(target)?;
        let normalized_parts = extract_safe_normal_components(&rel)?;

        let mut cursor = self.canonical_root.clone();
        let mut missing_branch = false;

        for part in normalized_parts {
            cursor.push(&part);
            if missing_branch {
                continue;
            }
            match std::fs::symlink_metadata(&cursor) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        cursor = self.handle_symlink_component(&cursor, mode)?;
                    }
                }
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    missing_branch = true;
                }
                Err(err) => {
                    return Err(PolyglotError::Io {
                        path: cursor,
                        source: err,
                    });
                }
            }
        }

        if !missing_branch {
            let canonical_target = std::fs::canonicalize(&cursor).map_err(|err| {
                PolyglotError::InvalidConfig(format!(
                    "path '{}' cannot be resolved inside project root: {err}",
                    target.display()
                ))
            })?;
            if !canonical_target.starts_with(&self.canonical_root) {
                return Err(PolyglotError::InvalidConfig(
                    "path resolves outside the project root".to_string(),
                ));
            }
            return Ok(canonical_target);
        }

        Ok(cursor)
    }

    /// Validates that all configurable filesystem paths in `config` (`source_dir`,
    /// `glossaries_dir` and every `targets[].output`) are safe relative paths that stay strictly
    /// within the project root.
    pub fn validate_config_paths(&self, config: &PolyglotConfig) -> Result<(), PolyglotError> {
        let source_dir_str = path_to_check_str(&config.project.source_dir)?;
        self.resolve_write(&source_dir_str).map_err(|err| {
            PolyglotError::InvalidConfig(format!("invalid project.source_dir: {err}"))
        })?;

        let glossaries_dir = config.project.effective_glossaries_dir();
        let glossaries_str = path_to_check_str(&glossaries_dir)?;
        self.resolve_write(&glossaries_str).map_err(|err| {
            PolyglotError::InvalidConfig(format!("invalid project.glossaries_dir: {err}"))
        })?;

        for target in &config.targets {
            let out_str = path_to_check_str(&target.output)?;
            self.resolve_write(&out_str).map_err(|err| {
                PolyglotError::InvalidConfig(format!(
                    "invalid target '{}' output path '{}': {err}",
                    target.id,
                    target.output.display()
                ))
            })?;
        }

        Ok(())
    }

    fn extract_relative_under_root(&self, target: &Path) -> Result<PathBuf, PolyglotError> {
        if let Ok(rel) = target.strip_prefix(&self.canonical_root) {
            return Ok(rel.to_path_buf());
        }
        if let Ok(rel) = target.strip_prefix(&self.root_dir) {
            return Ok(rel.to_path_buf());
        }
        if target.is_relative() {
            return Ok(target.to_path_buf());
        }
        Err(PolyglotError::InvalidConfig(format!(
            "path '{}' is outside the project root",
            target.display()
        )))
    }

    fn handle_symlink_component(
        &self,
        cursor: &Path,
        mode: SandboxMode,
    ) -> Result<PathBuf, PolyglotError> {
        if mode == SandboxMode::Write {
            return Err(PolyglotError::InvalidConfig(format!(
                "refused to write through symlink '{}'",
                cursor.display()
            )));
        }
        let resolved = std::fs::canonicalize(cursor).map_err(|_| {
            PolyglotError::InvalidConfig(format!(
                "refused to follow dangling or unreadable symlink '{}'",
                cursor.display()
            ))
        })?;
        if !resolved.starts_with(&self.canonical_root) {
            return Err(PolyglotError::InvalidConfig(
                "path resolves outside the project root via symlink".to_string(),
            ));
        }
        Ok(resolved)
    }
}

/// Validates a user- or model-supplied relative path string and returns a normalized [`PathBuf`].
///
/// Rejects empty strings, NUL bytes, absolute paths, Windows drive/UNC prefixes, `..` parent
/// traversal (with either `/` or `\` separators) and paths that refer to the root directory
/// itself.
pub fn validate_relative_path(raw: &str) -> Result<PathBuf, PolyglotError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PolyglotError::InvalidConfig(
            "path cannot be empty".to_string(),
        ));
    }
    if trimmed.contains('\0') {
        return Err(PolyglotError::InvalidConfig(
            "path cannot contain NUL bytes".to_string(),
        ));
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') || has_windows_drive_prefix(trimmed) {
        return Err(PolyglotError::InvalidConfig(format!(
            "absolute path '{trimmed}' is not allowed; pass a path relative to the project root"
        )));
    }

    let normalized = trimmed.replace('\\', "/");
    let mut clean = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(PolyglotError::InvalidConfig(format!(
                "path '{trimmed}' escapes the project root and is not allowed"
            )));
        }
        clean.push(segment);
    }

    if clean.as_os_str().is_empty() {
        return Err(PolyglotError::InvalidConfig(
            "path cannot refer to the project root directory itself".to_string(),
        ));
    }

    // Re-check with std::path::Path components for platform-specific prefixes.
    for comp in clean.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(PolyglotError::InvalidConfig(format!(
                "path '{trimmed}' contains a disallowed path component"
            )));
        }
    }

    Ok(clean)
}

/// Validates that `raw_locale` is a syntactically valid BCP 47 locale tag and a single safe path
/// segment (never containing path separators, `.`, `..`, `:` or NUL bytes).
pub fn validate_locale_segment(raw_locale: &str) -> Result<String, PolyglotError> {
    let trimmed = raw_locale.trim();
    if trimmed.is_empty() {
        return Err(PolyglotError::InvalidConfig(
            "locale cannot be empty".to_string(),
        ));
    }
    if trimmed.contains('\0')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.contains("..")
        || trimmed == "."
    {
        return Err(PolyglotError::InvalidConfig(format!(
            "invalid locale segment '{trimmed}'"
        )));
    }
    trimmed.parse::<LanguageIdentifier>().map_err(|_| {
        PolyglotError::InvalidConfig(format!("invalid BCP 47 locale tag '{trimmed}'"))
    })?;
    Ok(trimmed.to_string())
}

fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn path_to_check_str(path: &Path) -> Result<String, PolyglotError> {
    path.to_str().map(str::to_string).ok_or_else(|| {
        PolyglotError::InvalidConfig(format!("path '{}' contains invalid UTF-8", path.display()))
    })
}

fn extract_safe_normal_components(rel: &Path) -> Result<Vec<std::ffi::OsString>, PolyglotError> {
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                if part.to_string_lossy().contains('\0') {
                    return Err(PolyglotError::InvalidConfig(
                        "path cannot contain NUL bytes".to_string(),
                    ));
                }
                parts.push(part.to_os_string());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(PolyglotError::InvalidConfig(format!(
                    "path '{}' escapes the project root",
                    rel.display()
                )));
            }
        }
    }
    Ok(parts)
}
