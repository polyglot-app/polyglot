//! Comprehensive unit and integration tests for non-`studio_view` GUI logic and AI modules.

mod test_helpers {
    use genai::chat::ToolCall;
    use serde_json::Value;
    use std::path::{Path, PathBuf};
    use std::sync::Once;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static DIR_SEQ: AtomicU64 = AtomicU64::new(1);
    static DB_INIT: Once = Once::new();

    /// Serializes first-time SQLite database initialization across parallel test threads.
    pub fn ensure_db_initialized() {
        DB_INIT.call_once(|| {
            let _ = polyglot_lib::TranslationStore::open_default();
        });
    }

    /// RAII temporary directory cleaned up automatically on drop.
    pub struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        pub fn new(prefix: &str) -> Self {
            let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "polyglot_gui_logic_{prefix}_{}_{}_{}",
                std::process::id(),
                nanos,
                seq
            ));
            if let Err(err) = std::fs::create_dir_all(&dir) {
                panic!("failed to create temp dir {}: {err}", dir.display());
            }
            Self { path: dir }
        }

        pub fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    pub fn make_tool_call(name: &str, args: Value) -> ToolCall {
        ToolCall {
            call_id: format!("call_{name}"),
            fn_name: name.to_string(),
            fn_arguments: args,
            thought_signatures: None,
        }
    }

    pub fn parse_json(raw: &str) -> Value {
        serde_json::from_str(raw)
            .unwrap_or_else(|err| panic!("expected valid JSON payload, got `{raw}`: {err}"))
    }
}

// ===========================================================================
// 1. ai::tools tests
// ===========================================================================

mod ai_tools_tests {
    use crate::test_helpers::{TempDir, make_tool_call, parse_json};
    use polyglot_gui::ai::tools::{
        NamedProjectHandle, ProjectHandle, ToolTarget, ToolUiEffect, describe_tool_call,
        execute_tool, execute_tool_for_target,
    };
    use polyglot_gui::workspace_model::create_sample_project_with_format;
    use polyglot_lib::{SourceFormat, TranslationStore};
    use serde_json::json;

    #[test]
    fn describe_tool_call_covers_all_tools_and_project_prefix() {
        let cases = [
            ("list_existing_locales", json!({})),
            ("list_supported_locales", json!({})),
            ("list_supported_locales", json!({"query": "  french  "})),
            ("add_locale", json!({"locale": "fr"})),
            ("add_locale", json!({})),
            ("list_source_files", json!({})),
            ("read_source_file", json!({"path": "locales/en/ui.mf2"})),
            ("read_source_file", json!({})),
            ("write_source_file", json!({"path": "locales/fr/ui.mf2"})),
            ("write_source_file", json!({})),
            ("compile_project", json!({})),
            ("get_project_status", json!({})),
            ("get_translation_diff", json!({"locale": "de"})),
            ("get_translation_diff", json!({})),
            ("upsert_translations", json!({"locale": "de"})),
            ("upsert_translations", json!({})),
            ("search_translation_memory", json!({})),
            ("search_project", json!({})),
            ("list_annotations", json!({})),
            ("add_annotation", json!({})),
            ("list_glossaries", json!({})),
            ("get_glossary_terms", json!({})),
            ("create_glossary", json!({})),
            ("upsert_glossary_terms", json!({})),
            ("delete_glossary_terms", json!({})),
            ("unknown_custom_tool", json!({})),
        ];

        for (name, args) in cases {
            let desc = describe_tool_call(name, &args);
            assert!(
                !desc.is_empty(),
                "description for `{name}` must not be empty"
            );
        }

        let prefixed = describe_tool_call("get_project_status", &json!({"project": "  web-app  "}));
        assert!(prefixed.starts_with("[web-app] "));
        assert!(prefixed.contains("Checked project status"));

        let unknown = describe_tool_call("bogus_tool", &json!({}));
        assert_eq!(unknown, "Tool `bogus_tool`");
    }

    #[tokio::test]
    async fn execute_tool_unknown_and_basic_error_paths() {
        let tmp = TempDir::new("tools_errs");
        let broken_handle = ProjectHandle::new(
            tmp.path().to_path_buf(),
            tmp.path().join("polyglot.toml"),
            SourceFormat::IcuV2,
        );

        let unknown =
            execute_tool(&broken_handle, &make_tool_call("no_such_tool", json!({}))).await;
        assert!(!unknown.ok);
        assert!(unknown.content.contains("Unknown tool"));

        // Broken/missing polyglot.toml across tools
        for (name, args) in [
            ("list_existing_locales", json!({})),
            ("get_project_status", json!({})),
            ("list_source_files", json!({})),
            ("add_locale", json!({"locale": "fr"})),
            (
                "write_source_file",
                json!({"path": "locales/en/ui.mf2", "content": "a = b"}),
            ),
            ("compile_project", json!({})),
            ("get_translation_diff", json!({"locale": "fr"})),
            (
                "upsert_translations",
                json!({"locale": "fr", "entries": []}),
            ),
            (
                "search_translation_memory",
                json!({"locale": "fr", "query": "hi"}),
            ),
            ("search_project", json!({"query": "hi"})),
            ("list_annotations", json!({})),
            ("add_annotation", json!({"key": "k", "body": "note"})),
            ("list_glossaries", json!({})),
            ("get_glossary_terms", json!({"glossary_id": "g1"})),
            ("create_glossary", json!({"name": "G"})),
            (
                "upsert_glossary_terms",
                json!({"glossary_id": "g1", "terms": []}),
            ),
            (
                "delete_glossary_terms",
                json!({"glossary_id": "g1", "terms": []}),
            ),
        ] {
            let out = execute_tool(&broken_handle, &make_tool_call(name, args)).await;
            assert!(
                !out.ok,
                "tool `{name}` should fail when polyglot.toml is missing"
            );
        }

        // Missing required arguments
        let missing_cases = [
            ("add_locale", json!({})),
            ("read_source_file", json!({})),
            ("write_source_file", json!({})),
            ("write_source_file", json!({"path": "polyglot.toml"})),
            ("get_translation_diff", json!({})),
            ("upsert_translations", json!({})),
            ("upsert_translations", json!({"locale": "fr"})),
            (
                "upsert_translations",
                json!({"locale": "fr", "entries": "not-an-array"}),
            ),
            ("search_translation_memory", json!({})),
            ("search_translation_memory", json!({"locale": "fr"})),
            ("search_project", json!({})),
            ("add_annotation", json!({})),
            ("add_annotation", json!({"key": "hello"})),
            ("get_glossary_terms", json!({})),
            ("create_glossary", json!({})),
            (
                "create_glossary",
                json!({"name": "Bad", "kind": "invalid_kind"}),
            ),
            ("upsert_glossary_terms", json!({})),
            ("upsert_glossary_terms", json!({"glossary_id": "g1"})),
            (
                "upsert_glossary_terms",
                json!({"glossary_id": "g1", "terms": "bad"}),
            ),
            ("delete_glossary_terms", json!({})),
        ];
        for (name, args) in missing_cases {
            let out = execute_tool(&broken_handle, &make_tool_call(name, args)).await;
            assert!(!out.ok, "tool `{name}` should reject missing/invalid args");
        }

        // Oversized write payload (> 2 MiB)
        let huge = "a".repeat(2 * 1024 * 1024 + 16);
        let huge_out = execute_tool(
            &broken_handle,
            &make_tool_call(
                "write_source_file",
                json!({"path": "polyglot.toml", "content": huge}),
            ),
        )
        .await;
        assert!(!huge_out.ok);
        assert!(huge_out.content.contains("maximum allowed size"));
    }

    #[tokio::test]
    async fn execute_tool_workspace_dispatch_resolution_and_status() {
        crate::test_helpers::ensure_db_initialized();
        let tmp = TempDir::new("tools_ws");
        let app_dir = tmp.path().join("web-app");
        let broken_dir = tmp.path().join("broken-pkg");
        std::fs::create_dir_all(&app_dir).unwrap_or_else(|e| panic!("mkdir app: {e}"));
        std::fs::create_dir_all(&broken_dir).unwrap_or_else(|e| panic!("mkdir broken: {e}"));
        let app_cfg = create_sample_project_with_format(&app_dir, SourceFormat::IcuV2)
            .unwrap_or_else(|e| panic!("scaffold: {e}"));

        let target = ToolTarget::Workspace {
            projects: vec![
                NamedProjectHandle {
                    name: "MyWebApp".to_string(),
                    handle: ProjectHandle::new(app_dir.clone(), app_cfg, SourceFormat::IcuV2),
                },
                NamedProjectHandle {
                    name: "BrokenPkg".to_string(),
                    handle: ProjectHandle::new(
                        broken_dir.clone(),
                        broken_dir.join("polyglot.toml"),
                        SourceFormat::IcuV2,
                    ),
                },
            ],
        };

        // Workspace-level list_supported_locales
        let sup = execute_tool_for_target(
            &target,
            &make_tool_call("list_supported_locales", json!({"query": "es"})),
        )
        .await;
        assert!(sup.ok);
        let sup_json = parse_json(&sup.content);
        assert!(sup_json["count"].as_u64().unwrap_or(0) > 0);

        // Workspace-level get_project_status with one broken member
        let status =
            execute_tool_for_target(&target, &make_tool_call("get_project_status", json!({})))
                .await;
        assert!(status.ok);
        let status_json = parse_json(&status.content);
        assert_eq!(status_json["project_count"], 2);
        assert!(status_json["projects"][1]["error"].is_string());

        // Empty project name -> error
        let empty_proj = execute_tool_for_target(
            &target,
            &make_tool_call("list_existing_locales", json!({"project": "   "})),
        )
        .await;
        assert!(!empty_proj.ok);

        // Case-insensitive project name resolution
        let ci_match = execute_tool_for_target(
            &target,
            &make_tool_call("list_existing_locales", json!({"project": "mywebapp"})),
        )
        .await;
        assert!(ci_match.ok);
        assert!(ci_match.summary.starts_with("[MyWebApp] "));

        // Directory-name fallback resolution ("web-app")
        let dir_match = execute_tool_for_target(
            &target,
            &make_tool_call(
                "list_source_files",
                json!({"project": "web-app", "locale": "en"}),
            ),
        )
        .await;
        assert!(dir_match.ok);
        assert!(dir_match.summary.starts_with("[MyWebApp] "));
        let files_json = parse_json(&dir_match.content);
        assert!(files_json["files_by_locale"]["en"].is_array());
    }

    #[tokio::test]
    async fn execute_tool_source_files_paths_single_file_layout_and_compile() {
        crate::test_helpers::ensure_db_initialized();
        let tmp = TempDir::new("tools_files");
        let cfg_path = tmp.path().join("polyglot.toml");
        let locales_dir = tmp.path().join("locales");
        std::fs::create_dir_all(&locales_dir).unwrap_or_else(|e| panic!("mkdir: {e}"));

        // Single-file layout (`locales/en.mf2`), no target locales -> status completion is n/a
        std::fs::write(
            &cfg_path,
            "version = 1\n\n[project]\nname = \"SingleFile\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n",
        )
        .unwrap_or_else(|e| panic!("write toml: {e}"));
        std::fs::write(locales_dir.join("en.mf2"), "hello = Hello world\n")
            .unwrap_or_else(|e| panic!("write en.mf2: {e}"));

        let handle = ProjectHandle::new(
            tmp.path().to_path_buf(),
            cfg_path.clone(),
            SourceFormat::IcuV2,
        );

        // Status with 0 target locales -> overall_completion_percent is null ("n/a")
        let st = execute_tool(&handle, &make_tool_call("get_project_status", json!({}))).await;
        assert!(st.ok);
        assert!(st.detail.as_deref().unwrap_or("").contains("n/a"));

        // Clean compile (0 errors, 0 warnings)
        let comp = execute_tool(&handle, &make_tool_call("compile_project", json!({}))).await;
        assert!(comp.ok);
        assert!(matches!(
            comp.ui_effect,
            Some(ToolUiEffect::CompileFinished { .. })
        ));

        // add_locale on single-file layout hits `locales/<loc>.mf2` expected_files branch
        let added = execute_tool(
            &handle,
            &make_tool_call("add_locale", json!({"locale": "fr"})),
        )
        .await;
        assert!(added.ok);
        let added_json = parse_json(&added.content);
        assert_eq!(added_json["already_present"], false);
        assert_eq!(added_json["expected_files"][0], "locales/fr.mf2");

        // Adding same locale again hits `already_present == true`
        let added_again = execute_tool(
            &handle,
            &make_tool_call("add_locale", json!({"locale": "fr"})),
        )
        .await;
        assert!(added_again.ok);
        assert!(
            added_again
                .detail
                .as_deref()
                .unwrap_or("")
                .contains("Already configured")
        );

        // list_source_files with matching and non-matching locale filter
        let list_all = execute_tool(&handle, &make_tool_call("list_source_files", json!({}))).await;
        assert!(list_all.ok);
        let list_miss = execute_tool(
            &handle,
            &make_tool_call("list_source_files", json!({"locale": "ja"})),
        )
        .await;
        assert!(list_miss.ok);
        let miss_json = parse_json(&list_miss.content);
        assert!(
            miss_json["files_by_locale"]
                .as_object()
                .is_some_and(|m| m.is_empty())
        );

        // Path validation edge cases in read_source_file
        for bad_path in ["", "   ", ".", "./", "locales/does_not_exist.mf2"] {
            let res = execute_tool(
                &handle,
                &make_tool_call("read_source_file", json!({"path": bad_path})),
            )
            .await;
            assert!(!res.ok, "read_source_file should reject `{bad_path}`");
        }

        // Write valid source file -> syncs to store
        let written = execute_tool(
            &handle,
            &make_tool_call(
                "write_source_file",
                json!({"path": "locales/fr.mf2", "content": "hello = Bonjour le monde\n"}),
            ),
        )
        .await;
        assert!(written.ok);

        // Empty source dir fallback in compute_expected_locale_files
        let empty_tmp = TempDir::new("tools_empty_src");
        let empty_cfg = empty_tmp.path().join("polyglot.toml");
        std::fs::create_dir_all(empty_tmp.path().join("locales/en"))
            .unwrap_or_else(|e| panic!("mkdir: {e}"));
        std::fs::write(
            &empty_cfg,
            "version = 1\n\n[project]\nname = \"EmptySrc\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n",
        )
        .unwrap_or_else(|e| panic!("write toml: {e}"));
        let empty_handle = ProjectHandle::new(
            empty_tmp.path().to_path_buf(),
            empty_cfg,
            SourceFormat::IcuV2,
        );
        let add_de = execute_tool(
            &empty_handle,
            &make_tool_call("add_locale", json!({"locale": "de"})),
        )
        .await;
        assert!(add_de.ok);
        let add_de_json = parse_json(&add_de.content);
        assert_eq!(add_de_json["expected_files"][0], "locales/de/messages.mf2");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn execute_tool_rejects_symlink_escaping_project_root() {
        let tmp = TempDir::new("tools_symlink");
        let outside = TempDir::new("tools_outside");
        let secret = outside.path().join("secret.mf2");
        std::fs::write(&secret, "secret = top-secret\n").unwrap_or_else(|e| panic!("write: {e}"));

        let cfg = create_sample_project_with_format(tmp.path(), SourceFormat::IcuV2)
            .unwrap_or_else(|e| panic!("scaffold: {e}"));
        let link_path = tmp.path().join("locales/en/escape.mf2");
        std::os::unix::fs::symlink(&secret, &link_path).unwrap_or_else(|e| panic!("symlink: {e}"));

        let handle = ProjectHandle::new(tmp.path().to_path_buf(), cfg, SourceFormat::IcuV2);
        let res = execute_tool(
            &handle,
            &make_tool_call("read_source_file", json!({"path": "locales/en/escape.mf2"})),
        )
        .await;
        assert!(!res.ok);
        assert!(res.content.contains("symlink") || res.content.contains("outside"));
    }

    #[tokio::test]
    async fn execute_tool_cat_store_diff_upsert_search_annotations_and_glossaries() {
        crate::test_helpers::ensure_db_initialized();
        let tmp = TempDir::new("tools_cat");
        let cfg = create_sample_project_with_format(tmp.path(), SourceFormat::IcuV2)
            .unwrap_or_else(|e| panic!("scaffold: {e}"));
        let handle = ProjectHandle::new(tmp.path().to_path_buf(), cfg, SourceFormat::IcuV2);

        // Add French locale so we can diff and upsert translations
        let add_fr = execute_tool(
            &handle,
            &make_tool_call("add_locale", json!({"locale": "fr"})),
        )
        .await;
        assert!(add_fr.ok);

        // 1. get_translation_diff
        let diff = execute_tool(
            &handle,
            &make_tool_call(
                "get_translation_diff",
                json!({"locale": "fr", "states": ["missing", "untranslated"], "limit": 20, "offset": 0}),
            ),
        )
        .await;
        assert!(diff.ok, "diff failed: {}", diff.content);
        let diff_json = parse_json(&diff.content);
        assert!(diff_json["missing_count"].as_u64().unwrap_or(0) > 0);

        // 2. upsert_translations
        let upsert = execute_tool(
            &handle,
            &make_tool_call(
                "upsert_translations",
                json!({
                    "locale": "fr",
                    "entries": [
                        {
                            "file_stem": "messages",
                            "key": "welcome",
                            "body": "Bienvenue sur Polyglot !"
                        }
                    ]
                }),
            ),
        )
        .await;
        assert!(upsert.ok, "upsert failed: {}", upsert.content);
        let upsert_json = parse_json(&upsert.content);
        assert_eq!(upsert_json["ok"], true);
        assert_eq!(upsert_json["updated_count"], 1);
        assert!(matches!(
            upsert.ui_effect,
            Some(ToolUiEffect::ProjectFilesChanged { .. })
        ));

        // 3. search_translation_memory
        let tm = execute_tool(
            &handle,
            &make_tool_call(
                "search_translation_memory",
                json!({"locale": "fr", "query": "Welcome", "limit": 5}),
            ),
        )
        .await;
        assert!(tm.ok, "search_tm failed: {}", tm.content);
        let tm_json = parse_json(&tm.content);
        assert!(tm_json["matches"].is_array());

        // 4. search_project
        let search = execute_tool(
            &handle,
            &make_tool_call(
                "search_project",
                json!({"query": "Bienvenue", "locale": "fr", "doc_type": "message", "limit": 10}),
            ),
        )
        .await;
        assert!(search.ok, "search_project failed: {}", search.content);
        let search_json = parse_json(&search.content);
        assert!(!search_json["hits"].as_array().is_none_or(Vec::is_empty));

        // 5. add_annotation & list_annotations
        let add_ann = execute_tool(
            &handle,
            &make_tool_call(
                "add_annotation",
                json!({"key": "welcome", "locale": "fr", "body": "Keep formal tone"}),
            ),
        )
        .await;
        assert!(add_ann.ok, "add_annotation failed: {}", add_ann.content);

        let list_ann = execute_tool(
            &handle,
            &make_tool_call(
                "list_annotations",
                json!({"key": "welcome", "locale": "fr", "only_unresolved": true}),
            ),
        )
        .await;
        assert!(list_ann.ok, "list_annotations failed: {}", list_ann.content);
        let ann_json = parse_json(&list_ann.content);
        assert_eq!(ann_json["annotations"].as_array().map(Vec::len), Some(1));

        // 6. Glossary lifecycle: create -> list -> upsert terms -> get terms -> delete terms
        let create_g = execute_tool(
            &handle,
            &make_tool_call(
                "create_glossary",
                json!({
                    "name": "Test Brand Terms",
                    "kind": "protected",
                    "description": "Protected brand names",
                    "is_global": false
                }),
            ),
        )
        .await;
        assert!(create_g.ok, "create_glossary failed: {}", create_g.content);
        let created_json = parse_json(&create_g.content);
        let glossary_id = created_json["id"]
            .as_str()
            .unwrap_or_else(|| panic!("glossary id missing: {created_json}"))
            .to_string();

        let list_g = execute_tool(&handle, &make_tool_call("list_glossaries", json!({}))).await;
        assert!(list_g.ok);
        let list_g_json = parse_json(&list_g.content);
        assert!(
            list_g_json["glossaries"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|g| g["id"] == glossary_id))
        );

        let upsert_t = execute_tool(
            &handle,
            &make_tool_call(
                "upsert_glossary_terms",
                json!({
                    "glossary_id": glossary_id,
                    "terms": [
                        {"term": "Polyglot", "case_sensitive": true, "notes": "Product name"},
                        {"term": "ICU", "case_sensitive": true}
                    ]
                }),
            ),
        )
        .await;
        assert!(
            upsert_t.ok,
            "upsert_glossary_terms failed: {}",
            upsert_t.content
        );
        assert_eq!(parse_json(&upsert_t.content)["saved_count"], 2);

        let get_t = execute_tool(
            &handle,
            &make_tool_call(
                "get_glossary_terms",
                json!({"glossary_id": glossary_id, "query": "Poly"}),
            ),
        )
        .await;
        assert!(get_t.ok);
        let get_t_json = parse_json(&get_t.content);
        assert_eq!(get_t_json["terms"].as_array().map(Vec::len), Some(1));

        let del_t = execute_tool(
            &handle,
            &make_tool_call(
                "delete_glossary_terms",
                json!({"glossary_id": glossary_id, "terms": ["ICU"]}),
            ),
        )
        .await;
        assert!(del_t.ok);
        assert_eq!(parse_json(&del_t.content)["deleted_count"], 1);

        // Cleanup test glossary from default store
        if let Ok(store) = TranslationStore::open_default() {
            let _ = store.delete_glossary(&glossary_id);
        }
    }
}

// ===========================================================================
// 2. workspace_model tests
// ===========================================================================

mod workspace_model_tests {
    use crate::test_helpers::TempDir;
    use polyglot_gui::workspace_model::{
        ActiveDocument, CompileStatus, LoadedProject, OpenPathResult, TreeNodeKind, WorkspaceModel,
        compile_and_write_async, create_sample_project_with_format, normalize_locale_file_name,
        output_group_name, source_file_extension,
    };
    use polyglot_lib::{
        BuildReport, CompiledFile, GlossaryKind, ProjectStatusSummary, SourceFormat,
        TargetCompileResult, TargetFormat, TranslationStore,
    };
    use std::path::PathBuf;

    #[test]
    fn compile_status_labels_and_output_group_names_cover_all_variants() {
        for status in [
            CompileStatus::NoProject,
            CompileStatus::NeedsSetup,
            CompileStatus::UpToDate,
            CompileStatus::Dirty,
            CompileStatus::Compiling,
            CompileStatus::Warnings(2),
            CompileStatus::Errors(3),
        ] {
            assert!(!status.label().is_empty());
        }

        let all_formats = [
            TargetFormat::AppleXcstrings,
            TargetFormat::AppleStrings,
            TargetFormat::AppleXcloc,
            TargetFormat::ApplePlist,
            TargetFormat::AndroidXml,
            TargetFormat::FlutterArb,
            TargetFormat::Fluent,
            TargetFormat::RustKeys,
            TargetFormat::IcuV1,
            TargetFormat::IcuV2,
            TargetFormat::I18next,
            TargetFormat::NextIntl,
            TargetFormat::Csv,
            TargetFormat::Tsv,
            TargetFormat::GettextPo,
            TargetFormat::GettextPot,
            TargetFormat::XliffV1,
            TargetFormat::XliffV2,
            TargetFormat::XliffV21,
            TargetFormat::XliffV22,
            TargetFormat::QtTsId,
            TargetFormat::QtTsContext,
            TargetFormat::WindowsResjson,
            TargetFormat::WindowsRc,
            TargetFormat::WixWxl,
            TargetFormat::WindowsResw,
            TargetFormat::WpfXaml,
            TargetFormat::DotnetResx,
            TargetFormat::MozillaDtd,
            TargetFormat::GoI18nJson,
            TargetFormat::GoI18nToml,
            TargetFormat::ComposeResources,
            TargetFormat::VueI18nJson,
            TargetFormat::VueI18nYaml,
            TargetFormat::JavaProperties,
            TargetFormat::Yaml,
            TargetFormat::RubyI18n,
            TargetFormat::PhpArray,
            TargetFormat::LaravelJson,
            TargetFormat::Toml,
            TargetFormat::ChromeJson,
            TargetFormat::ReactIntlJson,
            TargetFormat::AngularTranslateJson,
            TargetFormat::NetteNeon,
        ];
        for fmt in all_formats {
            assert!(!output_group_name(fmt).is_empty());
        }
        assert_eq!(source_file_extension(SourceFormat::IcuV2), "mf2");
    }

    #[test]
    fn loaded_project_handles_missing_unconfigured_invalid_and_output_paths() {
        let tmp = TempDir::new("ws_loaded");
        assert!(LoadedProject::load(&tmp.path().join("nope")).is_err());

        // Unconfigured draft with empty name -> falls back to dir name, NeedsSetup
        let uncfg_dir = tmp.path().join("my-draft");
        std::fs::create_dir_all(&uncfg_dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
        std::fs::write(
            uncfg_dir.join("polyglot.toml"),
            "version = 1\n\n[project]\nname = \"\"\nsource_dir = \"locales\"\n",
        )
        .unwrap_or_else(|e| panic!("write: {e}"));
        let draft_proj = LoadedProject::load(&uncfg_dir).unwrap_or_else(|e| panic!("load: {e}"));
        assert!(!draft_proj.is_configured);
        assert_eq!(draft_proj.status, CompileStatus::NeedsSetup);
        assert_eq!(draft_proj.config.project.name, "my-draft");
        assert_eq!(draft_proj.default_open_file(), draft_proj.config_path);

        // Invalid TOML with single-quoted name -> extract_raw_name single-quote branch
        let bad_dir = tmp.path().join("bad-proj");
        std::fs::create_dir_all(&bad_dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
        std::fs::write(
            bad_dir.join("polyglot.toml"),
            "[project]\nname = 'SingleQuoted'\nbroken = [[\n",
        )
        .unwrap_or_else(|e| panic!("write: {e}"));
        let bad_proj = LoadedProject::load(&bad_dir).unwrap_or_else(|e| panic!("load: {e}"));
        assert!(bad_proj.config_error.is_some());
        assert_eq!(bad_proj.config.project.name, "SingleQuoted");

        // Invalid TOML without name -> falls back to directory name
        std::fs::write(bad_dir.join("polyglot.toml"), "broken = [[\n")
            .unwrap_or_else(|e| panic!("write: {e}"));
        let bad_proj2 = LoadedProject::load(&bad_dir).unwrap_or_else(|e| panic!("load: {e}"));
        assert_eq!(bad_proj2.config.project.name, "bad-proj");

        // output_display_path: single-file target, multi-file target, and unknown target fallback
        let cfg_dir = tmp.path().join("out-paths");
        std::fs::create_dir_all(&cfg_dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
        std::fs::write(
            cfg_dir.join("polyglot.toml"),
            r#"version = 1

[project]
name = "OutPaths"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "csv_single"
format = "csv"
output = "dist/all.csv"

[[targets]]
id = "android"
format = "android_xml"
output = "dist/android"
"#,
        )
        .unwrap_or_else(|e| panic!("write: {e}"));
        std::fs::create_dir_all(cfg_dir.join("locales/fr"))
            .unwrap_or_else(|e| panic!("mkdir: {e}"));
        std::fs::write(cfg_dir.join("locales/fr/ui.mf2"), "k = v\n")
            .unwrap_or_else(|e| panic!("write: {e}"));
        let proj = LoadedProject::load(&cfg_dir).unwrap_or_else(|e| panic!("load: {e}"));
        // default_open_file when source_locale has no files falls back to another locale's file
        assert!(proj.default_open_file().ends_with("ui.mf2"));

        let csv_res = TargetCompileResult {
            target_id: "csv_single".to_string(),
            format: TargetFormat::Csv,
            files: vec![],
            diagnostics: vec![],
        };
        let android_res = TargetCompileResult {
            target_id: "android".to_string(),
            format: TargetFormat::AndroidXml,
            files: vec![],
            diagnostics: vec![],
        };
        let unknown_res = TargetCompileResult {
            target_id: "unknown".to_string(),
            format: TargetFormat::Json_dummy_check(),
            files: vec![],
            diagnostics: vec![],
        };
        let dummy_file = CompiledFile {
            relative_path: PathBuf::from("values/strings.xml"),
            content: String::new(),
        };
        assert_eq!(
            proj.output_display_path(&csv_res, &dummy_file),
            "dist/all.csv"
        );
        assert!(
            proj.output_display_path(&android_res, &dummy_file)
                .ends_with("values/strings.xml")
        );
        assert_eq!(
            proj.output_display_path(&unknown_res, &dummy_file),
            "values/strings.xml"
        );
    }

    trait DummyFormatExt {
        #[allow(non_snake_case)]
        fn Json_dummy_check() -> TargetFormat {
            TargetFormat::I18next
        }
    }
    impl DummyFormatExt for TargetFormat {}

    fn assert_out_of_range_workspace_ops_are_safe(
        model: &mut WorkspaceModel,
        missing: &std::path::Path,
    ) {
        assert!(model.open_path(missing).is_err());
        assert!(model.workspace_member_project_indices(99).is_empty());
        assert!(model.reload_workspace(99).is_err());
        assert_eq!(model.close_workspace(99), None);
        assert!(model.select_project(99).is_none());
        assert_eq!(model.close_project(99), None);
        assert!(!model.mark_project_missing(99));
    }

    #[test]
    fn workspace_open_reload_close_and_broken_workspace_lifecycle() {
        let tmp = TempDir::new("ws_multi");
        let p1 = tmp.path().join("p1");
        let p2 = tmp.path().join("p2");
        let p3 = tmp.path().join("p3");
        for d in [&p1, &p2, &p3] {
            std::fs::create_dir_all(d).unwrap_or_else(|e| panic!("mkdir: {e}"));
            create_sample_project_with_format(d, SourceFormat::IcuV2)
                .unwrap_or_else(|e| panic!("scaffold: {e}"));
        }

        let ws1_cfg = tmp.path().join("polyglot.toml");
        std::fs::write(
            &ws1_cfg,
            "version = 1\n\n[workspace]\nname = \"MainWS\"\nmembers = [\"p1\", \"p2\"]\n",
        )
        .unwrap_or_else(|e| panic!("write ws1: {e}"));

        let mut model = WorkspaceModel::new();
        assert_out_of_range_workspace_ops_are_safe(&mut model, &tmp.path().join("missing"));

        // Open workspace and reopen it (hits upsert_workspace existing branch)
        let res1 = model
            .open_path(&ws1_cfg)
            .unwrap_or_else(|e| panic!("open ws1: {e}"));
        assert!(matches!(
            res1,
            OpenPathResult::Workspace {
                workspace_ix: 0,
                ..
            }
        ));
        let res2 = model
            .open_path(&ws1_cfg)
            .unwrap_or_else(|e| panic!("reopen ws1: {e}"));
        assert!(matches!(
            res2,
            OpenPathResult::Workspace {
                workspace_ix: 0,
                ..
            }
        ));
        assert_eq!(model.workspaces.len(), 1);

        // Workspace summary selection and status cache lookup
        model.set_active_workspace_summary(0);
        assert!(model.is_viewing_workspace_summary());
        model.clear_workspace_summary();
        assert!(!model.is_viewing_workspace_summary());

        let canon0 = model.projects[0]
            .config_path
            .canonicalize()
            .unwrap_or_else(|_| model.projects[0].config_path.clone());
        model
            .status_cache
            .insert(canon0, ProjectStatusSummary::default());
        assert!(model.status_summary_for_project(0).is_some());

        // Reload workspace: add p3 and remove p2
        std::fs::write(
            &ws1_cfg,
            "version = 1\n\n[workspace]\nname = \"MainWS\"\nmembers = [\"p1\", \"p3\"]\n",
        )
        .unwrap_or_else(|e| panic!("write ws1 updated: {e}"));
        let added = model
            .reload_workspace(0)
            .unwrap_or_else(|e| panic!("reload ws1: {e}"));
        assert_eq!(added.len(), 1);
        assert_eq!(model.projects.len(), 2);

        // Reload workspace when manifest becomes a project manifest -> Err + config_error
        std::fs::write(
            &ws1_cfg,
            "version = 1\n\n[project]\nname = \"Wrong\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n",
        )
        .unwrap_or_else(|e| panic!("write project manifest: {e}"));
        assert!(model.reload_workspace(0).is_err());
        assert!(model.workspaces[0].config_error.is_some());

        // Tree descriptor with broken workspace claims nested projects
        let tree = model.build_tree_descriptors();
        assert_eq!(tree.len(), 1);
        assert!(matches!(
            model.node_lookup.get(&tree[0].id),
            Some(TreeNodeKind::WorkspaceRoot { workspace_ix: 0 })
        ));

        // Reload workspace with broken TOML -> Err
        std::fs::write(&ws1_cfg, "[workspace]\nname = \"BrokenWS\"\nbroken = [[\n")
            .unwrap_or_else(|e| panic!("write broken ws: {e}"));
        assert!(model.reload_workspace(0).is_err());

        // Open a second broken workspace directly via open_path
        let ws2_dir = tmp.path().join("ws2");
        std::fs::create_dir_all(&ws2_dir).unwrap_or_else(|e| panic!("mkdir ws2: {e}"));
        std::fs::write(
            ws2_dir.join("polyglot.toml"),
            "[workspace]\nname = \"SecondBroken\"\nbad = [[\n",
        )
        .unwrap_or_else(|e| panic!("write ws2: {e}"));
        let ws2_res = model
            .open_path(&ws2_dir)
            .unwrap_or_else(|e| panic!("open broken ws2: {e}"));
        assert!(matches!(
            ws2_res,
            OpenPathResult::Workspace {
                workspace_ix: 1,
                ..
            }
        ));

        // Closing workspace 0 adjusts active_workspace_summary_ix (1 -> 0) and then clears it
        model.set_active_workspace_summary(1);
        model.close_workspace(0);
        assert_eq!(model.active_workspace_summary_ix, Some(0));
        model.close_workspace(0);
        assert_eq!(model.active_workspace_summary_ix, None);
    }

    fn exercise_target_removal_and_reload_transitions(
        model: &mut WorkspaceModel,
        ix: usize,
        root: &std::path::Path,
        cfg_path: &std::path::Path,
    ) {
        assert!(model.remove_output_targets(99, &["t_json".into()]).is_err());
        assert!(model.remove_output_targets(ix, &[]).is_err());
        assert!(
            model
                .remove_output_targets(ix, &["nonexistent".into()])
                .is_err()
        );

        let dist_dir = root.join("dist/i18next/en");
        std::fs::create_dir_all(&dist_dir).unwrap_or_else(|e| panic!("mkdir dist: {e}"));
        std::fs::write(dist_dir.join("translation.json"), "{}")
            .unwrap_or_else(|e| panic!("write json: {e}"));
        std::fs::write(root.join("dist/out.csv"), "key,en\n")
            .unwrap_or_else(|e| panic!("write csv: {e}"));

        let report = BuildReport {
            project_name: "MutProj".to_string(),
            source_locale: "en".to_string(),
            locales: vec!["en".to_string()],
            targets: vec![
                TargetCompileResult {
                    target_id: "t_json".to_string(),
                    format: TargetFormat::I18next,
                    files: vec![CompiledFile {
                        relative_path: PathBuf::from("en/translation.json"),
                        content: "{}".to_string(),
                    }],
                    diagnostics: vec![],
                },
                TargetCompileResult {
                    target_id: "t_csv".to_string(),
                    format: TargetFormat::Csv,
                    files: vec![CompiledFile {
                        relative_path: PathBuf::from("out.csv"),
                        content: "key,en\n".to_string(),
                    }],
                    diagnostics: vec![],
                },
            ],
            catalog_diagnostics: vec![],
            status: ProjectStatusSummary::default(),
        };
        let cfg_clone = model.projects[ix].config.clone();
        model.apply_compile_result(99, cfg_clone.clone(), report.clone());
        model.apply_compile_result(ix, cfg_clone.clone(), report);
        model.projects[ix].set_active_output(0, 0);

        let (_, _, removed_active) = model
            .remove_output_targets(ix, &["t_json".into(), "t_csv".into()])
            .unwrap_or_else(|e| panic!("remove targets: {e}"));
        assert!(removed_active);
        assert!(!root.join("dist/out.csv").exists());
        assert!(!root.join("dist/i18next/en/translation.json").exists());

        let empty_report = BuildReport {
            project_name: "MutProj".to_string(),
            source_locale: "en".to_string(),
            locales: vec!["en".to_string()],
            targets: vec![],
            catalog_diagnostics: vec![],
            status: ProjectStatusSummary::default(),
        };
        model.apply_compile_result(ix, cfg_clone, empty_report);
        assert!(matches!(
            model.projects[ix].active_doc,
            Some(ActiveDocument::Source { .. })
        ));

        assert!(model.reload_project(99).is_ok());
        std::fs::write(cfg_path, "invalid = [[\n").unwrap_or_else(|e| panic!("write bad: {e}"));
        model
            .reload_project(ix)
            .unwrap_or_else(|e| panic!("reload bad: {e}"));
        assert!(model.projects[ix].config_error.is_some());

        std::fs::write(
            cfg_path,
            "version = 1\n\n[project]\nname = \"Draft\"\nsource_dir = \"locales\"\n",
        )
        .unwrap_or_else(|e| panic!("write draft: {e}"));
        model
            .reload_project(ix)
            .unwrap_or_else(|e| panic!("reload draft: {e}"));
        assert_eq!(model.projects[ix].status, CompileStatus::NeedsSetup);

        std::fs::remove_file(cfg_path).unwrap_or_else(|e| panic!("rm toml: {e}"));
        model
            .reload_project(ix)
            .unwrap_or_else(|e| panic!("reload missing: {e}"));
        assert!(model.projects[ix].is_missing);
        assert!(!model.mark_project_missing(ix));
    }

    #[test]
    fn workspace_file_locale_target_mutations_and_reopen_state() {
        let tmp = TempDir::new("ws_mutations");
        let cfg_path = tmp.path().join("polyglot.toml");
        let locales_dir = tmp.path().join("locales");
        std::fs::create_dir_all(&locales_dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
        std::fs::write(
            &cfg_path,
            r#"version = 1

[project]
name = "MutProj"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "t_json"
format = "i18next"
output = "dist/i18next"

[[targets]]
id = "t_csv"
format = "csv"
output = "dist/out.csv"
"#,
        )
        .unwrap_or_else(|e| panic!("write toml: {e}"));
        // Flat single-file layout for fr (`locales/fr.mf2`) and directory layout for en
        std::fs::create_dir_all(locales_dir.join("en")).unwrap_or_else(|e| panic!("mkdir en: {e}"));
        std::fs::write(locales_dir.join("en/ui.mf2"), "hello = Hello\n")
            .unwrap_or_else(|e| panic!("write en: {e}"));
        std::fs::write(locales_dir.join("fr.mf2"), "hello = Bonjour\n")
            .unwrap_or_else(|e| panic!("write fr: {e}"));

        let mut model = WorkspaceModel::new();
        let ix = model
            .open_project(&cfg_path)
            .unwrap_or_else(|e| panic!("open: {e}"));

        // target_output_paths_preview
        assert!(
            model
                .target_output_paths_preview(99, &["t_json".into()])
                .is_empty()
        );
        let preview = model.target_output_paths_preview(ix, &["t_json".into(), "t_csv".into()]);
        assert_eq!(preview.len(), 2);

        // Re-opening existing project preserves Output and Source active_doc
        model.projects[ix].set_active_output(0, 0);
        assert_eq!(model.active_file_locale(), None);
        model
            .open_project(&cfg_path)
            .unwrap_or_else(|e| panic!("reopen out: {e}"));
        assert!(matches!(
            model.projects[ix].active_doc,
            Some(ActiveDocument::Output {
                target_ix: 0,
                file_ix: 0
            })
        ));

        let fr_flat = locales_dir.join("fr.mf2");
        model.projects[ix].set_active_source(fr_flat.clone(), Some("fr".into()));
        model
            .open_project(&cfg_path)
            .unwrap_or_else(|e| panic!("reopen src: {e}"));

        // rename_locale_file error cases + flat file move into locales/fr/
        assert!(
            model
                .rename_locale_file(99, "fr", &fr_flat, "common")
                .is_err()
        );
        assert!(
            model
                .rename_locale_file(ix, "fr", &locales_dir.join("nope.mf2"), "common")
                .is_err()
        );
        let moved = model
            .rename_locale_file(ix, "fr", &fr_flat, "common.mf2")
            .unwrap_or_else(|e| panic!("rename flat: {e}"));
        assert!(moved.ends_with("locales/fr/common.mf2"));
        // Same-name rename is a no-op
        let same = model
            .rename_locale_file(ix, "fr", &moved, "common.mf2")
            .unwrap_or_else(|e| panic!("rename same: {e}"));
        assert_eq!(same, moved);

        // create_locale_file + rename collision
        assert!(model.create_locale_file(99, "fr", "extra").is_err());
        let extra = model
            .create_locale_file(ix, "fr", "extra")
            .unwrap_or_else(|e| panic!("create extra: {e}"));
        assert!(
            model
                .rename_locale_file(ix, "fr", &extra, "common")
                .is_err()
        );

        // delete_locale_file
        assert!(model.delete_locale_file(99, &extra).is_err());
        assert!(
            model
                .delete_locale_file(ix, &locales_dir.join("missing.mf2"))
                .is_err()
        );
        model.projects[ix].set_active_source(extra.clone(), Some("fr".into()));
        let fallback = model
            .delete_locale_file(ix, &extra)
            .unwrap_or_else(|e| panic!("delete extra: {e}"));
        assert!(fallback.is_some());

        // delete_target_locale: error cases + deleting active locale (both dir & flat file)
        assert!(model.delete_target_locale(99, "fr").is_err());
        assert!(model.delete_target_locale(ix, "en").is_err());
        std::fs::write(locales_dir.join("fr.mf2"), "hello = Bonjour\n")
            .unwrap_or_else(|e| panic!("write flat fr: {e}"));
        model.projects[ix].set_active_source(moved.clone(), Some("fr".into()));
        let loc_fallback = model
            .delete_target_locale(ix, "fr")
            .unwrap_or_else(|e| panic!("delete fr: {e}"));
        assert!(loc_fallback.is_some());
        assert!(!locales_dir.join("fr").exists());
        assert!(!locales_dir.join("fr.mf2").exists());

        // remove_output_targets + reload transitions
        exercise_target_removal_and_reload_transitions(&mut model, ix, tmp.path(), &cfg_path);
    }

    #[test]
    fn normalize_locale_file_name_rejects_invalid_and_normalizes_extensions() {
        assert!(normalize_locale_file_name("", "mf2").is_err());
        assert!(normalize_locale_file_name("a/b", "mf2").is_err());
        assert!(normalize_locale_file_name("a\\b", "mf2").is_err());
        assert!(normalize_locale_file_name("..", "mf2").is_err());
        assert!(normalize_locale_file_name(".hidden", "mf2").is_err());
        assert_eq!(
            normalize_locale_file_name("common.ftl", "mf2").unwrap_or_default(),
            "common.mf2"
        );
        assert_eq!(
            normalize_locale_file_name("common.MF2", "ftl").unwrap_or_default(),
            "common.ftl"
        );
        assert_eq!(
            normalize_locale_file_name("ui.mf2", "mf2").unwrap_or_default(),
            "ui.mf2"
        );
    }

    #[tokio::test]
    async fn compile_and_write_async_and_tree_disambiguation_with_glossaries() {
        crate::test_helpers::ensure_db_initialized();
        let tmp = TempDir::new("ws_tree_gloss");
        let p_dir = tmp.path().join("app");
        std::fs::create_dir_all(&p_dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
        let cfg = create_sample_project_with_format(&p_dir, SourceFormat::IcuV2)
            .unwrap_or_else(|e| panic!("scaffold: {e}"));

        // Compile with write_to_disk = false and true
        let (config, report) = compile_and_write_async(cfg.clone(), false)
            .await
            .unwrap_or_else(|e| panic!("compile no-write: {e}"));
        assert_eq!(report.error_count(), 0);
        let (_, report2) = compile_and_write_async(cfg.clone(), true)
            .await
            .unwrap_or_else(|e| panic!("compile write: {e}"));
        assert_eq!(report2.error_count(), 0);

        // Build workspace with a workspace glossary and project glossary so tree includes both
        let ws_cfg = tmp.path().join("polyglot.toml");
        std::fs::write(
            &ws_cfg,
            "version = 1\n\n[workspace]\nname = \"GlossWS\"\nmembers = [\"app\"]\n",
        )
        .unwrap_or_else(|e| panic!("write ws: {e}"));

        let mut created_ids = Vec::new();
        if let Ok(mut store) = TranslationStore::open_default()
            && let Ok(sync) = store.sync_project_from_disk(&p_dir, &config)
        {
            if let Ok(g1) = store.create_glossary(
                "ProjGloss",
                GlossaryKind::Protected,
                "en",
                None,
                false,
                Some(sync.project_id),
            ) {
                created_ids.push(g1.id);
            }
            if let Ok(g2) = store.create_glossary_with_workspace(
                "WsGloss",
                GlossaryKind::Terminology,
                "en",
                None,
                false,
                Some(tmp.path()),
                None,
            ) {
                created_ids.push(g2.id);
            }
        }

        let mut model = WorkspaceModel::new();
        model
            .open_path(&ws_cfg)
            .unwrap_or_else(|e| panic!("open ws: {e}"));

        // Attach a report with two targets in the same output group sharing relative_path + an empty target
        let dup_report = BuildReport {
            project_name: "app".to_string(),
            source_locale: "en".to_string(),
            locales: vec!["en".to_string()],
            targets: vec![
                TargetCompileResult {
                    target_id: "empty_t".to_string(),
                    format: TargetFormat::I18next,
                    files: vec![],
                    diagnostics: vec![],
                },
                TargetCompileResult {
                    target_id: "icu_a".to_string(),
                    format: TargetFormat::IcuV1,
                    files: vec![CompiledFile {
                        relative_path: PathBuf::from("en.json"),
                        content: "{}".to_string(),
                    }],
                    diagnostics: vec![],
                },
                TargetCompileResult {
                    target_id: "icu_b".to_string(),
                    format: TargetFormat::IcuV2,
                    files: vec![CompiledFile {
                        relative_path: PathBuf::from("en.json"),
                        content: "{}".to_string(),
                    }],
                    diagnostics: vec![],
                },
            ],
            catalog_diagnostics: vec![],
            status: ProjectStatusSummary::default(),
        };
        model.apply_compile_result(0, config, dup_report);
        model.projects[0].set_active_output(1, 0);

        let tree = model.build_tree_descriptors();
        assert_eq!(tree.len(), 1);
        assert!(
            model
                .node_lookup
                .values()
                .any(|k| matches!(k, TreeNodeKind::OutputFile { .. }))
        );

        if let Ok(store) = TranslationStore::open_default() {
            for id in created_ids {
                let _ = store.delete_glossary(&id);
            }
        }
    }
}

// ===========================================================================
// 3. highlighter tests
// ===========================================================================

mod highlighter_tests {
    use gpui_kit::HighlightStyle;
    use gpui_kit::component::input::{HighlightStyleResolver, InputHighlighter, Rope};
    use polyglot_gui::highlighter::{
        PolyglotHighlighter, PolyglotLanguage, polyglot_highlighter_factory,
    };
    use polyglot_lib::TargetFormat;
    use std::path::Path;

    struct DummyResolver;
    impl HighlightStyleResolver for DummyResolver {
        fn style(&self, _name: &str) -> Option<HighlightStyle> {
            Some(HighlightStyle::default())
        }
    }

    #[test]
    fn language_mapping_display_names_and_factory() {
        let aliases = [
            ("fluent", PolyglotLanguage::Fluent),
            ("ftl", PolyglotLanguage::Fluent),
            ("mf2", PolyglotLanguage::IcuMf2),
            ("icu_mf2", PolyglotLanguage::IcuMf2),
            ("toml", PolyglotLanguage::Toml),
            ("json", PolyglotLanguage::Json),
            ("xcstrings", PolyglotLanguage::Json),
            ("xml", PolyglotLanguage::Xml),
            ("xliff", PolyglotLanguage::Xml),
            ("apple_strings", PolyglotLanguage::AppleStrings),
            ("strings", PolyglotLanguage::AppleStrings),
            ("gettext_po", PolyglotLanguage::GettextPo),
            ("po", PolyglotLanguage::GettextPo),
            ("csv", PolyglotLanguage::Csv),
            ("tsv", PolyglotLanguage::Tsv),
            ("rust", PolyglotLanguage::Rust),
            ("rs", PolyglotLanguage::Rust),
            ("properties", PolyglotLanguage::Properties),
            ("yaml", PolyglotLanguage::Yaml),
            ("neon", PolyglotLanguage::Yaml),
            ("php", PolyglotLanguage::Php),
            ("unknown_lang", PolyglotLanguage::PlainText),
        ];
        for (name, expected) in aliases {
            assert_eq!(PolyglotLanguage::from_name(name), expected);
            assert!(!expected.as_str().is_empty());
            assert!(!expected.display_name().is_empty());
        }

        let path_cases = [
            ("a.ftl", PolyglotLanguage::Fluent),
            ("a.mf2", PolyglotLanguage::IcuMf2),
            ("a.toml", PolyglotLanguage::Toml),
            ("a.json", PolyglotLanguage::Json),
            ("a.arb", PolyglotLanguage::Json),
            ("a.xml", PolyglotLanguage::Xml),
            ("a.stringsdict", PolyglotLanguage::Xml),
            ("a.strings", PolyglotLanguage::AppleStrings),
            ("a.po", PolyglotLanguage::GettextPo),
            ("a.pot", PolyglotLanguage::GettextPo),
            ("a.csv", PolyglotLanguage::Csv),
            ("a.tsv", PolyglotLanguage::Tsv),
            ("a.rs", PolyglotLanguage::Rust),
            ("a.properties", PolyglotLanguage::Properties),
            ("a.yml", PolyglotLanguage::Yaml),
            ("a.neon", PolyglotLanguage::Yaml),
            ("a.php", PolyglotLanguage::Php),
            ("README.txt", PolyglotLanguage::PlainText),
        ];
        for (p, expected) in path_cases {
            assert_eq!(PolyglotLanguage::from_source_path(Path::new(p)), expected);
        }

        // from_target_file edge cases including AppleStrings & AppleXcloc branches
        assert_eq!(
            PolyglotLanguage::from_target_file(
                TargetFormat::AppleStrings,
                Path::new("Localizable.stringsdict")
            ),
            PolyglotLanguage::Xml
        );
        assert_eq!(
            PolyglotLanguage::from_target_file(
                TargetFormat::AppleStrings,
                Path::new("Localizable.strings")
            ),
            PolyglotLanguage::AppleStrings
        );
        assert_eq!(
            PolyglotLanguage::from_target_file(
                TargetFormat::AppleXcloc,
                Path::new("contents.json")
            ),
            PolyglotLanguage::Json
        );
        assert_eq!(
            PolyglotLanguage::from_target_file(TargetFormat::AppleXcloc, Path::new("en.xliff")),
            PolyglotLanguage::Xml
        );
        for (fmt, expected) in [
            (TargetFormat::Fluent, PolyglotLanguage::Fluent),
            (TargetFormat::RustKeys, PolyglotLanguage::Rust),
            (TargetFormat::I18next, PolyglotLanguage::Json),
            (TargetFormat::Toml, PolyglotLanguage::Toml),
            (TargetFormat::AndroidXml, PolyglotLanguage::Xml),
            (TargetFormat::Csv, PolyglotLanguage::Csv),
            (TargetFormat::Tsv, PolyglotLanguage::Tsv),
            (TargetFormat::GettextPo, PolyglotLanguage::GettextPo),
            (TargetFormat::JavaProperties, PolyglotLanguage::Properties),
            (TargetFormat::Yaml, PolyglotLanguage::Yaml),
            (TargetFormat::PhpArray, PolyglotLanguage::Php),
            (TargetFormat::WindowsRc, PolyglotLanguage::PlainText),
        ] {
            assert_eq!(
                PolyglotLanguage::from_target_file(fmt, Path::new("out")),
                expected
            );
        }

        // Factory + fold_ranges + styles empty & partial range
        let factory = polyglot_highlighter_factory();
        let hl = factory("mf2").unwrap_or_else(|| panic!("factory must return highlighter"));
        assert_eq!(hl.language().as_ref(), "mf2");
        assert!(hl.fold_ranges(&Rope::from("a = b")).is_empty());
        assert!(hl.styles(&(5..5), &DummyResolver).is_empty());
    }

    #[test]
    fn tokenizers_cover_all_languages_and_edge_cases() {
        let samples: &[(PolyglotLanguage, &str)] = &[
            (
                PolyglotLanguage::Fluent,
                "### Doc comment\n# Regular\n-brand = Polyglot\nmsg = { $count ->\n    [one] { NUMBER($count, style: \"decimal\") } { -brand.case } { -fn() } { UPPER_CONST } { msg-ref } 42.5 café\n   *[other] Hello\n}\n    .title = Attr\n",
            ),
            (
                PolyglotLanguage::IcuMf2,
                "### Doc\n# Note\ngreet = Hello \\{world\\} café\nitems =\n    .input {$count :number}\n    .local $x = {|quoted \\| lit| :fn opt=1}\n    .match $count\n    one {{{#b}1 item{/b}}}\n    *   {{{$count} items}}\n",
            ),
            (
                PolyglotLanguage::Toml,
                "# comment\n[project]\nname = \"Polyglot\" # inline\ncount = 42.5\nstrict = true\nother = false\n",
            ),
            (
                PolyglotLanguage::Json,
                "{\"k\": \"Hi {name} %1$@ %ld %s\", \"n\": -12.5e+2, \"b\": true, \"f\": false, \"z\": null}",
            ),
            (
                PolyglotLanguage::Xml,
                "<?xml version=\"1.0\"?>\n<!-- c -->\n<resources><string name=\"a\">Hi {x} {unclosed</string></resources>",
            ),
            (
                PolyglotLanguage::AppleStrings,
                "/* block */\n// line\n\"key\" = \"Hello %1$@ {name}\";\n",
            ),
            (
                PolyglotLanguage::GettextPo,
                "# translator\nmsgctxt \"ctx\"\nmsgid \"one\"\nmsgid_plural \"many\"\nmsgstr[0] \"un {x}\"\n",
            ),
            (
                PolyglotLanguage::Csv,
                "key,comment,en,fr\nhello,\"note, comma\",Hello,Bonjour\n",
            ),
            (
                PolyglotLanguage::Tsv,
                "key\tcomment\ten\nhello\tnote\tHello\n",
            ),
            (
                PolyglotLanguage::Rust,
                "/// doc\n// line\npub const MY_KEY: &str = \"hello\";\nmod inner { fn f() { let x = 1; } }\n",
            ),
            (
                PolyglotLanguage::Properties,
                "# hash\n! bang\nescaped\\=key = value\ncolon: val2\nspace val3\n",
            ),
            (
                PolyglotLanguage::Yaml,
                "# yaml comment\nen:\n  hello: world\n",
            ),
            (
                PolyglotLanguage::Php,
                "<?php\n// line\n# hash\n/* block */\nreturn ['k\\'1' => \"v\\\"2\"];\n",
            ),
            (PolyglotLanguage::PlainText, "plain text only"),
        ];

        for &(lang, src) in samples {
            let mut hl = PolyglotHighlighter::new(lang);
            hl.retokenize(src);
            if lang == PolyglotLanguage::PlainText {
                assert!(hl.tokens().is_empty());
            } else {
                assert!(
                    !hl.tokens().is_empty(),
                    "expected non-empty tokens for {lang:?}"
                );
                // Verify styles() on full range and a mid-slice range
                let full_runs = hl.styles(&(0..src.len()), &DummyResolver);
                assert!(!full_runs.is_empty());
                if src.len() > 6 {
                    let sub_runs = hl.styles(&(2..src.len() - 2), &DummyResolver);
                    assert!(!sub_runs.is_empty());
                }
            }
        }

        // Unterminated quoted string ending at newline & EOF
        let mut json_hl = PolyglotHighlighter::new(PolyglotLanguage::Json);
        json_hl.retokenize("\"unterminated\n\"eof_unterminated");
        assert!(!json_hl.tokens().is_empty());
    }
}

// ===========================================================================
// 4. sandbox tests
// ===========================================================================

mod sandbox_tests {
    use crate::test_helpers::TempDir;
    use polyglot_gui::sandbox::{
        FALLBACK_SANDBOX_SIZE_BYTES, SANDBOXES, SandboxProgress, cache_busted_url, default_sandbox,
        extract_zip_bytes, format_download_size, is_in_sandbox, sandbox_dir, sandbox_download_urls,
        sandbox_download_urls_for, sandbox_exists, sandbox_project_dir, sandbox_project_exists,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn make_valid_archive_bytes(tmp_root: &std::path::Path) -> Vec<u8> {
        let src = tmp_root.join("src-proj");
        std::fs::create_dir_all(src.join("locales/en"))
            .unwrap_or_else(|e| panic!("mkdir locales/en: {e}"));
        std::fs::write(
            src.join("polyglot.toml"),
            "version = 1\n\n[project]\nname = \"SandboxTest\"\nsource_locale = \"en\"\ntarget_locales = [\"fr\"]\nsource_dir = \"locales\"\nsource_format = \"icu_v2\"\n",
        )
        .unwrap_or_else(|e| panic!("write polyglot.toml: {e}"));
        std::fs::write(src.join("locales/en/hello.mf2"), "hello = Hi\n")
            .unwrap_or_else(|e| panic!("write hello.mf2: {e}"));
        let zip_path = tmp_root.join("sample.zip");
        polyglot_lib::export_archive(&src, &zip_path, |_| {})
            .unwrap_or_else(|e| panic!("export_archive: {e}"));
        std::fs::read(&zip_path).unwrap_or_else(|e| panic!("read sample.zip: {e}"))
    }

    #[test]
    fn sandbox_progress_fraction_and_busy_states() {
        assert!(!SandboxProgress::Idle.is_busy());
        assert_eq!(SandboxProgress::Idle.fraction(), 0.0);

        let dl_known = SandboxProgress::Downloading {
            downloaded: 50,
            total: Some(100),
        };
        assert!(dl_known.is_busy());
        assert!((dl_known.fraction() - 0.35).abs() < 1e-5);

        let dl_unknown = SandboxProgress::Downloading {
            downloaded: 50,
            total: None,
        };
        assert!((dl_unknown.fraction() - 0.25).abs() < 1e-5);

        let dl_zero = SandboxProgress::Downloading {
            downloaded: 10,
            total: Some(0),
        };
        assert!((dl_zero.fraction() - 0.25).abs() < 1e-5);

        let ext_half = SandboxProgress::Extracting {
            current: 5,
            total: 10,
        };
        assert!(ext_half.is_busy());
        assert!((ext_half.fraction() - 0.85).abs() < 1e-5);

        let ext_empty = SandboxProgress::Extracting {
            current: 0,
            total: 0,
        };
        assert!((ext_empty.fraction() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn sandbox_paths_urls_formatting_and_zip_extraction() {
        const {
            assert!(FALLBACK_SANDBOX_SIZE_BYTES > 0);
        }
        assert_eq!(format_download_size(512), "1 KB");
        assert_eq!(format_download_size(2 * 1024 * 1024), "2.0 MB");

        let urls = sandbox_download_urls();
        assert_eq!(
            urls[0],
            "https://downloads.polyglotstudio.app/sandbox/todo-sandbox.zip"
        );
        let busted = cache_busted_url(&urls[0]);
        assert!(busted.starts_with(&format!("{}?r=", urls[0])));
        assert!(
            busted
                .split("?r=")
                .nth(1)
                .unwrap()
                .chars()
                .all(|c| c.is_ascii_digit())
        );
        let busted_existing = cache_busted_url("https://example.com/a.zip?foo=1");
        assert!(busted_existing.starts_with("https://example.com/a.zip?foo=1&r="));

        let sb = sandbox_dir().unwrap_or_else(|e| panic!("sandbox_dir: {e}"));
        assert_eq!(SANDBOXES.len(), 2);
        let def = default_sandbox();
        assert_eq!(def.id, "todo");
        let sub_dir = sandbox_project_dir(def.id).unwrap_or_else(|e| panic!("sub_dir: {e}"));
        assert_eq!(sub_dir, sb.join("todo"));
        assert!(is_in_sandbox(&sub_dir));
        assert!(is_in_sandbox(&sb.join("sub/file.mf2")));
        assert_eq!(
            sandbox_download_urls_for(&SANDBOXES[1])[0],
            "https://downloads.polyglotstudio.app/sandbox/polyglot-sandbox.zip"
        );
        assert_eq!(sandbox_exists(), sandbox_project_exists(def.id));
        assert!(!sandbox_project_exists("nonexistent-sandbox-id"));

        let tmp = TempDir::new("sandbox_zip");
        assert!(!is_in_sandbox(tmp.path()));

        let dest = tmp.path().join("sandbox");
        // Pre-populate stale staging dir and existing dest to exercise replacement/cleanup branches
        let stale_staging = tmp
            .path()
            .join(format!(".sandbox-staging-{}", std::process::id()));
        std::fs::create_dir_all(&stale_staging).unwrap_or_else(|e| panic!("mkdir staging: {e}"));
        std::fs::create_dir_all(&dest).unwrap_or_else(|e| panic!("mkdir dest: {e}"));
        std::fs::write(dest.join("old.txt"), "stale").unwrap_or_else(|e| panic!("write old: {e}"));

        let zip_bytes = make_valid_archive_bytes(tmp.path());
        let calls = AtomicUsize::new(0);
        extract_zip_bytes(&zip_bytes, &dest, |_cur, _tot| {
            calls.fetch_add(1, Ordering::Relaxed);
        })
        .unwrap_or_else(|e| panic!("extract_zip_bytes: {e}"));

        assert!(calls.load(Ordering::Relaxed) >= 3);
        assert!(dest.join("locales/en/hello.mf2").is_file());
        assert!(!dest.join("old.txt").exists());

        // Invalid zip bytes -> Err and cleans up staging dir
        assert!(extract_zip_bytes(b"not a zip", &dest, |_, _| {}).is_err());
    }
}

// ===========================================================================
// 5. settings, themes, toolbar_search & app_menu tests
// ===========================================================================

mod settings_themes_search_menu_tests {
    use crate::test_helpers::TempDir;
    use gpui_kit::component::ThemeMode;
    use gpui_kit::{Bounds, Point, Size, TestAppContext, WindowBounds, px};
    use polyglot_gui::app_menu::init_app_menu;
    use polyglot_gui::settings::{
        ConfigEditorMode, GuiSettings, MAX_RECENT_PROJECTS, SavedActiveDocument, SavedLayoutState,
        SavedProjectSession, SavedWindowBounds, SavedWorkspaceSession, ThemePreference,
    };
    use polyglot_gui::themes::{ThemePalette, apply_palette_and_mode};
    use polyglot_gui::toolbar_search::{
        FlatSearchRow, ScopedSearchHit, first_selectable_index, format_search_snippet,
        group_search_hits, icon_for_doc_type, step_selectable_index,
    };
    use polyglot_lib::{SearchDocType, SearchHit};
    use std::path::PathBuf;

    #[test]
    fn theme_preference_and_palette_helpers() {
        for (ix, pref) in ThemePreference::ALL.iter().copied().enumerate() {
            assert_eq!(pref.index(), ix);
            assert_eq!(ThemePreference::from_index(ix), pref);
            assert!(!pref.slug().is_empty());
            assert!(!pref.label().is_empty());
            assert!(!pref.description().is_empty());
        }
        assert_eq!(ThemePreference::from_index(99), ThemePreference::System);

        for palette in ThemePalette::ALL {
            let slug = palette.slug();
            assert_eq!(ThemePalette::from_slug(slug), palette);
            assert!(!palette.display_name().is_empty());
            assert!(!palette.dark_theme_name().is_empty());
            assert!(!palette.light_theme_name().is_empty());
            let (db, da, lb, la) = palette.preview_swatches();
            assert!(db.starts_with('#') && da.starts_with('#'));
            assert!(lb.starts_with('#') && la.starts_with('#'));
        }
        assert_eq!(ThemePalette::from_slug("unknown"), ThemePalette::Polyglot);
    }

    #[test]
    fn saved_window_bounds_and_gui_settings_roundtrip_and_legacy_conf() {
        let rect = Bounds {
            origin: Point {
                x: px(10.0),
                y: px(20.0),
            },
            size: Size {
                width: px(1200.0),
                height: px(800.0),
            },
        };
        let win = SavedWindowBounds::from_window_bounds(WindowBounds::Windowed(rect));
        assert!(!win.maximized);
        assert!(matches!(
            win.to_window_bounds(),
            Some(WindowBounds::Windowed(_))
        ));

        let max = SavedWindowBounds::from_window_bounds(WindowBounds::Maximized(rect));
        assert!(max.maximized);
        assert!(matches!(
            max.to_window_bounds(),
            Some(WindowBounds::Maximized(_))
        ));

        let full = SavedWindowBounds::from_window_bounds(WindowBounds::Fullscreen(rect));
        assert!(full.maximized);

        let too_small = SavedWindowBounds {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
            maximized: false,
        };
        assert!(too_small.to_window_bounds().is_none());
        let non_finite = SavedWindowBounds {
            x: f32::NAN,
            y: 0.0,
            width: 800.0,
            height: 600.0,
            maximized: false,
        };
        assert!(non_finite.to_window_bounds().is_none());

        // GuiSettings::load() read-only smoke test + all SavedActiveDocument variants roundtrip
        let _ = GuiSettings::load();
        let all_docs = [
            SavedActiveDocument::ProjectSummary,
            SavedActiveDocument::Source {
                path: PathBuf::from("/proj/locales/en/ui.mf2"),
            },
            SavedActiveDocument::Output {
                target_id: "ios".into(),
                relative_path: PathBuf::from("en.strings"),
            },
        ];
        for doc in all_docs {
            let encoded = serde_json::to_string(&doc).unwrap_or_else(|e| panic!("ser: {e}"));
            let decoded: SavedActiveDocument =
                serde_json::from_str(&encoded).unwrap_or_else(|e| panic!("de: {e}"));
            assert_eq!(decoded, doc);
        }

        // GuiSettings save_to / load_from / recent projects / legacy conf
        assert!(GuiSettings::config_path().is_some());
        let tmp = TempDir::new("settings_rt");
        let missing = tmp.path().join("missing.json");
        assert_eq!(GuiSettings::load_from(&missing), GuiSettings::default());

        let bad_json = tmp.path().join("bad.json");
        std::fs::write(&bad_json, "{not valid json").unwrap_or_else(|e| panic!("write: {e}"));
        assert_eq!(GuiSettings::load_from(&bad_json), GuiSettings::default());

        let mut settings = GuiSettings {
            theme: ThemePreference::Dark,
            palette: ThemePalette::Nord,
            base_font_size: 16,
            profile: polyglot_gui::settings::UserProfileSettings::default(),
            ai_model: Some("openai::gpt-4o".to_string()),
            auto_translate_new_language: false,
            auto_translate_message_editor: false,
            auto_manage_terminology_loanwords: false,
            prefer_message_editor: true,
            auto_save_on_leave: true,
            spellcheck_enabled: true,
            learned_spellcheck_words: Vec::new(),
            ai_max_tool_rounds: 9999,
            ai_transcript_logging: true,
            ai_transcript_retention_days: 30,
            local_ai_providers: Vec::new(),
            config_editor_mode: ConfigEditorMode::Toml,
            recent_projects: Vec::new(),
            layout: SavedLayoutState {
                show_sidebar: true,
                show_editor: false,
                show_diagnostics: false,
                show_notes: false,
                show_history: false,
                show_ai_chat: true,
                left_sidebar_width: Some(260.0),
                notes_panel_width: Some(300.0),
                history_panel_width: Some(300.0),
                ai_panel_width: Some(360.0),
                diagnostics_height: Some(180.0),
                window_bounds: Some(win),
            },
            session: SavedWorkspaceSession {
                open_workspaces: vec![PathBuf::from("/ws")],
                open_projects: vec![SavedProjectSession {
                    root_dir: PathBuf::from("/proj"),
                    active_doc: Some(SavedActiveDocument::Output {
                        target_id: "ios".into(),
                        relative_path: PathBuf::from("en.strings"),
                    }),
                    ai_draft_prompt: "draft".into(),
                }],
                active_project: Some(PathBuf::from("/proj")),
                no_project_ai_draft: "hi".into(),
            },
        };
        for i in 0..(MAX_RECENT_PROJECTS + 3) {
            settings.record_recent_project(&tmp.path().join(format!("p{i}")));
        }
        assert_eq!(settings.recent_projects.len(), MAX_RECENT_PROJECTS);
        let first = settings.recent_projects[0].clone();
        settings.remove_recent_project(&first);
        assert_eq!(settings.recent_projects.len(), MAX_RECENT_PROJECTS - 1);

        let json_path = tmp.path().join("sub/gui_settings.json");
        settings
            .save_to(&json_path)
            .unwrap_or_else(|e| panic!("save_to: {e}"));
        let loaded = GuiSettings::load_from(&json_path);
        assert_eq!(loaded.theme, ThemePreference::Dark);
        assert_eq!(loaded.palette, ThemePalette::Nord);
        assert_eq!(
            loaded.ai_max_tool_rounds,
            polyglot_gui::ai::MAX_CONFIGURABLE_TOOL_ROUNDS
        );

        settings.clear_recent_projects();
        assert!(settings.recent_projects.is_empty());
    }

    #[test]
    fn legacy_conf_settings_parsing() {
        let tmp = TempDir::new("settings_legacy");
        let legacy_path = tmp.path().join("gui_settings.conf");
        std::fs::write(
            &legacy_path,
            "# comment line\n\ntheme = light\nmode = dark\npalette = ayu\nai_model = anthropic::claude\nconfig_editor_mode = toml\nrecent_project = /a\nrecent_project = /a\nrecent_project = /b\nunknown_key = foo\n",
        )
        .unwrap_or_else(|e| panic!("write legacy: {e}"));
        let legacy = GuiSettings::load_from(&legacy_path);
        assert_eq!(legacy.theme, ThemePreference::Dark);
        assert_eq!(legacy.palette, ThemePalette::Ayu);
        assert_eq!(legacy.ai_model.as_deref(), Some("anthropic::claude"));
        assert_eq!(legacy.config_editor_mode, ConfigEditorMode::Toml);
        assert_eq!(legacy.recent_projects.len(), 2);

        let legacy2 = tmp.path().join("legacy2.conf");
        std::fs::write(
            &legacy2,
            "theme = system\nconfig_editor_mode = gui\nai_model =\n",
        )
        .unwrap_or_else(|e| panic!("write legacy2: {e}"));
        let l2 = GuiSettings::load_from(&legacy2);
        assert_eq!(l2.theme, ThemePreference::System);
        assert_eq!(l2.config_editor_mode, ConfigEditorMode::Gui);
        assert_eq!(l2.ai_model, None);
    }

    #[gpui_kit::test]
    fn apply_theme_and_app_menu_in_headless_context(cx: &mut TestAppContext) {
        cx.update(|cx| {
            polyglot_gui::init_gui_kit(cx);
            apply_palette_and_mode(ThemePalette::Everforest, Some(ThemeMode::Dark), None, cx);
            polyglot_gui::themes::apply_base_font_size(18, None, cx);
            assert_eq!(polyglot_gui::themes::current_base_font_size(), 18);
            polyglot_gui::themes::apply_base_font_size(99, None, cx);
            assert_eq!(
                polyglot_gui::themes::current_base_font_size(),
                polyglot_gui::settings::MAX_BASE_FONT_SIZE
            );
            polyglot_gui::themes::apply_base_font_size(
                polyglot_gui::settings::DEFAULT_BASE_FONT_SIZE,
                None,
                cx,
            );
            ThemePreference::Light.apply(ThemePalette::Ayu, None, cx);
            ThemePreference::System.apply(ThemePalette::Polyglot, None, cx);

            let mut recents = vec![PathBuf::from("/")];
            if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
                recents.push(home.clone());
                recents.push(home.join("projects/demo"));
            }
            init_app_menu(true, false, &recents, cx);
        });
    }

    #[test]
    fn toolbar_search_grouping_stepping_icons_and_snippets() {
        let make_hit =
            |key: &str, locale: &str, doc_type: SearchDocType, source_ref: &str| ScopedSearchHit {
                project_ix: 0,
                project_name: "Demo".to_string(),
                hit: SearchHit {
                    doc_type,
                    locale: locale.to_string(),
                    entry_key: key.to_string(),
                    source_ref: source_ref.to_string(),
                    content: "hello".to_string(),
                    rank: -1.0,
                    file_path: None,
                    line: None,
                    glossary_id: None,
                },
            };

        let hits = vec![
            make_hit("", "en", SearchDocType::ResourceComment, "rc1"),
            make_hit("k1", "en", SearchDocType::GlossaryTerm, "g1"),
            make_hit("k1", "en", SearchDocType::GlossaryTerm, "g1"), // duplicate glossary ref skipped
            make_hit("k1", "en", SearchDocType::Annotation, "a1"),
            make_hit("k1", "en", SearchDocType::ResourceComment, "rc2"),
            make_hit("k1", "en", SearchDocType::Comment, "c1"),
            make_hit("k1", "en", SearchDocType::Term, "t1"),
            make_hit("k1", "en", SearchDocType::Attribute, "attr1"),
            make_hit("k1", "en", SearchDocType::Message, "m1"),
        ];

        let rows = group_search_hits(hits);
        // 1 standalone row + 1 group header + 7 grouped hits
        assert_eq!(rows.len(), 9);
        assert!(matches!(
            rows[1],
            FlatSearchRow::GroupHeader { hit_count: 7, .. }
        ));
        assert_eq!(first_selectable_index(&rows), Some(0));

        // Stepping on empty rows
        assert_eq!(step_selectable_index(&[], None, 1), None);
        // Stepping with current = None forward and backward
        assert_eq!(step_selectable_index(&rows, None, 1), Some(0));
        assert_eq!(step_selectable_index(&rows, None, -1), Some(8));
        // Stepping forward skips GroupHeader at index 1
        assert_eq!(step_selectable_index(&rows, Some(0), 1), Some(2));
        assert_eq!(step_selectable_index(&rows, Some(2), -1), Some(0));

        // All icons
        for dt in [
            SearchDocType::Message,
            SearchDocType::Attribute,
            SearchDocType::Term,
            SearchDocType::Comment,
            SearchDocType::ResourceComment,
            SearchDocType::Annotation,
            SearchDocType::GlossaryTerm,
        ] {
            let _ = icon_for_doc_type(dt);
        }

        // Snippets
        assert_eq!(
            format_search_snippet("hello   \n  world", 20),
            "hello world"
        );
        assert_eq!(format_search_snippet("abcdefghij", 5), "abcde…");
    }
}

// ===========================================================================
// 6. lib.rs (launch args, locks, tooltips, multi-window registry)
// ===========================================================================

mod lib_tests {
    use crate::test_helpers::TempDir;
    use gpui_kit::{TestAppContext, px, size};
    use polyglot_gui::{
        focus_window_by_id, is_project_locked_globally, open_new_studio_window, parse_launch_args,
        switch_to_next_window, text_tooltip, try_acquire_project_locks, window_menu_entries,
        with_tooltip,
    };
    use polyglot_lib::ProjectBuildLock;

    #[test]
    fn parse_launch_args_and_project_locks() {
        let parsed = parse_launch_args(["--isolated", "--unknown-flag", "a/polyglot.toml", "b"]);
        assert!(parsed.isolated);
        assert_eq!(parsed.paths.len(), 2);

        let tmp = TempDir::new("lib_locks");
        let p1 = tmp.path().join("p1");
        let p2 = tmp.path().join("p2");
        std::fs::create_dir_all(&p1).unwrap_or_else(|e| panic!("mkdir p1: {e}"));
        std::fs::create_dir_all(&p2).unwrap_or_else(|e| panic!("mkdir p2: {e}"));
        let cfg1 = p1.join("polyglot.toml");
        let cfg2 = p2.join("polyglot.toml");

        // Duplicate + unsorted keys acquire cleanly
        let guard = try_acquire_project_locks(1, &[cfg2.clone(), cfg1.clone(), cfg1.clone()])
            .unwrap_or_else(|p| panic!("lock should succeed, conflicted on {}", p.display()));
        assert!(is_project_locked_globally(&cfg1));
        assert!(is_project_locked_globally(&cfg2));

        // Second acquisition conflicts in-memory
        let conflict = try_acquire_project_locks(2, std::slice::from_ref(&cfg1));
        assert_eq!(conflict.err().as_ref(), Some(&cfg1));
        drop(guard);
        assert!(!is_project_locked_globally(&cfg1));

        // External OS kernel lock contention
        let ext_lock = ProjectBuildLock::try_acquire(&p1)
            .unwrap_or_else(|e| panic!("ext lock: {e}"))
            .unwrap_or_else(|| panic!("ext lock should be acquired"));
        let os_conflict = try_acquire_project_locks(3, std::slice::from_ref(&cfg1));
        assert_eq!(os_conflict.err().as_ref(), Some(&cfg1));
        drop(ext_lock);
    }

    #[gpui_kit::test]
    fn window_registry_switching_and_tooltips(cx: &mut TestAppContext) {
        cx.update(|cx| {
            polyglot_gui::init_gui_kit(cx);
            polyglot_gui::set_window_registry_isolated(true, cx);
            assert!(window_menu_entries(cx).is_empty());
            // Calling switch/focus with no windows is a safe no-op
            switch_to_next_window(cx);
            focus_window_by_id(999, cx);

            let _ = with_tooltip("test-tip", "Hello tooltip", gpui_kit::div());
            let _ = text_tooltip("Another tooltip");
        });

        // Open two headless windows via open_new_studio_window
        cx.update(|cx| {
            open_new_studio_window(cx);
            open_new_studio_window(cx);
        });
        cx.run_until_parked();

        // Also open a window directly to exercise tooltip builder closure
        struct DummyView;
        impl gpui_kit::Render for DummyView {
            fn render(
                &mut self,
                _window: &mut gpui_kit::Window,
                _cx: &mut gpui_kit::Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                gpui_kit::div()
            }
        }
        let _w = cx.open_window(size(px(800.), px(600.)), |window, cx| {
            let tip_fn = text_tooltip("Built tooltip");
            let _view = tip_fn(window, cx);
            DummyView
        });

        cx.update(|cx| {
            let entries = window_menu_entries(cx);
            if entries.len() >= 2 {
                let first_id = entries[0].window_id;
                focus_window_by_id(first_id, cx);
                switch_to_next_window(cx);
            }
        });
    }
}

// ===========================================================================
// 7. ai::providers, ai::keystore, ai::agent & ai::prompt tests
// ===========================================================================

mod ai_providers_keystore_agent_prompt_tests {
    use anyhow::{Result, anyhow};
    use genai::adapter::AdapterKind;
    use genai::chat::{
        ChatMessage, ChatOptions, ChatRequest, ChatStreamEvent, CompletionTokensDetails,
        MessageContent, PromptTokensDetails, StreamChunk, StreamEnd, ToolCall, Usage,
    };
    use keyring_core::{CredentialStore, Entry};
    use polyglot_gui::ai::agent::{
        AgentEvent, AgentStream, ChatStreamer, TokenUsage, format_compact_tokens,
        format_exact_tokens, format_turn_duration, run_turn, run_turn_with_streamer_for_target,
    };
    use polyglot_gui::ai::keystore::{
        KEYRING_SERVICE, KEYRING_USER, KeySource, KeyStore, SecretValue, api_key_urn,
        build_genai_client,
    };
    use polyglot_gui::ai::prompt::{
        AiPromptContext, ProjectContext, WorkspacePromptContext,
        build_auto_translate_project_prompt, system_prompt_for_scope,
    };
    use polyglot_gui::ai::providers::{
        ProviderInfo, all_configurable_providers, load_model_catalog, model_spec, process_env,
        provider_display_label, provider_label_from_spec,
    };
    use polyglot_lib::{GlossaryPromptSummary, SourceFormat, TargetFormat};
    use serde_json::json;
    use std::collections::HashMap;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[tokio::test]
    async fn providers_labels_specs_env_and_catalog_error_handling() {
        for &kind in AdapterKind::all() {
            assert!(!provider_display_label(kind).is_empty());
        }
        assert_eq!(
            provider_display_label(AdapterKind::Ollama),
            "Ollama (Local)"
        );
        assert_eq!(
            provider_display_label(AdapterKind::OllamaCloud),
            "Ollama Cloud"
        );
        assert_eq!(
            provider_display_label(AdapterKind::BedrockApi),
            "AWS Bedrock"
        );
        assert_eq!(
            provider_display_label(AdapterKind::Vertex),
            "Google Vertex AI"
        );
        assert_eq!(
            provider_display_label(AdapterKind::GithubCopilot),
            "GitHub Models"
        );

        let configurable = all_configurable_providers();
        assert!(!configurable.is_empty());

        assert!(process_env("POLYGLOT_DEFINITELY_UNSET_ENV_VAR_XYZ_12345").is_none());
        assert_eq!(
            provider_label_from_spec("anthropic::claude-sonnet-4"),
            Some("Anthropic".to_string())
        );
        assert_eq!(provider_label_from_spec("invalid"), None);
        assert!(model_spec(AdapterKind::OpenAI, "gpt-4o").contains("gpt-4o"));

        // load_model_catalog with an unauthenticated client exercises error handling cleanly
        let ks = KeyStore::init_in_memory();
        let client = build_genai_client(ks).unwrap_or_else(|e| panic!("client: {e}"));
        let fake_provider = ProviderInfo {
            kind: AdapterKind::Cohere,
            label: "Cohere".to_string(),
            key_env: Some("COHERE_API_KEY"),
        };
        let catalog = load_model_catalog(&client, &[fake_provider]).await;
        assert!(!catalog.is_empty());
    }

    #[test]
    fn keystore_secret_value_unavailable_store_and_corrupt_data_paths() {
        let txt = SecretValue::Text("super-secret".to_string());
        assert_eq!(format!("{txt:?}"), "SecretValue::Text(<redacted>)");
        assert_eq!(txt.as_text(), Some("super-secret"));
        assert!(!txt.is_empty());

        let empty_txt = SecretValue::Text("   ".to_string());
        assert!(empty_txt.is_empty());

        let bytes = SecretValue::Bytes(vec![1, 2, 3]);
        assert_eq!(format!("{bytes:?}"), "SecretValue::Bytes(<3 bytes>)");
        assert_eq!(bytes.as_text(), None);
        assert!(!bytes.is_empty());
        assert!(SecretValue::Bytes(vec![]).is_empty());

        // Unavailable backend via get_or_init_shared
        let slot: Mutex<Option<Arc<KeyStore>>> = Mutex::new(None);
        let ks_err = KeyStore::get_or_init_shared(&slot, || Err(anyhow!("no keychain")));
        assert!(!ks_err.is_available());
        assert!(ks_err.backend_error().is_some());
        assert!(ks_err.set_key("OPENAI_API_KEY", "sk-1").is_err());
        assert!(ks_err.remove_key("OPENAI_API_KEY").is_err());
        // Cached on second call
        let ks_err2 = KeyStore::get_or_init_shared(&slot, || panic!("should reuse cached"));
        assert!(Arc::ptr_eq(&ks_err, &ks_err2));

        // In-memory store: binary secret under custom URN, empty secret removal, validation error
        let mem = KeyStore::init_in_memory();
        assert!(mem.is_available());
        assert!(
            mem.set_secret(&api_key_urn("OPENAI_API_KEY"), SecretValue::Bytes(vec![1]))
                .is_err()
        );
        mem.set_secret("urn:polyglot:custom:cert", SecretValue::Bytes(vec![9, 8]))
            .unwrap_or_else(|e| panic!("set bytes: {e}"));
        assert_eq!(
            mem.get_secret("urn:polyglot:custom:cert"),
            Some(SecretValue::Bytes(vec![9, 8]))
        );
        mem.set_secret("urn:polyglot:custom:cert", SecretValue::Bytes(vec![]))
            .unwrap_or_else(|e| panic!("clear bytes: {e}"));
        assert_eq!(mem.get_secret("urn:polyglot:custom:cert"), None);

        // Removing key on empty store hits NoEntry branch cleanly
        mem.set_key("OPENAI_API_KEY", "   ")
            .unwrap_or_else(|e| panic!("clear key: {e}"));
        assert_eq!(mem.key_source("OPENAI_API_KEY", |_| None), KeySource::None);

        // Store with empty bytes -> empty map
        let mock_empty: Arc<CredentialStore> =
            keyring_core::mock::Store::new().unwrap_or_else(|e| panic!("mock: {e}"));
        let entry_e = Entry::new_in_store(&mock_empty, KEYRING_SERVICE, KEYRING_USER)
            .unwrap_or_else(|e| panic!("entry: {e}"));
        entry_e
            .set_secret(&[])
            .unwrap_or_else(|e| panic!("set empty: {e}"));
        let ks_empty = KeyStore::from_store(mock_empty);
        assert!(ks_empty.backend_error().is_none());

        // Store with corrupt postcard bytes -> backend_error populated
        let mock_corrupt: Arc<CredentialStore> =
            keyring_core::mock::Store::new().unwrap_or_else(|e| panic!("mock: {e}"));
        let entry_c = Entry::new_in_store(&mock_corrupt, KEYRING_SERVICE, KEYRING_USER)
            .unwrap_or_else(|e| panic!("entry: {e}"));
        entry_c
            .set_secret(&[0xFF, 0xFE, 0xFD, 0xFC])
            .unwrap_or_else(|e| panic!("set corrupt: {e}"));
        let ks_corrupt = KeyStore::from_store(mock_corrupt);
        assert!(ks_corrupt.backend_error().is_some());

        // Store with invalid entry type (Bytes under API key URN) -> backend_error populated
        let mock_invalid: Arc<CredentialStore> =
            keyring_core::mock::Store::new().unwrap_or_else(|e| panic!("mock: {e}"));
        let entry_i = Entry::new_in_store(&mock_invalid, KEYRING_SERVICE, KEYRING_USER)
            .unwrap_or_else(|e| panic!("entry: {e}"));
        let mut bad_map = HashMap::new();
        bad_map.insert(
            api_key_urn("ANTHROPIC_API_KEY"),
            SecretValue::Bytes(vec![7]),
        );
        let encoded = postcard::to_stdvec(&bad_map).unwrap_or_else(|e| panic!("encode: {e}"));
        entry_i
            .set_secret(&encoded)
            .unwrap_or_else(|e| panic!("set bad: {e}"));
        let ks_invalid = KeyStore::from_store(mock_invalid);
        assert!(ks_invalid.backend_error().is_some());
    }

    struct FailingStreamer;
    impl ChatStreamer for FailingStreamer {
        fn stream_chat<'a>(
            &'a self,
            _model_spec: &'a str,
            _chat_req: ChatRequest,
            _options: &'a ChatOptions,
        ) -> Pin<Box<dyn Future<Output = Result<AgentStream>> + Send + 'a>> {
            Box::pin(async { Err(anyhow!("transport failure")) })
        }
    }

    struct ItemErrorStreamer;
    impl ChatStreamer for ItemErrorStreamer {
        fn stream_chat<'a>(
            &'a self,
            _model_spec: &'a str,
            _chat_req: ChatRequest,
            _options: &'a ChatOptions,
        ) -> Pin<Box<dyn Future<Output = Result<AgentStream>> + Send + 'a>> {
            Box::pin(async {
                let s = futures::stream::iter(vec![
                    Ok(ChatStreamEvent::Heartbeat),
                    Err(anyhow!("stream dropped")),
                ]);
                Ok(Box::pin(s) as AgentStream)
            })
        }
    }

    struct CustomEventsStreamer {
        rounds: Mutex<Vec<Vec<ChatStreamEvent>>>,
    }
    impl ChatStreamer for CustomEventsStreamer {
        fn stream_chat<'a>(
            &'a self,
            _model_spec: &'a str,
            _chat_req: ChatRequest,
            _options: &'a ChatOptions,
        ) -> Pin<Box<dyn Future<Output = Result<AgentStream>> + Send + 'a>> {
            let mut guard = self.rounds.lock().unwrap_or_else(|e| e.into_inner());
            let events = if guard.is_empty() {
                Vec::new()
            } else {
                guard.remove(0)
            };
            Box::pin(async move {
                let s = futures::stream::iter(events.into_iter().map(Ok));
                Ok(Box::pin(s) as AgentStream)
            })
        }
    }

    #[tokio::test]
    async fn agent_usage_formatting_and_streaming_edge_cases() {
        let usage = Usage {
            prompt_tokens: Some(120),
            completion_tokens: Some(80),
            prompt_tokens_details: Some(PromptTokensDetails {
                cached_tokens: Some(40),
                ..Default::default()
            }),
            completion_tokens_details: Some(CompletionTokensDetails {
                reasoning_tokens: Some(15),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut tu = TokenUsage::from_genai(&usage).unwrap_or_default();
        assert!(!tu.is_empty());
        assert_eq!(tu.total_tokens(), 200);
        assert_eq!(tu.cached_tokens, 40);
        assert_eq!(tu.reasoning_tokens, 15);
        tu.add_assign(tu);
        assert_eq!(tu.total_tokens(), 400);

        assert_eq!(format_compact_tokens(500), "500");
        assert_eq!(format_compact_tokens(2_000), "2k");
        assert_eq!(format_compact_tokens(12_400), "12.4k");
        assert_eq!(format_compact_tokens(2_000_000), "2M");
        assert_eq!(format_compact_tokens(1_250_000), "1.25M");
        assert_eq!(format_exact_tokens(12_345_678), "12,345,678");
        assert_eq!(format_turn_duration(Duration::from_millis(420)), "420ms");
        assert_eq!(format_turn_duration(Duration::from_millis(3200)), "3.2s");
        assert_eq!(format_turn_duration(Duration::from_secs(120)), "2m");
        assert_eq!(format_turn_duration(Duration::from_secs(74)), "1m 14s");

        // 1. Transport error on stream_chat
        let mut history = vec![ChatMessage::user("hi")];
        let mut events = Vec::new();
        run_turn_with_streamer_for_target(
            &FailingStreamer,
            "openai::gpt-4o",
            "sys".into(),
            &mut history,
            None,
            2,
            |e| events.push(e),
        )
        .await;
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Failed(_))));

        // 2. Stream item error
        let mut events2 = Vec::new();
        run_turn_with_streamer_for_target(
            &ItemErrorStreamer,
            "openai::gpt-4o",
            "sys".into(),
            &mut history,
            None,
            2,
            |e| events2.push(e),
        )
        .await;
        assert!(events2.iter().any(|e| matches!(e, AgentEvent::Failed(_))));

        // 3. Chunk without prior Start + stream ending without End event
        let no_end = CustomEventsStreamer {
            rounds: Mutex::new(vec![vec![
                ChatStreamEvent::Chunk(StreamChunk {
                    content: "partial".into(),
                }),
                ChatStreamEvent::Chunk(StreamChunk {
                    content: String::new(),
                }),
            ]]),
        };
        let mut hist3 = vec![ChatMessage::user("hi")];
        let mut events3 = Vec::new();
        run_turn_with_streamer_for_target(
            &no_end,
            "openai::gpt-4o",
            "sys".into(),
            &mut hist3,
            None,
            2,
            |e| events3.push(e),
        )
        .await;
        assert!(
            events3
                .iter()
                .any(|e| matches!(e, AgentEvent::StreamStarted))
        );
        assert!(
            events3
                .iter()
                .any(|e| matches!(e, AgentEvent::TurnFinished))
        );
        assert_eq!(hist3.len(), 2);

        // 4. Captured text in End with no prior Chunk + tool call when target is None
        let tc = ToolCall {
            call_id: "c1".into(),
            fn_name: "get_project_status".into(),
            fn_arguments: json!({}),
            thought_signatures: None,
        };
        let tool_then_captured = CustomEventsStreamer {
            rounds: Mutex::new(vec![
                vec![ChatStreamEvent::End(StreamEnd {
                    captured_usage: None,
                    captured_stop_reason: None,
                    captured_content: Some(MessageContent::from(vec![tc])),
                    captured_reasoning_content: None,
                    captured_response_id: None,
                })],
                vec![ChatStreamEvent::End(StreamEnd {
                    captured_usage: None,
                    captured_stop_reason: None,
                    captured_content: Some(MessageContent::from_text("final captured text")),
                    captured_reasoning_content: None,
                    captured_response_id: None,
                })],
            ]),
        };
        let mut hist4 = vec![ChatMessage::user("check")];
        let mut events4 = Vec::new();
        run_turn_with_streamer_for_target(
            &tool_then_captured,
            "openai::gpt-4o",
            "sys".into(),
            &mut hist4,
            None,
            4,
            |e| events4.push(e),
        )
        .await;
        assert!(
            events4
                .iter()
                .any(|e| matches!(e, AgentEvent::ToolFinished { ok: false, .. }))
        );
        assert!(events4.iter().any(|e| matches!(
            e,
            AgentEvent::TextDelta(t) if t == "final captured text"
        )));

        // 5. Real genai::Client via run_turn -> fails fast without API key and covers Client ChatStreamer
        let ks = KeyStore::init_in_memory();
        let client = build_genai_client(ks).unwrap_or_else(|e| panic!("client: {e}"));
        let mut hist5 = vec![ChatMessage::user("hello")];
        let mut events5 = Vec::new();
        run_turn(
            &client,
            "cohere::command-r",
            "sys".into(),
            &mut hist5,
            None,
            |e| events5.push(e),
        )
        .await;
        assert!(events5.iter().any(|e| matches!(e, AgentEvent::Failed(_))));
    }

    #[test]
    fn prompt_covers_none_project_glossary_variants_and_mixed_workspace() {
        let none_prompt = system_prompt_for_scope(None);
        assert!(none_prompt.contains("No localization project is currently open"));

        let proj_ctx = ProjectContext {
            project_name: "Demo".into(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".into(),
            locales: vec![],
            source_dir: "locales".into(),
            targets: vec![],
            active_file: Some("locales/en/ui.mf2".into()),
            active_locale: None,
            glossary_summary: GlossaryPromptSummary {
                protected_terms: vec!["Polyglot".into()],
                total_protected_count: 5,
                forbidden_terms: vec![
                    ("OldBrand".into(), Some("NewBrand".into())),
                    ("BannedWord".into(), None),
                ],
                terminology_glossary_count: 1,
                terminology_term_count: 12,
            },
        };
        let proj_prompt =
            system_prompt_for_scope(Some(&AiPromptContext::Project(proj_ctx.clone())));
        assert!(proj_prompt.contains("none configured"));
        assert!(proj_prompt.contains("4 additional protected terms"));
        assert!(proj_prompt.contains("`OldBrand` (use `NewBrand`)"));
        assert!(proj_prompt.contains("`BannedWord`"));
        assert!(proj_prompt.contains("12 terms"));

        let mf2_ctx = ProjectContext {
            project_name: "Mf2App".into(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".into(),
            locales: vec!["en".into(), "fr".into()],
            source_dir: "locales".into(),
            targets: vec![("web".into(), TargetFormat::I18next)],
            active_file: None,
            active_locale: None,
            glossary_summary: GlossaryPromptSummary::default(),
        };
        let ws_prompt =
            system_prompt_for_scope(Some(&AiPromptContext::Workspace(WorkspacePromptContext {
                workspace_name: "MixedWS".into(),
                projects: vec![mf2_ctx, proj_ctx],
            })));
        assert!(ws_prompt.contains("ICU MessageFormat 2"));

        let unknown_tag_prompt = build_auto_translate_project_prompt("Demo", "en", "zz-ZZ");
        assert!(unknown_tag_prompt.contains("`zz-ZZ`"));
    }
}
