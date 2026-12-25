use super::*;

/// Live progress state for modal archive export, archive import and sandbox download/import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum ArchiveProgressState {
    #[default]
    Idle,
    Exporting {
        current: usize,
        total: usize,
        current_path: Option<String>,
    },
    Importing {
        is_sandbox: bool,
        downloading: Option<(u64, Option<u64>)>,
        current: usize,
        total: usize,
        current_path: Option<String>,
    },
}

impl ArchiveProgressState {
    pub(super) fn is_busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    fn fraction(&self) -> f32 {
        match *self {
            Self::Idle => 0.0,
            Self::Exporting { current, total, .. } => {
                if total > 0 {
                    (current as f32 / total as f32).clamp(0.0, 1.0)
                } else {
                    0.15
                }
            }
            Self::Importing {
                downloading: Some((downloaded, total)),
                ..
            } => match total {
                Some(t) if t > 0 => ((downloaded as f32 / t as f32).clamp(0.0, 1.0)) * 0.70,
                _ => 0.25,
            },
            Self::Importing {
                is_sandbox,
                downloading: None,
                current,
                total,
                ..
            } => {
                let ratio = if total > 0 {
                    (current as f32 / total as f32).clamp(0.0, 1.0)
                } else {
                    0.15
                };
                if is_sandbox {
                    0.70 + ratio * 0.30
                } else {
                    ratio
                }
            }
        }
    }
}

enum ArchiveExportMsg {
    Progress(polyglot_lib::ArchiveProgress),
    Done(Result<polyglot_lib::ArchiveExportReport, polyglot_lib::PolyglotError>),
}

enum ArchiveImportMsg {
    Progress(polyglot_lib::ArchiveProgress),
    Done(Result<polyglot_lib::ArchiveImportReport, polyglot_lib::PolyglotError>),
}

fn suggested_archive_filename(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    let base = if trimmed.is_empty() {
        "polyglot-archive"
    } else {
        trimmed
    };
    format!("{base}.zip")
}

fn resolve_import_destination(chosen_dir: &Path, archive_path: &Path) -> PathBuf {
    let is_empty = std::fs::read_dir(chosen_dir)
        .map(|mut it| it.next().is_none())
        .unwrap_or(false);
    if is_empty {
        return chosen_dir.to_path_buf();
    }
    let stem = archive_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("polyglot-archive");
    chosen_dir.join(stem)
}

impl PolyglotStudio {
    fn active_archive_export_source(&self) -> Option<(PathBuf, String)> {
        if let Some(ws_ix) = self.model.active_workspace_summary_ix
            && let Some(ws) = self.model.workspaces.get(ws_ix)
        {
            return Some((ws.config_path.clone(), ws.name.clone()));
        }
        if let Some(proj) = self.model.active_project() {
            if let Some(ws) = self
                .model
                .workspaces
                .iter()
                .find(|w| w.member_config_paths.contains(&proj.config_path))
            {
                return Some((ws.config_path.clone(), ws.name.clone()));
            }
            return Some((proj.config_path.clone(), proj.config.project.name.clone()));
        }
        if let Some(ws) = self.model.workspaces.first() {
            return Some((ws.config_path.clone(), ws.name.clone()));
        }
        None
    }

    /// Prompts the user for a destination `.zip` path and exports the active project or workspace
    /// (manifests, source messages, documents and glossaries — never target outputs).
    pub fn on_export_archive_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.archive_progress.is_busy() {
            return;
        }
        let Some((config_path, display_name)) = self.active_archive_export_source() else {
            return;
        };
        let default_dir = config_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = suggested_archive_filename(&display_name);
        let receiver = cx.prompt_for_new_path(&default_dir, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut out_path))) = receiver.await else {
                return;
            };
            if out_path.extension().and_then(|e| e.to_str()) != Some("zip") {
                out_path.set_extension("zip");
            }
            let _ = this.update_in(cx, |studio, window, cx| {
                studio.start_export_archive(config_path, out_path, window, cx);
            });
        })
        .detach();
    }

    /// Starts exporting `config_path` into `output_zip` on a background thread with modal progress.
    pub fn start_export_archive(
        &mut self,
        config_path: PathBuf,
        output_zip: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.archive_progress.is_busy() {
            return;
        }
        self.archive_progress = ArchiveProgressState::Exporting {
            current: 0,
            total: 0,
            current_path: None,
        };
        cx.notify();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ArchiveExportMsg>();
        let tx_prog = tx.clone();
        let handle = self.tokio_rt.spawn_blocking(move || {
            let result = polyglot_lib::export_archive(&config_path, &output_zip, |p| {
                let _ = tx_prog.send(ArchiveExportMsg::Progress(p));
            });
            let _ = tx.send(ArchiveExportMsg::Done(result));
        });
        let abort_guard = AbortOnDrop(handle.abort_handle());

        self.archive_task = Some(cx.spawn_in(window, async move |this, cx| {
            let _guard = abort_guard;
            while let Some(msg) = rx.recv().await {
                let done = this
                    .update_in(cx, |studio, window, cx| match msg {
                        ArchiveExportMsg::Progress(p) => {
                            studio.archive_progress = ArchiveProgressState::Exporting {
                                current: p.current,
                                total: p.total,
                                current_path: p.current_path,
                            };
                            cx.notify();
                            false
                        }
                        ArchiveExportMsg::Done(res) => {
                            studio.archive_progress = ArchiveProgressState::Idle;
                            studio.archive_task = None;
                            studio.finish_archive_export(res, window, cx);
                            true
                        }
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }));
    }

    fn finish_archive_export(
        &mut self,
        res: Result<polyglot_lib::ArchiveExportReport, polyglot_lib::PolyglotError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match res {
            Ok(report) => {
                window.push_notification(
                    Notification::success(tf(
                        keys::NOTIFICATION_ARCHIVE_EXPORTED,
                        &[
                            ("files", (report.files_exported as i64).into()),
                            ("path", report.output_path.display().to_string().into()),
                        ],
                    )),
                    cx,
                );
            }
            Err(err) => {
                Self::open_error_dialog(
                    t(keys::DIALOG_ARCHIVE_EXPORT_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }

    /// Prompts the user to select a Polyglot `.zip` archive and destination folder, extracts it
    /// with a modal progress overlay and opens the imported project or workspace.
    pub fn on_import_archive_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.archive_progress.is_busy() {
            return;
        }
        let zip_rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = zip_rx.await else {
                return;
            };
            let Some(archive_path) = paths.into_iter().next() else {
                return;
            };
            let dir_rx = this.update_in(cx, |_studio, _window, cx| {
                cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: None,
                })
            });
            let Ok(dir_rx) = dir_rx else {
                return;
            };
            let Ok(Ok(Some(dirs))) = dir_rx.await else {
                return;
            };
            let Some(chosen_dir) = dirs.into_iter().next() else {
                return;
            };
            let dest_dir = resolve_import_destination(&chosen_dir, &archive_path);
            let _ = this.update_in(cx, |studio, window, cx| {
                studio.start_import_archive(archive_path, dest_dir, false, window, cx);
            });
        })
        .detach();
    }

    /// Starts importing `archive_path` into `dest_dir` on a background thread with modal progress.
    pub fn start_import_archive(
        &mut self,
        archive_path: PathBuf,
        dest_dir: PathBuf,
        overwrite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.archive_progress.is_busy() {
            return;
        }
        self.archive_progress = ArchiveProgressState::Importing {
            is_sandbox: false,
            downloading: None,
            current: 0,
            total: 0,
            current_path: None,
        };
        cx.notify();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ArchiveImportMsg>();
        let tx_prog = tx.clone();
        let handle = self.tokio_rt.spawn_blocking(move || {
            let result =
                polyglot_lib::import_archive_from_path(&archive_path, &dest_dir, overwrite, |p| {
                    let _ = tx_prog.send(ArchiveImportMsg::Progress(p));
                });
            let _ = tx.send(ArchiveImportMsg::Done(result));
        });
        let abort_guard = AbortOnDrop(handle.abort_handle());

        self.archive_task = Some(cx.spawn_in(window, async move |this, cx| {
            let _guard = abort_guard;
            while let Some(msg) = rx.recv().await {
                let done = this
                    .update_in(cx, |studio, window, cx| match msg {
                        ArchiveImportMsg::Progress(p) => {
                            studio.archive_progress = ArchiveProgressState::Importing {
                                is_sandbox: false,
                                downloading: None,
                                current: p.current,
                                total: p.total,
                                current_path: p.current_path,
                            };
                            cx.notify();
                            false
                        }
                        ArchiveImportMsg::Done(res) => {
                            studio.archive_progress = ArchiveProgressState::Idle;
                            studio.archive_task = None;
                            studio.finish_archive_import(res, window, cx);
                            true
                        }
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }));
    }

    fn finish_archive_import(
        &mut self,
        res: Result<polyglot_lib::ArchiveImportReport, polyglot_lib::PolyglotError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match res {
            Ok(report) => {
                if let Err(err) = self.open_project_path(&report.dest_dir, window, cx) {
                    Self::open_error_dialog(
                        t(keys::DIALOG_ARCHIVE_IMPORT_ERROR_TITLE),
                        err.to_string(),
                        window,
                        cx,
                    );
                } else {
                    window.push_notification(
                        Notification::success(tf(
                            keys::NOTIFICATION_ARCHIVE_IMPORTED,
                            &[
                                ("files", (report.files_extracted as i64).into()),
                                ("path", report.dest_dir.display().to_string().into()),
                            ],
                        )),
                        cx,
                    );
                }
            }
            Err(err) => {
                Self::open_error_dialog(
                    t(keys::DIALOG_ARCHIVE_IMPORT_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }

    /// Returns whether an archive export, archive import or sandbox download is currently active.
    pub fn is_archive_operation_busy(&self) -> bool {
        self.archive_progress.is_busy()
    }

    pub(super) fn render_archive_progress_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.archive_progress.is_busy() {
            return None;
        }
        if matches!(
            self.archive_progress,
            ArchiveProgressState::Importing {
                is_sandbox: true,
                ..
            }
        ) && self.is_launch_view_visible()
        {
            return None;
        }
        let frac = self.archive_progress.fraction();
        let (title, detail, can_cancel_sandbox) = match &self.archive_progress {
            ArchiveProgressState::Idle => return None,
            ArchiveProgressState::Exporting {
                current,
                total,
                current_path,
            } => {
                let status = if *total > 0 {
                    tf(
                        keys::MODAL_ARCHIVE_PROGRESS_FILES,
                        &[
                            ("current", (*current as i64).into()),
                            ("total", (*total as i64).into()),
                        ],
                    )
                } else {
                    t(keys::MODAL_ARCHIVE_PREPARING)
                };
                (
                    t(keys::MODAL_ARCHIVE_EXPORT_TITLE),
                    current_path
                        .as_deref()
                        .map(|p| format!("{status} — {p}"))
                        .unwrap_or(status),
                    false,
                )
            }
            ArchiveProgressState::Importing {
                is_sandbox,
                downloading: Some((downloaded, total)),
                ..
            } => {
                let status = match total {
                    Some(t_bytes) if *t_bytes > 0 => {
                        let pct = ((*downloaded as f64 / *t_bytes as f64) * 100.0)
                            .round()
                            .clamp(0.0, 100.0) as u64;
                        tf(
                            keys::EDITOR_EMPTY_SANDBOX_DOWNLOADING,
                            &[("percent", pct.to_string().into())],
                        )
                    }
                    _ => t(keys::EDITOR_EMPTY_SANDBOX_DOWNLOADING_INDETERMINATE),
                };
                (t(keys::MODAL_ARCHIVE_IMPORT_TITLE), status, *is_sandbox)
            }
            ArchiveProgressState::Importing {
                current,
                total,
                current_path,
                ..
            } => {
                let status = if *total > 0 {
                    tf(
                        keys::MODAL_ARCHIVE_PROGRESS_FILES,
                        &[
                            ("current", (*current as i64).into()),
                            ("total", (*total as i64).into()),
                        ],
                    )
                } else {
                    t(keys::MODAL_ARCHIVE_PREPARING)
                };
                (
                    t(keys::MODAL_ARCHIVE_IMPORT_TITLE),
                    current_path
                        .as_deref()
                        .map(|p| format!("{status} — {p}"))
                        .unwrap_or(status),
                    false,
                )
            }
        };

        let bar_pct = (frac * 100.0).clamp(4.0, 100.0);

        Some(
            div()
                .id("archive-progress-overlay")
                .test_support()
                .accessibility_id("modal.archive-progress")
                .absolute()
                .inset_0()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.45))
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_mouse_down(gpui_kit::MouseButton::Right, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_scroll(|_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    v_flex()
                        .w(px(420.))
                        .max_w_full()
                        .p_5()
                        .gap_3()
                        .rounded(cx.theme().radius_lg)
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .shadow_lg()
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            Icon::new(IconName::LoaderCircle)
                                                .small()
                                                .text_color(cx.theme().primary),
                                        )
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child(title),
                                        ),
                                )
                                .when(can_cancel_sandbox, |row| {
                                    row.child(with_tooltip(
                                        "archive-modal-cancel-tip",
                                        t(keys::TOOLTIP_EMPTY_SANDBOX_CANCEL),
                                        Button::new("archive-modal-cancel-btn")
                                            .accessibility_id("modal.archive-progress.cancel")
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
                                        .w(gpui_kit::relative(bar_pct / 100.0))
                                        .rounded(px(3.))
                                        .bg(cx.theme().primary),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(detail),
                        ),
                )
                .into_any_element(),
        )
    }
}
