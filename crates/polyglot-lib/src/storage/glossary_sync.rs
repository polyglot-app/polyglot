//! Bidirectional synchronization between SQLite/Automerge glossaries and
//! materialized `glossaries/*.json` files on disk.

use crate::config::{DEFAULT_GLOSSARIES_DIR, PolyglotConfig, PolyglotManifest};
use crate::error::PolyglotError;
use crate::status::{ProtectedTermMatcher, TerminologyIdenticalMatcher};
use crate::storage::glossary::{GlossaryKind, GlossaryRecord, GlossaryTermUpsert};
use crate::storage::glossary_io::{
    MaterializedGlossaryPayload, parse_materialized_glossary_json,
    serialize_glossary_materialized_json,
};
use crate::storage::sync::canonicalize_project_root;
use crate::storage::{
    TranslationStore, fnv1a_hash_i64, fnv1a_hash_lf_normalized_i64, now_epoch_ms,
};
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use uuid::Uuid;

/// Summary of a `glossaries/*.json` disk-to-database synchronization pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GlossarySyncReport {
    /// Number of `.json` glossary files discovered on disk.
    pub files_scanned: usize,
    /// Number of files skipped because their content hash matched SQLite.
    pub files_unchanged: usize,
    /// Number of new glossaries created in SQLite from disk files.
    pub glossaries_created: usize,
    /// Number of existing glossaries updated in SQLite from disk files.
    pub glossaries_updated: usize,
    /// Number of glossaries removed from SQLite because their disk file was deleted.
    pub glossaries_deleted: usize,
    /// Number of pre-existing DB-only glossaries backfilled onto disk.
    pub glossaries_backfilled: usize,
    /// Non-fatal parse or I/O errors encountered on individual files (existing DB rows preserved).
    pub errors: Vec<(PathBuf, String)>,
}

enum SyncGlossaryTarget<'a> {
    Project { project_id: i64 },
    Workspace { root: &'a Path },
}

struct TrackedGlossaryFile {
    id: String,
    hash: Option<i64>,
    mtime_ms: Option<i64>,
    size_bytes: Option<i64>,
}

/// Converts a glossary display name into a clean lowercase filename stem.
pub(crate) fn slugify_glossary_name(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "glossary".to_string()
    } else {
        trimmed.to_string()
    }
}

fn file_stat(path: &Path) -> Option<(i64, i64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    Some((dur.as_millis() as i64, meta.len() as i64))
}

fn file_mtime_ms(path: &Path) -> Option<i64> {
    file_stat(path).map(|(mtime, _)| mtime)
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<i64, PolyglotError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| PolyglotError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp_name = format!(
        ".polyglot-glossary-{}-{}.tmp",
        std::process::id(),
        Uuid::new_v4()
    );
    let tmp_path = parent.join(tmp_name);
    std::fs::write(&tmp_path, bytes).map_err(|source| PolyglotError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    if let Err(source) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(PolyglotError::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    Ok(file_mtime_ms(path).unwrap_or_else(now_epoch_ms))
}

fn resolve_workspace_glossaries_dir(workspace_root: &Path) -> PathBuf {
    let manifest_path = workspace_root.join("polyglot.toml");
    if let Ok(PolyglotManifest::Workspace(ws)) = PolyglotManifest::load(&manifest_path) {
        return workspace_root.join(ws.config.workspace.effective_glossaries_dir());
    }
    workspace_root.join(DEFAULT_GLOSSARIES_DIR)
}

fn resolve_project_glossaries_dir(project_root: &Path) -> PathBuf {
    let manifest_path = project_root.join("polyglot.toml");
    if let Ok(cfg) = PolyglotConfig::load(&manifest_path) {
        return project_root.join(cfg.project.effective_glossaries_dir());
    }
    project_root.join(DEFAULT_GLOSSARIES_DIR)
}

fn discover_glossary_json_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let is_json = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        if is_json {
            files.push(path);
        }
    }
    files.sort();
    files
}

fn allocate_glossary_file_path(dir: &Path, name: &str, reserved: &HashSet<String>) -> PathBuf {
    let base = slugify_glossary_name(name);
    for suffix in 1usize..=10_000 {
        let filename = if suffix == 1 {
            format!("{base}.json")
        } else {
            format!("{base}-{suffix}.json")
        };
        let candidate = dir.join(filename);
        let canon = canonicalize_project_root(&candidate);
        if !candidate.exists() && !reserved.contains(&canon) {
            return candidate;
        }
    }
    dir.join(format!("{base}-{}.json", Uuid::new_v4()))
}

impl TranslationStore {
    /// Materializes a project- or workspace-scoped glossary into its on-disk `glossaries/<slug>.json`
    /// file using atomic writes and updates `disk_path`, `disk_hash` and `disk_mtime_ms`.
    ///
    /// Returns `Ok(None)` for global glossaries or unattached glossaries.
    pub fn materialize_glossary(
        &mut self,
        glossary_id: &str,
    ) -> Result<Option<PathBuf>, PolyglotError> {
        let Some(glossary) = self.get_glossary(glossary_id)? else {
            return Ok(None);
        };
        if glossary.is_global {
            return Ok(None);
        }

        let Some((owner_root, target_dir)) = self.resolve_glossary_owner_and_dir(&glossary)? else {
            return Ok(None);
        };
        let sandbox = crate::path_sandbox::PathSandbox::new(&owner_root)?;

        let target_path = self.choose_materialized_path(&glossary, &target_dir)?;
        let safe_target =
            sandbox.ensure_within_root(&target_path, crate::path_sandbox::SandboxMode::Write)?;
        let old_path = glossary.disk_path.as_deref().map(PathBuf::from);
        let terms = self.list_glossary_terms(glossary_id, None)?;
        let json = serialize_glossary_materialized_json(&glossary, &terms)?;
        let hash = fnv1a_hash_i64(json.as_bytes());
        let size_bytes = json.len() as i64;
        let mtime_ms = write_file_atomic(&safe_target, json.as_bytes())?;
        let canon_target = canonicalize_project_root(&safe_target);

        self.conn.execute(
            "UPDATE glossaries SET disk_path = ?1, disk_hash = ?2, disk_mtime_ms = ?3, disk_size = ?4
             WHERE id = ?5",
            params![canon_target, hash, mtime_ms, size_bytes, glossary_id],
        )?;

        if let Some(prev) = old_path {
            let prev_canon = canonicalize_project_root(&prev);
            if prev_canon != canon_target
                && std::fs::symlink_metadata(&prev).is_ok_and(|meta| !meta.file_type().is_symlink())
            {
                let _ = std::fs::remove_file(&prev);
            }
        }

        Ok(Some(PathBuf::from(canon_target)))
    }

    fn resolve_glossary_owner_and_dir(
        &self,
        glossary: &GlossaryRecord,
    ) -> Result<Option<(PathBuf, PathBuf)>, PolyglotError> {
        if let Some(ws_root) = glossary.workspace_root.as_deref() {
            let root = PathBuf::from(ws_root);
            let dir = resolve_workspace_glossaries_dir(&root);
            return Ok(Some((root, dir)));
        }
        let proj_root: Option<String> = self
            .conn
            .query_row(
                "SELECT p.canonical_root
                 FROM project_glossaries pg
                 JOIN projects p ON p.id = pg.project_id
                 WHERE pg.glossary_id = ?1
                 ORDER BY pg.attached_at ASC
                 LIMIT 1",
                params![glossary.id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(proj_root.map(|root| {
            let root_path = PathBuf::from(&root);
            let dir = resolve_project_glossaries_dir(&root_path);
            (root_path, dir)
        }))
    }

    fn choose_materialized_path(
        &self,
        glossary: &GlossaryRecord,
        target_dir: &Path,
    ) -> Result<PathBuf, PolyglotError> {
        let canon_dir = canonicalize_project_root(target_dir);
        if let Some(existing) = glossary.disk_path.as_deref() {
            let existing_path = PathBuf::from(existing);
            if let Some(parent) = existing_path.parent()
                && canonicalize_project_root(parent) == canon_dir
            {
                return Ok(existing_path);
            }
        }
        let mut stmt = self
            .conn
            .prepare("SELECT disk_path FROM glossaries WHERE disk_path IS NOT NULL")?;
        let reserved: HashSet<String> = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(allocate_glossary_file_path(
            target_dir,
            &glossary.name,
            &reserved,
        ))
    }

    /// Synchronizes project-scoped `glossaries/*.json` files for `project_root` into SQLite/Automerge.
    pub fn sync_project_glossaries_from_disk(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<GlossarySyncReport, PolyglotError> {
        let Some(project) = self.get_project_by_root(project_root)? else {
            return Ok(GlossarySyncReport::default());
        };
        let glossaries_dir = project_root.join(config.project.effective_glossaries_dir());
        self.sync_glossaries_in_dir(
            SyncGlossaryTarget::Project {
                project_id: project.id,
            },
            &glossaries_dir,
        )
    }

    /// Synchronizes workspace-scoped `glossaries/*.json` files for `workspace_root` into SQLite/Automerge.
    pub fn sync_workspace_glossaries_from_disk(
        &mut self,
        workspace_root: &Path,
        glossaries_dir: &Path,
    ) -> Result<GlossarySyncReport, PolyglotError> {
        let resolved_dir = if glossaries_dir.is_absolute() {
            glossaries_dir.to_path_buf()
        } else {
            workspace_root.join(glossaries_dir)
        };
        self.sync_glossaries_in_dir(
            SyncGlossaryTarget::Workspace {
                root: workspace_root,
            },
            &resolved_dir,
        )
    }

    fn sync_glossaries_in_dir(
        &mut self,
        target: SyncGlossaryTarget<'_>,
        dir: &Path,
    ) -> Result<GlossarySyncReport, PolyglotError> {
        let mut report = GlossarySyncReport::default();

        // 1. Backfill any existing DB-only glossaries for this scope that have `disk_path IS NULL`.
        for gid in self.list_unmaterialized_glossary_ids(&target)? {
            if self.materialize_glossary(&gid)?.is_some() {
                report.glossaries_backfilled += 1;
            }
        }

        // 2. Scan and reconcile on-disk `*.json` files.
        let mut seen_ids = HashSet::new();
        for file_path in discover_glossary_json_files(dir) {
            report.files_scanned += 1;
            self.reconcile_glossary_file(&target, &file_path, &mut seen_ids, &mut report)?;
        }

        // 3. Remove DB glossaries whose `disk_path` lives in `dir` but the file was deleted on disk.
        let canon_dir = PathBuf::from(canonicalize_project_root(dir));
        let mut stmt = self.conn.prepare(
            "SELECT id, disk_path FROM glossaries WHERE is_global = 0 AND disk_path IS NOT NULL",
        )?;
        let tracked: Vec<(String, String)> = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (gid, disk_path) in tracked {
            if Path::new(&disk_path).starts_with(&canon_dir) && !seen_ids.contains(&gid) {
                self.delete_glossary_db_only(&gid)?;
                report.glossaries_deleted += 1;
            }
        }

        Ok(report)
    }

    fn list_unmaterialized_glossary_ids(
        &self,
        target: &SyncGlossaryTarget<'_>,
    ) -> Result<Vec<String>, PolyglotError> {
        match target {
            SyncGlossaryTarget::Project { project_id } => {
                let mut stmt = self.conn.prepare(
                    "SELECT g.id
                     FROM glossaries g
                     JOIN project_glossaries pg ON pg.glossary_id = g.id
                     WHERE pg.project_id = ?1
                       AND g.is_global = 0
                       AND g.workspace_root IS NULL
                       AND g.disk_path IS NULL",
                )?;
                let rows = stmt
                    .query_map(params![project_id], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            }
            SyncGlossaryTarget::Workspace { root } => {
                let canon_ws = canonicalize_project_root(root);
                let mut stmt = self.conn.prepare(
                    "SELECT id FROM glossaries
                     WHERE is_global = 0
                       AND workspace_root = ?1
                       AND disk_path IS NULL",
                )?;
                let rows = stmt
                    .query_map(params![canon_ws], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            }
        }
    }

    fn reconcile_glossary_file(
        &mut self,
        target: &SyncGlossaryTarget<'_>,
        file_path: &Path,
        seen_ids: &mut HashSet<String>,
        report: &mut GlossarySyncReport,
    ) -> Result<(), PolyglotError> {
        let canon_path = canonicalize_project_root(file_path);
        let by_path = self.find_glossary_by_disk_path(&canon_path)?;

        // Fast O(1) stat() pre-check (with classic racy-git 1s guard): skip reading and hashing
        // unchanged files when both mtime and byte size match SQLite and the file was not modified
        // within the last second.
        let stat = file_stat(file_path);
        let now_ms = now_epoch_ms();
        if let (Some(tracked), Some((mtime_ms, size_bytes))) = (&by_path, stat)
            && tracked.hash.is_some()
            && tracked.mtime_ms == Some(mtime_ms)
            && tracked.size_bytes == Some(size_bytes)
            && now_ms.saturating_sub(mtime_ms) >= 1_000
        {
            seen_ids.insert(tracked.id.clone());
            report.files_unchanged += 1;
            return Ok(());
        }

        let bytes = match std::fs::read(file_path) {
            Ok(b) => b,
            Err(err) => {
                report
                    .errors
                    .push((file_path.to_path_buf(), err.to_string()));
                if let Some(tracked) = by_path {
                    seen_ids.insert(tracked.id);
                }
                return Ok(());
            }
        };
        let size_bytes = bytes.len() as i64;
        let hash = fnv1a_hash_lf_normalized_i64(&bytes);
        let mtime_ms = stat
            .map(|(m, _)| m)
            .or_else(|| file_mtime_ms(file_path))
            .unwrap_or_else(now_epoch_ms);

        if let Some(ref tracked) = by_path
            && tracked.hash == Some(hash)
        {
            let _ = self.conn.execute(
                "UPDATE glossaries SET disk_mtime_ms = ?1, disk_size = ?2 WHERE id = ?3",
                params![mtime_ms, size_bytes, tracked.id],
            );
            seen_ids.insert(tracked.id.clone());
            report.files_unchanged += 1;
            return Ok(());
        }

        let text = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(err) => {
                report
                    .errors
                    .push((file_path.to_path_buf(), err.to_string()));
                if let Some(tracked) = by_path {
                    seen_ids.insert(tracked.id);
                }
                return Ok(());
            }
        };
        let payload = match parse_materialized_glossary_json(&text) {
            Ok(p) => p,
            Err(err) => {
                report
                    .errors
                    .push((file_path.to_path_buf(), err.to_string()));
                if let Some(tracked) = by_path {
                    seen_ids.insert(tracked.id);
                }
                return Ok(());
            }
        };

        let existing_id = match by_path {
            Some(tracked) => Some(tracked.id),
            None => self.find_existing_glossary_by_payload_id(payload.id.as_deref())?,
        };

        let gid = match existing_id {
            Some(gid) => {
                self.apply_disk_glossary_update(
                    &gid,
                    target,
                    &payload,
                    &canon_path,
                    hash,
                    mtime_ms,
                    size_bytes,
                )?;
                report.glossaries_updated += 1;
                gid
            }
            None => {
                let gid = self.apply_disk_glossary_insert(
                    target,
                    &payload,
                    &canon_path,
                    hash,
                    mtime_ms,
                    size_bytes,
                )?;
                report.glossaries_created += 1;
                gid
            }
        };

        seen_ids.insert(gid);
        Ok(())
    }

    fn find_glossary_by_disk_path(
        &self,
        canon_path: &str,
    ) -> Result<Option<TrackedGlossaryFile>, PolyglotError> {
        self.conn
            .query_row(
                "SELECT id, disk_hash, disk_mtime_ms, disk_size FROM glossaries WHERE disk_path = ?1",
                params![canon_path],
                |row| {
                    Ok(TrackedGlossaryFile {
                        id: row.get(0)?,
                        hash: row.get(1)?,
                        mtime_ms: row.get(2)?,
                        size_bytes: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    fn find_existing_glossary_by_payload_id(
        &self,
        payload_id: Option<&str>,
    ) -> Result<Option<String>, PolyglotError> {
        let Some(id) = payload_id else {
            return Ok(None);
        };
        self.conn
            .query_row(
                "SELECT id FROM glossaries WHERE id = ?1 AND is_global = 0",
                params![id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(Into::into)
    }

    fn apply_disk_glossary_insert(
        &mut self,
        target: &SyncGlossaryTarget<'_>,
        payload: &MaterializedGlossaryPayload,
        canon_path: &str,
        hash: i64,
        mtime_ms: i64,
        size_bytes: i64,
    ) -> Result<String, PolyglotError> {
        let preferred_id = payload.id.as_deref().filter(|id| {
            self.conn
                .query_row(
                    "SELECT 1 FROM glossaries WHERE id = ?1",
                    params![id],
                    |_| Ok(()),
                )
                .optional()
                .ok()
                .flatten()
                .is_none()
        });
        let (ws_root, proj_id) = match target {
            SyncGlossaryTarget::Project { project_id } => (None, Some(*project_id)),
            SyncGlossaryTarget::Workspace { root } => (Some(*root), None),
        };
        let created = self.create_glossary_db_only(
            preferred_id,
            &payload.name,
            payload.kind,
            &payload.source_locale,
            payload.description.as_deref(),
            false,
            ws_root,
            proj_id,
        )?;
        self.conn.execute(
            "UPDATE glossaries SET disk_path = ?1, disk_hash = ?2, disk_mtime_ms = ?3, disk_size = ?4
             WHERE id = ?5",
            params![canon_path, hash, mtime_ms, size_bytes, created.id],
        )?;
        if !payload.terms.is_empty() {
            self.upsert_glossary_terms_db_only(
                &created.id,
                &payload.terms,
                Some("Sync glossary from disk"),
            )?;
        }
        Ok(created.id)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_disk_glossary_update(
        &mut self,
        glossary_id: &str,
        target: &SyncGlossaryTarget<'_>,
        payload: &MaterializedGlossaryPayload,
        canon_path: &str,
        hash: i64,
        mtime_ms: i64,
        size_bytes: i64,
    ) -> Result<(), PolyglotError> {
        let canon_ws = match target {
            SyncGlossaryTarget::Project { .. } => None,
            SyncGlossaryTarget::Workspace { root } => Some(canonicalize_project_root(root)),
        };
        self.update_glossary_from_disk_db_only(
            glossary_id,
            &payload.name,
            payload.kind,
            &payload.source_locale,
            payload.description.as_deref(),
            canon_ws.as_deref(),
            canon_path,
            hash,
            mtime_ms,
            size_bytes,
        )?;
        if let SyncGlossaryTarget::Project { project_id } = target {
            self.attach_glossary_to_project(*project_id, glossary_id)?;
        }

        let incoming_terms: HashSet<String> = payload
            .terms
            .iter()
            .map(|t| t.term.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let existing_terms = self.list_glossary_terms(glossary_id, None)?;
        let to_delete: Vec<String> = existing_terms
            .into_iter()
            .map(|t| t.term)
            .filter(|term| !incoming_terms.contains(term))
            .collect();

        if !to_delete.is_empty() {
            self.delete_glossary_terms_db_only(
                glossary_id,
                &to_delete,
                Some("Sync glossary deletions from disk"),
            )?;
        }
        if !payload.terms.is_empty() {
            self.upsert_glossary_terms_db_only(
                glossary_id,
                &payload.terms,
                Some("Sync glossary from disk"),
            )?;
        }
        Ok(())
    }
}

/// Loads all `GlossaryKind::Protected` terms directly from on-disk `glossaries/*.json` files
/// for a project (and its optional enclosing workspace) without requiring a SQLite database.
pub fn load_protected_terms_from_disk(
    project_root: &Path,
    config: &PolyglotConfig,
    workspace_root: Option<&Path>,
) -> Result<ProtectedTermMatcher, PolyglotError> {
    let mut dirs = Vec::new();
    if let Some(ws_root) = workspace_root {
        dirs.push(resolve_workspace_glossaries_dir(ws_root));
    }
    dirs.push(project_root.join(config.project.effective_glossaries_dir()));

    let mut matcher = ProtectedTermMatcher::new();
    for dir in dirs {
        for file_path in discover_glossary_json_files(&dir) {
            let Ok(text) = std::fs::read_to_string(&file_path) else {
                continue;
            };
            let Ok(payload) = parse_materialized_glossary_json(&text) else {
                continue;
            };
            if payload.kind != GlossaryKind::Protected {
                continue;
            }
            for item in payload.terms {
                matcher.insert(&item.term, item.case_sensitive);
            }
        }
    }

    Ok(matcher)
}

/// Loads per-locale identical `GlossaryKind::Terminology` loan-word entries directly from
/// on-disk `glossaries/*.json` files for a project (and its optional enclosing workspace)
/// without requiring a SQLite database.
pub fn load_terminology_identical_from_disk(
    project_root: &Path,
    config: &PolyglotConfig,
    workspace_root: Option<&Path>,
) -> Result<TerminologyIdenticalMatcher, PolyglotError> {
    let mut dirs = Vec::new();
    if let Some(ws_root) = workspace_root {
        dirs.push(resolve_workspace_glossaries_dir(ws_root));
    }
    dirs.push(project_root.join(config.project.effective_glossaries_dir()));

    let mut matcher = TerminologyIdenticalMatcher::new();
    for dir in dirs {
        for file_path in discover_glossary_json_files(&dir) {
            let Ok(text) = std::fs::read_to_string(&file_path) else {
                continue;
            };
            let Ok(payload) = parse_materialized_glossary_json(&text) else {
                continue;
            };
            if payload.kind != GlossaryKind::Terminology {
                continue;
            }
            for item in payload.terms {
                register_identical_terminology_item(&mut matcher, &item);
            }
        }
    }

    Ok(matcher)
}

fn register_identical_terminology_item(
    matcher: &mut TerminologyIdenticalMatcher,
    item: &GlossaryTermUpsert,
) {
    let term_trimmed = item.term.trim();
    for (locale, translation) in &item.translations {
        let tr_trimmed = translation.trim();
        let same = if item.case_sensitive {
            tr_trimmed == term_trimmed
        } else {
            tr_trimmed.eq_ignore_ascii_case(term_trimmed)
        };
        if same {
            matcher.insert(locale, term_trimmed, item.case_sensitive);
        }
    }
}

#[allow(dead_code)]
fn _ensure_term_upsert_imported(_: &GlossaryTermUpsert) {}
