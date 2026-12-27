use super::*;

#[derive(Clone, Debug)]
pub(super) struct DbSyncJob {
    pub(super) project_key: PathBuf,
    pub(super) project_name: String,
    pub(super) root_dir: PathBuf,
    pub(super) config: polyglot_lib::PolyglotConfig,
    pub(super) workspace_root: Option<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct DbSyncProgress {
    pub(super) active: bool,
    pub(super) completed: usize,
    pub(super) total: usize,
    pub(super) current_project: Option<String>,
}

pub(super) fn forward_watched_event(
    res: notify::Result<Event>,
    watched_dirs: &HashSet<PathBuf>,
    tx: &mpsc::UnboundedSender<PathBuf>,
) {
    let Ok(event) = res else {
        return;
    };
    if event.kind.is_access() {
        return;
    }
    for p in event.paths {
        let is_source_or_config = p
            .extension()
            .is_some_and(|e| e == "mf2" || e == "ftl" || e == "toml");
        let is_watched_glossary_json = p.extension().is_some_and(|e| e == "json")
            && p.parent().is_some_and(|dir| {
                watched_dirs.contains(dir)
                    || watched_dirs.contains(&canonical_path_best_effort(dir))
            });
        if is_source_or_config || is_watched_glossary_json || watched_dirs.contains(&p) {
            let _ = tx.send(p);
        }
    }
}

pub(super) fn run_workspace_glossary_sync_batch(
    db_path: Option<&Path>,
    targets: Vec<(PathBuf, PathBuf)>,
) -> Vec<(PathBuf, String)> {
    let Ok(mut store) = (match db_path {
        Some(path) => TranslationStore::open_at(path),
        None => TranslationStore::open_default(),
    }) else {
        return Vec::new();
    };
    let mut errs = Vec::new();
    for (ws_root, ws_dir) in targets {
        if let Ok(report) = store.sync_workspace_glossaries_from_disk(&ws_root, &ws_dir) {
            errs.extend(report.errors);
        }
    }
    errs
}

pub(super) fn workspace_glossaries_dir(ws_root: &Path, ws_config_path: &Path) -> PathBuf {
    if let Ok(polyglot_lib::PolyglotManifest::Workspace(ws)) =
        polyglot_lib::PolyglotManifest::load(ws_config_path)
    {
        return ws_root.join(ws.config.workspace.effective_glossaries_dir());
    }
    ws_root.join(polyglot_lib::DEFAULT_GLOSSARIES_DIR)
}

#[doc(hidden)]
pub fn db_watch_target_set(db_path: &Path) -> HashSet<PathBuf> {
    let mut targets = HashSet::new();
    targets.insert(db_path.to_path_buf());
    targets.insert(canonical_path_best_effort(db_path));
    if let Some(db_dir) = db_path.parent() {
        targets.insert(db_dir.to_path_buf());
        let canon_dir = canonical_path_best_effort(db_dir);
        targets.insert(canon_dir.clone());
        if let Some(file_name) = db_path.file_name() {
            targets.insert(canon_dir.join(file_name));
        }
        if let (Some(parent), Some(dir_name)) = (db_dir.parent(), db_dir.file_name()) {
            let parent_joined_dir = canonical_config_key(parent).join(dir_name);
            targets.insert(parent_joined_dir.clone());
            if let Some(file_name) = db_path.file_name() {
                targets.insert(parent_joined_dir.join(file_name));
            }
        }
    }
    targets
}

pub(super) fn register_db_watch_paths(watcher: &mut RecommendedWatcher, db_path: &Path) {
    let mut watched = HashSet::new();
    if let Some(db_dir) = db_path.parent() {
        if let Some(parent) = db_dir.parent()
            && parent.exists()
            && watched.insert(parent.to_path_buf())
        {
            let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
        }
        if db_dir.exists() && watched.insert(db_dir.to_path_buf()) {
            let _ = watcher.watch(db_dir, RecursiveMode::NonRecursive);
        }
    }
    if db_path.exists() && watched.insert(db_path.to_path_buf()) {
        let _ = watcher.watch(db_path, RecursiveMode::NonRecursive);
    }
}

#[doc(hidden)]
pub fn forward_db_watched_event(
    res: notify::Result<Event>,
    watched_targets: &HashSet<PathBuf>,
    tx: &mpsc::UnboundedSender<()>,
) {
    let Ok(event) = res else {
        return;
    };
    if event.kind.is_access() {
        return;
    }
    let relevant = event.paths.iter().any(|p| {
        watched_targets.contains(p) || watched_targets.contains(&canonical_path_best_effort(p))
    });
    if relevant {
        let _ = tx.send(());
    }
}

pub(super) fn collect_watcher_batch(
    first_path: PathBuf,
    rx: &mut mpsc::UnboundedReceiver<PathBuf>,
) -> Vec<PathBuf> {
    let mut batch = vec![first_path];
    while let Ok(p) = rx.try_recv() {
        if !batch.contains(&p) {
            batch.push(p);
        }
    }
    batch
}

impl PolyglotStudio {
    pub(super) fn rebuild_watchers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_persist_disabled() || self.model.projects.is_empty() {
            self._watcher = None;
            self.watch_task = None;
            return;
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<PathBuf>();

        let mut watched_dirs = HashSet::new();
        for proj in &self.model.projects {
            watched_dirs.insert(proj.root_dir.clone());
            watched_dirs.insert(canonical_config_key(&proj.root_dir));
            let proj_glossaries = proj
                .root_dir
                .join(proj.config.project.effective_glossaries_dir());
            watched_dirs.insert(proj_glossaries.clone());
            watched_dirs.insert(canonical_config_key(&proj_glossaries));
            if let Some(parent) = proj.root_dir.parent() {
                watched_dirs.insert(parent.to_path_buf());
                watched_dirs.insert(canonical_config_key(parent));
            }
        }
        for ws in &self.model.workspaces {
            watched_dirs.insert(ws.root_dir.clone());
            watched_dirs.insert(canonical_config_key(&ws.root_dir));
            let ws_glossaries = workspace_glossaries_dir(&ws.root_dir, &ws.config_path);
            watched_dirs.insert(ws_glossaries.clone());
            watched_dirs.insert(canonical_config_key(&ws_glossaries));
        }

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
            forward_watched_event(res, &watched_dirs, &tx);
        });

        match watcher_res {
            Ok(mut watcher) => {
                let mut watched_non_recursive = HashSet::new();
                for proj in &self.model.projects {
                    if let Some(parent) = proj.root_dir.parent()
                        && parent.exists()
                        && watched_non_recursive.insert(parent.to_path_buf())
                    {
                        let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
                    }
                    if proj.root_dir.exists() && watched_non_recursive.insert(proj.root_dir.clone())
                    {
                        let _ = watcher.watch(&proj.root_dir, RecursiveMode::NonRecursive);
                    }
                    if proj.is_missing {
                        continue;
                    }
                    let source_dir = proj.root_dir.join(&proj.config.project.source_dir);
                    if source_dir.exists() {
                        let _ = watcher.watch(&source_dir, RecursiveMode::Recursive);
                    }
                    let proj_glossaries = proj
                        .root_dir
                        .join(proj.config.project.effective_glossaries_dir());
                    if proj_glossaries.exists()
                        && watched_non_recursive.insert(proj_glossaries.clone())
                    {
                        let _ = watcher.watch(&proj_glossaries, RecursiveMode::NonRecursive);
                    }
                    if proj.config_path.exists() {
                        let _ = watcher.watch(&proj.config_path, RecursiveMode::NonRecursive);
                    }
                }
                for ws in &self.model.workspaces {
                    if ws.root_dir.exists() && watched_non_recursive.insert(ws.root_dir.clone()) {
                        let _ = watcher.watch(&ws.root_dir, RecursiveMode::NonRecursive);
                    }
                    let ws_glossaries = workspace_glossaries_dir(&ws.root_dir, &ws.config_path);
                    if ws_glossaries.exists() && watched_non_recursive.insert(ws_glossaries.clone())
                    {
                        let _ = watcher.watch(&ws_glossaries, RecursiveMode::NonRecursive);
                    }
                }
                self._watcher = Some(watcher);
            }
            Err(err) => {
                warn!(error = %err, "failed to initialize filesystem watcher");
                self._watcher = None;
                return;
            }
        }

        self.watch_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(first_path) = rx.recv().await {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let batch = collect_watcher_batch(first_path, &mut rx);

                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.handle_watched_paths_batch(batch, window, cx);
                });
            }
        }));
    }

    /// Checks all open projects on disk and marks any whose folder or `polyglot.toml` has
    /// disappeared as missing (pruning tree children, stopping AI/compiles, and updating views).
    pub fn check_missing_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.reconcile_missing_projects(window, cx)
    }

    pub(super) fn init_default_database_watcher(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_persist_disabled() {
            return;
        }
        let Ok(db_path) = polyglot_lib::default_db_path() else {
            return;
        };
        if !db_path.is_file()
            && let Err(err) = TranslationStore::open_at(&db_path)
        {
            warn!(
                error = %err,
                path = %db_path.display(),
                "failed to initialize local SQLite database on startup"
            );
        }
        self.watch_database_at(db_path, window, cx);
    }

    /// Starts watching the SQLite database file and its containing directory for deletion.
    pub fn watch_database_at(
        &mut self,
        db_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.db_known_present = db_path.is_file();
        self.db_path = Some(db_path);
        self.rebuild_db_watcher(window, cx);
    }

    pub(super) fn clear_db_sync_state(&mut self) {
        self.db_sync_queue.clear();
        self.db_sync_progress = DbSyncProgress::default();
        self.db_sync_task = None;
    }

    /// Schedules asynchronous background synchronization of one or more open projects into the
    /// local SQLite database so indexing never blocks the main UI thread.
    pub fn schedule_db_sync(
        &mut self,
        project_indices: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_database_missing() || (self.is_persist_disabled() && self.db_path.is_none()) {
            return;
        }
        let mut added = 0usize;
        for &proj_ix in project_indices {
            let Some(proj) = self.model.projects.get(proj_ix) else {
                continue;
            };
            if !proj.is_configured || proj.is_missing {
                continue;
            }
            let workspace_root = self
                .workspace_for_project(proj_ix)
                .and_then(|ws_ix| self.model.workspaces.get(ws_ix))
                .map(|ws| ws.root_dir.clone());
            let job = DbSyncJob {
                project_key: canonical_config_key(&proj.config_path),
                project_name: proj.config.project.name.clone(),
                root_dir: proj.root_dir.clone(),
                config: proj.config.clone(),
                workspace_root,
            };
            if let Some(existing) = self
                .db_sync_queue
                .iter_mut()
                .find(|q| q.project_key == job.project_key)
            {
                *existing = job;
            } else {
                self.db_sync_queue.push_back(job);
                added += 1;
            }
        }
        if added == 0 {
            return;
        }
        if self.db_sync_progress.active {
            self.db_sync_progress.total += added;
            cx.notify();
        } else {
            self.db_sync_progress = DbSyncProgress {
                active: true,
                completed: 0,
                total: self.db_sync_queue.len(),
                current_project: None,
            };
            self.pump_db_sync_queue(window, cx);
        }
    }

    pub(super) fn pump_db_sync_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_database_missing() {
            self.clear_db_sync_state();
            cx.notify();
            return;
        }
        let Some(job) = self.db_sync_queue.pop_front() else {
            self.db_sync_progress = DbSyncProgress::default();
            self.db_sync_task = None;
            self.refresh_tree(cx);
            self.glossary_view.update(cx, |view, cx| view.reload(cx));
            self.refresh_statuses_for_glossary_change(window, cx);
            self.invalidate_history_cache();
            self.schedule_history_refresh(HistoryRefreshReason::DataChanged, cx);
            self.refresh_notes_panel(cx);
            cx.notify();
            return;
        };
        self.db_sync_progress.current_project = Some(job.project_name.clone());
        cx.notify();

        let db_path = self.db_path.clone();
        self.db_sync_task = Some(cx.spawn_in(window, async move |this, cx| {
            let root_dir = job.root_dir;
            let config_path = job.project_key;
            let config = job.config;
            let workspace_root = job.workspace_root;
            let root_for_event = root_dir.clone();
            let res = cx
                .background_spawn(async move {
                    let mut store = match db_path.as_deref() {
                        Some(path) => TranslationStore::open_at(path),
                        None => TranslationStore::open_default(),
                    }?;
                    if let Some(ws_root) = workspace_root.as_deref() {
                        let ws_glossaries =
                            workspace_glossaries_dir(ws_root, &ws_root.join("polyglot.toml"));
                        let _ = store.sync_workspace_glossaries_from_disk(ws_root, &ws_glossaries);
                    }
                    store.sync_project_from_disk(&root_dir, &config)
                })
                .await;
            let sync_ok = match res {
                Ok(_) => true,
                Err(err) => {
                    warn!(error = %err, "background database sync failed");
                    false
                }
            };
            let _ = this.update_in(cx, |studio, window, cx| {
                if studio.is_database_missing() {
                    studio.clear_db_sync_state();
                    cx.notify();
                    return;
                }
                if sync_ok {
                    studio.emit_extension_event(
                        StudioEvent::LocalCommitRecorded {
                            root_dir: root_for_event,
                            config_path,
                        },
                        cx,
                    );
                }
                studio.db_sync_progress.completed += 1;
                studio.pump_db_sync_queue(window, cx);
            });
        }));
    }

    pub(super) fn rebuild_db_watcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_persist_disabled() {
            self._db_watcher = None;
            self.db_watch_task = None;
            return;
        }
        let Some(db_path) = self.db_path.clone() else {
            self._db_watcher = None;
            self.db_watch_task = None;
            return;
        };
        let (tx, mut rx) = mpsc::unbounded_channel::<()>();
        let watched_targets = db_watch_target_set(&db_path);

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
            forward_db_watched_event(res, &watched_targets, &tx);
        });

        match watcher_res {
            Ok(mut watcher) => {
                register_db_watch_paths(&mut watcher, &db_path);
                self._db_watcher = Some(watcher);
            }
            Err(err) => {
                warn!(error = %err, "failed to initialize database filesystem watcher");
                self._db_watcher = None;
                self.db_watch_task = None;
                return;
            }
        }

        self.db_watch_task = Some(cx.spawn_in(window, async move |this, cx| {
            while rx.recv().await.is_some() {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                while rx.try_recv().is_ok() {}

                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.handle_db_watcher_event(window, cx);
                });
            }
        }));
    }

    pub(super) fn handle_db_watcher_event(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reconcile_database_presence(window, cx) {
            self.invalidate_history_cache();
            self.schedule_history_refresh(HistoryRefreshReason::DataChanged, cx);
            self.refresh_notes_panel(cx);
        }
    }

    /// Checks whether the watched SQLite database has been deleted since it was last seen.
    ///
    /// When deletion is detected, closes all open projects from the UI views and overtakes the
    /// entire application window with the database-missing screen until the database is
    /// re-initialized.
    pub fn check_database_deleted(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.reconcile_database_presence(window, cx)
    }

    fn screen_after_db_recovery(&self) -> WindowScreen {
        if self.model.projects.is_empty() && self.model.workspaces.is_empty() {
            WindowScreen::Launch {
                tip_index: sandbox::next_launch_tip_index(),
            }
        } else {
            WindowScreen::Studio
        }
    }

    pub(super) fn reconcile_database_presence(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(db_path) = self.db_path.clone() else {
            return false;
        };
        if db_path.is_file() {
            if !self.db_known_present || self.is_database_missing() {
                let was_missing = self.is_database_missing();
                self.db_known_present = true;
                if was_missing {
                    let next = self.screen_after_db_recovery();
                    self.transition_screen(next, window, cx);
                }
                self.rebuild_db_watcher(window, cx);
                cx.notify();
            }
            return false;
        }
        if !self.db_known_present {
            return false;
        }
        self.db_known_present = false;
        warn!(
            path = %db_path.display(),
            "local SQLite database was deleted while the app was running"
        );
        window.close_dialog(cx);
        self.transition_screen(WindowScreen::DatabaseMissing { error: None }, window, cx);
        self.close_all_projects(window, cx);
        self.rebuild_db_watcher(window, cx);
        cx.notify();
        true
    }

    pub(super) fn reinitialize_database(
        &mut self,
        db_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match TranslationStore::open_at(db_path) {
            Ok(_store) => {
                self.db_known_present = true;
                let next = self.screen_after_db_recovery();
                self.transition_screen(next, window, cx);
                self.rebuild_db_watcher(window, cx);
                window.push_notification(t(keys::NOTIFICATION_DB_REINITIALIZED), cx);
            }
            Err(err) => {
                warn!(
                    error = %err,
                    path = %db_path.display(),
                    "failed to re-initialize local SQLite database"
                );
                self.transition_screen(
                    WindowScreen::DatabaseMissing {
                        error: Some(err.to_string()),
                    },
                    window,
                    cx,
                );
            }
        }
    }

    pub(super) fn render_database_missing_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        let db_path = self.db_path.clone();
        let error_msg = self.screen.database_missing_error().map(str::to_string);
        v_flex()
            .id("database-missing-screen")
            .test_support()
            .accessibility_id("database-missing.screen")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.close_current_window(window, cx);
            }))
            .on_action(|_: &MinimizeWindow, window, _| {
                window.minimize_window();
            })
            .on_action(|_: &ZoomWindow, window, _| {
                window.zoom_window();
            })
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(TitleBar::new().w_full())
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .child(
                        v_flex()
                            .max_w(px(460.))
                            .items_center()
                            .gap_4()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(px(40.))
                                    .text_color(cx.theme().warning),
                            )
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_center()
                                    .text_color(cx.theme().foreground)
                                    .child(t(keys::DIALOG_DB_DELETED_TITLE)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_center()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::DIALOG_DB_DELETED_BODY)),
                            )
                            .when_some(error_msg, |col, err| {
                                col.child(
                                    div()
                                        .w_full()
                                        .px_3()
                                        .py_2()
                                        .rounded(px(6.))
                                        .bg(cx.theme().danger.opacity(0.12))
                                        .border_1()
                                        .border_color(cx.theme().danger.opacity(0.4))
                                        .text_xs()
                                        .text_color(cx.theme().danger)
                                        .child(err),
                                )
                            })
                            .child(
                                h_flex().pt_2().gap_2().child(with_tooltip(
                                    "db-deleted-reinit-tip",
                                    t(keys::TOOLTIP_DIALOG_DB_DELETED_REINIT),
                                    Button::new("db-deleted-reinit-btn")
                                        .accessibility_id("database-missing.reinit")
                                        .accessibility_label(t(keys::DIALOG_DB_DELETED_REINIT_BTN))
                                        .primary()
                                        .label(t(keys::DIALOG_DB_DELETED_REINIT_BTN))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(path) = db_path.clone() {
                                                this.reinitialize_database(&path, window, cx);
                                            }
                                        })),
                                )),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn reconcile_missing_projects(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut newly_missing = Vec::new();
        let mut newly_restored = Vec::new();
        for (ix, proj) in self.model.projects.iter().enumerate() {
            let exists = proj.root_dir.exists() && proj.config_path.is_file();
            if !proj.is_missing && !exists {
                newly_missing.push((ix, canonical_config_key(&proj.config_path)));
            } else if proj.is_missing && exists {
                newly_restored.push(ix);
            }
        }
        if newly_missing.is_empty() && newly_restored.is_empty() {
            return false;
        }
        let mut stop_ai = false;
        let mut stop_msg_translate = false;
        for (ix, key) in &newly_missing {
            self.model.mark_project_missing(*ix);
            self.compile_tasks.remove(key);
            if self.ai_session.streaming && self.ai_session.active_target_keys.contains(key) {
                stop_ai = true;
            }
            if self.message_editor_translate_lock_key.as_ref() == Some(key) {
                stop_msg_translate = true;
            }
        }
        if stop_ai {
            self.finish_ai_session(true, window, cx);
        }
        if stop_msg_translate {
            self.cancel_background_message_translation(cx);
        }
        for &ix in &newly_restored {
            self.restore_reappeared_project(ix, window, cx);
        }
        self.refresh_tree(cx);
        self.rebuild_watchers(window, cx);
        if let Some(ws_ix) = self.model.active_workspace_summary_ix {
            self.sync_workspace_summary_view(ws_ix, false, window, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn restore_reappeared_project(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.reload_project(project_ix).is_err() {
            return;
        }
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            if proj.is_configured {
                proj.set_active_project_summary();
            } else {
                let cfg = proj.config_path.clone();
                proj.set_active_source(cfg, None);
            }
        }
        if self.model.active_project_ix == Some(project_ix)
            && self.model.active_workspace_summary_ix.is_none()
        {
            self.activate_project_ui_with_tree(project_ix, false, window, cx);
        }
        self.schedule_compile(project_ix, Duration::from_millis(20), window, cx);
        self.schedule_db_sync(&[project_ix], window, cx);
    }

    pub(super) fn handle_watched_paths_batch(
        &mut self,
        batch: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reconcile_missing_projects(window, cx);
        let mut projects_to_compile = Vec::new();
        let mut workspace_glossary_syncs: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut need_watcher_rebuild = false;
        for changed_path in batch {
            self.collect_workspace_glossary_watch_hit(
                &changed_path,
                &mut workspace_glossary_syncs,
                &mut need_watcher_rebuild,
            );
            let Some(proj_ix) = self.handle_watched_path_change(&changed_path, window, cx) else {
                continue;
            };
            if !projects_to_compile.contains(&proj_ix) {
                projects_to_compile.push(proj_ix);
            }
        }
        if need_watcher_rebuild {
            self.rebuild_watchers(window, cx);
        }
        if !workspace_glossary_syncs.is_empty() {
            self.sync_workspace_glossaries_async(workspace_glossary_syncs, window, cx);
        }
        self.schedule_db_sync(&projects_to_compile, window, cx);
        for proj_ix in projects_to_compile {
            self.schedule_compile(proj_ix, Duration::from_millis(20), window, cx);
        }
    }

    pub(super) fn collect_workspace_glossary_watch_hit(
        &self,
        changed_path: &Path,
        syncs: &mut Vec<(PathBuf, PathBuf)>,
        need_watcher_rebuild: &mut bool,
    ) {
        let canon_changed = canonical_path_best_effort(changed_path);
        for ws in &self.model.workspaces {
            let ws_glossaries = workspace_glossaries_dir(&ws.root_dir, &ws.config_path);
            let canon_dir = canonical_path_best_effort(&ws_glossaries);
            if canon_changed == canon_dir || canon_changed.starts_with(&canon_dir) {
                if canon_changed == canon_dir {
                    *need_watcher_rebuild = true;
                }
                if !syncs.iter().any(|(root, _)| root == &ws.root_dir) {
                    syncs.push((ws.root_dir.clone(), ws_glossaries));
                }
            }
        }
    }

    pub(super) fn sync_workspace_glossaries_async(
        &mut self,
        targets: Vec<(PathBuf, PathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_database_missing() || (self.is_persist_disabled() && self.db_path.is_none()) {
            return;
        }
        let db_path = self.db_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let errors = cx
                .background_spawn(async move {
                    run_workspace_glossary_sync_batch(db_path.as_deref(), targets)
                })
                .await;
            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_workspace_glossary_sync(errors, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn finish_workspace_glossary_sync(
        &mut self,
        errors: Vec<(PathBuf, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (path, err) in errors {
            warn!(path = %path.display(), error = %err, "glossary sync error");
        }
        self.refresh_tree(cx);
        self.glossary_view.update(cx, |view, cx| view.reload(cx));
        self.refresh_statuses_for_glossary_change(window, cx);
        cx.notify();
    }

    pub(super) fn handle_watched_path_change(
        &mut self,
        changed_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        if let Some((saved_path, saved_at)) = &self.last_self_save
            && saved_path == changed_path
            && saved_at.elapsed() < Duration::from_millis(600)
        {
            return None;
        }
        let proj_ix = self
            .model
            .projects
            .iter()
            .position(|p| changed_path.starts_with(&p.root_dir))?;
        let cfg_path = self.model.projects.get(proj_ix)?.config_path.clone();
        // Ignore events belonging to any project currently under AI control
        // (or inside its short post-turn FSEvents grace window).
        if self.is_project_watch_muted(&cfg_path) {
            return None;
        }
        let is_active_file = self
            .model
            .projects
            .get(proj_ix)
            .and_then(|p| p.active_file.as_deref())
            == Some(changed_path);
        if is_active_file
            && self.model.active_project_ix == Some(proj_ix)
            && !self.model.is_viewing_output()
        {
            self.load_file_into_editor(changed_path, window, cx);
        }
        let _ = self.model.reload_project(proj_ix);
        self.refresh_tree(cx);
        Some(proj_ix)
    }
}
