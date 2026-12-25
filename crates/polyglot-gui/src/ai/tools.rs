//! Sandboxed localization tools exposed to the AI assistant via `genai` tool calling.

use crate::i18n::{keys, t, tf};
use crate::workspace_model::compile_and_write_for_scope_without_lock_async;
use genai::chat::{Tool, ToolCall};
use polyglot_lib::{
    BuildReport, CompileScope, EntryUpsert, GlossaryKind, GlossaryTermUpsert, PathSandbox,
    PlainTextFormat, PolyglotConfig, SandboxMode, SearchDocType, Severity, SourceFormat,
    StoredDocumentState, TranslationOrigin, TranslationStateKind, TranslationStore,
    compile_project_for_scope_with_matchers, compute_documents_status_with_states,
    discover_source_files, find_supported_locale, format_history_timestamp, load_catalog_for_scope,
    parse_and_canonicalize_bcp47, search_supported_locales, validate_relative_path,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Maximum allowed file size written by `write_source_file` (1 MiB).
const MAX_WRITE_BYTES: usize = 1024 * 1024;
/// Maximum number of diagnostics returned to the LLM in a single `compile_project` payload.
const MAX_DIAGNOSTICS_RETURNED: usize = 60;

/// Immutable project coordinates captured when an AI turn begins.
#[derive(Debug, Clone)]
pub struct ProjectHandle {
    pub root_dir: PathBuf,
    pub config_path: PathBuf,
    pub source_format: SourceFormat,
}

impl ProjectHandle {
    pub fn new(root_dir: PathBuf, config_path: PathBuf, source_format: SourceFormat) -> Self {
        Self {
            root_dir,
            config_path,
            source_format,
        }
    }
}

/// Named project handle used when targeting multiple projects inside a workspace.
#[derive(Debug, Clone)]
pub struct NamedProjectHandle {
    pub name: String,
    pub handle: ProjectHandle,
}

/// Target scope for an AI assistant turn: either a single project or an entire workspace.
#[derive(Debug, Clone)]
pub enum ToolTarget {
    Project(ProjectHandle),
    Workspace { projects: Vec<NamedProjectHandle> },
}

/// Side effect produced by a tool call that the GUI should apply deterministically to the
/// targeted project's state on the GPUI thread.
#[derive(Debug, Clone)]
pub enum ToolUiEffect {
    /// Configuration or source files changed on disk.
    ProjectFilesChanged {
        config_path: PathBuf,
        modified_path: Option<PathBuf>,
    },
    /// Project compiled via `compile_project`.
    CompileFinished {
        config_path: PathBuf,
        config: Box<PolyglotConfig>,
        report: Box<BuildReport>,
    },
}

impl ToolUiEffect {
    pub fn config_path(&self) -> &Path {
        match self {
            Self::ProjectFilesChanged { config_path, .. }
            | Self::CompileFinished { config_path, .. } => config_path.as_path(),
        }
    }
}

/// Result returned from executing a single tool call.
#[derive(Debug, Clone)]
pub struct ToolOutcome {
    /// JSON payload sent back to the LLM in a `ToolResponse`.
    pub content: String,
    /// Whether the tool succeeded cleanly.
    pub ok: bool,
    /// Short localized summary displayed on the live tool-call card in the chat timeline.
    pub summary: String,
    /// Optional concise secondary detail line (e.g., error message or diagnostic summary).
    pub detail: Option<String>,
    /// Optional state synchronization effect for the GUI.
    pub ui_effect: Option<ToolUiEffect>,
}

/// Returns the 7 `genai::chat::Tool` definitions exposed when a project is open.
pub fn tool_definitions(format: SourceFormat) -> Vec<Tool> {
    let ext = format.extensions().first().copied().unwrap_or("mf2");
    vec![
        Tool::new("list_existing_locales")
            .with_description(
                "List the source locale, all locales currently configured in polyglot.toml, \
                 display names, and how many source files exist for each locale.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            })),
        Tool::new("list_supported_locales")
            .with_description(
                "List the curated catalog of standard BCP 47 locales supported by Polyglot \
                 (tag, English name, native name, RTL flag). Pass an optional substring `query` \
                 to filter by tag or name.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional case-insensitive filter on BCP 47 tag, English name, or native name (e.g. 'french', 'zh', 'arabic')."
                    }
                },
                "additionalProperties": false
            })),
        Tool::new("add_locale")
            .with_description(
                "Add a new canonical BCP 47 locale to polyglot.toml and scaffold its directory \
                 matching the project's source layout. Validated against the IANA Language Subtag Registry.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "locale": {
                        "type": "string",
                        "description": "BCP 47 locale tag to add (e.g. 'fr', 'es-MX', 'ja', 'zh-Hans')."
                    }
                },
                "required": ["locale"],
                "additionalProperties": false
            })),
        Tool::new("list_source_files")
            .with_description(
                "List the project's source format, source_dir, configured build targets, and \
                 relative paths of structured localization message files (.mf2/.ftl) grouped by \
                 locale. Use list_documents for plain-text documents (.md/.mdx/.txt/.rst/.adoc).",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "locale": {
                        "type": "string",
                        "description": "Optional BCP 47 locale tag to filter files to a single locale."
                    }
                },
                "additionalProperties": false
            })),
        Tool::new("read_source_file")
            .with_description(
                "Read the UTF-8 contents of a localization source file or polyglot.toml using a \
                 path relative to the project root.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": format!("Path relative to project root (e.g. 'locales/en/app.{ext}' or 'polyglot.toml').")
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            })),
        Tool::new("write_source_file")
            .with_description(format!(
                "Create or overwrite a localization source file (.{ext} inside source_dir) or \
                 polyglot.toml using a path relative to the project root. Writes are auto-applied \
                 immediately; always follow up with compile_project to verify there are no errors."
            ))
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": format!("Path relative to project root (e.g. 'locales/fr/app.{ext}').")
                    },
                    "content": {
                        "type": "string",
                        "description": "Complete UTF-8 contents to write to the file."
                    }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            })),
        Tool::new("list_documents")
            .with_description(
                "List localized plain-text documents (.md, .mdx, .txt, .rst, .adoc) grouped by \
                 locale along with each document's format, translation state (translated, \
                 untranslated, stale, missing or extra), last-translated timestamp and origin.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "locale": {
                        "type": "string",
                        "description": "Optional BCP 47 locale tag to filter documents to a single locale."
                    },
                    "states": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["translated", "untranslated", "stale", "missing", "extra"]
                        },
                        "description": "Optional list of states to filter returned documents (e.g. ['missing', 'untranslated', 'stale'])."
                    }
                },
                "additionalProperties": false
            })),
        Tool::new("read_document")
            .with_description(
                "Read a localized plain-text document (.md, .mdx, .txt, .rst, .adoc) by locale \
                 and relative path inside the locale directory (e.g. 'prompts/system.md'). \
                 Optionally returns the source-locale document alongside it for translation.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "locale": {
                        "type": "string",
                        "description": "BCP 47 locale tag (e.g. 'en', 'fr')."
                    },
                    "path": {
                        "type": "string",
                        "description": "Relative path inside the locale directory (e.g. 'prompts/system.md')."
                    },
                    "include_source": {
                        "type": "boolean",
                        "description": "When true (default for target locales), also return the source-locale document."
                    }
                },
                "required": ["locale", "path"],
                "additionalProperties": false
            })),
        Tool::new("write_document")
            .with_description(
                "Create or update a localized plain-text document (.md, .mdx, .txt, .rst, .adoc) \
                 through Polyglot's Automerge character-by-character text CRDT and materialize it \
                 to disk. Follow up with compile_project(scope: 'documents') to emit document targets.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "locale": {
                        "type": "string",
                        "description": "Target BCP 47 locale tag (e.g. 'fr', 'id')."
                    },
                    "path": {
                        "type": "string",
                        "description": "Relative path inside the locale directory (e.g. 'prompts/system.md')."
                    },
                    "content": {
                        "type": "string",
                        "description": "Complete UTF-8 contents of the localized plain-text document."
                    }
                },
                "required": ["locale", "path", "content"],
                "additionalProperties": false
            })),
        Tool::new("compile_project")
            .with_description(
                "Compile the Polyglot project from its source files, write build outputs when \
                 there are zero errors, and return structured compiler errors and warnings so you \
                 can fix any issues and re-verify. Use `scope` to compile only 'messages', only \
                 'documents', or 'all' (default).",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "enum": ["all", "messages", "documents"],
                        "description": "Optional compilation unit: 'messages' (.mf2/.ftl targets), 'documents' (plain-text document targets), or 'all' (default)."
                    }
                },
                "additionalProperties": false
            })),
        Tool::new("get_project_status")
            .with_description(
                "Return translation and compile status statistics for the project (completion \
                 percentage, total messages, translated, missing, untranslated, extra and \
                 duplicate counts, per-locale breakdown and compiler error/warning counts). \
                 Use this to check progress and iterate until target criteria are met.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            })),
        Tool::new("get_translation_diff")
            .with_description(
                "Return only the keys in a target locale that need translation attention \
                 (missing, untranslated or stale) along with old vs. new source text, current \
                 target text, translator comments, unresolved annotations and Translation Memory \
                 suggestions. Prefer this over read_source_file for token efficiency.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "locale": {
                        "type": "string",
                        "description": "Target BCP 47 locale tag (e.g. 'fr', 'id')."
                    },
                    "states": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["missing", "untranslated", "stale", "draft", "needs_review"]
                        },
                        "description": "Optional filter of translation states (defaults to missing, untranslated and stale)."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of diff items to return (default 50)."
                    },
                    "offset": {
                        "type": "integer",
                        "description": "Pagination offset (default 0)."
                    }
                },
                "required": ["locale"],
                "additionalProperties": false
            })),
        Tool::new("upsert_translations")
            .with_description(
                "Update or insert specific translation keys in a target locale directly in the \
                 Automerge + SQLite translation store and materialize the affected on-disk files. \
                 Prefer this over write_source_file to avoid rewriting entire files. Always follow \
                 up with compile_project to verify zero errors.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "locale": {
                        "type": "string",
                        "description": "Target BCP 47 locale tag."
                    },
                    "entries": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "key": { "type": "string" },
                                "body": { "type": "string" },
                                "comment": { "type": "string" },
                                "file": { "type": "string" },
                                "approved_identical": {
                                    "type": "boolean",
                                    "description": "Set to true when the natural translation in this target locale is intentionally identical to the source text (e.g. a loan word or cognate like 'Services' in French)."
                                }
                            },
                            "required": ["key", "body"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["locale", "entries"],
                "additionalProperties": false
            })),
        Tool::new("search_translation_memory")
            .with_description(
                "Search the cross-project Translation Memory (exact and fuzzy FTS5) for existing \
                 translations from the project's source locale into a target locale.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "locale": { "type": "string" },
                    "query": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["locale", "query"],
                "additionalProperties": false
            })),
        Tool::new("search_project")
            .with_description(
                "Fuzzy-search across all project messages, terms, attributes, comments and \
                 annotations with optional locale and type filtering.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "locale": { "type": "string" },
                    "doc_type": {
                        "type": "string",
                        "enum": ["message", "term", "attribute", "comment", "resource_comment", "annotation"]
                    },
                    "limit": { "type": "integer" }
                },
                "required": ["query"],
                "additionalProperties": false
            })),
        Tool::new("list_annotations")
            .with_description(
                "List review comments and translator annotations for the project, optionally \
                 filtered by key, locale or unresolved status.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "locale": { "type": "string" },
                    "only_unresolved": { "type": "boolean" }
                },
                "additionalProperties": false
            })),
        Tool::new("add_annotation")
            .with_description(
                "Attach a review comment or note to a message key (recorded in Automerge and \
                 indexed for search).",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "locale": { "type": "string" },
                    "body": { "type": "string" }
                },
                "required": ["key", "body"],
                "additionalProperties": false
            })),
        Tool::new("list_glossaries")
            .with_description(
                "List all active CAT glossaries for this project (Protected Terms, Terminology \
                 and Forbidden Terms, both project-scoped and global).",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            })),
        Tool::new("get_glossary_terms")
            .with_description(
                "Read terms and translations from a glossary by `glossary_id`, optionally filtered \
                 by substring `query`.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "glossary_id": { "type": "string" },
                    "query": { "type": "string" }
                },
                "required": ["glossary_id"],
                "additionalProperties": false
            })),
        Tool::new("create_glossary")
            .with_description(
                "Create a new CAT glossary (`protected`, `terminology` or `forbidden`) backed by \
                 Automerge + SQLite and attach it to this project.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "kind": { "type": "string", "enum": ["protected", "terminology", "forbidden"] },
                    "description": { "type": "string" },
                    "is_global": { "type": "boolean" }
                },
                "required": ["name", "kind"],
                "additionalProperties": false
            })),
        Tool::new("upsert_glossary_terms")
            .with_description(
                "Add or update terms (and optional per-locale translations, definitions or \
                 replacements) in a glossary.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "glossary_id": { "type": "string" },
                    "terms": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "term": { "type": "string" },
                                "case_sensitive": { "type": "boolean" },
                                "exact_match": { "type": "boolean" },
                                "part_of_speech": { "type": "string" },
                                "definition": { "type": "string" },
                                "notes": { "type": "string" },
                                "replacement": { "type": "string" },
                                "translations": {
                                    "type": "object",
                                    "additionalProperties": { "type": "string" }
                                }
                            },
                            "required": ["term"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["glossary_id", "terms"],
                "additionalProperties": false
            })),
        Tool::new("delete_glossary_terms")
            .with_description("Delete one or more terms by exact term text from a glossary.")
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "glossary_id": { "type": "string" },
                    "terms": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["glossary_id", "terms"],
                "additionalProperties": false
            })),
    ]
}

/// Returns the `genai::chat::Tool` definitions appropriate for `target`.
pub fn tool_definitions_for_target(target: &ToolTarget) -> Vec<Tool> {
    match target {
        ToolTarget::Project(handle) => tool_definitions(handle.source_format),
        ToolTarget::Workspace { projects, .. } => workspace_tool_definitions(projects),
    }
}

fn workspace_tool_definitions(projects: &[NamedProjectHandle]) -> Vec<Tool> {
    let names: Vec<&str> = projects.iter().map(|p| p.name.as_str()).collect();
    let project_desc = format!(
        "Target project name in this workspace. Valid projects: {}.",
        names.join(", ")
    );
    let project_prop = json!({
        "type": "string",
        "description": project_desc,
        "enum": names,
    });

    vec![
        Tool::new("list_existing_locales")
            .with_description(
                "List the source locale, all locales currently configured in a workspace project's \
                 polyglot.toml, display names, and how many source files exist for each locale.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": project_prop.clone()
                },
                "required": ["project"],
                "additionalProperties": false
            })),
        Tool::new("list_supported_locales")
            .with_description(
                "List the curated catalog of standard BCP 47 locales supported by Polyglot \
                 (tag, English name, native name, RTL flag). Pass an optional substring `query` \
                 to filter by tag or name.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional case-insensitive filter on BCP 47 tag, English name, or native name (e.g. 'french', 'zh', 'arabic')."
                    }
                },
                "additionalProperties": false
            })),
        Tool::new("add_locale")
            .with_description(
                "Add a new canonical BCP 47 locale to a workspace project's polyglot.toml and \
                 scaffold its directory matching that project's source layout.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": project_prop.clone(),
                    "locale": {
                        "type": "string",
                        "description": "BCP 47 locale tag to add (e.g. 'fr', 'es-MX', 'ja', 'zh-Hans')."
                    }
                },
                "required": ["project", "locale"],
                "additionalProperties": false
            })),
        Tool::new("list_source_files")
            .with_description(
                "List a workspace project's source format, source_dir, configured build targets, \
                 and relative paths of localization source files grouped by locale.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": project_prop.clone(),
                    "locale": {
                        "type": "string",
                        "description": "Optional BCP 47 locale tag to filter files to a single locale."
                    }
                },
                "required": ["project"],
                "additionalProperties": false
            })),
        Tool::new("read_source_file")
            .with_description(
                "Read the UTF-8 contents of a localization source file or polyglot.toml inside a \
                 workspace project using a path relative to that project's root.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": project_prop.clone(),
                    "path": {
                        "type": "string",
                        "description": "Path relative to the targeted project root (e.g. 'locales/en/app.mf2' or 'polyglot.toml')."
                    }
                },
                "required": ["project", "path"],
                "additionalProperties": false
            })),
        Tool::new("write_source_file")
            .with_description(
                "Create or overwrite a localization source file inside a workspace project's \
                 source_dir (or its polyglot.toml) using a path relative to that project's root. \
                 Always follow up with compile_project for that project to verify zero errors.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": project_prop.clone(),
                    "path": {
                        "type": "string",
                        "description": "Path relative to the targeted project root (e.g. 'locales/fr/app.mf2')."
                    },
                    "content": {
                        "type": "string",
                        "description": "Complete UTF-8 contents to write to the file."
                    }
                },
                "required": ["project", "path", "content"],
                "additionalProperties": false
            })),
        Tool::new("list_documents")
            .with_description(
                "List localized plain-text documents (.md, .mdx, .txt, .rst, .adoc) in a workspace \
                 project grouped by locale with translation states (including stale), timestamps \
                 and origins.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": project_prop,
                    "locale": {
                        "type": "string",
                        "description": "Optional BCP 47 locale tag to filter documents."
                    },
                    "states": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["translated", "untranslated", "stale", "missing", "extra"]
                        },
                        "description": "Optional list of states to filter returned documents (e.g. ['missing', 'untranslated', 'stale'])."
                    }
                },
                "required": ["project"],
                "additionalProperties": false
            })),
        Tool::new("read_document")
            .with_description(
                "Read a localized plain-text document in a workspace project by locale and relative path.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": project_prop,
                    "locale": {
                        "type": "string",
                        "description": "BCP 47 locale tag."
                    },
                    "path": {
                        "type": "string",
                        "description": "Relative path inside the locale directory (e.g. 'prompts/system.md')."
                    },
                    "include_source": {
                        "type": "boolean",
                        "description": "When true (default for target locales), also return the source-locale document."
                    }
                },
                "required": ["project", "locale", "path"],
                "additionalProperties": false
            })),
        Tool::new("write_document")
            .with_description(
                "Create or update a localized plain-text document in a workspace project via \
                 Automerge character-by-character text CRDT and materialize it to disk.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": project_prop,
                    "locale": {
                        "type": "string",
                        "description": "Target BCP 47 locale tag."
                    },
                    "path": {
                        "type": "string",
                        "description": "Relative path inside the locale directory (e.g. 'prompts/system.md')."
                    },
                    "content": {
                        "type": "string",
                        "description": "Complete UTF-8 contents of the localized document."
                    }
                },
                "required": ["project", "locale", "path", "content"],
                "additionalProperties": false
            })),
        Tool::new("compile_project")
            .with_description(
                "Compile a workspace project from its source files, write build outputs when \
                 there are zero errors, and return structured compiler errors and warnings. Use \
                 `scope` to compile 'messages', 'documents' or 'all' (default).",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": project_prop,
                    "scope": {
                        "type": "string",
                        "enum": ["all", "messages", "documents"],
                        "description": "Optional compilation unit: 'messages', 'documents' or 'all' (default)."
                    }
                },
                "required": ["project"],
                "additionalProperties": false
            })),
        Tool::new("get_project_status")
            .with_description(
                "Return translation and compile status statistics for the entire workspace \
                 (aggregated totals plus every member project) or for a single member project \
                 when `project` is specified. Includes completion percentage, total messages, \
                 translated, missing, untranslated, extra and duplicate counts, per-locale \
                 breakdown and compiler error/warning counts. Use this to iterate until target \
                 criteria are met.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "Optional workspace member project name. Omit to return aggregated status for the entire workspace and all member projects."
                    }
                },
                "additionalProperties": false
            })),
        Tool::new("get_translation_diff")
            .with_description(
                "Return only the keys in a target locale of a workspace member project that need \
                 translation attention (missing, untranslated or stale) along with source text, \
                 current target text, comments and Translation Memory suggestions.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "Workspace member project name."
                    },
                    "locale": {
                        "type": "string",
                        "description": "Target BCP 47 locale tag (e.g. 'fr', 'id')."
                    },
                    "states": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["missing", "untranslated", "stale", "draft", "needs_review"]
                        }
                    },
                    "limit": { "type": "integer" },
                    "offset": { "type": "integer" }
                },
                "required": ["project", "locale"],
                "additionalProperties": false
            })),
        Tool::new("upsert_translations")
            .with_description(
                "Update or insert specific translation keys in a target locale of a workspace \
                 member project in the Automerge + SQLite store and materialize affected files.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "Workspace member project name."
                    },
                    "locale": {
                        "type": "string",
                        "description": "Target BCP 47 locale tag."
                    },
                    "entries": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "key": { "type": "string" },
                                "body": { "type": "string" },
                                "comment": { "type": "string" },
                                "file": { "type": "string" },
                                "approved_identical": {
                                    "type": "boolean",
                                    "description": "Set to true when the natural translation in this target locale is intentionally identical to the source text (e.g. a loan word or cognate like 'Services' in French)."
                                }
                            },
                            "required": ["key", "body"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["project", "locale", "entries"],
                "additionalProperties": false
            })),
        Tool::new("list_glossaries")
            .with_description(
                "List all active CAT glossaries for a workspace member project (Protected Terms, \
                 Terminology and Forbidden Terms).",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "Workspace member project name."
                    }
                },
                "required": ["project"],
                "additionalProperties": false
            })),
        Tool::new("get_glossary_terms")
            .with_description(
                "Read terms and translations from a glossary by `glossary_id`, optionally filtered \
                 by substring `query`.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "Workspace member project name."
                    },
                    "glossary_id": { "type": "string" },
                    "query": { "type": "string" }
                },
                "required": ["project", "glossary_id"],
                "additionalProperties": false
            })),
        Tool::new("create_glossary")
            .with_description(
                "Create a new CAT glossary (`protected`, `terminology` or `forbidden`) backed by \
                 Automerge + SQLite, attach it to a workspace member project and materialize it to disk.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "Workspace member project name."
                    },
                    "name": { "type": "string" },
                    "kind": { "type": "string", "enum": ["protected", "terminology", "forbidden"] },
                    "description": { "type": "string" },
                    "is_global": { "type": "boolean" }
                },
                "required": ["project", "name", "kind"],
                "additionalProperties": false
            })),
        Tool::new("upsert_glossary_terms")
            .with_description(
                "Add or update terms (and optional per-locale translations, definitions or \
                 replacements) in a glossary and materialize it to disk.",
            )
            .with_schema(json!({
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "Workspace member project name."
                    },
                    "glossary_id": { "type": "string" },
                    "terms": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "term": { "type": "string" },
                                "definition": { "type": "string" },
                                "part_of_speech": { "type": "string" },
                                "case_sensitive": { "type": "boolean" },
                                "replacement": { "type": "string" },
                                "translations": {
                                    "type": "object",
                                    "additionalProperties": { "type": "string" }
                                }
                            },
                            "required": ["term"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["project", "glossary_id", "terms"],
                "additionalProperties": false
            })),
    ]
}

/// Formats a concise, human-friendly summary of an in-flight tool call before execution finishes.
pub fn describe_tool_call(name: &str, args: &Value) -> String {
    let base = match name {
        "list_existing_locales" => t(keys::AI_CHAT_TOOL_LISTED_LOCALES),
        "list_supported_locales" => match args.get("query").and_then(Value::as_str) {
            Some(q) if !q.trim().is_empty() => {
                format!("{} ({})", t(keys::AI_CHAT_TOOL_LISTED_SUPPORTED), q.trim())
            }
            _ => t(keys::AI_CHAT_TOOL_LISTED_SUPPORTED),
        },
        "add_locale" => {
            let loc = args.get("locale").and_then(Value::as_str).unwrap_or("…");
            tf(keys::AI_CHAT_TOOL_ADDED_LOCALE, &[("locale", loc.into())])
        }
        "list_source_files" => t(keys::AI_CHAT_TOOL_LISTED_FILES),
        "list_documents" => "Listed plain-text documents".to_string(),
        "read_document" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("…");
            let loc = args.get("locale").and_then(Value::as_str).unwrap_or("…");
            format!("Read document {loc}/{path}")
        }
        "write_document" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("…");
            let loc = args.get("locale").and_then(Value::as_str).unwrap_or("…");
            format!("Wrote document {loc}/{path}")
        }
        "read_source_file" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("…");
            tf(keys::AI_CHAT_TOOL_READ, &[("path", path.into())])
        }
        "write_source_file" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("…");
            tf(keys::AI_CHAT_TOOL_WROTE, &[("path", path.into())])
        }
        "compile_project" => match args.get("scope").and_then(Value::as_str).map(str::trim) {
            Some(s) if !s.is_empty() && !s.eq_ignore_ascii_case("all") => {
                format!("{} ({s})", t(keys::AI_CHAT_TOOL_COMPILING))
            }
            _ => t(keys::AI_CHAT_TOOL_COMPILING),
        },
        "get_project_status" => "Checked project status".to_string(),
        "get_translation_diff" => {
            let loc = args.get("locale").and_then(Value::as_str).unwrap_or("…");
            format!("Computed translation diff ({loc})")
        }
        "upsert_translations" => {
            let loc = args.get("locale").and_then(Value::as_str).unwrap_or("…");
            format!("Updated translations ({loc})")
        }
        "search_translation_memory" => "Searched translation memory".to_string(),
        "search_project" => "Searched project index".to_string(),
        "list_annotations" => "Listed annotations".to_string(),
        "add_annotation" => "Added annotation".to_string(),
        "list_glossaries" => "Listed glossaries".to_string(),
        "get_glossary_terms" => "Loaded glossary terms".to_string(),
        "create_glossary" => "Created glossary".to_string(),
        "upsert_glossary_terms" => "Updated glossary terms".to_string(),
        "delete_glossary_terms" => "Removed glossary terms".to_string(),
        other => format!("Tool `{other}`"),
    };
    if let Some(proj) = args
        .get("project")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        format!("[{}] {base}", proj.trim())
    } else {
        base
    }
}

/// Executes a single `genai::chat::ToolCall` within `target`'s sandbox (single project or workspace).
pub async fn execute_tool_for_target(target: &ToolTarget, call: &ToolCall) -> ToolOutcome {
    match target {
        ToolTarget::Project(handle) => execute_tool(handle, call).await,
        ToolTarget::Workspace { projects } => {
            if call.fn_name == "list_supported_locales" {
                return tool_list_supported_locales(&call.fn_arguments);
            }
            if call.fn_name == "get_project_status" {
                let has_project = call
                    .fn_arguments
                    .get("project")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                if !has_project {
                    return tool_get_workspace_status(projects);
                }
            }
            let Some(resolved) = resolve_workspace_project(projects, &call.fn_arguments) else {
                let valid: Vec<&str> = projects.iter().map(|p| p.name.as_str()).collect();
                return error_outcome(
                    describe_tool_call(&call.fn_name, &call.fn_arguments),
                    format!(
                        "Missing or unknown `project` parameter. Valid workspace projects: {}",
                        valid.join(", ")
                    ),
                );
            };
            let mut outcome = execute_tool(&resolved.handle, call).await;
            outcome.summary = format!("[{}] {}", resolved.name, outcome.summary);
            outcome
        }
    }
}

fn resolve_workspace_project<'a>(
    projects: &'a [NamedProjectHandle],
    args: &Value,
) -> Option<&'a NamedProjectHandle> {
    let raw = args.get("project").and_then(Value::as_str)?.trim();
    if raw.is_empty() {
        return None;
    }
    projects
        .iter()
        .find(|p| p.name == raw)
        .or_else(|| projects.iter().find(|p| p.name.eq_ignore_ascii_case(raw)))
        .or_else(|| {
            projects.iter().find(|p| {
                p.handle
                    .root_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|dir| dir.eq_ignore_ascii_case(raw))
            })
        })
}

/// Executes a single `genai::chat::ToolCall` within `handle`'s sandbox.
pub async fn execute_tool(handle: &ProjectHandle, call: &ToolCall) -> ToolOutcome {
    match call.fn_name.as_str() {
        "list_existing_locales" => tool_list_existing_locales(handle),
        "list_supported_locales" => tool_list_supported_locales(&call.fn_arguments),
        "add_locale" => tool_add_locale(handle, &call.fn_arguments),
        "list_source_files" => tool_list_source_files(handle, &call.fn_arguments),
        "list_documents" => tool_list_documents(handle, &call.fn_arguments),
        "read_document" => tool_read_document(handle, &call.fn_arguments),
        "write_document" => tool_write_document(handle, &call.fn_arguments),
        "read_source_file" => tool_read_source_file(handle, &call.fn_arguments),
        "write_source_file" => tool_write_source_file(handle, &call.fn_arguments),
        "compile_project" => tool_compile_project(handle, &call.fn_arguments).await,
        "get_project_status" => tool_get_project_status(handle),
        "get_translation_diff" => tool_get_translation_diff(handle, &call.fn_arguments),
        "upsert_translations" => tool_upsert_translations(handle, &call.fn_arguments),
        "search_translation_memory" => tool_search_tm(handle, &call.fn_arguments),
        "search_project" => tool_search_project(handle, &call.fn_arguments),
        "list_annotations" => tool_list_annotations(handle, &call.fn_arguments),
        "add_annotation" => tool_add_annotation(handle, &call.fn_arguments),
        "list_glossaries" => tool_list_glossaries(handle),
        "get_glossary_terms" => tool_get_glossary_terms(handle, &call.fn_arguments),
        "create_glossary" => tool_create_glossary(handle, &call.fn_arguments),
        "upsert_glossary_terms" => tool_upsert_glossary_terms(handle, &call.fn_arguments),
        "delete_glossary_terms" => tool_delete_glossary_terms(handle, &call.fn_arguments),
        other => error_outcome(
            format!("Unknown tool `{other}`"),
            format!("Unknown tool '{other}'"),
        ),
    }
}

fn error_outcome(summary: impl Into<String>, err: impl Into<String>) -> ToolOutcome {
    let err_str = err.into();
    ToolOutcome {
        content: json!({ "error": err_str }).to_string(),
        ok: false,
        summary: summary.into(),
        detail: Some(err_str),
        ui_effect: None,
    }
}

struct ComputedProjectStatus {
    project_name: String,
    summary: polyglot_lib::ProjectStatusSummary,
    error_count: usize,
    warning_count: usize,
}

fn compute_handle_status(handle: &ProjectHandle) -> Result<ComputedProjectStatus, String> {
    let mut store = TranslationStore::open_default().ok();
    let (protected, mut terminology_identical, approved_identical, stale_entries) =
        match store.as_ref() {
            Some(s) => (
                s.protected_term_matcher_for_project(&handle.root_dir)
                    .unwrap_or_default(),
                s.terminology_identical_matcher_for_project(&handle.root_dir)
                    .unwrap_or_default(),
                s.list_approved_identical(&handle.root_dir)
                    .map(polyglot_lib::ApprovedIdenticalMatcher::from_map)
                    .unwrap_or_default(),
                s.list_stale_entries(&handle.root_dir)
                    .map(polyglot_lib::StaleEntriesMatcher::from_set)
                    .unwrap_or_default(),
            ),
            None => (
                polyglot_lib::ProtectedTermMatcher::default(),
                polyglot_lib::TerminologyIdenticalMatcher::default(),
                polyglot_lib::ApprovedIdenticalMatcher::default(),
                polyglot_lib::StaleEntriesMatcher::default(),
            ),
        };
    if let Ok(cfg_hint) = PolyglotConfig::load(&handle.config_path)
        && let Ok(disk_terms) =
            polyglot_lib::load_terminology_identical_from_disk(&handle.root_dir, &cfg_hint, None)
    {
        terminology_identical.extend(disk_terms);
    }
    let (_root, config, mut report) = compile_project_for_scope_with_matchers(
        &handle.config_path,
        None,
        CompileScope::All,
        &protected,
        &terminology_identical,
        &approved_identical,
        &stale_entries,
    )
    .map_err(|err| format!("Failed to compile project for status: {err}"))?;
    if let Some(ref mut store) = store
        && let Ok(sync) = store.sync_project_from_disk(&handle.root_dir, &config)
        && let Ok(doc_states) = store.load_document_states(sync.project_id)
        && let Ok(doc_cat) =
            load_catalog_for_scope(&handle.root_dir, &config, CompileScope::Documents)
    {
        report.status.documents = compute_documents_status_with_states(&doc_cat, &doc_states);
    }
    Ok(ComputedProjectStatus {
        project_name: config.project.name,
        error_count: report.error_count(),
        warning_count: report.warning_count(),
        summary: report.status,
    })
}

fn project_status_to_json(st: &ComputedProjectStatus) -> Value {
    let s = &st.summary;
    let locales: Vec<Value> = s
        .locales
        .iter()
        .map(|loc| {
            json!({
                "locale": loc.locale,
                "is_source": loc.is_source,
                "completion_percent": loc.completion_percent(),
                "total_source_keys": loc.total_source_keys,
                "translated_count": loc.translated_count,
                "protected_count": loc.protected_count,
                "missing_count": loc.missing_count,
                "untranslated_count": loc.untranslated_count,
                "extra_count": loc.extra_count,
                "duplicate_count": loc.duplicate_count,
            })
        })
        .collect();
    let doc_locales: Vec<Value> = s
        .documents
        .locales
        .iter()
        .map(|loc| {
            json!({
                "locale": loc.locale,
                "is_source": loc.is_source,
                "completion_percent": loc.completion_percent(),
                "total_source_documents": loc.total_source_documents,
                "translated_count": loc.translated_count,
                "untranslated_count": loc.untranslated_count,
                "stale_count": loc.stale_count,
                "missing_count": loc.missing_count,
                "extra_count": loc.extra_count,
            })
        })
        .collect();
    json!({
        "project": st.project_name,
        "source_locale": s.source_locale,
        "target_locales": s.target_locales,
        "overall_completion_percent": s.overall_completion_percent(),
        "total_messages": s.total_messages,
        "total_translated": s.total_translated,
        "total_protected": s.total_protected,
        "total_missing_keys": s.total_missing_keys,
        "total_untranslated": s.total_untranslated,
        "total_extra_keys": s.total_extra_keys,
        "documents": {
            "total_source_documents": s.documents.total_source_documents,
            "locales": doc_locales,
        },
        "total_duplicate_keys": s.total_duplicate_keys,
        "error_count": st.error_count,
        "warning_count": st.warning_count,
        "locales": locales,
    })
}

fn tool_get_project_status(handle: &ProjectHandle) -> ToolOutcome {
    let summary = "Checked project status".to_string();
    match compute_handle_status(handle) {
        Ok(st) => {
            let pct = st
                .summary
                .overall_completion_percent()
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| "n/a".to_string());
            let detail = format!(
                "{pct} · {} missing · {} untranslated · {} errors",
                st.summary.total_missing_keys, st.summary.total_untranslated, st.error_count
            );
            ToolOutcome {
                content: project_status_to_json(&st).to_string(),
                ok: true,
                summary,
                detail: Some(detail),
                ui_effect: None,
            }
        }
        Err(err) => error_outcome(summary, err),
    }
}

fn tool_get_workspace_status(projects: &[NamedProjectHandle]) -> ToolOutcome {
    let summary = "Checked workspace status".to_string();
    let mut project_values = Vec::with_capacity(projects.len());
    let mut total_messages = 0usize;
    let mut total_translated = 0usize;
    let mut total_protected = 0usize;
    let mut total_slots = 0usize;
    let mut total_missing_keys = 0usize;
    let mut total_untranslated = 0usize;
    let mut total_extra_keys = 0usize;
    let mut total_duplicate_keys = 0usize;
    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;

    for member in projects {
        match compute_handle_status(&member.handle) {
            Ok(st) => {
                total_messages += st.summary.total_messages;
                total_translated += st.summary.total_translated;
                total_protected += st.summary.total_protected;
                total_slots += st.summary.total_messages * st.summary.target_locales.len();
                total_missing_keys += st.summary.total_missing_keys;
                total_untranslated += st.summary.total_untranslated;
                total_extra_keys += st.summary.total_extra_keys;
                total_duplicate_keys += st.summary.total_duplicate_keys;
                total_errors += st.error_count;
                total_warnings += st.warning_count;
                project_values.push(project_status_to_json(&st));
            }
            Err(err) => {
                project_values.push(json!({
                    "project": member.name,
                    "error": err,
                }));
            }
        }
    }

    let overall_completion_percent = ((total_translated + total_protected) * 100)
        .checked_div(total_slots)
        .map(|pct| pct.min(100) as u8);
    let pct_str = overall_completion_percent
        .map(|p| format!("{p}%"))
        .unwrap_or_else(|| "n/a".to_string());
    let detail = format!(
        "{} projects · {pct_str} · {total_missing_keys} missing · {total_untranslated} untranslated · {total_errors} errors",
        projects.len()
    );
    let payload = json!({
        "project_count": projects.len(),
        "overall_completion_percent": overall_completion_percent,
        "total_messages": total_messages,
        "total_translated": total_translated,
        "total_protected": total_protected,
        "total_missing_keys": total_missing_keys,
        "total_untranslated": total_untranslated,
        "total_extra_keys": total_extra_keys,
        "total_duplicate_keys": total_duplicate_keys,
        "total_errors": total_errors,
        "total_warnings": total_warnings,
        "projects": project_values,
    });
    ToolOutcome {
        content: payload.to_string(),
        ok: true,
        summary,
        detail: Some(detail),
        ui_effect: None,
    }
}

fn tool_list_existing_locales(handle: &ProjectHandle) -> ToolOutcome {
    let summary = t(keys::AI_CHAT_TOOL_LISTED_LOCALES);
    let config = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => return error_outcome(summary, format!("Failed to load polyglot.toml: {err}")),
    };
    let discovered = match discover_source_files(&handle.root_dir, &config) {
        Ok(d) => d,
        Err(err) => {
            return error_outcome(summary, format!("Failed to discover source files: {err}"));
        }
    };

    let locales_json: Vec<Value> = discovered
        .iter()
        .map(|(lang_id, files)| {
            let tag = lang_id.to_string();
            let meta = find_supported_locale(&tag);
            json!({
                "locale": tag,
                "is_source_locale": tag.eq_ignore_ascii_case(&config.project.source_locale),
                "english_name": meta.map(|m| m.english_name),
                "native_name": meta.map(|m| m.native_name),
                "rtl": meta.map(|m| m.rtl),
                "file_count": files.len(),
            })
        })
        .collect();

    let count = locales_json.len();
    let payload = json!({
        "project": config.project.name,
        "source_format": format!("{:?}", config.project.source_format),
        "source_locale": config.project.source_locale,
        "locales": locales_json,
    });

    ToolOutcome {
        content: payload.to_string(),
        ok: true,
        summary: format!("{summary} ({count})"),
        detail: None,
        ui_effect: None,
    }
}

fn tool_list_supported_locales(args: &Value) -> ToolOutcome {
    let query = args.get("query").and_then(Value::as_str);
    let matches = search_supported_locales(query);
    let count = matches.len();
    let payload = json!({
        "standard": "BCP 47 (IANA Language Subtag Registry via fy-bcp47)",
        "query": query,
        "count": count,
        "note": "Any valid IANA-registered BCP 47 tag is accepted by add_locale, including regional or script variants beyond this curated list.",
        "locales": matches,
    });

    let base = t(keys::AI_CHAT_TOOL_LISTED_SUPPORTED);
    let summary = match query.map(str::trim).filter(|q| !q.is_empty()) {
        Some(q) => format!("{base} ({q}: {count})"),
        None => format!("{base} ({count})"),
    };

    ToolOutcome {
        content: payload.to_string(),
        ok: true,
        summary,
        detail: None,
        ui_effect: None,
    }
}

fn tool_add_locale(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let Some(raw_locale) = args.get("locale").and_then(Value::as_str) else {
        return error_outcome(
            "Add locale failed",
            "Missing required string argument 'locale'",
        );
    };

    let canonical = match parse_and_canonicalize_bcp47(raw_locale) {
        Ok(tag) => tag,
        Err(err) => {
            return error_outcome(
                tf(
                    keys::AI_CHAT_TOOL_ADDED_LOCALE,
                    &[("locale", raw_locale.into())],
                ),
                err.to_string(),
            );
        }
    };

    let summary = tf(
        keys::AI_CHAT_TOOL_ADDED_LOCALE,
        &[("locale", canonical.as_str().into())],
    );

    let mut config = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => return error_outcome(summary, format!("Failed to load polyglot.toml: {err}")),
    };

    let already_present = config
        .project
        .locales
        .iter()
        .any(|l| l.eq_ignore_ascii_case(&canonical));

    let sandbox = match PathSandbox::new(&handle.root_dir) {
        Ok(sb) => sb,
        Err(err) => return error_outcome(summary, err.to_string()),
    };
    let safe_config_path = match sandbox.ensure_within_root(&handle.config_path, SandboxMode::Write)
    {
        Ok(p) => p,
        Err(err) => return error_outcome(summary, err.to_string()),
    };

    if !already_present {
        config.project.locales.push(canonical.clone());
        if let Err(err) = config.normalize_and_validate() {
            return error_outcome(
                summary,
                format!("Invalid configuration after adding locale: {err}"),
            );
        }
        let serialized = match config.to_toml_string() {
            Ok(s) => s,
            Err(err) => {
                return error_outcome(summary, format!("Failed to serialize polyglot.toml: {err}"));
            }
        };
        if let Err(err) = std::fs::write(&safe_config_path, serialized) {
            return error_outcome(summary, format!("Failed to write polyglot.toml: {err}"));
        }
    }

    // Mirror the source locale's file layout so the agent knows exact target paths to write.
    let expected_files = compute_expected_locale_files(handle, &config, &canonical);

    // Ensure directory exists when the project uses directory-per-locale layout.
    let source_root = handle.root_dir.join(&config.project.source_dir);
    let uses_single_file = expected_files.iter().all(|rel| {
        Path::new(rel)
            .parent()
            .is_some_and(|p| handle.root_dir.join(p) == source_root)
    });
    if !uses_single_file {
        let loc_dir = source_root.join(&canonical);
        let safe_loc_dir = match sandbox.ensure_within_root(&loc_dir, SandboxMode::Write) {
            Ok(p) => p,
            Err(err) => return error_outcome(summary, err.to_string()),
        };
        if let Err(err) = std::fs::create_dir_all(&safe_loc_dir) {
            return error_outcome(summary, format!("Failed to create locale directory: {err}"));
        }
    }

    let meta = find_supported_locale(&canonical);
    let payload = json!({
        "ok": true,
        "locale": canonical,
        "already_present": already_present,
        "english_name": meta.map(|m| m.english_name),
        "native_name": meta.map(|m| m.native_name),
        "rtl": meta.map(|m| m.rtl),
        "expected_files": expected_files,
    });

    ToolOutcome {
        content: payload.to_string(),
        ok: true,
        summary,
        detail: if already_present {
            Some("Already configured in polyglot.toml".to_string())
        } else {
            None
        },
        ui_effect: Some(ToolUiEffect::ProjectFilesChanged {
            config_path: handle.config_path.clone(),
            modified_path: Some(handle.config_path.clone()),
        }),
    }
}

fn compute_expected_locale_files(
    handle: &ProjectHandle,
    config: &PolyglotConfig,
    new_locale: &str,
) -> Vec<String> {
    let ext = config
        .project
        .source_format
        .extensions()
        .first()
        .copied()
        .unwrap_or("mf2");
    let source_root = handle.root_dir.join(&config.project.source_dir);
    let source_loc = &config.project.source_locale;

    if let Ok(discovered) = discover_source_files(&handle.root_dir, config)
        && let Some((_, src_files)) = discovered
            .iter()
            .find(|(loc, _)| loc.to_string().eq_ignore_ascii_case(source_loc))
        && !src_files.is_empty()
    {
        let mut expected = Vec::with_capacity(src_files.len());
        let src_loc_dir = source_root.join(source_loc);
        for file in src_files {
            if let Ok(under_loc) = file.strip_prefix(&src_loc_dir) {
                let target = config.project.source_dir.join(new_locale).join(under_loc);
                expected.push(display_rel_path(&target));
            } else {
                let target = config
                    .project
                    .source_dir
                    .join(format!("{new_locale}.{ext}"));
                expected.push(display_rel_path(&target));
            }
        }
        return expected;
    }

    vec![display_rel_path(
        &config
            .project
            .source_dir
            .join(new_locale)
            .join(format!("messages.{ext}")),
    )]
}

fn tool_list_source_files(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = t(keys::AI_CHAT_TOOL_LISTED_FILES);
    let filter_locale = args
        .get("locale")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let config = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => return error_outcome(summary, format!("Failed to load polyglot.toml: {err}")),
    };
    let discovered = match discover_source_files(&handle.root_dir, &config) {
        Ok(d) => d,
        Err(err) => {
            return error_outcome(summary, format!("Failed to discover source files: {err}"));
        }
    };

    let mut total_files = 0usize;
    let mut by_locale = serde_json::Map::new();
    for (lang_id, files) in discovered {
        let loc_str = lang_id.to_string();
        if let Some(filter) = filter_locale
            && !loc_str.eq_ignore_ascii_case(filter)
        {
            continue;
        }
        let rels: Vec<String> = files
            .iter()
            .map(|p| {
                let rel = p.strip_prefix(&handle.root_dir).unwrap_or(p);
                display_rel_path(rel)
            })
            .collect();
        total_files += rels.len();
        by_locale.insert(loc_str, json!(rels));
    }

    let targets: Vec<Value> = config
        .targets
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "format": t.format.display_name(),
                "output": display_rel_path(&t.output),
            })
        })
        .collect();

    let payload = json!({
        "project": config.project.name,
        "source_format": format!("{:?}", config.project.source_format),
        "extensions": config.project.source_format.extensions(),
        "source_locale": config.project.source_locale,
        "source_dir": display_rel_path(&config.project.source_dir),
        "targets": targets,
        "files_by_locale": by_locale,
    });

    ToolOutcome {
        content: payload.to_string(),
        ok: true,
        summary: format!("{summary} ({total_files})"),
        detail: None,
        ui_effect: None,
    }
}

fn tool_read_source_file(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
        return error_outcome(
            "Read file failed",
            "Missing required string argument 'path'",
        );
    };
    let summary = tf(keys::AI_CHAT_TOOL_READ, &[("path", raw_path.into())]);

    let config = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => return error_outcome(summary, format!("Failed to load polyglot.toml: {err}")),
    };

    let full_path = match resolve_sandboxed_read_path(handle, &config, raw_path) {
        Ok(p) => p,
        Err(err) => return error_outcome(summary, err),
    };

    match std::fs::read_to_string(&full_path) {
        Ok(content) => {
            let lines = content.lines().count();
            let payload = json!({
                "path": raw_path,
                "lines": lines,
                "content": content,
            });
            ToolOutcome {
                content: payload.to_string(),
                ok: true,
                summary,
                detail: None,
                ui_effect: None,
            }
        }
        Err(err) => error_outcome(summary, format!("Failed to read '{raw_path}': {err}")),
    }
}

fn tool_write_source_file(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
        return error_outcome(
            "Write file failed",
            "Missing required string argument 'path'",
        );
    };
    let Some(content) = args.get("content").and_then(Value::as_str) else {
        return error_outcome(
            tf(keys::AI_CHAT_TOOL_WROTE, &[("path", raw_path.into())]),
            "Missing required string argument 'content'",
        );
    };
    let summary = tf(keys::AI_CHAT_TOOL_WROTE, &[("path", raw_path.into())]);

    if content.len() > MAX_WRITE_BYTES {
        return error_outcome(
            summary,
            format!(
                "Content exceeds maximum allowed size of {} bytes",
                MAX_WRITE_BYTES
            ),
        );
    }

    let config = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => return error_outcome(summary, format!("Failed to load polyglot.toml: {err}")),
    };

    let (full_path, is_config) = match resolve_sandboxed_write_path(handle, &config, raw_path) {
        Ok(res) => res,
        Err(err) => return error_outcome(summary, err),
    };

    // Validate polyglot.toml syntax, semantics and path containment before writing to disk.
    if is_config {
        let parsed = match PolyglotConfig::from_toml_str(content, &full_path) {
            Ok(c) => c,
            Err(err) => {
                return error_outcome(
                    summary,
                    format!("Refused to write invalid polyglot.toml: {err}"),
                );
            }
        };
        let sandbox = match PathSandbox::new(&handle.root_dir) {
            Ok(sb) => sb,
            Err(err) => return error_outcome(summary, err.to_string()),
        };
        if let Err(err) = sandbox.validate_config_paths(&parsed) {
            return error_outcome(
                summary,
                format!("Refused to write polyglot.toml with out-of-project path: {err}"),
            );
        }
    }

    if let Some(parent) = full_path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        return error_outcome(summary, format!("Failed to create parent directory: {err}"));
    }

    if let Err(err) = std::fs::write(&full_path, content) {
        return error_outcome(summary, format!("Failed to write '{raw_path}': {err}"));
    }

    let sync_warning = sync_project_db_after_write(handle, raw_path);

    let mut payload = json!({
        "ok": true,
        "path": raw_path,
        "bytes": content.len(),
        "lines": content.lines().count(),
    });
    if let Some(warning) = sync_warning
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("sync_warning".to_string(), json!(warning));
    }

    ToolOutcome {
        content: payload.to_string(),
        ok: true,
        summary,
        detail: None,
        ui_effect: Some(ToolUiEffect::ProjectFilesChanged {
            config_path: handle.config_path.clone(),
            modified_path: Some(full_path),
        }),
    }
}

fn sync_project_db_after_write(handle: &ProjectHandle, raw_path: &str) -> Option<String> {
    let err = match PolyglotConfig::load(&handle.config_path) {
        Ok(config) => match TranslationStore::open_default() {
            Ok(mut store) => store
                .sync_project_from_disk_fresh(&handle.root_dir, &config)
                .err()
                .map(|e| ("sync project database", e.to_string())),
            Err(e) => Some(("open translation database", e.to_string())),
        },
        Err(e) => Some(("reload polyglot.toml", e.to_string())),
    };
    if let Some((stage, message)) = err {
        tracing::warn!(
            path = %raw_path,
            stage,
            error = %message,
            "failed to {stage} after write_source_file"
        );
        return Some(message);
    }
    None
}

async fn tool_compile_project(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let scope = match args.get("scope").and_then(Value::as_str) {
        Some(raw) => match CompileScope::parse(raw) {
            Some(s) => s,
            None => {
                return error_outcome(
                    t(keys::AI_CHAT_TOOL_COMPILING),
                    format!("Invalid scope '{raw}'. Expected 'all', 'messages' or 'documents'."),
                );
            }
        },
        None => CompileScope::All,
    };
    let config_for_sandbox = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => {
            return error_outcome(
                t(keys::AI_CHAT_TOOL_COMPILING),
                format!("Failed to load polyglot.toml: {err}"),
            );
        }
    };
    let sandbox = match PathSandbox::new(&handle.root_dir) {
        Ok(sb) => sb,
        Err(err) => return error_outcome(t(keys::AI_CHAT_TOOL_COMPILING), err.to_string()),
    };
    if let Err(err) = sandbox.validate_config_paths(&config_for_sandbox) {
        return error_outcome(
            t(keys::AI_CHAT_TOOL_COMPILING),
            format!("Refused to compile project with out-of-project path in polyglot.toml: {err}"),
        );
    }
    match compile_and_write_for_scope_without_lock_async(handle.config_path.clone(), scope, true)
        .await
    {
        Ok((config, report)) => {
            let errors = report.error_count();
            let warnings = report.warning_count();
            let mut diags: Vec<_> = report.all_diagnostics().collect();
            // Sort errors before warnings so truncation never hides compile errors.
            diags.sort_by_key(|d| match d.severity {
                Severity::Error => 0u8,
                Severity::Warning => 1u8,
            });
            let total_diags = diags.len();
            let truncated = total_diags.saturating_sub(MAX_DIAGNOSTICS_RETURNED);

            let diag_json: Vec<Value> = diags
                .into_iter()
                .take(MAX_DIAGNOSTICS_RETURNED)
                .map(|d| {
                    let rel_file = d.file.as_ref().map(|f| {
                        let stripped = f.strip_prefix(&handle.root_dir).unwrap_or(f);
                        display_rel_path(stripped)
                    });
                    json!({
                        "severity": match d.severity {
                            Severity::Error => "error",
                            Severity::Warning => "warning",
                        },
                        "code": d.code.as_str(),
                        "target_id": d.target_id,
                        "locale": d.locale,
                        "message_id": d.message_id,
                        "file": rel_file,
                        "line": d.line,
                        "column": d.column,
                        "message": d.message,
                    })
                })
                .collect();

            let payload = json!({
                "ok": errors == 0,
                "scope": scope.as_str(),
                "errors": errors,
                "warnings": warnings,
                "diagnostics": diag_json,
                "truncated": truncated,
            });

            let summary = if errors == 0 && warnings == 0 {
                t(keys::AI_CHAT_TOOL_COMPILED_CLEAN)
            } else {
                let err_label = tf(keys::DIAGNOSTICS_ERROR_COUNT, &[("count", errors.into())]);
                let warn_label = tf(
                    keys::DIAGNOSTICS_WARNING_COUNT,
                    &[("count", warnings.into())],
                );
                let key = if errors == 0 {
                    keys::AI_CHAT_TOOL_COMPILED
                } else {
                    keys::AI_CHAT_TOOL_COMPILE_FAILED
                };
                tf(
                    key,
                    &[
                        ("errors", err_label.into()),
                        ("warnings", warn_label.into()),
                    ],
                )
            };

            ToolOutcome {
                content: payload.to_string(),
                ok: errors == 0,
                summary,
                detail: None,
                ui_effect: Some(ToolUiEffect::CompileFinished {
                    config_path: handle.config_path.clone(),
                    config: Box::new(config),
                    report: Box::new(report),
                }),
            }
        }
        Err(err) => error_outcome(
            t(keys::AI_CHAT_TOOL_COMPILING),
            format!("Compilation failed: {err}"),
        ),
    }
}

fn open_synced_store(
    handle: &ProjectHandle,
) -> Result<(PolyglotConfig, TranslationStore, i64), String> {
    let config = PolyglotConfig::load(&handle.config_path)
        .map_err(|e| format!("Failed to load polyglot.toml: {e}"))?;
    let mut store = TranslationStore::open_default()
        .map_err(|e| format!("Failed to open translation database: {e}"))?;
    let sync = store
        .sync_project_from_disk_fresh(&handle.root_dir, &config)
        .map_err(|e| format!("Failed to sync project to database: {e}"))?;
    Ok((config, store, sync.project_id))
}

fn resolve_configured_locale(config: &PolyglotConfig, raw_locale: &str) -> Result<String, String> {
    let trimmed = raw_locale.trim();
    if trimmed.is_empty() {
        return Err("Parameter `locale` must not be empty".to_string());
    }
    let matched = config
        .project
        .locales
        .iter()
        .find(|loc| loc.eq_ignore_ascii_case(trimmed));
    let Some(configured) = matched else {
        return Err(format!(
            "Locale '{trimmed}' is not configured in polyglot.toml (configured locales: {})",
            config.project.locales.join(", ")
        ));
    };
    let canonical = polyglot_lib::find_supported_locale(configured)
        .map(|info| info.tag.to_string())
        .unwrap_or_else(|| configured.clone());
    Ok(canonical)
}

fn parse_diff_states_arg(args: &Value) -> Result<Option<Vec<TranslationStateKind>>, String> {
    let Some(raw) = args.get("states") else {
        return Ok(None);
    };
    let Some(arr) = raw.as_array() else {
        return Err("Parameter `states` must be an array of state strings".to_string());
    };
    let mut out = Vec::with_capacity(arr.len());
    let mut invalid = Vec::new();
    for item in arr {
        let Some(s) = item.as_str() else {
            invalid.push(item.to_string());
            continue;
        };
        match TranslationStateKind::parse(s) {
            Some(kind) => out.push(kind),
            None => invalid.push(s.to_string()),
        }
    }
    if !invalid.is_empty() {
        return Err(format!(
            "Invalid `states` value(s): {} (allowed: missing, untranslated, stale, draft, needs_review)",
            invalid.join(", ")
        ));
    }
    Ok(Some(out))
}

fn tool_get_translation_diff(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let Some(raw_locale) = args.get("locale").and_then(Value::as_str).map(str::trim) else {
        return error_outcome("Translation diff", "Missing required parameter `locale`");
    };
    let summary = format!("Computed translation diff ({raw_locale})");
    let states = match parse_diff_states_arg(args) {
        Ok(s) => s,
        Err(err) => return error_outcome(summary, err),
    };
    let config = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => {
            return error_outcome(summary, format!("Failed to load polyglot.toml: {err}"));
        }
    };
    let locale = match resolve_configured_locale(&config, raw_locale) {
        Ok(loc) => loc,
        Err(err) => return error_outcome(summary, err),
    };
    if locale.eq_ignore_ascii_case(&config.project.source_locale) {
        return error_outcome(
            summary,
            format!("Locale '{locale}' is the project source locale; pass a target locale instead"),
        );
    }
    let (_, store, project_id) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    let summary = format!("Computed translation diff ({locale})");
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(50);
    let offset = args
        .get("offset")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(0);

    match store.compute_semantic_diff(project_id, &locale, states.as_deref(), limit, offset) {
        Ok(report) => ToolOutcome {
            content: serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_string()),
            ok: true,
            summary,
            detail: Some(format!(
                "{} missing, {} untranslated, {} stale",
                report.missing_count, report.untranslated_count, report.stale_count
            )),
            ui_effect: None,
        },
        Err(err) => error_outcome(summary, format!("Failed to compute diff: {err}")),
    }
}

fn tool_upsert_translations(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let Some(raw_locale) = args.get("locale").and_then(Value::as_str).map(str::trim) else {
        return error_outcome("Upsert translations", "Missing required parameter `locale`");
    };
    let summary = format!("Updated translations ({raw_locale})");
    let Some(entries_val) = args.get("entries") else {
        return error_outcome(summary, "Missing required parameter `entries`");
    };
    let updates: Vec<EntryUpsert> = match serde_json::from_value(entries_val.clone()) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, format!("Invalid `entries` payload: {err}")),
    };
    let (config, mut store, _) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    let locale = match resolve_configured_locale(&config, raw_locale) {
        Ok(loc) => loc,
        Err(err) => return error_outcome(summary, err),
    };
    let summary = format!("Updated translations ({locale})");
    if let Err(err) = validate_upsert_entry_files(handle, &config, &locale, &updates) {
        return error_outcome(summary, err);
    }

    match store.upsert_entries(
        &handle.root_dir,
        &config,
        &locale,
        &updates,
        TranslationOrigin::Ai,
        Some("ai-assistant"),
        Some(&format!("AI updated {} key(s) in {locale}", updates.len())),
    ) {
        Ok(written) => {
            let modified_path = written.first().cloned();
            let rel_paths: Vec<String> = written
                .iter()
                .map(|p| display_rel_path(p.strip_prefix(&handle.root_dir).unwrap_or(p)))
                .collect();
            let payload = json!({
                "ok": true,
                "locale": locale,
                "updated_count": updates.len(),
                "materialized_files": rel_paths,
            });
            ToolOutcome {
                content: payload.to_string(),
                ok: true,
                summary,
                detail: Some(format!("{} key(s) saved", updates.len())),
                ui_effect: Some(ToolUiEffect::ProjectFilesChanged {
                    config_path: handle.config_path.clone(),
                    modified_path,
                }),
            }
        }
        Err(err) => error_outcome(summary, format!("Failed to upsert translations: {err}")),
    }
}

fn tool_search_tm(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = "Searched translation memory".to_string();
    let Some(locale) = args.get("locale").and_then(Value::as_str).map(str::trim) else {
        return error_outcome(summary, "Missing required parameter `locale`");
    };
    let Some(query) = args.get("query").and_then(Value::as_str) else {
        return error_outcome(summary, "Missing required parameter `query`");
    };
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(10);
    let (config, store, _) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    match store.lookup_tm_fuzzy(
        &config.project.source_locale,
        locale,
        config.project.source_format,
        query,
        limit,
    ) {
        Ok(matches) => ToolOutcome {
            content: json!({ "matches": matches }).to_string(),
            ok: true,
            summary,
            detail: None,
            ui_effect: None,
        },
        Err(err) => error_outcome(summary, format!("TM search failed: {err}")),
    }
}

fn tool_search_project(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = "Searched project index".to_string();
    let Some(query) = args.get("query").and_then(Value::as_str) else {
        return error_outcome(summary, "Missing required parameter `query`");
    };
    let locale = args.get("locale").and_then(Value::as_str);
    let doc_type = args
        .get("doc_type")
        .and_then(Value::as_str)
        .and_then(SearchDocType::parse);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(25);
    let (_, store, project_id) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    match store.search_project(project_id, query, locale, doc_type, limit) {
        Ok(hits) => ToolOutcome {
            content: json!({ "hits": hits }).to_string(),
            ok: true,
            summary,
            detail: None,
            ui_effect: None,
        },
        Err(err) => error_outcome(summary, format!("Search failed: {err}")),
    }
}

fn tool_list_annotations(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = "Listed annotations".to_string();
    let key = args.get("key").and_then(Value::as_str);
    let locale = args.get("locale").and_then(Value::as_str);
    let only_unresolved = args
        .get("only_unresolved")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (_, store, project_id) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    match store.list_annotations(project_id, key, locale, only_unresolved) {
        Ok(annotations) => ToolOutcome {
            content: json!({ "annotations": annotations }).to_string(),
            ok: true,
            summary,
            detail: None,
            ui_effect: None,
        },
        Err(err) => error_outcome(summary, format!("Failed to list annotations: {err}")),
    }
}

fn tool_add_annotation(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = "Added annotation".to_string();
    let Some(key) = args.get("key").and_then(Value::as_str) else {
        return error_outcome(summary, "Missing required parameter `key`");
    };
    let Some(body) = args.get("body").and_then(Value::as_str) else {
        return error_outcome(summary, "Missing required parameter `body`");
    };
    let locale = args.get("locale").and_then(Value::as_str);
    let (config, mut store, project_id) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    match store.add_annotation(
        project_id,
        config.project.source_format,
        &config.project.source_locale,
        locale,
        key,
        None,
        Some("ai-assistant"),
        body,
    ) {
        Ok(ann) => ToolOutcome {
            content: serde_json::to_string(&ann).unwrap_or_else(|_| "{}".to_string()),
            ok: true,
            summary,
            detail: None,
            ui_effect: None,
        },
        Err(err) => error_outcome(summary, format!("Failed to add annotation: {err}")),
    }
}

fn tool_list_glossaries(handle: &ProjectHandle) -> ToolOutcome {
    let summary = "Listed glossaries".to_string();
    let (_, store, project_id) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    match store.list_glossaries_for_project(project_id) {
        Ok(glossaries) => ToolOutcome {
            content: json!({ "glossaries": glossaries }).to_string(),
            ok: true,
            summary,
            detail: Some(format!("{} glossaries", glossaries.len())),
            ui_effect: None,
        },
        Err(err) => error_outcome(summary, format!("Failed to list glossaries: {err}")),
    }
}

fn verify_glossary_access(
    store: &TranslationStore,
    project_id: i64,
    glossary_id: &str,
) -> Result<(), String> {
    let glossaries = store
        .list_glossaries_for_project(project_id)
        .map_err(|err| format!("Failed to verify glossary access: {err}"))?;
    if glossaries.iter().any(|g| g.id == glossary_id) {
        Ok(())
    } else {
        Err(format!(
            "Glossary '{glossary_id}' is not attached to this project"
        ))
    }
}

fn tool_get_glossary_terms(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = "Loaded glossary terms".to_string();
    let Some(glossary_id) = args.get("glossary_id").and_then(Value::as_str) else {
        return error_outcome(summary, "Missing required parameter `glossary_id`");
    };
    let query = args.get("query").and_then(Value::as_str);
    let (_, store, project_id) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    if let Err(err) = verify_glossary_access(&store, project_id, glossary_id) {
        return error_outcome(summary, err);
    }
    match store.list_glossary_terms(glossary_id, query) {
        Ok(terms) => ToolOutcome {
            content: json!({ "glossary_id": glossary_id, "terms": terms }).to_string(),
            ok: true,
            summary,
            detail: Some(format!("{} terms", terms.len())),
            ui_effect: None,
        },
        Err(err) => error_outcome(summary, format!("Failed to load glossary terms: {err}")),
    }
}

fn tool_create_glossary(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = "Created glossary".to_string();
    let Some(name) = args.get("name").and_then(Value::as_str) else {
        return error_outcome(summary, "Missing required parameter `name`");
    };
    let kind_raw = args
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("protected");
    let Some(kind) = GlossaryKind::parse(kind_raw) else {
        return error_outcome(summary, format!("Invalid glossary kind '{kind_raw}'"));
    };
    let description = args.get("description").and_then(Value::as_str);
    let is_global = args
        .get("is_global")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (config, mut store, project_id) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    match store.create_glossary(
        name,
        kind,
        &config.project.source_locale,
        description,
        is_global,
        Some(project_id),
    ) {
        Ok(glossary) => ToolOutcome {
            content: serde_json::to_string(&glossary).unwrap_or_else(|_| "{}".to_string()),
            ok: true,
            summary,
            detail: Some(glossary.name),
            ui_effect: Some(ToolUiEffect::ProjectFilesChanged {
                config_path: handle.config_path.clone(),
                modified_path: None,
            }),
        },
        Err(err) => error_outcome(summary, format!("Failed to create glossary: {err}")),
    }
}

fn tool_upsert_glossary_terms(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = "Updated glossary terms".to_string();
    let Some(glossary_id) = args.get("glossary_id").and_then(Value::as_str) else {
        return error_outcome(summary, "Missing required parameter `glossary_id`");
    };
    let Some(terms_val) = args.get("terms") else {
        return error_outcome(summary, "Missing required parameter `terms`");
    };
    let upserts: Vec<GlossaryTermUpsert> = match serde_json::from_value(terms_val.clone()) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, format!("Invalid `terms` payload: {err}")),
    };
    let (_, mut store, project_id) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    if let Err(err) = verify_glossary_access(&store, project_id, glossary_id) {
        return error_outcome(summary, err);
    }
    match store.upsert_glossary_terms(glossary_id, &upserts, Some("ai-assistant")) {
        Ok(saved) => ToolOutcome {
            content: json!({ "ok": true, "glossary_id": glossary_id, "saved_count": saved.len() })
                .to_string(),
            ok: true,
            summary,
            detail: Some(format!("{} term(s) saved", saved.len())),
            ui_effect: Some(ToolUiEffect::ProjectFilesChanged {
                config_path: handle.config_path.clone(),
                modified_path: None,
            }),
        },
        Err(err) => error_outcome(summary, format!("Failed to save glossary terms: {err}")),
    }
}

fn tool_delete_glossary_terms(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = "Removed glossary terms".to_string();
    let Some(glossary_id) = args.get("glossary_id").and_then(Value::as_str) else {
        return error_outcome(summary, "Missing required parameter `glossary_id`");
    };
    let terms: Vec<String> = args
        .get("terms")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let (_, mut store, project_id) = match open_synced_store(handle) {
        Ok(v) => v,
        Err(err) => return error_outcome(summary, err),
    };
    if let Err(err) = verify_glossary_access(&store, project_id, glossary_id) {
        return error_outcome(summary, err);
    }
    match store.delete_glossary_terms(glossary_id, &terms, Some("ai-assistant")) {
        Ok(deleted) => ToolOutcome {
            content: json!({ "ok": true, "deleted_count": deleted }).to_string(),
            ok: true,
            summary,
            detail: Some(format!("{deleted} removed")),
            ui_effect: Some(ToolUiEffect::ProjectFilesChanged {
                config_path: handle.config_path.clone(),
                modified_path: None,
            }),
        },
        Err(err) => error_outcome(summary, format!("Failed to delete glossary terms: {err}")),
    }
}

fn is_project_config_rel(handle: &ProjectHandle, rel: &Path) -> bool {
    rel == Path::new("polyglot.toml")
        || handle
            .config_path
            .strip_prefix(&handle.root_dir)
            .is_ok_and(|cfg_rel| cfg_rel == rel)
}

fn validate_source_dir_rel(config: &PolyglotConfig) -> Result<PathBuf, String> {
    validate_relative_path(&display_rel_path(&config.project.source_dir))
        .map_err(|err| format!("Invalid source_dir in polyglot.toml: {err}"))
}

fn validate_upsert_entry_files(
    handle: &ProjectHandle,
    config: &PolyglotConfig,
    locale: &str,
    updates: &[EntryUpsert],
) -> Result<(), String> {
    let sandbox = PathSandbox::new(&handle.root_dir).map_err(|e| e.to_string())?;
    let source_dir_rel = validate_source_dir_rel(config)?;
    let source_root = handle.root_dir.join(&source_dir_rel);
    let allowed_exts = config.project.source_format.extensions();
    let flat_ext = allowed_exts.first().copied().unwrap_or("mf2");

    for entry in updates {
        let Some(explicit) = entry
            .file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let clean = validate_relative_path(explicit).map_err(|e| e.to_string())?;
        let ext = clean.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !allowed_exts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(ext))
        {
            return Err(format!(
                "Entry file '{explicit}' does not match this project's source extension (.{})",
                allowed_exts.join(", .")
            ));
        }
        let is_flat = clean == Path::new(&format!("{locale}.{flat_ext}"));
        let candidate = if is_flat {
            source_root.join(&clean)
        } else {
            source_root.join(locale).join(&clean)
        };
        sandbox
            .ensure_within_root(&candidate, SandboxMode::Write)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn resolve_sandboxed_read_path(
    handle: &ProjectHandle,
    config: &PolyglotConfig,
    raw: &str,
) -> Result<PathBuf, String> {
    let rel = validate_relative_path(raw).map_err(|e| e.to_string())?;
    let sandbox = PathSandbox::new(&handle.root_dir).map_err(|e| e.to_string())?;

    if !is_project_config_rel(handle, &rel) {
        let source_dir_rel = validate_source_dir_rel(config)?;
        if !rel.starts_with(&source_dir_rel) {
            return Err(format!(
                "Reads are restricted to '{}' or 'polyglot.toml' (got '{raw}')",
                display_rel_path(&source_dir_rel)
            ));
        }
        let allowed_exts = config.project.source_format.extensions();
        let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or("");
        let matches_source = allowed_exts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(ext));
        let matches_doc = PlainTextFormat::is_plain_text_path(&rel);
        if !matches_source && !matches_doc {
            return Err(format!(
                "File '{raw}' is not a localization source file (.{}) or plain-text document",
                allowed_exts.join(", .")
            ));
        }
    }

    let full = sandbox.resolve_read(raw).map_err(|e| e.to_string())?;
    if !full.is_file() {
        return Err(format!("File '{raw}' does not exist"));
    }
    Ok(full)
}

fn resolve_sandboxed_write_path(
    handle: &ProjectHandle,
    config: &PolyglotConfig,
    raw: &str,
) -> Result<(PathBuf, bool), String> {
    let rel = validate_relative_path(raw).map_err(|e| e.to_string())?;
    let sandbox = PathSandbox::new(&handle.root_dir).map_err(|e| e.to_string())?;
    let full = sandbox.resolve_write(raw).map_err(|e| e.to_string())?;

    // Allow editing polyglot.toml directly (validated before write).
    if is_project_config_rel(handle, &rel) {
        return Ok((full, true));
    }

    // Otherwise, must live inside source_dir and match the project's source format extension.
    let source_dir_rel = validate_source_dir_rel(config)?;
    if !rel.starts_with(&source_dir_rel) {
        return Err(format!(
            "Writes are restricted to '{}' or 'polyglot.toml' (got '{raw}')",
            display_rel_path(&source_dir_rel)
        ));
    }

    let allowed_exts = config.project.source_format.extensions();
    let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !allowed_exts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(ext))
    {
        return Err(format!(
            "File '{raw}' does not match this project's source extension (.{})",
            allowed_exts.join(", .")
        ));
    }

    Ok((full, false))
}

fn display_rel_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn normalize_doc_rel_path(raw: &str) -> Result<String, String> {
    let clean = validate_relative_path(raw)
        .map_err(|_| format!("invalid relative document path: '{raw}'"))?;
    let trimmed = display_rel_path(&clean);
    if PlainTextFormat::from_path(Path::new(&trimmed)).is_none() {
        return Err(format!(
            "unsupported plain-text document extension for '{trimmed}' (supported: {})",
            PlainTextFormat::ALL_EXTENSIONS.join(", ")
        ));
    }
    Ok(trimmed)
}

fn load_synced_document_states(
    handle: &ProjectHandle,
    config: &PolyglotConfig,
) -> std::collections::HashMap<(String, String), StoredDocumentState> {
    TranslationStore::open_default()
        .ok()
        .and_then(|mut store| {
            let sync = store
                .sync_project_from_disk(&handle.root_dir, config)
                .ok()?;
            store.load_document_states(sync.project_id).ok()
        })
        .unwrap_or_default()
}

fn doc_state_str(state: polyglot_lib::DocumentItemState) -> &'static str {
    match state {
        polyglot_lib::DocumentItemState::Translated => "translated",
        polyglot_lib::DocumentItemState::Untranslated => "untranslated",
        polyglot_lib::DocumentItemState::Stale => "stale",
        polyglot_lib::DocumentItemState::Missing => "missing",
        polyglot_lib::DocumentItemState::Extra => "extra",
    }
}

fn tool_list_documents(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let summary = "Listed plain-text documents".to_string();
    let config = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => return error_outcome(summary, format!("Failed to load polyglot.toml: {err}")),
    };
    let catalog = match load_catalog_for_scope(&handle.root_dir, &config, CompileScope::Documents) {
        Ok(c) => c,
        Err(err) => return error_outcome(summary, format!("Failed to load documents: {err}")),
    };
    let filter_locale = args
        .get("locale")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let filter_states: Option<Vec<String>> = args
        .get("states")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_ascii_lowercase()))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());
    let stored_states = load_synced_document_states(handle, &config);
    let doc_status = compute_documents_status_with_states(&catalog, &stored_states);
    let locales_json: Vec<Value> = doc_status
        .locales
        .iter()
        .filter(|loc| filter_locale.is_none_or(|f| loc.locale.eq_ignore_ascii_case(f)))
        .map(|loc| {
            let docs: Vec<Value> = loc
                .items
                .iter()
                .filter(|item| {
                    filter_states
                        .as_ref()
                        .is_none_or(|fs| fs.iter().any(|s| s == doc_state_str(item.state)))
                })
                .map(|item| {
                    json!({
                        "path": item.rel_path,
                        "format": item.format.tag(),
                        "state": item.state,
                        "updated_at": item.updated_at,
                        "updated_at_display": item.updated_at.map(format_history_timestamp),
                        "origin": item.origin.map(TranslationOrigin::as_str),
                    })
                })
                .collect();
            json!({
                "locale": loc.locale,
                "is_source": loc.is_source,
                "completion_percent": loc.completion_percent(),
                "translated_count": loc.translated_count,
                "untranslated_count": loc.untranslated_count,
                "stale_count": loc.stale_count,
                "missing_count": loc.missing_count,
                "extra_count": loc.extra_count,
                "documents": docs,
            })
        })
        .collect();
    let payload = json!({
        "source_locale": doc_status.source_locale,
        "total_source_documents": doc_status.total_source_documents,
        "locales": locales_json,
    });
    ToolOutcome {
        content: payload.to_string(),
        ok: true,
        summary,
        detail: Some(format!(
            "{} source document(s)",
            doc_status.total_source_documents
        )),
        ui_effect: None,
    }
}

fn tool_read_document(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let raw_locale = args
        .get("locale")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let raw_path = args.get("path").and_then(Value::as_str).unwrap_or("");
    let summary = format!("Read document {raw_locale}/{raw_path}");
    if raw_locale.is_empty() {
        return error_outcome(summary, "Missing required `locale` parameter.");
    }
    let rel_path = match normalize_doc_rel_path(raw_path) {
        Ok(p) => p,
        Err(err) => return error_outcome(summary, err),
    };
    let config = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => return error_outcome(summary, format!("Failed to load polyglot.toml: {err}")),
    };
    let locale = match resolve_configured_locale(&config, raw_locale) {
        Ok(loc) => loc,
        Err(err) => return error_outcome(summary, err),
    };
    let sandbox = match PathSandbox::new(&handle.root_dir) {
        Ok(sb) => sb,
        Err(err) => return error_outcome(summary, err.to_string()),
    };
    let source_dir_rel = match validate_source_dir_rel(&config) {
        Ok(rel) => rel,
        Err(err) => return error_outcome(summary, err),
    };
    let source_root = handle.root_dir.join(&source_dir_rel);
    let target_file = match sandbox.ensure_within_root(
        &source_root.join(&locale).join(&rel_path),
        SandboxMode::Read,
    ) {
        Ok(p) => p,
        Err(err) => return error_outcome(summary, err.to_string()),
    };
    let target_content = std::fs::read_to_string(&target_file).ok();
    let is_source = locale.eq_ignore_ascii_case(&config.project.source_locale);
    let include_source = args
        .get("include_source")
        .and_then(Value::as_bool)
        .unwrap_or(!is_source);
    let source_content = if include_source && !is_source {
        let src_candidate = source_root
            .join(&config.project.source_locale)
            .join(&rel_path);
        match sandbox.ensure_within_root(&src_candidate, SandboxMode::Read) {
            Ok(src_file) => std::fs::read_to_string(&src_file).ok(),
            Err(err) => return error_outcome(summary, err.to_string()),
        }
    } else {
        None
    };
    if target_content.is_none() && source_content.is_none() {
        return error_outcome(
            summary,
            format!("Document '{locale}/{rel_path}' does not exist."),
        );
    }
    let stored_states = load_synced_document_states(handle, &config);
    let stored = stored_states.get(&(locale.clone(), rel_path.clone()));
    let state_str = if is_source {
        "translated"
    } else if target_content.is_none() {
        "missing"
    } else if let Some(st) = stored {
        st.state.as_str()
    } else {
        "translated"
    };
    let payload = json!({
        "locale": locale,
        "source_locale": config.project.source_locale,
        "path": rel_path,
        "exists": target_content.is_some(),
        "state": state_str,
        "updated_at": stored.map(|s| s.updated_at),
        "updated_at_display": stored.map(|s| format_history_timestamp(s.updated_at)),
        "origin": stored.map(|s| s.origin.as_str()),
        "content": target_content,
        "source_content": source_content,
    });
    ToolOutcome {
        content: payload.to_string(),
        ok: true,
        summary,
        detail: None,
        ui_effect: None,
    }
}

fn tool_write_document(handle: &ProjectHandle, args: &Value) -> ToolOutcome {
    let raw_locale = args
        .get("locale")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let raw_path = args.get("path").and_then(Value::as_str).unwrap_or("");
    let Some(content) = args.get("content").and_then(Value::as_str) else {
        return error_outcome(
            format!("Wrote document {raw_locale}/{raw_path}"),
            "Missing required `content` parameter.",
        );
    };
    let summary = format!("Wrote document {raw_locale}/{raw_path}");
    if raw_locale.is_empty() {
        return error_outcome(summary, "Missing required `locale` parameter.");
    }
    if content.len() > MAX_WRITE_BYTES {
        return error_outcome(
            summary,
            format!("Content exceeds maximum allowed size ({MAX_WRITE_BYTES} bytes)."),
        );
    }
    let rel_path = match normalize_doc_rel_path(raw_path) {
        Ok(p) => p,
        Err(err) => return error_outcome(summary, err),
    };
    let config = match PolyglotConfig::load(&handle.config_path) {
        Ok(c) => c,
        Err(err) => return error_outcome(summary, format!("Failed to load polyglot.toml: {err}")),
    };
    let locale = match resolve_configured_locale(&config, raw_locale) {
        Ok(loc) => loc,
        Err(err) => return error_outcome(summary, err),
    };
    let sandbox = match PathSandbox::new(&handle.root_dir) {
        Ok(sb) => sb,
        Err(err) => return error_outcome(summary, err.to_string()),
    };
    let source_dir_rel = match validate_source_dir_rel(&config) {
        Ok(rel) => rel,
        Err(err) => return error_outcome(summary, err),
    };
    let candidate = handle
        .root_dir
        .join(&source_dir_rel)
        .join(&locale)
        .join(&rel_path);
    if let Err(err) = sandbox.ensure_within_root(&candidate, SandboxMode::Write) {
        return error_outcome(summary, err.to_string());
    }
    let mut store = match TranslationStore::open_default() {
        Ok(s) => s,
        Err(err) => {
            return error_outcome(summary, format!("Failed to open translation store: {err}"));
        }
    };
    let written_path = match store.upsert_document_and_materialize(
        &handle.root_dir,
        &config,
        &locale,
        &rel_path,
        content,
        TranslationOrigin::Ai,
    ) {
        Ok(p) => p,
        Err(err) => return error_outcome(summary, format!("Failed to write document: {err}")),
    };
    let rel_from_root = written_path
        .strip_prefix(&handle.root_dir)
        .unwrap_or(&written_path);
    let format_tag = PlainTextFormat::from_path(Path::new(&rel_path))
        .map(PlainTextFormat::tag)
        .unwrap_or("text");
    let state_row = store
        .get_project_by_root(&handle.root_dir)
        .ok()
        .flatten()
        .and_then(|p| store.load_document_states(p.id).ok())
        .and_then(|mut map| map.remove(&(locale.clone(), rel_path.clone())));
    let payload = json!({
        "ok": true,
        "locale": locale,
        "path": rel_path,
        "written_path": display_rel_path(rel_from_root),
        "format": format_tag,
        "bytes": content.len(),
        "origin": TranslationOrigin::Ai.as_str(),
        "state": state_row.as_ref().map(|s| s.state.as_str()).unwrap_or("translated"),
        "updated_at": state_row.as_ref().map(|s| s.updated_at),
        "updated_at_display": state_row.as_ref().map(|s| format_history_timestamp(s.updated_at)),
    });
    ToolOutcome {
        content: payload.to_string(),
        ok: true,
        summary,
        detail: Some(format!("{} bytes", content.len())),
        ui_effect: Some(ToolUiEffect::ProjectFilesChanged {
            config_path: handle.config_path.clone(),
            modified_path: Some(written_path),
        }),
    }
}
