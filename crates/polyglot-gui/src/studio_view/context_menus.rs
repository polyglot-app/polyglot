use super::*;

pub(super) fn build_project_tab_context_menu(
    view: Entity<PolyglotStudio>,
    ix: usize,
    has_other_tabs: bool,
    menu: PopupMenu,
) -> PopupMenu {
    let v_close = view.clone();
    let v_close_others = view.clone();
    let v_close_all = view;
    menu.item(
        PopupMenuItem::new(t(keys::TAB_CONTEXT_CLOSE)).on_click(move |_, window, cx| {
            v_close.update(cx, |s, cx| s.close_project_tab(ix, window, cx));
        }),
    )
    .item(
        PopupMenuItem::new(t(keys::TAB_CONTEXT_CLOSE_OTHERS))
            .disabled(!has_other_tabs)
            .on_click(move |_, window, cx| {
                v_close_others.update(cx, |s, cx| s.close_other_project_tabs(ix, window, cx));
            }),
    )
    .item(
        PopupMenuItem::new(t(keys::TAB_CONTEXT_CLOSE_ALL)).on_click(move |_, window, cx| {
            v_close_all.update(cx, |s, cx| s.close_all_project_tabs(window, cx));
        }),
    )
}

pub(super) fn build_tree_context_menu(
    view: Entity<PolyglotStudio>,
    item_id: &str,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let kind = {
        let studio = view.read(cx);
        studio.node_meta.get(item_id).cloned()
    };
    let Some(kind) = kind else {
        return menu;
    };

    match kind {
        TreeNodeKind::WorkspaceRoot { workspace_ix } => {
            build_workspace_context_menu(view, workspace_ix, menu, window, cx)
        }
        TreeNodeKind::GlossariesRoot { project_ix } => {
            let v_new = view.clone();
            let v_imp = view.clone();
            menu.item(PopupMenuItem::new(t(keys::GLOSSARY_NEW_BTN)).on_click(
                move |_, window, cx| {
                    v_new.update(cx, |s, cx| s.open_glossary_wizard(project_ix, window, cx));
                },
            ))
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_IMPORT_BTN)).on_click(move |_, _, cx| {
                    v_imp.update(cx, |s, cx| s.prompt_import_glossary(cx));
                }),
            )
        }
        TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix } => {
            let v_new = view.clone();
            let v_imp = view.clone();
            menu.item(PopupMenuItem::new(t(keys::GLOSSARY_NEW_BTN)).on_click(
                move |_, window, cx| {
                    v_new.update(cx, |s, cx| {
                        if let Some(proj_ix) = s.first_project_ix_in_workspace(workspace_ix) {
                            s.open_glossary_wizard_with_scope(
                                proj_ix,
                                GlossaryScope::Workspace,
                                window,
                                cx,
                            );
                        }
                    });
                },
            ))
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_IMPORT_BTN)).on_click(move |_, _, cx| {
                    v_imp.update(cx, |s, cx| s.prompt_import_glossary(cx));
                }),
            )
        }
        TreeNodeKind::WorkspaceGlossaryItem {
            workspace_ix,
            glossary_id,
        } => {
            let v_open = view.clone();
            let v_imp = view.clone();
            let v_exp = view.clone();
            let v_del = view.clone();
            let id_open = glossary_id.clone();
            let id_exp = glossary_id.clone();
            let id_del = glossary_id;
            menu.item(
                PopupMenuItem::new("Open Glossary").on_click(move |_, _, cx| {
                    v_open.update(cx, |s, cx| {
                        s.open_workspace_glossary_document(workspace_ix, &id_open, cx)
                    });
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_IMPORT_BTN)).on_click(move |_, _, cx| {
                    v_imp.update(cx, |s, cx| s.prompt_import_glossary(cx));
                }),
            )
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_EXPORT_BTN)).on_click(move |_, _, cx| {
                    v_exp.update(cx, |s, cx| {
                        s.prompt_export_glossary_by_id(id_exp.clone(), cx)
                    });
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_DELETE_BTN))
                    .icon(IconName::Trash)
                    .danger()
                    .on_click(move |_, window, cx| {
                        v_del.update(cx, |s, cx| {
                            s.confirm_delete_glossary(id_del.clone(), window, cx)
                        });
                    }),
            )
        }
        TreeNodeKind::GlossaryItem {
            project_ix,
            glossary_id,
        } => {
            let v_open = view.clone();
            let v_new = view.clone();
            let v_imp = view.clone();
            let v_exp = view.clone();
            let v_del = view.clone();
            let id_open = glossary_id.clone();
            let id_exp = glossary_id.clone();
            let id_del = glossary_id;
            menu.item(
                PopupMenuItem::new("Open Glossary").on_click(move |_, _, cx| {
                    v_open.update(cx, |s, cx| {
                        s.open_glossary_document(project_ix, &id_open, cx)
                    });
                }),
            )
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_NEW_BTN)).on_click(move |_, window, cx| {
                    v_new.update(cx, |s, cx| s.open_glossary_wizard(project_ix, window, cx));
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_IMPORT_BTN)).on_click(move |_, _, cx| {
                    v_imp.update(cx, |s, cx| s.prompt_import_glossary(cx));
                }),
            )
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_EXPORT_BTN)).on_click(move |_, _, cx| {
                    v_exp.update(cx, |s, cx| {
                        s.prompt_export_glossary_by_id(id_exp.clone(), cx)
                    });
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_DELETE_BTN))
                    .icon(IconName::Trash)
                    .danger()
                    .on_click(move |_, window, cx| {
                        v_del.update(cx, |s, cx| {
                            s.confirm_delete_glossary(id_del.clone(), window, cx)
                        });
                    }),
            )
        }
        TreeNodeKind::ProjectRoot { project_ix } | TreeNodeKind::OutputRoot { project_ix } => {
            append_standard_project_menu_items(
                menu,
                &view,
                project_ix,
                ProjectMenuContext::Project,
                window,
                cx,
            )
        }
        TreeNodeKind::LocaleFolder { project_ix, locale } => append_standard_project_menu_items(
            menu,
            &view,
            project_ix,
            ProjectMenuContext::LocaleFolder { locale },
            window,
            cx,
        ),
        TreeNodeKind::SourceFolder {
            project_ix,
            locale,
            path,
            ..
        } => append_standard_project_menu_items(
            menu,
            &view,
            project_ix,
            ProjectMenuContext::SourceFolder { locale, path },
            window,
            cx,
        ),
        TreeNodeKind::SourceFile {
            project_ix,
            locale,
            path,
        } => append_standard_project_menu_items(
            menu,
            &view,
            project_ix,
            ProjectMenuContext::SourceFile { locale, path },
            window,
            cx,
        ),
        TreeNodeKind::OutputGroup {
            project_ix,
            group,
            target_ids,
        } => append_standard_project_menu_items(
            menu,
            &view,
            project_ix,
            ProjectMenuContext::Target {
                display_name: group,
                target_ids,
            },
            window,
            cx,
        ),
        TreeNodeKind::OutputFile {
            project_ix,
            target_ix,
            ..
        } => {
            let item_ctx = view
                .read(cx)
                .model
                .projects
                .get(project_ix)
                .and_then(|p| p.report.as_ref())
                .and_then(|r| r.targets.get(target_ix))
                .map(|t| ProjectMenuContext::Target {
                    display_name: target_format_label(t.format),
                    target_ids: vec![t.target_id.clone()],
                })
                .unwrap_or(ProjectMenuContext::Project);
            append_standard_project_menu_items(menu, &view, project_ix, item_ctx, window, cx)
        }
    }
}

pub(super) enum ProjectMenuContext {
    Project,
    LocaleFolder {
        locale: String,
    },
    SourceFolder {
        locale: String,
        path: PathBuf,
    },
    SourceFile {
        locale: String,
        path: PathBuf,
    },
    Target {
        display_name: String,
        target_ids: Vec<String>,
    },
}

pub(super) fn build_workspace_context_menu(
    view: Entity<PolyglotStudio>,
    workspace_ix: usize,
    mut menu: PopupMenu,
    _window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (ws_has_config_error, has_editable_project) = {
        let studio = view.read(cx);
        let ws_err = studio
            .model
            .workspaces
            .get(workspace_ix)
            .is_some_and(|w| w.config_error.is_some());
        let editable = !ws_err
            && studio
                .model
                .workspace_member_project_indices(workspace_ix)
                .into_iter()
                .any(|proj_ix| {
                    studio.model.projects.get(proj_ix).is_some_and(|p| {
                        p.is_configured && !studio.is_project_ai_running(&p.config_path)
                    })
                });
        (ws_err, editable)
    };

    if has_editable_project {
        let view_lang = view.clone();
        menu = menu
            .item(
                PopupMenuItem::new(t(keys::TREE_CTX_ADD_LANGUAGE))
                    .icon(IconName::Languages)
                    .on_click(move |_, window, cx| {
                        view_lang.update(cx, |studio, cx| {
                            studio.open_add_language_modal_for_workspace(workspace_ix, window, cx);
                        });
                    }),
            )
            .separator();
    }

    if !ws_has_config_error {
        let view_overview = view.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::TREE_CTX_OPEN_WORKSPACE_OVERVIEW))
                .icon(IconName::Boxes)
                .on_click(move |_, window, cx| {
                    view_overview.update(cx, |studio, cx| {
                        studio.open_workspace_overview(workspace_ix, window, cx);
                    });
                }),
        );
    }

    let view_cfg = view.clone();
    let cfg_mode = ws_has_config_error.then_some(ConfigEditorMode::Toml);
    menu = menu.item(
        PopupMenuItem::new(t(keys::TREE_CTX_OPEN_CONFIG))
            .icon(IconName::FileCog)
            .on_click(move |_, window, cx| {
                view_cfg.update(cx, |studio, cx| {
                    studio.open_workspace_config_editor(workspace_ix, cfg_mode, window, cx);
                });
            }),
    );

    let view_info = view.clone();
    let view_close = view;
    menu.item(
        PopupMenuItem::new(t(keys::TREE_CTX_WORKSPACE_INFO))
            .icon(IconName::Info)
            .on_click(move |_, window, cx| {
                view_info.update(cx, |studio, cx| {
                    studio.open_workspace_info_dialog(workspace_ix, window, cx);
                });
            }),
    )
    .separator()
    .item(
        PopupMenuItem::new(t(keys::TREE_CTX_CLOSE_WORKSPACE))
            .icon(IconName::X)
            .on_click(move |_, window, cx| {
                view_close.update(cx, |studio, cx| {
                    studio.close_workspace(workspace_ix, window, cx);
                });
            }),
    )
}

pub(super) fn append_standard_project_menu_items(
    mut menu: PopupMenu,
    view: &Entity<PolyglotStudio>,
    project_ix: usize,
    item_ctx: ProjectMenuContext,
    _window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (is_configured, locked, source_locale) = {
        let studio = view.read(cx);
        match studio.model.projects.get(project_ix) {
            Some(proj) => (
                proj.is_configured && !proj.is_missing && proj.config_error.is_none(),
                proj.is_missing
                    || proj.config_error.is_some()
                    || studio.is_project_ai_running(&proj.config_path),
                (!proj.config.project.source_locale.is_empty())
                    .then(|| proj.config.project.source_locale.clone()),
            ),
            None => (false, false, None),
        }
    };
    let (explicit_locale, parent_dir) = match &item_ctx {
        ProjectMenuContext::Project | ProjectMenuContext::Target { .. } => (None, None),
        ProjectMenuContext::LocaleFolder { locale } => (Some(locale.clone()), None),
        ProjectMenuContext::SourceFolder { locale, path } => {
            (Some(locale.clone()), Some(path.clone()))
        }
        ProjectMenuContext::SourceFile { locale, path } => {
            (Some(locale.clone()), path.parent().map(Path::to_path_buf))
        }
    };
    let target_locale = explicit_locale.or_else(|| source_locale.clone());

    // 1. Item actions: New File, New Folder, plus context-specific actions.
    let new_file_disabled = !is_configured || locked || target_locale.is_none();
    let view_new_file = view.clone();
    let new_file_locale = target_locale.clone();
    let new_file_parent = parent_dir.clone();
    menu = menu.item(
        PopupMenuItem::new(t(keys::TREE_CTX_NEW_FILE))
            .icon(IconName::FilePlus)
            .disabled(new_file_disabled)
            .on_click(move |_, window, cx| {
                if let Some(locale) = new_file_locale.clone() {
                    let parent = new_file_parent.clone();
                    view_new_file.update(cx, |studio, cx| {
                        studio.open_new_file_dialog(project_ix, locale, parent, window, cx);
                    });
                }
            }),
    );

    let view_new_folder = view.clone();
    let new_folder_locale = target_locale;
    let new_folder_parent = parent_dir;
    menu = menu.item(
        PopupMenuItem::new(t(keys::TREE_CTX_NEW_FOLDER))
            .icon(IconName::FolderPlus)
            .disabled(new_file_disabled)
            .on_click(move |_, window, cx| {
                if let Some(locale) = new_folder_locale.clone() {
                    let parent = new_folder_parent.clone();
                    view_new_folder.update(cx, |studio, cx| {
                        studio.open_new_folder_dialog(project_ix, locale, parent, window, cx);
                    });
                }
            }),
    );

    match item_ctx {
        ProjectMenuContext::Project => {}
        ProjectMenuContext::Target {
            display_name,
            target_ids,
        } => {
            let view_remove = view.clone();
            let disabled = locked || target_ids.is_empty();
            menu = menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_REMOVE_TARGET))
                    .icon(IconName::Trash)
                    .danger()
                    .disabled(disabled)
                    .on_click(move |_, window, cx| {
                        let display_name = display_name.clone();
                        let target_ids = target_ids.clone();
                        view_remove.update(cx, |studio, cx| {
                            studio.open_remove_target_dialog(
                                project_ix,
                                display_name,
                                target_ids,
                                window,
                                cx,
                            );
                        });
                    }),
            );
        }
        ProjectMenuContext::LocaleFolder { locale } => {
            let is_source_locale = source_locale
                .as_deref()
                .is_some_and(|src| src.eq_ignore_ascii_case(&locale));
            if !is_source_locale {
                let view_delete = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(t(keys::TREE_CTX_DELETE_LOCALE))
                        .icon(IconName::Trash)
                        .danger()
                        .disabled(locked)
                        .on_click(move |_, window, cx| {
                            let locale = locale.clone();
                            view_delete.update(cx, |studio, cx| {
                                studio.open_delete_locale_dialog(project_ix, locale, window, cx);
                            });
                        }),
                );
            }
        }
        ProjectMenuContext::SourceFolder { locale, path } => {
            let view_rename = view.clone();
            let view_delete = view.clone();
            let locale_rename = locale.clone();
            let path_rename = path.clone();
            menu = menu
                .item(
                    PopupMenuItem::new(t(keys::TREE_CTX_RENAME_FOLDER))
                        .icon(IconName::Pencil)
                        .disabled(locked)
                        .on_click(move |_, window, cx| {
                            let locale = locale_rename.clone();
                            let path = path_rename.clone();
                            view_rename.update(cx, |studio, cx| {
                                studio.open_rename_folder_dialog(
                                    project_ix, locale, path, window, cx,
                                );
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(t(keys::TREE_CTX_DELETE_FOLDER))
                        .icon(IconName::Trash)
                        .danger()
                        .disabled(locked)
                        .on_click(move |_, window, cx| {
                            let path = path.clone();
                            view_delete.update(cx, |studio, cx| {
                                studio.open_delete_folder_dialog(project_ix, path, window, cx);
                            });
                        }),
                );
        }
        ProjectMenuContext::SourceFile { locale, path } => {
            let view_rename = view.clone();
            let view_delete = view.clone();
            let locale_rename = locale.clone();
            let path_rename = path.clone();
            menu = menu
                .item(
                    PopupMenuItem::new(t(keys::TREE_CTX_RENAME))
                        .icon(IconName::Pencil)
                        .disabled(locked)
                        .on_click(move |_, window, cx| {
                            let locale = locale_rename.clone();
                            let path = path_rename.clone();
                            view_rename.update(cx, |studio, cx| {
                                studio
                                    .open_rename_file_dialog(project_ix, locale, path, window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(t(keys::TREE_CTX_DELETE))
                        .icon(IconName::Trash)
                        .danger()
                        .disabled(locked)
                        .on_click(move |_, window, cx| {
                            let locale = locale.clone();
                            let path = path.clone();
                            view_delete.update(cx, |studio, cx| {
                                studio
                                    .open_delete_file_dialog(project_ix, locale, path, window, cx);
                            });
                        }),
                );
        }
    }

    menu = menu.separator();

    // 2. Project structure actions: Add Language, Add Target
    if is_configured && !locked {
        let view_lang = view.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::TREE_CTX_ADD_LANGUAGE))
                .icon(IconName::Languages)
                .on_click(move |_, window, cx| {
                    view_lang.update(cx, |studio, cx| {
                        studio.open_project_action_modal_for_project(
                            ProjectActionKind::AddLanguage,
                            project_ix,
                            window,
                            cx,
                        );
                    });
                }),
        );
    }

    if !locked {
        let view_target = view.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::TREE_CTX_ADD_TARGET))
                .icon(IconName::Target)
                .on_click(move |_, window, cx| {
                    view_target.update(cx, |studio, cx| {
                        studio.open_project_action_modal_for_project(
                            ProjectActionKind::AddTarget,
                            project_ix,
                            window,
                            cx,
                        );
                    });
                }),
        );
    }

    menu = menu.separator();

    // 2. Navigation & build actions: Open Overview, Open Configuration, Build Project
    if is_configured {
        let view_overview = view.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::TREE_CTX_OPEN_OVERVIEW))
                .icon(IconName::Languages)
                .on_click(move |_, window, cx| {
                    view_overview.update(cx, |studio, cx| {
                        studio.open_project_overview(project_ix, window, cx);
                    });
                }),
        );
    }

    let view_config = view.clone();
    let view_info = view.clone();
    let view_build = view.clone();
    let view_close = view.clone();
    menu.item(
        PopupMenuItem::new(t(keys::TREE_CTX_OPEN_CONFIG))
            .icon(IconName::FileCog)
            .on_click(move |_, window, cx| {
                view_config.update(cx, |studio, cx| {
                    studio.open_project_config_file(project_ix, None, window, cx);
                });
            }),
    )
    .item(
        PopupMenuItem::new(t(keys::TREE_CTX_PROJECT_INFO))
            .icon(IconName::Info)
            .on_click(move |_, window, cx| {
                view_info.update(cx, |studio, cx| {
                    studio.open_project_info_dialog(project_ix, window, cx);
                });
            }),
    )
    .item(
        PopupMenuItem::new(t(keys::TREE_CTX_BUILD_PROJECT))
            .icon(IconName::RefreshCw)
            .disabled(!is_configured || locked)
            .on_click(move |_, window, cx| {
                view_build.update(cx, |studio, cx| {
                    studio.build_projects_with_notification(vec![project_ix], window, cx);
                });
            }),
    )
    .separator()
    // 3. Project lifecycle: Close Project
    .item(
        PopupMenuItem::new(t(keys::TREE_CTX_CLOSE_PROJECT))
            .icon(IconName::X)
            .on_click(move |_, window, cx| {
                view_close.update(cx, |studio, cx| {
                    studio.close_project_tab(project_ix, window, cx);
                });
            }),
    )
}

pub(super) fn project_used_locales(
    proj: &crate::workspace_model::LoadedProject,
) -> HashSet<String> {
    let mut set: HashSet<String> = proj
        .draft
        .project
        .locales
        .iter()
        .map(|l| l.to_ascii_lowercase())
        .collect();
    if let Some(src) = &proj.draft.project.source_locale {
        set.insert(src.to_ascii_lowercase());
    }
    set
}
