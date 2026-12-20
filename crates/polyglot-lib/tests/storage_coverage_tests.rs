//! Integration tests targeting high line coverage across `polyglot_lib::storage`.

use indexmap::IndexMap;
use polyglot_lib::config::{PolyglotConfig, ProjectConfig, SourceFormat};
use polyglot_lib::storage::automerge_doc::{AnnotationDocValue, EntryDocValue, FileDocMeta};
use polyglot_lib::storage::glossary::{
    GlossaryKind, GlossaryScope, GlossaryTermRecord, GlossaryTermUpsert, GlossaryTranslationRecord,
};
use polyglot_lib::storage::glossary_io::{
    GlossaryExchangeFormat, export_glossary_to_string, parse_glossary_file, parse_glossary_str,
};
use polyglot_lib::storage::glossary_sync::load_protected_terms_from_disk;
use polyglot_lib::storage::identity::TeamRole;
use polyglot_lib::storage::search::SearchDocType;
use polyglot_lib::storage::tm::{EntryUpsert, TranslationOrigin, TranslationStateKind};
use polyglot_lib::storage::{
    GlossaryDoc, LocaleDoc, TranslationStore, default_db_path, resolve_storage_dir,
    storage_app_identifier,
};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn make_config(name: &str, format: SourceFormat, locales: &[&str]) -> PolyglotConfig {
    PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: name.to_string(),
            source_format: format,
            source_locale: "en".to_string(),
            locales: locales.iter().map(|s| (*s).to_string()).collect(),
            source_dir: "locales".into(),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    }
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        assert!(fs::create_dir_all(parent).is_ok(), "create parent dirs");
    }
    assert!(fs::write(path, content).is_ok(), "write test file");
}

fn term_upsert(term: &str) -> GlossaryTermUpsert {
    GlossaryTermUpsert {
        term: term.to_string(),
        case_sensitive: true,
        exact_match: true,
        ..GlossaryTermUpsert::default()
    }
}

// ===========================================================================
// 1. storage/mod.rs & storage/identity.rs
// ===========================================================================

#[test]
fn storage_mod_paths_and_open_at_lifecycle() {
    let app_id = storage_app_identifier();
    assert!(app_id.starts_with("app.polyglot"));

    let dir = resolve_storage_dir().expect("resolve storage dir");
    let def_db = default_db_path().expect("default db path");
    assert_eq!(def_db, dir.join("polyglot.db"));

    let mem = TranslationStore::open_in_memory().expect("open in-memory");
    assert!(mem.db_path().is_none());
    assert_eq!(mem.journal_mode().expect("journal mode"), "memory");

    let tmp = TempDir::new().expect("temp dir");
    let db_path = tmp.path().join("nested/polyglot.db");
    let store1 = TranslationStore::open_at(&db_path).expect("open_at first");
    assert_eq!(store1.db_path(), Some(db_path.as_path()));
    assert_eq!(store1.journal_mode().expect("wal mode"), "wal");
    let local_id = store1.local_person().id.clone();
    drop(store1);

    // Reopen existing DB to exercise loading existing local person.
    let store2 = TranslationStore::open_at(&db_path).expect("open_at second");
    assert_eq!(store2.local_person().id, local_id);

    // Parent path is a regular file -> create_dir_all fails with Io error.
    let blocker = tmp.path().join("not_a_dir");
    fs::write(&blocker, "blocker").expect("write blocker");
    let bad_path = blocker.join("polyglot.db");
    assert!(TranslationStore::open_at(&bad_path).is_err());
}

#[test]
fn identity_roles_people_teams_and_project_assignment() {
    for (role, expected) in [
        (TeamRole::Owner, "owner"),
        (TeamRole::Maintainer, "maintainer"),
        (TeamRole::Translator, "translator"),
        (TeamRole::Reviewer, "reviewer"),
    ] {
        assert_eq!(role.as_str(), expected);
        assert_eq!(TeamRole::parse(expected), role);
    }
    assert_eq!(TeamRole::parse("unknown_role"), TeamRole::Translator);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let alice = store
        .create_person("Alice", Some("alice@example.com"))
        .expect("create alice");
    let bob = store.create_person("Bob", None).expect("create bob");
    let people = store.list_people().expect("list people");
    assert!(people.len() >= 3);
    assert!(people[0].is_local);

    let team = store
        .create_team("Localization", Some("Core i18n team"))
        .expect("create team");
    let teams = store.list_teams().expect("list teams");
    assert_eq!(teams.len(), 1);
    assert_eq!(teams[0].id, team.id);

    store
        .upsert_team_member(&team.id, &alice.id, TeamRole::Maintainer)
        .expect("add alice");
    store
        .upsert_team_member(&team.id, &bob.id, TeamRole::Reviewer)
        .expect("add bob");
    // Update alice's role on conflict.
    store
        .upsert_team_member(&team.id, &alice.id, TeamRole::Owner)
        .expect("promote alice");

    let members = store.list_team_members(&team.id).expect("list members");
    assert_eq!(members.len(), 2);
    assert!(
        members
            .iter()
            .any(|m| m.person_id == alice.id && m.role == TeamRole::Owner)
    );
    assert!(
        members
            .iter()
            .any(|m| m.person_id == bob.id && m.role == TeamRole::Reviewer)
    );

    let tmp = TempDir::new().expect("temp dir");
    let cfg = make_config("demo", SourceFormat::IcuV2, &["en"]);
    let proj = store.sync_project_config(tmp.path(), &cfg).expect("sync");
    store
        .assign_project_team(proj.id, &team.id)
        .expect("assign team");
    // Idempotent INSERT OR IGNORE.
    store
        .assign_project_team(proj.id, &team.id)
        .expect("assign team again");
}

// ===========================================================================
// 2. storage/annotations.rs, automerge_doc.rs & glossary_doc.rs
// ===========================================================================

#[test]
fn annotations_lifecycle_and_filters() {
    let tmp = TempDir::new().expect("temp dir");
    write_file(&tmp.path().join("locales/en/app.mf2"), "hello = Hello\n");
    write_file(&tmp.path().join("locales/fr/app.mf2"), "hello = Bonjour\n");
    let cfg = make_config("ann-demo", SourceFormat::IcuV2, &["en", "fr"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let sync = store
        .sync_project_from_disk(tmp.path(), &cfg)
        .expect("sync");

    // Source-level annotation with author override.
    let root = store
        .add_annotation(
            sync.project_id,
            SourceFormat::IcuV2,
            "en",
            None,
            "hello",
            None,
            Some("Reviewer Bot"),
            "Check tone of greeting",
        )
        .expect("add root annotation");
    assert!(root.author_person_id.is_none());
    assert_eq!(root.author_label, "Reviewer Bot");

    // Locale-scoped threaded reply using local person.
    let reply = store
        .add_annotation(
            sync.project_id,
            SourceFormat::IcuV2,
            "en",
            Some("fr"),
            "hello",
            Some(&root.id),
            None,
            "Bonjour sounds natural",
        )
        .expect("add reply");
    assert!(reply.author_person_id.is_some());
    assert_eq!(reply.parent_id.as_deref(), Some(root.id.as_str()));

    let all = store
        .list_annotations(sync.project_id, None, None, false)
        .expect("list all");
    assert_eq!(all.len(), 2);

    // Resolve and reopen.
    store
        .set_annotation_resolved(sync.project_id, SourceFormat::IcuV2, "en", &reply.id, true)
        .expect("resolve reply");
    let unresolved = store
        .list_annotations(sync.project_id, Some("hello"), Some("fr"), true)
        .expect("list unresolved");
    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0].id, root.id);

    store
        .set_annotation_resolved(sync.project_id, SourceFormat::IcuV2, "en", &reply.id, false)
        .expect("reopen reply");
    let reopened = store
        .list_annotations(sync.project_id, Some("hello"), Some("fr"), true)
        .expect("list reopened");
    assert_eq!(reopened.len(), 2);
}

#[test]
fn locale_doc_direct_operations_and_error_paths() {
    let mut doc = LocaleDoc::new(SourceFormat::Fluent).expect("new doc");
    // Initial commit with no changes returns None.
    let _ = doc.commit_incremental(None).expect("initial commit");
    assert!(doc.commit_incremental(None).expect("noop commit").is_none());

    // File meta with resource comments and entry order, then update them.
    let meta1 = FileDocMeta {
        is_flat_file: true,
        resource_comments: vec!["Header one".to_string(), "Header two".to_string()],
        entry_order: vec!["a".to_string(), "b".to_string()],
    };
    doc.upsert_file_meta("en.ftl", &meta1).expect("meta1");
    doc.upsert_file_meta("en.ftl", &meta1).expect("meta1 noop");
    let meta2 = FileDocMeta {
        is_flat_file: true,
        resource_comments: vec!["Header updated".to_string()],
        entry_order: vec!["b".to_string()],
    };
    doc.upsert_file_meta("en.ftl", &meta2).expect("meta2");

    // Message with attributes, then remove one attribute and clear comment.
    let mut attrs = IndexMap::new();
    attrs.insert("label".to_string(), "Save".to_string());
    attrs.insert("tooltip".to_string(), "Save changes".to_string());
    let entry1 = EntryDocValue {
        file: "en.ftl".to_string(),
        body: "Save".to_string(),
        attributes: attrs,
        comment: Some("Button label".to_string()),
    };
    doc.upsert_message("save", &entry1).expect("upsert msg 1");
    let msgs = doc.read_messages().expect("read messages");
    assert_eq!(msgs["save"].attributes.len(), 2);

    let mut attrs2 = IndexMap::new();
    attrs2.insert("label".to_string(), "Save".to_string());
    let entry2 = EntryDocValue {
        file: "en.ftl".to_string(),
        body: "Save now".to_string(),
        attributes: attrs2,
        comment: None,
    };
    doc.upsert_message("save", &entry2).expect("upsert msg 2");
    let msgs2 = doc.read_messages().expect("read messages 2");
    assert_eq!(msgs2["save"].attributes.len(), 1);
    assert!(msgs2["save"].comment.is_none());

    // Term upsert, read, delete.
    doc.upsert_term("brand", &entry2).expect("upsert term");
    assert!(doc.read_terms().expect("read terms").contains_key("brand"));
    doc.delete_term("brand").expect("delete term");
    assert!(
        !doc.read_terms()
            .expect("read terms 2")
            .contains_key("brand")
    );

    // Annotation upsert & resolve.
    doc.upsert_annotation(&AnnotationDocValue {
        id: "ann-1".to_string(),
        entry_key: "save".to_string(),
        parent_id: Some("ann-0".to_string()),
        author_person_id: None,
        author_label: "Bot".to_string(),
        body: "Looks good".to_string(),
        resolved: false,
        created_at: 1_700_000_000_000,
    })
    .expect("upsert annotation");
    doc.set_annotation_resolved("ann-1", true)
        .expect("resolve ann-1");
    doc.set_annotation_resolved("missing-ann", true)
        .expect("resolve missing");

    let commit = doc
        .commit_incremental(None)
        .expect("commit without message")
        .expect("commit present");
    assert!(!commit.change_bytes.is_empty());

    // Invalid Automerge snapshot bytes trigger am_err.
    assert!(LocaleDoc::load_from_parts(b"corrupt-bytes", &[]).is_err());
}

#[test]
fn glossary_doc_direct_operations_and_error_paths() {
    let mut doc = GlossaryDoc::new(
        "Core Terms",
        GlossaryKind::Terminology,
        "en",
        Some("Initial description"),
        false,
        Some("/tmp/ws"),
    )
    .expect("new glossary doc");
    let _ = doc.commit_incremental(None).expect("initial commit");
    assert!(doc.commit_incremental(None).expect("noop").is_none());

    doc.update_metadata("Renamed Terms", None, false, None)
        .expect("update metadata");

    let mut translations = IndexMap::new();
    translations.insert(
        "fr".to_string(),
        GlossaryTranslationRecord {
            locale: "fr".to_string(),
            translation: "Terme".to_string(),
            notes: None,
        },
    );
    translations.insert(
        "de".to_string(),
        GlossaryTranslationRecord {
            locale: "de".to_string(),
            translation: "Begriff".to_string(),
            notes: None,
        },
    );
    let mut term = GlossaryTermRecord {
        id: "term-1".to_string(),
        glossary_id: "g-1".to_string(),
        term: "Term".to_string(),
        case_sensitive: true,
        exact_match: true,
        part_of_speech: Some("noun".to_string()),
        definition: Some("A word".to_string()),
        notes: None,
        replacement: None,
        translations,
        created_at: 1,
        updated_at: 1,
    };
    doc.upsert_term(&term).expect("upsert term 1");

    // Remove German translation on second upsert to hit deletion branch.
    term.translations.shift_remove("de");
    doc.upsert_term(&term).expect("upsert term 2");

    assert!(doc.commit_incremental(None).expect("commit").is_some());
    assert!(GlossaryDoc::load_from_parts(b"not-automerge", &[]).is_err());
}

// ===========================================================================
// 3. storage/search.rs
// ===========================================================================

#[test]
fn search_doc_type_roundtrip_and_full_search_enrichment() {
    for (dt, s) in [
        (SearchDocType::Message, "message"),
        (SearchDocType::Term, "term"),
        (SearchDocType::Attribute, "attribute"),
        (SearchDocType::Comment, "comment"),
        (SearchDocType::ResourceComment, "resource_comment"),
        (SearchDocType::Annotation, "annotation"),
        (SearchDocType::GlossaryTerm, "glossary_term"),
    ] {
        assert_eq!(dt.as_str(), s);
        assert_eq!(SearchDocType::parse(s), Some(dt));
    }
    assert_eq!(SearchDocType::parse("invalid_type"), None);

    let tmp = TempDir::new().expect("temp dir");
    write_file(
        &tmp.path().join("locales/en/app.ftl"),
        concat!(
            "### Resource Header Banner\n\n",
            "# Translator note line one\n",
            "# Translator note line two\n",
            "welcome = Welcome aboard\n",
            "    .tooltip = Hover tip text\n\n",
            "-brand = PolyglotEngine\n",
        ),
    );
    write_file(
        &tmp.path().join("locales/fr/app.ftl"),
        "welcome = Bienvenue\n",
    );
    let cfg = make_config("search-demo", SourceFormat::Fluent, &["en", "fr"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let sync = store
        .sync_project_from_disk(tmp.path(), &cfg)
        .expect("sync");

    // Add both source-level (locale = None) and locale-scoped annotations, plus one on a missing key.
    store
        .add_annotation(
            sync.project_id,
            SourceFormat::Fluent,
            "en",
            None,
            "welcome",
            None,
            None,
            "SourceReviewNote",
        )
        .expect("ann 1");
    store
        .add_annotation(
            sync.project_id,
            SourceFormat::Fluent,
            "en",
            Some("fr"),
            "welcome",
            None,
            None,
            "FrenchReviewNote",
        )
        .expect("ann 2");
    store
        .add_annotation(
            sync.project_id,
            SourceFormat::Fluent,
            "en",
            Some("fr"),
            "nonexistent_key",
            None,
            None,
            "OrphanReviewNote",
        )
        .expect("ann 3");

    // Add a global glossary term so glossary hits appear in both trigram and LIKE search.
    let g = store
        .create_glossary(
            "Global Terms",
            GlossaryKind::Protected,
            "en",
            None,
            true,
            None,
        )
        .expect("create glossary");
    store
        .upsert_glossary_terms(&g.id, &[term_upsert("ZyphyrBrand")], None)
        .expect("upsert term");

    // Empty query / zero limit.
    assert!(
        store
            .search_project(sync.project_id, "   ", None, None, 10)
            .expect("empty")
            .is_empty()
    );
    assert!(
        store
            .search_project(sync.project_id, "Welcome", None, None, 0)
            .expect("zero limit")
            .is_empty()
    );

    // 1-2 char LIKE fallback (including LIKE metacharacters).
    let short_hits = store
        .search_project(sync.project_id, "Zy", None, None, 20)
        .expect("like search");
    assert!(
        short_hits
            .iter()
            .any(|h| h.doc_type == SearchDocType::GlossaryTerm)
    );
    let escaped_hits = store
        .search_project(sync.project_id, "%_", None, None, 10)
        .expect("escaped like");
    assert!(
        escaped_hits.is_empty(),
        "SQL LIKE wildcards '%_' must be escaped literally and not match arbitrary entries"
    );

    // Trigram searches across every doc type to enrich file_path and line.
    let term_hits = store
        .search_project(
            sync.project_id,
            "PolyglotEngine",
            Some("en"),
            Some(SearchDocType::Term),
            10,
        )
        .expect("term search");
    assert_eq!(term_hits.len(), 1);
    assert!(term_hits[0].file_path.is_some());
    assert!(term_hits[0].line.is_some());

    let attr_hits = store
        .search_project(
            sync.project_id,
            "Hover tip",
            Some("en"),
            Some(SearchDocType::Attribute),
            10,
        )
        .expect("attr search");
    assert_eq!(attr_hits.len(), 1);
    assert!(attr_hits[0].file_path.is_some());

    let comment_hits = store
        .search_project(
            sync.project_id,
            "Translator note",
            Some("en"),
            Some(SearchDocType::Comment),
            10,
        )
        .expect("comment search");
    assert_eq!(comment_hits.len(), 1);
    assert!(comment_hits[0].line.is_some());

    let rc_hits = store
        .search_project(
            sync.project_id,
            "Resource Header",
            Some("en"),
            Some(SearchDocType::ResourceComment),
            10,
        )
        .expect("rc search");
    assert_eq!(rc_hits.len(), 1);
    assert_eq!(rc_hits[0].line, Some(1));

    let ann_src = store
        .search_project(
            sync.project_id,
            "SourceReviewNote",
            None,
            Some(SearchDocType::Annotation),
            10,
        )
        .expect("ann src");
    assert_eq!(ann_src.len(), 1);
    assert!(ann_src[0].file_path.is_some());

    let ann_fr = store
        .search_project(
            sync.project_id,
            "FrenchReviewNote",
            Some("fr"),
            Some(SearchDocType::Annotation),
            10,
        )
        .expect("ann fr");
    assert_eq!(ann_fr.len(), 1);
    assert!(ann_fr[0].file_path.is_some());

    let ann_orphan = store
        .search_project(
            sync.project_id,
            "OrphanReviewNote",
            Some("fr"),
            Some(SearchDocType::Annotation),
            10,
        )
        .expect("ann orphan");
    assert_eq!(ann_orphan.len(), 1);
    assert!(ann_orphan[0].file_path.is_none());
}

#[test]
fn search_enrichment_for_flat_source_file() {
    let tmp = TempDir::new().expect("temp dir");
    write_file(&tmp.path().join("locales/en.mf2"), "greeting = FlatHello\n");
    let cfg = make_config("flat-search", SourceFormat::IcuV2, &["en"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let sync = store
        .sync_project_from_disk(tmp.path(), &cfg)
        .expect("sync");

    let hits = store
        .search_project(sync.project_id, "FlatHello", Some("en"), None, 10)
        .expect("search flat");
    assert_eq!(hits.len(), 1);
    assert!(
        hits[0]
            .file_path
            .as_ref()
            .is_some_and(|p| p.ends_with("locales/en.mf2"))
    );
}

// ===========================================================================
// 4. storage/glossary.rs, glossary_io.rs & glossary_sync.rs
// ===========================================================================

#[test]
fn glossary_scopes_metadata_queries_and_compaction() {
    assert_eq!(GlossaryKind::parse("nope"), None);
    for (scope, s) in [
        (GlossaryScope::Project, "project"),
        (GlossaryScope::Workspace, "workspace"),
        (GlossaryScope::Global, "global"),
    ] {
        assert_eq!(scope.as_str(), s);
        assert_eq!(GlossaryScope::parse(s), Some(scope));
    }
    assert_eq!(GlossaryScope::parse("nope"), None);

    let tmp = TempDir::new().expect("temp dir");
    let ws_root = tmp.path();
    let proj_root = ws_root.join("app");
    write_file(&proj_root.join("locales/en/app.mf2"), "hello = Hello\n");
    let cfg = make_config("gloss-app", SourceFormat::IcuV2, &["en"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let sync = store
        .sync_project_from_disk(&proj_root, &cfg)
        .expect("sync");

    assert_eq!(
        store.list_all_project_locales().expect("locales"),
        vec!["en".to_string()]
    );

    // Empty name rejected.
    assert!(
        store
            .create_glossary("   ", GlossaryKind::Protected, "en", None, false, None)
            .is_err()
    );

    let g = store
        .create_glossary(
            "App Terms",
            GlossaryKind::Terminology,
            "en",
            Some("Desc"),
            false,
            Some(sync.project_id),
        )
        .expect("create glossary");
    assert!(g.disk_path.is_some());

    // Scope validation errors.
    assert!(
        store
            .set_glossary_scope(&g.id, GlossaryScope::Workspace, None, None)
            .is_err()
    );
    assert!(
        store
            .set_glossary_scope(&g.id, GlossaryScope::Project, None, None)
            .is_err()
    );

    // Project -> Workspace -> Global (removes disk file) -> Project.
    let g_ws = store
        .set_glossary_scope(&g.id, GlossaryScope::Workspace, None, Some(ws_root))
        .expect("to workspace");
    assert_eq!(g_ws.scope(), GlossaryScope::Workspace);
    let ws_disk_path = g_ws.disk_path.clone().expect("ws disk path");
    assert!(Path::new(&ws_disk_path).exists());

    let g_global = store
        .set_glossary_scope(&g.id, GlossaryScope::Global, None, None)
        .expect("to global");
    assert_eq!(g_global.scope(), GlossaryScope::Global);
    assert!(g_global.disk_path.is_none());
    assert!(!Path::new(&ws_disk_path).exists());

    let g_proj = store
        .set_glossary_scope(&g.id, GlossaryScope::Project, Some(sync.project_id), None)
        .expect("to project");
    assert_eq!(g_proj.scope(), GlossaryScope::Project);

    // Metadata update error paths & success paths.
    assert!(
        store
            .update_glossary_metadata(&g.id, "  ", None, false)
            .is_err()
    );
    assert!(
        store
            .update_glossary_metadata("missing-id", "Name", None, false)
            .is_err()
    );
    let updated = store
        .update_glossary_metadata(&g.id, "App Terms V2", Some("New desc"), false)
        .expect("update metadata project");
    assert_eq!(updated.name, "App Terms V2");
    let updated_global = store
        .update_glossary_metadata(&g.id, "App Terms Global", None, true)
        .expect("update metadata global");
    assert!(updated_global.is_global);
    assert!(updated_global.disk_path.is_none());
}

#[test]
fn glossary_terms_queries_deletions_and_compaction() {
    let tmp = TempDir::new().expect("temp dir");
    let proj_root = tmp.path().join("app");
    write_file(&proj_root.join("locales/en/app.mf2"), "hello = Hello\n");
    let cfg = make_config("gloss-terms", SourceFormat::IcuV2, &["en"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let sync = store
        .sync_project_from_disk(&proj_root, &cfg)
        .expect("sync");
    let g = store
        .create_glossary(
            "App Terms",
            GlossaryKind::Terminology,
            "en",
            None,
            true,
            None,
        )
        .expect("create glossary");

    // Upsert edge cases: empty slice, missing glossary, empty term, empty locale, deleting translation.
    assert!(
        store
            .upsert_glossary_terms(&g.id, &[], None)
            .expect("empty upsert")
            .is_empty()
    );
    assert!(
        store
            .upsert_glossary_terms("missing-id", &[term_upsert("X")], None)
            .is_err()
    );

    let mut translations = IndexMap::new();
    translations.insert("".to_string(), "ignored".to_string());
    translations.insert("fr".to_string(), "Tableau de bord".to_string());
    let rich_term = GlossaryTermUpsert {
        term: "Dashboard".to_string(),
        case_sensitive: true,
        exact_match: true,
        part_of_speech: Some("noun".to_string()),
        definition: Some("Main overview screen".to_string()),
        notes: Some("Keep capitalized".to_string()),
        replacement: None,
        translations,
    };
    store
        .upsert_glossary_terms(&g.id, &[term_upsert("   "), rich_term], Some("CI Bot"))
        .expect("upsert rich");

    // Filter queries across term, definition, notes, translation, and non-match.
    assert_eq!(
        store
            .list_glossary_terms(&g.id, Some("overview"))
            .expect("by def")
            .len(),
        1
    );
    assert_eq!(
        store
            .list_glossary_terms(&g.id, Some("capitalized"))
            .expect("by notes")
            .len(),
        1
    );
    assert_eq!(
        store
            .list_glossary_terms(&g.id, Some("tableau"))
            .expect("by translation")
            .len(),
        1
    );
    assert!(
        store
            .list_glossary_terms(&g.id, Some("zzzz-no-match"))
            .expect("no match")
            .is_empty()
    );

    // Clear "fr" translation by passing empty string.
    let mut clear_fr = IndexMap::new();
    clear_fr.insert("fr".to_string(), "   ".to_string());
    store
        .upsert_glossary_terms_deferred(
            &g.id,
            &[GlossaryTermUpsert {
                term: "Dashboard".to_string(),
                translations: clear_fr,
                ..GlossaryTermUpsert::default()
            }],
            None,
        )
        .expect("clear fr");
    let after_clear = store.list_glossary_terms(&g.id, None).expect("list");
    assert!(after_clear[0].translations.is_empty());

    // Delete edge cases.
    assert_eq!(
        store
            .delete_glossary_terms(&g.id, &[], None)
            .expect("empty delete"),
        0
    );
    assert_eq!(
        store
            .delete_glossary_terms_deferred(&g.id, &["Dashboard".to_string()], Some("Bot"))
            .expect("deferred delete"),
        1
    );

    // Trigger Automerge compaction (>= 64 commits) using fast deferred upserts.
    for i in 0..65 {
        store
            .upsert_glossary_terms_deferred(&g.id, &[term_upsert(&format!("Term{i}"))], None)
            .expect("compact loop");
    }

    // Delete a materialized glossary to exercise removing its disk file.
    let g_del = store
        .create_glossary(
            "Temp Delete",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(sync.project_id),
        )
        .expect("create temp");
    let del_path = g_del.disk_path.clone().expect("disk path");
    assert!(Path::new(&del_path).exists());
    store.delete_glossary(&g_del.id).expect("delete glossary");
    assert!(!Path::new(&del_path).exists());
}

#[test]
fn glossary_prompt_summary_and_protected_matcher() {
    let tmp = TempDir::new().expect("temp dir");
    write_file(&tmp.path().join("locales/en/app.mf2"), "hello = Hello\n");
    let cfg = make_config("prompt-demo", SourceFormat::IcuV2, &["en"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let sync = store
        .sync_project_from_disk(tmp.path(), &cfg)
        .expect("sync");

    let g_prot1 = store
        .create_glossary(
            "Protected 1",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(sync.project_id),
        )
        .expect("g_prot1");
    let g_prot2 = store
        .create_glossary(
            "Protected 2",
            GlossaryKind::Protected,
            "en",
            None,
            true,
            None,
        )
        .expect("g_prot2");
    store
        .upsert_glossary_terms(
            &g_prot1.id,
            &[
                term_upsert("Alpha"),
                term_upsert("Beta"),
                term_upsert("Gamma"),
            ],
            None,
        )
        .expect("prot1 terms");
    // Duplicate "Alpha" + extra term to hit deduplication and max_inline truncation.
    store
        .upsert_glossary_terms(
            &g_prot2.id,
            &[term_upsert("Alpha"), term_upsert("Delta")],
            None,
        )
        .expect("prot2 terms");

    let g_forb = store
        .create_glossary(
            "Forbidden",
            GlossaryKind::Forbidden,
            "en",
            None,
            false,
            Some(sync.project_id),
        )
        .expect("g_forb");
    let forb_terms: Vec<GlossaryTermUpsert> = (0..45)
        .map(|i| GlossaryTermUpsert {
            term: format!("badword{i}"),
            replacement: Some(format!("goodword{i}")),
            ..GlossaryTermUpsert::default()
        })
        .collect();
    store
        .upsert_glossary_terms(&g_forb.id, &forb_terms, None)
        .expect("forb terms");

    let g_term = store
        .create_glossary(
            "Terminology",
            GlossaryKind::Terminology,
            "en",
            None,
            false,
            Some(sync.project_id),
        )
        .expect("g_term");
    store
        .upsert_glossary_terms(&g_term.id, &[term_upsert("Workspace")], None)
        .expect("terminology terms");

    let summary = store
        .build_glossary_prompt_summary(sync.project_id, 2)
        .expect("prompt summary");
    assert_eq!(summary.protected_terms.len(), 2);
    assert_eq!(summary.total_protected_count, 5);
    assert_eq!(summary.forbidden_terms.len(), 40);
    assert_eq!(summary.terminology_glossary_count, 1);
    assert_eq!(summary.terminology_term_count, 1);

    let matcher = store
        .protected_term_matcher_for_project(tmp.path())
        .expect("matcher by path");
    assert!(matcher.is_exact_match("Alpha"));
    assert!(matcher.is_exact_match("Delta"));
}

#[test]
fn glossary_exchange_format_detection_and_extensions() {
    assert_eq!(
        GlossaryExchangeFormat::from_path(Path::new("a.tbx")),
        Some(GlossaryExchangeFormat::Tbx)
    );
    assert_eq!(
        GlossaryExchangeFormat::from_path(Path::new("a.xml")),
        Some(GlossaryExchangeFormat::Tbx)
    );
    assert_eq!(
        GlossaryExchangeFormat::from_path(Path::new("a.csv")),
        Some(GlossaryExchangeFormat::Csv)
    );
    assert_eq!(
        GlossaryExchangeFormat::from_path(Path::new("a.tsv")),
        Some(GlossaryExchangeFormat::Tsv)
    );
    assert_eq!(
        GlossaryExchangeFormat::from_path(Path::new("a.json")),
        Some(GlossaryExchangeFormat::Json)
    );
    assert_eq!(GlossaryExchangeFormat::from_path(Path::new("a.txt")), None);
    assert_eq!(GlossaryExchangeFormat::from_path(Path::new("noext")), None);
    assert_eq!(GlossaryExchangeFormat::Tbx.extension(), "tbx");
    assert_eq!(GlossaryExchangeFormat::Csv.extension(), "csv");
    assert_eq!(GlossaryExchangeFormat::Tsv.extension(), "tsv");
    assert_eq!(GlossaryExchangeFormat::Json.extension(), "json");
}

#[test]
fn glossary_io_all_formats_import_export_and_errors() {
    let tmp = TempDir::new().expect("temp dir");
    assert!(
        parse_glossary_file(&tmp.path().join("bad.txt"), "en", GlossaryKind::Protected).is_err()
    );
    assert!(
        parse_glossary_file(
            &tmp.path().join("missing.csv"),
            "en",
            GlossaryKind::Protected
        )
        .is_err()
    );

    // CSV with replacement, dnt, empty header, empty term row, and no translations -> default_kind.
    let csv_content = "term,case_sensitive,exact_match,pos,definition,notes,replacement,dnt,\n\
                       Legacy,false,true,noun,Old word,Avoid,Modern,yes,ignored\n\
                       ,true,true,,,,,,\n";
    let csv_path = tmp.path().join("banned.csv");
    write_file(&csv_path, csv_content);
    let preview =
        parse_glossary_file(&csv_path, "en", GlossaryKind::Forbidden).expect("parse csv file");
    assert_eq!(preview.suggested_name.as_deref(), Some("banned"));
    assert_eq!(preview.suggested_kind, GlossaryKind::Forbidden);
    assert_eq!(preview.terms.len(), 1);
    assert_eq!(preview.terms[0].replacement.as_deref(), Some("Modern"));

    // Import from file into store and export as CSV, TSV, TBX and JSON.
    let mut store = TranslationStore::open_in_memory().expect("open");
    assert!(
        store
            .export_glossary("nonexistent", GlossaryExchangeFormat::Json)
            .is_err()
    );
    let (imported, count) = store
        .import_glossary_file(
            &csv_path,
            None,
            "en",
            Some(GlossaryKind::Forbidden),
            None,
            true,
        )
        .expect("import csv");
    assert_eq!(count, 1);
    assert_eq!(imported.name, "banned");

    let exported_csv = store
        .export_glossary(&imported.id, GlossaryExchangeFormat::Csv)
        .expect("export csv");
    assert!(exported_csv.contains("replacement"));
    assert!(exported_csv.contains("Modern"));

    let exported_tsv = store
        .export_glossary(&imported.id, GlossaryExchangeFormat::Tsv)
        .expect("export tsv");
    assert!(exported_tsv.contains('\t'));
    let tsv_preview = parse_glossary_str(
        GlossaryExchangeFormat::Tsv,
        &exported_tsv,
        "en",
        GlossaryKind::Forbidden,
    )
    .expect("parse tsv");
    assert_eq!(tsv_preview.terms.len(), 1);

    let exported_tbx = store
        .export_glossary(&imported.id, GlossaryExchangeFormat::Tbx)
        .expect("export tbx forbidden");
    assert!(exported_tbx.contains("supersededTerm-admn-sts"));
    assert!(exported_tbx.contains("<note>Avoid</note>"));
    let tbx_forb = parse_glossary_str(
        GlossaryExchangeFormat::Tbx,
        &exported_tbx,
        "en",
        GlossaryKind::Protected,
    )
    .expect("parse forbidden tbx");
    assert_eq!(tbx_forb.suggested_kind, GlossaryKind::Forbidden);
    assert_eq!(tbx_forb.terms[0].notes.as_deref(), Some("Avoid"));

    let json_str = export_glossary_to_string(&imported, &[], GlossaryExchangeFormat::Json)
        .expect("export empty json");
    assert!(json_str.contains("\"terms\": []"));
}

#[test]
fn glossary_io_tbx_variants_and_xml_errors() {
    // TBX with transferComment "do not translate", other descrip/termNote types, and plain TBX.
    let tbx_dnt = r#"<?xml version="1.0" encoding="UTF-8"?>
<tbx xml:lang="en">
  <tbxHeader><fileDesc><titleStmt><title>DNT</title></titleStmt></fileDesc></tbxHeader>
  <text><body>
    <conceptEntry id="1">
      <descrip type="otherType">ignored</descrip>
      <langSet xml:lang="en"><termSec>
        <term>BrandX</term>
        <termNote type="transferComment">do not translate</termNote>
        <termNote type="otherNote">ignored</termNote>
      </termSec></langSet>
    </conceptEntry>
  </body></text>
</tbx>"#;
    let dnt_prev = parse_glossary_str(
        GlossaryExchangeFormat::Tbx,
        tbx_dnt,
        "en",
        GlossaryKind::Terminology,
    )
    .expect("parse dnt tbx");
    assert_eq!(dnt_prev.suggested_kind, GlossaryKind::Protected);

    let tbx_plain = r#"<tbx xml:lang="en"><text><body><termEntry><langSet xml:lang="en"><termSec><term>Plain</term></termSec></langSet></termEntry></body></text></tbx>"#;
    let plain_prev = parse_glossary_str(
        GlossaryExchangeFormat::Tbx,
        tbx_plain,
        "en",
        GlossaryKind::Protected,
    )
    .expect("parse plain tbx");
    assert_eq!(plain_prev.suggested_kind, GlossaryKind::Protected);

    // Malformed XML triggers PolyglotError::Xml.
    assert!(
        parse_glossary_str(
            GlossaryExchangeFormat::Tbx,
            "<tbx><unclosed></tbx>",
            "en",
            GlossaryKind::Protected,
        )
        .is_err()
    );
}

#[test]
fn glossary_sync_disk_reconciliation_backfill_and_protected_loader() {
    let tmp = TempDir::new().expect("temp dir");
    let ws_root = tmp.path();
    let proj_root = ws_root.join("proj");
    write_file(&proj_root.join("locales/en/app.mf2"), "hi = Hi\n");
    let cfg = make_config("sync-gloss", SourceFormat::IcuV2, &["en"]);
    write_file(
        &proj_root.join("polyglot.toml"),
        &cfg.to_toml_string().expect("cfg toml"),
    );
    write_file(
        &ws_root.join("polyglot.toml"),
        "version = 1\n[workspace]\nname = \"WS\"\nmembers = [\"proj\"]\nglossaries_dir = \"ws-glossaries\"\n",
    );

    let mut store = TranslationStore::open_in_memory().expect("open");

    // Unregistered project returns empty report.
    let empty_rep = store
        .sync_project_glossaries_from_disk(&proj_root, &cfg)
        .expect("unregistered");
    assert_eq!(empty_rep.files_scanned, 0);

    // materialize_glossary on missing, global, and unattached glossaries returns None.
    assert!(
        store
            .materialize_glossary("missing")
            .expect("missing")
            .is_none()
    );
    let g_global = store
        .create_glossary("Glob", GlossaryKind::Protected, "en", None, true, None)
        .expect("global");
    assert!(
        store
            .materialize_glossary(&g_global.id)
            .expect("glob")
            .is_none()
    );
    let g_unattached = store
        .create_glossary("!!!", GlossaryKind::Protected, "en", None, false, None)
        .expect("unattached");
    assert!(
        store
            .materialize_glossary(&g_unattached.id)
            .expect("unattached")
            .is_none()
    );

    // Register project, attach unattached glossary -> backfill writes `glossary.json` (slug fallback).
    let sync = store
        .sync_project_from_disk(&proj_root, &cfg)
        .expect("sync");
    store
        .attach_glossary_to_project(sync.project_id, &g_unattached.id)
        .expect("attach");
    let backfill_rep = store
        .sync_project_glossaries_from_disk(&proj_root, &cfg)
        .expect("backfill");
    assert_eq!(backfill_rep.glossaries_backfilled, 1);
    assert!(proj_root.join("glossaries/glossary.json").exists());

    // Create a second glossary with identical slug -> allocates `glossary-2.json`.
    let mut translations = IndexMap::new();
    translations.insert("fr".to_string(), "Bonjour".to_string());
    let g_dup = store
        .create_glossary(
            "???",
            GlossaryKind::Terminology,
            "en",
            None,
            false,
            Some(sync.project_id),
        )
        .expect("dup slug");
    store
        .upsert_glossary_terms(
            &g_dup.id,
            &[
                GlossaryTermUpsert {
                    term: "apple".to_string(),
                    translations: translations.clone(),
                    ..GlossaryTermUpsert::default()
                },
                GlossaryTermUpsert {
                    term: "Apple".to_string(),
                    translations,
                    ..GlossaryTermUpsert::default()
                },
            ],
            None,
        )
        .expect("upsert same-case-fold terms");
    assert!(proj_root.join("glossaries/glossary-2.json").exists());

    // Add noise files to workspace glossaries dir: subdir, dotfile, .txt, invalid UTF-8, invalid JSON, valid JSON without id.
    let ws_gdir = ws_root.join("ws-glossaries");
    fs::create_dir_all(ws_gdir.join("subdir")).expect("subdir");
    write_file(&ws_gdir.join(".hidden.json"), "{}");
    write_file(&ws_gdir.join("readme.txt"), "ignore");
    fs::write(ws_gdir.join("bad_utf8.json"), [0xff, 0xfe, 0xfd]).expect("bad utf8");
    write_file(&ws_gdir.join("bad_json.json"), "{not json");
    let valid_path = ws_gdir.join("ws_terms.json");
    write_file(
        &valid_path,
        r#"{
  "schema_version": 1,
  "name": "WS Protected",
  "kind": "protected",
  "source_locale": "en",
  "terms": [
    { "term": "KeepMe", "case_sensitive": true, "exact_match": true },
    { "term": "DropMe", "case_sensitive": true, "exact_match": true }
  ]
}"#,
    );

    // Sync workspace glossaries with absolute path.
    let ws_rep = store
        .sync_workspace_glossaries_from_disk(ws_root, &ws_gdir)
        .expect("ws sync");
    assert_eq!(ws_rep.glossaries_created, 1);
    assert_eq!(ws_rep.errors.len(), 2);

    // Update valid_path to drop "DropMe" and add "AddedMe" (and empty name -> falls back to "Glossary").
    write_file(
        &valid_path,
        r#"{
  "schema_version": 1,
  "name": "   ",
  "kind": "protected",
  "source_locale": "en",
  "terms": [
    { "term": "KeepMe", "case_sensitive": true, "exact_match": true },
    { "term": "AddedMe", "case_sensitive": true, "exact_match": true }
  ]
}"#,
    );
    let ws_upd = store
        .sync_workspace_glossaries_from_disk(ws_root, Path::new("ws-glossaries"))
        .expect("ws update");
    assert_eq!(ws_upd.glossaries_updated, 1);

    // Load protected terms directly from disk (with workspace_root, invalid files, non-protected files).
    let matcher =
        load_protected_terms_from_disk(&proj_root, &cfg, Some(ws_root)).expect("load protected");
    assert!(matcher.is_exact_match("KeepMe"));
    assert!(matcher.is_exact_match("AddedMe"));
    assert!(!matcher.is_exact_match("DropMe"));

    // Corrupt a tracked file with invalid UTF-8, then invalid JSON -> error recorded, DB row preserved.
    fs::write(&valid_path, [0xff, 0xfe]).expect("corrupt utf8");
    let err_rep1 = store
        .sync_workspace_glossaries_from_disk(ws_root, &ws_gdir)
        .expect("sync corrupt utf8");
    assert_eq!(err_rep1.glossaries_deleted, 0);

    write_file(&valid_path, "not-json");
    let err_rep2 = store
        .sync_workspace_glossaries_from_disk(ws_root, &ws_gdir)
        .expect("sync corrupt json");
    assert_eq!(err_rep2.glossaries_deleted, 0);

    // Delete file on disk -> DB row deleted.
    fs::remove_file(&valid_path).expect("remove valid_path");
    let del_rep = store
        .sync_workspace_glossaries_from_disk(ws_root, &ws_gdir)
        .expect("sync delete");
    assert_eq!(del_rep.glossaries_deleted, 1);
}

// ===========================================================================
// 5. storage/tm.rs
// ===========================================================================

#[test]
fn tm_enums_lookup_and_semantic_diff_paths() {
    for (st, s) in [
        (TranslationStateKind::Missing, "missing"),
        (TranslationStateKind::Untranslated, "untranslated"),
        (TranslationStateKind::Draft, "draft"),
        (TranslationStateKind::Translated, "translated"),
        (TranslationStateKind::Stale, "stale"),
        (TranslationStateKind::NeedsReview, "needs_review"),
        (TranslationStateKind::Approved, "approved"),
    ] {
        assert_eq!(st.as_str(), s);
        assert_eq!(TranslationStateKind::parse(s), Some(st));
    }
    assert_eq!(TranslationStateKind::parse("nope"), None);

    assert_eq!(TranslationOrigin::Human.as_str(), "human");
    assert_eq!(TranslationOrigin::Ai.as_str(), "ai");
    assert_eq!(TranslationOrigin::Import.as_str(), "import");
    assert_eq!(TranslationOrigin::Seed.as_str(), "seed");

    let tmp = TempDir::new().expect("temp dir");
    write_file(
        &tmp.path().join("locales/en/app.mf2"),
        "brand = Polyglot\n\
         greeting = Hello world\n\
         greeting2 = Hello world again\n\
         only_src = Missing in target\n",
    );
    write_file(
        &tmp.path().join("locales/fr/app.mf2"),
        "brand = Polyglot\n\
         greeting = Bonjour le monde\n\
         greeting2 = Hello world again\n",
    );
    let cfg = make_config("tm-demo", SourceFormat::IcuV2, &["en", "fr"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let sync = store
        .sync_project_from_disk(tmp.path(), &cfg)
        .expect("sync");

    // Mark "Polyglot" as protected so `brand` (matching source) is treated as Translated in diff.
    let g = store
        .create_glossary(
            "Brands",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(sync.project_id),
        )
        .expect("glossary");
    store
        .upsert_glossary_terms(&g.id, &[term_upsert("Polyglot")], None)
        .expect("upsert brand");

    // Make `greeting` stale by editing source.
    write_file(
        &tmp.path().join("locales/en/app.mf2"),
        "brand = Polyglot\n\
         greeting = Hello updated world\n\
         greeting2 = Hello world again\n\
         only_src = Missing in target\n",
    );
    store
        .sync_project_from_disk(tmp.path(), &cfg)
        .expect("resync");

    // Fuzzy TM short query & zero limit return empty.
    assert!(
        store
            .lookup_tm_fuzzy("en", "fr", SourceFormat::IcuV2, "Hi", 5)
            .expect("short fuzzy")
            .is_empty()
    );
    assert!(
        store
            .lookup_tm_fuzzy("en", "fr", SourceFormat::IcuV2, "Hello", 0)
            .expect("zero limit fuzzy")
            .is_empty()
    );
    let fuzzy = store
        .lookup_tm_fuzzy("en", "fr", SourceFormat::IcuV2, "Hello world", 5)
        .expect("fuzzy match");
    assert!(!fuzzy.is_empty());

    // Diff with default filter (missing, untranslated, stale).
    let diff = store
        .compute_semantic_diff(sync.project_id, "fr", None, 20, 0)
        .expect("diff default");
    assert_eq!(diff.missing_count, 1);
    assert_eq!(diff.untranslated_count, 1);
    assert_eq!(diff.stale_count, 1);

    // Diff with explicit states filter.
    let stale_only = store
        .compute_semantic_diff(
            sync.project_id,
            "fr",
            Some(&[TranslationStateKind::Stale]),
            20,
            0,
        )
        .expect("diff stale");
    assert_eq!(stale_only.items.len(), 1);
    assert_eq!(stale_only.items[0].key, "greeting");
    assert!(stale_only.items[0].previous_source_body.is_some());
}

#[test]
fn tm_upsert_entries_flat_multiline_comments_and_source_locale() {
    let tmp = TempDir::new().expect("temp dir");
    write_file(&tmp.path().join("locales/en.mf2"), "hello = Hello\n");
    let cfg = make_config("upsert-demo", SourceFormat::IcuV2, &["en", "fr"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    store
        .sync_project_from_disk(tmp.path(), &cfg)
        .expect("sync");

    // Empty updates is a no-op.
    assert!(
        store
            .upsert_entries(
                tmp.path(),
                &cfg,
                "fr",
                &[],
                TranslationOrigin::Human,
                None,
                None,
            )
            .expect("empty upsert")
            .is_empty()
    );

    // Upsert on flat target locale with multiline body, empty body, comment, and brand-new key.
    let written = store
        .upsert_entries(
            tmp.path(),
            &cfg,
            "fr",
            &[
                EntryUpsert {
                    key: "hello".to_string(),
                    body: "Ligne 1\nLigne 2".to_string(),
                    attributes: IndexMap::new(),
                    comment: Some("Note FR".to_string()),
                    file: None,
                },
                EntryUpsert {
                    key: "brand_new".to_string(),
                    body: String::new(),
                    attributes: IndexMap::new(),
                    comment: None,
                    file: None,
                },
            ],
            TranslationOrigin::Ai,
            Some("AI Translator"),
            Some("AI batch"),
        )
        .expect("upsert fr");
    assert!(!written.is_empty());
    assert!(tmp.path().join("locales/fr.mf2").exists());

    // Clear comment on `hello` with whitespace-only comment.
    store
        .upsert_entries(
            tmp.path(),
            &cfg,
            "fr",
            &[EntryUpsert {
                key: "hello".to_string(),
                body: "Bonjour".to_string(),
                attributes: IndexMap::new(),
                comment: Some("   ".to_string()),
                file: None,
            }],
            TranslationOrigin::Human,
            None,
            None,
        )
        .expect("clear comment");

    // Upsert directly on source locale.
    store
        .upsert_entries(
            tmp.path(),
            &cfg,
            "en",
            &[EntryUpsert {
                key: "hello".to_string(),
                body: "Hello edited".to_string(),
                attributes: IndexMap::new(),
                comment: None,
                file: None,
            }],
            TranslationOrigin::Human,
            None,
            None,
        )
        .expect("upsert source");
}

#[test]
fn tm_enforce_protected_sync_target_keys_and_remove_stale() {
    let tmp = TempDir::new().expect("temp dir");
    write_file(
        &tmp.path().join("locales/en/ui.ftl"),
        concat!(
            "app-name = Polyglot\n",
            "btn = Save\n",
            "    .brand = Polyglot\n",
            "    .tip = Save file\n",
            "only-en = Only English\n",
        ),
    );
    write_file(
        &tmp.path().join("locales/fr/ui.ftl"),
        concat!(
            "app-name = Polyglotte\n",
            "btn = Enregistrer\n",
            "    .brand = Polyglotte\n",
            "    .extra = Extra attr\n",
            "stale-key = Obsolete\n",
        ),
    );
    write_file(
        &tmp.path().join("locales/de/ui.ftl"),
        concat!(
            "app-name = Polyglot\n",
            "btn = Speichern\n",
            "    .brand = Polyglot\n",
            "    .tip = Datei speichern\n",
            "only-en = Nur Englisch\n",
        ),
    );
    let cfg = make_config("enforce-demo", SourceFormat::Fluent, &["en", "fr", "de"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let sync = store
        .sync_project_from_disk(tmp.path(), &cfg)
        .expect("sync");

    // 1. No protected terms yet -> empty report.
    let rep0 = store
        .enforce_protected_terms(tmp.path(), &cfg)
        .expect("enforce empty");
    assert_eq!(rep0.reverted_translations, 0);

    // 2. Protected term that matches no source entry -> empty report.
    let g = store
        .create_glossary(
            "Protected",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(sync.project_id),
        )
        .expect("glossary");
    store
        .upsert_glossary_terms(&g.id, &[term_upsert("UnmatchedTerm")], None)
        .expect("unmatched");
    let rep1 = store
        .enforce_protected_terms(tmp.path(), &cfg)
        .expect("enforce unmatched");
    assert_eq!(rep1.reverted_translations, 0);

    // 3. Add "Polyglot" -> reverts both `app-name` and `btn.brand` in `fr`, leaves `de` alone.
    store
        .upsert_glossary_terms(&g.id, &[term_upsert("Polyglot")], None)
        .expect("add Polyglot");
    let rep2 = store
        .enforce_protected_terms(tmp.path(), &cfg)
        .expect("enforce Polyglot");
    assert_eq!(rep2.reverted_translations, 2);
    assert_eq!(rep2.affected_messages, 2);
    assert_eq!(rep2.affected_locales, vec!["fr".to_string()]);

    // 4. Re-running enforce is a no-op.
    let rep3 = store
        .enforce_protected_terms(tmp.path(), &cfg)
        .expect("enforce idempotent");
    assert_eq!(rep3.reverted_translations, 0);

    // 5. remove_stale_keys removes `stale-key` and `btn.extra` in `fr`, leaves `only-en` missing.
    let stale_rep = store
        .remove_stale_keys(tmp.path(), &cfg)
        .expect("remove stale");
    assert_eq!(stale_rep.deleted_keys, 2);
    assert_eq!(stale_rep.affected_locales, vec!["fr".to_string()]);

    // 6. sync_target_keys adds missing `only-en` and `btn.tip` in `fr`.
    let sync_rep = store
        .sync_target_keys(tmp.path(), &cfg)
        .expect("sync target keys");
    assert_eq!(sync_rep.added_keys, 2);
    assert_eq!(sync_rep.deleted_keys, 0);

    // 7. Add a target-only key in `de` and run sync_target_keys (delete-only path, no upserts).
    write_file(
        &tmp.path().join("locales/de/ui.ftl"),
        concat!(
            "app-name = Polyglot\n",
            "btn = Speichern\n",
            "    .brand = Polyglot\n",
            "    .tip = Datei speichern\n",
            "only-en = Nur Englisch\n",
            "extra-de = Weg\n",
        ),
    );
    let del_only_rep = store
        .sync_target_keys(tmp.path(), &cfg)
        .expect("sync delete only");
    assert_eq!(del_only_rep.deleted_keys, 1);
    assert_eq!(del_only_rep.added_keys, 0);
}

// ===========================================================================
// 6. storage/sync.rs
// ===========================================================================

#[test]
fn sync_fluent_terms_multiline_deletions_status_history_and_compaction() {
    let tmp = TempDir::new().expect("temp dir");
    let db_path = tmp.path().join("store.db");
    let proj_root = tmp.path().join("proj");

    write_file(
        &proj_root.join("locales/en.ftl"),
        concat!(
            "### Resource header\n",
            "###\n",
            "### Second paragraph\n\n",
            "# Comment line 1\n",
            "#\n",
            "# Comment line 2\n",
            "multi =\n",
            "    Line one\n",
            "    Line two\n",
            "    .attr-multi =\n",
            "        Attr line 1\n",
            "        Attr line 2\n",
            "attr-only =\n",
            "    .only = Only attr\n",
            "-brand = Polyglot\n",
            "    .short = PG\n",
        ),
    );
    write_file(
        &proj_root.join("locales/fr.ftl"),
        "multi = Un\n\
         -brand = Polyglot\n",
    );
    let cfg = make_config("sync-full", SourceFormat::Fluent, &["en", "fr"]);

    let mut store = TranslationStore::open_at(&db_path).expect("open_at");

    // Uninitialized project errors for db_project_status & materialize_project_to_disk.
    assert!(store.db_project_status(&proj_root, &cfg).is_err());
    assert!(
        store
            .materialize_project_to_disk(&proj_root, &cfg, None)
            .is_err()
    );

    let report = store
        .init_project_from_disk(&proj_root, &cfg)
        .expect("init from disk");
    assert!(report.entries_upserted >= 4);

    let catalog = store
        .load_catalog_from_store(&proj_root, &cfg)
        .expect("load catalog");
    let en_id: unic_langid::LanguageIdentifier = "en".parse().expect("en");
    assert!(catalog.locales[&en_id].terms.contains_key("brand"));

    // db_project_status on file-backed DB.
    let status = store
        .db_project_status(&proj_root, &cfg)
        .expect("db status");
    assert!(status.db_path.contains("store.db"));
    assert_eq!(status.locales.len(), 2);

    // Force re-materialization by removing fr.ftl first so render_source_file writes everything.
    fs::remove_file(proj_root.join("locales/en.ftl")).expect("rm en.ftl");
    let mat = store
        .materialize_project_to_disk(&proj_root, &cfg, Some("en"))
        .expect("materialize en");
    assert_eq!(mat.files_written.len(), 1);
    let rendered = fs::read_to_string(proj_root.join("locales/en.ftl")).expect("read en.ftl");
    assert!(rendered.contains("###\n"));
    assert!(rendered.contains("#\n"));
    assert!(rendered.contains(".attr-multi =\n"));

    // Delete a message and a term from en.ftl and re-sync -> triggers doc & SQL deletions.
    write_file(&proj_root.join("locales/en.ftl"), "multi = Single line\n");
    let resync = store
        .sync_project_from_disk(&proj_root, &cfg)
        .expect("resync deletions");
    assert_eq!(resync.files_ingested, 1);

    // History check.
    let history = store
        .list_history(report.project_id, Some("en"), 10)
        .expect("history");
    assert!(history.len() >= 2);

    // Trigger Automerge compaction (>= 64 commits) via annotations.
    for i in 0..65 {
        store
            .add_annotation(
                report.project_id,
                SourceFormat::Fluent,
                "en",
                Some("en"),
                "multi",
                None,
                None,
                &format!("Note {i}"),
            )
            .expect("compact annotation");
    }
}

#[test]
fn sync_deleted_source_file_and_delete_workspace_data() {
    let tmp = TempDir::new().expect("temp dir");
    let ws_root = tmp.path().join("workspace");
    let p1_root = ws_root.join("p1");
    let p2_root = ws_root.join("p2");
    let external_root = tmp.path().join("external");

    write_file(&p1_root.join("locales/en/a.ftl"), "a = Alpha\n-t = Term\n");
    write_file(&p1_root.join("locales/en/b.ftl"), "b = Beta\n");
    write_file(&p1_root.join("locales/fr/a.ftl"), "a = Alfa\n");
    write_file(&p2_root.join("locales/en/a.mf2"), "x = X\n");
    write_file(&external_root.join("locales/en/a.mf2"), "e = Ext\n");

    let cfg_ftl = make_config("p1", SourceFormat::Fluent, &["en", "fr"]);
    let cfg_mf2 = make_config("p2", SourceFormat::IcuV2, &["en"]);
    let cfg_ext = make_config("ext", SourceFormat::IcuV2, &["en"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let s1 = store
        .sync_project_from_disk(&p1_root, &cfg_ftl)
        .expect("s1");
    let _s2 = store
        .sync_project_from_disk(&p2_root, &cfg_mf2)
        .expect("s2");
    let s_ext = store
        .sync_project_from_disk(&external_root, &cfg_ext)
        .expect("s_ext");

    // Delete `locales/en/a.ftl` on disk and re-sync -> exercises remove_deleted_file_entries.
    fs::remove_file(p1_root.join("locales/en/a.ftl")).expect("remove a.ftl");
    let del_sync = store
        .sync_project_from_disk(&p1_root, &cfg_ftl)
        .expect("sync after file removal");
    assert_eq!(del_sync.locales_updated, 1);

    // Create workspace glossary, p1-only glossary, shared (p1 + ext) glossary, and global glossary.
    let g_ws = store
        .create_glossary_with_workspace(
            "WS Gloss",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(&ws_root),
            None,
        )
        .expect("g_ws");
    store
        .upsert_glossary_terms(&g_ws.id, &[term_upsert("WsTerm")], None)
        .expect("ws term");

    let g_p1 = store
        .create_glossary(
            "P1 Only",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(s1.project_id),
        )
        .expect("g_p1");
    let g_shared = store
        .create_glossary(
            "Shared",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(s1.project_id),
        )
        .expect("g_shared");
    store
        .attach_glossary_to_project(s_ext.project_id, &g_shared.id)
        .expect("attach shared to ext");
    let g_global = store
        .create_glossary("Global", GlossaryKind::Protected, "en", None, true, None)
        .expect("g_global");

    // Purge workspace data -> deletes p1, p2, g_ws, g_p1; preserves ext, g_shared, g_global.
    let purge = store.delete_workspace_data(&ws_root).expect("purge ws");
    assert_eq!(purge.projects_deleted, 2);
    assert_eq!(purge.glossaries_deleted, 2);
    assert!(store.get_project_by_root(&p1_root).expect("p1").is_none());
    assert!(
        store
            .get_project_by_root(&external_root)
            .expect("ext")
            .is_some()
    );
    assert!(store.get_glossary(&g_ws.id).expect("g_ws").is_none());
    assert!(store.get_glossary(&g_p1.id).expect("g_p1").is_none());
    assert!(
        store
            .get_glossary(&g_shared.id)
            .expect("g_shared")
            .is_some()
    );
    assert!(
        store
            .get_glossary(&g_global.id)
            .expect("g_global")
            .is_some()
    );

    // Purge on a directory with no projects (returns early with 0 projects).
    let empty_ws = tmp.path().join("empty_ws");
    fs::create_dir_all(&empty_ws).expect("empty_ws");
    let purge_empty = store.delete_workspace_data(&empty_ws).expect("purge empty");
    assert_eq!(purge_empty.projects_deleted, 0);
}

#[test]
fn search_comment_and_resource_comment_fallback_line_resolution() {
    let tmp = TempDir::new().expect("temp dir");
    let src_path = tmp.path().join("locales/en/app.mf2");
    write_file(
        &src_path,
        "### BannerHeading\n\n# ExactCommentNeedle\nhello = Hello\n",
    );
    let cfg = make_config("search-fb", SourceFormat::IcuV2, &["en"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let sync = store
        .sync_project_from_disk(tmp.path(), &cfg)
        .expect("sync");

    // 1. Overwrite file without resyncing: different comment directly above entry -> returns first_comment_line.
    write_file(&src_path, "\n\n# UnrelatedHeader\nhello = Hello\n");
    let hits1 = store
        .search_project(
            sync.project_id,
            "ExactCommentNeedle",
            Some("en"),
            Some(SearchDocType::Comment),
            10,
        )
        .expect("fallback 1");
    assert_eq!(hits1.len(), 1);
    assert_eq!(hits1[0].line, Some(3));

    // 2. Overwrite file: no comment above entry, matching comment elsewhere in file -> full-file scan hits.
    write_file(&src_path, "# ExactCommentNeedle\n\n\nhello = Hello\n");
    let hits2 = store
        .search_project(
            sync.project_id,
            "ExactCommentNeedle",
            Some("en"),
            Some(SearchDocType::Comment),
            10,
        )
        .expect("fallback 2");
    assert_eq!(hits2.len(), 1);
    assert_eq!(hits2[0].line, Some(1));

    // 3. Overwrite file: no comments or resource comments at all -> both helpers return None and fall back.
    write_file(&src_path, "hello = Hello\n");
    let hits3 = store
        .search_project(
            sync.project_id,
            "ExactCommentNeedle",
            Some("en"),
            Some(SearchDocType::Comment),
            10,
        )
        .expect("fallback 3");
    assert_eq!(hits3.len(), 1);

    let rc_hits = store
        .search_project(
            sync.project_id,
            "BannerHeading",
            Some("en"),
            Some(SearchDocType::ResourceComment),
            10,
        )
        .expect("rc fallback");
    assert_eq!(rc_hits.len(), 1);
    assert_eq!(rc_hits[0].line, Some(1));
}

#[test]
fn sync_and_glossary_stat_fast_path_and_io_error_branches() {
    let tmp = TempDir::new().expect("temp dir");
    let proj_root = tmp.path().join("proj");
    let en_mf2 = proj_root.join("locales/en/app.mf2");
    let fr_mf2 = proj_root.join("locales/fr/app.mf2");

    // Multiline MF2 + lines without `=` and with empty key to exercise extract_raw_mf2_bodies.
    write_file(
        &en_mf2,
        concat!(
            "not_an_assignment_line\n",
            " = empty_key_line\n",
            "multi =\n",
            "    First line\n",
            "  Second line\n",
            "same = SameText\n",
            "change_me = OriginalSource\n",
        ),
    );
    write_file(
        &fr_mf2,
        "multi = Premiere\nsame = SameText\nchange_me = Traduit\n",
    );
    let cfg = make_config("fast-path", SourceFormat::IcuV2, &["en", "fr"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let s1 = store.sync_project_from_disk(&proj_root, &cfg).expect("s1");

    // Make `change_me` stale and check in-memory db_project_status (covers `:memory:`, untranslated, stale).
    write_file(
        &en_mf2,
        concat!(
            "not_an_assignment_line\n",
            " = empty_key_line\n",
            "multi =\n",
            "    First line\n",
            "  Second line\n",
            "same = SameText\n",
            "change_me = UpdatedSource\n",
        ),
    );
    store
        .sync_project_from_disk(&proj_root, &cfg)
        .expect("s2 stale");

    let status = store
        .db_project_status(&proj_root, &cfg)
        .expect("in-memory status");
    assert_eq!(status.db_path, ":memory:");
    let fr_sum = status
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr summary");
    assert_eq!(fr_sum.untranslated_count, 1);
    assert_eq!(fr_sum.stale_count, 1);

    // Project-scoped glossary disk insert and disk update (hits SyncGlossaryTarget::Project branches).
    let g_file = proj_root.join("glossaries/proj-terms.json");
    write_file(
        &g_file,
        r#"{
  "schema_version": 1,
  "name": "Project Terms",
  "kind": "protected",
  "source_locale": "en",
  "terms": [{ "term": "Acme", "case_sensitive": true, "exact_match": true }]
}"#,
    );
    let g_rep1 = store
        .sync_project_glossaries_from_disk(&proj_root, &cfg)
        .expect("proj gloss insert");
    assert_eq!(g_rep1.glossaries_created, 1);

    write_file(
        &g_file,
        r#"{
  "schema_version": 1,
  "name": "Project Terms Updated",
  "kind": "protected",
  "source_locale": "en",
  "terms": [{ "term": "AcmeV2", "case_sensitive": true, "exact_match": true }]
}"#,
    );
    let g_rep2 = store
        .sync_project_glossaries_from_disk(&proj_root, &cfg)
        .expect("proj gloss update");
    assert_eq!(g_rep2.glossaries_updated, 1);

    // Wait > 1s so both sync_locale_files and reconcile_glossary_file hit the O(1) stat() fast path.
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    let fast_sync = store
        .sync_project_from_disk(&proj_root, &cfg)
        .expect("fast sync");
    assert_eq!(fast_sync.files_ingested, 0);
    let fast_g = store
        .sync_project_glossaries_from_disk(&proj_root, &cfg)
        .expect("fast gloss");
    assert_eq!(fast_g.files_unchanged, 1);

    // Invalid UTF-8 in source file triggers read_to_string Io error in sync_locale_files.
    fs::write(&fr_mf2, [0xff, 0xfe, 0xfd]).expect("write invalid utf8 mf2");
    assert!(store.sync_project_from_disk(&proj_root, &cfg).is_err());

    // Target path is a directory -> write_source_file_atomic rename fails.
    fs::remove_file(&fr_mf2).expect("rm fr_mf2");
    fs::create_dir_all(&fr_mf2).expect("mkdir at fr_mf2");
    assert!(
        store
            .materialize_project_to_disk(&proj_root, &cfg, Some("fr"))
            .is_err()
    );
    fs::remove_dir_all(&fr_mf2).expect("rmdir fr_mf2");

    // Parent path is a regular file -> write_source_file_atomic create_dir_all fails.
    let blocker_root = tmp.path().join("blocker_proj");
    write_file(&blocker_root.join("locales/en/a.mf2"), "a = A\n");
    store
        .sync_project_from_disk(&blocker_root, &cfg)
        .expect("sync blocker");
    fs::remove_dir_all(blocker_root.join("locales")).expect("rm locales");
    fs::write(blocker_root.join("locales"), "file_blocker").expect("write locales file");
    assert!(
        store
            .materialize_project_to_disk(&blocker_root, &cfg, Some("en"))
            .is_err()
    );

    // Glossary write_file_atomic error paths: glossaries_dir as file, and target json as directory.
    let g_err = store
        .create_glossary(
            "ErrGloss",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(s1.project_id),
        )
        .expect("g_err");
    let g_err_path = g_err.disk_path.clone().expect("disk path");
    fs::remove_file(&g_err_path).expect("rm g_err_path");
    fs::create_dir_all(&g_err_path).expect("mkdir at g_err_path");
    assert!(store.materialize_glossary(&g_err.id).is_err());
    fs::remove_dir_all(&g_err_path).expect("rmdir g_err_path");

    // Fluent syntax edge cases: line without `=`, empty key, 2-space continuation, syntax diagnostic.
    let ftl_root = tmp.path().join("ftl_edges");
    write_file(
        &ftl_root.join("locales/en/edge.ftl"),
        concat!(
            "line_without_equals\n",
            " = empty_key\n",
            "two-space =\n",
            "  Two space continuation\n",
            "broken = { $unclosed\n",
        ),
    );
    let cfg_ftl = make_config("ftl-edges", SourceFormat::Fluent, &["en"]);
    let ftl_sync = store
        .sync_project_from_disk(&ftl_root, &cfg_ftl)
        .expect("sync ftl edges");
    assert_eq!(ftl_sync.files_checked, 1);
}

#[cfg(unix)]
#[test]
fn glossary_sync_unix_permission_and_dir_blocker_errors() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().expect("temp dir");
    let proj_root = tmp.path().join("perm_proj");
    write_file(&proj_root.join("locales/en/app.mf2"), "a = A\n");
    let cfg = make_config("perm-proj", SourceFormat::IcuV2, &["en"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let s = store
        .sync_project_from_disk(&proj_root, &cfg)
        .expect("sync");

    // 1. Create a tracked glossary, then chmod 0o000 on its file -> read error keeps tracked row.
    let g = store
        .create_glossary(
            "Locked",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(s.project_id),
        )
        .expect("create");
    let g_path = std::path::PathBuf::from(g.disk_path.clone().expect("disk path"));
    let orig_perms = fs::metadata(&g_path).expect("meta").permissions();
    fs::set_permissions(&g_path, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    let rep = store
        .sync_project_glossaries_from_disk(&proj_root, &cfg)
        .expect("sync unreadable");
    fs::set_permissions(&g_path, orig_perms).expect("restore perms");
    assert_eq!(rep.errors.len(), 1);
    assert_eq!(rep.glossaries_deleted, 0);

    // 2. Replace glossaries dir with a regular file -> write_file_atomic create_dir_all fails.
    fs::remove_dir_all(proj_root.join("glossaries")).expect("rm glossaries dir");
    fs::write(proj_root.join("glossaries"), "blocker").expect("write glossaries file");
    assert!(store.materialize_glossary(&g.id).is_err());
}

#[test]
fn workspace_scoped_glossary_does_not_leak_into_non_member_subdirectory_project() {
    let tmp = TempDir::new().expect("temp dir");
    let ws_root = tmp.path().join("repo");
    let member_root = ws_root.join("app");
    let non_member_root = ws_root.join("fixtures").join("standalone");

    // Root workspace manifest declares ONLY `app` as a member (NOT `fixtures/standalone`).
    write_file(
        &ws_root.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"RepoWorkspace\"\nmembers = [\"app\"]\n",
    );
    write_file(
        &member_root.join("polyglot.toml"),
        "version = 1\n\n[project]\nname = \"App\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\n",
    );
    write_file(&member_root.join("locales/en/ui.mf2"), "hello = Hello\n");

    write_file(
        &non_member_root.join("polyglot.toml"),
        "version = 1\n\n[project]\nname = \"StandaloneFixture\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\n",
    );
    write_file(
        &non_member_root.join("locales/en/ui.mf2"),
        "hello = Hello\n",
    );

    let member_cfg = make_config("App", SourceFormat::IcuV2, &["en"]);
    let standalone_cfg = make_config("StandaloneFixture", SourceFormat::IcuV2, &["en"]);

    let mut store = TranslationStore::open_in_memory().expect("open");
    let s_member = store
        .sync_project_from_disk(&member_root, &member_cfg)
        .expect("sync member");
    let s_standalone = store
        .sync_project_from_disk(&non_member_root, &standalone_cfg)
        .expect("sync standalone");

    // Create a workspace-scoped Protected Terms glossary on `ws_root`.
    let ws_gloss = store
        .create_glossary_with_workspace(
            "Repo Protected Terms",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(&ws_root),
            None,
        )
        .expect("create workspace glossary");
    store
        .upsert_glossary_terms(
            &ws_gloss.id,
            &[GlossaryTermUpsert {
                term: "SuperBrandToken".to_string(),
                ..Default::default()
            }],
            None,
        )
        .expect("upsert term");

    // Declared member `app` sees the workspace glossary, protected term and search hit.
    let member_glossaries = store
        .list_glossaries_for_project(s_member.project_id)
        .expect("list member glossaries");
    assert_eq!(member_glossaries.len(), 1);
    assert_eq!(member_glossaries[0].id, ws_gloss.id);

    let member_matcher = store
        .protected_term_matcher_for_project(&member_root)
        .expect("member matcher");
    assert!(member_matcher.is_exact_match("SuperBrandToken"));

    let member_hits = store
        .search_project(s_member.project_id, "SuperBrandToken", None, None, 10)
        .expect("member search");
    assert!(
        member_hits
            .iter()
            .any(|h| h.doc_type == SearchDocType::GlossaryTerm)
    );

    // Non-member subdirectory project `fixtures/standalone` MUST NOT inherit the workspace glossary.
    let standalone_glossaries = store
        .list_glossaries_for_project(s_standalone.project_id)
        .expect("list standalone glossaries");
    assert!(
        standalone_glossaries.is_empty(),
        "non-member project should not inherit workspace glossary: {standalone_glossaries:?}"
    );

    let standalone_matcher = store
        .protected_term_matcher_for_project(&non_member_root)
        .expect("standalone matcher");
    assert!(!standalone_matcher.is_exact_match("SuperBrandToken"));

    let standalone_hits = store
        .search_project(s_standalone.project_id, "SuperBrandToken", None, None, 10)
        .expect("standalone search");
    assert!(
        standalone_hits
            .iter()
            .all(|h| h.doc_type != SearchDocType::GlossaryTerm),
        "non-member search should not return workspace glossary hits: {standalone_hits:?}"
    );
}
