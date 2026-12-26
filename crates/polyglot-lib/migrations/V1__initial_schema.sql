-- V1__initial_schema.sql
-- Initial Polyglot SQLite schema: people/teams, projects, per-locale Automerge docs,
-- materialized IR read-model, translation state, translation memory, annotations
-- and unified trigram FTS5 search index.

-- People identified by stable UUIDv4 (device-level P2P peer IDs will link here in a follow-up)
CREATE TABLE people (
    id              TEXT    PRIMARY KEY,
    display_name    TEXT    NOT NULL,
    email           TEXT,
    languages_json  TEXT    NOT NULL DEFAULT '[]',
    is_local        INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_people_single_local
    ON people (is_local) WHERE is_local = 1;

-- Per-person Automerge CRDT snapshots and incremental change logs (for multi-device & P2P profile sync)
CREATE TABLE person_automerge_docs (
    person_id     TEXT    PRIMARY KEY REFERENCES people(id) ON DELETE CASCADE,
    doc_snapshot  BLOB    NOT NULL,
    heads         BLOB    NOT NULL,
    change_count  INTEGER NOT NULL DEFAULT 0,
    updated_at    INTEGER NOT NULL
);

CREATE TABLE person_automerge_changes (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    person_id     TEXT    NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    change_hash   BLOB    NOT NULL,
    change_bytes  BLOB    NOT NULL,
    actor_id      TEXT    NOT NULL,
    message       TEXT,
    created_at    INTEGER NOT NULL,
    UNIQUE (person_id, change_hash)
);

CREATE INDEX idx_person_changes_created
    ON person_automerge_changes (person_id, created_at DESC);

-- Teams and memberships (UUIDv4 IDs)
CREATE TABLE teams (
    id           TEXT    PRIMARY KEY,
    name         TEXT    NOT NULL,
    description  TEXT,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);

CREATE TABLE team_members (
    team_id    TEXT    NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    person_id  TEXT    NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    role       TEXT    NOT NULL DEFAULT 'translator' CHECK (
        role IN ('owner', 'maintainer', 'translator', 'reviewer')
    ),
    joined_at  INTEGER NOT NULL,
    PRIMARY KEY (team_id, person_id)
);

-- Registered Polyglot projects (kept in sync with polyglot.toml; workspaces not modeled)
CREATE TABLE projects (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    canonical_root     TEXT    NOT NULL UNIQUE,
    name               TEXT    NOT NULL,
    source_format      TEXT    NOT NULL CHECK (source_format IN ('icu_v2', 'fluent')),
    source_locale      TEXT    NOT NULL,
    source_dir         TEXT    NOT NULL,
    strict             INTEGER NOT NULL DEFAULT 0,
    ir_schema_version  INTEGER NOT NULL DEFAULT 1,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL
);

CREATE TABLE project_teams (
    project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    team_id     TEXT    NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    added_at    INTEGER NOT NULL,
    PRIMARY KEY (project_id, team_id)
);

-- Canonical Automerge document snapshot per (project, locale)
CREATE TABLE automerge_docs (
    id                        INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id                INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    locale                    TEXT    NOT NULL,
    doc_snapshot              BLOB    NOT NULL,
    heads                     BLOB    NOT NULL,
    change_count              INTEGER NOT NULL DEFAULT 0,
    compacted_up_to_change_id INTEGER NOT NULL DEFAULT 0,
    updated_at                INTEGER NOT NULL,
    UNIQUE (project_id, locale)
);

-- Per-(project, locale) Review Automerge document (translator notes & approval state)
CREATE TABLE review_automerge_docs (
    id                        INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id                INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    locale                    TEXT    NOT NULL,
    doc_snapshot              BLOB    NOT NULL,
    heads                     BLOB    NOT NULL,
    change_count              INTEGER NOT NULL DEFAULT 0,
    compacted_up_to_change_id INTEGER NOT NULL DEFAULT 0,
    updated_at                INTEGER NOT NULL,
    UNIQUE (project_id, locale)
);

CREATE TABLE review_automerge_changes (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    doc_id            INTEGER NOT NULL REFERENCES review_automerge_docs(id) ON DELETE CASCADE,
    change_hash       BLOB    NOT NULL,
    change_bytes      BLOB    NOT NULL,
    actor_id          TEXT    NOT NULL,
    author_person_id  TEXT    REFERENCES people(id) ON DELETE SET NULL,
    author_label      TEXT,
    message           TEXT,
    created_at        INTEGER NOT NULL,
    UNIQUE (doc_id, change_hash)
);

CREATE INDEX idx_review_automerge_changes_doc_created
    ON review_automerge_changes (doc_id, created_at DESC);

-- Incremental Automerge change log for fast writes and edit history
CREATE TABLE automerge_changes (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    doc_id            INTEGER NOT NULL REFERENCES automerge_docs(id) ON DELETE CASCADE,
    change_hash       BLOB    NOT NULL,
    change_bytes      BLOB    NOT NULL,
    actor_id          TEXT    NOT NULL,
    author_person_id  TEXT    REFERENCES people(id) ON DELETE SET NULL,
    author_label      TEXT,
    message           TEXT,
    created_at        INTEGER NOT NULL,
    UNIQUE (doc_id, change_hash)
);

CREATE INDEX idx_automerge_changes_doc_created
    ON automerge_changes (doc_id, created_at DESC);

-- On-disk source file layout and sync fingerprints
CREATE TABLE source_files (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id              INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    locale                  TEXT    NOT NULL,
    rel_path                TEXT    NOT NULL,
    is_flat_file            INTEGER NOT NULL DEFAULT 0,
    resource_comments_json  TEXT    NOT NULL DEFAULT '[]',
    entry_order_json        TEXT    NOT NULL DEFAULT '[]',
    disk_hash               INTEGER,
    disk_mtime_ms           INTEGER,
    disk_size               INTEGER,
    updated_at              INTEGER NOT NULL,
    UNIQUE (project_id, locale, rel_path)
);

CREATE INDEX idx_source_files_project_locale
    ON source_files (project_id, locale);

-- Materialized read-model + postcard IR cache for fast compilation
CREATE TABLE entries (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id        INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    locale            TEXT    NOT NULL,
    entry_kind        TEXT    NOT NULL CHECK (entry_kind IN ('message', 'term')),
    entry_key         TEXT    NOT NULL,
    file_id           INTEGER REFERENCES source_files(id) ON DELETE SET NULL,
    raw_body          TEXT    NOT NULL,
    attributes_json   TEXT    NOT NULL DEFAULT '{}',
    comment           TEXT,
    semantic_hash     INTEGER NOT NULL,
    preview           TEXT    NOT NULL,
    is_empty                       INTEGER NOT NULL DEFAULT 0,
    approved_identical_source_hash INTEGER,
    ir_postcard                    BLOB,
    diagnostics_json  TEXT    NOT NULL DEFAULT '[]',
    last_change_hash  BLOB,
    updated_at        INTEGER NOT NULL,
    UNIQUE (project_id, locale, entry_kind, entry_key)
);

CREATE INDEX idx_entries_project_locale
    ON entries (project_id, locale);

CREATE INDEX idx_entries_project_key
    ON entries (project_id, entry_key);

-- Per-key translation tracking for semantic diffs and stale detection
CREATE TABLE translation_state (
    project_id                  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    locale                      TEXT    NOT NULL,
    entry_key                   TEXT    NOT NULL,
    state                       TEXT    NOT NULL CHECK (
        state IN ('untranslated', 'draft', 'translated', 'stale', 'needs_review', 'approved')
    ),
    origin                      TEXT    NOT NULL DEFAULT 'import' CHECK (
        origin IN ('human', 'ai', 'import', 'seed')
    ),
    source_hash_at_translation  INTEGER,
    source_body_at_translation  TEXT,
    target_hash                 INTEGER,
    approved_identical          INTEGER NOT NULL DEFAULT 0,
    source_change_hash          BLOB,
    target_change_hash          BLOB,
    updated_at                  INTEGER NOT NULL,
    PRIMARY KEY (project_id, locale, entry_key)
);

CREATE INDEX idx_translation_state_lookup
    ON translation_state (project_id, locale, state);

CREATE INDEX idx_translation_state_stale
    ON translation_state (project_id, locale, entry_key)
    WHERE state = 'stale';

-- Per-document translation tracking for localized plain-text files
CREATE TABLE document_state (
    project_id                  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    locale                      TEXT    NOT NULL,
    rel_path                    TEXT    NOT NULL,
    state                       TEXT    NOT NULL CHECK (
        state IN ('untranslated', 'draft', 'translated', 'stale', 'needs_review', 'approved')
    ),
    origin                      TEXT    NOT NULL DEFAULT 'import' CHECK (
        origin IN ('human', 'ai', 'import', 'seed')
    ),
    source_hash_at_translation  INTEGER,
    target_hash                 INTEGER,
    updated_at                  INTEGER NOT NULL,
    PRIMARY KEY (project_id, locale, rel_path)
);

CREATE INDEX idx_document_state_lookup
    ON document_state (project_id, locale, state);

-- Reusable Translation Memory across projects (exact + FTS5 trigram fuzzy lookup)
CREATE TABLE tm_segments (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    source_locale  TEXT    NOT NULL,
    target_locale  TEXT    NOT NULL,
    source_format  TEXT    NOT NULL CHECK (source_format IN ('icu_v2', 'fluent')),
    source_hash    INTEGER NOT NULL,
    source_text    TEXT    NOT NULL,
    target_text    TEXT    NOT NULL,
    origin         TEXT    NOT NULL DEFAULT 'human' CHECK (origin IN ('human', 'ai', 'import')),
    project_id     INTEGER REFERENCES projects(id) ON DELETE SET NULL,
    usage_count    INTEGER NOT NULL DEFAULT 1,
    last_used_at   INTEGER NOT NULL,
    UNIQUE (source_locale, target_locale, source_format, source_hash, target_text)
);

CREATE INDEX idx_tm_exact
    ON tm_segments (source_locale, target_locale, source_format, source_hash);

CREATE VIRTUAL TABLE tm_segments_fts USING fts5(
    source_text,
    content='tm_segments',
    content_rowid='id',
    tokenize='trigram'
);

CREATE TRIGGER tm_segments_ai AFTER INSERT ON tm_segments BEGIN
    INSERT INTO tm_segments_fts(rowid, source_text) VALUES (new.id, new.source_text);
END;

CREATE TRIGGER tm_segments_ad AFTER DELETE ON tm_segments BEGIN
    INSERT INTO tm_segments_fts(tm_segments_fts, rowid, source_text)
    VALUES ('delete', old.id, old.source_text);
END;

CREATE TRIGGER tm_segments_au AFTER UPDATE OF source_text ON tm_segments BEGIN
    INSERT INTO tm_segments_fts(tm_segments_fts, rowid, source_text)
    VALUES ('delete', old.id, old.source_text);
    INSERT INTO tm_segments_fts(rowid, source_text) VALUES (new.id, new.source_text);
END;

-- Locale-specific collaborative notes attached to messages (1:1 per locale/message)
-- or plain-text document lines (anchored by Automerge Cursor for P2P sync).
CREATE TABLE locale_notes (
    id                TEXT    PRIMARY KEY,
    project_id        INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    locale            TEXT    NOT NULL,
    target_kind       TEXT    NOT NULL CHECK (target_kind IN ('message', 'document')),
    target_key        TEXT    NOT NULL,
    line_number       INTEGER,
    cursor_str        TEXT,
    body              TEXT    NOT NULL,
    author_person_id  TEXT    REFERENCES people(id) ON DELETE SET NULL,
    author_label      TEXT    NOT NULL DEFAULT '',
    updated_at        INTEGER NOT NULL
);

CREATE INDEX idx_locale_notes_lookup
    ON locale_notes (project_id, locale, target_kind, target_key);

-- Glossaries (CAT Protected Terms, Terminology and Forbidden Terms)
CREATE TABLE glossaries (
    id             TEXT    PRIMARY KEY,
    name           TEXT    NOT NULL,
    kind           TEXT    NOT NULL CHECK (kind IN ('protected', 'terminology', 'forbidden')),
    source_locale  TEXT    NOT NULL,
    description    TEXT,
    is_global      INTEGER NOT NULL DEFAULT 0,
    workspace_root TEXT,
    disk_path      TEXT,
    disk_hash      INTEGER,
    disk_mtime_ms  INTEGER,
    disk_size      INTEGER,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
);

CREATE INDEX idx_glossaries_workspace_root
    ON glossaries (workspace_root)
    WHERE workspace_root IS NOT NULL;

CREATE UNIQUE INDEX idx_glossaries_disk_path
    ON glossaries (disk_path)
    WHERE disk_path IS NOT NULL;

-- Per-glossary Automerge CRDT snapshots and incremental change logs (for history & future P2P sync)
CREATE TABLE glossary_automerge_docs (
    glossary_id               TEXT    PRIMARY KEY REFERENCES glossaries(id) ON DELETE CASCADE,
    doc_snapshot              BLOB    NOT NULL,
    heads                     BLOB    NOT NULL,
    change_count              INTEGER NOT NULL DEFAULT 0,
    compacted_up_to_change_id INTEGER NOT NULL DEFAULT 0,
    updated_at                INTEGER NOT NULL
);

CREATE TABLE glossary_automerge_changes (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    glossary_id       TEXT    NOT NULL REFERENCES glossaries(id) ON DELETE CASCADE,
    change_hash       BLOB    NOT NULL,
    change_bytes      BLOB    NOT NULL,
    actor_id          TEXT    NOT NULL,
    author_person_id  TEXT    REFERENCES people(id) ON DELETE SET NULL,
    author_label      TEXT,
    message           TEXT,
    created_at        INTEGER NOT NULL,
    UNIQUE (glossary_id, change_hash)
);

CREATE INDEX idx_glossary_changes_created
    ON glossary_automerge_changes (glossary_id, created_at DESC);

CREATE TABLE project_glossaries (
    project_id   INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    glossary_id  TEXT    NOT NULL REFERENCES glossaries(id) ON DELETE CASCADE,
    enabled      INTEGER NOT NULL DEFAULT 1,
    attached_at  INTEGER NOT NULL,
    PRIMARY KEY (project_id, glossary_id)
);

CREATE TABLE glossary_terms (
    id              TEXT    PRIMARY KEY,
    glossary_id     TEXT    NOT NULL REFERENCES glossaries(id) ON DELETE CASCADE,
    term            TEXT    NOT NULL,
    case_sensitive  INTEGER NOT NULL DEFAULT 1,
    exact_match     INTEGER NOT NULL DEFAULT 1,
    part_of_speech  TEXT,
    definition      TEXT,
    notes           TEXT,
    replacement     TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    UNIQUE (glossary_id, term)
);

CREATE INDEX idx_glossary_terms_glossary
    ON glossary_terms (glossary_id);

CREATE TABLE glossary_translations (
    term_id      TEXT    NOT NULL REFERENCES glossary_terms(id) ON DELETE CASCADE,
    locale       TEXT    NOT NULL,
    translation  TEXT    NOT NULL,
    notes        TEXT,
    updated_at   INTEGER NOT NULL,
    PRIMARY KEY (term_id, locale)
);

-- Unified fuzzy search backing table & trigram FTS5 index across messages, comments, notes & glossaries
CREATE TABLE search_documents (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    scope_key   TEXT    NOT NULL,
    project_id  INTEGER REFERENCES projects(id) ON DELETE CASCADE,
    locale      TEXT    NOT NULL DEFAULT '',
    doc_type    TEXT    NOT NULL CHECK (
        doc_type IN (
            'message', 'term', 'attribute', 'comment',
            'resource_comment', 'glossary_term', 'document', 'note'
        )
    ),
    entry_key   TEXT    NOT NULL DEFAULT '',
    source_ref  TEXT    NOT NULL,
    content     TEXT    NOT NULL,
    updated_at  INTEGER NOT NULL,
    UNIQUE (scope_key, doc_type, source_ref)
);

CREATE INDEX idx_search_documents_filter
    ON search_documents (project_id, locale, doc_type);

CREATE VIRTUAL TABLE search_index_fts USING fts5(
    entry_key,
    content,
    content='search_documents',
    content_rowid='id',
    tokenize='trigram'
);

CREATE TRIGGER search_documents_ai AFTER INSERT ON search_documents BEGIN
    INSERT INTO search_index_fts(rowid, entry_key, content)
    VALUES (new.id, new.entry_key, new.content);
END;

CREATE TRIGGER search_documents_ad AFTER DELETE ON search_documents BEGIN
    INSERT INTO search_index_fts(search_index_fts, rowid, entry_key, content)
    VALUES ('delete', old.id, old.entry_key, old.content);
END;

CREATE TRIGGER search_documents_au AFTER UPDATE OF entry_key, content ON search_documents BEGIN
    INSERT INTO search_index_fts(search_index_fts, rowid, entry_key, content)
    VALUES ('delete', old.id, old.entry_key, old.content);
    INSERT INTO search_index_fts(rowid, entry_key, content)
    VALUES (new.id, new.entry_key, new.content);
END;

-- Materialized item-level history projections (kept in sync atomically per Automerge commit,
-- cleaned up via ON DELETE CASCADE and lazily backfilled for pre-existing or synced changes).
CREATE TABLE locale_history_items (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id        INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    doc_id            INTEGER NOT NULL REFERENCES automerge_docs(id) ON DELETE CASCADE,
    change_id         INTEGER NOT NULL REFERENCES automerge_changes(id) ON DELETE CASCADE,
    change_hash       BLOB    NOT NULL,
    locale            TEXT    NOT NULL,
    file_path         TEXT    NOT NULL,
    entry_key         TEXT    NOT NULL,
    attribute_name    TEXT,
    kind              TEXT    NOT NULL CHECK (
        kind IN ('message', 'attribute', 'term', 'comment', 'resource_comment', 'document', 'note')
    ),
    action            TEXT    NOT NULL CHECK (
        action IN ('added', 'modified', 'deleted')
    ),
    is_initial_commit INTEGER NOT NULL DEFAULT 0,
    previous_preview  TEXT,
    value_preview     TEXT,
    is_truncated      INTEGER NOT NULL DEFAULT 0,
    author_person_id  TEXT    REFERENCES people(id) ON DELETE SET NULL,
    author_label      TEXT    NOT NULL DEFAULT '',
    actor_id          TEXT    NOT NULL DEFAULT '',
    commit_message    TEXT,
    created_at        INTEGER NOT NULL
);

CREATE INDEX idx_locale_history_proj_order
    ON locale_history_items (project_id, id DESC);

CREATE INDEX idx_locale_history_proj_locale_order
    ON locale_history_items (project_id, locale, id DESC);

CREATE INDEX idx_locale_history_proj_locale_kind
    ON locale_history_items (project_id, locale, kind, id DESC);

CREATE INDEX idx_locale_history_proj_locale_entry
    ON locale_history_items (project_id, locale, entry_key, id DESC);

CREATE INDEX idx_locale_history_change
    ON locale_history_items (change_id);

CREATE INDEX idx_locale_history_doc_change
    ON locale_history_items (doc_id, change_id DESC);

CREATE TABLE glossary_history_items (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    glossary_id       TEXT    NOT NULL REFERENCES glossaries(id) ON DELETE CASCADE,
    change_id         INTEGER NOT NULL REFERENCES glossary_automerge_changes(id) ON DELETE CASCADE,
    change_hash       BLOB    NOT NULL,
    term_id           TEXT    NOT NULL,
    term_label        TEXT    NOT NULL,
    locale            TEXT,
    kind              TEXT    NOT NULL CHECK (
        kind IN ('glossary_term', 'glossary_translation')
    ),
    action            TEXT    NOT NULL CHECK (
        action IN ('added', 'modified', 'deleted')
    ),
    is_initial_commit INTEGER NOT NULL DEFAULT 0,
    previous_preview  TEXT,
    value_preview     TEXT,
    is_truncated      INTEGER NOT NULL DEFAULT 0,
    author_person_id  TEXT    REFERENCES people(id) ON DELETE SET NULL,
    author_label      TEXT    NOT NULL DEFAULT '',
    actor_id          TEXT    NOT NULL DEFAULT '',
    commit_message    TEXT,
    created_at        INTEGER NOT NULL
);

CREATE INDEX idx_glossary_history_order
    ON glossary_history_items (glossary_id, id DESC);

CREATE INDEX idx_glossary_history_term
    ON glossary_history_items (glossary_id, term_id, id DESC);

CREATE INDEX idx_glossary_history_change
    ON glossary_history_items (change_id);

CREATE INDEX idx_glossary_history_glossary_change
    ON glossary_history_items (glossary_id, change_id DESC);
