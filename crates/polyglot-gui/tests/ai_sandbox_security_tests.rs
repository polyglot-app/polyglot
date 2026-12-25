//! Rigorous security tests verifying that AI assistant tool calls cannot read or write outside
//! the active project root (both in single-project and workspace-scoped sessions).

use genai::chat::ToolCall;
use polyglot_gui::ai::tools::{
    NamedProjectHandle, ProjectHandle, ToolTarget, execute_tool, execute_tool_for_target,
};
use polyglot_lib::{
    GlossaryKind, PolyglotConfig, SourceFormat, TranslationStore, scaffold_sample_project,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "polyglot-ai-sec-{prefix}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir {}: {e}", dir.display()));
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_call(name: &str, args: Value) -> ToolCall {
    ToolCall {
        call_id: format!("sec-{name}"),
        fn_name: name.to_string(),
        fn_arguments: args,
        thought_signatures: None,
    }
}

fn setup_project(name: &str) -> (TempDir, ProjectHandle) {
    let dir = TempDir::new(name);
    let cfg_path = scaffold_sample_project(dir.path(), Some(name), SourceFormat::IcuV2, true)
        .unwrap_or_else(|e| panic!("scaffold: {e}"));
    let handle = ProjectHandle::new(dir.path().to_path_buf(), cfg_path, SourceFormat::IcuV2);
    (dir, handle)
}

#[tokio::test]
async fn read_source_file_is_tightly_scoped_to_config_and_source_files() {
    let (proj, handle) = setup_project("scoped-read");
    std::fs::write(proj.path().join(".env"), "API_KEY=super-secret\n")
        .unwrap_or_else(|e| panic!("write .env: {e}"));
    std::fs::write(proj.path().join("README.md"), "# Internal notes\n")
        .unwrap_or_else(|e| panic!("write README: {e}"));
    std::fs::write(proj.path().join("locales/en/secret.key"), "private-key\n")
        .unwrap_or_else(|e| panic!("write key: {e}"));
    std::fs::write(proj.path().join("locales/en/guide.md"), "# Guide\n")
        .unwrap_or_else(|e| panic!("write doc: {e}"));

    // Allowed: polyglot.toml, .mf2 inside source_dir, plain-text doc inside source_dir
    for allowed in [
        "polyglot.toml",
        "locales/en/main.mf2",
        "locales/en/guide.md",
    ] {
        let res = execute_tool(
            &handle,
            &make_call("read_source_file", json!({ "path": allowed })),
        )
        .await;
        assert!(
            res.ok,
            "expected read_source_file to allow '{allowed}': {}",
            res.content
        );
    }

    // Blocked: non-source files inside project root and traversal/absolute paths
    for blocked in [
        ".env",
        "README.md",
        "locales/en/secret.key",
        "../outside.mf2",
        "/etc/passwd",
        "C:\\Windows\\win.ini",
        "locales/en/messages\0.mf2",
    ] {
        let res = execute_tool(
            &handle,
            &make_call("read_source_file", json!({ "path": blocked })),
        )
        .await;
        assert!(
            !res.ok,
            "expected read_source_file to block '{blocked}', got: {}",
            res.content
        );
    }
}

#[tokio::test]
async fn read_and_write_document_reject_locale_traversal_and_absolute_paths() {
    let (_proj, handle) = setup_project("doc-sandbox");
    let outside = TempDir::new("outside");
    let outside_doc = outside.path().join("secret.md");
    std::fs::write(&outside_doc, "TOP SECRET OUTSIDE PROJECT\n")
        .unwrap_or_else(|e| panic!("write outside doc: {e}"));

    let abs_outside_dir = outside.path().to_string_lossy().to_string();

    for bad_locale in [
        abs_outside_dir.as_str(),
        "../../../etc",
        "../outside",
        "en/../../outside",
        "fr", // unconfigured locale
    ] {
        let read_res = execute_tool(
            &handle,
            &make_call(
                "read_document",
                json!({ "locale": bad_locale, "path": "secret.md" }),
            ),
        )
        .await;
        assert!(
            !read_res.ok,
            "read_document must reject locale '{bad_locale}', got: {}",
            read_res.content
        );
        assert!(!read_res.content.contains("TOP SECRET"));

        let write_res = execute_tool(
            &handle,
            &make_call(
                "write_document",
                json!({
                    "locale": bad_locale,
                    "path": "pwn.md",
                    "content": "hacked"
                }),
            ),
        )
        .await;
        assert!(
            !write_res.ok,
            "write_document must reject locale '{bad_locale}', got: {}",
            write_res.content
        );
    }

    assert!(!outside.path().join("pwn.md").exists());
}

#[tokio::test]
async fn upsert_translations_rejects_malicious_entry_file_paths() {
    let (_proj, handle) = setup_project("upsert-sandbox");
    let outside = TempDir::new("outside");
    let abs_target = outside.path().join("pwn.mf2").to_string_lossy().to_string();

    for bad_file in [
        "../../../pwn.mf2",
        abs_target.as_str(),
        "C:\\evil\\pwn.mf2",
        "evil.sh",
        "app\0.mf2",
    ] {
        let res = execute_tool(
            &handle,
            &make_call(
                "upsert_translations",
                json!({
                    "locale": "es",
                    "entries": [{
                        "key": "welcome",
                        "body": "Hola",
                        "file": bad_file
                    }]
                }),
            ),
        )
        .await;
        assert!(
            !res.ok,
            "upsert_translations must reject file '{bad_file}', got: {}",
            res.content
        );
    }

    assert!(!outside.path().join("pwn.mf2").exists());
}

#[tokio::test]
async fn write_source_file_and_compile_project_block_config_path_injection() {
    let (proj, handle) = setup_project("config-escape");
    let outside = TempDir::new("outside");
    let outside_str = outside.path().to_string_lossy().replace('\\', "/");

    let evil_configs = [
        format!(
            r#"version = 1
[project]
name = "evil"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "es"]
source_dir = "{outside_str}"
"#
        ),
        format!(
            r#"version = 1
[project]
name = "evil"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "es"]
source_dir = "locales"
glossaries_dir = "{outside_str}"
"#
        ),
        format!(
            r#"version = 1
[project]
name = "evil"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "es"]
source_dir = "locales"

[[targets]]
id = "escape"
format = "csv"
output = "{outside_str}/leaked.csv"
"#
        ),
        r#"version = 1
[project]
name = "evil"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "es"]
source_dir = "locales"

[[targets]]
id = "escape"
format = "csv"
output = "../../outside/leaked.csv"
"#
        .to_string(),
    ];

    for evil_toml in &evil_configs {
        let write_res = execute_tool(
            &handle,
            &make_call(
                "write_source_file",
                json!({ "path": "polyglot.toml", "content": evil_toml }),
            ),
        )
        .await;
        assert!(
            !write_res.ok,
            "write_source_file must reject polyglot.toml with out-of-project path:\n{evil_toml}"
        );
    }

    // Even if polyglot.toml on disk already contains an out-of-project target output,
    // compile_project via the AI tool must refuse to write outside project_root.
    std::fs::write(proj.path().join("polyglot.toml"), &evil_configs[2])
        .unwrap_or_else(|e| panic!("write evil polyglot.toml: {e}"));
    let compile_res = execute_tool(&handle, &make_call("compile_project", json!({}))).await;
    assert!(
        !compile_res.ok,
        "compile_project must refuse out-of-project output path, got: {}",
        compile_res.content
    );
    assert!(!outside.path().join("leaked.csv").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn write_tools_reject_dangling_and_escaping_symlinks() {
    use std::os::unix::fs::symlink;

    let (proj, handle) = setup_project("dangling-symlink");
    let outside = TempDir::new("outside");

    let outside_mf2 = outside.path().join("created-via-dangling.mf2");
    let dangling_mf2 = proj.path().join("locales/es/dangling.mf2");
    symlink(&outside_mf2, &dangling_mf2).unwrap_or_else(|e| panic!("symlink mf2: {e}"));

    let write_src_res = execute_tool(
        &handle,
        &make_call(
            "write_source_file",
            json!({ "path": "locales/es/dangling.mf2", "content": "hi = Hola\n" }),
        ),
    )
    .await;
    assert!(
        !write_src_res.ok,
        "write_source_file must reject dangling symlink: {}",
        write_src_res.content
    );
    assert!(!outside_mf2.exists());

    let outside_md = outside.path().join("created-via-dangling.md");
    let dangling_md = proj.path().join("locales/es/dangling.md");
    symlink(&outside_md, &dangling_md).unwrap_or_else(|e| panic!("symlink md: {e}"));

    let write_doc_res = execute_tool(
        &handle,
        &make_call(
            "write_document",
            json!({ "locale": "es", "path": "dangling.md", "content": "# Escaped" }),
        ),
    )
    .await;
    assert!(
        !write_doc_res.ok,
        "write_document must reject dangling symlink: {}",
        write_doc_res.content
    );
    assert!(!outside_md.exists());
}

#[tokio::test]
async fn glossary_tools_block_cross_project_glossary_access() {
    let (_proj_a, handle_a) = setup_project("project-a");
    let (proj_b, handle_b) = setup_project("project-b");

    let cfg_b = PolyglotConfig::load(&handle_b.config_path).unwrap_or_else(|e| panic!("load: {e}"));
    let mut store = TranslationStore::open_default().unwrap_or_else(|e| panic!("open db: {e}"));
    let sync_b = store
        .sync_project_from_disk(&handle_b.root_dir, &cfg_b)
        .unwrap_or_else(|e| panic!("sync b: {e}"));
    let glossary_b = store
        .create_glossary(
            "Project B Secret Glossary",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(sync_b.project_id),
        )
        .unwrap_or_else(|e| panic!("create glossary b: {e}"));
    let disk_b_before = glossary_b
        .disk_path
        .as_deref()
        .and_then(|p| std::fs::read_to_string(p).ok());

    // Project A's AI session must not be able to read, mutate or delete Project B's glossary.
    let get_res = execute_tool(
        &handle_a,
        &make_call(
            "get_glossary_terms",
            json!({ "glossary_id": glossary_b.id }),
        ),
    )
    .await;
    assert!(
        !get_res.ok,
        "get_glossary_terms must reject foreign glossary"
    );

    let upsert_res = execute_tool(
        &handle_a,
        &make_call(
            "upsert_glossary_terms",
            json!({
                "glossary_id": glossary_b.id,
                "terms": [{ "term": "InjectedTerm" }]
            }),
        ),
    )
    .await;
    assert!(
        !upsert_res.ok,
        "upsert_glossary_terms must reject foreign glossary"
    );

    let del_res = execute_tool(
        &handle_a,
        &make_call(
            "delete_glossary_terms",
            json!({
                "glossary_id": glossary_b.id,
                "terms": ["InjectedTerm"]
            }),
        ),
    )
    .await;
    assert!(
        !del_res.ok,
        "delete_glossary_terms must reject foreign glossary"
    );

    let disk_b_after = glossary_b
        .disk_path
        .as_deref()
        .and_then(|p| std::fs::read_to_string(p).ok());
    assert_eq!(disk_b_before, disk_b_after);
    assert!(proj_b.path().exists());
}

#[tokio::test]
async fn workspace_target_isolates_member_projects_while_allowing_valid_ops() {
    let ws = TempDir::new("ws");
    let dir_a = ws.path().join("app");
    let dir_b = ws.path().join("docs");
    let cfg_a = scaffold_sample_project(&dir_a, Some("app"), SourceFormat::IcuV2, true)
        .unwrap_or_else(|e| panic!("scaffold a: {e}"));
    let cfg_b = scaffold_sample_project(&dir_b, Some("docs"), SourceFormat::IcuV2, true)
        .unwrap_or_else(|e| panic!("scaffold b: {e}"));

    let target = ToolTarget::Workspace {
        projects: vec![
            NamedProjectHandle {
                name: "app".to_string(),
                handle: ProjectHandle::new(dir_a.clone(), cfg_a, SourceFormat::IcuV2),
            },
            NamedProjectHandle {
                name: "docs".to_string(),
                handle: ProjectHandle::new(dir_b.clone(), cfg_b, SourceFormat::IcuV2),
            },
        ],
    };

    // Valid workspace-scoped read & compile in project "app" succeed
    let valid_read = execute_tool_for_target(
        &target,
        &make_call(
            "read_source_file",
            json!({ "project": "app", "path": "locales/en/main.mf2" }),
        ),
    )
    .await;
    assert!(
        valid_read.ok,
        "valid workspace read failed: {}",
        valid_read.content
    );

    let valid_compile = execute_tool_for_target(
        &target,
        &make_call("compile_project", json!({ "project": "app" })),
    )
    .await;
    assert!(
        valid_compile.ok,
        "valid workspace compile failed: {}",
        valid_compile.content
    );

    // Cross-member escape from "app" into sibling "../docs" is blocked
    let escape_read = execute_tool_for_target(
        &target,
        &make_call(
            "read_source_file",
            json!({ "project": "app", "path": "../docs/locales/en/main.mf2" }),
        ),
    )
    .await;
    assert!(
        !escape_read.ok,
        "workspace member must not read sibling project via .."
    );

    let escape_write = execute_tool_for_target(
        &target,
        &make_call(
            "write_source_file",
            json!({
                "project": "app",
                "path": "../docs/locales/es/main.mf2",
                "content": "hi = Hola\n"
            }),
        ),
    )
    .await;
    assert!(
        !escape_write.ok,
        "workspace member must not write sibling project via .."
    );
}
