use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_LAUNCH_TIP_INDEX: AtomicUsize = AtomicUsize::new(0);

const LAUNCH_TIPS: [(&str, &str); 5] = [
    (keys::COMMAND_PALETTE_TITLE, COMMAND_PALETTE_SHORTCUT),
    (keys::MENU_FIND_IN_PROJECTS, FOCUS_SEARCH_SHORTCUT),
    (keys::MENU_OPEN_PROJECT, OPEN_PROJECT_SHORTCUT),
    (keys::MENU_BUILD_ALL_TARGETS, BUILD_PROJECT_SHORTCUT),
    (keys::MENU_SETTINGS, OPEN_SETTINGS_SHORTCUT),
];

pub(super) fn next_launch_tip_index() -> usize {
    NEXT_LAUNCH_TIP_INDEX.fetch_add(1, Ordering::Relaxed) % LAUNCH_TIPS.len()
}

pub(super) enum SandboxChannelMsg {
    Progress(SandboxProgress),
    Done {
        result: anyhow::Result<PathBuf>,
        force_reset: bool,
    },
}

impl PolyglotStudio {
    pub(super) fn probe_sandbox_download_size(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if sandbox_exists() {
            return;
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Option<u64>>();
        let handle = self.tokio_rt.spawn(async move {
            let size = probe_sandbox_size().await;
            let _ = tx.send(size);
        });
        let abort_guard = AbortOnDrop(handle.abort_handle());
        self._sandbox_size_task = Some(cx.spawn_in(window, async move |this, cx| {
            let _abort_guard = abort_guard;
            if let Some(Some(bytes)) = rx.recv().await {
                let _ = this.update(cx, |studio, cx| {
                    studio.sandbox_download_bytes = Some(bytes);
                    cx.notify();
                });
            }
        }));
    }

    pub(super) fn open_or_download_sandbox(
        &mut self,
        force_reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_or_download_sandbox_spec(default_sandbox(), force_reset, window, cx);
    }

    pub(super) fn open_or_download_sandbox_spec(
        &mut self,
        spec: &'static SandboxSpec,
        force_reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sandbox_progress.is_busy() || self.archive_progress.is_busy() {
            return;
        }
        let dest_dir = match sandbox_project_dir(spec.id) {
            Ok(dir) => dir,
            Err(err) => {
                Self::open_error_dialog(
                    t(keys::DIALOG_SANDBOX_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
                return;
            }
        };

        if !force_reset && dest_dir.join("polyglot.toml").is_file() {
            if let Err(err) = self.open_project_path(&dest_dir, window, cx) {
                Self::open_error_dialog(
                    t(keys::DIALOG_SANDBOX_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
            }
            return;
        }

        let estimated_total = if spec.id == default_sandbox().id {
            self.sandbox_download_bytes
                .or(Some(spec.fallback_size_bytes))
        } else {
            Some(spec.fallback_size_bytes)
        };
        self.sandbox_progress = SandboxProgress::Downloading {
            downloaded: 0,
            total: estimated_total,
        };
        self.archive_progress = archive::ArchiveProgressState::Importing {
            is_sandbox: true,
            downloading: Some((0, estimated_total)),
            current: 0,
            total: 0,
            current_path: None,
        };
        cx.notify();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<SandboxChannelMsg>();
        let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<SandboxProgress>();
        let tx_fwd = tx.clone();
        let fwd_handle = self.tokio_rt.spawn(async move {
            while let Some(p) = prog_rx.recv().await {
                let _ = tx_fwd.send(SandboxChannelMsg::Progress(p));
            }
        });
        let dl_handle = self.tokio_rt.spawn(async move {
            let result = download_and_extract_sandbox_for(spec, dest_dir, prog_tx).await;
            let _ = tx.send(SandboxChannelMsg::Done {
                result,
                force_reset,
            });
        });
        let abort_fwd = AbortOnDrop(fwd_handle.abort_handle());
        let abort_dl = AbortOnDrop(dl_handle.abort_handle());

        self.sandbox_task = Some(cx.spawn_in(window, async move |this, cx| {
            let (_a1, _a2) = (abort_fwd, abort_dl);
            while let Some(msg) = rx.recv().await {
                let done = this
                    .update_in(cx, |studio, window, cx| {
                        studio.handle_sandbox_msg(msg, window, cx)
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }));
    }

    pub(super) fn apply_sandbox_progress(
        &mut self,
        progress: SandboxProgress,
        cx: &mut Context<Self>,
    ) {
        self.archive_progress = match progress {
            SandboxProgress::Idle => archive::ArchiveProgressState::Idle,
            SandboxProgress::Downloading { downloaded, total } => {
                archive::ArchiveProgressState::Importing {
                    is_sandbox: true,
                    downloading: Some((downloaded, total)),
                    current: 0,
                    total: 0,
                    current_path: None,
                }
            }
            SandboxProgress::Extracting { current, total } => {
                archive::ArchiveProgressState::Importing {
                    is_sandbox: true,
                    downloading: None,
                    current,
                    total,
                    current_path: None,
                }
            }
        };
        self.sandbox_progress = progress;
        cx.notify();
    }

    #[doc(hidden)]
    pub fn set_sandbox_progress_for_test(
        &mut self,
        progress: SandboxProgress,
        cx: &mut Context<Self>,
    ) {
        self.apply_sandbox_progress(progress, cx);
    }

    pub(super) fn handle_sandbox_msg(
        &mut self,
        msg: SandboxChannelMsg,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match msg {
            SandboxChannelMsg::Progress(progress) => {
                self.apply_sandbox_progress(progress, cx);
                false
            }
            SandboxChannelMsg::Done {
                result,
                force_reset,
            } => {
                self.handle_sandbox_ready(result, force_reset, window, cx);
                true
            }
        }
    }

    pub(super) fn close_loaded_items_under_root(
        &mut self,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(root));
        self.db_sync_task = None;
        self.db_sync_queue.retain(|job| {
            let job_canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(
                &job.root_dir,
            ));
            !job_canon.starts_with(&canon)
        });
        self.toolbar_search_task = None;
        self.close_overlay_without_focus(&OverlayId::ToolbarSearch);
        self.toolbar_search_rows.clear();
        self.toolbar_search_selected_ix = None;

        let ws_indices: Vec<usize> = self
            .model
            .workspaces
            .iter()
            .enumerate()
            .filter_map(|(ix, ws)| {
                let ws_canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(
                    &ws.root_dir,
                ));
                ws_canon.starts_with(&canon).then_some(ix)
            })
            .collect();
        for ws_ix in ws_indices.into_iter().rev() {
            self.close_workspace(ws_ix, window, cx);
        }
        let proj_indices: Vec<usize> = self
            .model
            .projects
            .iter()
            .enumerate()
            .filter_map(|(ix, proj)| {
                let p_canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(
                    &proj.root_dir,
                ));
                p_canon.starts_with(&canon).then_some(ix)
            })
            .collect();
        for proj_ix in proj_indices.into_iter().rev() {
            self.close_project_tab(proj_ix, window, cx);
        }

        if self.db_sync_queue.is_empty() {
            self.db_sync_progress = DbSyncProgress::default();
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

    pub(super) fn handle_sandbox_ready(
        &mut self,
        res: anyhow::Result<PathBuf>,
        force_reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sandbox_progress = SandboxProgress::Idle;
        self.archive_progress = archive::ArchiveProgressState::Idle;
        self.sandbox_task = None;
        match res {
            Ok(path) => {
                if force_reset {
                    self.close_loaded_items_under_root(&path, window, cx);
                    match self
                        .open_translation_store()
                        .and_then(|mut store| store.delete_workspace_data(&path))
                    {
                        Ok(report) => {
                            info!(
                                projects = report.projects_deleted,
                                glossaries = report.glossaries_deleted,
                                tm_segments = report.tm_segments_deleted,
                                search_docs = report.search_documents_deleted,
                                "purged SQLite data for reset sandbox"
                            );
                        }
                        Err(err) => {
                            warn!(error = %err, "failed to purge SQLite data while resetting sandbox");
                        }
                    }
                }
                if let Err(err) = self.open_project_path(&path, window, cx) {
                    Self::open_error_dialog(
                        t(keys::DIALOG_SANDBOX_ERROR_TITLE),
                        err.to_string(),
                        window,
                        cx,
                    );
                }
            }
            Err(err) => {
                Self::open_error_dialog(
                    t(keys::DIALOG_SANDBOX_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }

    pub(super) fn delete_sandbox_spec(
        &mut self,
        spec: &'static SandboxSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sandbox_progress.is_busy() || self.archive_progress.is_busy() {
            return;
        }
        let dest_dir = match sandbox_project_dir(spec.id) {
            Ok(dir) => dir,
            Err(err) => {
                Self::open_error_dialog(
                    t(keys::DIALOG_SANDBOX_DELETE_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
                return;
            }
        };
        self.delete_sandbox_at_dir(spec, dest_dir, window, cx);
    }

    pub(super) fn delete_sandbox_at_dir(
        &mut self,
        spec: &'static SandboxSpec,
        dest_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sandbox_progress.is_busy() || self.archive_progress.is_busy() {
            return;
        }

        self.close_loaded_items_under_root(&dest_dir, window, cx);
        match self
            .open_translation_store()
            .and_then(|mut store| store.delete_workspace_data(&dest_dir))
        {
            Ok(report) => {
                info!(
                    projects = report.projects_deleted,
                    glossaries = report.glossaries_deleted,
                    tm_segments = report.tm_segments_deleted,
                    search_docs = report.search_documents_deleted,
                    "purged SQLite data for deleted sandbox"
                );
            }
            Err(err) => {
                warn!(error = %err, "failed to purge SQLite data while deleting sandbox");
            }
        }

        if dest_dir.exists()
            && let Err(err) = std::fs::remove_dir_all(&dest_dir)
        {
            Self::open_error_dialog(
                t(keys::DIALOG_SANDBOX_DELETE_ERROR_TITLE),
                err.to_string(),
                window,
                cx,
            );
            return;
        }

        let canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(&dest_dir));
        let stale_recents: Vec<PathBuf> = self
            .settings
            .recent_projects
            .iter()
            .filter(|p| {
                PathBuf::from(polyglot_lib::storage::canonicalize_project_root(p))
                    .starts_with(&canon)
            })
            .cloned()
            .collect();
        if !stale_recents.is_empty() {
            for p in stale_recents {
                self.settings.remove_recent_project(&p);
            }
            let _ = self.settings.save();
            self.sync_app_menus(cx);
        }

        let title = t(spec.title_key);
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_SANDBOX_DELETED,
                &[("name", title.as_str().into())],
            )),
            cx,
        );
        cx.notify();
    }

    #[doc(hidden)]
    pub fn delete_sandbox_at_dir_for_test(
        &mut self,
        spec: &'static SandboxSpec,
        dest_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_sandbox_at_dir(spec, dest_dir, window, cx);
    }

    pub(super) fn render_empty_sandbox_row(
        &self,
        ix: usize,
        spec: &'static SandboxSpec,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = t(spec.title_key);
        let desc = t(spec.description_key);
        let open_label = t(keys::EDITOR_EMPTY_SANDBOX_OPEN_BTN);
        let open_tip = tf(
            keys::TOOLTIP_EMPTY_SANDBOX_OPEN_ITEM,
            &[("name", title.as_str().into())],
        );
        let view = cx.entity().clone();

        h_flex()
            .id(("empty-sandbox-row", ix))
            .accessibility_id(format!("editor.empty.sandbox.{}", spec.id))
            .aria_label(open_tip.clone())
            .tooltip(text_tooltip(open_tip.clone()))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().accent))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_or_download_sandbox_spec(spec, false, window, cx);
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(IconName::FlaskConical)
                            .size_3p5()
                            .flex_none()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(desc),
                            ),
                    ),
            )
            .child(
                Button::new(("empty-sandbox-open-btn", ix))
                    .accessibility_id(format!("editor.empty.sandbox.{}.open", spec.id))
                    .accessibility_label(open_tip)
                    .xsmall()
                    .secondary()
                    .label(open_label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_or_download_sandbox_spec(spec, false, window, cx);
                    })),
            )
            .context_menu(move |menu, _window, _cx| {
                let is_downloaded = sandbox_project_exists(spec.id);
                let v_del = view.clone();
                menu.item(
                    PopupMenuItem::new(t(keys::SANDBOX_CTX_DELETE))
                        .icon(IconName::Trash)
                        .danger()
                        .disabled(!is_downloaded)
                        .on_click(move |_, window, cx| {
                            v_del.update(cx, |s, cx| {
                                s.delete_sandbox_spec(spec, window, cx);
                            });
                        }),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_empty_sandbox_cta(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.sandbox_progress.is_busy() {
            return self.render_sandbox_progress_bar(cx);
        }

        v_flex()
            .w(px(380.))
            .max_w_full()
            .mt_3()
            .overflow_hidden()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.25))
            .child(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::EDITOR_EMPTY_SANDBOXES_HEADING)),
            )
            .child(
                v_flex().p_1p5().gap_0p5().children(
                    SANDBOXES
                        .iter()
                        .enumerate()
                        .map(|(ix, spec)| self.render_empty_sandbox_row(ix, spec, cx)),
                ),
            )
            .into_any_element()
    }

    pub(super) fn cancel_sandbox_download(&mut self, cx: &mut Context<Self>) {
        self.sandbox_task = None;
        self.sandbox_progress = SandboxProgress::Idle;
        self.archive_progress = archive::ArchiveProgressState::Idle;
        cx.notify();
    }

    pub(super) fn render_sandbox_progress_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let frac = self.sandbox_progress.fraction();
        let is_downloading = matches!(self.sandbox_progress, SandboxProgress::Downloading { .. });
        let label = match self.sandbox_progress {
            SandboxProgress::Downloading {
                downloaded,
                total: Some(total),
            } if total > 0 => {
                let pct = ((downloaded as f64 / total as f64) * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as u64;
                tf(
                    keys::EDITOR_EMPTY_SANDBOX_DOWNLOADING,
                    &[("percent", pct.to_string().into())],
                )
            }
            SandboxProgress::Downloading { .. } => {
                t(keys::EDITOR_EMPTY_SANDBOX_DOWNLOADING_INDETERMINATE)
            }
            SandboxProgress::Extracting { current, total } => tf(
                keys::EDITOR_EMPTY_SANDBOX_EXTRACTING,
                &[
                    ("current", current.to_string().into()),
                    ("total", total.to_string().into()),
                ],
            ),
            SandboxProgress::Idle => String::new(),
        };

        v_flex()
            .w(px(380.))
            .max_w_full()
            .mt_3()
            .gap_1p5()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(label),
                    )
                    .when(is_downloading, |row| {
                        row.child(with_tooltip(
                            "empty-sandbox-cancel-tip",
                            t(keys::TOOLTIP_EMPTY_SANDBOX_CANCEL),
                            Button::new("empty-sandbox-cancel-btn")
                                .accessibility_id("editor.empty.cancel-sandbox")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .xsmall()
                                .ghost()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_sandbox_download(cx);
                                })),
                        ))
                    }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(6.))
                    .overflow_hidden()
                    .rounded(px(3.))
                    .bg(cx.theme().secondary)
                    .child(
                        div()
                            .h_full()
                            .w(gpui_kit::relative(frac))
                            .rounded(px(3.))
                            .bg(cx.theme().primary),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_empty_recent_project_row(
        &self,
        ix: usize,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let display_path = abbreviate_home(&path);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| display_path.clone());
        let show_path = name != display_path;
        let recent_tip = tf(
            keys::TOOLTIP_EDITOR_EMPTY_RECENT,
            &[("path", display_path.as_str().into())],
        );

        h_flex()
            .id(("empty-recent-proj", ix))
            .accessibility_id(format!("editor.empty.recent.{ix}"))
            .aria_label(recent_tip.clone())
            .tooltip(text_tooltip(recent_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .w_full()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().accent))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.on_open_recent_project(&path, window, cx);
            }))
            .child(
                Icon::new(IconName::Folder)
                    .size_3()
                    .flex_none()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .flex_none()
                    .text_color(cx.theme().foreground)
                    .child(name),
            )
            .when(show_path, |row| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(display_path),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_launch_view(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let launch_extra = crate::extension::active_extension(cx).render_launch_extra(window, cx);
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(t(keys::EDITOR_EMPTY_HEADING)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(with_tooltip(
                        "empty-open-tip",
                        t(keys::TOOLTIP_EDITOR_EMPTY_OPEN),
                        Button::new("empty-open-btn")
                            .accessibility_id("editor.empty.open-project")
                            .small()
                            .text_xs()
                            .primary()
                            .icon(IconName::FolderOpen)
                            .label(t(keys::EDITOR_EMPTY_OPEN_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_open_project_click(window, cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "empty-new-tip",
                        t(keys::TOOLTIP_EDITOR_EMPTY_NEW),
                        Button::new("empty-new-btn")
                            .accessibility_id("editor.empty.new-project")
                            .small()
                            .text_xs()
                            .secondary()
                            .icon(IconName::FilePlus)
                            .label(t(keys::EDITOR_EMPTY_NEW_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_new_project_click(window, cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "empty-import-tip",
                        t(keys::TOOLTIP_EMPTY_IMPORT),
                        Button::new("empty-import-btn")
                            .accessibility_id("editor.empty.import-localizations")
                            .small()
                            .text_xs()
                            .secondary()
                            .icon(IconName::FolderOpen)
                            .label(t(keys::EDITOR_EMPTY_IMPORT_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_import_wizard(window, cx);
                            })),
                    )),
            )
            .when_some(launch_extra, |col, el| col.child(el))
            .when(!self.settings.recent_projects.is_empty(), |col| {
                let recents: Vec<PathBuf> = self
                    .settings
                    .recent_projects
                    .iter()
                    .take(5)
                    .cloned()
                    .collect();
                col.child(
                    v_flex()
                        .w(px(380.))
                        .max_w_full()
                        .mt_4()
                        .overflow_hidden()
                        .rounded(cx.theme().radius_lg)
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary.opacity(0.25))
                        .child(
                            div()
                                .w_full()
                                .px_3()
                                .py_2()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().muted_foreground)
                                .child(t(keys::EDITOR_EMPTY_RECENT_HEADING)),
                        )
                        .child(v_flex().p_1p5().gap_0p5().children(
                            recents.into_iter().enumerate().map(|(ix, path)| {
                                self.render_empty_recent_project_row(ix, path, cx)
                            }),
                        )),
                )
            })
            .child(self.render_empty_sandbox_cta(cx))
            .child(self.render_launch_tip(cx))
            .into_any_element()
    }

    pub(super) fn render_launch_tip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (label_key, shortcut) = LAUNCH_TIPS[self.screen.launch_tip_index() % LAUNCH_TIPS.len()];
        let label = t(label_key);
        let prefix = t(keys::LAUNCH_TIP_PREFIX);

        h_flex()
            .id("launch-tip")
            .test_support()
            .accessibility_id("launch.tip")
            .aria_label(format!("{prefix} {label}"))
            .w(px(380.))
            .max_w_full()
            .mt_3()
            .px_3()
            .py_1p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border.opacity(0.6))
            .bg(cx.theme().secondary.opacity(0.2))
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(prefix),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(label),
                    ),
            )
            .child(kbd_for_shortcut(shortcut))
    }
}
