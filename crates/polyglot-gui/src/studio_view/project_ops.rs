use super::*;

pub(super) type BatchCompileResult = (
    PathBuf,
    anyhow::Result<(polyglot_lib::PolyglotConfig, polyglot_lib::BuildReport)>,
);

pub(super) fn compile_projects_batch(
    rt: &tokio::runtime::Runtime,
    targets: Vec<(PathBuf, PathBuf)>,
    scope: CompileScope,
) -> Vec<BatchCompileResult> {
    rt.block_on(async move {
        let futs = targets.into_iter().map(|(key, config_path)| async move {
            let res = compile_and_write_for_scope_async(config_path, scope, true).await;
            (key, res)
        });
        futures::future::join_all(futs).await
    })
}

#[doc(hidden)]
pub fn format_compile_duration(elapsed: Duration) -> String {
    let ms = elapsed.as_millis();
    if ms < 1_000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", elapsed.as_secs_f64())
    }
}

#[doc(hidden)]
pub fn format_build_notification_summary(
    project_count: usize,
    error_count: usize,
    warning_count: usize,
    elapsed: Duration,
) -> String {
    let projects = tf(
        keys::NOTIFICATION_BUILD_PROJECTS,
        &[("count", project_count.into())],
    );
    let errors = tf(
        keys::DIAGNOSTICS_ERROR_COUNT,
        &[("count", error_count.into())],
    );
    let warnings = tf(keys::STATUS_WARNINGS, &[("count", warning_count.into())]);
    let duration = format_compile_duration(elapsed);
    tf(
        keys::NOTIFICATION_BUILD_SUMMARY,
        &[
            ("projects", projects.as_str().into()),
            ("errors", errors.as_str().into()),
            ("warnings", warnings.as_str().into()),
            ("duration", duration.as_str().into()),
        ],
    )
}

pub(super) struct FormatFilesBatchOutcome {
    pub(super) formatted_files: HashSet<PathBuf>,
    pub(super) skipped_count: usize,
}

pub(super) fn format_projects_batch(
    targets: Vec<(PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Result<FormatFilesBatchOutcome, String> {
    let mut outcome = FormatFilesBatchOutcome {
        formatted_files: HashSet::new(),
        skipped_count: 0,
    };
    for (root_dir, config) in targets {
        let report =
            polyglot_lib::format_project_files(&root_dir, &config).map_err(|e| e.to_string())?;
        outcome.formatted_files.extend(report.formatted_files);
        outcome.skipped_count += report.skipped_files.len();
    }
    Ok(outcome)
}

pub(super) fn collect_extra_key_samples<'a>(
    summaries: impl IntoIterator<Item = &'a polyglot_lib::ProjectStatusSummary>,
    limit: usize,
) -> Vec<String> {
    let mut samples = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for summary in summaries {
        for extra in &summary.extra_items {
            if seen.insert(extra.key.as_str()) {
                samples.push(extra.key.clone());
                if samples.len() >= limit {
                    return samples;
                }
            }
        }
    }
    samples
}

pub(super) struct RemoveStaleKeysBatchOutcome {
    pub(super) deleted_keys: usize,
    pub(super) affected_locales: HashSet<String>,
    pub(super) written_files: HashSet<PathBuf>,
    pub(super) modified_project_keys: Vec<PathBuf>,
    pub(super) updated_statuses: Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)>,
}

pub(super) fn remove_stale_keys_batch(
    targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Result<RemoveStaleKeysBatchOutcome, String> {
    let mut store = TranslationStore::open_default().map_err(|e| e.to_string())?;
    let mut outcome = RemoveStaleKeysBatchOutcome {
        deleted_keys: 0,
        affected_locales: HashSet::new(),
        written_files: HashSet::new(),
        modified_project_keys: Vec::new(),
        updated_statuses: Vec::with_capacity(targets.len()),
    };

    for (key, root_dir, config) in targets {
        let report = store
            .remove_stale_keys(&root_dir, &config)
            .map_err(|e| e.to_string())?;
        if report.deleted_keys > 0 {
            outcome.deleted_keys += report.deleted_keys;
            outcome.affected_locales.extend(report.affected_locales);
            outcome.written_files.extend(report.written_files);
            outcome.modified_project_keys.push(key.clone());
        }
        if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
            let status = glossary::compute_status_with_store(Some(&store), &root_dir, &catalog);
            outcome.updated_statuses.push((key, status));
        }
    }

    Ok(outcome)
}

pub(super) struct SyncKeysBatchOutcome {
    pub(super) added_keys: usize,
    pub(super) deleted_keys: usize,
    pub(super) affected_locales: HashSet<String>,
    pub(super) written_files: HashSet<PathBuf>,
    pub(super) modified_project_keys: Vec<PathBuf>,
    pub(super) updated_statuses: Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)>,
}

pub(super) fn sync_missing_keys_batch(
    targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Result<SyncKeysBatchOutcome, String> {
    let mut store = TranslationStore::open_default().map_err(|e| e.to_string())?;
    let mut outcome = SyncKeysBatchOutcome {
        added_keys: 0,
        deleted_keys: 0,
        affected_locales: HashSet::new(),
        written_files: HashSet::new(),
        modified_project_keys: Vec::new(),
        updated_statuses: Vec::with_capacity(targets.len()),
    };

    for (key, root_dir, config) in targets {
        let report = store
            .sync_target_keys(&root_dir, &config)
            .map_err(|e| e.to_string())?;
        if report.added_keys > 0 || report.deleted_keys > 0 {
            outcome.added_keys += report.added_keys;
            outcome.deleted_keys += report.deleted_keys;
            outcome.affected_locales.extend(report.affected_locales);
            outcome.written_files.extend(report.written_files);
            outcome.modified_project_keys.push(key.clone());
        }
        if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
            let status = glossary::compute_status_with_store(Some(&store), &root_dir, &catalog);
            outcome.updated_statuses.push((key, status));
        }
    }

    Ok(outcome)
}

pub(super) struct EnforceProtectedBatchOutcome {
    pub(super) reverted_translations: usize,
    pub(super) affected_messages: usize,
    pub(super) affected_locales: HashSet<String>,
    pub(super) written_files: HashSet<PathBuf>,
    pub(super) modified_project_keys: Vec<PathBuf>,
    pub(super) updated_statuses: Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)>,
}

pub(super) fn enforce_protected_terms_batch(
    targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Result<EnforceProtectedBatchOutcome, String> {
    let mut store = TranslationStore::open_default().map_err(|e| e.to_string())?;
    let mut outcome = EnforceProtectedBatchOutcome {
        reverted_translations: 0,
        affected_messages: 0,
        affected_locales: HashSet::new(),
        written_files: HashSet::new(),
        modified_project_keys: Vec::new(),
        updated_statuses: Vec::with_capacity(targets.len()),
    };

    for (key, root_dir, config) in targets {
        let report = store
            .enforce_protected_terms(&root_dir, &config)
            .map_err(|e| e.to_string())?;
        if report.reverted_translations > 0 {
            outcome.reverted_translations += report.reverted_translations;
            outcome.affected_messages += report.affected_messages;
            outcome.affected_locales.extend(report.affected_locales);
            outcome.written_files.extend(report.written_files);
            outcome.modified_project_keys.push(key.clone());
        }
        if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
            let status = glossary::compute_status_with_store(Some(&store), &root_dir, &catalog);
            outcome.updated_statuses.push((key, status));
        }
    }

    Ok(outcome)
}

impl PolyglotStudio {
    pub(super) fn has_stale_keys(&self) -> bool {
        self.model.projects.iter().any(|proj| {
            proj.is_configured
                && !proj.is_missing
                && !self.is_project_ai_running(&proj.config_path)
                && proj
                    .status_summary
                    .as_ref()
                    .is_some_and(|s| !s.stale_keys_stats().is_empty())
        })
    }

    pub(super) fn has_formattable_projects(&self) -> bool {
        self.model.projects.iter().any(|proj| {
            proj.is_configured && !proj.is_missing && !self.is_project_ai_running(&proj.config_path)
        })
    }

    pub(super) fn has_enforceable_protected_terms(&self) -> bool {
        self.model.projects.iter().any(|proj| {
            proj.is_configured
                && !proj.is_missing
                && !self.is_project_ai_running(&proj.config_path)
                && proj
                    .status_summary
                    .as_ref()
                    .is_some_and(|s| !s.enforceable_protected_stats().is_empty())
        })
    }

    pub(super) fn has_syncable_keys(&self) -> bool {
        self.model.projects.iter().any(|proj| {
            proj.is_configured
                && !proj.is_missing
                && !self.is_project_ai_running(&proj.config_path)
                && proj
                    .status_summary
                    .as_ref()
                    .is_some_and(|s| !s.sync_keys_stats().is_empty())
        })
    }

    pub(super) fn delete_database_data_for_scope(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = if let Some(ws_ix) = workspace_ix {
            self.model
                .workspaces
                .get(ws_ix)
                .map(|ws| (ws.root_dir.clone(), ws.name.clone()))
        } else {
            self.model
                .projects
                .get(project_ix)
                .map(|p| (p.root_dir.clone(), p.config.project.name.clone()))
        };
        let Some((root, display_name)) = target else {
            return;
        };

        self.close_loaded_items_under_root(&root, window, cx);

        let result = self
            .open_translation_store()
            .and_then(|mut store| store.delete_workspace_data(&root));
        let note = match result {
            Ok(report) => {
                let any_deleted = report.projects_deleted > 0
                    || report.glossaries_deleted > 0
                    || report.tm_segments_deleted > 0
                    || report.search_documents_deleted > 0;
                if any_deleted {
                    Notification::success(tf(
                        keys::NOTIFICATION_MANAGE_DATABASE_SUCCESS,
                        &[("project", display_name.as_str().into())],
                    ))
                    .title(t(keys::NOTIFICATION_MANAGE_DATABASE_TITLE))
                } else {
                    Notification::info(tf(
                        keys::NOTIFICATION_MANAGE_DATABASE_NOOP,
                        &[("project", display_name.as_str().into())],
                    ))
                    .title(t(keys::NOTIFICATION_MANAGE_DATABASE_TITLE))
                }
            }
            Err(err) => Notification::error(tf(
                keys::NOTIFICATION_MANAGE_DATABASE_FAILED,
                &[("error", err.to_string().into())],
            ))
            .title(t(keys::NOTIFICATION_MANAGE_DATABASE_TITLE)),
        };
        window.push_notification(note, cx);
        cx.notify();
    }

    pub(super) fn remove_stale_keys_for_scope(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.collect_scope_targets(project_ix, workspace_ix);
        if targets.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { remove_stale_keys_batch(targets) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_remove_stale_keys(outcome, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn finish_remove_stale_keys(
        &mut self,
        outcome: Result<RemoveStaleKeysBatchOutcome, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(batch) => {
                self.reload_active_editor_if_modified(&batch.written_files, window, cx);
                self.apply_refreshed_statuses(batch.updated_statuses, window, cx);
                for key in &batch.modified_project_keys {
                    if let Some(proj_ix) = self.project_index_by_key(key) {
                        self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
                    }
                }
                let note = if batch.deleted_keys > 0 {
                    Notification::success(tf(
                        keys::NOTIFICATION_REMOVE_STALE_SUCCESS,
                        &[
                            ("deleted", (batch.deleted_keys as i64).into()),
                            ("locales", (batch.affected_locales.len() as i64).into()),
                        ],
                    ))
                    .title(t(keys::NOTIFICATION_REMOVE_STALE_TITLE))
                } else {
                    Notification::info(t(keys::NOTIFICATION_REMOVE_STALE_NOOP))
                        .title(t(keys::NOTIFICATION_REMOVE_STALE_TITLE))
                };
                window.push_notification(note, cx);
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(tf(
                        keys::NOTIFICATION_REMOVE_STALE_FAILED,
                        &[("error", err.into())],
                    ))
                    .title(t(keys::NOTIFICATION_REMOVE_STALE_TITLE)),
                    cx,
                );
            }
        }
    }

    pub(super) fn sync_missing_keys_for_scope(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.collect_scope_targets(project_ix, workspace_ix);
        if targets.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { sync_missing_keys_batch(targets) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_sync_missing_keys(outcome, true, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn update_translations_for_scope(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.collect_scope_targets(project_ix, workspace_ix);
        if targets.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { sync_missing_keys_batch(targets) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                let sync_ok = outcome.is_ok();
                studio.finish_sync_missing_keys(outcome, false, window, cx);
                if sync_ok {
                    studio.start_update_translations_ai_turn(project_ix, workspace_ix, window, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn finish_sync_missing_keys(
        &mut self,
        outcome: Result<SyncKeysBatchOutcome, String>,
        notify_noop: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(batch) => {
                self.reload_active_editor_if_modified(&batch.written_files, window, cx);
                self.apply_refreshed_statuses(batch.updated_statuses, window, cx);
                if !batch.written_files.is_empty() {
                    self.refresh_tree(cx);
                }
                for key in &batch.modified_project_keys {
                    if let Some(proj_ix) = self.project_index_by_key(key) {
                        self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
                    }
                }
                let locales_count = batch.affected_locales.len() as i64;
                let note = if batch.added_keys > 0 && batch.deleted_keys > 0 {
                    Some(
                        Notification::success(tf(
                            keys::NOTIFICATION_SYNC_KEYS_ADDED_AND_DELETED,
                            &[
                                ("added", (batch.added_keys as i64).into()),
                                ("deleted", (batch.deleted_keys as i64).into()),
                                ("locales", locales_count.into()),
                            ],
                        ))
                        .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE)),
                    )
                } else if batch.added_keys > 0 {
                    Some(
                        Notification::success(tf(
                            keys::NOTIFICATION_SYNC_KEYS_ADDED,
                            &[
                                ("added", (batch.added_keys as i64).into()),
                                ("locales", locales_count.into()),
                            ],
                        ))
                        .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE)),
                    )
                } else if batch.deleted_keys > 0 {
                    Some(
                        Notification::success(tf(
                            keys::NOTIFICATION_SYNC_KEYS_DELETED,
                            &[
                                ("deleted", (batch.deleted_keys as i64).into()),
                                ("locales", locales_count.into()),
                            ],
                        ))
                        .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE)),
                    )
                } else if notify_noop {
                    Some(
                        Notification::info(t(keys::NOTIFICATION_SYNC_KEYS_NOOP))
                            .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE)),
                    )
                } else {
                    None
                };
                if let Some(note) = note {
                    window.push_notification(note, cx);
                }
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(tf(
                        keys::NOTIFICATION_SYNC_KEYS_FAILED,
                        &[("error", err.into())],
                    ))
                    .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE)),
                    cx,
                );
            }
        }
    }

    pub(super) fn collect_scope_targets(
        &self,
        project_ix: usize,
        workspace_ix: Option<usize>,
    ) -> Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)> {
        let project_indices: Vec<usize> = if let Some(ws_ix) = workspace_ix {
            self.model.workspace_member_project_indices(ws_ix)
        } else {
            vec![project_ix]
        };

        project_indices
            .into_iter()
            .filter_map(|ix| {
                let proj = self.model.projects.get(ix)?;
                if !proj.is_configured
                    || proj.is_missing
                    || self.is_project_ai_running(&proj.config_path)
                {
                    return None;
                }
                Some((
                    canonical_config_key(&proj.config_path),
                    proj.root_dir.clone(),
                    proj.config.clone(),
                ))
            })
            .collect()
    }

    pub(super) fn enforce_protected_terms_for_scope(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_indices: Vec<usize> = if let Some(ws_ix) = workspace_ix {
            self.model.workspace_member_project_indices(ws_ix)
        } else {
            vec![project_ix]
        };

        let targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)> = project_indices
            .into_iter()
            .filter_map(|ix| {
                let proj = self.model.projects.get(ix)?;
                if !proj.is_configured
                    || proj.is_missing
                    || self.is_project_ai_running(&proj.config_path)
                {
                    return None;
                }
                Some((
                    canonical_config_key(&proj.config_path),
                    proj.root_dir.clone(),
                    proj.config.clone(),
                ))
            })
            .collect();

        if targets.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { enforce_protected_terms_batch(targets) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_enforce_protected_terms(outcome, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn finish_enforce_protected_terms(
        &mut self,
        outcome: Result<EnforceProtectedBatchOutcome, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(batch) => {
                self.reload_active_editor_if_modified(&batch.written_files, window, cx);
                self.apply_refreshed_statuses(batch.updated_statuses, window, cx);
                for key in &batch.modified_project_keys {
                    if let Some(proj_ix) = self.project_index_by_key(key) {
                        self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
                    }
                }
                if batch.reverted_translations > 0 {
                    window.push_notification(
                        Notification::success(tf(
                            keys::NOTIFICATION_ENFORCE_PROTECTED_SUCCESS,
                            &[
                                ("translations", (batch.reverted_translations as i64).into()),
                                ("messages", (batch.affected_messages as i64).into()),
                                ("locales", (batch.affected_locales.len() as i64).into()),
                            ],
                        ))
                        .title(t(keys::NOTIFICATION_ENFORCE_PROTECTED_TITLE)),
                        cx,
                    );
                } else {
                    window.push_notification(
                        Notification::info(t(keys::NOTIFICATION_ENFORCE_PROTECTED_NOOP))
                            .title(t(keys::NOTIFICATION_ENFORCE_PROTECTED_TITLE)),
                        cx,
                    );
                }
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(tf(
                        keys::NOTIFICATION_ENFORCE_PROTECTED_FAILED,
                        &[("error", err.into())],
                    ))
                    .title(t(keys::NOTIFICATION_ENFORCE_PROTECTED_TITLE)),
                    cx,
                );
            }
        }
    }

    pub(super) fn build_all_targets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.build_targets_with_scope(CompileScope::All, window, cx);
    }

    pub(super) fn build_targets_with_scope(
        &mut self,
        scope: CompileScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_source_save();
        let indices: Vec<usize> = (0..self.model.projects.len()).collect();
        self.build_projects_with_scope_notification(indices, scope, window, cx);
    }

    pub(super) fn format_all_project_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets: Vec<(PathBuf, polyglot_lib::PolyglotConfig)> = self
            .model
            .projects
            .iter()
            .filter(|proj| {
                proj.is_configured
                    && !proj.is_missing
                    && !self.is_project_ai_running(&proj.config_path)
            })
            .map(|proj| (proj.root_dir.clone(), proj.config.clone()))
            .collect();
        if targets.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { format_projects_batch(targets) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_format_all_project_files(outcome, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn finish_format_all_project_files(
        &mut self,
        outcome: Result<FormatFilesBatchOutcome, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(batch) => {
                self.reload_active_editor_if_modified(&batch.formatted_files, window, cx);
                let formatted = batch.formatted_files.len() as i64;
                let skipped = batch.skipped_count as i64;
                let note = if formatted > 0 && skipped > 0 {
                    Notification::warning(tf(
                        keys::NOTIFICATION_FORMAT_FILES_SUCCESS_SKIPPED,
                        &[("formatted", formatted.into()), ("skipped", skipped.into())],
                    ))
                    .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE))
                } else if formatted > 0 {
                    Notification::success(tf(
                        keys::NOTIFICATION_FORMAT_FILES_SUCCESS,
                        &[("count", formatted.into())],
                    ))
                    .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE))
                } else if skipped > 0 {
                    Notification::warning(tf(
                        keys::NOTIFICATION_FORMAT_FILES_NOOP_SKIPPED,
                        &[("skipped", skipped.into())],
                    ))
                    .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE))
                } else {
                    Notification::info(t(keys::NOTIFICATION_FORMAT_FILES_NOOP))
                        .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE))
                };
                window.push_notification(note, cx);
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(tf(
                        keys::NOTIFICATION_FORMAT_FILES_FAILED,
                        &[("error", err.into())],
                    ))
                    .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE)),
                    cx,
                );
            }
        }
    }

    pub(super) fn build_projects_with_notification(
        &mut self,
        project_indices: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.build_projects_with_scope_notification(project_indices, CompileScope::All, window, cx);
    }

    pub(super) fn build_projects_with_scope_notification(
        &mut self,
        project_indices: Vec<usize>,
        scope: CompileScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets: Vec<(PathBuf, PathBuf)> = project_indices
            .into_iter()
            .filter_map(|ix| {
                let proj = self.model.projects.get(ix)?;
                if !proj.is_configured || self.is_project_ai_running(&proj.config_path) {
                    return None;
                }
                let config_path = proj.config_path.clone();
                let key = canonical_config_key(&config_path);
                Some((key, config_path))
            })
            .collect();

        if targets.is_empty() {
            window.push_notification(
                Notification::info(t(keys::NOTIFICATION_BUILD_NO_PROJECTS))
                    .title(t(keys::NOTIFICATION_BUILD_TITLE)),
                cx,
            );
            return;
        }

        for (key, _) in &targets {
            if let Some(ix) = self.project_index_by_key(key)
                && let Some(proj) = self.model.projects.get_mut(ix)
            {
                proj.status = CompileStatus::Compiling;
            }
        }
        cx.notify();

        let rt = self.tokio_rt.clone();
        let started_at = Instant::now();
        let task = cx.spawn_in(window, async move |this, cx| {
            let results = cx
                .background_spawn(async move { compile_projects_batch(&rt, targets, scope) })
                .await;
            let elapsed = started_at.elapsed();

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_build_with_scope_notification(results, scope, elapsed, window, cx);
            });
        });

        self.build_all_task = Some(task);
    }

    pub(super) fn finish_build_with_scope_notification(
        &mut self,
        results: Vec<(
            PathBuf,
            anyhow::Result<(polyglot_lib::PolyglotConfig, polyglot_lib::BuildReport)>,
        )>,
        scope: CompileScope,
        elapsed: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_count = results.len();
        let mut total_errors = 0usize;
        let mut total_warnings = 0usize;

        for (key, res) in results {
            match &res {
                Ok((_, report)) => {
                    total_errors += report.error_count();
                    total_warnings += report.warning_count();
                }
                Err(_) => {
                    total_errors += 1;
                }
            }
            self.apply_scoped_compile_task_result(&key, scope, res, window, cx);
        }

        let summary =
            format_build_notification_summary(project_count, total_errors, total_warnings, elapsed);
        let note = if total_errors > 0 {
            Notification::error(summary).title(t(keys::NOTIFICATION_BUILD_FAILED_TITLE))
        } else if total_warnings > 0 {
            Notification::warning(summary).title(t(keys::NOTIFICATION_BUILD_WARNINGS_TITLE))
        } else {
            Notification::success(summary).title(t(keys::NOTIFICATION_BUILD_SUCCESS_TITLE))
        };
        window.push_notification(note, cx);
    }

    /// Compiles all loaded configured projects synchronously (used by deterministic tests).
    #[cfg(debug_assertions)]
    pub fn compile_all_projects_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.model.projects.len();
        for proj_ix in 0..count {
            if let Some(proj) = self.model.projects.get(proj_ix)
                && proj.is_configured
            {
                let cfg_path = proj.config_path.clone();
                let key = canonical_config_key(&cfg_path);
                match self
                    .tokio_rt
                    .block_on(compile_and_write_async(cfg_path, true))
                {
                    Ok((cfg, report)) => {
                        self.model.apply_compile_result(proj_ix, cfg, report);
                        self.restore_pending_output_selection(&key, proj_ix);
                    }
                    Err(err) => {
                        warn!(error = %err, "isolated project failed to compile");
                    }
                }
            }
        }
        if !self.model.projects.is_empty() {
            let active = self
                .model
                .active_project_ix
                .unwrap_or(0)
                .min(self.model.projects.len() - 1);
            self.model.select_project(active);
            self.activate_project_ui(active, window, cx);
        }
        self.refresh_tree(cx);
        cx.notify();
    }
}
