use super::*;

pub(super) fn recompute_statuses_with_protected(
    db_path: Option<&Path>,
    targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)> {
    let store = match db_path {
        Some(path) => TranslationStore::open_at(path).ok(),
        None => TranslationStore::open_default().ok(),
    };
    let mut out = Vec::with_capacity(targets.len());
    for (key, root_dir, config) in targets {
        let protected = store
            .as_ref()
            .and_then(|s| s.protected_term_matcher_for_project(&root_dir).ok())
            .unwrap_or_default();
        if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
            let status = polyglot_lib::compute_project_status_with_protected(&catalog, &protected);
            out.push((key, status));
        }
    }
    out
}

impl PolyglotStudio {
    pub(super) fn add_message_to_protected_glossary(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        source_preview: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let proj = project_ix
            .and_then(|ix| self.model.projects.get(ix))
            .or_else(|| self.model.active_project());
        let Some(proj) = proj else {
            return;
        };
        let term = if !source_preview.trim().is_empty() {
            source_preview.trim()
        } else {
            key.trim()
        };
        if term.is_empty() {
            return;
        }
        let Ok(mut store) = TranslationStore::open_default() else {
            return;
        };
        let Ok(project_record) = store.sync_project_config(&proj.root_dir, &proj.config) else {
            return;
        };
        let glossaries = store
            .list_glossaries_for_project(project_record.id)
            .unwrap_or_default();
        let existing = glossaries
            .iter()
            .find(|g| g.kind == GlossaryKind::Protected && !g.is_global)
            .or_else(|| {
                glossaries
                    .iter()
                    .find(|g| g.kind == GlossaryKind::Protected)
            })
            .cloned();
        let glossary = match existing {
            Some(g) => g,
            None => match store.create_glossary(
                &t(keys::GLOSSARY_KIND_PROTECTED),
                GlossaryKind::Protected,
                &proj.config.project.source_locale,
                None,
                false,
                Some(project_record.id),
            ) {
                Ok(g) => g,
                Err(err) => {
                    warn!(error = %err, "failed to create Protected Terms glossary");
                    return;
                }
            },
        };
        let upsert = GlossaryTermUpsert {
            term: term.to_string(),
            case_sensitive: true,
            exact_match: true,
            notes: Some(format!("Source message: {key}")),
            ..GlossaryTermUpsert::default()
        };
        if let Err(err) = store.upsert_glossary_terms(&glossary.id, &[upsert], None) {
            warn!(error = %err, term, "failed to add term to Protected Terms glossary");
            return;
        }
        self.refresh_tree(cx);
        self.refresh_statuses_for_glossary_change(window, cx);
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_GLOSSARY_TERM_ADDED,
                &[
                    ("term", term.into()),
                    ("glossary", glossary.name.as_str().into()),
                ],
            )),
            cx,
        );
        cx.notify();
    }

    pub(super) fn add_messages_to_protected_glossary(
        &mut self,
        items: Vec<(Option<usize>, String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        let Ok(mut store) = TranslationStore::open_default() else {
            return;
        };

        let mut by_project: std::collections::BTreeMap<usize, Vec<(String, String)>> =
            std::collections::BTreeMap::new();
        for (proj_ix, key, preview) in items {
            let Some(target_ix) = proj_ix.or(self.model.active_project_ix) else {
                continue;
            };
            let term = if !preview.trim().is_empty() {
                preview.trim().to_string()
            } else {
                key.trim().to_string()
            };
            if !term.is_empty() {
                by_project.entry(target_ix).or_default().push((key, term));
            }
        }

        let mut total_added = 0usize;
        let mut last_glossary_name = t(keys::GLOSSARY_KIND_PROTECTED);
        for (target_ix, entries) in by_project {
            let Some(proj) = self.model.projects.get(target_ix) else {
                continue;
            };
            let Ok(project_record) = store.sync_project_config(&proj.root_dir, &proj.config) else {
                continue;
            };
            let glossaries = store
                .list_glossaries_for_project(project_record.id)
                .unwrap_or_default();
            let existing = glossaries
                .iter()
                .find(|g| g.kind == GlossaryKind::Protected && !g.is_global)
                .or_else(|| {
                    glossaries
                        .iter()
                        .find(|g| g.kind == GlossaryKind::Protected)
                })
                .cloned();
            let glossary = match existing {
                Some(g) => g,
                None => match store.create_glossary(
                    &t(keys::GLOSSARY_KIND_PROTECTED),
                    GlossaryKind::Protected,
                    &proj.config.project.source_locale,
                    None,
                    false,
                    Some(project_record.id),
                ) {
                    Ok(g) => g,
                    Err(err) => {
                        warn!(error = %err, "failed to create Protected Terms glossary");
                        continue;
                    }
                },
            };

            let mut seen = HashSet::new();
            let mut upserts = Vec::new();
            for (key, term) in entries {
                if seen.insert(term.clone()) {
                    upserts.push(GlossaryTermUpsert {
                        term,
                        case_sensitive: true,
                        exact_match: true,
                        notes: Some(format!("Source message: {key}")),
                        ..GlossaryTermUpsert::default()
                    });
                }
            }
            if upserts.is_empty() {
                continue;
            }
            if let Err(err) = store.upsert_glossary_terms(&glossary.id, &upserts, None) {
                warn!(error = %err, "failed to add batch terms to Protected Terms glossary");
                continue;
            }
            total_added += upserts.len();
            last_glossary_name = glossary.name;
        }

        if total_added == 0 {
            return;
        }
        self.refresh_tree(cx);
        self.refresh_statuses_for_glossary_change(window, cx);
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_GLOSSARY_TERMS_ADDED,
                &[
                    ("count", (total_added as i64).into()),
                    ("glossary", last_glossary_name.as_str().into()),
                ],
            )),
            cx,
        );
        cx.notify();
    }

    pub(super) fn workspace_root_for_project(&self, project_ix: usize) -> Option<PathBuf> {
        let proj = self.model.projects.get(project_ix)?;
        let canon_proj = canonical_config_key(&proj.root_dir);
        self.model
            .workspaces
            .iter()
            .find(|ws| canon_proj.starts_with(canonical_config_key(&ws.root_dir)))
            .map(|ws| ws.root_dir.clone())
    }

    pub(super) fn first_project_ix_in_workspace(&self, workspace_ix: usize) -> Option<usize> {
        let ws = self.model.workspaces.get(workspace_ix)?;
        let canon_ws = canonical_config_key(&ws.root_dir);
        self.model
            .projects
            .iter()
            .position(|p| canonical_config_key(&p.root_dir).starts_with(&canon_ws))
    }

    pub(super) fn glossary_scope_locales(
        &self,
        project_ix: Option<usize>,
        ws_root: Option<&Path>,
    ) -> GlossaryScopeLocales {
        let project = project_ix
            .and_then(|ix| self.model.projects.get(ix))
            .map(|p| p.config.project.locales.clone())
            .unwrap_or_default();

        let workspace = if let Some(ws) = ws_root {
            let canon_ws = canonical_config_key(ws);
            self.model
                .projects
                .iter()
                .filter(|p| canonical_config_key(&p.root_dir).starts_with(&canon_ws))
                .flat_map(|p| p.config.project.locales.iter().cloned())
                .collect()
        } else {
            Vec::new()
        };

        let global = self
            .model
            .projects
            .iter()
            .flat_map(|p| p.config.project.locales.iter().cloned())
            .collect();

        GlossaryScopeLocales {
            project,
            workspace,
            global,
        }
    }

    pub(super) fn load_glossary_into_view(
        &self,
        project_ix: usize,
        glossary_id: &str,
        cx: &mut Context<Self>,
    ) {
        let root = self
            .model
            .projects
            .get(project_ix)
            .map(|p| p.root_dir.clone());
        let ws_root = self.workspace_root_for_project(project_ix);
        let scope_locales = self.glossary_scope_locales(Some(project_ix), ws_root.as_deref());
        if root.is_some() || ws_root.is_some() {
            self.glossary_view.update(cx, |view, cx| {
                view.load_glossary(root, ws_root, scope_locales, glossary_id, cx);
            });
        }
    }

    pub(super) fn open_glossary_document(
        &mut self,
        project_ix: usize,
        glossary_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.ensure_editor_visible(cx);
        self.model.clear_workspace_summary();
        let ws_root = self.workspace_root_for_project(project_ix);
        let scope_locales = self.glossary_scope_locales(Some(project_ix), ws_root.as_deref());
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            proj.active_doc = Some(ActiveDocument::Glossary {
                glossary_id: glossary_id.to_string(),
            });
            let root = proj.root_dir.clone();
            self.glossary_view.update(cx, |view, cx| {
                view.load_glossary(Some(root), ws_root, scope_locales, glossary_id, cx);
            });
        }
        self.sync_tree_selection_to_active_doc(cx);
        cx.notify();
    }

    /// Opens the glossary editor populated with an in-memory glossary fixture for the active
    /// project without touching the user's default SQLite store.
    pub fn open_glossary_fixture(
        &mut self,
        glossary: polyglot_lib::GlossaryRecord,
        terms: Vec<polyglot_lib::GlossaryTermRecord>,
        cx: &mut Context<Self>,
    ) {
        self.model.clear_workspace_summary();
        let Some(project_ix) = self.model.active_project_ix else {
            return;
        };
        let ws_root = self.workspace_root_for_project(project_ix);
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            proj.active_doc = Some(ActiveDocument::Glossary {
                glossary_id: glossary.id.clone(),
            });
            let root = proj.root_dir.clone();
            self.glossary_view.update(cx, |view, cx| {
                view.load_fixture(Some(root), ws_root, glossary, terms, cx);
            });
        }
        self.sync_tree_selection_to_active_doc(cx);
        cx.notify();
    }

    pub(super) fn open_workspace_glossary_document(
        &mut self,
        workspace_ix: usize,
        glossary_id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(proj_ix) = self.first_project_ix_in_workspace(workspace_ix) {
            self.model.select_project(proj_ix);
            self.open_glossary_document(proj_ix, glossary_id, cx);
        } else if let Some(ws_root) = self
            .model
            .workspaces
            .get(workspace_ix)
            .map(|ws| ws.root_dir.clone())
        {
            self.ensure_editor_visible(cx);
            self.model.clear_workspace_summary();
            let scope_locales = self.glossary_scope_locales(None, Some(&ws_root));
            self.glossary_view.update(cx, |view, cx| {
                view.load_glossary(None, Some(ws_root), scope_locales, glossary_id, cx);
            });
            cx.notify();
        }
    }

    pub(super) fn open_glossary_wizard(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_glossary_wizard_with_scope(project_ix, GlossaryScope::Project, window, cx);
    }

    pub(super) fn open_glossary_wizard_with_scope(
        &mut self,
        project_ix: usize,
        default_scope: GlossaryScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        let root = proj.root_dir.clone();
        let ws_root = self.workspace_root_for_project(project_ix);
        let src_locale = proj.config.project.source_locale.clone();
        self.glossary_wizard_open = true;
        self.glossary_wizard.update(cx, |wiz, cx| {
            wiz.open_for_project(root, ws_root, default_scope, src_locale, window, cx);
        });
        cx.notify();
    }

    pub(super) fn on_glossary_wizard_event(
        &mut self,
        _wizard: &Entity<GlossaryWizardModal>,
        event: &GlossaryWizardEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GlossaryWizardEvent::Closed => {
                self.glossary_wizard_open = false;
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            GlossaryWizardEvent::Created {
                project_root,
                glossary_id,
            } => {
                self.glossary_wizard_open = false;
                self.refresh_tree(cx);
                if let Some(ix) = self
                    .model
                    .projects
                    .iter()
                    .position(|p| &p.root_dir == project_root)
                {
                    self.open_glossary_document(ix, glossary_id, cx);
                }
                cx.notify();
            }
        }
    }

    pub(super) fn on_glossary_view_event(
        &mut self,
        _view: &Entity<GlossaryView>,
        event: &GlossaryViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GlossaryViewEvent::GlossariesChanged => {
                self.refresh_tree(cx);
                self.refresh_statuses_for_glossary_change(window, cx);
                self.invalidate_history_cache();
                self.schedule_history_refresh(HistoryRefreshReason::DataChanged, cx);
                cx.notify();
            }
            GlossaryViewEvent::RequestNewGlossary => {
                if let Some(ix) = self.model.active_project_ix {
                    self.open_glossary_wizard(ix, window, cx);
                }
            }
        }
    }

    pub(super) fn refresh_statuses_for_glossary_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_persist_disabled() || self.database_missing {
            return;
        }
        let targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)> = self
            .model
            .projects
            .iter()
            .filter(|p| p.is_configured && !p.is_missing)
            .map(|p| {
                (
                    canonical_config_key(&p.config_path),
                    p.root_dir.clone(),
                    p.config.clone(),
                )
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        let db_path = self.db_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let updated = cx
                .background_spawn(async move {
                    recompute_statuses_with_protected(db_path.as_deref(), targets)
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.apply_refreshed_statuses(updated, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn apply_refreshed_statuses(
        &mut self,
        updated: Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (key, status) in updated {
            self.model.status_cache.insert(key.clone(), status.clone());
            if let Some(ix) = self.project_index_by_key(&key)
                && let Some(proj) = self.model.projects.get_mut(ix)
            {
                proj.status_summary = Some(status);
            }
        }
        if let Some(ws_ix) = self.model.active_workspace_summary_ix {
            self.sync_workspace_summary_view(ws_ix, false, window, cx);
        } else {
            self.sync_project_summary_view(false, window, cx);
        }
        cx.notify();
    }

    pub(super) fn prompt_import_glossary(&mut self, cx: &mut Context<Self>) {
        let Some(proj) = self.model.active_project() else {
            return;
        };
        let root = proj.root_dir.clone();
        let src_locale = proj.config.project.source_locale.clone();
        let proj_ix = self.model.active_project_ix.unwrap_or(0);
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(file) = paths.into_iter().next() else {
                return;
            };
            let imported = cx
                .background_executor()
                .spawn(async move {
                    let mut store = TranslationStore::open_default().ok()?;
                    let pid = store
                        .get_project_by_root(&root)
                        .ok()
                        .flatten()
                        .map(|p| p.id);
                    store
                        .import_glossary_file(&file, pid, &src_locale, None, None, false)
                        .ok()
                })
                .await;
            if let Some((glossary, _)) = imported {
                let _ = this.update(cx, |this, cx| {
                    this.refresh_tree(cx);
                    this.open_glossary_document(proj_ix, &glossary.id, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn prompt_export_glossary_by_id(
        &mut self,
        glossary_id: String,
        cx: &mut Context<Self>,
    ) {
        let name = TranslationStore::open_default()
            .ok()
            .and_then(|store| store.get_glossary(&glossary_id).ok().flatten())
            .map(|g| g.name)
            .unwrap_or_else(|| "glossary".to_string());
        self.prompt_export_glossary(glossary_id, name, cx);
    }

    pub(super) fn confirm_delete_glossary(
        &mut self,
        glossary_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = TranslationStore::open_default()
            .ok()
            .and_then(|store| store.get_glossary(&glossary_id).ok().flatten())
            .map(|g| g.name)
            .unwrap_or_else(|| "Glossary".to_string());
        let body = tf(
            keys::DIALOG_DELETE_GLOSSARY_BODY,
            &[("name", name.as_str().into())],
        );
        let studio_entity = cx.entity().clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let studio_delete = studio_entity.clone();
            let id_delete = glossary_id.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_GLOSSARY_TITLE))
                .w(px(440.))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(body.clone()),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(with_tooltip(
                            "delete-glossary-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-glossary-cancel-btn")
                                .accessibility_id("dialog.delete-glossary.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-glossary-confirm-tip",
                            t(keys::GLOSSARY_DELETE_BTN),
                            Button::new("delete-glossary-confirm-btn")
                                .accessibility_id("dialog.delete-glossary.confirm")
                                .accessibility_label(t(keys::GLOSSARY_DELETE_BTN))
                                .small()
                                .danger()
                                .label(t(keys::GLOSSARY_DELETE_BTN))
                                .on_click(move |_, window, cx| {
                                    studio_delete.update(cx, |this, cx| {
                                        this.delete_glossary_by_id(&id_delete, window, cx);
                                    });
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }

    pub(super) fn delete_glossary_by_id(
        &mut self,
        glossary_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(store) = TranslationStore::open_default() {
            let _ = store.delete_glossary(glossary_id);
        }
        for proj in &mut self.model.projects {
            if matches!(
                proj.active_doc.as_ref(),
                Some(ActiveDocument::Glossary { glossary_id: id }) if id == glossary_id
            ) {
                proj.active_doc = Some(ActiveDocument::ProjectSummary);
            }
        }
        self.glossary_view.update(cx, |view, cx| {
            view.clear_if_matching(glossary_id, cx);
        });
        self.refresh_tree(cx);
        self.refresh_statuses_for_glossary_change(window, cx);
        cx.notify();
    }

    pub(super) fn prompt_export_glossary(
        &mut self,
        glossary_id: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let default_dir = self
            .model
            .active_project()
            .map(|p| p.root_dir.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        let safe_name: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let suggested = format!("{safe_name}.tbx");
        let receiver = cx.prompt_for_new_path(&default_dir, Some(&suggested));
        cx.spawn(async move |_this, cx| {
            let Ok(Ok(Some(dest))) = receiver.await else {
                return;
            };
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let fmt = GlossaryExchangeFormat::from_path(&dest)
                        .unwrap_or(GlossaryExchangeFormat::Tbx);
                    let store = TranslationStore::open_default().ok()?;
                    let content = store.export_glossary(&glossary_id, fmt).ok()?;
                    std::fs::write(&dest, content).ok()
                })
                .await;
        })
        .detach();
    }

    pub(super) fn open_new_glossary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ws_ix) = self.model.active_workspace_summary_ix {
            if let Some(proj_ix) = self.first_project_ix_in_workspace(ws_ix) {
                self.open_glossary_wizard_with_scope(proj_ix, GlossaryScope::Workspace, window, cx);
            }
        } else if let Some(proj_ix) = self.model.active_project_ix {
            self.open_glossary_wizard(proj_ix, window, cx);
        }
    }

    pub(super) fn has_active_protected_glossary(&self, root: &Path) -> bool {
        if self.database_missing || (self.is_persist_disabled() && self.db_path.is_none()) {
            return false;
        }
        self.open_translation_store()
            .ok()
            .and_then(|store| store.protected_term_matcher_for_project(root).ok())
            .is_some_and(|matcher| !matcher.is_empty())
    }
}
