use super::*;

pub(super) fn seed_new_target_locales(
    project_root: &Path,
    draft: &polyglot_lib::PolyglotConfigDraft,
    prev_locales: &HashSet<String>,
) -> Vec<String> {
    let mut newly_added = Vec::new();
    let Ok(validated_cfg) = draft.try_into_config() else {
        return newly_added;
    };
    for loc in &validated_cfg.project.locales {
        if prev_locales.contains(&loc.to_ascii_lowercase())
            || loc.eq_ignore_ascii_case(&validated_cfg.project.source_locale)
        {
            continue;
        }
        newly_added.push(loc.clone());
        if let Err(err) = seed_target_locale_from_source(project_root, &validated_cfg, loc) {
            warn!(
                error = %err,
                locale = %loc,
                "failed to seed target locale files from source"
            );
        }
    }
    newly_added
}

pub(super) fn format_language_notification_label(tag: &str) -> String {
    SUPPORTED_LOCALES
        .iter()
        .find(|loc| loc.tag.eq_ignore_ascii_case(tag))
        .map(|loc| format!("{} ({})", loc.english_name, loc.tag))
        .unwrap_or_else(|| tag.to_string())
}

fn run_live_in_memory_check(
    root_dir: &Path,
    config: &polyglot_lib::PolyglotConfig,
    db_path: Option<&Path>,
    check_path: PathBuf,
    check_text: String,
) -> Result<polyglot_lib::BuildReport, polyglot_lib::PolyglotError> {
    let mut overrides = HashMap::new();
    overrides.insert(check_path, check_text);
    let catalog = polyglot_lib::load_catalog_for_scope_with_overrides(
        root_dir,
        config,
        CompileScope::Messages,
        &overrides,
    )?;
    let store = match db_path {
        Some(p) => TranslationStore::open_at(p).ok(),
        None => TranslationStore::open_default().ok(),
    };
    let protected = store
        .as_ref()
        .and_then(|s| s.protected_term_matcher_for_project(root_dir).ok())
        .unwrap_or_default();
    let terminology = store
        .as_ref()
        .and_then(|s| s.terminology_identical_matcher_for_project(root_dir).ok())
        .unwrap_or_default();
    let approved = store
        .as_ref()
        .and_then(|s| s.list_approved_identical(root_dir).ok())
        .map(polyglot_lib::ApprovedIdenticalMatcher::from_map)
        .unwrap_or_default();
    let stale = store
        .as_ref()
        .and_then(|s| s.list_stale_entries(root_dir).ok())
        .map(polyglot_lib::StaleEntriesMatcher::from_set)
        .unwrap_or_default();
    polyglot_lib::compile_catalog_for_scope_with_matchers(
        config,
        &catalog,
        None,
        CompileScope::Messages,
        &protected,
        &terminology,
        &approved,
        &stale,
    )
}

impl PolyglotStudio {
    pub(super) fn reload_active_editor_if_modified(
        &mut self,
        written_files: &HashSet<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if written_files.is_empty() || self.model.active_workspace_summary_ix.is_some() {
            return;
        }
        let open_path =
            self.model
                .active_project()
                .and_then(|proj| match proj.active_doc.as_ref() {
                    Some(ActiveDocument::Source { path, .. }) => Some(path.clone()),
                    _ => None,
                });
        let Some(path) = open_path else {
            return;
        };
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        let matches_written = written_files
            .iter()
            .any(|wf| wf == &path || wf.canonicalize().ok().as_ref() == Some(&canonical));
        if matches_written {
            self.load_file_into_editor(&path, window, cx);
        }
    }

    /// Loads a file into the editor pane (used by deterministic tests).
    #[cfg(debug_assertions)]
    pub fn open_editor_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.load_file_into_editor(path, window, cx);
        self.refresh_tree(cx);
        cx.notify();
    }

    pub(super) fn load_file_into_editor(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_ai_prompts = false;
        self.flush_pending_source_save();
        self.model.clear_workspace_summary();
        let content = std::fs::read_to_string(path).unwrap_or_else(|err| {
            tf(
                keys::EDITOR_READ_ERROR,
                &[
                    ("path", path.display().to_string().into()),
                    ("error", err.to_string().into()),
                ],
            )
        });
        if let Some(proj) = self.model.active_project_mut() {
            let key = canonical_config_key(&proj.config_path);
            let locale = proj.locale_for_file(path);
            proj.set_active_source(path.to_path_buf(), locale);
            self.pending_output_restore.remove(&key);
        }
        let lang = PolyglotLanguage::from_source_path(path);
        self.last_synced_source_text = Some((path.to_path_buf(), content.clone()));
        self.source_editor.update(cx, |editor, cx| {
            editor.set_highlighter(lang.as_str(), cx);
            editor.set_value(content, window, cx);
        });
        if path.file_name().is_some_and(|n| n == "polyglot.toml") {
            self.config_editor.update(cx, |cfg, cx| {
                cfg.load_from_path(path, window, cx);
            });
            self.sync_config_editor_readonly(cx);
        }
        self.reload_active_file_notes(cx);
        cx.notify();
    }

    pub(super) fn is_active_config_file(&self) -> bool {
        !self.model.is_viewing_output()
            && self
                .model
                .active_file()
                .is_some_and(|p| p.file_name().is_some_and(|n| n == "polyglot.toml"))
    }

    pub(super) fn effective_config_editor_mode(&self) -> ConfigEditorMode {
        if let Some(path) = self.model.active_file()
            && path.file_name().is_some_and(|n| n == "polyglot.toml")
            && self
                .force_gui_config_paths
                .contains(&canonical_config_key(path))
        {
            return ConfigEditorMode::Gui;
        }
        self.settings.config_editor_mode
    }

    pub(super) fn sync_config_editor_readonly(&self, cx: &mut Context<Self>) {
        let locked = self.is_active_project_ai_locked();
        self.config_editor.update(cx, |cfg, cx| {
            cfg.set_readonly(locked, cx);
        });
        self.history_panel.update(cx, |panel, cx| {
            panel.set_readonly(locked, cx);
        });
    }

    pub(super) fn set_config_editor_mode(
        &mut self,
        mode: ConfigEditorMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.model.active_file().cloned()
            && path.file_name().is_some_and(|n| n == "polyglot.toml")
        {
            self.force_gui_config_paths
                .remove(&canonical_config_key(&path));
            self.settings.config_editor_mode = mode;
            if let Err(err) = self.settings.save() {
                warn!(error = %err, "failed to save config editor mode preference");
            }
            match mode {
                ConfigEditorMode::Gui => {
                    self.config_editor.update(cx, |cfg, cx| {
                        cfg.load_from_path(&path, window, cx);
                    });
                }
                ConfigEditorMode::Toml => {
                    let content = std::fs::read_to_string(&path).unwrap_or_default();
                    self.last_synced_source_text = Some((path.clone(), content.clone()));
                    self.source_editor.update(cx, |editor, cx| {
                        editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                        editor.set_value(content, window, cx);
                    });
                }
            }
            self.sync_config_editor_readonly(cx);
            cx.notify();
        }
    }

    pub(super) fn on_workspace_config_editor_event(
        &mut self,
        _state: &Entity<WorkspaceConfigEditorView>,
        event: &WorkspaceConfigEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            WorkspaceConfigEditorEvent::Close => {
                if self
                    .model
                    .active_workspace_summary_ix
                    .and_then(|ix| self.model.workspaces.get(ix))
                    .is_some_and(|w| w.config_error.is_some())
                {
                    return;
                }
                self.editing_workspace_config = false;
                if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                    self.sync_workspace_summary_view(ws_ix, false, window, cx);
                }
                cx.notify();
            }
            WorkspaceConfigEditorEvent::Changed {
                workspace_ix,
                config_path,
                config,
            } => {
                let toml_text = match config.to_toml_string() {
                    Ok(text) => text,
                    Err(err) => {
                        self.workspace_config_editor.update(cx, |ed, cx| {
                            ed.set_validation_error(Some(err.to_string()), cx);
                        });
                        return;
                    }
                };
                self.last_self_save = Some((config_path.clone(), Instant::now()));
                if let Err(err) = self.model.save_file(config_path, &toml_text) {
                    self.workspace_config_editor.update(cx, |ed, cx| {
                        ed.set_validation_error(Some(err.to_string()), cx);
                    });
                    return;
                }
                self.workspace_config_editor.update(cx, |ed, cx| {
                    ed.sync_toml_text(toml_text, window, cx);
                });
                self.apply_workspace_config_reload(*workspace_ix, window, cx);
            }
            WorkspaceConfigEditorEvent::TomlChanged {
                workspace_ix,
                config_path,
                content,
            } => {
                self.last_self_save = Some((config_path.clone(), Instant::now()));
                if let Err(err) = self.model.save_file(config_path, content) {
                    self.workspace_config_editor.update(cx, |ed, cx| {
                        ed.set_validation_error(Some(err.to_string()), cx);
                    });
                    return;
                }
                self.apply_workspace_config_reload(*workspace_ix, window, cx);
            }
        }
    }

    pub(super) fn apply_workspace_config_reload(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.model.reload_workspace(workspace_ix) {
            Ok(new_indices) => {
                self.workspace_config_editor.update(cx, |ed, cx| {
                    ed.set_validation_error(None, cx);
                });
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.sync_workspace_summary_view(workspace_ix, false, window, cx);
                for proj_ix in new_indices {
                    if self
                        .model
                        .projects
                        .get(proj_ix)
                        .is_some_and(|p| p.is_configured)
                    {
                        self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
                    }
                }
                cx.notify();
            }
            Err(err) => {
                self.workspace_config_editor.update(cx, |ed, cx| {
                    ed.set_validation_error(Some(err.to_string()), cx);
                });
                self.refresh_tree(cx);
                cx.notify();
            }
        }
    }

    pub(super) fn on_config_editor_event(
        &mut self,
        _state: &Entity<ConfigEditorView>,
        event: &ConfigEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ConfigEditorEvent::SwitchToToml => {
                self.set_config_editor_mode(ConfigEditorMode::Toml, window, cx);
            }
            ConfigEditorEvent::Changed { config_path, draft } => {
                if self.is_project_ai_running(config_path) {
                    return;
                }
                let Some(project_ix) =
                    self.project_index_by_key(&canonical_config_key(config_path))
                else {
                    return;
                };
                let (project_root, prev_locales): (PathBuf, HashSet<String>) = self
                    .model
                    .projects
                    .get(project_ix)
                    .map(|p| {
                        let mut set: HashSet<String> = p
                            .draft
                            .project
                            .locales
                            .iter()
                            .map(|l| l.to_ascii_lowercase())
                            .collect();
                        if let Some(src) = &p.draft.project.source_locale {
                            set.insert(src.to_ascii_lowercase());
                        }
                        (p.root_dir.clone(), set)
                    })
                    .unwrap_or_default();
                let toml_text = match draft.to_toml_string() {
                    Ok(text) => text,
                    Err(err) => {
                        error!(error = %err, file = %config_path.display(), "failed to serialize polyglot.toml");
                        if let Some(proj) = self.model.projects.get_mut(project_ix) {
                            proj.last_compile_error = Some(err.to_string());
                            proj.status = CompileStatus::Errors(1);
                        }
                        cx.notify();
                        return;
                    }
                };
                self.last_self_save = Some((config_path.clone(), Instant::now()));
                if let Err(err) = self.model.save_file(config_path, &toml_text) {
                    error!(error = %err, file = %config_path.display(), "failed to save polyglot.toml");
                    if let Some(proj) = self.model.projects.get_mut(project_ix) {
                        proj.last_compile_error = Some(err.to_string());
                        proj.status = CompileStatus::Errors(1);
                    }
                    cx.notify();
                    return;
                }

                // Keep the raw TOML source editor synchronized quietly without triggering re-save.
                if self.model.active_file().is_some_and(|p| p == config_path) {
                    self.last_synced_source_text = Some((config_path.clone(), toml_text.clone()));
                    self.source_editor.update(cx, |editor, cx| {
                        editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                        editor.set_value(toml_text, window, cx);
                    });
                }

                // Seed newly added target locales with source-locale files & messages so they
                // immediately show as untranslated in the project summary.
                let newly_added_locales =
                    seed_new_target_locales(&project_root, draft, &prev_locales);

                let _ = self.model.reload_project(project_ix);
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);

                let is_configured = self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.is_configured);
                if is_configured {
                    if let Some(proj) = self.model.projects.get_mut(project_ix) {
                        proj.status = CompileStatus::Dirty;
                    }
                    cx.notify();
                    self.schedule_compile(
                        project_ix,
                        Duration::from_millis(COMPILE_DEBOUNCE_MS),
                        window,
                        cx,
                    );
                    if let Some(last_new_locale) = newly_added_locales.last() {
                        self.trigger_auto_translate_for_project(
                            project_ix,
                            last_new_locale,
                            window,
                            cx,
                        );
                    }
                } else {
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn add_target_locale(
        &mut self,
        project_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.add_target_locale_inner(project_ix, locale.clone(), true, window, cx) {
            self.trigger_auto_translate_for_project(project_ix, &locale, window, cx);
        }
    }

    pub(super) fn save_project_draft_config(
        &mut self,
        project_ix: usize,
        config_path: &Path,
        draft: &polyglot_lib::PolyglotConfigDraft,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let toml_text = match draft.to_toml_string() {
            Ok(text) => text,
            Err(err) => {
                error!(error = %err, file = %config_path.display(), "failed to serialize polyglot.toml");
                if let Some(proj) = self.model.projects.get_mut(project_ix) {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
                cx.notify();
                return None;
            }
        };

        self.last_self_save = Some((config_path.to_path_buf(), Instant::now()));
        if let Err(err) = self.model.save_file(config_path, &toml_text) {
            error!(error = %err, file = %config_path.display(), "failed to save polyglot.toml");
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return None;
        }
        Some(toml_text)
    }

    pub(super) fn sync_open_config_file_editor(
        &mut self,
        config_path: &Path,
        toml_text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.active_file().is_some_and(|p| p == config_path) {
            self.last_synced_source_text = Some((config_path.to_path_buf(), toml_text.clone()));
            self.source_editor.update(cx, |editor, cx| {
                editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                editor.set_value(toml_text, window, cx);
            });
            self.config_editor.update(cx, |cfg, cx| {
                cfg.load_from_path(config_path, window, cx);
            });
            self.sync_config_editor_readonly(cx);
        }
    }

    pub(super) fn notify_language_added(
        &self,
        project_ix: usize,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_name = self
            .build_project_option(project_ix, 0)
            .map(|p| p.display_name)
            .unwrap_or_default();
        let language_label = format_language_notification_label(locale);
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_LANGUAGE_ADDED_BODY,
                &[
                    ("language", language_label.as_str().into()),
                    ("project", project_name.as_str().into()),
                ],
            ))
            .title(t(keys::NOTIFICATION_LANGUAGE_ADDED_TITLE)),
            cx,
        );
    }

    pub(super) fn schedule_post_locale_compile(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured)
        {
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.status = CompileStatus::Dirty;
            }
            if self.model.active_project_ix == Some(project_ix) {
                self.sync_project_summary_view(false, window, cx);
            }
            cx.notify();
            self.schedule_compile(project_ix, Duration::ZERO, window, cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn add_target_locale_inner(
        &mut self,
        project_ix: usize,
        locale: String,
        notify_user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((project_root, config_path, mut draft)) = self
            .model
            .projects
            .get(project_ix)
            .map(|p| (p.root_dir.clone(), p.config_path.clone(), p.draft.clone()))
        else {
            return false;
        };

        if self.is_project_ai_running(&config_path) {
            return false;
        }
        let already_exists = draft
            .project
            .locales
            .iter()
            .any(|l| l.eq_ignore_ascii_case(&locale))
            || draft
                .project
                .source_locale
                .as_deref()
                .is_some_and(|src| src.eq_ignore_ascii_case(&locale));
        if already_exists {
            return false;
        }

        draft.project.locales.push(locale.clone());

        let Some(toml_text) = self.save_project_draft_config(project_ix, &config_path, &draft, cx)
        else {
            return false;
        };

        if let Ok(validated_cfg) = draft.try_into_config()
            && let Err(err) = seed_target_locale_from_source(&project_root, &validated_cfg, &locale)
        {
            warn!(
                error = %err,
                locale = %locale,
                "failed to seed target locale files from source"
            );
        }

        self.sync_open_config_file_editor(&config_path, toml_text, window, cx);
        let _ = self.model.reload_project(project_ix);
        self.refresh_tree(cx);
        self.rebuild_watchers(window, cx);

        if notify_user {
            self.notify_language_added(project_ix, &locale, window, cx);
        }

        self.schedule_post_locale_compile(project_ix, window, cx);
        true
    }

    pub(super) fn add_target_locale_to_workspace(
        &mut self,
        workspace_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);
        let mut added_projects = Vec::new();
        for proj_ix in member_indices {
            let is_configured = self
                .model
                .projects
                .get(proj_ix)
                .is_some_and(|p| p.is_configured);
            if is_configured
                && self.add_target_locale_inner(proj_ix, locale.clone(), false, window, cx)
            {
                added_projects.push(proj_ix);
            }
        }
        if !added_projects.is_empty() {
            let ws_name = self
                .model
                .workspaces
                .get(workspace_ix)
                .map(|w| w.name.clone())
                .unwrap_or_default();
            let language_label = format_language_notification_label(&locale);
            window.push_notification(
                Notification::success(tf(
                    keys::NOTIFICATION_LANGUAGE_ADDED_BODY,
                    &[
                        ("language", language_label.as_str().into()),
                        ("project", ws_name.as_str().into()),
                    ],
                ))
                .title(t(keys::NOTIFICATION_LANGUAGE_ADDED_TITLE)),
                cx,
            );
        }
        if self.model.active_workspace_summary_ix == Some(workspace_ix) {
            self.sync_workspace_summary_view(workspace_ix, false, window, cx);
        }
        if !added_projects.is_empty() {
            self.trigger_auto_translate_for_workspace(
                workspace_ix,
                &locale,
                &added_projects,
                window,
                cx,
            );
        }
    }

    pub(super) fn add_output_target(
        &mut self,
        project_ix: usize,
        format: TargetFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((config_path, mut draft)) = self
            .model
            .projects
            .get(project_ix)
            .map(|p| (p.config_path.clone(), p.draft.clone()))
        else {
            return;
        };

        if self.is_project_ai_running(&config_path) {
            return;
        }
        if draft.targets.iter().any(|t| t.format == format) {
            return;
        }

        let existing_ids: HashSet<String> = draft.targets.iter().map(|t| t.id.clone()).collect();
        let id = unique_target_id(format.default_id(), &existing_ids);
        draft.targets.push(TargetConfig {
            id,
            format,
            output: format.default_output(),
            plural_style: AndroidPluralStyle::default(),
            include_comments: true,
        });

        let toml_text = match draft.to_toml_string() {
            Ok(text) => text,
            Err(err) => {
                error!(error = %err, file = %config_path.display(), "failed to serialize polyglot.toml");
                if let Some(proj) = self.model.projects.get_mut(project_ix) {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
                cx.notify();
                return;
            }
        };

        self.last_self_save = Some((config_path.clone(), Instant::now()));
        if let Err(err) = self.model.save_file(&config_path, &toml_text) {
            error!(error = %err, file = %config_path.display(), "failed to save polyglot.toml");
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return;
        }

        if self.model.active_file().is_some_and(|p| p == &config_path) {
            self.last_synced_source_text = Some((config_path.clone(), toml_text.clone()));
            self.source_editor.update(cx, |editor, cx| {
                editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                editor.set_value(toml_text, window, cx);
            });
            self.config_editor.update(cx, |cfg, cx| {
                cfg.load_from_path(&config_path, window, cx);
            });
            self.sync_config_editor_readonly(cx);
        }

        let _ = self.model.reload_project(project_ix);
        self.refresh_tree(cx);
        self.rebuild_watchers(window, cx);

        let project_name = self
            .build_project_option(project_ix, 0)
            .map(|p| p.display_name)
            .unwrap_or_default();
        let target_label = target_format_label(format);
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_TARGET_ADDED_BODY,
                &[
                    ("target", target_label.as_str().into()),
                    ("project", project_name.as_str().into()),
                ],
            ))
            .title(t(keys::NOTIFICATION_TARGET_ADDED_TITLE)),
            cx,
        );

        if self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured)
        {
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.status = CompileStatus::Dirty;
            }
            cx.notify();
            self.schedule_compile(project_ix, Duration::ZERO, window, cx);
        } else {
            cx.notify();
        }
    }

    /// Opens a compiled output file in the center editor, revealing the editor if hidden.
    pub(super) fn open_output_in_editor(
        &mut self,
        target_ix: usize,
        file_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_ai_prompts = false;
        self.ensure_editor_visible(cx);
        self.load_output_into_editor(target_ix, file_ix, window, cx);
    }

    pub(super) fn load_output_into_editor(
        &mut self,
        target_ix: usize,
        file_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model.clear_workspace_summary();
        if let Some(proj) = self.model.active_project_mut() {
            proj.set_active_output(target_ix, file_ix);
        }
        self.sync_active_output_editor(window, cx);
        cx.notify();
    }

    pub(super) fn sync_active_output_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (text, lang) = if let Some((target, file)) = self.model.active_output_file() {
            (
                file.content.clone(),
                PolyglotLanguage::from_target_file(target.format, &file.relative_path),
            )
        } else {
            (
                t(keys::EDITOR_PLACEHOLDER_OUTPUT),
                PolyglotLanguage::PlainText,
            )
        };

        self.output_editor.update(cx, |editor, cx| {
            editor.set_highlighter(lang.as_str(), cx);
            editor.set_value(text, window, cx);
        });
    }

    pub(super) fn on_source_editor_event(
        &mut self,
        state: &Entity<EditorState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Blur) {
            self.schedule_session_save(window, cx);
            return;
        }
        if !matches!(event, InputEvent::Change) {
            return;
        }
        // Prevent user or programmatic editor updates from overwriting disk while the AI agent
        // holds write control of the active project.
        if self.is_active_project_ai_locked() {
            return;
        }
        let Some(project_ix) = self.model.active_project_ix else {
            return;
        };
        let Some(active_file) = self.model.active_file().cloned() else {
            return;
        };

        let text = state.read(cx).value().to_string();
        let unchanged = self
            .last_synced_source_text
            .as_ref()
            .is_some_and(|(p, saved)| p == &active_file && saved == &text);
        if unchanged {
            self.pending_source_save = None;
            self.source_save_task = None;
            if let Some(proj) = self.model.projects.get_mut(project_ix)
                && proj.is_configured
                && matches!(proj.status, CompileStatus::Dirty)
            {
                proj.status = CompileStatus::UpToDate;
            }
            cx.notify();
            return;
        }

        if let Some(proj) = self.model.projects.get_mut(project_ix)
            && proj.is_configured
        {
            proj.status = CompileStatus::Dirty;
        }
        self.pending_source_save = Some((active_file.clone(), text.clone(), project_ix));
        self.schedule_live_source_check(active_file, text, project_ix, window, cx);
        cx.notify();
    }

    /// Returns the raw text source editor state entity (for inspection in tests).
    pub fn source_editor(&self) -> Entity<EditorState> {
        self.source_editor.clone()
    }

    /// Returns `true` when the raw text editor has unsaved changes.
    pub fn has_unsaved_source_file(&self) -> bool {
        self.pending_source_save.is_some()
    }

    /// Saves any unsaved edits in the active raw text editor to disk, triggers compilation and
    /// syncs the SQLite/Automerge store (creating a single clean history commit).
    pub fn save_active_source_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.source_save_task = None;
        let Some((save_path, save_text, proj_ix)) = self.pending_source_save.take() else {
            return;
        };
        self.last_self_save = Some((save_path.clone(), Instant::now()));
        self.last_synced_source_text = Some((save_path.clone(), save_text.clone()));
        let write_path = save_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let write_res = cx
                .background_executor()
                .spawn(async move { write_text_file_atomic(&write_path, &save_text) })
                .await;
            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_debounced_source_save(save_path, proj_ix, write_res, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Guards navigation away from the raw text editor when unsaved changes exist.
    ///
    /// When `settings.auto_save_on_leave` is `true` (default), saves the file automatically and
    /// proceeds immediately. When `false`, opens a Save / Discard / Cancel confirmation dialog.
    pub fn guard_unsaved_source_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_proceed: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some((ref dirty_path, _, _)) = self.pending_source_save else {
            on_proceed(self, window, cx);
            return;
        };
        if self.settings.auto_save_on_leave {
            self.save_active_source_file(window, cx);
            on_proceed(self, window, cx);
            return;
        }
        let file_name = dirty_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let body = tf(
            keys::DIALOG_UNSAVED_FILE_BODY,
            &[("file", file_name.as_str().into())],
        );
        let studio_entity = cx.entity().clone();
        let action: modals::DeferredStudioAction =
            std::rc::Rc::new(std::cell::RefCell::new(Some(Box::new(on_proceed))));

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let studio_discard = studio_entity.clone();
            let action_discard = action.clone();
            let studio_save = studio_entity.clone();
            let action_save = action.clone();
            dialog
                .title(t(keys::DIALOG_UNSAVED_FILE_TITLE))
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
                            "unsaved-file-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("unsaved-file-cancel-btn")
                                .accessibility_id("dialog.unsaved-file.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "unsaved-file-discard-tip",
                            t(keys::TOOLTIP_DIALOG_UNSAVED_MESSAGE_DISCARD),
                            Button::new("unsaved-file-discard-btn")
                                .accessibility_id("dialog.unsaved-file.discard")
                                .accessibility_label(t(keys::DIALOG_UNSAVED_MESSAGE_DISCARD_BTN))
                                .small()
                                .danger()
                                .label(t(keys::DIALOG_UNSAVED_MESSAGE_DISCARD_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let proceed = action_discard.borrow_mut().take();
                                    studio_discard.update(cx, |s, cx| {
                                        s.confirm_unsaved_source_discard(proceed, window, cx);
                                    });
                                }),
                        ))
                        .child(with_tooltip(
                            "unsaved-file-save-tip",
                            t(keys::TOOLTIP_DIALOG_UNSAVED_MESSAGE_SAVE),
                            Button::new("unsaved-file-save-btn")
                                .accessibility_id("dialog.unsaved-file.save")
                                .accessibility_label(t(keys::DIALOG_UNSAVED_MESSAGE_SAVE_BTN))
                                .small()
                                .primary()
                                .label(t(keys::DIALOG_UNSAVED_MESSAGE_SAVE_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let proceed = action_save.borrow_mut().take();
                                    studio_save.update(cx, |s, cx| {
                                        s.confirm_unsaved_source_save(proceed, window, cx);
                                    });
                                }),
                        )),
                )
        });
    }

    fn confirm_unsaved_source_discard(
        &mut self,
        proceed: Option<modals::StudioProceedFn>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_source_save = None;
        self.source_save_task = None;
        if let Some(f) = proceed {
            f(self, window, cx);
        }
    }

    fn confirm_unsaved_source_save(
        &mut self,
        proceed: Option<modals::StudioProceedFn>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_active_source_file(window, cx);
        if let Some(f) = proceed {
            f(self, window, cx);
        }
    }

    pub(super) fn flush_pending_source_save(&mut self) {
        self.source_save_task = None;
        let Some((path, text, _proj_ix)) = self.pending_source_save.take() else {
            return;
        };
        if !self.settings.auto_save_on_leave {
            return;
        }
        self.last_self_save = Some((path.clone(), Instant::now()));
        self.last_synced_source_text = Some((path.clone(), text.clone()));
        if let Err(err) = write_text_file_atomic(&path, &text) {
            error!(error = %err, file = %path.display(), "failed to flush pending source save");
        }
    }

    pub(super) fn schedule_live_source_check(
        &mut self,
        path: PathBuf,
        text: String,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Plain-text documents do not produce message compiler diagnostics on keystroke.
        if PlainTextFormat::is_plain_text_path(&path) {
            self.source_save_task = None;
            return;
        }
        let is_config = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("polyglot.toml"));
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        if !is_config && !proj.is_configured {
            return;
        }
        let root_dir = proj.root_dir.clone();
        let config = proj.config.clone();
        let db_path = self.db_path.clone();

        self.source_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SOURCE_SAVE_DEBOUNCE_MS))
                .await;

            if is_config {
                let err_msg = polyglot_lib::PolyglotConfig::from_toml_str(&text, &path)
                    .err()
                    .map(|e| e.to_string());
                let _ = this.update(cx, |studio, cx| {
                    studio.apply_live_config_check(project_ix, err_msg, cx);
                });
                return;
            }

            let check_path = path.clone();
            let check_text = text.clone();
            let check_res = cx
                .background_executor()
                .spawn(async move {
                    run_live_in_memory_check(
                        &root_dir,
                        &config,
                        db_path.as_deref(),
                        check_path,
                        check_text,
                    )
                })
                .await;

            let _ = this.update(cx, |studio, cx| {
                studio.apply_live_source_check_result(project_ix, check_res, cx);
            });
        }));
    }

    fn apply_live_config_check(
        &mut self,
        project_ix: usize,
        err_msg: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            proj.config_error = err_msg;
        }
        cx.notify();
    }

    fn apply_live_source_check_result(
        &mut self,
        project_ix: usize,
        check_res: Result<polyglot_lib::BuildReport, polyglot_lib::PolyglotError>,
        cx: &mut Context<Self>,
    ) {
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            match check_res {
                Ok(report) => {
                    let err_count = report.error_count();
                    let warn_count = report.warning_count();
                    proj.last_compile_error = None;
                    proj.report = Some(report);
                    proj.status = if err_count > 0 {
                        CompileStatus::Errors(err_count)
                    } else if warn_count > 0 {
                        CompileStatus::Warnings(warn_count)
                    } else if self.pending_source_save.is_some() {
                        CompileStatus::Dirty
                    } else {
                        CompileStatus::UpToDate
                    };
                }
                Err(err) => {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn finish_debounced_source_save(
        &mut self,
        path: PathBuf,
        project_ix: usize,
        write_res: std::io::Result<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = write_res {
            error!(error = %err, file = %path.display(), "auto-save failed");
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return;
        }
        let is_config = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("polyglot.toml"));
        if is_config {
            if let Err(err) = self.model.reload_project(project_ix) {
                if let Some(proj) = self.model.projects.get_mut(project_ix) {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
                cx.notify();
                return;
            }
            self.refresh_tree(cx);
            self.rebuild_watchers(window, cx);
        }
        if let Some(proj) = self
            .model
            .projects
            .get(project_ix)
            .filter(|p| p.is_configured)
        {
            let is_plain_text = PlainTextFormat::is_plain_text_path(&path);
            let scope = if is_plain_text {
                CompileScope::Documents
            } else if is_config {
                CompileScope::All
            } else {
                CompileScope::Messages
            };
            if is_plain_text {
                spawn_human_document_persist(proj, &path, cx);
            }
            self.schedule_compile_with_scope(project_ix, scope, Duration::ZERO, window, cx);
            if !is_plain_text {
                self.schedule_db_sync(&[project_ix], window, cx);
            }
        }
        self.reload_active_file_notes(cx);
        cx.notify();
    }

    pub(super) fn schedule_compile(
        &mut self,
        project_ix: usize,
        debounce: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.schedule_compile_with_scope(project_ix, CompileScope::All, debounce, window, cx);
    }

    pub(super) fn schedule_compile_with_scope(
        &mut self,
        project_ix: usize,
        scope: CompileScope,
        debounce: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        if proj.is_missing || !proj.root_dir.exists() || !proj.config_path.is_file() {
            self.reconcile_missing_projects(window, cx);
            return;
        }
        if !proj.is_configured || self.is_project_ai_running(&proj.config_path) {
            return;
        }
        let config_path = proj.config_path.clone();
        let project_key = canonical_config_key(&config_path);
        let project_key_for_task = project_key.clone();
        let rt = self.tokio_rt.clone();

        let task = cx.spawn_in(window, async move |this, cx| {
            if !debounce.is_zero() {
                cx.background_executor().timer(debounce).await;
            }

            let _ = this.update(cx, |studio, cx| {
                if let Some(ix) = studio.project_index_by_key(&project_key_for_task)
                    && let Some(proj) = studio.model.projects.get_mut(ix)
                {
                    proj.status = CompileStatus::Compiling;
                    cx.notify();
                }
            });

            let result = cx
                .background_spawn(async move {
                    rt.block_on(compile_and_write_for_scope_async(config_path, scope, true))
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.apply_scoped_compile_task_result(
                    &project_key_for_task,
                    scope,
                    result,
                    window,
                    cx,
                );
            });
        });

        self.compile_tasks.insert(project_key, task);
    }

    pub(super) fn apply_scoped_compile_task_result(
        &mut self,
        project_key: &Path,
        scope: CompileScope,
        result: anyhow::Result<(polyglot_lib::PolyglotConfig, polyglot_lib::BuildReport)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.project_index_by_key(project_key) else {
            return;
        };
        match result {
            Ok((cfg, report)) => {
                self.model
                    .apply_scoped_compile_result(ix, scope, cfg, report);
                self.restore_pending_output_selection(project_key, ix);
                self.refresh_tree(cx);
                if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                    if self
                        .model
                        .workspace_member_project_indices(ws_ix)
                        .contains(&ix)
                    {
                        self.sync_workspace_summary_view(ws_ix, false, window, cx);
                    }
                } else if self.model.active_project_ix == Some(ix) {
                    self.sync_project_summary_view(false, window, cx);
                    if self.model.is_viewing_output() {
                        self.sync_active_output_editor(window, cx);
                    }
                }
                self.refresh_open_message_editor_snapshot_for_project(ix, window, cx);
            }
            Err(err) => {
                if self.reconcile_missing_projects(window, cx) {
                    return;
                }
                if let Some(proj) = self.model.projects.get_mut(ix) {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
                if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                    if self
                        .model
                        .workspace_member_project_indices(ws_ix)
                        .contains(&ix)
                    {
                        self.sync_workspace_summary_view(ws_ix, false, window, cx);
                    }
                } else if self.model.active_project_ix == Some(ix) {
                    self.sync_project_summary_view(false, window, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn restore_pending_output_selection(&mut self, project_key: &Path, ix: usize) {
        let Some((target_id, rel_path)) = self.pending_output_restore.remove(project_key) else {
            return;
        };
        let Some(proj) = self.model.projects.get_mut(ix) else {
            return;
        };
        let Some(report) = proj.report.as_ref() else {
            return;
        };
        let found = report.targets.iter().enumerate().find_map(|(ti, t)| {
            if t.target_id != target_id {
                return None;
            }
            t.files
                .iter()
                .position(|f| f.relative_path == rel_path)
                .map(|fi| (ti, fi))
        });
        if let Some((t_ix, f_ix)) = found {
            proj.set_active_output(t_ix, f_ix);
        }
    }

    pub(super) fn render_center_editor(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.editing_ai_prompts {
            return v_flex()
                .size_full()
                .bg(cx.theme().background)
                .child(self.prompts_editor.clone());
        }
        let is_workspace_summary = self.model.is_viewing_workspace_summary();
        let is_workspace_config = is_workspace_summary && self.editing_workspace_config;
        let is_project_summary = self.model.is_viewing_project_summary();
        let is_summary = (is_workspace_summary && !is_workspace_config) || is_project_summary;
        let is_output = self.model.is_viewing_output();
        let is_ai_running = self.is_any_ai_control_active();
        let is_ai_locked = !is_workspace_summary && self.is_active_project_ai_locked();
        let is_config_file = !is_workspace_summary && self.is_active_config_file();
        let config_mode = self.effective_config_editor_mode();

        let (status_path, status_locale, status_language, output_format_label) = if let Some(ws_ix) =
            self.model.active_workspace_summary_ix
            && let Some(ws) = self.model.workspaces.get(ws_ix)
        {
            let member_count = self.model.workspace_member_project_indices(ws_ix).len();
            let projects_badge = tf(
                keys::SUMMARY_WORKSPACE_PROJECTS_COUNT,
                &[("count", member_count.into())],
            );
            let label = if is_workspace_config {
                t(keys::WS_CONFIG_EDITOR_TITLE)
            } else {
                t(keys::SUMMARY_WORKSPACE_VIEW_LABEL)
            };
            (ws.name.clone(), None, Some(label), Some(projects_badge))
        } else if is_project_summary {
            let project_name = self
                .model
                .active_project()
                .map(|p| p.config.project.name.clone())
                .unwrap_or_else(|| t(keys::SUMMARY_VIEW_LABEL));
            let locale = self
                .model
                .active_project()
                .map(|p| p.config.project.source_locale.clone())
                .filter(|s| !s.is_empty());
            let output_summary = self
                .model
                .active_project()
                .and_then(|p| p.report.as_ref())
                .map(|r| {
                    let target_count = r.targets.len();
                    let file_count: usize = r.targets.iter().map(|t| t.files.len()).sum();
                    tf(
                        keys::STATUS_OUTPUT_SUMMARY,
                        &[
                            ("targets", target_count.into()),
                            ("files", file_count.into()),
                        ],
                    )
                });
            (
                project_name,
                locale,
                Some(t(keys::SUMMARY_VIEW_LABEL)),
                output_summary,
            )
        } else if let Some((target, file)) = self.model.active_output_file() {
            let path = self
                .model
                .active_project()
                .map(|p| p.output_display_path(target, file))
                .unwrap_or_else(|| file.relative_path.display().to_string());
            let lang_label = PolyglotLanguage::from_target_file(target.format, &file.relative_path)
                .display_name();
            (
                path,
                None,
                Some(lang_label),
                Some(target_format_label(target.format)),
            )
        } else if let Some(path) = self.model.active_file() {
            let rel = self
                .model
                .active_project()
                .and_then(|proj| path.strip_prefix(&proj.root_dir).ok())
                .unwrap_or(path)
                .display()
                .to_string();
            let lang = PolyglotLanguage::from_source_path(path);
            let locale = self.model.active_file_locale().map(str::to_owned);
            let output_summary = self
                .model
                .active_project()
                .and_then(|p| p.report.as_ref())
                .map(|r| {
                    let target_count = r.targets.len();
                    let file_count: usize = r.targets.iter().map(|t| t.files.len()).sum();
                    tf(
                        keys::STATUS_OUTPUT_SUMMARY,
                        &[
                            ("targets", target_count.into()),
                            ("files", file_count.into()),
                        ],
                    )
                });
            (rel, locale, Some(lang.display_name()), output_summary)
        } else {
            (t(keys::EDITOR_NO_FILE), None, None, None)
        };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .when(is_ai_running, |col| {
                col.child(
                    h_flex()
                        .h(rems(crate::PANEL_TITLE_BAR_HEIGHT_REMS))
                        .px_3()
                        .border_b_1()
                        .border_color(cx.theme().primary.opacity(0.35))
                        .bg(cx.theme().primary.opacity(0.10))
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .child(Spinner::new().xsmall().color(cx.theme().primary))
                                .child(
                                    Icon::new(IconName::Bot)
                                        .size_3p5()
                                        .text_color(cx.theme().primary),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .truncate()
                                        .child(t(keys::BANNER_AI_CONTROL_MESSAGE)),
                                ),
                        )
                        .child(with_tooltip(
                            "ai-control-banner-stop-tip",
                            t(keys::TOOLTIP_EDITOR_AI_STOP),
                            Button::new("ai-control-banner-stop-btn")
                                .accessibility_id("editor.ai-lock.stop")
                                .xsmall()
                                .danger()
                                .icon(IconName::Square)
                                .label(t(keys::AI_CHAT_STOP_BTN))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.ai_session.streaming {
                                        this.stop_active_ai_turn(window, cx);
                                    } else if this.is_message_editor_translating() {
                                        this.cancel_background_message_translation(cx);
                                    }
                                })),
                        )),
                )
            })
            .child(
                if let Some((proj_ix, name, path_str)) = (!is_workspace_summary)
                    .then(|| {
                        self.model.active_project_ix.and_then(|ix| {
                            self.model
                                .projects
                                .get(ix)
                                .filter(|p| p.is_missing)
                                .map(|p| {
                                    (
                                        ix,
                                        p.config.project.name.clone(),
                                        p.root_dir.display().to_string(),
                                    )
                                })
                        })
                    })
                    .flatten()
                {
                    self.render_missing_project_state(proj_ix, name, path_str, cx)
                } else if is_workspace_config {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(self.workspace_config_editor.clone())
                        .into_any_element()
                } else if is_summary {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(self.project_summary.clone())
                        .into_any_element()
                } else if matches!(
                    self.model
                        .active_project()
                        .and_then(|p| p.active_doc.as_ref()),
                    Some(ActiveDocument::Glossary { .. })
                ) {
                    div()
                        .id("editor-glossary-wrap")
                        .accessibility_id("editor.glossary")
                        .flex_1()
                        .min_h_0()
                        .child(self.glossary_view.clone())
                        .into_any_element()
                } else if is_output {
                    div()
                        .id("editor-output-wrap")
                        .accessibility_id("editor.output")
                        .flex_1()
                        .min_h_0()
                        .child(
                            Editor::new(&self.output_editor)
                                .aria_label(t(keys::TOOLTIP_EDITOR_OUTPUT))
                                .readonly(true)
                                .bordered(false)
                                .size_full(),
                        )
                        .into_any_element()
                } else if is_config_file {
                    let config_err = self
                        .model
                        .active_project()
                        .and_then(|p| p.config_error.clone());
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .child(self.render_project_config_header(config_mode, cx))
                        .child(if config_mode == ConfigEditorMode::Gui {
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(self.config_editor.clone())
                                .into_any_element()
                        } else {
                            v_flex()
                                .flex_1()
                                .min_h_0()
                                .when_some(config_err, |col, err| {
                                    col.child(
                                        h_flex()
                                            .w_full()
                                            .px_3()
                                            .py_2()
                                            .gap_2()
                                            .items_start()
                                            .border_b_1()
                                            .border_color(cx.theme().danger.opacity(0.45))
                                            .bg(cx.theme().danger.opacity(0.10))
                                            .child(
                                                Icon::new(IconName::TriangleAlert)
                                                    .size_4()
                                                    .mt(px(1.))
                                                    .text_color(cx.theme().danger),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .text_color(cx.theme().danger)
                                                    .child(err),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .id("editor-source-wrap")
                                        .accessibility_id("editor.source")
                                        .flex_1()
                                        .min_h_0()
                                        .child(
                                            Editor::new(&self.source_editor)
                                                .aria_label(t(keys::TOOLTIP_EDITOR_SOURCE))
                                                .readonly(is_ai_locked)
                                                .bordered(false)
                                                .size_full(),
                                        ),
                                )
                                .into_any_element()
                        })
                        .into_any_element()
                } else if self.model.active_file().is_some() {
                    self.render_source_editor_with_notes(is_ai_locked, cx)
                } else {
                    self.render_launch_view(window, cx)
                },
            )
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .min_h(px(26.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().tab_bar)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(status_path),
                            )
                            .when_some(status_locale, |row, loc| {
                                row.child(Tag::secondary().small().child(loc))
                            })
                            .when_some(status_language, |row, lang| {
                                row.child(Tag::secondary().small().outline().child(lang))
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1p5()
                            .when(
                                !is_output
                                    && self.model.active_file().is_some_and(|p| {
                                        !p.file_name().is_some_and(|n| {
                                            n.eq_ignore_ascii_case("polyglot.toml")
                                        })
                                    }),
                                |row| {
                                    let note_count = self.file_notes_cards.len();
                                    let label = if note_count > 0 {
                                        format!(
                                            "{} ({note_count})",
                                            t(keys::EDITOR_NOTES_TOGGLE_BTN)
                                        )
                                    } else {
                                        t(keys::EDITOR_NOTES_TOGGLE_BTN)
                                    };
                                    row.child(with_tooltip(
                                        "source-editor-notes-tip",
                                        t(keys::TOOLTIP_EDITOR_NOTES_TOGGLE),
                                        Button::new("source-editor-notes-btn")
                                            .accessibility_id("editor.notes-toggle")
                                            .accessibility_label(t(
                                                keys::TOOLTIP_EDITOR_NOTES_TOGGLE,
                                            ))
                                            .xsmall()
                                            .when(self.is_file_notes_open(), |b| b.primary())
                                            .when(!self.is_file_notes_open(), |b| b.ghost())
                                            .label(label)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_file_notes_pane(cx);
                                            })),
                                    ))
                                },
                            )
                            .when(
                                !is_output && !is_ai_locked && self.pending_source_save.is_some(),
                                |row| {
                                    row.child(crate::status_chip(
                                        t(keys::PREVIEW_UNSAVED_BADGE),
                                        cx.theme().warning,
                                        cx,
                                    ))
                                    .child(with_tooltip(
                                        "source-editor-save-tip",
                                        t(keys::TOOLTIP_EDITOR_SAVE),
                                        Button::new("source-editor-save-btn")
                                            .accessibility_id("editor.save")
                                            .accessibility_label(t(keys::EDITOR_SAVE_BTN))
                                            .primary()
                                            .xsmall()
                                            .label(t(keys::EDITOR_SAVE_BTN))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_active_source_file(window, cx);
                                            })),
                                    ))
                                },
                            )
                            .when(is_ai_locked && !is_output, |row| {
                                row.child(
                                    Tag::warning()
                                        .small()
                                        .outline()
                                        .child(t(keys::STATUS_AI_READONLY)),
                                )
                            })
                            .when(is_output, |row| {
                                row.child(
                                    Tag::warning()
                                        .small()
                                        .outline()
                                        .child(t(keys::STATUS_READ_ONLY)),
                                )
                            })
                            .when_some(output_format_label, |row, label| {
                                row.child(Tag::secondary().small().child(label))
                            }),
                    ),
            )
    }

    pub(super) fn render_project_config_header(
        &self,
        config_mode: ConfigEditorMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let can_close = self
            .model
            .active_project()
            .is_some_and(|p| p.is_configured && p.config_error.is_none());
        let active_proj_ix = self.model.active_project_ix;

        PanelTitleBar::new("project-config-title-bar")
            .test_support()
            .right_gap(px(8.0))
            .left(
                Icon::new(IconName::FileCog)
                    .size_4()
                    .text_color(cx.theme().primary),
            )
            .left(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::CONFIG_EDITOR_TITLE)),
            )
            .left(Tag::secondary().small().outline().child("polyglot.toml"))
            .right(self.render_config_mode_tabs(config_mode, cx))
            .right(with_tooltip(
                "project-config-close-tip",
                t(keys::TOOLTIP_CONFIG_CLOSE),
                Button::new("project-config-close-btn")
                    .accessibility_id("config.close")
                    .accessibility_label(t(keys::WS_CONFIG_CLOSE_BTN))
                    .xsmall()
                    .ghost()
                    .icon(IconName::X)
                    .disabled(!can_close)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(proj_ix) = active_proj_ix {
                            this.open_project_overview(proj_ix, window, cx);
                        }
                    })),
            ))
            .build(cx)
    }

    pub(super) fn render_config_mode_tabs(
        &self,
        config_mode: ConfigEditorMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected_ix = match config_mode {
            ConfigEditorMode::Gui => 0,
            ConfigEditorMode::Toml => 1,
        };
        TabBar::new("config-editor-mode-tabs")
            .segmented()
            .xsmall()
            .selected_index(selected_ix)
            .child(
                Tab::new()
                    .accessibility_id("editor.config-mode.gui")
                    .aria_label(t(keys::CONFIG_MODE_GUI))
                    .tooltip(text_tooltip(t(keys::TOOLTIP_CONFIG_MODE_GUI)))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .label(t(keys::CONFIG_MODE_GUI)),
            )
            .child(
                Tab::new()
                    .accessibility_id("editor.config-mode.toml")
                    .aria_label(t(keys::CONFIG_MODE_TOML))
                    .tooltip(text_tooltip(t(keys::TOOLTIP_CONFIG_MODE_TOML)))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .label(t(keys::CONFIG_MODE_TOML)),
            )
            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                let next = if *ix == 0 {
                    ConfigEditorMode::Gui
                } else {
                    ConfigEditorMode::Toml
                };
                this.set_config_editor_mode(next, window, cx);
            }))
    }

    pub(super) fn render_missing_project_state(
        &self,
        proj_ix: usize,
        project_name: String,
        path_str: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .id("editor-missing-project")
            .test_support()
            .accessibility_id("editor.missing-project")
            .flex_1()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size_8()
                    .text_color(cx.theme().warning),
            )
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::EDITOR_MISSING_PROJECT_HEADING)),
            )
            .child(
                div()
                    .max_w(px(440.))
                    .text_xs()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        keys::EDITOR_MISSING_PROJECT_BODY,
                        &[("name", project_name.into()), ("path", path_str.into())],
                    )),
            )
            .child(with_tooltip(
                "missing-project-close-tip",
                t(keys::TOOLTIP_EDITOR_MISSING_PROJECT_CLOSE),
                Button::new("missing-project-close-btn")
                    .accessibility_id("editor.missing-project.close")
                    .small()
                    .outline()
                    .icon(IconName::X)
                    .label(t(keys::EDITOR_MISSING_PROJECT_CLOSE_BTN))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_project_tab(proj_ix, window, cx);
                    })),
            ))
            .into_any_element()
    }

    /// Returns `true` when the center-pane AI Prompts editor is open.
    pub fn is_prompts_editor_open(&self) -> bool {
        self.editing_ai_prompts
    }

    /// Returns a handle to the center-pane [`PromptsEditorView`] entity.
    pub fn prompts_editor(&self) -> Entity<PromptsEditorView> {
        self.prompts_editor.clone()
    }

    /// Returns the effective quick prompts currently displayed in the AI chat panel.
    pub fn effective_quick_prompts_list(&self) -> Vec<QuickPromptItem> {
        effective_quick_prompts(self.custom_quick_prompts.as_deref())
    }

    /// Opens the global AI Prompts editor in the center pane on `tab`.
    pub fn open_prompts_editor(
        &mut self,
        tab: PromptsEditorTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_editor_visible(cx);
        self.editing_ai_prompts = true;
        self.reload_ai_prompts_from_disk(cx);
        let preview = self.build_effective_system_prompt_preview();
        self.prompts_editor.update(cx, |editor, cx| {
            editor.reload_from_disk(preview, window, cx);
            editor.set_active_tab(tab, window, cx);
        });
        cx.notify();
    }

    /// Closes the AI Prompts editor and returns to the active project/workspace document.
    pub fn close_prompts_editor(&mut self, cx: &mut Context<Self>) {
        if !self.editing_ai_prompts {
            return;
        }
        self.editing_ai_prompts = false;
        cx.notify();
    }

    pub(super) fn reload_ai_prompts_from_disk(&mut self, cx: &App) {
        let (sys_path, quick_path) = {
            let editor = self.prompts_editor.read(cx);
            (
                editor.system_path().to_path_buf(),
                editor.quick_path().to_path_buf(),
            )
        };
        self.custom_system_prompt = load_system_prompt_from(&sys_path);
        self.custom_quick_prompts = load_quick_prompts_from(&quick_path);
    }

    pub(super) fn build_effective_system_prompt_preview(&self) -> String {
        let (prompt_ctx, _, _) = self.build_active_ai_scope();
        system_prompt_for_scope_with_custom(prompt_ctx.as_ref(), Some(&self.custom_system_prompt))
    }

    pub(super) fn on_prompts_editor_event(
        &mut self,
        _: &Entity<PromptsEditorView>,
        event: &PromptsEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PromptsEditorEvent::Changed => {
                self.reload_ai_prompts_from_disk(cx);
                let preview = self.build_effective_system_prompt_preview();
                self.prompts_editor.update(cx, |editor, cx| {
                    editor.set_effective_preview(preview, cx);
                });
                cx.notify();
            }
            PromptsEditorEvent::RequestImport(tab) => {
                self.prompt_import_ai_prompt(*tab, window, cx);
            }
            PromptsEditorEvent::RequestExport(tab) => {
                self.prompt_export_ai_prompt(*tab, window, cx);
            }
            PromptsEditorEvent::RequestReset(tab) => {
                self.confirm_reset_ai_prompt(*tab, window, cx);
            }
            PromptsEditorEvent::Close => {
                self.close_prompts_editor(cx);
            }
        }
    }

    pub(super) fn prompt_import_ai_prompt(
        &mut self,
        tab: PromptsEditorTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let target_path = match tab {
            PromptsEditorTab::System => self.prompts_editor.read(cx).system_path().to_path_buf(),
            PromptsEditorTab::QuickPrompts => {
                self.prompts_editor.read(cx).quick_path().to_path_buf()
            }
        };
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(src_path) = paths.into_iter().next() else {
                return;
            };
            let content = std::fs::read_to_string(&src_path);
            let _ = this.update_in(cx, |studio, window, cx| match content {
                Ok(markdown) => match save_prompt_markdown_to(&target_path, &markdown) {
                    Ok(()) => {
                        studio.reload_ai_prompts_from_disk(cx);
                        let preview = studio.build_effective_system_prompt_preview();
                        studio.prompts_editor.update(cx, |editor, cx| {
                            editor.reload_from_disk(preview, window, cx);
                        });
                        window.push_notification(
                            Notification::success(tf(
                                keys::NOTIFICATION_PROMPTS_IMPORTED,
                                &[("file", tab.file_name().into())],
                            )),
                            cx,
                        );
                        cx.notify();
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(tf(
                                keys::NOTIFICATION_PROMPTS_IO_ERROR,
                                &[("error", err.to_string().into())],
                            )),
                            cx,
                        );
                    }
                },
                Err(err) => {
                    window.push_notification(
                        Notification::error(tf(
                            keys::NOTIFICATION_PROMPTS_IO_ERROR,
                            &[("error", err.to_string().into())],
                        )),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub(super) fn prompt_export_ai_prompt(
        &mut self,
        tab: PromptsEditorTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        let markdown = self
            .prompts_editor
            .read(cx)
            .current_markdown_for_tab(tab, cx);
        let file_name = tab.file_name();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let dest = dir.join(file_name);
            let write_res = save_prompt_markdown_to(&dest, &markdown);
            let _ = cx.update(|window, cx| match write_res {
                Ok(()) => {
                    window.push_notification(
                        Notification::success(tf(
                            keys::NOTIFICATION_PROMPTS_EXPORTED,
                            &[("file", file_name.into())],
                        )),
                        cx,
                    );
                }
                Err(err) => {
                    window.push_notification(
                        Notification::error(tf(
                            keys::NOTIFICATION_PROMPTS_IO_ERROR,
                            &[("error", err.to_string().into())],
                        )),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub(super) fn confirm_reset_ai_prompt(
        &mut self,
        tab: PromptsEditorTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let studio = cx.entity().clone();
        let body = match tab {
            PromptsEditorTab::System => t(keys::DIALOG_RESET_SYSTEM_PROMPT_BODY),
            PromptsEditorTab::QuickPrompts => t(keys::DIALOG_RESET_QUICK_PROMPTS_BODY),
        };
        self.open_studio_dialog(window, cx, move |dialog, _, cx| {
            let studio_confirm = studio.clone();
            dialog
                .title(t(keys::DIALOG_RESET_PROMPTS_TITLE))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(body.clone()),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("reset-prompts-cancel")
                                .accessibility_id("dialog.reset-prompts.cancel")
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("reset-prompts-confirm")
                                .accessibility_id("dialog.reset-prompts.confirm")
                                .danger()
                                .label(t(keys::DIALOG_RESET_PROMPTS_CONFIRM))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    studio_confirm.update(cx, |s, cx| {
                                        s.reset_ai_prompt_file(tab, window, cx);
                                    });
                                }),
                        ),
                )
        });
    }

    /// Resets the prompt file for `tab` back to Polyglot's built-in defaults and reloads the editor.
    pub fn reset_ai_prompt_file(
        &mut self,
        tab: PromptsEditorTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = match tab {
            PromptsEditorTab::System => self.prompts_editor.read(cx).system_path().to_path_buf(),
            PromptsEditorTab::QuickPrompts => {
                self.prompts_editor.read(cx).quick_path().to_path_buf()
            }
        };
        match reset_prompt_file(&path) {
            Ok(()) => {
                self.reload_ai_prompts_from_disk(cx);
                let preview = self.build_effective_system_prompt_preview();
                self.prompts_editor.update(cx, |editor, cx| {
                    editor.reload_from_disk(preview, window, cx);
                });
                window.push_notification(
                    Notification::success(tf(
                        keys::NOTIFICATION_PROMPTS_RESET,
                        &[("file", tab.file_name().into())],
                    )),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(tf(
                        keys::NOTIFICATION_PROMPTS_IO_ERROR,
                        &[("error", err.to_string().into())],
                    )),
                    cx,
                );
            }
        }
    }
}

fn extract_plain_text_locale_and_rel(source_root: &Path, path: &Path) -> Option<(String, String)> {
    let rel_under_source = path.strip_prefix(source_root).ok()?;
    let mut comps = rel_under_source.components();
    let std::path::Component::Normal(loc_os) = comps.next()? else {
        return None;
    };
    let locale = loc_os.to_string_lossy().to_string();
    let rel_path = comps.as_path().to_string_lossy().replace('\\', "/");
    if locale.is_empty() || rel_path.is_empty() {
        return None;
    }
    Some((locale, rel_path))
}

fn spawn_human_document_persist(
    proj: &crate::workspace_model::LoadedProject,
    path: &Path,
    cx: &App,
) {
    let source_root = proj.root_dir.join(&proj.config.project.source_dir);
    let Some((locale, rel_path)) = extract_plain_text_locale_and_rel(&source_root, path) else {
        return;
    };
    let root_dir = proj.root_dir.clone();
    let config = proj.config.clone();
    let doc_path = path.to_path_buf();
    cx.background_executor()
        .spawn(async move {
            persist_human_document_edit(&root_dir, &config, &locale, &rel_path, &doc_path);
        })
        .detach();
}

fn persist_human_document_edit(
    root_dir: &Path,
    config: &polyglot_lib::PolyglotConfig,
    locale: &str,
    rel_path: &str,
    doc_path: &Path,
) {
    if let Ok(content) = std::fs::read_to_string(doc_path)
        && let Ok(mut store) = polyglot_lib::TranslationStore::open_default()
    {
        let _ = store.upsert_document_and_materialize(
            root_dir,
            config,
            locale,
            rel_path,
            &content,
            polyglot_lib::TranslationOrigin::Human,
        );
    }
}
