//! Integration tests extracted from GUI view and workspace model modules.

mod command_palette_tests {
    use gpui_kit::Keystroke;
    use polyglot_gui::command_palette::{
        COMMAND_PALETTE_SHORTCUT, CommandGroup, filter_commands, mock_commands, step_selection,
    };

    #[test]
    fn empty_query_returns_all_commands() {
        let commands = mock_commands();
        let matched = filter_commands("", commands);
        assert_eq!(matched.len(), commands.len());
    }

    #[test]
    fn filter_matches_labels_and_keywords_case_insensitively() {
        let commands = mock_commands();

        let add_lang = filter_commands("LANGUAGE", commands);
        assert!(add_lang.iter().any(|&ix| commands[ix].id == "add-language"));

        let by_keyword = filter_commands("locale", commands);
        assert!(
            by_keyword
                .iter()
                .any(|&ix| commands[ix].id == "add-language")
        );

        let multi_token = filter_commands("add tar", commands);
        assert_eq!(multi_token.len(), 1);
        assert_eq!(commands[multi_token[0]].id, "add-target");

        let none = filter_commands("nonexistent-xyz", commands);
        assert!(none.is_empty());
    }

    #[test]
    fn step_selection_wraps_around_cleanly() {
        assert_eq!(step_selection(0, 1, 4), 1);
        assert_eq!(step_selection(3, 1, 4), 0);
        assert_eq!(step_selection(0, -1, 4), 3);
        assert_eq!(step_selection(2, -1, 4), 1);
        assert_eq!(step_selection(0, 1, 0), 0);
    }

    #[test]
    fn all_command_shortcuts_parse_are_unique_and_avoid_macos_conflicts() {
        let forbidden_macos = ["cmd-shift-d", "cmd-shift-l", "cmd-shift-a", "cmd-shift-t"];
        assert!(
            Keystroke::parse(COMMAND_PALETTE_SHORTCUT).is_ok(),
            "command palette shortcut `{COMMAND_PALETTE_SHORTCUT}` must parse"
        );
        let mut seen = std::collections::HashSet::new();
        seen.insert(COMMAND_PALETTE_SHORTCUT);
        for cmd in mock_commands() {
            if cmd.shortcut.is_empty() {
                continue;
            }
            assert!(
                Keystroke::parse(cmd.shortcut).is_ok(),
                "command `{}` shortcut `{}` must parse",
                cmd.id,
                cmd.shortcut
            );
            assert!(
                seen.insert(cmd.shortcut),
                "duplicate shortcut `{}` on command `{}`",
                cmd.shortcut,
                cmd.id
            );
            assert!(
                !forbidden_macos.contains(&cmd.shortcut),
                "command `{}` uses macOS-conflicting shortcut `{}`",
                cmd.id,
                cmd.shortcut
            );
        }
    }

    #[test]
    fn commands_follow_translate_projects_view_then_footer_order() {
        let groups: Vec<CommandGroup> = mock_commands().iter().map(|c| c.group).collect();
        let mut deduped = groups;
        deduped.dedup();
        assert_eq!(
            deduped,
            vec![
                CommandGroup::Translate,
                CommandGroup::AiAssistant,
                CommandGroup::Windows,
                CommandGroup::Projects,
                CommandGroup::View,
                CommandGroup::Footer,
            ]
        );
        assert!(
            mock_commands().iter().all(|c| c.id != "open-config"),
            "Edit polyglot.toml should not be present"
        );
        assert_eq!(mock_commands().last().map(|c| c.id), Some("open-settings"));
        let view_cmd_ids: Vec<&str> = mock_commands()
            .iter()
            .filter(|c| c.group == CommandGroup::View)
            .map(|c| c.id)
            .collect();
        assert_eq!(view_cmd_ids.first().copied(), Some("toggle-sidebar"));
        assert_eq!(view_cmd_ids.get(1).copied(), Some("toggle-editor"));
        assert_eq!(view_cmd_ids.get(2).copied(), Some("toggle-diagnostics"));
    }
}

mod toolbar_search_tests {
    use polyglot_gui::toolbar_search::{
        FlatSearchRow, ScopedSearchHit, first_selectable_index, group_search_hits,
        icon_for_doc_type, step_selectable_index,
    };
    use polyglot_lib::{SearchDocType, SearchHit};

    fn make_hit(
        project_ix: usize,
        locale: &str,
        doc_type: SearchDocType,
        entry_key: &str,
        content: &str,
    ) -> ScopedSearchHit {
        ScopedSearchHit {
            project_ix,
            project_name: format!("Proj{project_ix}"),
            hit: SearchHit {
                doc_type,
                locale: locale.to_string(),
                entry_key: entry_key.to_string(),
                source_ref: format!("{locale}:{entry_key}"),
                content: content.to_string(),
                rank: -1.0,
                file_path: None,
                line: None,
                glossary_id: None,
            },
        }
    }

    #[test]
    fn groups_multiple_hits_for_same_key_and_keeps_single_hits_flat() {
        let rows = group_search_hits(vec![
            make_hit(0, "fr", SearchDocType::Message, "save", "Enregistrer"),
            make_hit(0, "en", SearchDocType::Message, "save", "Save"),
            make_hit(0, "en", SearchDocType::Comment, "save", "Save button"),
            make_hit(0, "en", SearchDocType::Message, "cancel", "Cancel"),
        ]);

        assert_eq!(rows.len(), 5);
        assert!(matches!(
            &rows[0],
            FlatSearchRow::GroupHeader { entry_key, hit_count: 3, .. } if entry_key == "save"
        ));
        assert!(matches!(
            &rows[1],
            FlatSearchRow::Hit { indented: true, item } if item.hit.locale == "en" && item.hit.doc_type == SearchDocType::Message
        ));
        assert!(matches!(
            &rows[2],
            FlatSearchRow::Hit { indented: true, item } if item.hit.locale == "en" && item.hit.doc_type == SearchDocType::Comment
        ));
        assert!(matches!(
            &rows[3],
            FlatSearchRow::Hit { indented: true, item } if item.hit.locale == "fr"
        ));
        assert!(matches!(
            &rows[4],
            FlatSearchRow::Hit { indented: false, item } if item.hit.entry_key == "cancel"
        ));
    }

    #[test]
    fn keyboard_stepping_skips_group_headers_and_wraps() {
        let rows = group_search_hits(vec![
            make_hit(0, "en", SearchDocType::Message, "save", "Save"),
            make_hit(0, "fr", SearchDocType::Message, "save", "Enregistrer"),
            make_hit(0, "en", SearchDocType::Message, "cancel", "Cancel"),
        ]);
        // rows: [0: GroupHeader("save"), 1: Hit(en), 2: Hit(fr), 3: Hit(cancel)]
        assert_eq!(first_selectable_index(&rows), Some(1));
        assert_eq!(step_selectable_index(&rows, Some(1), 1), Some(2));
        assert_eq!(step_selectable_index(&rows, Some(2), 1), Some(3));
        assert_eq!(step_selectable_index(&rows, Some(3), 1), Some(1));
        assert_eq!(step_selectable_index(&rows, Some(1), -1), Some(3));
    }

    #[test]
    fn icons_distinguish_messages_terms_comments_and_glossaries() {
        assert_ne!(
            icon_for_doc_type(SearchDocType::Message),
            icon_for_doc_type(SearchDocType::Comment)
        );
        assert_ne!(
            icon_for_doc_type(SearchDocType::Comment),
            icon_for_doc_type(SearchDocType::GlossaryTerm)
        );
        assert_ne!(
            icon_for_doc_type(SearchDocType::Message),
            icon_for_doc_type(SearchDocType::Term)
        );
    }

    #[test]
    fn deduplicates_workspace_and_global_glossary_terms_across_projects() {
        let mut h1 = make_hit(0, "core", SearchDocType::GlossaryTerm, "Polyglot", "en");
        h1.hit.source_ref = "glossary:g-1:term-1".to_string();
        h1.hit.glossary_id = Some("g-1".to_string());

        let mut h2 = make_hit(1, "cli", SearchDocType::GlossaryTerm, "Polyglot", "en");
        h2.hit.source_ref = "glossary:g-1:term-1".to_string();
        h2.hit.glossary_id = Some("g-1".to_string());

        let mut h3 = make_hit(2, "gui", SearchDocType::GlossaryTerm, "Polyglot", "en");
        h3.hit.source_ref = "glossary:g-1:term-1".to_string();
        h3.hit.glossary_id = Some("g-1".to_string());

        let rows = group_search_hits(vec![h1, h2, h3]);
        assert_eq!(rows.len(), 1);
        assert!(matches!(
            &rows[0],
            FlatSearchRow::Hit { item, indented: false } if item.hit.entry_key == "Polyglot"
        ));
    }
}

mod glossary_view_tests {
    use polyglot_gui::glossary_view::{GlossaryScopeLocales, collect_scope_target_locales};
    use polyglot_lib::GlossaryScope;

    #[test]
    fn collect_scope_target_locales_respects_scope_dedups_and_excludes_source() {
        let scopes = GlossaryScopeLocales {
            project: vec!["en".into(), "fr".into()],
            workspace: vec!["en".into(), "fr".into(), "de".into(), "FR".into()],
            global: vec!["en".into(), "fr".into(), "de".into(), "ja".into()],
        };

        assert_eq!(
            collect_scope_target_locales(&scopes, GlossaryScope::Project, "en", []),
            vec!["fr".to_string()]
        );
        assert_eq!(
            collect_scope_target_locales(&scopes, GlossaryScope::Workspace, "en", []),
            vec!["de".to_string(), "fr".to_string()]
        );
        assert_eq!(
            collect_scope_target_locales(
                &scopes,
                GlossaryScope::Global,
                "EN",
                vec!["es".to_string(), "ja".to_string()]
            ),
            vec![
                "de".to_string(),
                "es".to_string(),
                "fr".to_string(),
                "ja".to_string()
            ]
        );
    }
}

mod project_summary_tests {
    use polyglot_gui::project_summary::{
        BuiltSummaryRows, PREFIX_ROW_COUNT, SummaryFilter, SummaryRow, WorkspaceProjectSlice,
        aggregate_compile_status, aggregate_workspace_slices, build_summary_rows_with_groups,
        resolve_span_path,
    };
    use polyglot_gui::workspace_model::CompileStatus;
    use polyglot_lib::{
        DuplicateKeyOccurrence, ExtraKeyEntry, LocaleItemState, LocaleItemStatus,
        LocaleStatusSummary, MessageStatusEntry, ProjectStatusSummary, SourceFormat, SpanInfo,
    };
    use std::path::{Path, PathBuf};

    fn build_summary_rows(
        summary: &ProjectStatusSummary,
        source_locale: &str,
        filter: SummaryFilter,
        locale_filter: Option<&str>,
        search_query: &str,
    ) -> BuiltSummaryRows {
        let locale_filters: Vec<String> = locale_filter.map(str::to_owned).into_iter().collect();
        build_summary_rows_with_groups(
            summary,
            source_locale,
            &[],
            filter,
            &locale_filters,
            search_query,
        )
    }

    fn sample_span(line: usize) -> SpanInfo {
        SpanInfo {
            file: Some(PathBuf::from("locales/en/ui.mf2")),
            line: Some(line),
            column: Some(1),
            byte_range: None,
        }
    }

    fn make_item(key: &str, preview: &str, fr_state: LocaleItemState) -> MessageStatusEntry {
        let is_protected = fr_state.is_protected();
        let mut entry = MessageStatusEntry {
            key: key.to_string(),
            source_hash: 0,
            source_preview: preview.to_string(),
            source_span: sample_span(1),
            is_protected,
            source_duplicates: Vec::new(),
            locales: Default::default(),
        };
        let fr_preview = match &fr_state {
            LocaleItemState::Translated { .. } | LocaleItemState::Stale { .. } => {
                Some(format!("FR: {preview}"))
            }
            LocaleItemState::Untranslated { .. } | LocaleItemState::Protected { .. } => {
                Some(preview.to_string())
            }
            LocaleItemState::Missing => None,
        };
        entry.locales.insert(
            "fr".to_string(),
            LocaleItemStatus {
                state: fr_state,
                preview: fr_preview,
                duplicates: Vec::new(),
            },
        );
        entry
    }

    fn sample_summary() -> ProjectStatusSummary {
        let items = vec![
            make_item(
                "welcome",
                "Hello world",
                LocaleItemState::Translated {
                    hash: 1,
                    span: sample_span(1),
                    identical: false,
                },
            ),
            make_item(
                "goodbye",
                "Goodbye",
                LocaleItemState::Untranslated {
                    hash: 0,
                    span: sample_span(2),
                },
            ),
            make_item("missing_key", "Missing text", LocaleItemState::Missing),
        ];
        ProjectStatusSummary {
            source_locale: "en".to_string(),
            target_locales: vec!["fr".to_string()],
            total_messages: items.len(),
            total_translated: 1,
            total_protected: 0,
            total_missing_keys: 1,
            total_untranslated: 1,
            total_stale: 0,
            total_duplicate_keys: 1,
            total_extra_keys: 1,
            locales: vec![
                LocaleStatusSummary {
                    locale: "en".to_string(),
                    is_source: true,
                    total_source_keys: 3,
                    translated_count: 3,
                    protected_count: 0,
                    untranslated_count: 0,
                    stale_count: 0,
                    missing_count: 0,
                    duplicate_count: 0,
                    extra_count: 0,
                    missing_keys: Vec::new(),
                    untranslated_keys: Vec::new(),
                    stale_keys: Vec::new(),
                    duplicate_keys: Vec::new(),
                    extra_keys: Vec::new(),
                },
                LocaleStatusSummary {
                    locale: "fr".to_string(),
                    is_source: false,
                    total_source_keys: 3,
                    translated_count: 1,
                    protected_count: 0,
                    untranslated_count: 1,
                    stale_count: 0,
                    missing_count: 1,
                    duplicate_count: 1,
                    extra_count: 1,
                    missing_keys: vec!["missing_key".to_string()],
                    untranslated_keys: vec!["goodbye".to_string()],
                    stale_keys: Vec::new(),
                    duplicate_keys: Vec::new(),
                    extra_keys: Vec::new(),
                },
            ],
            items,
            extra_items: vec![ExtraKeyEntry {
                locale: "fr".to_string(),
                key: "orphan_key".to_string(),
                preview: "Old text".to_string(),
                hash: 42,
                span: sample_span(9),
            }],
            duplicates: vec![DuplicateKeyOccurrence {
                locale: "fr".to_string(),
                key: "goodbye".to_string(),
                first_span: sample_span(2),
                duplicate_span: sample_span(12),
            }],
            documents: Default::default(),
        }
    }

    #[test]
    fn build_summary_rows_all_filter_has_prefix_and_section_boundaries() {
        let summary = sample_summary();
        let built = build_summary_rows(&summary, "en", SummaryFilter::All, None, "");

        assert_eq!(built.visible_locales, vec![1]);
        assert_eq!(built.issues_count, 3); // 2 items with issues + 1 extra
        assert_eq!(
            built.rows,
            vec![
                SummaryRow::Header,
                SummaryRow::StatsStrip,
                SummaryRow::LocalesSection,
                SummaryRow::FilterToolbar,
                SummaryRow::DuplicatesHeading { count: 1 },
                SummaryRow::DuplicateItem {
                    dup_ix: 0,
                    is_first: true,
                    is_last: true,
                },
                SummaryRow::ExtrasHeading { count: 1 },
                SummaryRow::ExtraItem {
                    extra_ix: 0,
                    is_first: true,
                    is_last: true,
                },
                SummaryRow::MessagesHeading { shown: 3, total: 3 },
                SummaryRow::MessageItem {
                    item_ix: 0,
                    is_first: true,
                    is_last: false,
                    is_group_end: false,
                },
                SummaryRow::MessageItem {
                    item_ix: 1,
                    is_first: false,
                    is_last: false,
                    is_group_end: false,
                },
                SummaryRow::MessageItem {
                    item_ix: 2,
                    is_first: false,
                    is_last: true,
                    is_group_end: false,
                },
            ]
        );
    }

    #[test]
    fn build_summary_rows_respects_filters_and_case_insensitive_search() {
        let summary = sample_summary();

        let missing = build_summary_rows(&summary, "en", SummaryFilter::Missing, None, "");
        assert_eq!(
            &missing.rows[PREFIX_ROW_COUNT..],
            &[
                SummaryRow::MessagesHeading { shown: 1, total: 3 },
                SummaryRow::MessageItem {
                    item_ix: 2,
                    is_first: true,
                    is_last: true,
                    is_group_end: false,
                },
            ]
        );

        let extra_only = build_summary_rows(&summary, "en", SummaryFilter::Extra, None, "");
        assert_eq!(
            &extra_only.rows[PREFIX_ROW_COUNT..],
            &[
                SummaryRow::ExtrasHeading { count: 1 },
                SummaryRow::ExtraItem {
                    extra_ix: 0,
                    is_first: true,
                    is_last: true,
                },
            ]
        );

        let search_hit = build_summary_rows(&summary, "en", SummaryFilter::All, None, "HELLO");
        assert_eq!(
            &search_hit.rows[PREFIX_ROW_COUNT..],
            &[
                SummaryRow::MessagesHeading { shown: 1, total: 3 },
                SummaryRow::MessageItem {
                    item_ix: 0,
                    is_first: true,
                    is_last: true,
                    is_group_end: false,
                },
            ]
        );

        let search_miss =
            build_summary_rows(&summary, "en", SummaryFilter::All, None, "no_such_key");
        assert_eq!(
            &search_miss.rows[PREFIX_ROW_COUNT..],
            &[
                SummaryRow::MessagesHeading { shown: 0, total: 3 },
                SummaryRow::MessagesEmpty {
                    no_source_messages: false,
                },
            ]
        );
    }

    #[test]
    fn build_summary_rows_handles_large_dataset() {
        let items: Vec<MessageStatusEntry> = (0..1000)
            .map(|i| {
                make_item(
                    &format!("key_{i:04}"),
                    &format!("Message number {i}"),
                    LocaleItemState::Untranslated {
                        hash: 0,
                        span: sample_span(i + 1),
                    },
                )
            })
            .collect();
        let summary = ProjectStatusSummary {
            source_locale: "en".to_string(),
            target_locales: vec!["fr".to_string()],
            total_messages: items.len(),
            total_translated: 0,
            total_protected: 0,
            total_missing_keys: 0,
            total_untranslated: items.len(),
            total_stale: 0,
            total_duplicate_keys: 0,
            total_extra_keys: 0,
            locales: Vec::new(),
            items,
            extra_items: Vec::new(),
            duplicates: Vec::new(),
            documents: Default::default(),
        };

        let built = build_summary_rows(&summary, "en", SummaryFilter::All, None, "");
        // 4 prefix + 1 MessagesHeading + 1000 MessageItems
        assert_eq!(built.rows.len(), 1005);
        assert_eq!(
            built.rows[5],
            SummaryRow::MessageItem {
                item_ix: 0,
                is_first: true,
                is_last: false,
                is_group_end: false,
            }
        );
        assert_eq!(
            built.rows[1004],
            SummaryRow::MessageItem {
                item_ix: 999,
                is_first: false,
                is_last: true,
                is_group_end: false,
            }
        );
    }

    #[test]
    fn display_preview_and_search_use_filtered_locale_text() {
        let summary = sample_summary();
        let welcome = &summary.items[0];
        let missing = &summary.items[2];

        assert_eq!(
            polyglot_gui::project_summary::display_preview_for_locale(welcome, None),
            ("Hello world", false)
        );
        assert_eq!(
            polyglot_gui::project_summary::display_preview_for_locale(welcome, Some("en")),
            ("Hello world", false)
        );
        assert_eq!(
            polyglot_gui::project_summary::display_preview_for_locale(welcome, Some("fr")),
            ("FR: Hello world", false)
        );
        assert_eq!(
            polyglot_gui::project_summary::display_preview_for_locale(missing, Some("fr")),
            ("Missing text", true)
        );

        let built = build_summary_rows(&summary, "en", SummaryFilter::All, Some("fr"), "fr: hello");
        assert!(built.rows.contains(&SummaryRow::MessageItem {
            item_ix: 0,
            is_first: true,
            is_last: true,
            is_group_end: false,
        }));
    }

    #[test]
    fn resolve_span_path_handles_absolute_project_relative_and_prefixed_relative_paths() {
        let base =
            std::env::temp_dir().join(format!("polyglot-resolve-span-test-{}", std::process::id()));
        let member_root = base.join("crates/polyglot-gui");
        let file_path = member_root.join("locales/en/ui.mf2");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(&file_path, "hello = Hello\n").unwrap();

        // 1. Absolute path
        let abs_span = SpanInfo {
            file: Some(file_path.clone()),
            line: Some(1),
            column: Some(1),
            byte_range: None,
        };
        assert_eq!(
            resolve_span_path(&member_root, &abs_span).as_deref(),
            Some(file_path.as_path())
        );

        // 2. Project-relative path
        let rel_span = SpanInfo {
            file: Some(PathBuf::from("locales/en/ui.mf2")),
            line: Some(1),
            column: Some(1),
            byte_range: None,
        };
        assert_eq!(
            resolve_span_path(&member_root, &rel_span).as_deref(),
            Some(file_path.as_path())
        );

        // 3. Relative path that already includes the relative member root (existing on disk)
        let rel_to_crate = PathBuf::from("locales/en/ui.mf2");
        if rel_to_crate.is_file() {
            let already_prefixed = SpanInfo {
                file: Some(rel_to_crate.clone()),
                line: Some(1),
                column: Some(1),
                byte_range: None,
            };
            let resolved =
                resolve_span_path(Path::new("crates/polyglot-gui"), &already_prefixed).unwrap();
            assert_eq!(resolved, rel_to_crate);
            assert!(resolved.is_file());
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn aggregate_workspace_slices_sums_stats_and_groups_messages_by_project() {
        let mut proj_a_summary = sample_summary();
        proj_a_summary.total_messages = 3;
        proj_a_summary.total_translated = 1;
        proj_a_summary.total_missing_keys = 1;
        proj_a_summary.total_untranslated = 1;

        // Second project with 2 messages and NO target locales (like polyglot-cli)
        let proj_b_summary = ProjectStatusSummary {
            source_locale: "en".to_string(),
            target_locales: Vec::new(),
            total_messages: 2,
            total_translated: 0,
            total_protected: 0,
            total_missing_keys: 0,
            total_untranslated: 0,
            total_stale: 0,
            total_duplicate_keys: 0,
            total_extra_keys: 0,
            locales: vec![LocaleStatusSummary {
                locale: "en".to_string(),
                is_source: true,
                total_source_keys: 2,
                translated_count: 2,
                protected_count: 0,
                untranslated_count: 0,
                stale_count: 0,
                missing_count: 0,
                duplicate_count: 0,
                extra_count: 0,
                missing_keys: Vec::new(),
                untranslated_keys: Vec::new(),
                stale_keys: Vec::new(),
                duplicate_keys: Vec::new(),
                extra_keys: Vec::new(),
            }],
            items: vec![
                MessageStatusEntry {
                    key: "cli_help".to_string(),
                    source_preview: "Show help".to_string(),
                    source_hash: 0,
                    source_span: SpanInfo {
                        file: Some(PathBuf::from("/ws/cli/locales/en/cli.mf2")),
                        line: Some(1),
                        column: Some(1),
                        byte_range: None,
                    },
                    is_protected: false,
                    source_duplicates: Vec::new(),
                    locales: Default::default(),
                },
                MessageStatusEntry {
                    key: "cli_version".to_string(),
                    source_preview: "Show version".to_string(),
                    source_hash: 0,
                    source_span: SpanInfo {
                        file: Some(PathBuf::from("/ws/cli/locales/en/cli.mf2")),
                        line: Some(2),
                        column: Some(1),
                        byte_range: None,
                    },
                    is_protected: false,
                    source_duplicates: Vec::new(),
                    locales: Default::default(),
                },
            ],
            extra_items: Vec::new(),
            duplicates: Vec::new(),
            documents: Default::default(),
        };

        let slices = vec![
            WorkspaceProjectSlice {
                project_ix: 0,
                project_name: "Website".to_string(),
                project_root: PathBuf::from("/ws/website"),
                source_format: SourceFormat::IcuV2,
                source_locale: "en".to_string(),
                target_count: 2,
                compile_status: CompileStatus::UpToDate,
                summary: Some(proj_a_summary),
            },
            WorkspaceProjectSlice {
                project_ix: 1,
                project_name: "CLI".to_string(),
                project_root: PathBuf::from("/ws/cli"),
                source_format: SourceFormat::IcuV2,
                source_locale: "en".to_string(),
                target_count: 1,
                compile_status: CompileStatus::Warnings(1),
                summary: Some(proj_b_summary),
            },
        ];

        assert_eq!(
            aggregate_compile_status(&slices),
            CompileStatus::Warnings(1)
        );

        let (summary, agg) = aggregate_workspace_slices(&slices);
        let summary = summary.unwrap();
        let agg = agg.unwrap();

        assert_eq!(summary.total_messages, 5);
        assert_eq!(summary.total_translated, 1);
        assert_eq!(summary.total_missing_keys, 1);
        assert_eq!(summary.total_untranslated, 1);
        // 1 translated out of 3*1 + 2*0 = 3 target slots -> 33%
        assert_eq!(agg.overall_completion_pct, Some(33));
        assert_eq!(agg.groups.len(), 2);
        assert_eq!(agg.item_group_ix, vec![0, 0, 0, 1, 1]);

        let built =
            build_summary_rows_with_groups(&summary, "", &agg.groups, SummaryFilter::All, &[], "");
        // Should contain a ProjectGroupHeading for Website (3 of 3) and CLI (2 of 2)
        assert!(built.rows.contains(&SummaryRow::ProjectGroupHeading {
            group_ix: 0,
            shown: 3,
            total: 3,
            is_first_group: true,
        }));
        assert!(built.rows.contains(&SummaryRow::ProjectGroupHeading {
            group_ix: 1,
            shown: 2,
            total: 2,
            is_first_group: false,
        }));

        // Searching by project name ("cli") shows only the CLI group
        let filtered = build_summary_rows_with_groups(
            &summary,
            "",
            &agg.groups,
            SummaryFilter::All,
            &[],
            "cli",
        );
        assert!(
            !filtered
                .rows
                .iter()
                .any(|r| matches!(r, SummaryRow::ProjectGroupHeading { group_ix: 0, .. }))
        );
        assert!(filtered.rows.contains(&SummaryRow::ProjectGroupHeading {
            group_ix: 1,
            shown: 2,
            total: 2,
            is_first_group: true,
        }));
    }

    #[test]
    fn protected_filter_isolates_protected_items_and_excludes_from_issues_and_untranslated() {
        let mut summary = sample_summary();
        summary.items.push(make_item(
            "brand_name",
            "Polyglot",
            LocaleItemState::Protected {
                hash: 0,
                span: sample_span(4),
            },
        ));
        summary.total_messages = summary.items.len();
        summary.total_protected = 1;

        let protected_rows = build_summary_rows(&summary, "en", SummaryFilter::Protected, None, "");
        let protected_indices: Vec<usize> = protected_rows
            .rows
            .iter()
            .filter_map(|r| match r {
                SummaryRow::MessageItem { item_ix, .. } => Some(*item_ix),
                _ => None,
            })
            .collect();
        assert_eq!(protected_indices, vec![3]);

        let untranslated_rows =
            build_summary_rows(&summary, "en", SummaryFilter::Untranslated, None, "");
        let untranslated_indices: Vec<usize> = untranslated_rows
            .rows
            .iter()
            .filter_map(|r| match r {
                SummaryRow::MessageItem { item_ix, .. } => Some(*item_ix),
                _ => None,
            })
            .collect();
        assert_eq!(untranslated_indices, vec![1]);

        let issues_rows = build_summary_rows(&summary, "en", SummaryFilter::Issues, None, "");
        let issue_indices: Vec<usize> = issues_rows
            .rows
            .iter()
            .filter_map(|r| match r {
                SummaryRow::MessageItem { item_ix, .. } => Some(*item_ix),
                _ => None,
            })
            .collect();
        assert!(!issue_indices.contains(&3));
    }
}

mod workspace_config_editor_tests {
    use polyglot_gui::workspace_config_editor::normalize_and_validate_member;
    use polyglot_gui::workspace_model::{OpenPathResult, WorkspaceModel};
    use polyglot_lib::{WorkspaceConfig, WorkspaceTable};
    use std::path::PathBuf;

    #[test]
    fn normalize_and_reload_workspace_members_preserves_files_on_disk() {
        let base = std::env::temp_dir().join(format!(
            "polyglot-ws-cfg-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ws_root = base.join("ws");
        let app_dir = ws_root.join("app");
        let web_dir = ws_root.join("web");
        std::fs::create_dir_all(app_dir.join("locales/en")).unwrap();
        std::fs::create_dir_all(web_dir.join("locales/en")).unwrap();
        std::fs::write(app_dir.join("locales/en/app.mf2"), "hello = Hello\n").unwrap();
        std::fs::write(web_dir.join("locales/en/web.mf2"), "hi = Hi\n").unwrap();
        std::fs::write(
            app_dir.join("polyglot.toml"),
            "[project]\nname = \"App\"\nsource_format = \"icu_v2\"\nsource_dir = \"locales\"\nsource_locale = \"en\"\nlocales = [\"en\"]\n",
        )
        .unwrap();
        std::fs::write(
            web_dir.join("polyglot.toml"),
            "[project]\nname = \"Web\"\nsource_format = \"icu_v2\"\nsource_dir = \"locales\"\nsource_locale = \"en\"\nlocales = [\"en\"]\n",
        )
        .unwrap();
        let ws_toml = ws_root.join("polyglot.toml");
        std::fs::write(
            &ws_toml,
            "version = 1\n\n[workspace]\nname = \"Suite\"\nmembers = [\"app\"]\n",
        )
        .unwrap();

        // Rejects duplicate and normalizes absolute member path to relative.
        let existing = vec![PathBuf::from("app")];
        assert!(normalize_and_validate_member(&ws_root, "app", &existing).is_err());
        let added =
            normalize_and_validate_member(&ws_root, &web_dir.display().to_string(), &existing)
                .unwrap();
        assert_eq!(added, PathBuf::from("web"));

        // Open workspace, add web member, reload, then remove web member and verify files remain.
        let mut model = WorkspaceModel::default();
        let OpenPathResult::Workspace { workspace_ix, .. } = model.open_path(&ws_toml).unwrap()
        else {
            panic!("expected workspace");
        };
        assert_eq!(
            model.workspace_member_project_indices(workspace_ix).len(),
            1
        );

        let cfg = WorkspaceConfig {
            version: 1,
            workspace: WorkspaceTable {
                name: Some("Suite Renamed".to_string()),
                glossaries_dir: None,
                members: vec![PathBuf::from("app"), PathBuf::from("web")],
            },
        };
        std::fs::write(&ws_toml, cfg.to_toml_string().unwrap()).unwrap();
        let new_indices = model.reload_workspace(workspace_ix).unwrap();
        assert_eq!(new_indices.len(), 1);
        assert_eq!(model.workspaces[workspace_ix].name, "Suite Renamed");
        assert_eq!(
            model.workspace_member_project_indices(workspace_ix).len(),
            2
        );

        // Remove web member from workspace; its files on disk must remain untouched.
        let cfg_removed = WorkspaceConfig {
            version: 1,
            workspace: WorkspaceTable {
                name: Some("Suite Renamed".to_string()),
                glossaries_dir: None,
                members: vec![PathBuf::from("app")],
            },
        };
        std::fs::write(&ws_toml, cfg_removed.to_toml_string().unwrap()).unwrap();
        let added_after_remove = model.reload_workspace(workspace_ix).unwrap();
        assert!(added_after_remove.is_empty());
        assert_eq!(
            model.workspace_member_project_indices(workspace_ix).len(),
            1
        );
        assert!(web_dir.join("polyglot.toml").is_file());
        assert!(web_dir.join("locales/en/web.mf2").is_file());

        let _ = std::fs::remove_dir_all(&base);
    }
}

mod workspace_model_tests {
    use polyglot_gui::workspace_model::{
        CompileStatus, OpenPathResult, TreeNodeKind, WorkspaceModel, compile_and_write_async,
        create_empty_project, create_sample_project_with_format, output_group_name,
    };
    use polyglot_lib::{SourceFormat, TargetConfig, TargetFormat, scaffold_empty_project};
    use std::path::PathBuf;

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_else(|e| panic!("system clock before UNIX_EPOCH: {e}"))
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("polyglot-gui-{name}-{nanos}"));
            std::fs::create_dir_all(&dir)
                .unwrap_or_else(|e| panic!("failed to create temp test dir: {e}"));
            Self(dir)
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    #[allow(clippy::cognitive_complexity)]
    fn creates_loads_edits_and_compiles_multiple_projects() {
        let tmp1 = TempTestDir::new("proj1");
        let tmp2 = TempTestDir::new("proj2");
        let cfg1 = create_sample_project_with_format(&tmp1.0, SourceFormat::IcuV2).unwrap();
        let cfg2 = create_sample_project_with_format(&tmp2.0, SourceFormat::IcuV2).unwrap();

        let mut model = WorkspaceModel::new();
        let ix1 = model.open_project(&cfg1).unwrap();
        let ix2 = model.open_project(&cfg2).unwrap();
        assert_eq!(ix1, 0);
        assert_eq!(ix2, 1);
        assert_eq!(model.active_project_ix, Some(1));
        assert_eq!(model.projects.len(), 2);

        // Switch back to project 1 (MF2 default): configured projects open on Project Summary
        model.select_project(0);
        assert_eq!(model.active_project_ix, Some(0));
        assert!(model.is_viewing_project_summary());

        let default_file = model.active_project().unwrap().default_open_file();
        assert!(default_file.starts_with(&tmp1.0));
        assert_eq!(
            default_file.extension().and_then(|e| e.to_str()),
            Some("mf2")
        );

        let rt = tokio::runtime::Runtime::new().unwrap();
        let (cfg, report) = rt
            .block_on(compile_and_write_async(cfg1.clone(), true))
            .unwrap();
        assert!(
            report
                .targets
                .iter()
                .any(|t| t.format == polyglot_lib::TargetFormat::FlutterArb)
        );
        assert!(
            report
                .targets
                .iter()
                .any(|t| t.format == polyglot_lib::TargetFormat::Fluent)
        );
        assert!(tmp1.0.join("build/arb/app_en.arb").exists());
        assert!(tmp1.0.join("build/fluent/en.ftl").exists());
        model.apply_compile_result(0, cfg, report);
        assert!(matches!(model.status(), CompileStatus::Warnings(_)));
        let summary = model
            .active_status_summary()
            .expect("in-memory status summary cache populated on compile");
        assert!(summary.total_messages >= 2);
        assert_eq!(summary.total_missing_keys, 0);
        assert_eq!(model.status_cache.len(), 1);

        // Verify Targets heading and grouped target assets in the left tree
        let tree = model.build_tree_descriptors();
        let proj_node = &tree[0];
        let output_root = proj_node
            .children
            .iter()
            .find(|c| c.label == "Targets")
            .expect("Targets section missing from project tree");
        let group_labels: Vec<&str> = output_root
            .children
            .iter()
            .map(|g| g.label.as_str())
            .collect();
        assert!(group_labels.contains(&"Apple"));
        assert!(group_labels.contains(&"Android"));
        assert!(group_labels.contains(&"Flutter"));
        assert!(group_labels.contains(&"Fluent"));

        // Open an Apple output asset and verify read-only output document state
        let apple_group = output_root
            .children
            .iter()
            .find(|g| g.label == "Apple")
            .unwrap();
        let first_apple_id = &apple_group.children[0].id;
        match model.node_lookup.get(first_apple_id) {
            Some(TreeNodeKind::OutputFile {
                project_ix: 0,
                target_ix,
                file_ix,
            }) => {
                let (t_ix, f_ix) = (*target_ix, *file_ix);
                model
                    .active_project_mut()
                    .unwrap()
                    .set_active_output(t_ix, f_ix);
                assert!(model.is_viewing_output());
                assert!(model.active_file().is_none());
                let (target, file) = model.active_output_file().unwrap();
                assert_eq!(output_group_name(target.format), "Apple");
                assert!(file.content.contains("sourceLanguage"));
            }
            other => panic!("expected OutputFile node, got {other:?}"),
        }

        // Close project 0 and verify active project updates cleanly to remaining project
        model.close_project(0);
        assert_eq!(model.projects.len(), 1);
        assert_eq!(model.active_project_ix, Some(0));
        assert!(model.status_cache.is_empty());
        assert!(model.is_viewing_project_summary());
        assert!(
            model
                .active_project()
                .unwrap()
                .default_open_file()
                .starts_with(&tmp2.0)
        );
    }

    #[test]
    fn creates_empty_project_and_configures_via_draft() {
        let tmp = TempTestDir::new("empty-new");
        let cfg_path = create_empty_project(&tmp.0).unwrap();

        let mut model = WorkspaceModel::new();
        let ix = model.open_project(&tmp.0).unwrap();
        let proj = &model.projects[ix];
        let expected_locale = polyglot_lib::detect_host_locale();
        assert!(proj.is_configured);
        assert_eq!(proj.status, CompileStatus::Dirty);
        assert_eq!(proj.draft.project.source_format, Some(SourceFormat::IcuV2));
        assert_eq!(
            proj.draft.project.source_locale.as_deref(),
            Some(expected_locale)
        );
        assert_eq!(
            proj.draft.project.locales,
            vec![expected_locale.to_string()]
        );
        assert!(proj.draft.targets.is_empty());
        assert_eq!(model.active_file(), Some(&cfg_path));

        // Configure metadata & targets through the draft (simulating the GUI config editor)
        let mut draft = proj.draft.clone();
        draft.project.name = "Fresh App".into();
        draft.project.source_format = Some(SourceFormat::IcuV2);
        draft.project.source_locale = Some("fr".into());
        draft.project.locales = vec!["fr".into(), "de".into()];
        draft.targets.push(TargetConfig {
            id: "flutter".into(),
            format: TargetFormat::FlutterArb,
            output: PathBuf::from("build/arb"),
            include_comments: true,
            plural_style: Default::default(),
        });
        assert!(draft.is_complete());

        let toml_text = draft.to_toml_string().unwrap();
        model.save_file(&cfg_path, &toml_text).unwrap();
        model.reload_project(ix).unwrap();

        let proj = &model.projects[ix];
        assert!(proj.is_configured);
        assert_eq!(proj.config.project.name, "Fresh App");
        assert_eq!(proj.config.project.source_format, SourceFormat::IcuV2);
        assert_eq!(proj.config.project.source_locale, "fr");
        assert_eq!(proj.config.targets.len(), 1);

        // Compile the freshly configured project (even before any .mf2 files exist)
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (cfg, report) = rt
            .block_on(compile_and_write_async(cfg_path, true))
            .unwrap();
        model.apply_compile_result(ix, cfg, report);
        assert_eq!(model.projects[ix].status, CompileStatus::UpToDate);

        // Even with zero targets configured, OutputRoot is still present so users can add targets from the tree.
        model.projects[ix].report = None;
        let tree = model.build_tree_descriptors();
        assert!(
            tree[0].children.iter().any(|node| matches!(
                model.node_lookup.get(&node.id),
                Some(TreeNodeKind::OutputRoot { project_ix: 0 })
            )),
            "Output root should appear for configured projects even before targets exist"
        );
    }

    #[test]
    fn creates_renames_and_deletes_locale_files_with_format_extension() {
        // Test MF2 (.mf2) projects
        let (format, expected_ext) = (SourceFormat::IcuV2, "mf2");
        {
            let tmp = TempTestDir::new(&format!("file-ops-{expected_ext}"));
            let cfg_path = create_sample_project_with_format(&tmp.0, format).unwrap();
            let mut model = WorkspaceModel::new();
            let ix = model.open_project(&cfg_path).unwrap();
            assert_eq!(model.project_source_extension(ix), Some(expected_ext));

            // Creating without extension appends the project's format extension
            let created = model.create_locale_file(ix, "en", "errors").unwrap();
            assert_eq!(
                created.file_name().and_then(|n| n.to_str()),
                Some(format!("errors.{expected_ext}").as_str())
            );
            assert!(created.is_file());

            // Duplicate creation fails cleanly
            assert!(model.create_locale_file(ix, "en", "errors").is_err());

            // Path traversal and empty names are rejected
            assert!(model.create_locale_file(ix, "en", "").is_err());
            assert!(model.create_locale_file(ix, "en", "../escape").is_err());
            assert!(model.create_locale_file(ix, "en", "sub/dir").is_err());

            // Select created file, then rename it (even if user supplies wrong extension)
            model
                .projects
                .get_mut(ix)
                .unwrap()
                .set_active_source(created.clone(), Some("en".into()));
            let wrong_ext = if expected_ext == "mf2" { "ftl" } else { "mf2" };
            let renamed = model
                .rename_locale_file(ix, "en", &created, &format!("alerts.{wrong_ext}"))
                .unwrap();
            assert_eq!(
                renamed.file_name().and_then(|n| n.to_str()),
                Some(format!("alerts.{expected_ext}").as_str())
            );
            assert!(!created.exists());
            assert!(renamed.is_file());
            assert_eq!(model.active_file(), Some(&renamed));

            // Deleting the active file removes it and switches to a fallback file
            let fallback = model.delete_locale_file(ix, &renamed).unwrap();
            assert!(!renamed.exists());
            assert!(fallback.is_some());
            assert_ne!(model.active_file(), Some(&renamed));
        }
    }

    #[test]
    fn removes_output_target_and_deletes_generated_files() {
        let tmp = TempTestDir::new("remove-target");
        let cfg_path = create_sample_project_with_format(&tmp.0, SourceFormat::IcuV2).unwrap();
        let mut model = WorkspaceModel::new();
        let ix = model.open_project(&cfg_path).unwrap();

        let rt = tokio::runtime::Runtime::new().unwrap();
        let (cfg, report) = rt
            .block_on(compile_and_write_async(cfg_path.clone(), true))
            .unwrap();
        model.apply_compile_result(ix, cfg, report);

        // Verify gettext output exists on disk before removal, along with sibling android output.
        let po_en = tmp.0.join("build/po/en.po");
        let po_es = tmp.0.join("build/po/es.po");
        let android_en = tmp.0.join("build/android/res/values/strings.xml");
        assert!(po_en.is_file());
        assert!(po_es.is_file());
        assert!(android_en.is_file());

        let (saved_cfg, _toml, _removed_active) = model
            .remove_output_targets(ix, &["gettext".to_string()])
            .unwrap();
        assert_eq!(saved_cfg, cfg_path);
        assert!(!po_en.exists());
        assert!(!po_es.exists());
        assert!(!tmp.0.join("build/po").exists());
        // Sibling target files remain untouched.
        assert!(android_en.is_file());

        model.reload_project(ix).unwrap();
        assert!(
            !model.projects[ix]
                .draft
                .targets
                .iter()
                .any(|t| t.id == "gettext")
        );
    }

    #[test]
    fn opens_workspace_groups_tree_under_workspace_root_and_closes_cleanly() {
        let tmp = TempTestDir::new("workspace-tree");
        let ws_root = tmp.0.join("mono");
        let app_dir = ws_root.join("app");
        let web_dir = ws_root.join("web");
        let standalone_dir = tmp.0.join("standalone");
        scaffold_empty_project(&app_dir, Some("App")).unwrap();
        scaffold_empty_project(&web_dir, Some("Web")).unwrap();
        scaffold_empty_project(&standalone_dir, Some("Standalone")).unwrap();

        std::fs::write(
            ws_root.join("polyglot.toml"),
            r#"
version = 1

[workspace]
name = "Polyglot Mono"
members = ["app", "web"]
"#,
        )
        .unwrap();

        let mut model = WorkspaceModel::new();
        let res = model.open_path(&ws_root).unwrap();
        let OpenPathResult::Workspace {
            workspace_ix,
            project_indices,
        } = res
        else {
            panic!("expected OpenPathResult::Workspace");
        };
        assert_eq!(workspace_ix, 0);
        assert_eq!(project_indices, vec![0, 1]);
        assert_eq!(model.projects.len(), 2);
        assert_eq!(model.workspaces.len(), 1);
        assert_eq!(model.active_project_ix, Some(0));

        // Also open a standalone project alongside the workspace.
        let standalone_res = model.open_path(&standalone_dir).unwrap();
        assert_eq!(standalone_res, OpenPathResult::Project(2));

        let tree = model.build_tree_descriptors();
        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].label, "Polyglot Mono");
        assert_eq!(
            model.node_lookup.get(&tree[0].id),
            Some(&TreeNodeKind::WorkspaceRoot { workspace_ix: 0 })
        );
        assert_eq!(tree[0].children.len(), 2);
        assert_eq!(tree[0].children[0].label, "App");
        assert_eq!(tree[0].children[1].label, "Web");
        assert_eq!(tree[1].label, "Standalone");
        assert_eq!(
            model.node_lookup.get(&tree[1].id),
            Some(&TreeNodeKind::ProjectRoot { project_ix: 2 })
        );

        // Closing the workspace closes its member projects but keeps standalone projects open.
        model.close_workspace(0);
        assert!(model.workspaces.is_empty());
        assert_eq!(model.projects.len(), 1);
        assert_eq!(model.projects[0].config.project.name, "Standalone");
        assert_eq!(model.active_project_ix, Some(0));
    }

    #[test]
    fn deletes_target_locale_and_files_while_protecting_source_locale() {
        let dir = TempTestDir::new("locale_del");
        let cfg_path = dir.0.join("polyglot.toml");
        std::fs::write(
            &cfg_path,
            r#"[project]
name = "LocaleDel"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "es"]
source_dir = "locales"
"#,
        )
        .unwrap();
        let en_dir = dir.0.join("locales/en");
        let es_dir = dir.0.join("locales/es");
        std::fs::create_dir_all(&en_dir).unwrap();
        std::fs::create_dir_all(&es_dir).unwrap();
        std::fs::write(en_dir.join("app.mf2"), "hello = Hello\n").unwrap();
        std::fs::write(es_dir.join("app.mf2"), "hello = Hola\n").unwrap();

        let mut model = WorkspaceModel::new();
        model.open_path(&cfg_path).unwrap();

        // Source locale must be protected.
        assert!(model.delete_target_locale(0, "en").is_err());
        assert!(en_dir.exists());

        // Deleting target locale removes its directory on disk and removes it from polyglot.toml.
        model.delete_target_locale(0, "es").unwrap();
        assert!(!es_dir.exists());
        assert_eq!(model.projects[0].config.project.locales, vec!["en"]);
        let saved_toml = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(!saved_toml.contains("\"es\""));
    }

    #[test]
    fn opens_and_recovers_workspace_and_project_with_toml_parse_errors() {
        let dir = TempTestDir::new("bad_toml");
        let ws_root = dir.0.join("ws");
        let app_dir = ws_root.join("app");
        std::fs::create_dir_all(app_dir.join("locales/en")).unwrap();
        std::fs::write(app_dir.join("locales/en/app.mf2"), "hello = Hello\n").unwrap();

        // Broken project polyglot.toml opens in config_error warn state.
        let app_toml = app_dir.join("polyglot.toml");
        std::fs::write(
            &app_toml,
            "[project]\nname = \"Broken App\"\nlocales = [\"en\" \"fr\"]\n",
        )
        .unwrap();

        let mut model = WorkspaceModel::new();
        let OpenPathResult::Project(proj_ix) = model.open_path(&app_dir).unwrap() else {
            panic!("expected project open result");
        };
        assert_eq!(model.projects[proj_ix].config.project.name, "Broken App");
        assert!(model.projects[proj_ix].config_error.is_some());
        assert_eq!(
            model.projects[proj_ix].active_file.as_deref(),
            Some(app_toml.as_path())
        );
        // Broken project hides all child nodes in the tree view.
        let broken_proj_tree = model.build_tree_descriptors();
        assert_eq!(broken_proj_tree.len(), 1);
        assert!(broken_proj_tree[0].children.is_empty());

        // Fix project TOML and reload -> config_error clears.
        std::fs::write(
            &app_toml,
            "[project]\nname = \"Fixed App\"\nsource_format = \"icu_v2\"\nsource_dir = \"locales\"\nsource_locale = \"en\"\nlocales = [\"en\"]\n",
        )
        .unwrap();
        model.reload_project(proj_ix).unwrap();
        assert!(model.projects[proj_ix].config_error.is_none());
        assert!(model.projects[proj_ix].is_configured);

        // Broken workspace polyglot.toml opens in config_error warn state and stays in tree.
        let ws_toml = ws_root.join("polyglot.toml");
        std::fs::write(
            &ws_toml,
            "version = 1\n\n[workspace]\nname = \"Broken Suite\"\nmembers = [\n  \"app\"\n  \"web\"\n]\n",
        )
        .unwrap();

        let OpenPathResult::Workspace {
            workspace_ix,
            project_indices,
        } = model.open_path(&ws_root).unwrap()
        else {
            panic!("expected workspace open result");
        };
        assert!(project_indices.is_empty());
        assert_eq!(model.workspaces[workspace_ix].name, "Broken Suite");
        assert!(model.workspaces[workspace_ix].config_error.is_some());
        let tree = model.build_tree_descriptors();
        // Broken workspace shows no children and does not hoist member project `app` to top level.
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].label, "Broken Suite");
        assert!(tree[0].children.is_empty());

        // Fix workspace TOML and reload -> config_error clears and member is attached.
        std::fs::write(
            &ws_toml,
            "version = 1\n\n[workspace]\nname = \"Fixed Suite\"\nmembers = [\"app\"]\n",
        )
        .unwrap();
        model.reload_workspace(workspace_ix).unwrap();
        assert!(model.workspaces[workspace_ix].config_error.is_none());
        assert_eq!(model.workspaces[workspace_ix].name, "Fixed Suite");
        assert_eq!(
            model.workspace_member_project_indices(workspace_ix).len(),
            1
        );
        let recovered_tree = model.build_tree_descriptors();
        assert_eq!(recovered_tree.len(), 1);
        assert_eq!(recovered_tree[0].label, "Fixed Suite");
        assert_eq!(recovered_tree[0].children.len(), 1);
    }
}

mod studio_view_tests {
    use notify::Event;
    use polyglot_gui::i18n::{keys, source_format_label, t, target_format_label};
    use polyglot_gui::studio_view::{
        build_workspace_info_snapshot, db_watch_target_set, format_build_notification_summary,
        format_compile_duration, forward_db_watched_event,
    };
    use polyglot_gui::workspace_model::{OpenPathResult, WorkspaceModel};
    use polyglot_lib::TargetFormat;
    use std::time::Duration;
    use tokio::sync::mpsc;

    #[test]
    fn all_tree_context_menu_labels_resolve_non_empty() {
        let all_keys = [
            keys::TREE_CTX_OPEN_OVERVIEW,
            keys::TREE_CTX_OPEN_CONFIG,
            keys::TREE_CTX_PROJECT_INFO,
            keys::TREE_CTX_BUILD_PROJECT,
            keys::TREE_CTX_NEW_FILE,
            keys::TREE_CTX_ADD_LANGUAGE,
            keys::TREE_CTX_ADD_TARGET,
            keys::TREE_CTX_RENAME,
            keys::TREE_CTX_DELETE,
            keys::TREE_CTX_DELETE_LOCALE,
            keys::TREE_CTX_CLOSE_PROJECT,
            keys::TREE_CTX_OPEN_WORKSPACE_OVERVIEW,
            keys::TREE_CTX_WORKSPACE_INFO,
            keys::TREE_CTX_CLOSE_WORKSPACE,
            keys::TREE_CTX_REMOVE_TARGET,
        ];
        for key in all_keys {
            let resolved = t(key);
            assert!(
                !resolved.trim().is_empty() && resolved != key,
                "context menu key {key} should resolve to localized text, got {resolved:?}"
            );
        }
    }

    #[test]
    fn build_notification_summary_formats_counts_and_duration() {
        assert_eq!(format_compile_duration(Duration::from_millis(42)), "42 ms");
        assert_eq!(
            format_compile_duration(Duration::from_millis(1_250)),
            "1.25 s"
        );
        assert_eq!(
            format_build_notification_summary(1, 0, 0, Duration::from_millis(18)),
            "1 project · 0 errors · 0 warnings · 18 ms"
        );
        assert_eq!(
            format_build_notification_summary(3, 1, 2, Duration::from_millis(1_450)),
            "3 projects · 1 error · 2 warnings · 1.45 s"
        );
    }

    #[test]
    fn project_and_workspace_info_snapshots_capture_metadata_and_paths() {
        let base = std::env::temp_dir().join(format!(
            "polyglot-info-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ws_root = base.join("ws");
        let app_dir = ws_root.join("app");
        let web_dir = ws_root.join("web");
        std::fs::create_dir_all(app_dir.join("locales/en")).unwrap();
        std::fs::create_dir_all(app_dir.join("locales/fr")).unwrap();
        std::fs::create_dir_all(web_dir.join("locales/en")).unwrap();
        std::fs::write(app_dir.join("locales/en/app.mf2"), "hello = Hello\n").unwrap();
        std::fs::write(app_dir.join("locales/fr/app.mf2"), "hello = Bonjour\n").unwrap();
        std::fs::write(web_dir.join("locales/en/web.ftl"), "hello = Hello\n").unwrap();

        std::fs::write(
            app_dir.join("polyglot.toml"),
            r#"[project]
name = "Mobile App"
source_format = "icu_v2"
source_dir = "locales"
source_locale = "en"
locales = ["en", "fr", "de"]

[[targets]]
id = "apple"
format = "apple_xcstrings"
output = "dist/apple"

[[targets]]
id = "android"
format = "android_xml"
output = "dist/android"
"#,
        )
        .unwrap();

        std::fs::write(
            web_dir.join("polyglot.toml"),
            r#"[project]
name = "Web Portal"
source_format = "icu_v2"
source_dir = "locales"
source_locale = "en"
locales = ["en"]

[[targets]]
id = "i18next"
format = "i18next"
output = "dist/i18next"
"#,
        )
        .unwrap();

        std::fs::write(
            ws_root.join("polyglot.toml"),
            r#"[workspace]
name = "Acme Suite"
members = ["app", "web"]
"#,
        )
        .unwrap();

        let mut model = WorkspaceModel::default();
        let opened = model.open_path(&ws_root.join("polyglot.toml")).unwrap();
        let OpenPathResult::Workspace { workspace_ix, .. } = opened else {
            panic!("expected workspace open result");
        };

        let ws_info = build_workspace_info_snapshot(&model, workspace_ix).unwrap();
        assert_eq!(ws_info.name, "Acme Suite");
        assert_eq!(ws_info.projects.len(), 2);
        assert!(ws_info.path.ends_with("ws"));

        let app_info = &ws_info.projects[0];
        assert_eq!(app_info.name, "Mobile App");
        assert_eq!(
            app_info.source_format,
            source_format_label(polyglot_lib::SourceFormat::IcuV2)
        );
        assert_eq!(app_info.source_language, "English (en)");
        assert_eq!(
            app_info.target_languages,
            vec!["French (fr)".to_string(), "German (de)".to_string()]
        );
        assert_eq!(
            app_info.output_formats,
            vec![
                target_format_label(TargetFormat::AppleXcstrings),
                target_format_label(TargetFormat::AndroidXml),
            ]
        );
        assert!(app_info.path.ends_with("app"));

        let web_info = &ws_info.projects[1];
        assert_eq!(web_info.name, "Web Portal");
        assert_eq!(
            web_info.source_format,
            source_format_label(polyglot_lib::SourceFormat::IcuV2)
        );
        assert_eq!(web_info.source_language, "English (en)");
        assert!(web_info.target_languages.is_empty());
        assert_eq!(
            web_info.output_formats,
            vec![target_format_label(TargetFormat::I18next)]
        );
        assert!(web_info.path.ends_with("web"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn db_watcher_filters_db_and_dir_events_only() {
        let base =
            std::env::temp_dir().join(format!("polyglot-db-watch-filter-{}", std::process::id()));
        let db_dir = base.join("app.polyglot.debug");
        let db_path = db_dir.join("polyglot.db");
        let _ = std::fs::create_dir_all(&db_dir);
        let _ = std::fs::write(&db_path, b"");

        let targets = db_watch_target_set(&db_path);
        let (tx, mut rx) = mpsc::unbounded_channel::<()>();

        // Unrelated sibling directory in Application Support should be ignored.
        let unrelated = Event::new(notify::EventKind::Remove(notify::event::RemoveKind::File))
            .add_path(base.join("other-app").join("state.db"));
        forward_db_watched_event(Ok(unrelated), &targets, &tx);
        assert!(rx.try_recv().is_err());

        // WAL/SHM sidecar events should be ignored.
        let wal = Event::new(notify::EventKind::Remove(notify::event::RemoveKind::File))
            .add_path(db_dir.join("polyglot.db-wal"));
        forward_db_watched_event(Ok(wal), &targets, &tx);
        assert!(rx.try_recv().is_err());

        // Access events on the DB file itself should be ignored.
        let access = Event::new(notify::EventKind::Access(notify::event::AccessKind::Read))
            .add_path(db_path.clone());
        forward_db_watched_event(Ok(access), &targets, &tx);
        assert!(rx.try_recv().is_err());

        // Removal of the DB file itself should be forwarded.
        let remove_db = Event::new(notify::EventKind::Remove(notify::event::RemoveKind::File))
            .add_path(db_path.clone());
        forward_db_watched_event(Ok(remove_db), &targets, &tx);
        assert!(rx.try_recv().is_ok());

        // Removal of the database directory should also be forwarded.
        let remove_dir = Event::new(notify::EventKind::Remove(notify::event::RemoveKind::Folder))
            .add_path(db_dir.clone());
        forward_db_watched_event(Ok(remove_dir), &targets, &tx);
        assert!(rx.try_recv().is_ok());

        let _ = std::fs::remove_dir_all(&base);
    }
}

mod diagnostics_groups_tests {
    use polyglot_gui::diagnostics_groups::{
        DiagnosticListRow, build_diagnostic_rows, diagnostic_group_key, format_locales_preview,
        grouped_diagnostic_counts,
    };
    use polyglot_lib::{CompilerDiagnostic, TargetFormat, WarningCode};
    use std::collections::HashSet;

    #[test]
    fn groups_missing_keys_comments_and_feature_warnings_across_locales_and_sorts_errors_first() {
        let w_missing_fr = CompilerDiagnostic::warning(
            WarningCode::MissingLocaleMessage,
            "message 'cart.coupon' exists in source locale 'en' but is missing in 'fr'",
        )
        .with_locale("fr")
        .with_message_id("cart.coupon");
        let w_missing_de = CompilerDiagnostic::warning(
            WarningCode::MissingLocaleMessage,
            "message 'cart.coupon' exists in source locale 'en' but is missing in 'de'",
        )
        .with_locale("de")
        .with_message_id("cart.coupon");

        let w_comment_en = CompilerDiagnostic::warning(
            WarningCode::UnsupportedComment,
            "5 translator comments are omitted in next-intl JSON",
        )
        .with_target("next_intl", TargetFormat::NextIntl)
        .with_locale("en");
        let w_comment_fr = CompilerDiagnostic::warning(
            WarningCode::UnsupportedComment,
            "3 translator comments are omitted in next-intl JSON",
        )
        .with_target("next_intl", TargetFormat::NextIntl)
        .with_locale("fr");

        let w_single = CompilerDiagnostic::warning(
            WarningCode::LossyFunctionCall,
            "custom function ':foo' fell back to placeholder",
        )
        .with_target("android", TargetFormat::AndroidXml)
        .with_locale("en")
        .with_message_id("price");

        let err = CompilerDiagnostic::error(WarningCode::SyntaxError, "unexpected token")
            .with_locale("en")
            .with_message_id("broken");

        let diags = vec![
            w_missing_fr.clone(),
            w_missing_de.clone(),
            w_comment_en.clone(),
            w_comment_fr.clone(),
            w_single.clone(),
            err.clone(),
        ];

        // 1 error group, 3 warning groups (missing key group, comment group, single lossy call).
        assert_eq!(grouped_diagnostic_counts(&diags), (1, 3));

        // Collapsed rows: compile banner + error first + 3 warning rows.
        let expanded = HashSet::new();
        let rows = build_diagnostic_rows(&diags, Some("compile failed"), &expanded);
        assert_eq!(rows.len(), 5);
        assert!(matches!(rows[0], DiagnosticListRow::CompileError(_)));
        assert!(matches!(
            &rows[1],
            DiagnosticListRow::Single { diag, .. } if diag.code == WarningCode::SyntaxError
        ));
        assert!(matches!(
            &rows[2],
            DiagnosticListRow::GroupHeader {
                count: 2,
                expanded: false,
                locales,
                ..
            } if locales == &vec!["fr".to_string(), "de".to_string()]
        ));
        assert!(matches!(
            &rows[3],
            DiagnosticListRow::GroupHeader {
                count: 2,
                expanded: false,
                ..
            }
        ));
        assert!(matches!(rows[4], DiagnosticListRow::Single { .. }));
    }

    #[test]
    fn expanding_diagnostic_group_inserts_children_and_formats_locale_previews() {
        let w_missing_fr = CompilerDiagnostic::warning(
            WarningCode::MissingLocaleMessage,
            "message 'cart.coupon' exists in source locale 'en' but is missing in 'fr'",
        )
        .with_locale("fr")
        .with_message_id("cart.coupon");
        let w_missing_de = CompilerDiagnostic::warning(
            WarningCode::MissingLocaleMessage,
            "message 'cart.coupon' exists in source locale 'en' but is missing in 'de'",
        )
        .with_locale("de")
        .with_message_id("cart.coupon");
        let diags = vec![w_missing_fr.clone(), w_missing_de];

        let mut expanded = HashSet::new();
        expanded.insert(diagnostic_group_key(&w_missing_fr));
        let rows_expanded = build_diagnostic_rows(&diags, None, &expanded);
        assert_eq!(rows_expanded.len(), 3);
        assert!(matches!(
            rows_expanded[0],
            DiagnosticListRow::GroupHeader {
                expanded: true,
                count: 2,
                ..
            }
        ));
        assert!(matches!(
            &rows_expanded[1],
            DiagnosticListRow::GroupChild {
                child_ix: 0,
                is_last_child: false,
                diag,
                ..
            } if diag.locale.as_deref() == Some("fr")
        ));
        assert!(matches!(
            &rows_expanded[2],
            DiagnosticListRow::GroupChild {
                child_ix: 1,
                is_last_child: true,
                diag,
                ..
            } if diag.locale.as_deref() == Some("de")
        ));

        assert_eq!(
            format_locales_preview(&["de".into(), "es".into(), "fr".into()], 3),
            "de, es, fr"
        );
        assert_eq!(
            format_locales_preview(
                &[
                    "de".into(),
                    "es".into(),
                    "fr".into(),
                    "ja".into(),
                    "ko".into()
                ],
                3
            ),
            "de, es, fr +2"
        );
    }

    #[test]
    fn workspace_model_apply_scoped_compile_result_merges_units_independently() {
        use polyglot_gui::workspace_model::WorkspaceModel;
        use polyglot_lib::{
            CompileScope, ProtectedTermMatcher, TargetFormat, compile_project_for_scope,
        };
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("polyglot-scoped-ws-{nanos}"));
        std::fs::create_dir_all(root.join("locales/en")).expect("mkdir en");
        std::fs::create_dir_all(root.join("locales/fr")).expect("mkdir fr");
        let cfg_path = root.join("polyglot.toml");
        std::fs::write(
            &cfg_path,
            r#"[project]
name = "scoped-ws"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "web"
format = "i18next"
output = "build/json"

[[targets]]
id = "docs"
format = "documents"
output = "build/docs"
"#,
        )
        .expect("write polyglot.toml");
        std::fs::write(root.join("locales/en/app.mf2"), "hello = Hello\n").expect("en mf2");
        std::fs::write(root.join("locales/fr/app.mf2"), "hello = Bonjour\n").expect("fr mf2");
        std::fs::write(root.join("locales/en/readme.md"), "# Hello\n").expect("en md");
        std::fs::write(root.join("locales/fr/readme.md"), "# Bonjour\n").expect("fr md");

        let mut model = WorkspaceModel::default();
        let ix = model.open_project(&cfg_path).expect("open project");
        let matcher = ProtectedTermMatcher::default();

        // Initial full compile populates both i18next and documents targets.
        let (_root, cfg_all, report_all) =
            compile_project_for_scope(&root, None, CompileScope::All, &matcher)
                .expect("compile all");
        model.apply_scoped_compile_result(ix, CompileScope::All, cfg_all, report_all);
        let proj = &model.projects[ix];
        assert_eq!(proj.report.as_ref().expect("report").targets.len(), 2);
        assert_eq!(
            proj.status_summary.as_ref().map(|s| s.total_messages),
            Some(1)
        );
        assert_eq!(
            proj.status_summary
                .as_ref()
                .map(|s| s.documents.total_source_documents),
            Some(1)
        );

        // Documents-only compile preserves the existing i18next target and message summary.
        std::fs::write(root.join("locales/en/guide.md"), "# Guide\n").expect("en guide.md");
        let (_root, cfg_doc, report_doc) =
            compile_project_for_scope(&root, None, CompileScope::Documents, &matcher)
                .expect("compile documents");
        model.apply_scoped_compile_result(ix, CompileScope::Documents, cfg_doc, report_doc);
        let proj = &model.projects[ix];
        let doc_targets = &proj.report.as_ref().expect("report").targets;
        assert!(
            doc_targets
                .iter()
                .any(|t| t.format == TargetFormat::I18next)
        );
        assert!(
            doc_targets
                .iter()
                .any(|t| t.format == TargetFormat::Documents)
        );
        assert_eq!(
            proj.status_summary.as_ref().map(|s| s.total_messages),
            Some(1)
        );
        assert_eq!(
            proj.status_summary
                .as_ref()
                .map(|s| s.documents.total_source_documents),
            Some(2)
        );

        // Messages-only compile preserves the existing documents target and document summary.
        std::fs::write(
            root.join("locales/en/app.mf2"),
            "hello = Hello\nbye = Goodbye\n",
        )
        .expect("update en mf2");
        let (_root, cfg_msg, report_msg) =
            compile_project_for_scope(&root, None, CompileScope::Messages, &matcher)
                .expect("compile messages");
        model.apply_scoped_compile_result(ix, CompileScope::Messages, cfg_msg, report_msg);
        let proj = &model.projects[ix];
        let msg_targets = &proj.report.as_ref().expect("report").targets;
        assert!(
            msg_targets
                .iter()
                .any(|t| t.format == TargetFormat::I18next)
        );
        assert!(
            msg_targets
                .iter()
                .any(|t| t.format == TargetFormat::Documents)
        );
        assert_eq!(
            proj.status_summary.as_ref().map(|s| s.total_messages),
            Some(2)
        );
        assert_eq!(
            proj.status_summary
                .as_ref()
                .map(|s| s.documents.total_source_documents),
            Some(2)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn document_summary_rows_filters_and_workspace_aggregation() {
        use polyglot_gui::project_summary::{
            DocumentSummaryFilter, SummaryRow, WorkspaceProjectSlice, aggregate_workspace_slices,
            build_document_entries_from_summary, build_document_summary_rows,
            compute_document_summary_stats,
        };
        use polyglot_gui::workspace_model::CompileStatus;
        use polyglot_lib::{
            DocumentItemState, DocumentItemStatus, LocaleDocumentStatusSummary, PlainTextFormat,
            ProjectDocumentsStatusSummary, ProjectStatusSummary, SourceFormat, TranslationOrigin,
        };
        use std::path::PathBuf;

        let docs_summary = ProjectDocumentsStatusSummary {
            source_locale: "en".to_string(),
            total_source_documents: 4,
            locales: vec![
                LocaleDocumentStatusSummary {
                    locale: "en".to_string(),
                    is_source: true,
                    total_source_documents: 4,
                    translated_count: 4,
                    untranslated_count: 0,
                    stale_count: 0,
                    missing_count: 0,
                    extra_count: 0,
                    items: vec![
                        DocumentItemStatus {
                            rel_path: "prompts/system.md".to_string(),
                            format: PlainTextFormat::Markdown,
                            state: DocumentItemState::Translated,
                            updated_at: None,
                            origin: None,
                        },
                        DocumentItemStatus {
                            rel_path: "prompts/stale.md".to_string(),
                            format: PlainTextFormat::Markdown,
                            state: DocumentItemState::Translated,
                            updated_at: None,
                            origin: None,
                        },
                        DocumentItemStatus {
                            rel_path: "notes.txt".to_string(),
                            format: PlainTextFormat::PlainText,
                            state: DocumentItemState::Translated,
                            updated_at: None,
                            origin: None,
                        },
                        DocumentItemStatus {
                            rel_path: "missing.md".to_string(),
                            format: PlainTextFormat::Markdown,
                            state: DocumentItemState::Translated,
                            updated_at: None,
                            origin: None,
                        },
                    ],
                },
                LocaleDocumentStatusSummary {
                    locale: "fr".to_string(),
                    is_source: false,
                    total_source_documents: 4,
                    translated_count: 1,
                    untranslated_count: 1,
                    stale_count: 1,
                    missing_count: 1,
                    extra_count: 1,
                    items: vec![
                        DocumentItemStatus {
                            rel_path: "prompts/system.md".to_string(),
                            format: PlainTextFormat::Markdown,
                            state: DocumentItemState::Translated,
                            updated_at: Some(1_700_000_000_000),
                            origin: Some(TranslationOrigin::Ai),
                        },
                        DocumentItemStatus {
                            rel_path: "prompts/stale.md".to_string(),
                            format: PlainTextFormat::Markdown,
                            state: DocumentItemState::Stale,
                            updated_at: Some(1_699_000_000_000),
                            origin: Some(TranslationOrigin::Human),
                        },
                        DocumentItemStatus {
                            rel_path: "notes.txt".to_string(),
                            format: PlainTextFormat::PlainText,
                            state: DocumentItemState::Untranslated,
                            updated_at: None,
                            origin: None,
                        },
                        DocumentItemStatus {
                            rel_path: "missing.md".to_string(),
                            format: PlainTextFormat::Markdown,
                            state: DocumentItemState::Missing,
                            updated_at: None,
                            origin: None,
                        },
                        DocumentItemStatus {
                            rel_path: "orphan.rst".to_string(),
                            format: PlainTextFormat::RestructuredText,
                            state: DocumentItemState::Extra,
                            updated_at: None,
                            origin: None,
                        },
                    ],
                },
            ],
        };

        let entries = build_document_entries_from_summary(None, &docs_summary);
        assert_eq!(entries.len(), 5);
        let stats = compute_document_summary_stats(&docs_summary, &entries, None);
        assert!(stats.has_documents);
        assert_eq!(stats.total_source_documents, 4);
        assert_eq!(stats.total_translated, 1);
        assert_eq!(stats.total_stale, 1);
        assert_eq!(stats.total_untranslated, 1);
        assert_eq!(stats.total_missing, 1);
        assert_eq!(stats.total_extra, 1);
        assert_eq!(stats.overall_completion_pct, Some(25));
        assert_eq!(stats.issues_count, 4);

        let fr_filter = vec!["fr".to_string()];
        let count_doc_items = |filter: DocumentSummaryFilter, query: &str| {
            build_document_summary_rows(&docs_summary, &entries, &[], filter, &fr_filter, query)
                .rows
                .iter()
                .filter(|r| matches!(r, SummaryRow::DocumentItem { .. }))
                .count()
        };
        assert_eq!(count_doc_items(DocumentSummaryFilter::All, ""), 5);
        assert_eq!(count_doc_items(DocumentSummaryFilter::Issues, ""), 4);
        assert_eq!(count_doc_items(DocumentSummaryFilter::Missing, ""), 1);
        assert_eq!(count_doc_items(DocumentSummaryFilter::Untranslated, ""), 1);
        assert_eq!(count_doc_items(DocumentSummaryFilter::Stale, ""), 1);
        assert_eq!(count_doc_items(DocumentSummaryFilter::Extra, ""), 1);
        assert_eq!(count_doc_items(DocumentSummaryFilter::Translated, ""), 1);
        assert_eq!(count_doc_items(DocumentSummaryFilter::All, "prompts/"), 2);
        assert_eq!(
            count_doc_items(DocumentSummaryFilter::All, "nonexistent"),
            0
        );

        // Workspace aggregation merges documents across member projects.
        let proj_with_docs = ProjectStatusSummary {
            source_locale: "en".to_string(),
            target_locales: vec!["fr".to_string()],
            total_messages: 0,
            total_translated: 0,
            total_protected: 0,
            total_missing_keys: 0,
            total_untranslated: 0,
            total_stale: 0,
            total_duplicate_keys: 0,
            total_extra_keys: 0,
            locales: Vec::new(),
            items: Vec::new(),
            extra_items: Vec::new(),
            duplicates: Vec::new(),
            documents: docs_summary,
        };
        let proj_without_docs = ProjectStatusSummary {
            source_locale: "en".to_string(),
            target_locales: vec!["fr".to_string()],
            total_messages: 0,
            total_translated: 0,
            total_protected: 0,
            total_missing_keys: 0,
            total_untranslated: 0,
            total_stale: 0,
            total_duplicate_keys: 0,
            total_extra_keys: 0,
            locales: Vec::new(),
            items: Vec::new(),
            extra_items: Vec::new(),
            duplicates: Vec::new(),
            documents: ProjectDocumentsStatusSummary::default(),
        };
        let slices = vec![
            WorkspaceProjectSlice {
                project_ix: 0,
                project_name: "GUI".to_string(),
                project_root: PathBuf::from("/ws/gui"),
                source_format: SourceFormat::IcuV2,
                source_locale: "en".to_string(),
                target_count: 1,
                compile_status: CompileStatus::UpToDate,
                summary: Some(proj_with_docs),
            },
            WorkspaceProjectSlice {
                project_ix: 1,
                project_name: "CLI".to_string(),
                project_root: PathBuf::from("/ws/cli"),
                source_format: SourceFormat::IcuV2,
                source_locale: "en".to_string(),
                target_count: 1,
                compile_status: CompileStatus::UpToDate,
                summary: Some(proj_without_docs),
            },
        ];
        let (ws_summary, ws_agg) = aggregate_workspace_slices(&slices);
        let ws_summary = ws_summary.expect("ws summary");
        let ws_agg = ws_agg.expect("ws agg");
        assert_eq!(ws_summary.documents.total_source_documents, 4);
        assert_eq!(ws_agg.overall_documents_completion_pct, Some(25));
        assert_eq!(ws_agg.doc_entries.len(), 5);

        let ws_rows = build_document_summary_rows(
            &ws_summary.documents,
            &ws_agg.doc_entries,
            &ws_agg.groups,
            DocumentSummaryFilter::All,
            &[],
            "",
        );
        assert!(ws_rows.rows.iter().any(|r| matches!(
            r,
            SummaryRow::DocumentProjectGroupHeading { group_ix: 0, .. }
        )));
    }
}
