//! SQLite + Automerge translation storage engine.
//!
//! Stores per-locale Automerge documents alongside a WAL-enabled SQLite materialized read-model
//! (`entries` with `postcard`-serialized IR blobs, `translation_state`, `tm_segments`,
//! `locale_notes`, `people`/`teams` and a unified trigram FTS5 `search_index_fts`).

pub mod automerge_doc;
pub mod glossary;
pub mod glossary_doc;
pub mod glossary_io;
pub mod glossary_sync;
pub mod history;
pub(crate) mod history_index;
pub mod identity;
pub mod notes;
pub mod person_doc;
pub mod review_doc;
pub mod search;
pub mod sync;
pub mod tm;

use crate::error::PolyglotError;
use directories::ProjectDirs;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub use automerge_doc::{
    ChangeSummary, DocumentDocValue, DocumentNoteDocValue, EntryDocValue, FileDocMeta, LocaleDoc,
    MessageNoteDocValue,
};
pub use glossary::{
    GlossaryKind, GlossaryPromptSummary, GlossaryRecord, GlossaryScope, GlossaryTermRecord,
    GlossaryTermUpsert, GlossaryTranslationRecord,
};
pub use glossary_doc::{GlossaryDoc, GlossaryTermSnapshot};
pub use glossary_io::{
    GlossaryExchangeFormat, GlossaryImportPreview, export_glossary_to_string, parse_glossary_file,
    parse_glossary_str,
};
pub use glossary_sync::{
    GlossarySyncReport, load_protected_terms_from_disk, load_terminology_identical_from_disk,
};
pub use history::{
    DiffLine, DiffLineKind, GlossaryHistoryItem, GlossaryHistoryPage, HistoryChangeAction,
    HistoryItemKind, HistoryPageCursor, LocaleHistoryItem, LocaleHistoryPage, LocaleHistoryQuery,
    RevertResult, WorkspaceHistoryItemRecord, WorkspaceHistoryPage, compute_line_diff,
    format_history_preview, format_history_timestamp,
};
pub use identity::{PersonRecord, TeamMemberRecord, TeamRecord, TeamRole, detect_os_display_name};
pub use notes::{LocaleNoteRecord, NoteTargetKind};
pub use person_doc::{PERSON_DOC_SCHEMA_VERSION, PersonDoc, PersonProfileSnapshot};
pub use review_doc::{REVIEW_DOC_SCHEMA_VERSION, ReviewDoc, ReviewEntryState};
pub use search::{SearchDocType, SearchHit};
pub use sync::{
    DbLocaleSummary, DbProjectStatus, DeleteWorkspaceDataReport, MaterializeReport, ProjectRecord,
    SyncReport, canonicalize_project_root,
};
pub use tm::{
    EnforceProtectedReport, EntryUpsert, RemoveStaleKeysReport, SemanticDiffItem,
    SemanticDiffReport, SyncTargetKeysReport, TmSuggestion, TranslationOrigin,
    TranslationStateKind,
};

mod embedded {
    use refinery::embed_migrations;
    embed_migrations!("migrations");
}

/// Environment variable overriding the default OS data directory (useful in tests and CI).
pub const DATA_DIR_ENV: &str = "POLYGLOT_DATA_DIR";

/// Current binary IR cache schema version stored in `projects.ir_schema_version`.
pub const IR_SCHEMA_VERSION: i64 = 1;

/// Returns the application identifier used with `directories::ProjectDirs`.
///
/// Uses `"app.polyglot.debug"` for debug builds and `"app.polyglot"` for release builds.
pub fn storage_app_identifier() -> &'static str {
    if cfg!(debug_assertions) {
        "app.polyglot.debug"
    } else {
        "app.polyglot"
    }
}

/// Resolves the storage directory for Polyglot's SQLite database.
///
/// Honors `POLYGLOT_DATA_DIR` when set and non-empty; otherwise delegates to
/// `directories::ProjectDirs::from("", "", storage_app_identifier())`.
pub fn resolve_storage_dir() -> Result<PathBuf, PolyglotError> {
    if let Ok(override_dir) = std::env::var(DATA_DIR_ENV) {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    let proj_dirs = ProjectDirs::from("", "", storage_app_identifier()).ok_or_else(|| {
        PolyglotError::Storage("could not resolve OS application data directory".to_string())
    })?;
    Ok(proj_dirs.data_dir().to_path_buf())
}

/// Returns the default SQLite database file path (`<storage_dir>/polyglot.db`).
pub fn default_db_path() -> Result<PathBuf, PolyglotError> {
    Ok(resolve_storage_dir()?.join("polyglot.db"))
}

/// Returns the current UTC timestamp formatted as RFC 3339 with millisecond precision
/// (for example `"2026-12-22T06:15:20.412Z"`).
pub fn utc_now_rfc3339() -> String {
    let now = jiff::Timestamp::now();
    jiff::Timestamp::from_millisecond(now.as_millisecond())
        .unwrap_or(now)
        .to_string()
}

/// Returns the current UTC calendar date formatted as `YYYY-MM-DD`.
pub fn utc_today_date_string() -> String {
    let iso = jiff::Timestamp::now().to_string();
    iso.get(..10).unwrap_or("1970-01-01").to_string()
}

/// Returns the UTC calendar date `days` before today formatted as `YYYY-MM-DD`.
pub fn utc_date_days_ago(days: u32) -> String {
    let now_secs = jiff::Timestamp::now().as_second();
    let cutoff_secs = now_secs.saturating_sub(i64::from(days).saturating_mul(86_400));
    let iso = jiff::Timestamp::from_second(cutoff_secs)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_string();
    iso.get(..10).unwrap_or("1970-01-01").to_string()
}

/// Generates a random RFC 4122 version 4 UUID string.
pub fn new_uuid_v4() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Current Unix timestamp in milliseconds.
pub(crate) fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Deterministic 64-bit FNV-1a hash of arbitrary bytes, bitcast to `i64` for SQLite `INTEGER`.
pub(crate) fn fnv1a_hash_i64(bytes: &[u8]) -> i64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash as i64
}

/// Deterministic 64-bit FNV-1a hash of text bytes with CRLF (`\r\n`) and bare CR (`\r`)
/// normalized to LF (`\n`) so Windows and Unix line endings hash identically.
pub(crate) fn fnv1a_hash_lf_normalized_i64(bytes: &[u8]) -> i64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    let mut i = 0;
    while i < bytes.len() {
        let b = if bytes[i] == b'\r' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 1;
            }
            b'\n'
        } else {
            bytes[i]
        };
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
        i += 1;
    }
    hash as i64
}

/// Handle to Polyglot's WAL-enabled SQLite translation store.
pub struct TranslationStore {
    pub(crate) conn: Connection,
    db_path: Option<PathBuf>,
    local_person: PersonRecord,
}

impl TranslationStore {
    /// Opens the default SQLite database at `<storage_dir>/polyglot.db`, creating parent
    /// directories, enabling WAL mode, running `refinery` migrations and seeding the default
    /// local person.
    pub fn open_default() -> Result<Self, PolyglotError> {
        let path = default_db_path()?;
        Self::open_at(&path)
    }

    /// Opens a SQLite database at an explicit filesystem path.
    pub fn open_at(path: &Path) -> Result<Self, PolyglotError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| PolyglotError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        Self::init_connection(conn, Some(path.to_path_buf()), true)
    }

    /// Opens an ephemeral in-memory SQLite database (primarily for unit tests).
    pub fn open_in_memory() -> Result<Self, PolyglotError> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn, None, false)
    }

    fn init_connection(
        mut conn: Connection,
        db_path: Option<PathBuf>,
        enable_wal: bool,
    ) -> Result<Self, PolyglotError> {
        static INIT_DB_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        let _init_guard = if db_path.is_some() {
            Some(
                INIT_DB_LOCK
                    .get_or_init(|| std::sync::Mutex::new(()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()),
            )
        } else {
            None
        };

        conn.pragma_update(None, "busy_timeout", 5000_i64)?;
        if enable_wal {
            conn.pragma_update(None, "journal_mode", "WAL")?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
        }
        conn.pragma_update(None, "foreign_keys", "ON")?;

        embedded::migrations::runner()
            .run(&mut conn)
            .map_err(|err| PolyglotError::Storage(format!("migration failed: {err}")))?;
        history::ensure_history_projection_tables(&conn)?;

        let local_person = identity::ensure_local_person(&conn)?;
        Ok(Self {
            conn,
            db_path,
            local_person,
        })
    }

    /// Path to the opened SQLite database file, or `None` for in-memory stores.
    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    /// The default local person record associated with this database.
    pub fn local_person(&self) -> &PersonRecord {
        &self.local_person
    }

    /// Returns the active SQLite `journal_mode` pragma value (e.g. `"wal"` or `"memory"`).
    pub fn journal_mode(&self) -> Result<String, PolyglotError> {
        let mode: String = self
            .conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        Ok(mode)
    }
}
