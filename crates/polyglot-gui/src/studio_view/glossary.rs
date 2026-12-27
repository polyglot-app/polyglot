use super::*;

pub(super) fn is_plain_loanword_candidate(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= 80
        && !trimmed.contains('\n')
        && !trimmed.contains('\r')
        && !trimmed.contains('{')
        && !trimmed.contains('}')
}

pub(super) fn compute_status_with_store(
    store: Option<&TranslationStore>,
    root_dir: &Path,
    catalog: &polyglot_lib::ProjectCatalog,
) -> polyglot_lib::ProjectStatusSummary {
    let protected = store
        .and_then(|s| s.protected_term_matcher_for_project(root_dir).ok())
        .unwrap_or_default();
    let terminology_identical = store
        .and_then(|s| s.terminology_identical_matcher_for_project(root_dir).ok())
        .unwrap_or_default();
    let approved_identical = store
        .and_then(|s| s.list_approved_identical(root_dir).ok())
        .map(polyglot_lib::ApprovedIdenticalMatcher::from_map)
        .unwrap_or_default();
    let stale_entries = store
        .and_then(|s| s.list_stale_entries(root_dir).ok())
        .map(polyglot_lib::StaleEntriesMatcher::from_set)
        .unwrap_or_default();
    polyglot_lib::compute_project_status_with_matchers(
        catalog,
        &protected,
        &terminology_identical,
        &approved_identical,
        &stale_entries,
    )
}

pub(super) fn build_preview_with_store(
    store: Option<&TranslationStore>,
    root_dir: &Path,
    catalog: &polyglot_lib::ProjectCatalog,
    key: &str,
) -> Option<polyglot_lib::MessagePreviewSnapshot> {
    let protected = store
        .and_then(|s| s.protected_term_matcher_for_project(root_dir).ok())
        .unwrap_or_default();
    let terminology_identical = store
        .and_then(|s| s.terminology_identical_matcher_for_project(root_dir).ok())
        .unwrap_or_default();
    let approved_identical = store
        .and_then(|s| s.list_approved_identical(root_dir).ok())
        .map(polyglot_lib::ApprovedIdenticalMatcher::from_map)
        .unwrap_or_default();
    let stale_entries = store
        .and_then(|s| s.list_stale_entries(root_dir).ok())
        .map(polyglot_lib::StaleEntriesMatcher::from_set)
        .unwrap_or_default();
    polyglot_lib::build_message_preview_with_matchers(
        catalog,
        key,
        &protected,
        &terminology_identical,
        &approved_identical,
        &stale_entries,
    )
}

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
        if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
            let status = compute_status_with_store(store.as_ref(), &root_dir, &catalog);
            out.push((key, status));
        }
    }
    out
}

fn sync_loanword_terminology_for_entry(
    store: &mut TranslationStore,
    root_dir: &Path,
    ws_root: Option<&Path>,
    config: &polyglot_lib::PolyglotConfig,
    locale: &str,
    term: &str,
    approved: bool,
) -> bool {
    if !is_plain_loanword_candidate(term) {
        return false;
    }
    if approved {
        match store.record_identical_loanword_in_terminology(
            root_dir,
            ws_root,
            &config.project.source_locale,
            locale,
            term,
            None,
        ) {
            Ok(_) => true,
            Err(err) => {
                warn!(
                    error = %err,
                    term = term,
                    locale = locale,
                    "failed to materialize loan word into terminology glossary"
                );
                false
            }
        }
    } else {
        match store
            .remove_identical_loanword_from_terminology(root_dir, ws_root, locale, term, None)
        {
            Ok(()) => true,
            Err(err) => {
                warn!(
                    error = %err,
                    term = term,
                    locale = locale,
                    "failed to remove loan word from terminology glossary"
                );
                false
            }
        }
    }
}

impl PolyglotStudio {
    fn refresh_status_and_editor_for_key(
        &mut self,
        project_ix: Option<usize>,
        store: &TranslationStore,
        cat: &polyglot_lib::ProjectCatalog,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some((root_dir, config_path)) = self
            .model
            .projects
            .get(target_ix)
            .map(|p| (p.root_dir.clone(), p.config_path.clone()))
        else {
            return;
        };
        let fresh_status = compute_status_with_store(Some(store), &root_dir, cat);
        self.model
            .status_cache
            .insert(canonical_config_key(&config_path), fresh_status.clone());
        if let Some(p) = self.model.projects.get_mut(target_ix) {
            p.status_summary = Some(fresh_status);
        }
        if self.message_editor_panel_open
            && self.message_editor_panel.read(cx).project_ix() == project_ix
            && self.message_editor_panel.read(cx).current_key() == Some(key)
            && let Some(snap) = build_preview_with_store(Some(store), &root_dir, cat, key)
        {
            self.message_editor_panel.update(cx, |panel, cx| {
                panel.refresh_snapshot_preserving_state(snap, window, cx);
            });
        }
    }

    pub(super) fn set_entry_approved_identical(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        locale: &str,
        approved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_ix) else {
            return;
        };
        let root_dir = proj.root_dir.clone();
        let config = proj.config.clone();
        let ws_root = self.workspace_root_for_project(target_ix);

        let Ok(mut store) = self.open_translation_store() else {
            return;
        };
        if let Err(err) = store.sync_project_from_disk(&root_dir, &config) {
            warn!(error = %err, "failed to sync project before updating approved_identical");
        }
        if let Err(err) =
            store.set_entry_approved_identical(&root_dir, &config, locale, key, approved, None)
        {
            warn!(error = %err, key = key, locale = locale, "failed to update approved_identical");
            return;
        }

        let catalog = polyglot_lib::load_catalog(&root_dir, &config).ok();
        let plain_source = catalog.as_ref().and_then(|cat| {
            cat.locales
                .get(&cat.source_locale)
                .and_then(|res| polyglot_lib::find_pattern_by_key(res, key))
                .and_then(polyglot_lib::status::exact_plain_text)
        });
        let glossary_changed = plain_source.as_deref().is_some_and(|term| {
            sync_loanword_terminology_for_entry(
                &mut store,
                &root_dir,
                ws_root.as_deref(),
                &config,
                locale,
                term,
                approved,
            )
        });
        if let Some(cat) = catalog.as_ref() {
            self.refresh_status_and_editor_for_key(project_ix, &store, cat, key, window, cx);
        }

        if glossary_changed {
            self.refresh_tree(cx);
        }
        self.sync_project_summary_view(false, window, cx);
        cx.notify();
    }

    #[doc(hidden)]
    pub fn set_entry_approved_identical_for_test(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        locale: &str,
        approved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_entry_approved_identical(project_ix, key, locale, approved, window, cx);
    }

    pub(super) fn mark_entry_up_to_date(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_ix) else {
            return;
        };
        let root_dir = proj.root_dir.clone();
        let config_path = proj.config_path.clone();
        let config = proj.config.clone();

        let Ok(mut store) = self.open_translation_store() else {
            return;
        };
        if let Err(err) = store.mark_entry_up_to_date(&root_dir, &config, locale, key) {
            warn!(error = %err, key = key, locale = locale, "failed to mark stale entry up to date");
            return;
        }
        if let Ok(cat) = polyglot_lib::load_catalog(&root_dir, &config) {
            let fresh_status = compute_status_with_store(Some(&store), &root_dir, &cat);
            self.model
                .status_cache
                .insert(canonical_config_key(&config_path), fresh_status.clone());
            if let Some(p) = self.model.projects.get_mut(target_ix) {
                p.status_summary = Some(fresh_status);
            }
            if self.message_editor_panel_open
                && self.message_editor_panel.read(cx).project_ix() == project_ix
                && self.message_editor_panel.read(cx).current_key() == Some(key)
                && let Some(snap) = build_preview_with_store(Some(&store), &root_dir, &cat, key)
            {
                self.message_editor_panel.update(cx, |panel, cx| {
                    panel.refresh_snapshot_preserving_state(snap, window, cx);
                });
            }
        }
        self.sync_project_summary_view(false, window, cx);
        cx.notify();
    }

    pub(super) fn mark_document_up_to_date(
        &mut self,
        project_ix: Option<usize>,
        locale: &str,
        rel_path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_ix) else {
            return;
        };
        let root_dir = proj.root_dir.clone();
        let config_path = proj.config_path.clone();
        let config = proj.config.clone();

        let Ok(mut store) = self.open_translation_store() else {
            return;
        };
        if let Err(err) = store.mark_document_up_to_date(&root_dir, &config, locale, rel_path) {
            warn!(
                error = %err,
                rel_path = rel_path,
                locale = locale,
                "failed to mark stale document up to date"
            );
            return;
        }
        if let Ok(Some(project)) = store.get_project_by_root(&root_dir)
            && let Ok(states) = store.load_document_states(project.id)
            && let Ok(cat) = polyglot_lib::load_catalog_for_scope(
                &root_dir,
                &config,
                polyglot_lib::CompileScope::Documents,
            )
        {
            let fresh_docs = polyglot_lib::compute_documents_status_with_states(&cat, &states);
            let cache_key = canonical_config_key(&config_path);
            if let Some(cached) = self.model.status_cache.get_mut(&cache_key) {
                cached.documents = fresh_docs.clone();
            }
            if let Some(p) = self.model.projects.get_mut(target_ix)
                && let Some(summary) = p.status_summary.as_mut()
            {
                summary.documents = fresh_docs;
            }
        }
        self.sync_project_summary_view(false, window, cx);
        cx.notify();
    }

    #[doc(hidden)]
    pub fn mark_entry_up_to_date_for_test(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mark_entry_up_to_date(project_ix, key, locale, window, cx);
    }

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
            if let Some((added, name)) =
                add_protected_terms_for_project(&mut store, &proj.root_dir, &proj.config, entries)
            {
                total_added += added;
                last_glossary_name = name;
            }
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

    /// Opens a glossary by ID in the center editor (for integration tests).
    #[doc(hidden)]
    pub fn open_glossary_by_id_for_test(
        &mut self,
        project_ix: usize,
        glossary_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.open_glossary_document(project_ix, glossary_id, cx);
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
        if self.term_editor_panel_open
            && self.term_editor_panel.read(cx).glossary_id() != Some(glossary_id)
        {
            self.term_editor_panel_open = false;
            self.term_editor_panel.update(cx, |p, cx| p.clear(cx));
        }
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            let key = canonical_config_key(&proj.config_path);
            proj.active_doc = Some(ActiveDocument::Glossary {
                glossary_id: glossary_id.to_string(),
            });
            let root = proj.root_dir.clone();
            self.pending_output_restore.remove(&key);
            self.glossary_view.update(cx, |view, cx| {
                view.load_glossary(Some(root), ws_root, scope_locales, glossary_id, cx);
            });
        }
        self.sync_tree_selection_to_active_doc(cx);
        self.persist_session(cx);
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
        if self.term_editor_panel_open {
            self.term_editor_panel_open = false;
            self.term_editor_panel.update(cx, |p, cx| p.clear(cx));
        }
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
        self.persist_session(cx);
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
            self.persist_session(cx);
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
        self.open_overlay(OverlayId::GlossaryWizard, window, cx);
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
                self.close_overlay(&OverlayId::GlossaryWizard, window, cx);
            }
            GlossaryWizardEvent::Created {
                project_root,
                glossary_id,
            } => {
                self.close_overlay(&OverlayId::GlossaryWizard, window, cx);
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
            GlossaryViewEvent::EditTerm {
                glossary_id,
                term_id,
            } => {
                self.open_term_editor(glossary_id, term_id, window, cx);
            }
            GlossaryViewEvent::DeleteTerms {
                glossary_id,
                glossary_name,
                terms,
            } => {
                self.open_delete_terms_dialog(
                    glossary_id.clone(),
                    glossary_name.clone(),
                    terms.clone(),
                    window,
                    cx,
                );
            }
            GlossaryViewEvent::ScopeChanged { glossary_id } => {
                self.sync_term_editor_locales_for_scope(glossary_id, window, cx);
            }
            GlossaryViewEvent::ScrollChanged => {
                self.schedule_session_save(window, cx);
            }
        }
    }

    fn sync_term_editor_locales_for_scope(
        &mut self,
        glossary_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.term_editor_panel_open
            || self.term_editor_panel.read(cx).glossary_id() != Some(glossary_id)
        {
            return;
        }
        let (glossary_opt, scope_locales) = {
            let gv = self.glossary_view.read(cx);
            (gv.glossary().cloned(), gv.scope_locales().clone())
        };
        if let Some(glossary) = glossary_opt {
            self.term_editor_panel.update(cx, |panel, cx| {
                panel.sync_locales_for_scope(glossary, &scope_locales, window, cx);
            });
        }
    }

    /// Opens the docked Term editor split panel for `term_id` in `glossary_id`, prompting to save
    /// or discard if another term currently has unsaved changes.
    pub fn open_term_editor(
        &mut self,
        glossary_id: &str,
        term_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same_term = self.term_editor_panel_open
            && self.term_editor_panel.read(cx).glossary_id() == Some(glossary_id)
            && self.term_editor_panel.read(cx).current_term_id() == Some(term_id);
        if same_term {
            let focus = self.term_editor_panel.read(cx).focus_handle(cx);
            focus.focus(window, cx);
            return;
        }
        let gid = glossary_id.to_string();
        let tid = term_id.to_string();
        self.guard_unsaved_term_editor(window, cx, move |studio, window, cx| {
            studio.open_term_editor_unchecked(&gid, &tid, window, cx);
        });
    }

    pub(super) fn open_term_editor_unchecked(
        &mut self,
        glossary_id: &str,
        term_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loaded = {
            let gv = self.glossary_view.read(cx);
            let glossary = gv.glossary().filter(|g| g.id == glossary_id).cloned();
            let terms = gv.visible_terms();
            let ix = terms.iter().position(|t| t.id == term_id);
            let term = ix.and_then(|i| terms.get(i).cloned());
            let has_prev = ix.is_some_and(|i| i > 0);
            let has_next = ix.is_some_and(|i| i + 1 < terms.len());
            let scope_locales = gv.scope_locales().clone();
            glossary
                .zip(term)
                .map(|(g, t)| (g, t, scope_locales, has_prev, has_next))
        };
        let Some((glossary, term, scope_locales, has_prev, has_next)) = loaded else {
            return;
        };

        if self.message_editor_panel_open {
            self.close_message_editor_panel_unchecked(window, cx);
        }
        self.ensure_editor_visible(cx);
        self.term_editor_panel_open = true;
        self.term_editor_panel.update(cx, |panel, cx| {
            panel.load_term(
                glossary,
                term,
                &scope_locales,
                has_prev,
                has_next,
                window,
                cx,
            );
        });
        self.glossary_view.update(cx, |gv, cx| {
            gv.set_selected_term(Some(term_id.to_string()), cx);
        });
        cx.notify();
    }

    pub(super) fn guard_unsaved_term_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_continue: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.term_editor_panel_open || !self.term_editor_panel.read(cx).has_unsaved_changes(cx)
        {
            on_continue(self, window, cx);
            return;
        }

        let term_name = self
            .term_editor_panel
            .read(cx)
            .current_term_name()
            .unwrap_or("")
            .to_string();
        let can_save = self.term_editor_panel.read(cx).can_save(cx);
        let studio_entity = cx.entity().clone();
        let on_continue = std::rc::Rc::new(std::cell::RefCell::new(Some(on_continue)));
        let body = tf(
            keys::DIALOG_UNSAVED_TERM_BODY,
            &[("term", term_name.as_str().into())],
        );

        let studio_discard = studio_entity.clone();
        let cont_discard = on_continue.clone();
        let on_discard = move |window: &mut Window, cx: &mut App| {
            window.close_dialog(cx);
            if let Some(cb) = cont_discard.borrow_mut().take() {
                studio_discard.update(cx, |studio, cx| cb(studio, window, cx));
            }
        };

        let studio_save = studio_entity;
        let cont_save = on_continue;
        let on_save = move |window: &mut Window, cx: &mut App| {
            window.close_dialog(cx);
            let Some(cb) = cont_save.borrow_mut().take() else {
                return;
            };
            studio_save.update(cx, |studio, cx| {
                if let Some((gid, orig, upsert)) =
                    studio.term_editor_panel.read(cx).build_upsert(cx)
                {
                    studio.save_term_editor_edit(&gid, &orig, upsert, false, window, cx);
                }
                cb(studio, window, cx);
            });
        };

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let on_discard = on_discard.clone();
            let on_save = on_save.clone();
            dialog
                .title(t(keys::DIALOG_UNSAVED_TERM_TITLE))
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
                            "unsaved-term-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("unsaved-term-cancel-btn")
                                .accessibility_id("dialog.unsaved-term.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "unsaved-term-discard-tip",
                            t(keys::TOOLTIP_DIALOG_UNSAVED_MESSAGE_DISCARD),
                            Button::new("unsaved-term-discard-btn")
                                .accessibility_id("dialog.unsaved-term.discard")
                                .accessibility_label(t(keys::DIALOG_UNSAVED_MESSAGE_DISCARD_BTN))
                                .danger()
                                .label(t(keys::DIALOG_UNSAVED_MESSAGE_DISCARD_BTN))
                                .on_click(move |_, window, cx| on_discard(window, cx)),
                        ))
                        .child(with_tooltip(
                            "unsaved-term-save-tip",
                            t(keys::TOOLTIP_DIALOG_UNSAVED_MESSAGE_SAVE),
                            Button::new("unsaved-term-save-btn")
                                .accessibility_id("dialog.unsaved-term.save")
                                .accessibility_label(t(keys::DIALOG_UNSAVED_MESSAGE_SAVE_BTN))
                                .primary()
                                .disabled(!can_save)
                                .label(t(keys::DIALOG_UNSAVED_MESSAGE_SAVE_BTN))
                                .on_click(move |_, window, cx| on_save(window, cx)),
                        )),
                )
        });
    }

    pub(super) fn close_term_editor_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.term_editor_panel_open {
            return;
        }
        self.guard_unsaved_term_editor(window, cx, |studio, window, cx| {
            studio.close_term_editor_panel_unchecked(window, cx);
        });
    }

    pub(super) fn close_term_editor_panel_unchecked(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.term_editor_panel_open = false;
        self.term_editor_panel
            .update(cx, |panel, cx| panel.clear(cx));
        cx.notify();
    }

    fn save_term_editor_edit(
        &mut self,
        glossary_id: &str,
        original_term: &str,
        upsert: GlossaryTermUpsert,
        reload_panel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let saved_term_name = upsert.term.clone();
        let Ok(mut store) = TranslationStore::open_default() else {
            return false;
        };
        if original_term != upsert.term {
            let _ = store.delete_glossary_terms_deferred(
                glossary_id,
                &[original_term.to_string()],
                None,
            );
        }
        match store.upsert_glossary_terms(glossary_id, &[upsert], None) {
            Ok(_) => {
                self.glossary_view.update(cx, |gv, cx| gv.reload(cx));
                self.refresh_tree(cx);
                self.refresh_statuses_for_glossary_change(window, cx);
                self.invalidate_history_cache();
                self.schedule_history_refresh(HistoryRefreshReason::DataChanged, cx);
                if reload_panel && self.term_editor_panel_open {
                    let next_id = self
                        .glossary_view
                        .read(cx)
                        .visible_terms()
                        .iter()
                        .find(|t| t.term == saved_term_name)
                        .map(|t| t.id.clone());
                    if let Some(tid) = next_id {
                        self.open_term_editor_unchecked(glossary_id, &tid, window, cx);
                    }
                }
                cx.notify();
                true
            }
            Err(err) => {
                self.term_editor_panel.update(cx, |panel, cx| {
                    panel.set_status_error(Some(err.to_string()), cx);
                });
                false
            }
        }
    }

    pub(super) fn on_term_editor_panel_event(
        &mut self,
        _panel: &Entity<TermEditorPanel>,
        event: &TermEditorPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TermEditorPanelEvent::Closed => {
                self.close_term_editor_panel(window, cx);
            }
            TermEditorPanelEvent::SaveTerm {
                glossary_id,
                original_term,
                upsert,
            } => {
                self.save_term_editor_edit(
                    glossary_id,
                    original_term,
                    upsert.clone(),
                    true,
                    window,
                    cx,
                );
            }
            TermEditorPanelEvent::PreviousTerm {
                glossary_id,
                current_term_id,
                pending_save,
            } => {
                self.navigate_term_editor(
                    glossary_id,
                    current_term_id,
                    -1,
                    pending_save.clone(),
                    window,
                    cx,
                );
            }
            TermEditorPanelEvent::NextTerm {
                glossary_id,
                current_term_id,
                pending_save,
            } => {
                self.navigate_term_editor(
                    glossary_id,
                    current_term_id,
                    1,
                    pending_save.clone(),
                    window,
                    cx,
                );
            }
        }
    }

    fn navigate_term_editor(
        &mut self,
        glossary_id: &str,
        current_term_id: &str,
        delta: isize,
        pending_save: Option<(String, GlossaryTermUpsert)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_id = {
            let gv = self.glossary_view.read(cx);
            let terms = gv.visible_terms();
            terms
                .iter()
                .position(|t| t.id == current_term_id)
                .and_then(|ix| ix.checked_add_signed(delta))
                .and_then(|next_ix| terms.get(next_ix))
                .map(|t| t.id.clone())
        };
        if let Some((orig, upsert)) = pending_save
            && !self.save_term_editor_edit(glossary_id, &orig, upsert, false, window, cx)
        {
            return;
        }
        if let Some(tid) = target_id {
            self.open_term_editor_unchecked(glossary_id, &tid, window, cx);
        }
    }

    /// Opens a confirmation dialog before permanently deleting multiple selected glossary terms.
    pub fn open_delete_terms_dialog(
        &mut self,
        glossary_id: String,
        glossary_name: String,
        terms: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if terms.is_empty() {
            return;
        }
        let count = terms.len();
        let preview_terms: Vec<String> = terms.iter().take(6).cloned().collect();
        let remaining = count.saturating_sub(preview_terms.len());
        let studio_entity = cx.entity().clone();
        let body = tf(
            keys::DIALOG_DELETE_TERMS_BODY,
            &[
                ("count", (count as i64).into()),
                ("glossary", glossary_name.as_str().into()),
            ],
        );

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let studio_delete = studio_entity.clone();
            let gid = glossary_id.clone();
            let gname = glossary_name.clone();
            let to_delete = terms.clone();
            let preview_list = preview_terms.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_TERMS_TITLE))
                .w(px(460.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().foreground)
                                .child(body.clone()),
                        )
                        .child(
                            v_flex()
                                .px_2p5()
                                .py_2()
                                .gap_1()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(cx.theme().secondary.opacity(0.25))
                                .children(preview_list.into_iter().map(|term| {
                                    div()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_xs()
                                        .text_color(cx.theme().foreground)
                                        .truncate()
                                        .child(SharedString::from(term))
                                }))
                                .when(remaining > 0, |col| {
                                    col.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(SharedString::from(format!(
                                                "+{remaining} more"
                                            ))),
                                    )
                                }),
                        ),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(with_tooltip(
                            "delete-terms-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-terms-cancel-btn")
                                .accessibility_id("dialog.delete-terms.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-terms-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_DELETE_TERMS),
                            Button::new("delete-terms-confirm-btn")
                                .accessibility_id("dialog.delete-terms.confirm")
                                .accessibility_label(t(keys::DIALOG_DELETE_TERMS_BTN))
                                .danger()
                                .label(t(keys::DIALOG_DELETE_TERMS_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    studio_delete.update(cx, |studio, cx| {
                                        studio.delete_glossary_terms(
                                            &gid,
                                            &gname,
                                            to_delete.clone(),
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )),
                )
        });
    }

    pub(super) fn delete_glossary_terms(
        &mut self,
        glossary_id: &str,
        glossary_name: &str,
        terms: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if terms.is_empty() {
            return;
        }
        let Ok(mut store) = TranslationStore::open_default() else {
            return;
        };
        let count = terms.len();
        let should_close_editor = self.term_editor_panel_open
            && self.term_editor_panel.read(cx).glossary_id() == Some(glossary_id)
            && self
                .term_editor_panel
                .read(cx)
                .current_term_name()
                .is_some_and(|name| terms.iter().any(|t| t == name));

        if let Err(err) = store.delete_glossary_terms(glossary_id, &terms, None) {
            warn!(error = %err, glossary_id, "failed to delete selected glossary terms");
            return;
        }
        if should_close_editor {
            self.close_term_editor_panel_unchecked(window, cx);
        }
        self.glossary_view.update(cx, |gv, cx| {
            gv.clear_term_selection(cx);
            gv.reload(cx);
        });
        self.refresh_tree(cx);
        self.refresh_statuses_for_glossary_change(window, cx);
        self.invalidate_history_cache();
        self.schedule_history_refresh(HistoryRefreshReason::DataChanged, cx);
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_GLOSSARY_TERMS_DELETED,
                &[
                    ("count", (count as i64).into()),
                    ("glossary", glossary_name.into()),
                ],
            )),
            cx,
        );
        cx.notify();
    }

    pub(super) fn refresh_statuses_for_glossary_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_persist_disabled() || self.is_database_missing() {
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
        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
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
        if self.is_database_missing() || (self.is_persist_disabled() && self.db_path.is_none()) {
            return false;
        }
        self.open_translation_store()
            .ok()
            .and_then(|store| store.protected_term_matcher_for_project(root).ok())
            .is_some_and(|matcher| !matcher.is_empty())
    }
}

fn find_or_create_protected_glossary(
    store: &mut TranslationStore,
    project_id: i64,
    source_locale: &str,
) -> Option<polyglot_lib::GlossaryRecord> {
    let glossaries = store
        .list_glossaries_for_project(project_id)
        .unwrap_or_default();
    if let Some(existing) = glossaries
        .iter()
        .find(|g| g.kind == GlossaryKind::Protected && !g.is_global)
        .or_else(|| {
            glossaries
                .iter()
                .find(|g| g.kind == GlossaryKind::Protected)
        })
    {
        return Some(existing.clone());
    }
    match store.create_glossary(
        &t(keys::GLOSSARY_KIND_PROTECTED),
        GlossaryKind::Protected,
        source_locale,
        None,
        false,
        Some(project_id),
    ) {
        Ok(g) => Some(g),
        Err(err) => {
            warn!(error = %err, "failed to create Protected Terms glossary");
            None
        }
    }
}

fn add_protected_terms_for_project(
    store: &mut TranslationStore,
    root_dir: &Path,
    config: &polyglot_lib::PolyglotConfig,
    entries: Vec<(String, String)>,
) -> Option<(usize, String)> {
    let project_record = store.sync_project_config(root_dir, config).ok()?;
    let glossary =
        find_or_create_protected_glossary(store, project_record.id, &config.project.source_locale)?;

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
        return None;
    }
    if let Err(err) = store.upsert_glossary_terms(&glossary.id, &upserts, None) {
        warn!(error = %err, "failed to add batch terms to Protected Terms glossary");
        return None;
    }
    Some((upserts.len(), glossary.name))
}
