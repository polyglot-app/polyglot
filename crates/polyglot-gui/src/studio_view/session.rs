use super::*;

impl PolyglotStudio {
    pub(super) fn show_active_project_summary(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project_ix) = self.model.active_project_ix else {
            return;
        };
        self.model.clear_workspace_summary();
        let is_configured = self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured);
        if is_configured {
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.set_active_project_summary();
            }
            self.sync_project_summary_view(false, window, cx);
            self.sync_tree_selection_to_active_doc(cx);
            self.persist_session(cx);
            cx.notify();
        }
    }

    /// Switches the active project to its Project Summary view (used by deterministic tests).
    #[cfg(debug_assertions)]
    pub fn open_active_project_summary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(proj) = self.model.active_project_mut() {
            proj.set_active_project_summary();
            self.sync_project_summary_view(true, window, cx);
            self.refresh_tree(cx);
            cx.notify();
        }
    }

    pub(super) fn restore_saved_workspace(&mut self, saved_ws_root: &Path) {
        if !saved_ws_root.join("polyglot.toml").exists() {
            return;
        }
        if let Err(err) = self.model.open_path(saved_ws_root) {
            warn!(
                error = %err,
                path = %saved_ws_root.display(),
                "skipping saved session workspace that failed to load"
            );
        }
    }

    pub(super) fn current_dock_layout(&self) -> DockLayoutState {
        DockLayoutState {
            show_sidebar: self.show_sidebar,
            show_editor: self.show_editor,
            show_diagnostics: self.show_diagnostics,
            show_notes: self.show_notes,
            show_history: self.show_history,
            show_ai_chat: self.show_ai_chat,
            left_sidebar_width: self.left_sidebar_width,
            notes_panel_width: self.notes_panel_width,
            history_panel_width: self.history_panel_width,
            ai_panel_width: self.ai_panel_width,
            diagnostics_height: self.diagnostics_height,
        }
        .clamped()
    }

    pub(super) fn apply_dock_layout(&mut self, dock: &DockLayoutState) {
        let clamped = dock.clamped();
        self.show_sidebar = clamped.show_sidebar;
        self.show_editor = clamped.show_editor;
        self.show_diagnostics = clamped.show_diagnostics;
        self.show_notes = clamped.show_notes;
        self.show_history = clamped.show_history;
        self.show_ai_chat = clamped.show_ai_chat;
        self.left_sidebar_width = clamped.left_sidebar_width;
        self.notes_panel_width = clamped.notes_panel_width;
        self.history_panel_width = clamped.history_panel_width;
        self.ai_panel_width = clamped.ai_panel_width;
        self.diagnostics_height = clamped.diagnostics_height;
    }

    fn tree_expanded_ids_for_project(
        &self,
        canonical_config: &Path,
    ) -> std::collections::BTreeSet<String> {
        let needle = canonical_config.display().to_string();
        let proj_key = format!("proj:{needle}");
        let loc_prefix = format!("loc:{needle}:");
        let dir_prefix = format!("dir:{needle}:");
        let gloss_key = format!("gloss-root:{needle}");
        let out_root_key = format!("out-root:{needle}");
        let out_group_prefix = format!("out-group:{needle}:");
        self.tree_expanded_state
            .iter()
            .filter(|(k, expanded)| {
                **expanded
                    && (k.as_str() == proj_key
                        || k.starts_with(&loc_prefix)
                        || k.starts_with(&dir_prefix)
                        || k.as_str() == gloss_key
                        || k.as_str() == out_root_key
                        || k.starts_with(&out_group_prefix))
            })
            .map(|(k, _)| k.clone())
            .collect()
    }

    fn saved_active_doc_for_project(
        &self,
        proj: &crate::workspace_model::LoadedProject,
    ) -> Option<SavedActiveDocument> {
        let key = canonical_config_key(&proj.config_path);
        match &proj.active_doc {
            Some(ActiveDocument::ProjectSummary) => self
                .pending_output_restore
                .get(&key)
                .map(|(target_id, relative_path)| SavedActiveDocument::Output {
                    target_id: target_id.clone(),
                    relative_path: relative_path.clone(),
                })
                .or(Some(SavedActiveDocument::ProjectSummary)),
            Some(ActiveDocument::Source { path, .. }) => {
                Some(SavedActiveDocument::Source { path: path.clone() })
            }
            Some(ActiveDocument::Output { target_ix, file_ix }) => proj
                .report
                .as_ref()
                .and_then(|r| r.targets.get(*target_ix))
                .and_then(|t| {
                    t.files.get(*file_ix).map(|f| SavedActiveDocument::Output {
                        target_id: t.target_id.clone(),
                        relative_path: f.relative_path.clone(),
                    })
                })
                .or_else(|| {
                    self.pending_output_restore
                        .get(&key)
                        .map(|(target_id, relative_path)| SavedActiveDocument::Output {
                            target_id: target_id.clone(),
                            relative_path: relative_path.clone(),
                        })
                }),
            Some(ActiveDocument::Glossary { glossary_id }) => Some(SavedActiveDocument::Glossary {
                glossary_id: glossary_id.clone(),
            }),
            None => self
                .pending_output_restore
                .get(&key)
                .map(|(target_id, relative_path)| SavedActiveDocument::Output {
                    target_id: target_id.clone(),
                    relative_path: relative_path.clone(),
                }),
        }
    }

    fn snapshot_project_tab_ui_state(
        &self,
        proj_ix: usize,
        is_active: bool,
        cx: &App,
    ) -> Option<ProjectTabUiState> {
        let proj = self.model.projects.get(proj_ix)?;
        let key = canonical_config_key(&proj.config_path);
        let active_doc = self.saved_active_doc_for_project(proj);
        let tree_expanded_ids = self.tree_expanded_ids_for_project(&key);
        let history_locale = self
            .history_selected_locales
            .get(&HistoryLocaleKey::Project(canonical_config_key(
                &proj.root_dir,
            )))
            .cloned()
            .flatten();

        if is_active {
            let summary_view = self.project_summary.read(cx);
            let summary_filter = summary_view.message_filter();
            let summary_doc_filter = summary_view.document_filter();
            let summary_scroll = Some(SavedListOffset::from_list_offset(
                summary_view.scroll_offset(),
            ));
            let glossary_scroll = matches!(proj.active_doc, Some(ActiveDocument::Glossary { .. }))
                .then(|| {
                    SavedListOffset::from_list_offset(self.glossary_view.read(cx).scroll_offset())
                });
            let editor_cursor = matches!(proj.active_doc, Some(ActiveDocument::Source { .. }))
                .then(|| {
                    let pos = self.source_editor.read(cx).cursor_position();
                    (pos.line as usize, pos.character as usize)
                });
            Some(ProjectTabUiState {
                root_dir: proj.root_dir.clone(),
                active_doc,
                tree_expanded_ids,
                summary_filter,
                summary_doc_filter,
                summary_scroll,
                glossary_scroll,
                editor_cursor,
                history_locale,
            })
        } else {
            let prev = self.pending_project_ui_restore.get(&key);
            Some(ProjectTabUiState {
                root_dir: proj.root_dir.clone(),
                active_doc,
                tree_expanded_ids,
                summary_filter: prev.map(|p| p.summary_filter).unwrap_or_default(),
                summary_doc_filter: prev.map(|p| p.summary_doc_filter).unwrap_or_default(),
                summary_scroll: prev.and_then(|p| p.summary_scroll),
                glossary_scroll: prev.and_then(|p| p.glossary_scroll),
                editor_cursor: prev.and_then(|p| p.editor_cursor),
                history_locale,
            })
        }
    }

    pub(super) fn snapshot_active_project_ui_state(&mut self, cx: &mut Context<Self>) {
        let Some(active_ix) = self.model.active_project_ix else {
            return;
        };
        let Some(key) = self
            .model
            .projects
            .get(active_ix)
            .map(|p| canonical_config_key(&p.config_path))
        else {
            return;
        };
        self.capture_tree_expanded_state(cx);
        if let Some(tab_state) = self.snapshot_project_tab_ui_state(active_ix, true, cx) {
            self.pending_project_ui_restore.insert(key, tab_state);
        }
    }

    pub(super) fn apply_pending_project_ui_restore(
        &mut self,
        proj_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((key, active_doc)) = self
            .model
            .projects
            .get(proj_ix)
            .map(|p| (canonical_config_key(&p.config_path), p.active_doc.clone()))
        else {
            return;
        };
        let Some(saved) = self.pending_project_ui_restore.remove(&key) else {
            return;
        };

        self.project_summary.update(cx, |view, cx| {
            view.set_message_filter(saved.summary_filter, cx);
            view.set_document_filter(saved.summary_doc_filter, cx);
            if let Some(scroll) = saved.summary_scroll {
                view.restore_scroll_offset(scroll.to_list_offset());
            }
        });
        if matches!(active_doc, Some(ActiveDocument::Glossary { .. }))
            && let Some(scroll) = saved.glossary_scroll
        {
            self.glossary_view.update(cx, |view, _| {
                view.restore_scroll_offset(scroll.to_list_offset());
            });
        }
        if matches!(active_doc, Some(ActiveDocument::Source { .. }))
            && let Some((line, col)) = saved.editor_cursor
        {
            self.source_editor.update(cx, |editor, cx| {
                editor.set_cursor_position(
                    EditorPosition::new(line as u32, col as u32),
                    window,
                    cx,
                );
            });
        }
    }

    pub(super) fn capture_ui_state(&mut self, cx: &mut Context<Self>) -> WindowUiState {
        self.save_active_chat_draft(cx);
        self.capture_tree_expanded_state(cx);

        let open_workspaces: Vec<PathBuf> = self
            .model
            .workspaces
            .iter()
            .map(|w| w.root_dir.clone())
            .collect();
        let workspace_tree_expanded_ids: std::collections::BTreeSet<String> = self
            .tree_expanded_state
            .iter()
            .filter(|(k, expanded)| {
                **expanded && (k.starts_with("ws:") || k.starts_with("ws-gloss-root:"))
            })
            .map(|(k, _)| k.clone())
            .collect();

        let mut projects = Vec::with_capacity(self.model.projects.len());
        let mut project_roots = Vec::with_capacity(self.model.projects.len());
        for ix in 0..self.model.projects.len() {
            let is_active = self.model.active_project_ix == Some(ix);
            if let Some(tab) = self.snapshot_project_tab_ui_state(ix, is_active, cx) {
                project_roots.push(tab.root_dir.clone());
                projects.push(tab);
            }
        }

        let mut extensions = HashMap::new();
        if let Some(ext_val) = crate::extension::active_extension(cx).save_ui_state() {
            extensions.insert("extension".to_string(), ext_val);
        }

        WindowUiState {
            window_key: compute_window_key(&open_workspaces, &project_roots),
            bounds: self.saved_window_bounds,
            screen: self.screen.mode(),
            dock: self.current_dock_layout(),
            open_workspaces,
            workspace_tree_expanded_ids,
            projects,
            active_project: self.model.active_project().map(|p| p.root_dir.clone()),
            active_workspace_summary: self
                .model
                .active_workspace_summary_ix
                .and_then(|ix| self.model.workspaces.get(ix))
                .map(|w| w.root_dir.clone()),
            no_project_ai_draft: self.ai_session.draft_input.clone(),
            notes_filter: self.notes_panel.read(cx).filter(),
            history_filter: self.history_panel.read(cx).filter(),
            history_edited_only: self.history_edited_only,
            extensions,
        }
    }

    pub(super) fn restore_saved_project(
        &mut self,
        saved_proj: ProjectTabUiState,
        projects_to_compile: &mut Vec<usize>,
    ) {
        if !saved_proj.root_dir.join("polyglot.toml").exists() {
            return;
        }
        let proj_ix = match self.model.open_project(&saved_proj.root_dir) {
            Ok(ix) => ix,
            Err(err) => {
                warn!(
                    error = %err,
                    path = %saved_proj.root_dir.display(),
                    "skipping saved session project that failed to load"
                );
                return;
            }
        };
        let Some(proj) = self.model.projects.get_mut(proj_ix) else {
            return;
        };
        let key = canonical_config_key(&proj.config_path);
        let root_key = canonical_config_key(&proj.root_dir);

        match saved_proj.active_doc.clone() {
            Some(SavedActiveDocument::ProjectSummary) if proj.is_configured => {
                proj.set_active_project_summary();
            }
            Some(SavedActiveDocument::Source { path }) if path.is_file() => {
                let locale = proj.locale_for_file(&path);
                proj.set_active_source(path, locale);
            }
            Some(SavedActiveDocument::Output {
                target_id,
                relative_path,
            }) => {
                self.pending_output_restore
                    .insert(key.clone(), (target_id, relative_path));
                if proj.is_configured {
                    projects_to_compile.push(proj_ix);
                }
            }
            Some(SavedActiveDocument::Glossary { glossary_id }) => {
                proj.active_doc = Some(ActiveDocument::Glossary { glossary_id });
            }
            _ => {}
        }

        for expanded_id in &saved_proj.tree_expanded_ids {
            self.tree_expanded_state.insert(expanded_id.clone(), true);
        }
        if let Some(locale) = saved_proj.history_locale.clone() {
            self.history_selected_locales
                .insert(HistoryLocaleKey::Project(root_key), Some(locale));
        }
        self.pending_project_ui_restore.insert(key, saved_proj);
    }

    pub(super) fn open_startup_path(&mut self, path: &Path, projects_to_compile: &mut Vec<usize>) {
        match self.model.open_path(path) {
            Ok(OpenPathResult::Project(proj_ix)) => {
                if let Some(root_dir) = self.model.projects.get(proj_ix).map(|p| p.root_dir.clone())
                {
                    self.settings.record_recent_project(&root_dir);
                }
            }
            Ok(OpenPathResult::Workspace {
                workspace_ix,
                project_indices,
            }) => {
                if let Some(ws_root) = self
                    .model
                    .workspaces
                    .get(workspace_ix)
                    .map(|ws| ws.root_dir.clone())
                {
                    self.settings.record_recent_project(&ws_root);
                }
                for proj_ix in project_indices {
                    let is_configured = self
                        .model
                        .projects
                        .get(proj_ix)
                        .is_some_and(|p| p.is_configured);
                    if is_configured && !projects_to_compile.contains(&proj_ix) {
                        projects_to_compile.push(proj_ix);
                    }
                }
            }
            Err(err) => {
                warn!(error = %err, path = %path.display(), "failed to open startup path");
            }
        }
    }

    pub(super) fn apply_ui_state(
        &mut self,
        saved_window: Option<WindowUiState>,
        initial_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restoring_session = true;
        let mut projects_to_compile = Vec::new();
        let mut requested_screen = ScreenMode::Studio;
        let mut pending_ext_state: Option<serde_json::Value> = None;
        let mut saved_ws_summary_root: Option<PathBuf> = None;

        if let Some(state) = saved_window {
            requested_screen = state.screen;
            pending_ext_state = state.extensions.get("extension").cloned();
            saved_ws_summary_root = state.active_workspace_summary.clone();
            self.persisted_window_key = Some(state.window_key.clone());
            self.saved_window_bounds = state.bounds;
            self.apply_dock_layout(&state.dock);
            self.ai_session.draft_input = state.no_project_ai_draft.clone();
            self.notes_filter = state.notes_filter;
            self.notes_panel.update(cx, |panel, cx| {
                panel.set_filter(state.notes_filter, cx);
            });
            self.history_filter = state.history_filter;
            self.history_edited_only = state.history_edited_only;
            self.history_panel.update(cx, |panel, cx| {
                panel.set_filter(state.history_filter, cx);
                panel.set_edited_only(state.history_edited_only, cx);
            });

            for expanded_id in &state.workspace_tree_expanded_ids {
                self.tree_expanded_state.insert(expanded_id.clone(), true);
            }

            for saved_ws_root in &state.open_workspaces {
                let keys = manifest_config_keys(saved_ws_root);
                if crate::find_window_owning_any_path(self.window_id, &keys, cx).is_some() {
                    continue;
                }
                self.restore_saved_workspace(saved_ws_root);
            }

            for saved_proj in state.projects {
                let keys = manifest_config_keys(&saved_proj.root_dir);
                if crate::find_window_owning_any_path(self.window_id, &keys, cx).is_some() {
                    continue;
                }
                let proj_canon = canonical_config_key(&saved_proj.root_dir);
                let inside_broken_ws = self.model.workspaces.iter().any(|w| {
                    w.config_error.is_some()
                        && proj_canon.starts_with(canonical_config_key(&w.root_dir))
                });
                if inside_broken_ws {
                    continue;
                }
                self.restore_saved_project(saved_proj, &mut projects_to_compile);
            }

            // Restore previously active project tab before applying any explicit CLI paths.
            if let Some(active_root) = state.active_project {
                let target = canonical_config_key(&active_root);
                if let Some(ix) = self.model.projects.iter().position(|p| {
                    canonical_config_key(&p.root_dir) == target || p.root_dir == active_root
                }) {
                    self.model.select_project(ix);
                }
            }
        }

        // Open any explicit startup paths (projects or workspaces) on top of the restored session.
        for path in &initial_paths {
            let keys = manifest_config_keys(path);
            if crate::find_window_owning_any_path(self.window_id, &keys, cx).is_some() {
                continue;
            }
            self.open_startup_path(path, &mut projects_to_compile);
        }

        if let Some(ws_root) = saved_ws_summary_root
            && initial_paths.is_empty()
            && let Some(ws_ix) = self.model.workspaces.iter().position(|w| {
                canonical_config_key(&w.root_dir) == canonical_config_key(&ws_root)
                    || w.root_dir == ws_root
            })
        {
            self.screen = WindowScreen::Studio;
            self.open_workspace_overview(ws_ix, window, cx);
            self.refresh_tree(cx);
        } else if let Some(active_ix) = self.model.active_project_ix {
            self.screen = WindowScreen::Studio;
            self.activate_project_ui(active_ix, window, cx);
            if self
                .model
                .projects
                .get(active_ix)
                .is_some_and(|p| p.is_configured)
                && !projects_to_compile.contains(&active_ix)
            {
                projects_to_compile.push(active_ix);
            }
        } else if let Some(ws_ix) = self
            .model
            .workspaces
            .iter()
            .position(|w| w.config_error.is_some())
        {
            self.screen = WindowScreen::Studio;
            self.refresh_tree(cx);
            self.open_workspace_config_editor(ws_ix, Some(ConfigEditorMode::Toml), window, cx);
        } else {
            self.refresh_tree(cx);
            if requested_screen == ScreenMode::Launch {
                self.transition_screen(
                    WindowScreen::Launch {
                        tip_index: sandbox::next_launch_tip_index(),
                    },
                    window,
                    cx,
                );
            }
        }

        // Synchronize the active extension's view of this window's screen mode before restoring
        // extension UI state so overlays (e.g. Pro People & Teams) see the final restored mode.
        self.emit_extension_event(
            StudioEvent::ScreenChanged {
                mode: self.screen.mode(),
            },
            cx,
        );
        if let Some(ext_state) = pending_ext_state {
            crate::extension::active_extension(cx).restore_ui_state(ext_state);
        }

        self.restore_active_chat_draft(window, cx);
        self.schedule_db_sync(&projects_to_compile, window, cx);
        for proj_ix in projects_to_compile {
            self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
        }

        self.restoring_session = false;
        self.sync_window_owned_paths(cx);
        self.sync_app_menus(cx);
        self.persist_session(cx);
    }

    pub(super) fn persist_session(&mut self, cx: &mut Context<Self>) {
        if self.restoring_session {
            return;
        }
        let Some(path) = self.ui_state_path.clone() else {
            return;
        };
        if !self.persist_empty_session
            && self.model.projects.is_empty()
            && self.model.workspaces.is_empty()
        {
            return;
        }
        let state = self.capture_ui_state(cx);
        let new_key = state.window_key.clone();
        let prev_key = self.persisted_window_key.as_deref();
        if let Err(err) = PersistedUiState::merge_and_save_window(&path, prev_key, state) {
            warn!(error = %err, "failed to persist GUI ui_state.json");
        } else {
            self.persisted_window_key = Some(new_key);
        }
    }

    pub(super) fn schedule_session_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.restoring_session || self.ui_state_path.is_none() {
            return;
        }
        self.session_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SESSION_SAVE_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |studio, cx| {
                studio.persist_session(cx);
            });
        }));
    }

    pub(super) fn active_project_key(&self) -> Option<PathBuf> {
        self.model
            .active_project()
            .map(|p| canonical_config_key(&p.config_path))
    }

    pub(super) fn project_index_by_key(&self, key: &Path) -> Option<usize> {
        self.model
            .projects
            .iter()
            .position(|p| canonical_config_key(&p.config_path) == key)
    }

    /// Opens a project or workspace at `path` in this window, focusing an existing window if already open elsewhere.
    pub fn open_project_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let candidate_keys = manifest_config_keys(path);
        if let Some((owner_window_id, _)) =
            crate::find_window_owning_any_path(self.window_id, &candidate_keys, cx)
        {
            crate::focus_window_by_id(owner_window_id, cx);
            window.push_notification(
                Notification::info(t(keys::NOTIFICATION_ALREADY_OPEN_OTHER_WINDOW)),
                cx,
            );
            return Ok(());
        }

        let opened = self.model.open_path(path)?;
        self.transition_screen(WindowScreen::Studio, window, cx);
        let mut focus_broken_ws: Option<usize> = None;
        let (focus_ix, compile_indices) = match opened {
            OpenPathResult::Project(proj_ix) => {
                if let Some(proj) = self.model.projects.get(proj_ix) {
                    let root_dir = proj.root_dir.clone();
                    self.settings.record_recent_project(&root_dir);
                }
                (Some(proj_ix), vec![proj_ix])
            }
            OpenPathResult::Workspace {
                workspace_ix,
                project_indices,
            } => {
                if let Some(ws) = self.model.workspaces.get(workspace_ix) {
                    let ws_root = ws.root_dir.clone();
                    self.settings.record_recent_project(&ws_root);
                    if ws.config_error.is_some() && project_indices.is_empty() {
                        focus_broken_ws = Some(workspace_ix);
                    }
                }
                (project_indices.first().copied(), project_indices)
            }
        };

        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to persist recent projects");
        }
        self.sync_window_owned_paths(cx);
        self.sync_app_menus(cx);

        if let Some(ws_ix) = focus_broken_ws {
            self.refresh_tree(cx);
            self.open_workspace_config_editor(ws_ix, Some(ConfigEditorMode::Toml), window, cx);
        } else if let Some(proj_ix) = focus_ix {
            self.activate_project_ui(proj_ix, window, cx);
        } else {
            self.refresh_tree(cx);
        }
        self.persist_session(cx);
        self.schedule_db_sync(&compile_indices, window, cx);
        for &proj_ix in &compile_indices {
            if let Some(proj) = self.model.projects.get(proj_ix) {
                self.emit_extension_event(
                    StudioEvent::ProjectOpened {
                        root_dir: proj.root_dir.clone(),
                        config_path: proj.config_path.clone(),
                        name: proj.config.project.name.clone(),
                    },
                    cx,
                );
            }
        }
        for proj_ix in compile_indices {
            if self
                .model
                .projects
                .get(proj_ix)
                .is_some_and(|p| p.is_configured)
            {
                self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
            }
        }
        Ok(())
    }

    pub(super) fn on_open_recent_project(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = self.open_project_path(path, window, cx) {
            warn!(error = %err, dir = %path.display(), "failed to open recent project");
            self.settings.remove_recent_project(path);
            let _ = self.settings.save();
            self.sync_app_menus(cx);
            let detail = if !path.join("polyglot.toml").exists() {
                tf(
                    keys::DIALOG_OPEN_ERROR_MISSING_CONFIG,
                    &[("dir", path.display().to_string().into())],
                )
            } else {
                err.to_string()
            };
            self.open_studio_dialog(window, cx, move |dialog, _, cx| {
                dialog
                    .title(t(keys::DIALOG_OPEN_ERROR_TITLE))
                    .w(px(460.))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().foreground)
                            .child(detail.clone()),
                    )
            });
        }
        cx.notify();
    }

    pub(super) fn on_clear_recent_projects(&mut self, cx: &mut Context<Self>) {
        self.settings.clear_recent_projects();
        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to save cleared recent projects");
        }
        self.sync_app_menus(cx);
        cx.notify();
    }

    pub(super) fn window_title(&self) -> String {
        let app_name = t(keys::MENU_APP_NAME);
        if let Some(ws_ix) = self.model.active_workspace_summary_ix
            && let Some(ws) = self.model.workspaces.get(ws_ix)
        {
            return format!("{} — {app_name}", ws.name);
        }
        if let Some(proj) = self.model.active_project() {
            return format!("{} — {app_name}", proj.config.project.name);
        }
        app_name
    }

    pub(super) fn sync_window_owned_paths(&self, cx: &mut Context<Self>) {
        let mut owned = HashSet::new();
        for ws in &self.model.workspaces {
            owned.insert(canonical_config_key(&ws.config_path));
        }
        for proj in &self.model.projects {
            owned.insert(canonical_config_key(&proj.config_path));
        }
        crate::set_window_owned_paths(self.window_id, owned, cx);
    }

    pub(super) fn sync_window_title_and_menus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.window_title();
        window.set_window_title(&title);
        self.sync_window_owned_paths(cx);
        crate::set_window_title_in_registry(self.window_id, title, cx);
        self.sync_app_menus(cx);
    }

    pub(super) fn menu_panel_visibility(&self) -> MenuPanelVisibility {
        MenuPanelVisibility {
            show_sidebar: self.show_sidebar,
            show_editor: self.show_editor,
            show_diagnostics: self.show_diagnostics,
            show_notes: self.show_notes,
            show_history: self.show_history,
            show_ai_chat: self.show_ai_chat,
        }
    }

    pub(super) fn sync_app_menus(&self, cx: &mut Context<Self>) {
        crate::set_window_title_in_registry(self.window_id, self.window_title(), cx);
        set_app_menus_with_panels(
            self.menu_panel_visibility(),
            &self.settings.recent_projects,
            cx,
        );
    }

    pub(super) fn switch_project_tab(
        &mut self,
        proj_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.active_project_ix == Some(proj_ix) {
            return;
        }
        self.guard_unsaved_source_editor(window, cx, move |studio, window, cx| {
            studio.snapshot_active_project_ui_state(cx);
            if studio.model.select_project(proj_ix).is_some() {
                studio.activate_project_ui_with_tree(proj_ix, false, window, cx);
                studio.persist_session(cx);
                if studio.model.active_project().is_some_and(|p| {
                    p.is_configured
                        && p.report.is_none()
                        && !studio.is_project_ai_running(&p.config_path)
                }) {
                    studio.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
                }
            }
        });
    }

    pub(super) fn close_current_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saved_window_bounds = Some(SavedWindowBounds::from_window_bounds(
            window.window_bounds(),
        ));
        self.persist_session(cx);
        crate::unregister_window(self.window_id, cx);
        set_app_menus_with_panels(
            self.menu_panel_visibility(),
            &self.settings.recent_projects,
            cx,
        );
        window.remove_window();
    }

    pub(super) fn close_project_tab(
        &mut self,
        proj_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor_targets_proj = self.message_editor_panel_open
            && self
                .message_editor_panel
                .read(cx)
                .project_ix()
                .or(self.model.active_project_ix)
                == Some(proj_ix);
        if editor_targets_proj {
            self.guard_unsaved_message_editor(window, cx, move |studio, window, cx| {
                studio.close_message_editor_panel_unchecked(window, cx);
                studio.guard_unsaved_source_editor(window, cx, move |studio, window, cx| {
                    studio.close_project_tab_unchecked(proj_ix, window, cx);
                });
            });
            return;
        }
        self.guard_unsaved_source_editor(window, cx, move |studio, window, cx| {
            studio.close_project_tab_unchecked(proj_ix, window, cx);
        });
    }

    fn close_project_tab_unchecked(
        &mut self,
        proj_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_source_save();
        let closed_project = self
            .model
            .projects
            .get(proj_ix)
            .map(|proj| (proj.root_dir.clone(), proj.config_path.clone()));
        if let Some(proj) = self.model.projects.get(proj_ix) {
            let key = canonical_config_key(&proj.config_path);
            if self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key) {
                self.finish_ai_session(true, window, cx);
            }
            self.compile_tasks.remove(&key);
            self.db_sync_queue.retain(|job| job.project_key != key);
            self.force_gui_config_paths.remove(&key);
            self.pending_output_restore.remove(&key);
            self.pending_project_ui_restore.remove(&key);
            self.clear_project_tree_expanded_state(&key);
        }
        let next_active = self.model.close_project(proj_ix);
        if let Some((root_dir, config_path)) = closed_project {
            self.emit_extension_event(
                StudioEvent::ProjectClosed {
                    root_dir,
                    config_path,
                },
                cx,
            );
        }
        if let Some(active_ix) = next_active {
            self.activate_project_ui(active_ix, window, cx);
        } else {
            self.last_synced_source_text = None;
            self.refresh_tree(cx);
            self.source_editor.update(cx, |editor, cx| {
                editor.set_value(t(keys::EDITOR_PLACEHOLDER_OPEN), window, cx);
                editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            });
            self.output_editor.update(cx, |editor, cx| {
                editor.set_value(t(keys::EDITOR_PLACEHOLDER_OUTPUT), window, cx);
                editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            });
            self._watcher = None;
            self.watch_task = None;
        }
        self.persist_session(cx);
        if self.model.projects.is_empty() && self.model.workspaces.is_empty() {
            self.transition_screen(
                WindowScreen::Launch {
                    tip_index: sandbox::next_launch_tip_index(),
                },
                window,
                cx,
            );
        }
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    /// Closes every open project tab except `keep_ix`, keeping that project active.
    pub fn close_other_project_tabs(
        &mut self,
        keep_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor_is_closing = self.message_editor_panel_open
            && self
                .message_editor_panel
                .read(cx)
                .project_ix()
                .or(self.model.active_project_ix)
                != Some(keep_ix);
        if editor_is_closing {
            self.guard_unsaved_message_editor(window, cx, move |studio, window, cx| {
                studio.close_message_editor_panel_unchecked(window, cx);
                studio.close_other_project_tabs_unchecked(keep_ix, window, cx);
            });
            return;
        }
        self.close_other_project_tabs_unchecked(keep_ix, window, cx);
    }

    fn close_other_project_tabs_unchecked(
        &mut self,
        keep_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.model.projects.len();
        if keep_ix >= len || len <= 1 {
            return;
        }
        self.flush_pending_source_save();
        let closing_keys: Vec<PathBuf> = self
            .model
            .projects
            .iter()
            .enumerate()
            .filter(|(ix, _)| *ix != keep_ix)
            .map(|(_, proj)| canonical_config_key(&proj.config_path))
            .collect();
        let mut stop_ai = false;
        for key in closing_keys {
            if self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key) {
                stop_ai = true;
            }
            self.compile_tasks.remove(&key);
            self.db_sync_queue.retain(|job| job.project_key != key);
            self.force_gui_config_paths.remove(&key);
            self.pending_output_restore.remove(&key);
            self.pending_project_ui_restore.remove(&key);
            self.clear_project_tree_expanded_state(&key);
        }
        if stop_ai {
            self.finish_ai_session(true, window, cx);
        }
        let closing_projects: Vec<(PathBuf, PathBuf)> = self
            .model
            .projects
            .iter()
            .enumerate()
            .filter(|(ix, _)| *ix != keep_ix)
            .map(|(_, proj)| (proj.root_dir.clone(), proj.config_path.clone()))
            .collect();
        for ix in (0..len).rev() {
            if ix != keep_ix {
                self.model.close_project(ix);
            }
        }
        for (root_dir, config_path) in closing_projects {
            self.emit_extension_event(
                StudioEvent::ProjectClosed {
                    root_dir,
                    config_path,
                },
                cx,
            );
        }
        if !self.model.projects.is_empty() {
            self.activate_project_ui(0, window, cx);
        }
        self.persist_session(cx);
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    /// Closes all open project tabs in this window.
    pub fn close_all_project_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.message_editor_panel_open {
            self.guard_unsaved_message_editor(window, cx, |studio, window, cx| {
                studio.close_message_editor_panel_unchecked(window, cx);
                studio.close_all_project_tabs_unchecked(window, cx);
            });
            return;
        }
        self.close_all_project_tabs_unchecked(window, cx);
    }

    fn close_all_project_tabs_unchecked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.model.projects.len();
        if len == 0 {
            return;
        }
        self.flush_pending_source_save();
        let closing_keys: Vec<PathBuf> = self
            .model
            .projects
            .iter()
            .map(|proj| canonical_config_key(&proj.config_path))
            .collect();
        let mut stop_ai = false;
        for key in closing_keys {
            if self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key) {
                stop_ai = true;
            }
            self.compile_tasks.remove(&key);
            self.db_sync_queue.retain(|job| job.project_key != key);
            self.force_gui_config_paths.remove(&key);
            self.pending_output_restore.remove(&key);
            self.pending_project_ui_restore.remove(&key);
            self.clear_project_tree_expanded_state(&key);
        }
        if stop_ai {
            self.finish_ai_session(true, window, cx);
        }
        let closing_projects: Vec<(PathBuf, PathBuf)> = self
            .model
            .projects
            .iter()
            .map(|proj| (proj.root_dir.clone(), proj.config_path.clone()))
            .collect();
        for ix in (0..len).rev() {
            self.model.close_project(ix);
        }
        for (root_dir, config_path) in closing_projects {
            self.emit_extension_event(
                StudioEvent::ProjectClosed {
                    root_dir,
                    config_path,
                },
                cx,
            );
        }
        self.last_synced_source_text = None;
        self.refresh_tree(cx);
        self.source_editor.update(cx, |editor, cx| {
            editor.set_value(t(keys::EDITOR_PLACEHOLDER_OPEN), window, cx);
            editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
        });
        self.output_editor.update(cx, |editor, cx| {
            editor.set_value(t(keys::EDITOR_PLACEHOLDER_OUTPUT), window, cx);
            editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
        });
        self._watcher = None;
        self.watch_task = None;
        self.persist_session(cx);
        if self.model.projects.is_empty() && self.model.workspaces.is_empty() {
            self.transition_screen(
                WindowScreen::Launch {
                    tip_index: sandbox::next_launch_tip_index(),
                },
                window,
                cx,
            );
        }
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    pub(super) fn close_workspace(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);
        let editor_in_workspace = self.message_editor_panel_open
            && self
                .message_editor_panel
                .read(cx)
                .project_ix()
                .or(self.model.active_project_ix)
                .is_some_and(|ix| member_indices.contains(&ix));
        if editor_in_workspace {
            self.guard_unsaved_message_editor(window, cx, move |studio, window, cx| {
                studio.close_message_editor_panel_unchecked(window, cx);
                studio.close_workspace_unchecked(workspace_ix, window, cx);
            });
            return;
        }
        self.close_workspace_unchecked(workspace_ix, window, cx);
    }

    fn close_workspace_unchecked(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_source_save();
        if let Some(ws) = self.model.workspaces.get(workspace_ix) {
            let ws_key = format!("ws:{}", canonical_config_key(&ws.root_dir).display());
            self.tree_expanded_state.remove(&ws_key);
        }
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);
        let closing_projects: Vec<(PathBuf, PathBuf)> = member_indices
            .iter()
            .filter_map(|&ix| self.model.projects.get(ix))
            .map(|proj| (proj.root_dir.clone(), proj.config_path.clone()))
            .collect();
        let mut stop_ai = false;
        for proj_ix in member_indices {
            if let Some(proj) = self.model.projects.get(proj_ix) {
                let key = canonical_config_key(&proj.config_path);
                if self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key) {
                    stop_ai = true;
                }
                self.compile_tasks.remove(&key);
                self.db_sync_queue.retain(|job| job.project_key != key);
                self.force_gui_config_paths.remove(&key);
                self.pending_output_restore.remove(&key);
                self.clear_project_tree_expanded_state(&key);
            }
        }
        if stop_ai {
            self.finish_ai_session(true, window, cx);
        }
        self.editing_workspace_config = false;
        let next_active = self.model.close_workspace(workspace_ix);
        for (root_dir, config_path) in closing_projects {
            self.emit_extension_event(
                StudioEvent::ProjectClosed {
                    root_dir,
                    config_path,
                },
                cx,
            );
        }
        if let Some(active_ix) = next_active {
            self.activate_project_ui(active_ix, window, cx);
        } else {
            self.last_synced_source_text = None;
            self.refresh_tree(cx);
            self.source_editor.update(cx, |editor, cx| {
                editor.set_value(t(keys::EDITOR_PLACEHOLDER_OPEN), window, cx);
                editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            });
            self.output_editor.update(cx, |editor, cx| {
                editor.set_value(t(keys::EDITOR_PLACEHOLDER_OUTPUT), window, cx);
                editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            });
            self._watcher = None;
            self.watch_task = None;
        }
        self.persist_session(cx);
        if self.model.projects.is_empty() && self.model.workspaces.is_empty() {
            self.transition_screen(
                WindowScreen::Launch {
                    tip_index: sandbox::next_launch_tip_index(),
                },
                window,
                cx,
            );
        }
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    /// Closes all open workspaces and projects and resets project-scoped UI views and tasks.
    pub(super) fn close_all_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_source_save();
        if self.ai_session.streaming {
            self.finish_ai_session(true, window, cx);
        }
        self.compile_tasks.clear();
        self.build_all_task = None;
        self.toolbar_search_task = None;
        self.clear_db_sync_state();
        self.force_gui_config_paths.clear();
        self.pending_output_restore.clear();
        self.pending_project_ui_restore.clear();
        self.tree_expanded_state.clear();
        self.editing_workspace_config = false;
        self.message_editor_panel_open = false;
        let dismissed = self.overlays.clear_all();
        for id in dismissed {
            if let Some(ext_id) = id.extension_id() {
                self.emit_extension_event(
                    StudioEvent::OverlayClosed {
                        id: ext_id.to_string(),
                    },
                    cx,
                );
            }
        }
        self.toolbar_search_rows.clear();
        self.toolbar_search_selected_ix = None;
        let closing_projects: Vec<(PathBuf, PathBuf)> = self
            .model
            .projects
            .iter()
            .map(|proj| (proj.root_dir.clone(), proj.config_path.clone()))
            .collect();
        self.model.close_all();
        for (root_dir, config_path) in closing_projects {
            self.emit_extension_event(
                StudioEvent::ProjectClosed {
                    root_dir,
                    config_path,
                },
                cx,
            );
        }
        self.last_synced_source_text = None;
        self.refresh_tree(cx);
        self.source_editor.update(cx, |editor, cx| {
            editor.set_value(t(keys::EDITOR_PLACEHOLDER_OPEN), window, cx);
            editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
        });
        self.output_editor.update(cx, |editor, cx| {
            editor.set_value(t(keys::EDITOR_PLACEHOLDER_OUTPUT), window, cx);
            editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
        });
        self._watcher = None;
        self.watch_task = None;
        self.persist_session(cx);
        if !self.is_database_missing() {
            self.transition_screen(
                WindowScreen::Launch {
                    tip_index: sandbox::next_launch_tip_index(),
                },
                window,
                cx,
            );
        }
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    pub(super) fn activate_project_ui(
        &mut self,
        proj_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_project_ui_with_tree(proj_ix, true, window, cx);
    }

    pub(super) fn activate_project_ui_with_tree(
        &mut self,
        proj_ix: usize,
        rebuild_tree: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_ai_prompts = false;
        let active_doc = self
            .model
            .projects
            .get(proj_ix)
            .and_then(|p| p.active_doc.clone());
        match active_doc {
            Some(ActiveDocument::ProjectSummary) => {
                self.sync_project_summary_view(true, window, cx);
            }
            Some(ActiveDocument::Source { path, .. }) => {
                self.load_file_into_editor(&path, window, cx);
            }
            Some(ActiveDocument::Output { target_ix, file_ix }) => {
                self.load_output_into_editor(target_ix, file_ix, window, cx);
            }
            Some(ActiveDocument::Glossary { glossary_id }) => {
                self.load_glossary_into_view(proj_ix, &glossary_id, cx);
            }
            None => {}
        }
        self.sync_project_summary_view(false, window, cx);
        self.apply_pending_project_ui_restore(proj_ix, window, cx);
        self.sync_config_editor_readonly(cx);
        self.project_tabs_scroll.scroll_to_item(proj_ix);
        if rebuild_tree {
            self.refresh_tree(cx);
        } else {
            self.sync_tree_selection_to_active_doc(cx);
        }
        self.rebuild_watchers(window, cx);
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    pub(super) fn sync_project_summary_view(
        &mut self,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.active_project() else {
            return;
        };
        let name = proj.config.project.name.clone();
        let root_dir = proj.root_dir.clone();
        let source_format = proj.config.project.source_format;
        let source_locale = proj.config.project.source_locale.clone();
        let target_count = proj.config.targets.len();
        let compile_status = proj.status;
        let summary = self.model.active_status_summary().cloned();
        let has_protected = self.has_active_protected_glossary(&root_dir);
        self.project_summary.update(cx, |view, cx| {
            view.set_has_protected_glossary(has_protected);
            view.sync_project(
                name,
                root_dir,
                source_format,
                source_locale,
                target_count,
                compile_status,
                summary,
                reset_filters,
                window,
                cx,
            );
        });
        self.sync_message_editor_with_filters(window, cx);
        self.refresh_summary_noted_targets(cx);
    }

    pub(super) fn sync_workspace_summary_view(
        &mut self,
        workspace_ix: usize,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.model.workspaces.get(workspace_ix) else {
            return;
        };
        let ws_name = ws.name.clone();
        let ws_root = ws.root_dir.clone();
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);

        let mut to_compile = Vec::new();
        let mut slices = Vec::with_capacity(member_indices.len());
        for proj_ix in member_indices {
            let Some(proj) = self.model.projects.get(proj_ix) else {
                continue;
            };
            if proj.is_configured
                && proj.report.is_none()
                && !self.is_project_ai_running(&proj.config_path)
            {
                to_compile.push(proj_ix);
            }
            slices.push(WorkspaceProjectSlice {
                project_ix: proj_ix,
                project_name: proj.config.project.name.clone(),
                project_root: proj.root_dir.clone(),
                source_format: proj.config.project.source_format,
                source_locale: proj.config.project.source_locale.clone(),
                target_count: proj.config.targets.len(),
                compile_status: proj.status,
                summary: self.model.status_summary_for_project(proj_ix).cloned(),
            });
        }

        let has_protected = self.has_active_protected_glossary(&ws_root);
        self.project_summary.update(cx, |view, cx| {
            view.set_has_protected_glossary(has_protected);
            view.sync_workspace(ws_name, ws_root, slices, reset_filters, window, cx);
        });
        self.refresh_summary_noted_targets(cx);
        self.sync_message_editor_with_filters(window, cx);

        for proj_ix in to_compile {
            self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
        }
    }

    pub(super) fn open_workspace_overview(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_ai_prompts = false;
        if workspace_ix >= self.model.workspaces.len() {
            return;
        }
        if self
            .model
            .workspaces
            .get(workspace_ix)
            .is_some_and(|w| w.config_error.is_some())
        {
            self.open_workspace_config_editor(
                workspace_ix,
                Some(ConfigEditorMode::Toml),
                window,
                cx,
            );
            return;
        }
        let switched = self.model.active_workspace_summary_ix != Some(workspace_ix);
        self.editing_workspace_config = false;
        self.model.set_active_workspace_summary(workspace_ix);
        self.sync_workspace_summary_view(workspace_ix, switched, window, cx);
        self.sync_tree_selection_to_active_doc(cx);
        self.persist_session(cx);
        cx.notify();
    }

    pub(super) fn open_workspace_config_editor(
        &mut self,
        workspace_ix: usize,
        mode: Option<ConfigEditorMode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg_path) = self
            .model
            .workspaces
            .get(workspace_ix)
            .map(|w| w.config_path.clone())
        else {
            return;
        };
        self.ensure_editor_visible(cx);
        let effective_mode = mode.unwrap_or(self.settings.config_editor_mode);
        self.model.set_active_workspace_summary(workspace_ix);
        self.workspace_config_editor.update(cx, |editor, cx| {
            editor.load_workspace(workspace_ix, &cfg_path, effective_mode, window, cx);
        });
        self.editing_workspace_config = true;
        self.sync_tree_selection_to_active_doc(cx);
        cx.notify();
    }

    pub(super) fn on_project_summary_event(
        &mut self,
        _view: &Entity<ProjectSummaryView>,
        event: &ProjectSummaryEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProjectSummaryEvent::JumpToSpan { project_ix, span } => {
                if let Some(proj_ix) = *project_ix {
                    self.focus_project_from_tree(proj_ix, false, window, cx);
                }
                self.model.clear_workspace_summary();
                self.jump_to_span(span, window, cx);
            }
            ProjectSummaryEvent::GoToMessageInFile { project_ix, span } => {
                if let Some(proj_ix) = *project_ix {
                    self.focus_project_from_tree(proj_ix, false, window, cx);
                }
                self.model.clear_workspace_summary();
                self.jump_to_span_in_source_editor(span, window, cx);
            }
            ProjectSummaryEvent::OpenDocument {
                project_ix,
                locale,
                rel_path,
            } => {
                if let Some(proj_ix) = *project_ix {
                    self.focus_project_from_tree(proj_ix, false, window, cx);
                }
                self.model.clear_workspace_summary();
                if let Some(proj) = self.model.active_project() {
                    let source_root = proj.root_dir.join(&proj.config.project.source_dir);
                    let target_path = source_root.join(locale).join(rel_path);
                    let open_path = if target_path.is_file() {
                        target_path
                    } else {
                        source_root
                            .join(&proj.config.project.source_locale)
                            .join(rel_path)
                    };
                    if open_path.is_file() {
                        self.ensure_editor_visible(cx);
                        self.load_file_into_editor(&open_path, window, cx);
                        self.sync_tree_selection_to_active_doc(cx);
                        self.persist_session(cx);
                    }
                }
            }
            ProjectSummaryEvent::OpenConfig => {
                self.ensure_editor_visible(cx);
                self.model.clear_workspace_summary();
                if let Some(cfg_path) = self.model.active_project().map(|p| p.config_path.clone()) {
                    self.load_file_into_editor(&cfg_path, window, cx);
                    self.sync_tree_selection_to_active_doc(cx);
                    self.persist_session(cx);
                }
            }
            ProjectSummaryEvent::OpenWorkspaceConfig => {
                if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                    self.open_workspace_config_editor(ws_ix, None, window, cx);
                }
            }
            ProjectSummaryEvent::EditMessage { project_ix, key } => {
                self.open_message_editor(*project_ix, key, window, cx);
            }
            ProjectSummaryEvent::ShowMessageHistory {
                project_ix,
                key,
                locale,
            } => {
                self.open_message_history(*project_ix, key.clone(), locale.clone(), window, cx);
            }
            ProjectSummaryEvent::ShowDocumentHistory {
                project_ix,
                rel_path,
                locale,
            } => {
                self.open_document_history(
                    *project_ix,
                    rel_path.clone(),
                    locale.clone(),
                    window,
                    cx,
                );
            }
            ProjectSummaryEvent::DeleteDocument {
                project_ix,
                rel_path,
            } => {
                self.open_delete_document_dialog(*project_ix, rel_path.clone(), window, cx);
            }
            ProjectSummaryEvent::DoNotTranslate {
                project_ix,
                key,
                source_preview,
            } => {
                self.add_message_to_protected_glossary(
                    *project_ix,
                    key,
                    source_preview,
                    window,
                    cx,
                );
            }
            ProjectSummaryEvent::SetApprovedIdentical {
                project_ix,
                key,
                locale,
                approved,
            } => {
                self.set_entry_approved_identical(*project_ix, key, locale, *approved, window, cx);
            }
            ProjectSummaryEvent::MarkUpToDate {
                project_ix,
                key,
                locale,
            } => {
                self.mark_entry_up_to_date(*project_ix, key, locale, window, cx);
            }
            ProjectSummaryEvent::MarkDocumentUpToDate {
                project_ix,
                locale,
                rel_path,
            } => {
                self.mark_document_up_to_date(*project_ix, locale, rel_path, window, cx);
            }
            ProjectSummaryEvent::DeleteMessage { project_ix, key } => {
                self.open_delete_message_dialog(*project_ix, key.clone(), window, cx);
            }
            ProjectSummaryEvent::DoNotTranslateMany { items } => {
                self.add_messages_to_protected_glossary(items.clone(), window, cx);
            }
            ProjectSummaryEvent::DeleteMessages { items } => {
                self.open_delete_messages_dialog(items.clone(), window, cx);
            }
            ProjectSummaryEvent::FiltersChanged => {
                self.pending_auto_translate_advance = None;
                self.sync_message_editor_with_filters(window, cx);
                self.schedule_session_save(window, cx);
            }
            ProjectSummaryEvent::ScrollChanged => {
                self.schedule_session_save(window, cx);
            }
        }
    }

    pub(super) fn on_open_project_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.handle_open_project_dir(&dir, window, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn handle_open_project_dir(
        &mut self,
        dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = self.open_project_path(dir, window, cx) {
            warn!(error = %err, dir = %dir.display(), "failed to open project folder");
            let detail = if !dir.join("polyglot.toml").exists() {
                tf(
                    keys::DIALOG_OPEN_ERROR_MISSING_CONFIG,
                    &[("dir", dir.display().to_string().into())],
                )
            } else {
                err.to_string()
            };
            Self::open_error_dialog(t(keys::DIALOG_OPEN_ERROR_TITLE), detail, window, cx);
        }
        cx.notify();
    }

    pub(super) fn on_new_project_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.handle_new_project_dir(&dir, window, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn scaffold_new_project_if_missing(
        &mut self,
        dir: &Path,
        config_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        if config_path.exists() {
            return Some(false);
        }
        match create_empty_project(dir) {
            Ok(_) => Some(true),
            Err(err) => {
                warn!(error = %err, dir = %dir.display(), "failed to scaffold new project");
                Self::open_error_dialog(
                    t(keys::DIALOG_NEW_PROJECT_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
                cx.notify();
                None
            }
        }
    }

    pub(super) fn handle_new_project_dir(
        &mut self,
        dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config_path = dir.join("polyglot.toml");
        let Some(created_new) = self.scaffold_new_project_if_missing(dir, &config_path, window, cx)
        else {
            return;
        };

        // Always drop the user into the GUI editor for a newly created project
        // without overriding their saved config editor mode preference.
        self.force_gui_config_paths
            .insert(canonical_config_key(&config_path));
        if let Err(err) = self.open_project_path(dir, window, cx) {
            warn!(error = %err, dir = %dir.display(), "failed to open new project");
            Self::open_error_dialog(
                t(keys::DIALOG_NEW_PROJECT_ERROR_TITLE),
                err.to_string(),
                window,
                cx,
            );
            cx.notify();
            return;
        }
        if self.model.active_file() != Some(&config_path) {
            self.load_file_into_editor(&config_path, window, cx);
            self.refresh_tree(cx);
        }
        if created_new {
            info!(dir = %dir.display(), "created new Polyglot project");
        }
        cx.notify();
    }
}
