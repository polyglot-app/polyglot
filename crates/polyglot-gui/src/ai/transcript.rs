//! Persistent daily JSON Lines (`.jsonl`) transcript logging for AI model prompts and responses.
//!
//! Records both streaming AI Assistant agent turns and single-shot Message Editor
//! auto-translations under `<storage_dir>/transcripts/YYYY-MM-DD.jsonl`.

use crate::ai::agent::TokenUsage;
use genai::chat::ToolCall;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::warn;

/// Current JSONL transcript record schema version.
pub const TRANSCRIPT_SCHEMA_VERSION: u32 = 1;

/// Default transcript retention window in days (`0` means keep forever).
pub const DEFAULT_TRANSCRIPT_RETENTION_DAYS: u32 = 30;

/// Resolves `<storage_dir>/transcripts/`.
pub fn transcripts_dir() -> Result<PathBuf, polyglot_lib::PolyglotError> {
    Ok(polyglot_lib::resolve_storage_dir()?.join("transcripts"))
}

/// High-level source of a logged AI interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptKind {
    /// Multi-turn streaming AI Assistant chat.
    Chat,
    /// Single-shot Message Editor auto-translation.
    QuickTranslate,
}

/// Project or workspace context associated with a transcript record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TranscriptScope {
    /// A single Polyglot localization project.
    Project {
        /// Human-readable project name.
        name: String,
        /// Project root directory path.
        root: String,
    },
    /// A multi-project Polyglot workspace.
    Workspace {
        /// Human-readable workspace name.
        name: String,
        /// Workspace root directory path.
        root: String,
        /// Number of member projects in scope.
        project_count: usize,
    },
}

/// Serializable summary of a model-emitted tool call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptToolCall {
    /// Provider-assigned tool call identifier.
    pub call_id: String,
    /// Invoked tool function name.
    pub fn_name: String,
    /// JSON arguments passed to the tool.
    pub fn_arguments: serde_json::Value,
}

impl From<&ToolCall> for TranscriptToolCall {
    fn from(tc: &ToolCall) -> Self {
        Self {
            call_id: tc.call_id.clone(),
            fn_name: tc.fn_name.clone(),
            fn_arguments: tc.fn_arguments.clone(),
        }
    }
}

/// Serializable normalized token usage counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptUsage {
    /// Input / prompt tokens.
    pub input_tokens: u64,
    /// Output / completion tokens.
    pub output_tokens: u64,
    /// Cached input tokens.
    pub cached_tokens: u64,
    /// Reasoning / thinking tokens.
    pub reasoning_tokens: u64,
}

impl From<TokenUsage> for TranscriptUsage {
    fn from(u: TokenUsage) -> Self {
        Self {
            input_tokens: u.input_tokens,
            output_tokens: u.output_tokens,
            cached_tokens: u.cached_tokens,
            reasoning_tokens: u.reasoning_tokens,
        }
    }
}

/// Terminal outcome of an AI Assistant turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptTurnStatus {
    /// Model completed its response normally.
    Completed,
    /// User cancelled the turn mid-stream.
    Stopped,
    /// Model or transport returned an error.
    Failed,
    /// Tool-call round limit was reached before a final answer.
    RoundLimitReached,
}

/// Event-specific payload flattened into each JSONL [`TranscriptRecord`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TranscriptEvent {
    /// Emitted once at the start of an AI Assistant user turn.
    TurnStart {
        /// System prompt (included once per `session_id`, or when changed mid-session).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        system_prompt: Option<String>,
        /// User prompt text for this turn.
        user_prompt: String,
        /// Number of messages already in conversation history before this turn.
        history_len: usize,
        /// Number of tool definitions supplied to the model.
        tool_count: usize,
    },
    /// Emitted after each streaming model round completes.
    ModelRound {
        /// 1-based round index within the turn.
        round: usize,
        /// Assistant text emitted during this round.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        assistant_text: String,
        /// Reasoning / thinking text captured from the provider, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_text: Option<String>,
        /// Tool calls emitted during this round.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<TranscriptToolCall>,
        /// Token usage reported for this round, if available.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TranscriptUsage>,
        /// Wall-clock duration of this model round in milliseconds.
        duration_ms: u64,
    },
    /// Emitted after a local tool call finishes executing.
    ToolResult {
        /// 1-based round index within the turn.
        round: usize,
        /// Provider-assigned tool call identifier.
        call_id: String,
        /// Executed tool name.
        fn_name: String,
        /// Whether the tool succeeded.
        ok: bool,
        /// Short UI summary of the tool result.
        summary: String,
        /// Raw tool response payload returned to the model.
        content: String,
        /// Wall-clock duration of tool execution in milliseconds.
        duration_ms: u64,
    },
    /// Emitted when an AI Assistant turn terminates.
    TurnEnd {
        /// Terminal status of the turn.
        status: TranscriptTurnStatus,
        /// Error message when `status` is `Failed`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Aggregate token usage across all rounds in this turn, if reported.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total_usage: Option<TranscriptUsage>,
        /// Total wall-clock turn duration in milliseconds.
        duration_ms: u64,
    },
    /// Emitted before a single-shot Message Editor auto-translation request.
    QuickTranslateRequest {
        /// Message key being translated.
        key: String,
        /// Canonical source locale tag.
        source_locale: String,
        /// Requested target locale tags.
        target_locales: Vec<String>,
        /// System prompt (included once per `session_id`, or when changed).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        system_prompt: Option<String>,
        /// User prompt text sent to the model.
        user_prompt: String,
    },
    /// Emitted after a single-shot Message Editor auto-translation completes or fails.
    QuickTranslateResponse {
        /// Message key being translated.
        key: String,
        /// `"ok"` on success, `"error"` on failure.
        status: String,
        /// Raw tool calls returned by the model.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<TranscriptToolCall>,
        /// Plain text response returned by the model, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// Validated `(locale, value)` translations extracted from the response.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        parsed_translations: Vec<(String, String)>,
        /// Target locales skipped due to validation errors.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skipped: Vec<String>,
        /// Target locales omitted by the model.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        missing: Vec<String>,
        /// Target locales flagged as identical cognates by the model.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        identical_locales: Vec<String>,
        /// Error message when `status` is `"error"`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Wall-clock duration in milliseconds.
        duration_ms: u64,
    },
}

/// One self-contained JSONL line in `<storage_dir>/transcripts/YYYY-MM-DD.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptRecord {
    /// Schema version (`TRANSCRIPT_SCHEMA_VERSION`).
    pub v: u32,
    /// UTC RFC 3339 timestamp with millisecond precision.
    pub ts: String,
    /// Session identifier grouping related turns.
    pub session_id: String,
    /// Turn or single-shot request identifier.
    pub turn_id: String,
    /// Interaction kind (`chat` or `quick_translate`).
    pub kind: TranscriptKind,
    /// Namespaced `genai` model specification (`provider::model`).
    pub model: String,
    /// Optional project or workspace scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<TranscriptScope>,
    /// Event-specific payload.
    #[serde(flatten)]
    pub event: TranscriptEvent,
}

/// Shared metadata passed into an AI call so all emitted events share one envelope.
#[derive(Debug, Clone)]
pub struct TranscriptContext {
    /// Shared logger instance.
    pub logger: AiTranscriptLogger,
    /// Session identifier grouping turns in the same conversation or window.
    pub session_id: String,
    /// Unique identifier for this turn or single-shot translation call.
    pub turn_id: String,
    /// Interaction kind.
    pub kind: TranscriptKind,
    /// Namespaced `genai` model specification (`provider::model`).
    pub model: String,
    /// Optional project or workspace scope.
    pub scope: Option<TranscriptScope>,
}

impl TranscriptContext {
    /// Records `event` under this context's envelope.
    pub fn record(&self, event: TranscriptEvent) {
        self.logger.record(self, event);
    }

    /// Returns `Some(system_prompt)` if this session has not yet logged an identical system prompt.
    pub fn take_system_prompt_if_new(&self, system_prompt: &str) -> Option<String> {
        self.logger
            .take_system_prompt_if_new(&self.session_id, system_prompt)
    }
}

struct LoggerState {
    dir: Option<PathBuf>,
    enabled: bool,
    retention_days: u32,
    logged_system_prompts: HashMap<String, u64>,
}

struct TranscriptLoggerInner {
    state: Mutex<LoggerState>,
    write_lock: Mutex<()>,
}

/// Thread-safe, cloneable daily JSONL transcript writer.
#[derive(Clone)]
pub struct AiTranscriptLogger {
    inner: Arc<TranscriptLoggerInner>,
}

impl std::fmt::Debug for AiTranscriptLogger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("AiTranscriptLogger")
            .field("dir", &guard.dir)
            .field("enabled", &guard.enabled)
            .field("retention_days", &guard.retention_days)
            .finish()
    }
}

impl AiTranscriptLogger {
    /// Creates a new logger targeting `dir`. When `dir` is `None` or `enabled` is `false`,
    /// all writes are no-ops.
    pub fn new(dir: Option<PathBuf>, enabled: bool, retention_days: u32) -> Self {
        Self {
            inner: Arc::new(TranscriptLoggerInner {
                state: Mutex::new(LoggerState {
                    dir,
                    enabled,
                    retention_days,
                    logged_system_prompts: HashMap::new(),
                }),
                write_lock: Mutex::new(()),
            }),
        }
    }

    /// Creates a disabled no-op logger (used in isolated tests or when persistence is off).
    pub fn disabled() -> Self {
        Self::new(None, false, DEFAULT_TRANSCRIPT_RETENTION_DAYS)
    }

    /// Updates whether transcript logging is enabled.
    pub fn set_enabled(&self, enabled: bool) {
        let mut guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.enabled = enabled;
    }

    /// Updates the retention window in days (`0` keeps transcripts forever).
    pub fn set_retention_days(&self, retention_days: u32) {
        let mut guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.retention_days = retention_days;
    }

    /// Returns the configured transcript directory, if any.
    pub fn dir(&self) -> Option<PathBuf> {
        let guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.dir.clone()
    }

    /// Returns whether transcript logging is currently enabled and backed by a directory.
    pub fn is_enabled(&self) -> bool {
        let guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.enabled && guard.dir.is_some()
    }

    /// Returns `Some(system_prompt.to_string())` the first time `session_id` logs a system prompt
    /// (or whenever the prompt text changes within that session), and `None` on subsequent calls
    /// with the same prompt.
    pub fn take_system_prompt_if_new(
        &self,
        session_id: &str,
        system_prompt: &str,
    ) -> Option<String> {
        let mut guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.enabled || guard.dir.is_none() {
            return None;
        }
        let hash = fnv1a_64(system_prompt.as_bytes());
        if guard.logged_system_prompts.get(session_id) == Some(&hash) {
            return None;
        }
        guard
            .logged_system_prompts
            .insert(session_id.to_string(), hash);
        Some(system_prompt.to_string())
    }

    /// Appends one JSONL record to `<dir>/<YYYY-MM-DD>.jsonl`.
    /// Errors are logged via `tracing::warn!` and never interrupt AI calls.
    pub fn record(&self, ctx: &TranscriptContext, event: TranscriptEvent) {
        let dir = {
            let guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.enabled {
                return;
            }
            let Some(ref dir) = guard.dir else {
                return;
            };
            dir.clone()
        };

        let record = TranscriptRecord {
            v: TRANSCRIPT_SCHEMA_VERSION,
            ts: polyglot_lib::utc_now_rfc3339(),
            session_id: ctx.session_id.clone(),
            turn_id: ctx.turn_id.clone(),
            kind: ctx.kind,
            model: ctx.model.clone(),
            scope: ctx.scope.clone(),
            event,
        };
        self.append_record_to_dir(&dir, &polyglot_lib::utc_today_date_string(), &record);
    }

    /// Removes `YYYY-MM-DD.jsonl` files strictly older than `retention_days` (no-op when
    /// `retention_days == 0` or no directory is configured). Returns the number of files deleted.
    pub fn prune_expired(&self) -> usize {
        let (dir, retention_days) = {
            let guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(ref dir) = guard.dir else {
                return 0;
            };
            (dir.clone(), guard.retention_days)
        };
        if retention_days == 0 || !dir.exists() {
            return 0;
        }
        let cutoff = polyglot_lib::utc_date_days_ago(retention_days);
        prune_transcript_files_older_than(&dir, &cutoff)
    }

    fn append_record_to_dir(&self, dir: &Path, date_str: &str, record: &TranscriptRecord) {
        let Ok(mut line) = serde_json::to_string(record) else {
            warn!("failed to serialize AI transcript record");
            return;
        };
        line.push('\n');

        let _write_guard = self
            .inner
            .write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        if let Err(err) = ensure_private_dir(dir) {
            warn!(dir = %dir.display(), error = %err, "failed to create AI transcripts directory");
            return;
        }

        let path = dir.join(format!("{date_str}.jsonl"));
        match open_private_append(&path) {
            Ok(mut file) => {
                if let Err(err) = file.write_all(line.as_bytes()) {
                    warn!(path = %path.display(), error = %err, "failed to append AI transcript line");
                }
            }
            Err(err) => {
                warn!(path = %path.display(), error = %err, "failed to open AI transcript file");
            }
        }
    }
}

/// Deletes `YYYY-MM-DD.jsonl` files in `dir` whose date stem is strictly earlier than `cutoff_date`.
pub fn prune_transcript_files_older_than(dir: &Path, cutoff_date: &str) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(date_stem) = parse_daily_transcript_stem(name) else {
            continue;
        };
        if date_stem < cutoff_date && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn parse_daily_transcript_stem(file_name: &str) -> Option<&str> {
    let stem = file_name.strip_suffix(".jsonl")?;
    let bytes = stem.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let digits_ok = bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit);
    digits_ok.then_some(stem)
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

fn open_private_append(path: &Path) -> std::io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}
