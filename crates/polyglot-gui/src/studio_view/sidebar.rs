use super::*;

pub(super) fn descriptor_to_tree_item(desc: &TreeDescriptor) -> TreeItem {
    TreeItem::new(desc.id.clone(), desc.label.clone())
        .expanded(desc.expanded)
        .children(desc.children.iter().map(descriptor_to_tree_item))
}

pub(super) fn build_sidebar_row_context_opt(
    node_id: &str,
    kind: Option<&TreeNodeKind>,
    model: &WorkspaceModel,
) -> Option<SidebarRowContext> {
    kind.map(|k| build_sidebar_row_context(node_id, k, model))
}

pub(super) fn build_sidebar_row_context(
    node_id: &str,
    kind: &TreeNodeKind,
    model: &WorkspaceModel,
) -> SidebarRowContext {
    let project_root =
        |project_ix: usize| model.projects.get(project_ix).map(|p| p.root_dir.clone());
    let (row_kind, root_dir, locale) = match kind {
        TreeNodeKind::WorkspaceRoot { workspace_ix } => (
            SidebarRowKind::Workspace,
            model
                .workspaces
                .get(*workspace_ix)
                .map(|w| w.root_dir.clone()),
            None,
        ),
        TreeNodeKind::ProjectRoot { project_ix } => {
            (SidebarRowKind::Project, project_root(*project_ix), None)
        }
        TreeNodeKind::LocaleFolder { project_ix, locale } => (
            SidebarRowKind::Locale,
            project_root(*project_ix),
            Some(locale.clone()),
        ),
        TreeNodeKind::SourceFolder {
            project_ix, locale, ..
        }
        | TreeNodeKind::SourceFile {
            project_ix, locale, ..
        } => (
            SidebarRowKind::SourceFile,
            project_root(*project_ix),
            Some(locale.clone()),
        ),
        TreeNodeKind::GlossariesRoot { project_ix }
        | TreeNodeKind::GlossaryItem { project_ix, .. } => {
            (SidebarRowKind::Glossary, project_root(*project_ix), None)
        }
        TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix }
        | TreeNodeKind::WorkspaceGlossaryItem { workspace_ix, .. } => (
            SidebarRowKind::Glossary,
            model
                .workspaces
                .get(*workspace_ix)
                .map(|w| w.root_dir.clone()),
            None,
        ),
        TreeNodeKind::OutputRoot { project_ix }
        | TreeNodeKind::OutputGroup { project_ix, .. }
        | TreeNodeKind::OutputFile { project_ix, .. } => {
            (SidebarRowKind::Output, project_root(*project_ix), None)
        }
    };
    SidebarRowContext {
        node_id: node_id.to_string(),
        kind: row_kind,
        root_dir,
        locale,
    }
}

pub(super) fn tree_node_icon(kind: Option<&TreeNodeKind>, expanded: bool) -> IconName {
    match kind {
        Some(TreeNodeKind::WorkspaceRoot { .. }) => IconName::Boxes,
        Some(TreeNodeKind::ProjectRoot { .. }) => IconName::Languages,
        Some(
            TreeNodeKind::LocaleFolder { .. }
            | TreeNodeKind::SourceFolder { .. }
            | TreeNodeKind::GlossariesRoot { .. }
            | TreeNodeKind::WorkspaceGlossariesRoot { .. }
            | TreeNodeKind::OutputRoot { .. }
            | TreeNodeKind::OutputGroup { .. },
        ) => {
            if expanded {
                IconName::FolderOpen
            } else {
                IconName::Folder
            }
        }
        Some(TreeNodeKind::GlossaryItem { .. } | TreeNodeKind::WorkspaceGlossaryItem { .. }) => {
            IconName::Lock
        }
        Some(TreeNodeKind::SourceFile { .. } | TreeNodeKind::OutputFile { .. }) | None => {
            IconName::FileCode
        }
    }
}

impl PolyglotStudio {
    pub(super) fn stable_tree_node_key(&self, node_id: &str) -> Option<String> {
        let kind = self.node_meta.get(node_id)?;
        match kind {
            TreeNodeKind::WorkspaceRoot { workspace_ix } => self
                .model
                .workspaces
                .get(*workspace_ix)
                .map(|ws| format!("ws:{}", canonical_config_key(&ws.root_dir).display())),
            TreeNodeKind::ProjectRoot { project_ix } => self
                .model
                .projects
                .get(*project_ix)
                .map(|p| format!("proj:{}", canonical_config_key(&p.config_path).display())),
            TreeNodeKind::LocaleFolder { project_ix, locale } => {
                self.model.projects.get(*project_ix).map(|p| {
                    format!(
                        "loc:{}:{locale}",
                        canonical_config_key(&p.config_path).display()
                    )
                })
            }
            TreeNodeKind::SourceFolder {
                project_ix,
                locale,
                rel_path,
                ..
            } => self.model.projects.get(*project_ix).map(|p| {
                format!(
                    "dir:{}:{locale}:{}",
                    canonical_config_key(&p.config_path).display(),
                    rel_path.display()
                )
            }),
            TreeNodeKind::GlossariesRoot { project_ix } => {
                let p = self.model.projects.get(*project_ix)?;
                Some(format!(
                    "gloss-root:{}",
                    canonical_config_key(&p.config_path).display()
                ))
            }
            TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix } => {
                let ws = self.model.workspaces.get(*workspace_ix)?;
                Some(format!(
                    "ws-gloss-root:{}",
                    canonical_config_key(&ws.root_dir).display()
                ))
            }
            TreeNodeKind::GlossaryItem { .. } | TreeNodeKind::WorkspaceGlossaryItem { .. } => None,
            TreeNodeKind::OutputRoot { project_ix } => {
                self.model.projects.get(*project_ix).map(|p| {
                    format!(
                        "out-root:{}",
                        canonical_config_key(&p.config_path).display()
                    )
                })
            }
            TreeNodeKind::OutputGroup {
                project_ix, group, ..
            } => self.model.projects.get(*project_ix).map(|p| {
                format!(
                    "out-group:{}:{group}",
                    canonical_config_key(&p.config_path).display()
                )
            }),
            TreeNodeKind::SourceFile { .. } | TreeNodeKind::OutputFile { .. } => None,
        }
    }

    pub(super) fn clear_project_tree_expanded_state(&mut self, canonical_config: &Path) {
        let needle = canonical_config.display().to_string();
        let proj_key = format!("proj:{needle}");
        let loc_prefix = format!("loc:{needle}:");
        let out_root_key = format!("out-root:{needle}");
        let out_group_prefix = format!("out-group:{needle}:");
        self.tree_expanded_state.retain(|k, _| {
            k != &proj_key
                && !k.starts_with(&loc_prefix)
                && k != &out_root_key
                && !k.starts_with(&out_group_prefix)
        });
    }

    pub(super) fn capture_tree_expanded_state(&mut self, cx: &App) {
        let entries: Vec<(String, bool)> = {
            let tree = self.tree_state.read(cx);
            let mut out = Vec::new();
            let mut ix = 0;
            while let Some(entry) = tree.entry(ix) {
                if entry.is_folder() {
                    out.push((entry.item().id.to_string(), entry.is_expanded()));
                }
                ix += 1;
            }
            out
        };
        for (node_id, expanded) in entries {
            if let Some(key) = self.stable_tree_node_key(&node_id) {
                self.tree_expanded_state.insert(key, expanded);
            }
        }
    }

    pub(super) fn apply_tree_expanded_state(&mut self, nodes: &mut [TreeDescriptor]) {
        for node in nodes {
            if let Some(key) = self.stable_tree_node_key(&node.id) {
                if node.children.is_empty() {
                    self.tree_expanded_state.remove(&key);
                } else if let Some(&saved) = self.tree_expanded_state.get(&key) {
                    node.expanded = saved;
                } else {
                    self.tree_expanded_state.insert(key, node.expanded);
                }
            }
            if !node.children.is_empty() {
                self.apply_tree_expanded_state(&mut node.children);
            }
        }
    }

    pub(super) fn is_tree_node_expanded(&self, node_id: &str, cx: &App) -> bool {
        let tree = self.tree_state.read(cx);
        let id = SharedString::from(node_id.to_string());
        tree.index_of(&id)
            .and_then(|ix| tree.entry(ix))
            .is_some_and(|entry| entry.is_expanded())
    }

    pub(super) fn select_tree_node_without_rebuild(
        &mut self,
        node_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.suppress_tree_sync = true;
        self.tree_state.update(cx, |tree, cx| {
            let target = TreeItem::new(node_id.to_string(), "");
            tree.set_selected_item(Some(&target), cx);
        });
        // Sync last_observed_tree_selection to what TreeState actually holds so GPUI's deferred
        // `observe_in` callback never triggers a spurious navigation back to ProjectSummary.
        self.last_observed_tree_selection = self
            .tree_state
            .read(cx)
            .selected_item()
            .map(|item| item.id.to_string());
        self.suppress_tree_sync = false;
        cx.notify();
    }

    pub(super) fn sync_tree_selection_to_active_doc(&mut self, cx: &mut Context<Self>) {
        if self.show_history {
            self.schedule_history_refresh(HistoryRefreshReason::Navigation, cx);
        }
        if self.show_notes {
            self.refresh_notes_panel(cx);
        }
        let Some(selected_id) = self.find_tree_id_for_active_doc() else {
            return;
        };
        self.select_tree_node_without_rebuild(&selected_id, cx);
    }

    pub(super) fn on_tree_event(
        &mut self,
        _tree: &Entity<TreeState>,
        event: &TreeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, expanded) = match event {
            TreeEvent::Expanded(id) => (id.as_ref(), true),
            TreeEvent::Collapsed(id) => (id.as_ref(), false),
        };
        if let Some(key) = self.stable_tree_node_key(id) {
            self.tree_expanded_state.insert(key, expanded);
            self.schedule_session_save(window, cx);
        }
    }

    pub(super) fn on_tree_state_changed(
        &mut self,
        tree: Entity<TreeState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_tree_sync {
            return;
        }
        let selected_id = tree
            .read(cx)
            .selected_item()
            .map(|item| item.id.to_string());
        if selected_id == self.last_observed_tree_selection {
            return;
        }
        self.last_observed_tree_selection = selected_id.clone();
        if let Some(id) = selected_id {
            self.sync_focus_from_tree_selection(&id, window, cx);
        }
    }

    pub(super) fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        self.capture_tree_expanded_state(cx);
        let mut descriptors = self.model.build_tree_descriptors();
        self.node_meta = self.model.node_lookup.clone();
        self.apply_tree_expanded_state(&mut descriptors);
        let items: Vec<TreeItem> = descriptors.iter().map(descriptor_to_tree_item).collect();
        let selected_id = self.find_tree_id_for_active_doc();

        self.suppress_tree_sync = true;
        self.tree_state.update(cx, |tree, cx| {
            tree.set_items(items, cx);
            if let Some(id) = selected_id {
                let target = TreeItem::new(id, "");
                tree.set_selected_item(Some(&target), cx);
            }
        });
        // Match TreeState's actual post-update selection so the deferred observer never fires a
        // spurious tree-selection navigation (which would otherwise snap Glossary back to Summary).
        self.last_observed_tree_selection = self
            .tree_state
            .read(cx)
            .selected_item()
            .map(|item| item.id.to_string());
        self.suppress_tree_sync = false;
        cx.notify();
    }

    pub(super) fn find_tree_id_for_active_doc(&self) -> Option<String> {
        if let Some(active_ws_ix) = self.model.active_workspace_summary_ix {
            return self.node_meta.iter().find_map(|(id, kind)| {
                matches!(kind, TreeNodeKind::WorkspaceRoot { workspace_ix } if *workspace_ix == active_ws_ix)
                    .then(|| id.clone())
            });
        }
        let active_proj_ix = self.model.active_project_ix?;
        match self.model.active_doc()? {
            ActiveDocument::ProjectSummary => self.node_meta.iter().find_map(|(id, kind)| {
                matches!(kind, TreeNodeKind::ProjectRoot { project_ix } if *project_ix == active_proj_ix)
                    .then(|| id.clone())
            }),
            ActiveDocument::Source {
                path: active_file, ..
            } => {
                if active_file
                    .file_name()
                    .is_some_and(|n| n == "polyglot.toml")
                {
                    self.node_meta.iter().find_map(|(id, kind)| {
                        matches!(kind, TreeNodeKind::ProjectRoot { project_ix } if *project_ix == active_proj_ix)
                            .then(|| id.clone())
                    })
                } else {
                    self.node_meta.iter().find_map(|(id, kind)| match kind {
                        TreeNodeKind::SourceFile {
                            project_ix, path, ..
                        } if *project_ix == active_proj_ix && path == active_file => {
                            Some(id.clone())
                        }
                        _ => None,
                    })
                }
            }
            ActiveDocument::Glossary { glossary_id } => {
                let target_id = format!("glossary:{active_proj_ix}:{glossary_id}");
                if self.node_meta.contains_key(&target_id) {
                    Some(target_id)
                } else {
                    self.node_meta.iter().find_map(|(id, kind)| {
                        matches!(
                            kind,
                            TreeNodeKind::WorkspaceGlossaryItem { glossary_id: gid, .. }
                                if gid == glossary_id
                        )
                        .then(|| id.clone())
                    })
                }
            }
            ActiveDocument::Output {
                target_ix: active_target_ix,
                file_ix: active_file_ix,
            } => self.node_meta.iter().find_map(|(id, kind)| match kind {
                TreeNodeKind::OutputFile {
                    project_ix,
                    target_ix,
                    file_ix,
                } if *project_ix == active_proj_ix
                    && target_ix == active_target_ix
                    && file_ix == active_file_ix =>
                {
                    Some(id.clone())
                }
                _ => None,
            }),
        }
    }

    /// Switches the active project (and top tab bar) to `project_ix` without rebuilding or
    /// collapsing any other expanded projects in the tree view.
    pub(super) fn focus_project_from_tree(
        &mut self,
        project_ix: usize,
        load_active_doc: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.model.active_project_ix == Some(project_ix) {
            return false;
        }
        if self.model.select_project(project_ix).is_none() {
            return false;
        }
        if load_active_doc {
            let active_doc = self
                .model
                .projects
                .get(project_ix)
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
                    self.load_glossary_into_view(project_ix, &glossary_id, cx);
                }
                None => {}
            }
        }
        self.sync_project_summary_view(false, window, cx);
        self.sync_config_editor_readonly(cx);
        self.project_tabs_scroll.scroll_to_item(project_ix);
        self.rebuild_watchers(window, cx);
        if self.model.active_project().is_some_and(|p| {
            p.is_configured && p.report.is_none() && !self.is_project_ai_running(&p.config_path)
        }) {
            self.schedule_compile(project_ix, Duration::from_millis(10), window, cx);
        }
        true
    }

    /// Synchronizes active project focus, tabs, and editor content when the tree selection
    /// changes via keyboard navigation (`Up`/`Down`).
    pub(super) fn sync_focus_from_tree_selection(
        &mut self,
        node_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.node_meta.get(node_id).cloned() else {
            return;
        };
        match kind {
            TreeNodeKind::WorkspaceRoot { workspace_ix } => {
                let switched = self.model.active_workspace_summary_ix != Some(workspace_ix);
                self.model.set_active_workspace_summary(workspace_ix);
                self.sync_workspace_summary_view(workspace_ix, switched, window, cx);
            }
            TreeNodeKind::ProjectRoot { project_ix } => {
                self.model.clear_workspace_summary();
                let is_configured = self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.is_configured);
                let switched = self.focus_project_from_tree(project_ix, !is_configured, window, cx);
                if is_configured {
                    if let Some(proj) = self.model.projects.get_mut(project_ix) {
                        let key = canonical_config_key(&proj.config_path);
                        proj.set_active_project_summary();
                        self.pending_output_restore.remove(&key);
                    }
                    self.sync_project_summary_view(switched, window, cx);
                }
                self.persist_session(cx);
            }
            TreeNodeKind::SourceFile {
                project_ix,
                locale: _,
                path,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                let span = SpanInfo {
                    file: Some(path),
                    line: None,
                    column: None,
                    byte_range: None,
                };
                self.jump_to_span(&span, window, cx);
            }
            TreeNodeKind::OutputFile {
                project_ix,
                target_ix,
                file_ix,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.open_output_in_editor(target_ix, file_ix, window, cx);
                self.persist_session(cx);
            }
            TreeNodeKind::GlossaryItem {
                project_ix,
                glossary_id,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.open_glossary_document(project_ix, &glossary_id, cx);
            }
            TreeNodeKind::WorkspaceGlossaryItem {
                workspace_ix,
                glossary_id,
            } => {
                self.open_workspace_glossary_document(workspace_ix, &glossary_id, cx);
            }
            TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix } => {
                self.open_workspace_overview(workspace_ix, window, cx);
            }
            TreeNodeKind::LocaleFolder { project_ix, .. }
            | TreeNodeKind::SourceFolder { project_ix, .. }
            | TreeNodeKind::GlossariesRoot { project_ix }
            | TreeNodeKind::OutputRoot { project_ix }
            | TreeNodeKind::OutputGroup { project_ix, .. } => {
                if self.focus_project_from_tree(project_ix, true, window, cx) {
                    self.persist_session(cx);
                }
            }
        }
        self.sync_config_editor_readonly(cx);
        self.schedule_history_refresh(HistoryRefreshReason::Navigation, cx);
        self.refresh_notes_panel(cx);
        cx.notify();
    }

    /// Handles clicking a tree row. Preserves expansion state across all projects so multiple
    /// projects can remain expanded simultaneously, while focusing the clicked item's project
    fn should_intercept_tree_click_for_unsaved(
        &mut self,
        kind: &TreeNodeKind,
        node_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((ref dirty_path, _, _)) = self.pending_source_save else {
            return false;
        };
        if matches!(kind, TreeNodeKind::SourceFile { path, .. } if path == dirty_path) {
            return false;
        }
        if self.settings.auto_save_on_leave {
            self.save_active_source_file(window, cx);
            return false;
        }
        let id_owned = node_id.to_string();
        self.guard_unsaved_source_editor(window, cx, move |studio, window, cx| {
            let _ = studio.on_tree_item_activated(&id_owned, window, cx);
        });
        true
    }

    /// and keeping the top project tabs in sync.
    pub(super) fn on_tree_item_activated(
        &mut self,
        node_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(kind) = self.node_meta.get(node_id).cloned() else {
            return false;
        };
        if self.should_intercept_tree_click_for_unsaved(&kind, node_id, window, cx) {
            return true;
        }
        let mut stop_propagation = false;
        match kind {
            TreeNodeKind::WorkspaceRoot { workspace_ix } => {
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
                    self.last_observed_tree_selection = Some(node_id.to_string());
                    return false;
                }
                let already_expanded = self.is_tree_node_expanded(node_id, cx);
                let already_ws_summary =
                    self.model.active_workspace_summary_ix == Some(workspace_ix);
                self.editing_workspace_config = false;
                self.model.set_active_workspace_summary(workspace_ix);
                if !already_ws_summary {
                    self.sync_workspace_summary_view(workspace_ix, true, window, cx);
                    if already_expanded {
                        self.select_tree_node_without_rebuild(node_id, cx);
                        stop_propagation = true;
                    } else {
                        self.last_observed_tree_selection = Some(node_id.to_string());
                    }
                } else {
                    self.last_observed_tree_selection = Some(node_id.to_string());
                }
            }
            TreeNodeKind::ProjectRoot { project_ix } => {
                if self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.config_error.is_some())
                {
                    self.open_project_config_file(
                        project_ix,
                        Some(ConfigEditorMode::Toml),
                        window,
                        cx,
                    );
                    self.last_observed_tree_selection = Some(node_id.to_string());
                    self.persist_session(cx);
                    return false;
                }
                let already_expanded = self.is_tree_node_expanded(node_id, cx);
                let is_configured = self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.is_configured);
                let was_workspace_summary = self.model.is_viewing_workspace_summary();
                self.model.clear_workspace_summary();
                let switched = self.model.active_project_ix != Some(project_ix);
                let already_summary =
                    !was_workspace_summary && !switched && self.model.is_viewing_project_summary();
                if switched {
                    self.focus_project_from_tree(project_ix, !is_configured, window, cx);
                }
                if is_configured && let Some(proj) = self.model.projects.get_mut(project_ix) {
                    let key = canonical_config_key(&proj.config_path);
                    proj.set_active_project_summary();
                    self.pending_output_restore.remove(&key);
                }
                if switched || (is_configured && !already_summary) {
                    if is_configured {
                        self.sync_project_summary_view(switched, window, cx);
                    }
                    if already_expanded {
                        // Keep the project expanded when clicking it to focus / open summary;
                        // a subsequent click on the already-focused summary toggles collapse.
                        self.select_tree_node_without_rebuild(node_id, cx);
                        stop_propagation = true;
                    } else {
                        self.last_observed_tree_selection = Some(node_id.to_string());
                    }
                } else {
                    self.last_observed_tree_selection = Some(node_id.to_string());
                }
                self.persist_session(cx);
            }
            TreeNodeKind::SourceFile {
                project_ix,
                locale: _,
                path,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                let span = SpanInfo {
                    file: Some(path),
                    line: None,
                    column: None,
                    byte_range: None,
                };
                self.jump_to_span(&span, window, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
            }
            TreeNodeKind::OutputFile {
                project_ix,
                target_ix,
                file_ix,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.open_output_in_editor(target_ix, file_ix, window, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
                self.persist_session(cx);
            }
            TreeNodeKind::GlossaryItem {
                project_ix,
                glossary_id,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.open_glossary_document(project_ix, &glossary_id, cx);
            }
            TreeNodeKind::WorkspaceGlossaryItem {
                workspace_ix,
                glossary_id,
            } => {
                self.open_workspace_glossary_document(workspace_ix, &glossary_id, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
            }
            TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix } => {
                self.open_workspace_overview(workspace_ix, window, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
            }
            TreeNodeKind::LocaleFolder { project_ix, .. }
            | TreeNodeKind::SourceFolder { project_ix, .. }
            | TreeNodeKind::GlossariesRoot { project_ix }
            | TreeNodeKind::OutputRoot { project_ix }
            | TreeNodeKind::OutputGroup { project_ix, .. } => {
                if self.focus_project_from_tree(project_ix, true, window, cx) {
                    self.persist_session(cx);
                }
                self.last_observed_tree_selection = Some(node_id.to_string());
            }
        }
        self.sync_config_editor_readonly(cx);
        self.schedule_history_refresh(HistoryRefreshReason::Navigation, cx);
        self.refresh_notes_panel(cx);
        cx.notify();
        stop_propagation
    }

    pub(super) fn open_project_overview(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_ai_prompts = false;
        let is_configured = self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured);
        if !is_configured {
            return;
        }
        let switched = self.focus_project_from_tree(project_ix, false, window, cx);
        self.model.clear_workspace_summary();
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            proj.set_active_project_summary();
        }
        self.sync_project_summary_view(switched, window, cx);
        self.sync_tree_selection_to_active_doc(cx);
        self.persist_session(cx);
        cx.notify();
    }

    pub(super) fn open_project_config_file(
        &mut self,
        project_ix: usize,
        mode: Option<ConfigEditorMode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(config_path) = self
            .model
            .projects
            .get(project_ix)
            .map(|p| p.config_path.clone())
        else {
            return;
        };
        self.focus_project_from_tree(project_ix, false, window, cx);
        self.ensure_editor_visible(cx);
        self.load_file_into_editor(&config_path, window, cx);
        if let Some(mode) = mode {
            self.set_config_editor_mode(mode, window, cx);
        }
        self.sync_tree_selection_to_active_doc(cx);
        self.persist_session(cx);
        cx.notify();
    }

    pub(super) fn render_left_sidebar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity().clone();
        let view_ctx = cx.entity().clone();
        let watcher_paused = self.ai_session.is_watch_muted();

        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .when(watcher_paused, |col| {
                col.child(
                    h_flex()
                        .h(rems(crate::PANEL_TITLE_BAR_HEIGHT_REMS))
                        .px_2p5()
                        .border_b_1()
                        .border_color(cx.theme().warning.opacity(0.35))
                        .bg(cx.theme().warning.opacity(0.08))
                        .items_center()
                        .justify_between()
                        .gap_1p5()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Icon::new(IconName::Lock)
                                        .size_3()
                                        .text_color(cx.theme().warning),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().warning)
                                        .child(t(keys::STATUS_WATCHER_PAUSED)),
                                ),
                        )
                        .child(Spinner::new().xsmall().color(cx.theme().warning)),
                )
            })
            .child(if self.model.projects.is_empty() {
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::TREE_NO_PROJECT)),
                    )
                    .into_any_element()
            } else {
                div()
                    .id("sidebar-tree-wrap")
                    .accessibility_id("sidebar.tree")
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .p_1()
                    .child(
                        tree(&self.tree_state, move |ix, entry, selected, window, cx| {
                            let item_id = entry.item().id.to_string();
                            let item_label = entry.item().label.to_string();
                            let (
                                kind,
                                active_project_ix,
                                active_workspace_summary_ix,
                                is_missing_project,
                                has_config_error,
                                is_sandbox_node,
                                ext_row_ctx,
                            ) = {
                                let studio = view.read(cx);
                                let node_kind = studio.node_meta.get(&item_id).cloned();
                                let missing = matches!(
                                    node_kind,
                                    Some(TreeNodeKind::ProjectRoot { project_ix })
                                        if studio
                                            .model
                                            .projects
                                            .get(project_ix)
                                            .is_some_and(|p| p.is_missing)
                                );
                                let config_error = match node_kind {
                                    Some(TreeNodeKind::ProjectRoot { project_ix }) => studio
                                        .model
                                        .projects
                                        .get(project_ix)
                                        .is_some_and(|p| p.config_error.is_some()),
                                    Some(TreeNodeKind::WorkspaceRoot { workspace_ix }) => studio
                                        .model
                                        .workspaces
                                        .get(workspace_ix)
                                        .is_some_and(|w| w.config_error.is_some()),
                                    _ => false,
                                };
                                let is_sandbox = match node_kind {
                                    Some(TreeNodeKind::ProjectRoot { project_ix }) => studio
                                        .model
                                        .projects
                                        .get(project_ix)
                                        .is_some_and(|p| is_in_sandbox(&p.root_dir)),
                                    Some(TreeNodeKind::WorkspaceRoot { workspace_ix }) => studio
                                        .model
                                        .workspaces
                                        .get(workspace_ix)
                                        .is_some_and(|w| is_in_sandbox(&w.root_dir)),
                                    _ => false,
                                };
                                let row_ctx = build_sidebar_row_context_opt(
                                    &item_id,
                                    node_kind.as_ref(),
                                    &studio.model,
                                );
                                (
                                    node_kind,
                                    studio.model.active_project_ix,
                                    studio.model.active_workspace_summary_ix,
                                    missing,
                                    config_error,
                                    is_sandbox,
                                    row_ctx,
                                )
                            };
                            let ext_badge = ext_row_ctx.as_ref().and_then(|row_ctx| {
                                crate::extension::active_extension(cx)
                                    .render_sidebar_badge(row_ctx, window, cx)
                            });
                            let kind = kind.as_ref();
                            let is_workspace_root =
                                matches!(kind, Some(TreeNodeKind::WorkspaceRoot { .. }));
                            let is_active_scope = match kind {
                                Some(TreeNodeKind::WorkspaceRoot { workspace_ix }) => {
                                    active_workspace_summary_ix == Some(*workspace_ix)
                                }
                                Some(TreeNodeKind::ProjectRoot { project_ix }) => {
                                    active_workspace_summary_ix.is_none()
                                        && active_project_ix == Some(*project_ix)
                                }
                                _ => false,
                            };
                            let label_color = if selected || is_active_scope {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            };
                            let row_a11y_label = match kind {
                                Some(TreeNodeKind::WorkspaceRoot { .. }) => tf(
                                    keys::TOOLTIP_TREE_WORKSPACE,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::ProjectRoot { .. }) => tf(
                                    keys::TOOLTIP_TREE_PROJECT,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::LocaleFolder { locale, .. }) => tf(
                                    keys::TOOLTIP_TREE_LOCALE,
                                    &[("locale", locale.as_str().into())],
                                ),
                                Some(TreeNodeKind::SourceFolder { .. }) => tf(
                                    keys::TOOLTIP_TREE_SOURCE_FOLDER,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::SourceFile { .. }) => tf(
                                    keys::TOOLTIP_TREE_SOURCE_FILE,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(
                                    TreeNodeKind::GlossariesRoot { .. }
                                    | TreeNodeKind::WorkspaceGlossariesRoot { .. },
                                ) => t(keys::TREE_GLOSSARIES_ROOT),
                                Some(
                                    TreeNodeKind::GlossaryItem { .. }
                                    | TreeNodeKind::WorkspaceGlossaryItem { .. },
                                ) => item_label.clone(),
                                Some(TreeNodeKind::OutputRoot { .. }) => {
                                    t(keys::TOOLTIP_TREE_OUTPUT_ROOT)
                                }
                                Some(TreeNodeKind::OutputGroup { .. }) => tf(
                                    keys::TOOLTIP_TREE_OUTPUT_GROUP,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::OutputFile { .. }) => tf(
                                    keys::TOOLTIP_TREE_OUTPUT_FILE,
                                    &[("name", item_label.as_str().into())],
                                ),
                                None => item_label.clone(),
                            };
                            let icon = tree_node_icon(kind, entry.is_expanded());
                            let indent = px((entry.depth() as f32) * 14.0 + 6.0);
                            let view_handle = view.clone();
                            let clicked_id = item_id.clone();

                            ListItem::new(ix)
                                .accessibility_id(format!("sidebar.tree.item.{item_id}"))
                                .accessibility_label(row_a11y_label)
                                .h(px(26.))
                                .pl(indent)
                                .pr_1p5()
                                .selected(selected)
                                .on_click(move |_, window, cx| {
                                    Self::handle_tree_item_click(
                                        &view_handle,
                                        &clicked_id,
                                        window,
                                        cx,
                                    );
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .items_center()
                                        .gap_1p5()
                                        .child(Icon::new(icon).size_3p5().text_color(
                                            if is_workspace_root {
                                                cx.theme().primary
                                            } else {
                                                cx.theme().muted_foreground
                                            },
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_sm()
                                                .text_color(label_color)
                                                .when(is_workspace_root, |d| d.font_semibold())
                                                .truncate()
                                                .child(entry.item().label.clone()),
                                        )
                                        .when(is_sandbox_node, |row| {
                                            row.child(
                                                div()
                                                    .id(("tree-sandbox-badge", ix))
                                                    .test_support()
                                                    .accessibility_id(format!(
                                                        "sidebar.tree.item.{item_id}.sandbox"
                                                    ))
                                                    .tooltip(text_tooltip(t(
                                                        keys::TOOLTIP_TOOLBAR_SANDBOX,
                                                    )))
                                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                    .flex_shrink_0()
                                                    .child(
                                                        Icon::new(IconName::FlaskConical)
                                                            .size_3p5()
                                                            .text_color(cx.theme().warning),
                                                    ),
                                            )
                                        })
                                        .when(is_missing_project, |row| {
                                            row.child(
                                                div()
                                                    .id(("tree-missing-warn", ix))
                                                    .test_support()
                                                    .accessibility_id(format!(
                                                        "sidebar.tree.item.{item_id}.missing"
                                                    ))
                                                    .tooltip(text_tooltip(t(
                                                        keys::TOOLTIP_TREE_PROJECT_MISSING,
                                                    )))
                                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                    .flex_shrink_0()
                                                    .child(
                                                        Icon::new(IconName::TriangleAlert)
                                                            .size_3p5()
                                                            .text_color(cx.theme().warning),
                                                    ),
                                            )
                                        })
                                        .when(!is_missing_project && has_config_error, |row| {
                                            row.child(
                                                div()
                                                    .id(("tree-config-error-warn", ix))
                                                    .test_support()
                                                    .accessibility_id(format!(
                                                        "sidebar.tree.item.{item_id}.config-error"
                                                    ))
                                                    .tooltip(text_tooltip(t(
                                                        keys::TOOLTIP_TREE_CONFIG_ERROR,
                                                    )))
                                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                    .flex_shrink_0()
                                                    .child(
                                                        Icon::new(IconName::TriangleAlert)
                                                            .size_3p5()
                                                            .text_color(cx.theme().warning),
                                                    ),
                                            )
                                        })
                                        .when_some(ext_badge, |row, el| row.child(el)),
                                )
                        })
                        .context_menu(
                            move |_, entry, menu, window, cx| {
                                let item_id = entry.item().id.to_string();
                                build_tree_context_menu(
                                    view_ctx.clone(),
                                    &item_id,
                                    menu,
                                    window,
                                    cx,
                                )
                            },
                        ),
                    )
                    .into_any_element()
            })
            .when_some(self.render_sidebar_footer(window, cx), |col, el| {
                col.child(el)
            })
    }

    pub(super) fn render_sidebar_footer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match crate::extension::active_extension(cx).render_sidebar_footer(window, cx) {
            crate::extension::SidebarFooterSlot::Hidden => None,
            crate::extension::SidebarFooterSlot::Custom(el) => Some(el),
            crate::extension::SidebarFooterSlot::Default => {
                if crate::is_sidebar_cta_hidden() {
                    return None;
                }
                let label = t(keys::SIDEBAR_STATUS_UPGRADE_PRO);
                let tip = t(keys::TOOLTIP_SIDEBAR_UPGRADE_PRO);
                Some(
                    h_flex()
                        .id("sidebar-upgrade-pro")
                        .test_support()
                        .accessibility_id("sidebar.status-bar.upgrade-pro")
                        .aria_label(tip.clone())
                        .tooltip(text_tooltip(tip))
                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                        .px_3()
                        .py_1()
                        .min_h(px(26.))
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().tab_bar)
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .cursor_pointer()
                        .hover(|s| s.bg(cx.theme().list_hover))
                        .on_click(|_, _, cx| {
                            cx.open_url(crate::SIDEBAR_CTA_URL);
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(label),
                        )
                        .child(
                            Icon::new(IconName::ExternalLink)
                                .size_3()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .into_any_element(),
                )
            }
        }
    }

    pub(super) fn handle_tree_item_click(
        view: &Entity<Self>,
        clicked_id: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        let stop = view.update(cx, |studio, cx| {
            studio.on_tree_item_activated(clicked_id, window, cx)
        });
        if stop {
            cx.stop_propagation();
        }
    }
}
