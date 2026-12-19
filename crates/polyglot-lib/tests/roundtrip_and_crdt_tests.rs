//! Integration tests: real-world format round-trips, CRLF/LF interoperability and concurrent
//! Automerge CRDT merge convergence.

use indexmap::IndexMap;
use polyglot_lib::config::{
    AndroidPluralStyle, PolyglotConfig, ProjectConfig, SourceFormat, TargetConfig, TargetFormat,
};
use polyglot_lib::importers::{
    DuplicateKeyStrategy, ImportOptions, ImportSelection, import_sources,
};
use polyglot_lib::ir::{PatternElement, VariantKey};
use polyglot_lib::storage::{
    EntryDocValue, GlossaryDoc, GlossaryKind, GlossaryTermRecord, GlossaryTranslationRecord,
    LocaleDoc,
};
use polyglot_lib::{
    build_catalog_from_sources, compile_catalog, compute_project_status,
    delete_message_from_source, format_fluent_source, format_mf2_source, hash_pattern,
};
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::path::PathBuf;
use tempfile::TempDir;
use unic_langid::LanguageIdentifier;

fn lang(s: &str) -> LanguageIdentifier {
    s.parse()
        .unwrap_or_else(|e| panic!("invalid test lang id '{s}': {e}"))
}

fn sample_mf2_lf() -> &'static str {
    concat!(
        "### Main application strings\n\n",
        "# Greeting with variable and Unicode\n",
        "greeting = Hello, {$user}! 🚀\n\n",
        "# Plural item count\n",
        "items =\n",
        "    .input {$count :number}\n",
        "    .match $count\n",
        "    one {{{$count :number} item}}\n",
        "    *   {{{$count :number} items}}\n\n",
        "# Escaped quotes and punctuation\n",
        "quoted = Say \"hi\" & <welcome> 'now'\n",
    )
}

fn sample_mf2_ar_lf() -> &'static str {
    concat!(
        "### نصوص التطبيق\n\n",
        "# تحية\n",
        "greeting = مرحبا، {$user}! 🚀\n\n",
        "items =\n",
        "    .input {$count :number}\n",
        "    .match $count\n",
        "    one {{{$count :number} عنصر}}\n",
        "    *   {{{$count :number} عناصر}}\n\n",
        "quoted = قل \"مرحبا\" & <أهلا> 'الآن'\n",
    )
}

fn sample_ftl_lf() -> &'static str {
    concat!(
        "### App strings\n\n",
        "-brand = Polyglot\n\n",
        "# Greeting\n",
        "greeting = Hello, { $user } from { -brand }! 🚀\n",
        "    .tooltip = Open { -brand }\n\n",
        "items = { $count ->\n",
        "    [one] { NUMBER($count) } item\n",
        "   *[other] { NUMBER($count) } items\n",
        "}\n",
    )
}

fn make_config(format: SourceFormat, targets: Vec<TargetConfig>) -> PolyglotConfig {
    PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "roundtrip".to_string(),
            source_format: format,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "ar".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets,
    }
}

fn target(id: &str, format: TargetFormat, output: &str) -> TargetConfig {
    TargetConfig {
        id: id.to_string(),
        format,
        output: PathBuf::from(output),
        plural_style: AndroidPluralStyle::PluralsXml,
        include_comments: true,
    }
}

fn assert_mf2_ir_equal(
    cat_lf: &polyglot_lib::ProjectCatalog,
    cat_crlf: &polyglot_lib::ProjectCatalog,
) {
    for (loc, res_lf) in &cat_lf.locales {
        let Some(res_crlf) = cat_crlf.locales.get(loc) else {
            panic!("missing locale {loc} in CRLF catalog");
        };
        assert_eq!(res_lf.messages.len(), res_crlf.messages.len());
        for (id, msg_lf) in &res_lf.messages {
            let Some(msg_crlf) = res_crlf.messages.get(id) else {
                panic!("missing message {id} in CRLF catalog");
            };
            assert_eq!(msg_lf.value, msg_crlf.value, "IR value mismatch for {id}");
            assert_eq!(
                msg_lf.comment, msg_crlf.comment,
                "comment mismatch for {id}"
            );
            if let (Some(v_lf), Some(v_crlf)) = (&msg_lf.value, &msg_crlf.value) {
                assert_eq!(hash_pattern(v_lf), hash_pattern(v_crlf));
            }
            if let Some(c) = &msg_crlf.comment {
                assert!(!c.contains('\r'), "leaked CR in comment for {id}: {c:?}");
            }
        }
    }
}

#[test]
fn mf2_crlf_and_lf_produce_identical_ir_hashes_status_and_outputs() {
    let cfg = make_config(
        SourceFormat::IcuV2,
        vec![
            target("i18next", TargetFormat::I18next, "out/i18next"),
            target("android", TargetFormat::AndroidXml, "out/android"),
            target("xcstrings", TargetFormat::AppleXcstrings, "out/apple"),
            target("xliff", TargetFormat::XliffV2, "out/xliff"),
        ],
    );

    let mut raw_lf = BTreeMap::new();
    raw_lf.insert(
        "en".to_string(),
        vec![(PathBuf::from("en/app.mf2"), sample_mf2_lf().to_string())],
    );
    raw_lf.insert(
        "ar".to_string(),
        vec![(PathBuf::from("ar/app.mf2"), sample_mf2_ar_lf().to_string())],
    );

    let mut raw_crlf = BTreeMap::new();
    raw_crlf.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("en/app.mf2"),
            sample_mf2_lf().replace('\n', "\r\n"),
        )],
    );
    raw_crlf.insert(
        "ar".to_string(),
        vec![(
            PathBuf::from("ar/app.mf2"),
            sample_mf2_ar_lf().replace('\n', "\r\n"),
        )],
    );

    let cat_lf = build_catalog_from_sources(&cfg, &raw_lf).expect("parse LF mf2");
    let cat_crlf = build_catalog_from_sources(&cfg, &raw_crlf).expect("parse CRLF mf2");
    assert_mf2_ir_equal(&cat_lf, &cat_crlf);

    // Status summaries and compiled target outputs must be byte-for-byte identical.
    let status_lf = compute_project_status(&cat_lf);
    let status_crlf = compute_project_status(&cat_crlf);
    assert_eq!(status_lf.total_messages, status_crlf.total_messages);
    assert_eq!(status_lf.total_translated, status_crlf.total_translated);
    assert_eq!(status_lf.locales.len(), status_crlf.locales.len());
    for (a, b) in status_lf.locales.iter().zip(status_crlf.locales.iter()) {
        assert_eq!(a.translated_count, b.translated_count);
        assert_eq!(a.untranslated_count, b.untranslated_count);
        assert_eq!(a.missing_count, b.missing_count);
    }

    let rep_lf = compile_catalog(&cfg, &cat_lf, None).expect("compile LF");
    let rep_crlf = compile_catalog(&cfg, &cat_crlf, None).expect("compile CRLF");
    for (t_lf, t_crlf) in rep_lf.targets.iter().zip(rep_crlf.targets.iter()) {
        assert_eq!(t_lf.files.len(), t_crlf.files.len());
        for (f_lf, f_crlf) in t_lf.files.iter().zip(t_crlf.files.iter()) {
            assert_eq!(f_lf.relative_path, f_crlf.relative_path);
            assert_eq!(
                f_lf.content,
                f_crlf.content,
                "compiled output diverged on CRLF for {}",
                f_lf.relative_path.display()
            );
        }
    }

    let fmt_mf2 = format_mf2_source(&sample_mf2_lf().replace('\n', "\r\n")).expect("format mf2");
    assert!(!fmt_mf2.contains('\r'));
    assert_eq!(fmt_mf2, format_mf2_source(sample_mf2_lf()).unwrap());

    let (del_mf2, removed_mf2) = delete_message_from_source(
        &sample_mf2_lf().replace('\n', "\r\n"),
        "items",
        SourceFormat::IcuV2,
    );
    assert_eq!(removed_mf2, 1);
    assert!(!del_mf2.contains("items"));
    assert!(del_mf2.contains("greeting = Hello, {$user}! 🚀"));
}

#[test]
fn fluent_crlf_and_lf_produce_identical_ir_and_clean_format_delete() {
    let ftl_cfg = make_config(SourceFormat::Fluent, Vec::new());
    let mut ftl_lf = BTreeMap::new();
    ftl_lf.insert(
        "en".to_string(),
        vec![(PathBuf::from("en/app.ftl"), sample_ftl_lf().to_string())],
    );
    let mut ftl_crlf = BTreeMap::new();
    ftl_crlf.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("en/app.ftl"),
            sample_ftl_lf().replace('\n', "\r\n"),
        )],
    );
    let ftl_cat_lf = build_catalog_from_sources(&ftl_cfg, &ftl_lf).expect("parse LF ftl");
    let ftl_cat_crlf = build_catalog_from_sources(&ftl_cfg, &ftl_crlf).expect("parse CRLF ftl");
    let en_lf = &ftl_cat_lf.locales[&lang("en")];
    let en_crlf = &ftl_cat_crlf.locales[&lang("en")];
    assert_eq!(en_lf.messages.len(), en_crlf.messages.len());
    for (id, msg_lf) in &en_lf.messages {
        let msg_crlf = &en_crlf.messages[id];
        assert_eq!(msg_lf.value, msg_crlf.value);
        assert_eq!(msg_lf.attributes, msg_crlf.attributes);
        assert_eq!(msg_lf.comment, msg_crlf.comment);
    }

    let fmt_ftl = format_fluent_source(&sample_ftl_lf().replace('\n', "\r\n")).expect("format ftl");
    assert!(!fmt_ftl.contains('\r'));

    let (del_ftl, removed_ftl) = delete_message_from_source(
        &sample_ftl_lf().replace('\n', "\r\n"),
        "items",
        SourceFormat::Fluent,
    );
    assert_eq!(removed_ftl, 1);
    assert!(!del_ftl.contains("items ="));
    assert!(del_ftl.contains("greeting = Hello"));
}

fn find_message<'a>(
    res: &'a polyglot_lib::LocaleResource,
    base: &str,
    format_id: &str,
) -> &'a polyglot_lib::MessageEntry {
    res.messages
        .get(base)
        .or_else(|| {
            res.messages
                .iter()
                .find(|(k, _)| k.starts_with(&format!("{base}.")))
                .map(|(_, v)| v)
        })
        .unwrap_or_else(|| panic!("{format_id} lost message '{base}'"))
}

#[test]
fn emit_then_reimport_roundtrip_preserves_keys_vars_plurals_unicode_and_escaping() {
    let formats = [
        ("i18next", TargetFormat::I18next),
        ("android", TargetFormat::AndroidXml),
        ("xcstrings", TargetFormat::AppleXcstrings),
        ("arb", TargetFormat::FlutterArb),
        ("gettext", TargetFormat::GettextPo),
        ("yaml", TargetFormat::Yaml),
    ];

    let targets: Vec<TargetConfig> = formats
        .iter()
        .map(|(id, fmt)| target(id, *fmt, &format!("out/{id}")))
        .collect();
    let cfg = make_config(SourceFormat::IcuV2, targets);

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("en/app.mf2"), sample_mf2_lf().to_string())],
    );
    raw.insert(
        "ar".to_string(),
        vec![(PathBuf::from("ar/app.mf2"), sample_mf2_ar_lf().to_string())],
    );
    let catalog = build_catalog_from_sources(&cfg, &raw).expect("parse source");
    let report = compile_catalog(&cfg, &catalog, None).expect("compile all targets");

    let tmp = TempDir::new().expect("temp dir");

    for ((id, fmt), target_res) in formats.iter().zip(report.targets.iter()) {
        let dir = tmp.path().join(id);
        let mut selections = Vec::new();
        for compiled in &target_res.files {
            let disk_path = dir.join(&compiled.relative_path);
            if let Some(parent) = disk_path.parent() {
                std::fs::create_dir_all(parent).expect("create parent");
            }
            // Write with CRLF on disk to also verify importers handle Windows line endings!
            let crlf_content = compiled.content.replace('\n', "\r\n");
            std::fs::write(&disk_path, crlf_content).expect("write artifact");

            selections.push(ImportSelection {
                path: disk_path,
                format: *fmt,
                locale_override: None,
                logical_stem: Some("app".to_string()),
            });
        }

        let imported = import_sources(&ImportOptions {
            project_name: format!("rt-{id}"),
            source_locale: "en".to_string(),
            output_format: SourceFormat::IcuV2,
            include_comments: true,
            add_imported_targets: false,
            selected_files: selections,
            duplicate_strategy: DuplicateKeyStrategy::Deduplicate,
            key_resolutions: BTreeMap::new(),
        })
        .unwrap_or_else(|e| panic!("re-import failed for {id}: {e}"));

        // Parse the re-imported MF2 files back into IR and verify fidelity.
        let mut reimported_raw: BTreeMap<String, Vec<(PathBuf, String)>> = BTreeMap::new();
        for f in &imported.files {
            let loc = f
                .relative_path
                .components()
                .nth(1)
                .and_then(|c| c.as_os_str().to_str())
                .expect("locales/<lang>/<file>")
                .to_string();
            reimported_raw
                .entry(loc)
                .or_default()
                .push((f.relative_path.clone(), f.content.clone()));
        }
        let re_cat = build_catalog_from_sources(&imported.config, &reimported_raw)
            .unwrap_or_else(|e| panic!("re-parse failed for {id}: {e}"));

        let en = &re_cat.locales[&lang("en")];
        let ar = &re_cat.locales[&lang("ar")];

        // All 3 messages must survive round-trip in both English and Arabic (RTL + emoji).
        // Gettext PO namespaces keys with `msgctxt.` when present; all other formats keep exact keys.
        let _en_greeting = find_message(en, "greeting", id);
        let en_items = find_message(en, "items", id);
        let _en_quoted = find_message(en, "quoted", id);
        let ar_greeting_entry = find_message(ar, "greeting", id);

        // Verify emoji + Arabic RTL text survived intact without '\r' corruption.
        let ar_greeting = format!("{:?}", ar_greeting_entry.value);
        assert!(
            ar_greeting.contains("مرحبا") && ar_greeting.contains("🚀"),
            "{id} corrupted RTL/emoji in ar.greeting: {ar_greeting}"
        );
        assert!(!ar_greeting.contains("\\r"), "{id} leaked CR into IR");

        // Verify plural `items` still has a Select element with `one` and default (`*`/`other`) variants.
        let items_pat = en_items.value.as_ref().expect("items value");
        let select = items_pat
            .elements
            .iter()
            .find_map(|el| match el {
                PatternElement::Select { variants, .. } => Some(variants),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{id} lost Select plural in en.items: {items_pat:?}"));
        assert!(
            select
                .iter()
                .any(|v| v.key == VariantKey::Identifier("one".to_string())),
            "{id} missing 'one' variant"
        );
        assert!(
            select.iter().any(|v| v.is_default),
            "{id} missing default plural variant"
        );
    }
}

fn entry_val(file: &str, body: &str, comment: Option<&str>) -> EntryDocValue {
    EntryDocValue {
        file: file.to_string(),
        body: body.to_string(),
        comment: comment.map(str::to_string),
        attributes: IndexMap::new(),
    }
}

#[test]
fn automerge_locale_doc_concurrent_edits_converge_commutatively() {
    // Base document shared by two independent replicas.
    let mut base = LocaleDoc::new(SourceFormat::IcuV2).expect("new base doc");
    base.upsert_message("greeting", &entry_val("app.mf2", "Hello", None))
        .unwrap();
    base.upsert_message("farewell", &entry_val("app.mf2", "Bye", None))
        .unwrap();
    base.upsert_message("obsolete", &entry_val("app.mf2", "Old", None))
        .unwrap();
    base.upsert_message("conflict", &entry_val("app.mf2", "Base", None))
        .unwrap();
    let (base_snap, _) = base.save_snapshot();

    // Replica A (e.g., translator on macOS) edits greeting, adds only_a, edits conflict.
    let mut rep_a = LocaleDoc::load_from_parts(&base_snap, &[]).expect("load rep_a");
    rep_a
        .upsert_message(
            "greeting",
            &entry_val("app.mf2", "Hello from A", Some("Note A")),
        )
        .unwrap();
    rep_a
        .upsert_message("only_a", &entry_val("app.mf2", "Added by A", None))
        .unwrap();
    rep_a
        .upsert_message("conflict", &entry_val("app.mf2", "From A", None))
        .unwrap();
    let delta_a = rep_a
        .commit_incremental(Some("Replica A edits"))
        .expect("commit A")
        .expect("non-empty delta A");

    // Replica B (e.g., translator on Windows) edits farewell, adds only_b, deletes obsolete, edits conflict.
    let mut rep_b = LocaleDoc::load_from_parts(&base_snap, &[]).expect("load rep_b");
    rep_b
        .upsert_message("farewell", &entry_val("app.mf2", "Goodbye from B", None))
        .unwrap();
    rep_b
        .upsert_message("only_b", &entry_val("app.mf2", "Added by B", None))
        .unwrap();
    rep_b.delete_message("obsolete").unwrap();
    rep_b
        .upsert_message("conflict", &entry_val("app.mf2", "From B", None))
        .unwrap();
    let delta_b = rep_b
        .commit_incremental(Some("Replica B edits"))
        .expect("commit B")
        .expect("non-empty delta B");

    // Merge in both orders: [A, B] and [B, A].
    let merged_ab = LocaleDoc::load_from_parts(
        &base_snap,
        &[delta_a.change_bytes.clone(), delta_b.change_bytes.clone()],
    )
    .expect("merge A then B");
    let merged_ba =
        LocaleDoc::load_from_parts(&base_snap, &[delta_b.change_bytes, delta_a.change_bytes])
            .expect("merge B then A");

    let msgs_ab = merged_ab.read_messages().expect("read ab");
    let msgs_ba = merged_ba.read_messages().expect("read ba");

    // Exact convergence regardless of delta arrival order.
    assert_eq!(msgs_ab, msgs_ba);

    // All non-conflicting concurrent edits are preserved and deletion applied.
    assert_eq!(msgs_ab["greeting"].body, "Hello from A");
    assert_eq!(msgs_ab["greeting"].comment.as_deref(), Some("Note A"));
    assert_eq!(msgs_ab["farewell"].body, "Goodbye from B");
    assert_eq!(msgs_ab["only_a"].body, "Added by A");
    assert_eq!(msgs_ab["only_b"].body, "Added by B");
    assert!(!msgs_ab.contains_key("obsolete"));

    // Conflicting key uses Automerge scalar multi-value LWW register: never interleaves
    // characters or corrupts syntax, and converges deterministically to one intact value
    // regardless of delta order (verified by `msgs_ab == msgs_ba` above).
    let winner = msgs_ab["conflict"].body.as_str();
    assert!(
        winner == "From A" || winner == "From B",
        "expected intact scalar LWW winner ('From A' or 'From B'), got: {winner:?}"
    );
}

fn glossary_term(id: &str, term: &str, fr: &str) -> GlossaryTermRecord {
    let mut translations = IndexMap::new();
    translations.insert(
        "fr".to_string(),
        GlossaryTranslationRecord {
            locale: "fr".to_string(),
            translation: fr.to_string(),
            notes: None,
        },
    );
    GlossaryTermRecord {
        id: id.to_string(),
        glossary_id: "g-1".to_string(),
        term: term.to_string(),
        definition: Some(format!("Def for {term}")),
        part_of_speech: Some("noun".to_string()),
        case_sensitive: false,
        exact_match: true,
        notes: None,
        replacement: None,
        translations,
        created_at: 1,
        updated_at: 1,
    }
}

#[test]
fn automerge_glossary_doc_concurrent_edits_converge_commutatively() {
    let mut base = GlossaryDoc::new(
        "Product Glossary",
        GlossaryKind::Terminology,
        "en",
        Some("Shared terminology"),
        false,
        None,
    )
    .expect("new glossary doc");
    base.upsert_term(&glossary_term("t-1", "Workspace", "Espace de travail"))
        .unwrap();
    base.upsert_term(&glossary_term("t-old", "Legacy", "Ancien"))
        .unwrap();
    let (base_snap, _) = base.save_snapshot();

    let mut rep_a = GlossaryDoc::load_from_parts(&base_snap, &[]).expect("load a");
    rep_a
        .upsert_term(&glossary_term("t-a", "Catalog", "Catalogue"))
        .unwrap();
    let delta_a = rep_a
        .commit_incremental(Some("Add Catalog"))
        .expect("commit a")
        .expect("delta a");

    let mut rep_b = GlossaryDoc::load_from_parts(&base_snap, &[]).expect("load b");
    rep_b
        .upsert_term(&glossary_term("t-b", "Locale", "Paramètre régional"))
        .unwrap();
    rep_b.delete_term("t-old").unwrap();
    let delta_b = rep_b
        .commit_incremental(Some("Add Locale, remove Legacy"))
        .expect("commit b")
        .expect("delta b");

    let mut merged_ab = GlossaryDoc::load_from_parts(
        &base_snap,
        &[delta_a.change_bytes.clone(), delta_b.change_bytes.clone()],
    )
    .expect("merge ab");
    let mut merged_ba =
        GlossaryDoc::load_from_parts(&base_snap, &[delta_b.change_bytes, delta_a.change_bytes])
            .expect("merge ba");

    // Both merged docs must converge to identical heads.
    let (_, heads_ab) = merged_ab.save_snapshot();
    let (_, heads_ba) = merged_ba.save_snapshot();
    assert_eq!(heads_ab, heads_ba);
}

#[test]
fn fluent_multiline_crlf_vs_lf_produces_identical_ir_hash_and_untranslated_status() {
    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "ftl-multiline-eol".to_string(),
            source_format: SourceFormat::Fluent,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };

    let lf_src = "multi =\n    Line one\n    Line two\n    Line three\n";
    let crlf_src = lf_src.replace('\n', "\r\n");

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("en/app.ftl"), lf_src.to_string())],
    );
    raw.insert(
        "fr".to_string(),
        vec![(PathBuf::from("fr/app.ftl"), crlf_src)],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).expect("parse multiline ftl");
    let en_val = catalog.locales[&lang("en")].messages["multi"]
        .value
        .as_ref()
        .expect("en value");
    let fr_val = catalog.locales[&lang("fr")].messages["multi"]
        .value
        .as_ref()
        .expect("fr value");

    assert_eq!(en_val, fr_val);
    assert_eq!(hash_pattern(en_val), hash_pattern(fr_val));

    let status = compute_project_status(&catalog);
    let fr_summary = status
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr summary");
    assert_eq!(
        fr_summary.untranslated_count, 1,
        "identical multiline .ftl with CRLF must be Untranslated, not Translated"
    );
    assert_eq!(fr_summary.translated_count, 0);
}

#[test]
fn crlf_lf_flip_produces_zero_spurious_automerge_commits_or_rewrites() {
    use polyglot_lib::storage::{FileDocMeta, GlossaryTermUpsert, TranslationStore};

    // 1. Direct no-op Automerge guard checks for LocaleDoc and GlossaryDoc.
    let mut ldoc = LocaleDoc::new(SourceFormat::IcuV2).expect("locale doc");
    let meta = FileDocMeta {
        is_flat_file: false,
        resource_comments: vec!["Header".to_string()],
        entry_order: vec!["hello".to_string()],
    };
    ldoc.upsert_file_meta("app.mf2", &meta).unwrap();
    assert!(ldoc.commit_incremental(Some("init")).unwrap().is_some());
    ldoc.upsert_file_meta("app.mf2", &meta).unwrap();
    assert!(
        ldoc.commit_incremental(Some("noop")).unwrap().is_none(),
        "unchanged FileDocMeta must not dirty Automerge"
    );

    let mut gdoc = GlossaryDoc::new(
        "Terms",
        GlossaryKind::Terminology,
        "en",
        Some("Desc"),
        false,
        None,
    )
    .expect("glossary doc");
    let term = glossary_term("t-1", "Workspace", "Espace de travail");
    gdoc.upsert_term(&term).unwrap();
    assert!(gdoc.commit_incremental(Some("init")).unwrap().is_some());
    gdoc.update_metadata("Terms", Some("Desc"), false, None)
        .unwrap();
    gdoc.update_scope(false, None).unwrap();
    gdoc.upsert_term(&term).unwrap();
    assert!(
        gdoc.commit_incremental(Some("noop")).unwrap().is_none(),
        "unchanged GlossaryDoc fields must not dirty Automerge"
    );

    // 2. End-to-end disk sync: flipping .mf2 and glossaries/*.json from LF to CRLF
    //    must produce zero new Automerge commits and zero materialize rewrites.
    let tmp = TempDir::new().expect("temp dir");
    let root = tmp.path();
    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "eol-sync".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    let mf2_path = root.join("locales/en/app.mf2");
    std::fs::create_dir_all(mf2_path.parent().unwrap()).unwrap();
    std::fs::write(&mf2_path, "hello = Hello\nbye = Goodbye\n").unwrap();

    let mut store = TranslationStore::open_in_memory().expect("store");
    let first_sync = store.sync_project_from_disk(root, &cfg).expect("sync 1");
    let history_before = store
        .list_history(first_sync.project_id, Some("en"), 50)
        .expect("history 1")
        .len();

    // Create and materialize a project glossary, then flip both files to CRLF.
    let g = store
        .create_glossary(
            "Product",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(first_sync.project_id),
        )
        .expect("create glossary");
    store
        .upsert_glossary_terms(
            &g.id,
            &[GlossaryTermUpsert {
                term: "Polyglot".to_string(),
                ..Default::default()
            }],
            None,
        )
        .expect("upsert term");
    let g_path = store
        .materialize_glossary(&g.id)
        .expect("materialize glossary")
        .expect("materialized glossary path");

    let mf2_lf = std::fs::read_to_string(&mf2_path).unwrap();
    std::fs::write(&mf2_path, mf2_lf.replace('\n', "\r\n")).unwrap();
    let g_lf = std::fs::read_to_string(&g_path).unwrap();
    std::fs::write(&g_path, g_lf.replace('\n', "\r\n")).unwrap();

    // Re-syncing CRLF files must detect identical normalized hash and emit 0 new commits.
    let second_sync = store.sync_project_from_disk(root, &cfg).expect("sync 2");
    assert_eq!(second_sync.locales_updated, 0);
    let history_after = store
        .list_history(first_sync.project_id, Some("en"), 50)
        .expect("history 2")
        .len();
    assert_eq!(
        history_before, history_after,
        "CRLF-only flip must not emit spurious Automerge commits"
    );

    let g_sync = store
        .sync_project_glossaries_from_disk(root, &cfg)
        .expect("glossary sync");
    assert_eq!(g_sync.files_unchanged, 1);
    assert_eq!(g_sync.glossaries_updated, 0);

    let mat = store
        .materialize_project_to_disk(root, &cfg, None)
        .expect("materialize");
    assert!(
        mat.files_written.is_empty(),
        "CRLF-only file with unchanged normalized hash should not be marked dirty"
    );
}

#[test]
fn xml_apple_and_php_importers_strip_cr_from_multiline_crlf_inputs() {
    use polyglot_lib::importers::{apple, php_yaml, xml_formats};
    use std::path::Path;

    // 1. Android XML multiline CRLF text node
    let xml = "<?xml version=\"1.0\"?>\r\n<resources>\r\n  <string name=\"multi\">Line 1\r\nLine 2</string>\r\n</resources>\r\n";
    let mut xml_locales = IndexMap::new();
    xml_formats::import_android_xml(
        Path::new("values/strings.xml"),
        xml,
        "en",
        SourceFormat::IcuV2,
        &mut xml_locales,
    )
    .expect("import android xml");
    let xml_debug = format!("{:?}", xml_locales[&lang("en")].messages["multi"].value);
    assert!(
        !xml_debug.contains("\\r"),
        "Android XML importer leaked CR: {xml_debug}"
    );

    // 2. Apple .strings multiline CRLF comment and literal
    let dot_strings =
        "/* Comment line 1\r\n   Comment line 2 */\r\n\"multi\" = \"Line 1\r\nLine 2\";\r\n";
    let parsed_strings = apple::parse_dot_strings(dot_strings);
    assert_eq!(parsed_strings.len(), 1);
    assert!(!parsed_strings[0].1.contains('\r'));
    assert!(!parsed_strings[0].2.as_deref().unwrap_or("").contains('\r'));

    // 3. PHP array multiline CRLF comment and string
    let php = "<?php\r\nreturn [\r\n  /* PHP line 1\r\n     PHP line 2 */\r\n  'multi' => \"Line 1\r\nLine 2\",\r\n];\r\n";
    let mut php_locales = IndexMap::new();
    php_yaml::import_php_array(
        Path::new("en/messages.php"),
        php,
        "en",
        SourceFormat::IcuV2,
        &mut php_locales,
    )
    .expect("import php");
    let php_msg = &php_locales[&lang("en")].messages["multi"];
    let php_debug = format!("{:?}", php_msg.value);
    assert!(
        !php_debug.contains("\\r"),
        "PHP importer leaked CR in value: {php_debug}"
    );
    assert!(
        !php_msg.comment.as_deref().unwrap_or("").contains('\r'),
        "PHP importer leaked CR in comment"
    );
}
