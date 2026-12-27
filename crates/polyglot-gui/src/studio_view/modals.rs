use super::*;

pub(super) type StudioProceedFn =
    Box<dyn FnOnce(&mut PolyglotStudio, &mut Window, &mut Context<PolyglotStudio>)>;
pub(super) type DeferredStudioAction = std::rc::Rc<std::cell::RefCell<Option<StudioProceedFn>>>;

fn remove_document_files_for_project(
    root_dir: &Path,
    config: &polyglot_lib::PolyglotConfig,
    rel_path: &str,
) -> Vec<PathBuf> {
    let source_root = root_dir.join(&config.project.source_dir);
    let mut locales: Vec<String> = config.project.locales.clone();
    if !locales
        .iter()
        .any(|l| l.eq_ignore_ascii_case(&config.project.source_locale))
    {
        locales.push(config.project.source_locale.clone());
    }
    let mut removed = Vec::new();
    for locale in locales {
        let candidate = source_root.join(&locale).join(rel_path);
        if candidate.is_file() {
            match std::fs::remove_file(&candidate) {
                Ok(()) => removed.push(candidate),
                Err(err) => {
                    warn!(
                        error = %err,
                        path = %candidate.display(),
                        "failed to delete document file"
                    );
                }
            }
        }
    }
    removed
}

pub(super) struct MessageEditorNeighbors {
    pub(super) prev: Option<(Option<usize>, String)>,
    pub(super) next: Option<(Option<usize>, String)>,
    pub(super) empty_filter: bool,
}

pub(super) struct PendingAutoTranslateAdvance {
    translated_target: (Option<usize>, String),
    next_candidates: Vec<(Option<usize>, String)>,
}

impl PendingAutoTranslateAdvance {
    fn matches(&self, project_ix: Option<usize>, key: &str) -> bool {
        message_target_matches(
            self.translated_target.0,
            &self.translated_target.1,
            project_ix,
            key,
        )
    }

    fn next_in(self, filtered: &[(Option<usize>, String)]) -> Option<(Option<usize>, String)> {
        self.next_candidates.into_iter().find(|(cand_p, cand_k)| {
            filtered
                .iter()
                .any(|(fp, fk)| message_target_matches(*fp, fk, *cand_p, cand_k))
        })
    }
}

fn message_target_matches(
    lhs_proj_ix: Option<usize>,
    lhs_key: &str,
    rhs_proj_ix: Option<usize>,
    rhs_key: &str,
) -> bool {
    lhs_key == rhs_key
        && (lhs_proj_ix == rhs_proj_ix || lhs_proj_ix.is_none() || rhs_proj_ix.is_none())
}

impl PolyglotStudio {
    /// Opens or closes the command palette modal.
    pub fn toggle_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.is_open(&OverlayId::CommandPalette) {
            self.close_command_palette(window, cx);
        } else {
            self.close_overlay_without_focus(&OverlayId::ProjectActionModal);
            self.close_overlay_without_focus(&OverlayId::ImportWizard);
            self.open_overlay(OverlayId::CommandPalette, window, cx);
            let palette_ctx = crate::command_palette::CommandPaletteContext {
                ai_available: self.is_ai_assistant_available(),
                can_enforce_protected: self.has_enforceable_protected_terms(),
                can_sync_keys: self.has_syncable_keys(),
                can_remove_stale_keys: self.has_stale_keys(),
                can_format_files: self.has_formattable_projects(),
            };
            self.command_palette.update(cx, |palette, cx| {
                palette.open(palette_ctx, window, cx);
            });
            cx.notify();
        }
    }

    pub(super) fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.overlays.is_open(&OverlayId::CommandPalette) {
            return;
        }
        self.close_overlay(&OverlayId::CommandPalette, window, cx);
    }

    pub(super) fn build_project_option(
        &self,
        ix: usize,
        indent_level: u8,
    ) -> Option<ProjectOption> {
        let proj = self.model.projects.get(ix)?;
        Some(ProjectOption {
            project_ix: ix,
            workspace_ix: None,
            indent_level,
            display_name: if !proj.draft.project.name.trim().is_empty() {
                proj.draft.project.name.clone()
            } else {
                proj.root_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| proj.root_dir.display().to_string())
            },
            source_locale: proj.draft.project.source_locale.clone().unwrap_or_default(),
            is_configured: proj.is_configured,
            is_locked: self.is_project_ai_running(&proj.config_path),
            source_ext: self
                .model
                .project_source_extension(ix)
                .unwrap_or("mf2")
                .to_string(),
            used_targets: proj.draft.targets.iter().map(|t| t.format).collect(),
            used_locales: project_used_locales(proj),
            enforceable_protected: proj
                .status_summary
                .as_ref()
                .map(polyglot_lib::ProjectStatusSummary::enforceable_protected_stats)
                .unwrap_or_default(),
            sync_keys: proj
                .status_summary
                .as_ref()
                .map(polyglot_lib::ProjectStatusSummary::sync_keys_stats)
                .unwrap_or_default(),
            stale_keys: proj
                .status_summary
                .as_ref()
                .map(polyglot_lib::ProjectStatusSummary::stale_keys_stats)
                .unwrap_or_default(),
            extra_key_samples: proj
                .status_summary
                .as_ref()
                .map(|s| collect_extra_key_samples(std::iter::once(s), 5))
                .unwrap_or_default(),
        })
    }

    pub(super) fn build_workspace_option(&self, workspace_ix: usize) -> Option<ProjectOption> {
        let ws = self.model.workspaces.get(workspace_ix)?;
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);
        let mut common_locales: Option<HashSet<String>> = None;
        let mut member_summaries = Vec::new();
        let mut any_configured = false;
        let mut any_unlocked_configured = false;

        for proj_ix in member_indices {
            let Some(proj) = self.model.projects.get(proj_ix) else {
                continue;
            };
            if !proj.is_configured {
                continue;
            }
            any_configured = true;
            if self.is_project_ai_running(&proj.config_path) {
                continue;
            }
            any_unlocked_configured = true;
            if let Some(summary) = proj.status_summary.as_ref() {
                member_summaries.push(summary);
            }
            let set = project_used_locales(proj);
            common_locales = Some(match common_locales {
                Some(prev) => prev.intersection(&set).cloned().collect(),
                None => set,
            });
        }

        Some(ProjectOption {
            project_ix: 0,
            workspace_ix: Some(workspace_ix),
            indent_level: 0,
            display_name: ws.name.clone(),
            source_locale: String::new(),
            is_configured: any_configured,
            is_locked: any_configured && !any_unlocked_configured,
            source_ext: String::new(),
            used_targets: HashSet::new(),
            used_locales: common_locales.unwrap_or_default(),
            enforceable_protected: polyglot_lib::enforceable_protected_stats_for_summaries(
                member_summaries.iter().copied(),
            ),
            sync_keys: polyglot_lib::sync_keys_stats_for_summaries(
                member_summaries.iter().copied(),
            ),
            stale_keys: polyglot_lib::stale_keys_stats_for_summaries(
                member_summaries.iter().copied(),
            ),
            extra_key_samples: collect_extra_key_samples(member_summaries, 5),
        })
    }

    pub(super) fn build_add_language_tree_options(&self) -> Vec<ProjectOption> {
        let mut options = Vec::new();
        let mut claimed_projects = HashSet::new();

        for workspace_ix in 0..self.model.workspaces.len() {
            let member_indices: Vec<usize> = self
                .model
                .workspace_member_project_indices(workspace_ix)
                .into_iter()
                .filter(|&proj_ix| claimed_projects.insert(proj_ix))
                .collect();
            if member_indices.is_empty() {
                continue;
            }
            if let Some(ws_option) = self.build_workspace_option(workspace_ix) {
                options.push(ws_option);
            }
            for proj_ix in member_indices {
                if let Some(proj_opt) = self.build_project_option(proj_ix, 1) {
                    options.push(proj_opt);
                }
            }
        }

        for proj_ix in 0..self.model.projects.len() {
            if !claimed_projects.contains(&proj_ix)
                && let Some(proj_opt) = self.build_project_option(proj_ix, 0)
            {
                options.push(proj_opt);
            }
        }

        options
    }

    pub(super) fn workspace_for_project(&self, proj_ix: usize) -> Option<usize> {
        (0..self.model.workspaces.len()).find(|&ws_ix| {
            self.model
                .workspace_member_project_indices(ws_ix)
                .contains(&proj_ix)
        })
    }

    pub(super) fn open_project_action_modal(
        &mut self,
        kind: ProjectActionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlay_without_focus(&OverlayId::CommandPalette);
        let supports_workspace = matches!(
            kind,
            ProjectActionKind::AddLanguage
                | ProjectActionKind::UpdateTranslations
                | ProjectActionKind::EnforceProtectedTerms
                | ProjectActionKind::SyncMissingKeys
                | ProjectActionKind::RemoveStaleKeys
                | ProjectActionKind::ManageDatabase
        );
        let options: Vec<ProjectOption> = if supports_workspace {
            self.build_add_language_tree_options()
        } else {
            (0..self.model.projects.len())
                .filter_map(|ix| self.build_project_option(ix, 0))
                .collect()
        };
        let active_ix = self.model.active_project_ix;
        let active_ws_ix = if supports_workspace {
            self.model
                .active_workspace_summary_ix
                .or_else(|| active_ix.and_then(|proj_ix| self.workspace_for_project(proj_ix)))
        } else {
            None
        };
        self.open_overlay(OverlayId::ProjectActionModal, window, cx);
        self.project_action_modal.update(cx, |modal, cx| {
            modal.open(kind, options, active_ix, active_ws_ix, window, cx);
        });
        cx.notify();
    }

    /// Opens the project action modal directly for the project at `project_ix`.
    pub fn open_project_action_modal_for_project(
        &mut self,
        kind: ProjectActionKind,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(option) = self.build_project_option(project_ix, 0) else {
            return;
        };
        if option.is_locked || (kind != ProjectActionKind::AddTarget && !option.is_configured) {
            return;
        }
        self.close_overlay_without_focus(&OverlayId::CommandPalette);
        self.open_overlay(OverlayId::ProjectActionModal, window, cx);
        self.project_action_modal.update(cx, |modal, cx| {
            modal.open_for_project(kind, option, window, cx);
        });
        cx.notify();
    }

    pub(super) fn open_add_language_modal_for_workspace(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(option) = self.build_workspace_option(workspace_ix) else {
            return;
        };
        if !option.is_selectable() {
            return;
        }
        self.close_overlay_without_focus(&OverlayId::CommandPalette);
        self.open_overlay(OverlayId::ProjectActionModal, window, cx);
        self.project_action_modal.update(cx, |modal, cx| {
            modal.open_for_project(ProjectActionKind::AddLanguage, option, window, cx);
        });
        cx.notify();
    }

    pub(super) fn close_project_action_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.overlays.is_open(&OverlayId::ProjectActionModal) {
            return;
        }
        self.close_overlay(&OverlayId::ProjectActionModal, window, cx);
    }

    /// Opens the interactive message editor for `key` in `project_ix` or the active project.
    ///
    /// If the message editor is already open with unsaved edits for a different key, prompts the
    /// user to save or discard before switching.
    pub fn open_message_editor(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same_key = self.message_editor_panel_open
            && self.message_editor_panel.read(cx).current_key() == Some(key)
            && self.message_editor_panel.read(cx).project_ix() == project_ix;
        if same_key {
            return;
        }
        let key_owned = key.to_string();
        self.guard_unsaved_message_editor(window, cx, move |studio, window, cx| {
            studio.open_message_editor_unchecked(project_ix, &key_owned, window, cx);
        });
    }

    pub(super) fn open_message_editor_unchecked(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let proj = project_ix
            .and_then(|ix| self.model.projects.get(ix))
            .or_else(|| self.model.active_project());
        let Some(proj) = proj else {
            return;
        };
        let Ok(catalog) = polyglot_lib::load_catalog(&proj.root_dir, &proj.config) else {
            return;
        };
        let store = self.open_translation_store().ok();
        let Some(snapshot) =
            glossary::build_preview_with_store(store.as_ref(), &proj.root_dir, &catalog, key)
        else {
            return;
        };
        let targets = proj.config.targets.clone();
        #[cfg(feature = "spellcheck")]
        let protected_terms: Arc<Vec<String>> = {
            let ws_root = self
                .model
                .workspaces
                .iter()
                .find(|ws| ws.member_config_paths.contains(&proj.config_path))
                .map(|ws| ws.root_dir.as_path());
            let terms =
                polyglot_lib::load_protected_terms_from_disk(&proj.root_dir, &proj.config, ws_root)
                    .map(|matcher| matcher.all_terms())
                    .unwrap_or_default();
            Arc::new(terms)
        };
        #[cfg(feature = "spellcheck")]
        let spellcheck_enabled = self.settings.spellcheck_enabled;
        #[cfg(feature = "spellcheck")]
        let learned_words = self.learned_spellcheck_words.clone();
        #[cfg(feature = "spellcheck")]
        let persist_allowed = !self.is_persist_disabled();
        #[cfg(feature = "spellcheck")]
        let on_learn_word: Option<crate::spellcheck::LearnWordCallback> =
            persist_allowed.then(|| {
                let learned_ref = learned_words.clone();
                Arc::new(move |_word: &str| {
                    let mut saved = GuiSettings::load();
                    let mut list: Vec<String> = learned_ref
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .iter()
                        .cloned()
                        .collect();
                    list.sort();
                    saved.learned_spellcheck_words = list;
                    let _ = saved.save();
                }) as crate::spellcheck::LearnWordCallback
            });
        let neighbors = self.resolve_message_editor_neighbors(project_ix, key, cx);
        let has_prev = neighbors.prev.is_some();
        let has_next = neighbors.next.is_some();
        let empty_filter = neighbors.empty_filter;
        let locale_filters = self
            .project_summary
            .read(cx)
            .active_locale_filters()
            .to_vec();
        self.pending_auto_translate_advance = None;
        self.close_overlay_without_focus(&OverlayId::CommandPalette);
        self.close_overlay_without_focus(&OverlayId::ProjectActionModal);
        self.close_overlay_without_focus(&OverlayId::ImportWizard);
        self.ensure_editor_visible(cx);
        if self.term_editor_panel_open {
            self.term_editor_panel_open = false;
            self.term_editor_panel.update(cx, |p, cx| p.clear(cx));
        }
        self.message_editor_panel_open = true;
        let ai_available = self.is_ai_assistant_available();
        let auto_translate_ready = self.settings.auto_translate_message_editor && ai_available;
        self.message_editor_panel.update(cx, |modal, cx| {
            #[cfg(feature = "spellcheck")]
            modal.configure_spellcheck(
                spellcheck_enabled,
                protected_terms,
                learned_words,
                on_learn_word,
                cx,
            );
            modal.set_ai_available(ai_available, cx);
            modal.set_auto_translate_enabled(auto_translate_ready);
            modal.open_for_project_with_context(
                project_ix, snapshot, targets, has_prev, has_next, window, cx,
            );
            modal.set_locale_filters(locale_filters, window, cx);
            if empty_filter {
                modal.set_navigation_state(false, false, true, cx);
            }
        });
        self.project_summary.update(cx, |summary, cx| {
            if summary.selected_message_count() <= 1 {
                summary.set_selected_message(project_ix, Some(key.to_string()), cx);
            }
        });
        self.load_message_editor_notes(project_ix, key, window, cx);
        cx.notify();
    }

    pub(super) fn load_message_editor_notes(
        &self,
        project_ix: Option<usize>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        let root_dir = proj.root_dir.clone();
        let db_path = self.db_path.clone();
        let key_owned = key.to_string();
        let panel = self.message_editor_panel.clone();
        cx.spawn_in(window, async move |_this, cx| {
            let notes: std::collections::BTreeMap<String, String> = cx
                .background_spawn(async move {
                    let store = match db_path.as_deref() {
                        Some(p) => TranslationStore::open_at(p).ok(),
                        None => TranslationStore::open_default().ok(),
                    };
                    let Some(store) = store else {
                        return std::collections::BTreeMap::new();
                    };
                    let Ok(Some(rec)) = store.get_project_by_root(&root_dir) else {
                        return std::collections::BTreeMap::new();
                    };
                    store
                        .list_message_notes_for_key(rec.id, &key_owned)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(loc, n)| (loc, n.body))
                        .collect()
                })
                .await;
            panel.update(cx, |p, cx| {
                p.set_locale_notes(notes, cx);
            });
        })
        .detach();
    }

    fn finish_note_save_refresh(&mut self, cx: &mut Context<Self>) {
        self.invalidate_history_cache();
        if self.show_history {
            self.schedule_history_refresh(history::HistoryRefreshReason::ExplicitControl, cx);
        }
        self.reload_active_file_notes(cx);
        self.refresh_notes_panel(cx);
        self.refresh_summary_noted_targets(cx);
    }

    pub(super) fn go_to_message_in_locale_file(
        &mut self,
        project_ix: Option<usize>,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        if let Some(proj_ix) = project_ix {
            self.focus_project_from_tree(proj_ix, false, window, cx);
        }
        self.model.clear_workspace_summary();
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        let span = self
            .message_editor_panel
            .read(cx)
            .locale_span(locale)
            .filter(|s| s.file.is_some())
            .or_else(|| {
                proj.files_by_locale
                    .iter()
                    .find(|(loc, _)| loc.eq_ignore_ascii_case(locale))
                    .and_then(|(_, files)| files.first())
                    .map(|p| polyglot_lib::SpanInfo {
                        file: Some(p.clone()),
                        line: None,
                        column: None,
                        byte_range: None,
                    })
            });
        if let Some(span) = span {
            self.jump_to_span_in_source_editor(&span, window, cx);
        }
    }

    pub(super) fn save_message_editor_note(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        locale: String,
        body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        let root_dir = proj.root_dir.clone();
        let config = proj.config.clone();
        let db_path = self.db_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let mut store = match db_path.as_deref() {
                        Some(p) => TranslationStore::open_at(p)?,
                        None => TranslationStore::open_default()?,
                    };
                    store.upsert_message_note(&root_dir, &config, &locale, &key, &body)?;
                    Ok::<_, polyglot_lib::PolyglotError>(())
                })
                .await;
            if let Err(err) = res {
                warn!(error = %err, "failed to persist locale message note");
                return;
            }
            let _ = this.update_in(cx, |studio, _window, cx| {
                studio.finish_note_save_refresh(cx);
            });
        })
        .detach();
    }

    pub(super) fn sync_message_editor_auto_translate_flag(&mut self, cx: &mut Context<Self>) {
        let ai_available = self.is_ai_assistant_available();
        let ready = self.settings.auto_translate_message_editor && ai_available;
        self.message_editor_panel.update(cx, |panel, cx| {
            panel.set_ai_available(ai_available, cx);
            panel.set_auto_translate_enabled(ready);
        });
    }

    pub(super) fn resolve_message_editor_neighbors(
        &self,
        project_ix: Option<usize>,
        current_key: &str,
        cx: &App,
    ) -> MessageEditorNeighbors {
        let summary = self.project_summary.read(cx);
        let has_active_filter = summary.has_active_message_filter();
        let filtered = summary.filtered_message_targets();
        if has_active_filter {
            if filtered.is_empty() {
                return MessageEditorNeighbors {
                    prev: None,
                    next: None,
                    empty_filter: true,
                };
            }
            if let Some(pos) = filtered.iter().position(|(p, k)| {
                k == current_key && (*p == project_ix || p.is_none() || project_ix.is_none())
            }) {
                return MessageEditorNeighbors {
                    prev: pos.checked_sub(1).and_then(|i| filtered.get(i).cloned()),
                    next: filtered.get(pos + 1).cloned(),
                    empty_filter: false,
                };
            }
            return MessageEditorNeighbors {
                prev: None,
                next: filtered.first().cloned(),
                empty_filter: false,
            };
        }
        if !filtered.is_empty()
            && let Some(pos) = filtered.iter().position(|(p, k)| {
                k == current_key && (*p == project_ix || p.is_none() || project_ix.is_none())
            })
        {
            return MessageEditorNeighbors {
                prev: pos.checked_sub(1).and_then(|i| filtered.get(i).cloned()),
                next: filtered.get(pos + 1).cloned(),
                empty_filter: false,
            };
        }
        MessageEditorNeighbors {
            prev: self.find_prev_message_target(project_ix, current_key),
            next: self.find_next_message_target(project_ix, current_key),
            empty_filter: false,
        }
    }

    fn advance_after_untranslated_auto_translate(
        &mut self,
        pending: PendingAutoTranslateAdvance,
        filtered: &[(Option<usize>, String)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((next_proj_ix, next_key)) = pending.next_in(filtered) {
            self.open_message_editor_unchecked(next_proj_ix, &next_key, window, cx);
        } else {
            self.message_editor_panel.update(cx, |m, cx| {
                m.set_navigation_state(false, false, true, cx);
            });
        }
    }

    fn auto_save_open_message_editor_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_unsaved = self.message_editor_panel.read(cx).has_unsaved_changes();
        let has_error = self.message_editor_panel.read(cx).has_edit_error();
        if !has_unsaved || has_error {
            return;
        }
        let (proj_ix, cur_key, edits) = self.message_editor_panel.update(cx, |m, cx| {
            let pix = m.project_ix();
            let k = m.current_key().unwrap_or_default().to_string();
            let ed = m.take_unsaved_edits(window, cx);
            (pix, k, ed)
        });
        if !edits.is_empty() && !cur_key.is_empty() {
            self.save_message_editor_edits(proj_ix, cur_key, edits, window, cx);
        }
    }

    pub(super) fn sync_message_editor_with_filters(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.message_editor_panel_open {
            return;
        }
        if self.message_editor_panel.read(cx).is_translating_current() {
            return;
        }
        let (has_active_filter, active_filter, filtered, locale_filters) = {
            let summary = self.project_summary.read(cx);
            (
                summary.has_active_message_filter(),
                summary.active_message_filter(),
                summary.filtered_message_targets(),
                summary.active_locale_filters().to_vec(),
            )
        };
        self.message_editor_panel.update(cx, |m, cx| {
            m.set_locale_filters(locale_filters, window, cx);
        });
        let (cur_proj_ix, cur_key, was_empty_notice) = {
            let modal = self.message_editor_panel.read(cx);
            (
                modal.project_ix(),
                modal.current_key().map(str::to_string),
                modal.is_empty_filter_notice(),
            )
        };

        if has_active_filter && filtered.is_empty() {
            self.pending_auto_translate_advance = None;
            self.auto_save_open_message_editor_edits(window, cx);
            self.message_editor_panel.update(cx, |m, cx| {
                m.set_navigation_state(false, false, true, cx);
            });
            return;
        }

        if was_empty_notice && let Some((first_proj_ix, first_key)) = filtered.first().cloned() {
            self.pending_auto_translate_advance = None;
            self.open_message_editor_unchecked(first_proj_ix, &first_key, window, cx);
            return;
        }

        let Some(ref key) = cur_key else {
            return;
        };

        let contains_current = !has_active_filter
            || filtered
                .iter()
                .any(|(p, k)| message_target_matches(*p, k, cur_proj_ix, key));
        if !contains_current {
            self.auto_save_open_message_editor_edits(window, cx);
            let pending = self.pending_auto_translate_advance.take().filter(|p| {
                active_filter == crate::project_summary::SummaryFilter::Untranslated
                    && p.matches(cur_proj_ix, key)
            });
            if let Some(pending) = pending {
                self.advance_after_untranslated_auto_translate(pending, &filtered, window, cx);
                return;
            }
            if let Some((first_proj_ix, first_key)) = filtered.first().cloned() {
                self.open_message_editor_unchecked(first_proj_ix, &first_key, window, cx);
            }
            return;
        }

        let neighbors = self.resolve_message_editor_neighbors(cur_proj_ix, key, cx);
        self.message_editor_panel.update(cx, |m, cx| {
            m.set_navigation_state(
                neighbors.prev.is_some(),
                neighbors.next.is_some(),
                neighbors.empty_filter,
                cx,
            );
        });
    }

    /// Refreshes the open Message editor snapshot from disk when `compiled_proj_ix` finishes
    /// compiling (unless the user has unsaved edits or an active inline edit / AI translation).
    pub(super) fn refresh_open_message_editor_snapshot_for_project(
        &mut self,
        compiled_proj_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.message_editor_panel_open {
            return;
        }
        let (panel_proj_ix, key, busy) = {
            let panel = self.message_editor_panel.read(cx);
            (
                panel.project_ix(),
                panel.current_key().map(str::to_string),
                panel.has_unsaved_changes()
                    || panel.editing_locale().is_some()
                    || panel.is_translating_current(),
            )
        };
        if busy {
            return;
        }
        let Some(key) = key else {
            return;
        };
        let target_proj_ix = panel_proj_ix.or(self.model.active_project_ix);
        if target_proj_ix != Some(compiled_proj_ix) {
            return;
        }
        let Some(proj) = self.model.projects.get(compiled_proj_ix) else {
            return;
        };
        let Ok(catalog) = polyglot_lib::load_catalog(&proj.root_dir, &proj.config) else {
            return;
        };
        let store = self.open_translation_store().ok();
        let Some(snapshot) =
            glossary::build_preview_with_store(store.as_ref(), &proj.root_dir, &catalog, &key)
        else {
            return;
        };
        self.message_editor_panel.update(cx, |panel, cx| {
            panel.refresh_snapshot_preserving_state(snapshot, window, cx);
        });
    }

    pub(super) fn find_prev_message_target(
        &self,
        project_ix: Option<usize>,
        current_key: &str,
    ) -> Option<(Option<usize>, String)> {
        let cur_ix = project_ix.or(self.model.active_project_ix)?;
        let proj = self.model.projects.get(cur_ix)?;
        if let Ok(catalog) = polyglot_lib::load_catalog(&proj.root_dir, &proj.config)
            && let Some(prev_key) = polyglot_lib::previous_message_key(&catalog, current_key)
        {
            return Some((project_ix, prev_key));
        }
        if self.model.projects.len() > 1 {
            for prev_ix in (0..cur_ix).rev() {
                if let Some(prev_proj) = self.model.projects.get(prev_ix)
                    && let Ok(prev_cat) =
                        polyglot_lib::load_catalog(&prev_proj.root_dir, &prev_proj.config)
                    && let Some(last_key) = polyglot_lib::ordered_message_keys(&prev_cat)
                        .into_iter()
                        .last()
                {
                    return Some((Some(prev_ix), last_key));
                }
            }
        }
        None
    }

    pub(super) fn find_next_message_target(
        &self,
        project_ix: Option<usize>,
        current_key: &str,
    ) -> Option<(Option<usize>, String)> {
        let cur_ix = project_ix.or(self.model.active_project_ix)?;
        let proj = self.model.projects.get(cur_ix)?;
        if let Ok(catalog) = polyglot_lib::load_catalog(&proj.root_dir, &proj.config)
            && let Some(next_key) = polyglot_lib::next_message_key(&catalog, current_key)
        {
            return Some((project_ix, next_key));
        }
        if self.model.projects.len() > 1 {
            for next_ix in (cur_ix + 1)..self.model.projects.len() {
                if let Some(next_proj) = self.model.projects.get(next_ix)
                    && let Ok(next_cat) =
                        polyglot_lib::load_catalog(&next_proj.root_dir, &next_proj.config)
                    && let Some(first_key) = polyglot_lib::ordered_message_keys(&next_cat)
                        .into_iter()
                        .next()
                {
                    return Some((Some(next_ix), first_key));
                }
            }
        }
        None
    }

    /// Runs `on_proceed` immediately when the message editor has no unsaved changes; otherwise
    /// opens a confirmation dialog offering Save, Discard and Cancel.
    pub(super) fn guard_unsaved_message_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_proceed: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let has_unsaved = self.message_editor_panel_open
            && self.message_editor_panel.read(cx).has_unsaved_changes();
        if !has_unsaved {
            on_proceed(self, window, cx);
            return;
        }
        let key = self
            .message_editor_panel
            .read(cx)
            .current_key()
            .unwrap_or_default()
            .to_string();
        let has_error = self.message_editor_panel.read(cx).has_edit_error();
        let studio_entity = cx.entity().clone();
        let body = tf(
            keys::DIALOG_UNSAVED_MESSAGE_BODY,
            &[("key", key.as_str().into())],
        );
        let action: DeferredStudioAction =
            std::rc::Rc::new(std::cell::RefCell::new(Some(Box::new(on_proceed))));

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let studio_discard = studio_entity.clone();
            let action_discard = action.clone();
            let studio_save = studio_entity.clone();
            let action_save = action.clone();
            dialog
                .title(t(keys::DIALOG_UNSAVED_MESSAGE_TITLE))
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
                            "unsaved-message-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("unsaved-message-cancel-btn")
                                .accessibility_id("dialog.unsaved-message.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "unsaved-message-discard-tip",
                            t(keys::TOOLTIP_DIALOG_UNSAVED_MESSAGE_DISCARD),
                            Button::new("unsaved-message-discard-btn")
                                .accessibility_id("dialog.unsaved-message.discard")
                                .accessibility_label(t(keys::DIALOG_UNSAVED_MESSAGE_DISCARD_BTN))
                                .small()
                                .danger()
                                .label(t(keys::DIALOG_UNSAVED_MESSAGE_DISCARD_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let proceed = action_discard.borrow_mut().take();
                                    studio_discard.update(cx, |s, cx| {
                                        s.confirm_unsaved_message_discard(proceed, window, cx);
                                    });
                                }),
                        ))
                        .child(with_tooltip(
                            "unsaved-message-save-tip",
                            t(keys::TOOLTIP_DIALOG_UNSAVED_MESSAGE_SAVE),
                            Button::new("unsaved-message-save-btn")
                                .accessibility_id("dialog.unsaved-message.save")
                                .accessibility_label(t(keys::DIALOG_UNSAVED_MESSAGE_SAVE_BTN))
                                .small()
                                .primary()
                                .disabled(has_error)
                                .label(t(keys::DIALOG_UNSAVED_MESSAGE_SAVE_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let proceed = action_save.borrow_mut().take();
                                    studio_save.update(cx, |s, cx| {
                                        s.confirm_unsaved_message_save(proceed, window, cx);
                                    });
                                }),
                        )),
                )
        });
    }

    fn confirm_unsaved_message_discard(
        &mut self,
        proceed: Option<StudioProceedFn>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.message_editor_panel.update(cx, |m, cx| {
            m.discard_unsaved_changes(cx);
        });
        if let Some(f) = proceed {
            f(self, window, cx);
        }
    }

    fn confirm_unsaved_message_save(
        &mut self,
        proceed: Option<StudioProceedFn>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (proj_ix, cur_key, edits) = self.message_editor_panel.update(cx, |m, cx| {
            let pix = m.project_ix();
            let k = m.current_key().unwrap_or_default().to_string();
            let ed = m.take_unsaved_edits(window, cx);
            (pix, k, ed)
        });
        if !edits.is_empty() && !cur_key.is_empty() {
            self.save_message_editor_edits(proj_ix, cur_key, edits, window, cx);
        }
        if let Some(f) = proceed {
            f(self, window, cx);
        }
    }

    /// Opens a confirmation dialog before deleting a plain-text document (`rel_path`) across all
    /// locale folders in the project.
    pub fn open_delete_document_dialog(
        &mut self,
        project_ix: Option<usize>,
        rel_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        if self.is_project_ai_running(&proj.config_path) {
            return;
        }
        let project_name = proj.config.project.name.clone();
        let studio_entity = cx.entity().clone();
        let body = tf(
            keys::DIALOG_DELETE_DOCUMENT_BODY,
            &[
                ("path", rel_path.as_str().into()),
                ("project", project_name.as_str().into()),
            ],
        );

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let studio_delete = studio_entity.clone();
            let rel_delete = rel_path.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_DOCUMENT_TITLE))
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
                            "delete-document-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-document-cancel-btn")
                                .accessibility_id("dialog.delete-document.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-document-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_DELETE_DOCUMENT),
                            Button::new("delete-document-confirm-btn")
                                .accessibility_id("dialog.delete-document.confirm")
                                .accessibility_label(t(keys::DIALOG_DELETE_DOCUMENT_BTN))
                                .small()
                                .danger()
                                .label(t(keys::DIALOG_DELETE_DOCUMENT_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    studio_delete.update(cx, |s, cx| {
                                        s.delete_summary_document(
                                            Some(target_proj_ix),
                                            &rel_delete,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )),
                )
        });
    }

    /// Deletes a plain-text document (`rel_path`) across all locale folders in the target project,
    /// clears editor state if open, reloads the project tree and summary view, schedules document
    /// compilation and syncs the deletion to SQLite/Automerge.
    pub fn delete_summary_document(
        &mut self,
        project_ix: Option<usize>,
        rel_path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let removed_paths = match self.model.projects.get(target_proj_ix) {
            Some(proj) => remove_document_files_for_project(&proj.root_dir, &proj.config, rel_path),
            None => return,
        };
        if removed_paths.is_empty() {
            return;
        }
        if self
            .pending_source_save
            .as_ref()
            .is_some_and(|(p, _, _)| removed_paths.contains(p))
        {
            self.pending_source_save = None;
            self.source_save_task = None;
        }
        if let Some(proj) = self.model.projects.get_mut(target_proj_ix)
            && proj
                .active_file
                .as_ref()
                .is_some_and(|p| removed_paths.contains(p))
        {
            proj.active_file = None;
            proj.active_doc = None;
        }

        let _ = self.model.reload_project(target_proj_ix);
        if let Some(proj) = self.model.projects.get(target_proj_ix) {
            let root_dir = proj.root_dir.clone();
            let config = proj.config.clone();
            let config_path = proj.config_path.clone();
            if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
                let store = self.open_translation_store().ok();
                let fresh_status =
                    glossary::compute_status_with_store(store.as_ref(), &root_dir, &catalog);
                self.model
                    .status_cache
                    .insert(canonical_config_key(&config_path), fresh_status.clone());
                if let Some(proj_mut) = self.model.projects.get_mut(target_proj_ix) {
                    proj_mut.status_summary = Some(fresh_status);
                }
            }
        }

        self.refresh_tree(cx);
        self.sync_project_summary_view(false, window, cx);
        self.schedule_compile_with_scope(
            target_proj_ix,
            CompileScope::Documents,
            Duration::ZERO,
            window,
            cx,
        );
        self.schedule_db_sync(&[target_proj_ix], window, cx);
        cx.notify();
    }

    /// Opens a confirmation dialog before deleting `key` from all language files in the project.
    pub fn open_delete_message_dialog(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        if self.is_project_ai_running(&proj.config_path) {
            return;
        }
        let project_name = proj.config.project.name.clone();
        let studio_entity = cx.entity().clone();
        let body = tf(
            keys::DIALOG_DELETE_MESSAGE_BODY,
            &[
                ("key", key.as_str().into()),
                ("project", project_name.as_str().into()),
            ],
        );

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let studio_delete = studio_entity.clone();
            let key_delete = key.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_MESSAGE_TITLE))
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
                            "delete-message-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-message-cancel-btn")
                                .accessibility_id("dialog.delete-message.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-message-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_DELETE_MESSAGE),
                            Button::new("delete-message-confirm-btn")
                                .accessibility_id("dialog.delete-message.confirm")
                                .accessibility_label(t(keys::DIALOG_DELETE_MESSAGE_BTN))
                                .small()
                                .danger()
                                .label(t(keys::DIALOG_DELETE_MESSAGE_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    studio_delete.update(cx, |s, cx| {
                                        s.delete_summary_message(
                                            Some(target_proj_ix),
                                            &key_delete,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )),
                )
        });
    }

    /// Deletes `key` (including multiline declarations and attached comments) across all language
    /// source files of the target project, refreshes the summary view, and schedules a re-compile
    /// so all compiled output formats stay in sync.
    pub fn delete_summary_message(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let (all_files, source_format, active_file_in_proj, root_dir, config, config_path) = {
            let Some(proj) = self.model.projects.get(target_proj_ix) else {
                return;
            };
            let files: Vec<PathBuf> = proj
                .files_by_locale
                .iter()
                .flat_map(|(_, list)| list.iter().cloned())
                .collect();
            (
                files,
                proj.config.project.source_format,
                proj.active_file.clone(),
                proj.root_dir.clone(),
                proj.config.clone(),
                proj.config_path.clone(),
            )
        };

        match polyglot_lib::delete_message_from_project_files(&all_files, key, source_format) {
            Ok(removed) if removed > 0 => {
                if let Some(open_path) = active_file_in_proj
                    && all_files.contains(&open_path)
                    && self.model.active_project_ix == Some(target_proj_ix)
                    && self.model.active_workspace_summary_ix.is_none()
                    && matches!(
                        self.model
                            .projects
                            .get(target_proj_ix)
                            .and_then(|p| p.active_doc.as_ref()),
                        Some(ActiveDocument::Source { .. })
                    )
                {
                    self.load_file_into_editor(&open_path, window, cx);
                }

                if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
                    let store = self.open_translation_store().ok();
                    let fresh_status =
                        glossary::compute_status_with_store(store.as_ref(), &root_dir, &catalog);
                    self.model
                        .status_cache
                        .insert(canonical_config_key(&config_path), fresh_status.clone());
                    if let Some(proj) = self.model.projects.get_mut(target_proj_ix) {
                        proj.status_summary = Some(fresh_status);
                    }
                }

                self.sync_project_summary_view(false, window, cx);
                self.schedule_compile(target_proj_ix, Duration::ZERO, window, cx);
                cx.notify();
            }
            Ok(_) => {}
            Err(err) => {
                warn!(error = %err, key = key, "failed to delete message from source files");
            }
        }
    }

    /// Opens a confirmation dialog before deleting multiple selected messages across all language
    /// files in their respective project(s).
    pub fn open_delete_messages_dialog(
        &mut self,
        items: Vec<(Option<usize>, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let eligible: Vec<(usize, String)> = items
            .into_iter()
            .filter_map(|(proj_ix, key)| {
                let target_ix = proj_ix.or(self.model.active_project_ix)?;
                let proj = self.model.projects.get(target_ix)?;
                if self.is_project_ai_running(&proj.config_path) {
                    return None;
                }
                Some((target_ix, key))
            })
            .collect();
        if eligible.is_empty() {
            return;
        }
        let count = eligible.len();
        let preview_keys: Vec<String> = eligible.iter().take(6).map(|(_, k)| k.clone()).collect();
        let remaining = count.saturating_sub(preview_keys.len());
        let studio_entity = cx.entity().clone();
        let body = tf(
            keys::DIALOG_DELETE_MESSAGES_BODY,
            &[("count", (count as i64).into())],
        );

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let studio_delete = studio_entity.clone();
            let to_delete = eligible.clone();
            let preview_list = preview_keys.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_MESSAGES_TITLE))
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
                                .children(preview_list.into_iter().map(|k| {
                                    div()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_xs()
                                        .text_color(cx.theme().foreground)
                                        .truncate()
                                        .child(SharedString::from(k))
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
                            "delete-messages-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-messages-cancel-btn")
                                .accessibility_id("dialog.delete-messages.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-messages-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_DELETE_MESSAGES),
                            Button::new("delete-messages-confirm-btn")
                                .accessibility_id("dialog.delete-messages.confirm")
                                .accessibility_label(t(keys::DIALOG_DELETE_MESSAGES_BTN))
                                .small()
                                .danger()
                                .label(t(keys::DIALOG_DELETE_MESSAGES_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    studio_delete.update(cx, |s, cx| {
                                        s.delete_summary_messages(to_delete.clone(), window, cx);
                                    });
                                }),
                        )),
                )
        });
    }

    /// Deletes multiple `(project_ix, key)` messages across all language files in their projects,
    /// refreshes summary views and schedules recompilation for each affected project.
    pub fn delete_summary_messages(
        &mut self,
        items: Vec<(usize, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        let mut by_project: std::collections::BTreeMap<usize, Vec<String>> =
            std::collections::BTreeMap::new();
        for (proj_ix, key) in items {
            let list = by_project.entry(proj_ix).or_default();
            if !list.contains(&key) {
                list.push(key);
            }
        }

        let mut deleted_count = 0usize;
        let mut affected_projects = Vec::new();
        let mut should_close_editor = false;
        let open_editor_key = self
            .message_editor_panel_open
            .then(|| {
                let panel = self.message_editor_panel.read(cx);
                (
                    panel.project_ix().or(self.model.active_project_ix),
                    panel.current_key().map(str::to_string),
                )
            })
            .and_then(|(p, k)| Some((p?, k?)));

        for (target_proj_ix, keys_to_delete) in by_project {
            let (all_files, source_format, active_file_in_proj, root_dir, config, config_path) = {
                let Some(proj) = self.model.projects.get(target_proj_ix) else {
                    continue;
                };
                if self.is_project_ai_running(&proj.config_path) {
                    continue;
                }
                let files: Vec<PathBuf> = proj
                    .files_by_locale
                    .iter()
                    .flat_map(|(_, list)| list.iter().cloned())
                    .collect();
                (
                    files,
                    proj.config.project.source_format,
                    proj.active_file.clone(),
                    proj.root_dir.clone(),
                    proj.config.clone(),
                    proj.config_path.clone(),
                )
            };

            let mut proj_removed = 0usize;
            for key in &keys_to_delete {
                match polyglot_lib::delete_message_from_project_files(
                    &all_files,
                    key,
                    source_format,
                ) {
                    Ok(removed) if removed > 0 => {
                        proj_removed += 1;
                        should_close_editor |=
                            open_editor_key.as_ref() == Some(&(target_proj_ix, key.clone()));
                    }
                    Ok(_) => {}
                    Err(err) => {
                        warn!(error = %err, key = %key, "failed to delete message from source files");
                    }
                }
            }

            if proj_removed == 0 {
                continue;
            }
            deleted_count += proj_removed;
            affected_projects.push(target_proj_ix);

            if let Some(open_path) = active_file_in_proj
                && all_files.contains(&open_path)
                && self.model.active_project_ix == Some(target_proj_ix)
                && self.model.active_workspace_summary_ix.is_none()
                && matches!(
                    self.model
                        .projects
                        .get(target_proj_ix)
                        .and_then(|p| p.active_doc.as_ref()),
                    Some(ActiveDocument::Source { .. })
                )
            {
                self.load_file_into_editor(&open_path, window, cx);
            }

            if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
                let store = self.open_translation_store().ok();
                let fresh_status =
                    glossary::compute_status_with_store(store.as_ref(), &root_dir, &catalog);
                self.model
                    .status_cache
                    .insert(canonical_config_key(&config_path), fresh_status.clone());
                if let Some(proj) = self.model.projects.get_mut(target_proj_ix) {
                    proj.status_summary = Some(fresh_status);
                }
            }
        }

        if deleted_count == 0 {
            return;
        }
        if should_close_editor {
            self.close_message_editor_panel_unchecked(window, cx);
        }
        self.project_summary.update(cx, |summary, cx| {
            summary.clear_message_selection(cx);
        });
        if let Some(ws_ix) = self.model.active_workspace_summary_ix {
            self.sync_workspace_summary_view(ws_ix, false, window, cx);
        } else {
            self.sync_project_summary_view(false, window, cx);
        }
        for proj_ix in affected_projects {
            self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
        }
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_MESSAGES_DELETED,
                &[("count", (deleted_count as i64).into())],
            )),
            cx,
        );
        cx.notify();
    }

    pub(super) fn close_message_editor_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.message_editor_panel_open {
            return;
        }
        self.guard_unsaved_message_editor(window, cx, |studio, window, cx| {
            studio.close_message_editor_panel_unchecked(window, cx);
        });
    }

    pub(super) fn close_message_editor_panel_unchecked(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.message_editor_panel_open {
            return;
        }
        self.message_editor_panel.update(cx, |m, cx| {
            m.discard_unsaved_changes(cx);
        });
        self.message_editor_panel_open = false;
        self.project_summary.update(cx, |summary, cx| {
            if summary.selected_message_count() <= 1 {
                summary.clear_message_selection(cx);
            }
        });
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn on_message_editor_panel_event(
        &mut self,
        _modal: &Entity<MessageEditorPanel>,
        event: &MessageEditorPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            MessageEditorPanelEvent::Closed => {
                self.close_message_editor_panel(window, cx);
            }
            MessageEditorPanelEvent::ShowMessageHistory {
                project_ix,
                key,
                locale,
            } => {
                self.open_message_history(*project_ix, key.clone(), locale.clone(), window, cx);
            }
            MessageEditorPanelEvent::SetApprovedIdentical {
                project_ix,
                key,
                locale,
                approved,
            } => {
                self.set_entry_approved_identical(*project_ix, key, locale, *approved, window, cx);
            }
            MessageEditorPanelEvent::MarkUpToDate {
                project_ix,
                key,
                locale,
            } => {
                self.mark_entry_up_to_date(*project_ix, key, locale, window, cx);
            }
            MessageEditorPanelEvent::GoToMessageInFile {
                project_ix,
                key: _,
                locale,
            } => {
                self.go_to_message_in_locale_file(*project_ix, locale, window, cx);
            }
            MessageEditorPanelEvent::SaveLocaleNote {
                project_ix,
                key,
                locale,
                body,
            } => {
                self.save_message_editor_note(
                    *project_ix,
                    key.clone(),
                    locale.clone(),
                    body.clone(),
                    window,
                    cx,
                );
            }
            MessageEditorPanelEvent::SaveLocaleEdits {
                project_ix,
                key,
                edits,
            } => {
                self.save_message_editor_edits(*project_ix, key.clone(), edits.clone(), window, cx);
            }
            MessageEditorPanelEvent::PreviousMessage {
                project_ix,
                key,
                edits,
            } => {
                if !edits.is_empty() {
                    self.save_message_editor_edits(
                        *project_ix,
                        key.clone(),
                        edits.clone(),
                        window,
                        cx,
                    );
                }
                if let Some((prev_proj_ix, prev_key)) = self
                    .resolve_message_editor_neighbors(*project_ix, key, cx)
                    .prev
                {
                    self.open_message_editor_unchecked(prev_proj_ix, &prev_key, window, cx);
                }
            }
            MessageEditorPanelEvent::NextMessage {
                project_ix,
                key,
                edits,
            } => {
                if !edits.is_empty() {
                    self.save_message_editor_edits(
                        *project_ix,
                        key.clone(),
                        edits.clone(),
                        window,
                        cx,
                    );
                }
                if let Some((next_proj_ix, next_key)) = self
                    .resolve_message_editor_neighbors(*project_ix, key, cx)
                    .next
                {
                    self.open_message_editor_unchecked(next_proj_ix, &next_key, window, cx);
                }
            }
            MessageEditorPanelEvent::TranslateTargets {
                project_ix,
                key,
                target_locales,
                pending_edits,
            } => {
                self.trigger_manual_message_translation(
                    *project_ix,
                    key.clone(),
                    target_locales.clone(),
                    pending_edits.clone(),
                    window,
                    cx,
                );
            }
            MessageEditorPanelEvent::CancelTranslation => {
                self.cancel_background_message_translation(cx);
            }
            MessageEditorPanelEvent::UndoTranslation {
                project_ix,
                key,
                previous_targets,
            } => {
                self.undo_message_editor_ai_translation(
                    *project_ix,
                    key.clone(),
                    previous_targets.clone(),
                    window,
                    cx,
                );
            }
        }
    }

    fn release_message_editor_translation_lock(
        &mut self,
        mute_watcher: bool,
        cx: &mut Context<Self>,
    ) {
        self.message_editor_translate_task = None;
        self.message_editor_translate_target = None;
        self.message_editor_translate_lock_guard = None;
        let lock_key = self.message_editor_translate_lock_key.take();
        if mute_watcher && let Some(key) = lock_key {
            self.message_editor_translate_watch_mute = Some((
                key,
                Instant::now() + Duration::from_millis(AI_WATCH_GRACE_MS),
            ));
        }
        self.sync_config_editor_readonly(cx);
    }

    pub(super) fn cancel_background_message_translation(&mut self, cx: &mut Context<Self>) {
        self.release_message_editor_translation_lock(false, cx);
        self.pending_auto_translate_advance = None;
        self.message_editor_panel.update(cx, |panel, cx| {
            panel.set_translation_state(None, cx);
        });
        cx.notify();
    }

    fn trigger_manual_message_translation(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        target_locales: Vec<String>,
        pending_edits: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_ai_assistant_available() || target_locales.is_empty() {
            return;
        }
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        if !pending_edits.is_empty() {
            let root_dir = proj.root_dir.clone();
            let config = proj.config.clone();
            let db_path = self.db_path.clone();
            let key_for_bg = key.clone();
            cx.spawn_in(window, async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        persist_message_editor_edits(
                            db_path.as_deref(),
                            &root_dir,
                            &config,
                            &key_for_bg,
                            &pending_edits,
                            polyglot_lib::TranslationOrigin::Human,
                            "Message editor save",
                        )
                    })
                    .await;
                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.finish_pending_edits_before_manual_translation(
                        project_ix,
                        key,
                        target_locales,
                        result,
                        window,
                        cx,
                    );
                });
            })
            .detach();
            return;
        }
        let Ok(catalog) = polyglot_lib::load_catalog(&proj.root_dir, &proj.config) else {
            return;
        };
        let store = self.open_translation_store().ok();
        let Some(snapshot) =
            glossary::build_preview_with_store(store.as_ref(), &proj.root_dir, &catalog, &key)
        else {
            return;
        };
        let Some(source_val) = snapshot
            .locales
            .iter()
            .find(|e| e.is_source)
            .and_then(|e| e.raw_value.clone())
        else {
            return;
        };
        self.start_background_message_translation(
            target_proj_ix,
            project_ix,
            key,
            source_val,
            target_locales,
            window,
            cx,
        );
    }

    fn finish_pending_edits_before_manual_translation(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        target_locales: Vec<String>,
        result: Result<Vec<PathBuf>, polyglot_lib::PolyglotError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(written_paths) => {
                if let Some(first) = written_paths.first() {
                    self.last_self_save = Some((first.clone(), Instant::now()));
                }
                let written_set: HashSet<PathBuf> = written_paths.into_iter().collect();
                self.reload_active_editor_if_modified(&written_set, window, cx);
                self.trigger_manual_message_translation(
                    project_ix,
                    key,
                    target_locales,
                    Vec::new(),
                    window,
                    cx,
                );
            }
            Err(err) => {
                error!(error = %err, "failed to save pending edits before manual translation");
            }
        }
    }

    pub(super) fn save_message_editor_edits(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        edits: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if edits.is_empty() {
            return;
        }
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        let root_dir = proj.root_dir.clone();
        let config = proj.config.clone();
        let db_path = self.db_path.clone();

        let source_locale = config.project.source_locale.clone();
        let edited_source_value = edits
            .iter()
            .find(|(loc, _)| loc.eq_ignore_ascii_case(&source_locale))
            .map(|(_, val)| val.clone());
        let target_locales: Vec<String> = polyglot_lib::load_catalog(&root_dir, &config)
            .map(|cat| {
                cat.locales
                    .keys()
                    .filter(|loc| *loc != &cat.source_locale)
                    .map(|loc| loc.to_string())
                    .collect()
            })
            .unwrap_or_else(|_| {
                config
                    .project
                    .locales
                    .iter()
                    .filter(|loc| !loc.eq_ignore_ascii_case(&source_locale))
                    .cloned()
                    .collect()
            });
        let should_auto_translate = edited_source_value.is_some()
            && !target_locales.is_empty()
            && self.settings.auto_translate_message_editor
            && self.is_ai_assistant_available();

        let key_for_bg = key.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    persist_message_editor_edits(
                        db_path.as_deref(),
                        &root_dir,
                        &config,
                        &key_for_bg,
                        &edits,
                        polyglot_lib::TranslationOrigin::Human,
                        "Message editor save",
                    )
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| match result {
                Ok(written_paths) => {
                    if let Some(first) = written_paths.first() {
                        studio.last_self_save = Some((first.clone(), Instant::now()));
                    }
                    let written_set: HashSet<PathBuf> = written_paths.into_iter().collect();
                    studio.reload_active_editor_if_modified(&written_set, window, cx);
                    studio.schedule_compile_with_scope(
                        target_proj_ix,
                        CompileScope::Messages,
                        Duration::ZERO,
                        window,
                        cx,
                    );
                    if should_auto_translate && let Some(source_val) = edited_source_value {
                        studio.start_background_message_translation(
                            target_proj_ix,
                            project_ix,
                            key,
                            source_val,
                            target_locales,
                            window,
                            cx,
                        );
                    }
                }
                Err(err) => {
                    error!(error = %err, "failed to save message editor edits");
                }
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn start_background_message_translation(
        &mut self,
        target_proj_ix: usize,
        project_ix: Option<usize>,
        key: String,
        source_value: String,
        target_locales: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(model_spec) = self.selected_model.clone() else {
            return;
        };
        let chat: Arc<dyn crate::ai::quick_translate::SingleShotChat> =
            Arc::new(self.ai_client.clone());
        self.start_background_message_translation_with(
            target_proj_ix,
            project_ix,
            key,
            source_value,
            target_locales,
            model_spec,
            chat,
            window,
            cx,
        );
    }

    /// Test helper that runs the full background message translation, persistence, snapshot
    /// refresh and recompile pipeline with an injected [`SingleShotChat`] backend.
    #[cfg(debug_assertions)]
    #[allow(clippy::too_many_arguments)]
    pub fn trigger_background_message_translation_with_chat(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        target_locales: Vec<String>,
        model_spec: String,
        chat: Arc<dyn crate::ai::quick_translate::SingleShotChat>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        let Ok(catalog) = polyglot_lib::load_catalog(&proj.root_dir, &proj.config) else {
            return;
        };
        let store = self.open_translation_store().ok();
        let Some(snapshot) =
            glossary::build_preview_with_store(store.as_ref(), &proj.root_dir, &catalog, &key)
        else {
            return;
        };
        let Some(source_val) = snapshot
            .locales
            .iter()
            .find(|e| e.is_source)
            .and_then(|e| e.raw_value.clone())
        else {
            return;
        };
        self.start_background_message_translation_with(
            target_proj_ix,
            project_ix,
            key,
            source_val,
            target_locales,
            model_spec,
            chat,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn start_background_message_translation_with(
        &mut self,
        target_proj_ix: usize,
        project_ix: Option<usize>,
        key: String,
        source_value: String,
        target_locales: Vec<String>,
        model_spec: String,
        chat: Arc<dyn crate::ai::quick_translate::SingleShotChat>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ai_session.streaming {
            return;
        }
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        let root_dir = proj.root_dir.clone();
        let config = proj.config.clone();
        let config_path = proj.config_path.clone();
        let lock_key = canonical_config_key(&config_path);
        // Release any superseded in-window message-editor translation lock before re-acquiring.
        self.message_editor_translate_lock_guard = None;
        self.message_editor_translate_lock_key = None;
        let Ok(lock_guard) =
            crate::try_acquire_project_locks(self.window_id, std::slice::from_ref(&lock_key))
        else {
            return;
        };
        self.compile_tasks.remove(&lock_key);
        let db_path = self.db_path.clone();
        let ws_root = self
            .model
            .workspaces
            .iter()
            .find(|ws| ws.member_config_paths.contains(&config_path))
            .map(|ws| ws.root_dir.clone());
        let transcript_ctx = crate::ai::transcript::TranscriptContext {
            logger: self.ai_transcript_logger.clone(),
            session_id: self.quick_translate_session_id.clone(),
            turn_id: polyglot_lib::new_uuid_v4(),
            kind: crate::ai::transcript::TranscriptKind::QuickTranslate,
            model: model_spec.clone(),
            scope: Some(crate::ai::transcript::TranscriptScope::Project {
                name: config.project.name.clone(),
                root: root_dir.display().to_string(),
            }),
        };
        let tokio_rt = self.tokio_rt.clone();

        let (provider_label, model_name) =
            crate::ai::quick_translate::split_provider_and_model(&model_spec);
        let target_id = (project_ix, key.clone());
        self.message_editor_translate_target = Some(target_id.clone());
        self.message_editor_translate_lock_key = Some(lock_key);
        self.message_editor_translate_lock_guard = Some(lock_guard);
        self.sync_config_editor_readonly(cx);
        cx.notify();
        self.pending_auto_translate_advance = {
            let summary = self.project_summary.read(cx);
            if summary.active_message_filter()
                == crate::project_summary::SummaryFilter::Untranslated
            {
                let filtered = summary.filtered_message_targets();
                filtered
                    .iter()
                    .position(|(p, k)| message_target_matches(*p, k, project_ix, &key))
                    .map(|pos| PendingAutoTranslateAdvance {
                        translated_target: target_id.clone(),
                        next_candidates: filtered[pos + 1..].to_vec(),
                    })
            } else {
                None
            }
        };
        self.message_editor_panel.update(cx, |panel, cx| {
            panel.set_translation_error(None, cx);
            panel.set_translation_notice(None, cx);
            panel.set_undo_ai_translation(None, cx);
            panel.set_translation_state(
                Some((
                    project_ix,
                    key.clone(),
                    MessageTranslationPhase::Translating {
                        provider_label,
                        model_name,
                    },
                )),
                cx,
            );
        });

        let auto_manage_loanwords = self.settings.auto_manage_terminology_loanwords;
        let ws_root_for_save = ws_root.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let root_for_prep = root_dir.clone();
            let config_for_prep = config.clone();
            let key_for_prep = key.clone();
            let targets_for_prep = target_locales.clone();
            let (protected_terms, previous_targets) = cx
                .background_executor()
                .spawn(async move {
                    load_translation_prep_context(
                        &root_for_prep,
                        &config_for_prep,
                        ws_root.as_deref(),
                        &key_for_prep,
                        &targets_for_prep,
                    )
                })
                .await;

            let source_is_protected = protected_terms
                .iter()
                .any(|term| term.trim() == source_value.trim());
            let source_value_for_check = source_value.clone();
            let req = crate::ai::quick_translate::QuickTranslateRequest {
                key: key.clone(),
                source_format: config.project.source_format,
                source_locale: config.project.source_locale.clone(),
                source_value,
                target_locales,
                protected_terms,
            };

            let handle = tokio_rt.spawn(async move {
                crate::ai::quick_translate::quick_translate_message_with_transcript(
                    chat.as_ref(),
                    &model_spec,
                    &req,
                    Some(transcript_ctx),
                )
                .await
            });
            let _abort_guard = AbortOnDrop(handle.abort_handle());

            let translate_res = cx
                .background_executor()
                .spawn(async move {
                    match tokio_rt.block_on(handle) {
                        Ok(res) => res,
                        Err(_) => Err("Background translation task cancelled".to_string()),
                    }
                })
                .await;

            let outcome = match translate_res {
                Ok(res) => res,
                Err(err) => {
                    let _ = this.update(cx, |studio, cx| {
                        studio.finish_translation_with_error(&target_id, err, cx);
                    });
                    return;
                }
            };

            let partitioned = partition_quick_translate_outcome(
                outcome,
                &previous_targets,
                &source_value_for_check,
                source_is_protected,
            );

            let auto_approve_locales = if auto_manage_loanwords {
                partitioned.naturally_identical_locales
            } else {
                Vec::new()
            };

            if partitioned.changed_translations.is_empty() && auto_approve_locales.is_empty() {
                let _ = this.update(cx, |studio, cx| {
                    studio.finish_translation_without_changes(
                        &target_id,
                        partitioned.warning,
                        partitioned.identical_notice,
                        cx,
                    );
                });
                return;
            }

            let changed_translations = partitioned.changed_translations;
            let changed_previous_targets = partitioned.changed_previous_targets;
            let partial_warning = partitioned.warning;
            let identical_notice = partitioned.identical_notice;

            let _ = this.update(cx, |studio, cx| {
                studio.message_editor_panel.update(cx, |panel, cx| {
                    panel.set_translation_state(
                        Some((project_ix, key.clone(), MessageTranslationPhase::Saving)),
                        cx,
                    );
                });
            });

            let root_for_save = root_dir.clone();
            let config_for_save = config.clone();
            let key_for_save = key.clone();
            let source_for_glossary = source_value_for_check.clone();
            let save_res = cx
                .background_executor()
                .spawn(async move {
                    let written = if changed_translations.is_empty() {
                        Vec::new()
                    } else {
                        persist_message_editor_edits(
                            db_path.as_deref(),
                            &root_for_save,
                            &config_for_save,
                            &key_for_save,
                            &changed_translations,
                            polyglot_lib::TranslationOrigin::Ai,
                            "Auto-translate in Message editor",
                        )?
                    };
                    let mut store = match db_path.as_deref() {
                        Some(p) => TranslationStore::open_at(p).ok(),
                        None => TranslationStore::open_default().ok(),
                    };
                    if let Some(ref mut s) = store {
                        apply_quick_translate_auto_approvals(
                            s,
                            &root_for_save,
                            ws_root_for_save.as_deref(),
                            &config_for_save,
                            &key_for_save,
                            &source_for_glossary,
                            &auto_approve_locales,
                        );
                    }
                    let fresh_snap = polyglot_lib::load_catalog(&root_for_save, &config_for_save)
                        .ok()
                        .and_then(|cat| {
                            glossary::build_preview_with_store(
                                store.as_ref(),
                                &root_for_save,
                                &cat,
                                &key_for_save,
                            )
                        });
                    Ok::<_, polyglot_lib::PolyglotError>((written, fresh_snap))
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_translation_after_save(
                    target_proj_ix,
                    project_ix,
                    key,
                    changed_previous_targets,
                    partial_warning,
                    identical_notice,
                    save_res,
                    window,
                    cx,
                );
            });
        });

        self.message_editor_translate_task = Some(task);
    }

    fn finish_translation_with_error(
        &mut self,
        target_id: &(Option<usize>, String),
        err: String,
        cx: &mut Context<Self>,
    ) {
        warn!(error = %err, key = %target_id.1, "background message editor translation failed");
        if self.message_editor_translate_target.as_ref() == Some(target_id) {
            self.release_message_editor_translation_lock(false, cx);
            self.pending_auto_translate_advance = None;
            self.message_editor_panel.update(cx, |panel, cx| {
                panel.set_translation_state(None, cx);
                panel.set_translation_error(Some(err), cx);
            });
            cx.notify();
        }
    }

    fn finish_translation_without_changes(
        &mut self,
        target_id: &(Option<usize>, String),
        warning: Option<String>,
        identical_notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(notice) = identical_notice
            && warning.is_none()
        {
            self.finish_translation_with_notice(target_id, notice, cx);
            return;
        }
        let err = warning.unwrap_or_else(|| {
            "Model returned no new translations for the requested target locale(s)".to_string()
        });
        self.finish_translation_with_error(target_id, err, cx);
    }

    fn finish_translation_with_notice(
        &mut self,
        target_id: &(Option<usize>, String),
        notice: String,
        cx: &mut Context<Self>,
    ) {
        if self.message_editor_translate_target.as_ref() == Some(target_id) {
            self.release_message_editor_translation_lock(false, cx);
            self.pending_auto_translate_advance = None;
            self.message_editor_panel.update(cx, |panel, cx| {
                panel.set_translation_state(None, cx);
                panel.set_translation_error(None, cx);
                panel.set_translation_notice(Some(notice), cx);
            });
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_translation_after_save(
        &mut self,
        target_proj_ix: usize,
        project_ix: Option<usize>,
        key: String,
        previous_targets: Vec<(String, Option<String>)>,
        partial_warning: Option<String>,
        identical_notice: Option<String>,
        save_res: Result<
            (Vec<PathBuf>, Option<polyglot_lib::MessagePreviewSnapshot>),
            polyglot_lib::PolyglotError,
        >,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_id = (project_ix, key.clone());
        if self.message_editor_translate_target.as_ref() == Some(&target_id) {
            self.release_message_editor_translation_lock(save_res.is_ok(), cx);
            self.message_editor_panel.update(cx, |panel, cx| {
                panel.set_translation_state(None, cx);
            });
        }
        match save_res {
            Ok((written_paths, fresh_snap)) => {
                if let Some(first) = written_paths.first() {
                    self.last_self_save = Some((first.clone(), Instant::now()));
                }
                let written_set: HashSet<PathBuf> = written_paths.into_iter().collect();
                self.reload_active_editor_if_modified(&written_set, window, cx);
                if self.message_editor_panel_open
                    && self.message_editor_panel.read(cx).project_ix() == project_ix
                    && self.message_editor_panel.read(cx).current_key() == Some(key.as_str())
                    && let Some(snap) = fresh_snap
                {
                    self.message_editor_panel.update(cx, |panel, cx| {
                        panel.refresh_snapshot_preserving_state(snap, window, cx);
                        panel.set_undo_ai_translation(
                            Some(UndoAiTranslation {
                                project_ix,
                                key: key.clone(),
                                previous_targets,
                            }),
                            cx,
                        );
                        panel.set_translation_error(partial_warning, cx);
                        panel.set_translation_notice(identical_notice, cx);
                    });
                }
                self.schedule_compile_with_scope(
                    target_proj_ix,
                    CompileScope::Messages,
                    Duration::ZERO,
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.pending_auto_translate_advance = None;
                error!(error = %err, "failed to save background AI translations");
                self.message_editor_panel.update(cx, |panel, cx| {
                    panel.set_translation_error(Some(err.to_string()), cx);
                });
                cx.notify();
            }
        }
    }

    fn undo_message_editor_ai_translation(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        previous_targets: Vec<(String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        let root_dir = proj.root_dir.clone();
        let config = proj.config.clone();
        let files_by_locale = proj.files_by_locale.clone();
        let db_path = self.db_path.clone();

        self.message_editor_panel.update(cx, |panel, cx| {
            panel.set_translation_state(
                Some((project_ix, key.clone(), MessageTranslationPhase::Saving)),
                cx,
            );
        });

        cx.spawn_in(window, async move |this, cx| {
            let key_for_bg = key.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let written = persist_undo_message_editor_targets(
                        db_path.as_deref(),
                        &root_dir,
                        &config,
                        &files_by_locale,
                        &key_for_bg,
                        &previous_targets,
                    )?;
                    let store = match db_path.as_deref() {
                        Some(path) => TranslationStore::open_at(path).ok(),
                        None => TranslationStore::open_default().ok(),
                    };
                    let fresh_snap = polyglot_lib::load_catalog(&root_dir, &config)
                        .ok()
                        .and_then(|cat| {
                            glossary::build_preview_with_store(
                                store.as_ref(),
                                &root_dir,
                                &cat,
                                &key_for_bg,
                            )
                        });
                    Ok::<_, polyglot_lib::PolyglotError>((written, fresh_snap))
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_undo_after_save(target_proj_ix, project_ix, key, res, window, cx);
            });
        })
        .detach();
    }

    fn finish_undo_after_save(
        &mut self,
        target_proj_ix: usize,
        project_ix: Option<usize>,
        key: String,
        res: Result<
            (Vec<PathBuf>, Option<polyglot_lib::MessagePreviewSnapshot>),
            polyglot_lib::PolyglotError,
        >,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.message_editor_panel.update(cx, |panel, cx| {
            panel.set_translation_state(None, cx);
        });
        match res {
            Ok((written_paths, fresh_snap)) => {
                if let Some(first) = written_paths.first() {
                    self.last_self_save = Some((first.clone(), Instant::now()));
                }
                let written_set: HashSet<PathBuf> = written_paths.into_iter().collect();
                self.reload_active_editor_if_modified(&written_set, window, cx);
                if self.message_editor_panel_open
                    && self.message_editor_panel.read(cx).project_ix() == project_ix
                    && self.message_editor_panel.read(cx).current_key() == Some(key.as_str())
                    && let Some(snap) = fresh_snap
                {
                    self.message_editor_panel.update(cx, |panel, cx| {
                        panel.refresh_snapshot_preserving_state(snap, window, cx);
                    });
                }
                self.schedule_compile_with_scope(
                    target_proj_ix,
                    CompileScope::Messages,
                    Duration::ZERO,
                    window,
                    cx,
                );
            }
            Err(err) => {
                error!(error = %err, "failed to undo message editor AI translation");
            }
        }
    }

    /// Opens the project import wizard modal and closes other conflicting overlays.
    pub fn open_import_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay_without_focus(&OverlayId::CommandPalette);
        self.close_overlay_without_focus(&OverlayId::ProjectActionModal);
        self.open_overlay(OverlayId::ImportWizard, window, cx);
        self.import_wizard.update(cx, |wizard, cx| {
            wizard.open(window, cx);
        });
        cx.notify();
    }

    pub(super) fn close_import_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.overlays.is_open(&OverlayId::ImportWizard) {
            return;
        }
        self.close_overlay(&OverlayId::ImportWizard, window, cx);
    }

    pub(super) fn on_import_wizard_event(
        &mut self,
        _modal: &Entity<ImportWizardModal>,
        event: &ImportWizardEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ImportWizardEvent::Closed => {
                self.close_import_wizard(window, cx);
            }
            ImportWizardEvent::PickSourceFolder => {
                self.prompt_import_source_folder(window, cx);
            }
            ImportWizardEvent::PickDestFolder => {
                self.prompt_import_dest_folder(window, cx);
            }
            ImportWizardEvent::ImportCompleted {
                config_path,
                file_count,
                project_name,
            } => {
                self.close_import_wizard(window, cx);
                let open_res = self.open_project_path(config_path, window, cx);
                if open_res.is_ok() {
                    window.push_notification(
                        Notification::success(tf(
                            keys::NOTIFICATION_IMPORT_COMPLETE_BODY,
                            &[
                                ("count", (*file_count).into()),
                                ("project", project_name.as_str().into()),
                            ],
                        ))
                        .title(t(keys::NOTIFICATION_IMPORT_COMPLETE_TITLE)),
                        cx,
                    );
                }
            }
        }
    }

    pub(super) fn prompt_import_source_folder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        let wizard = self.import_wizard.clone();
        cx.spawn_in(window, async move |_this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = wizard.update_in(cx, |w, window, cx| {
                w.load_source_folder(&folder, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn prompt_import_dest_folder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        let wizard = self.import_wizard.clone();
        cx.spawn_in(window, async move |_this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = wizard.update_in(cx, |w, _window, cx| {
                w.set_dest_folder(folder, cx);
            });
        })
        .detach();
    }

    pub(super) fn on_project_action_modal_event(
        &mut self,
        _modal: &Entity<ProjectActionModal>,
        event: &ProjectActionModalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProjectActionModalEvent::Closed => {
                self.close_project_action_modal(window, cx);
            }
            ProjectActionModalEvent::OpenProject => {
                self.close_project_action_modal(window, cx);
                self.on_open_project_click(window, cx);
            }
            ProjectActionModalEvent::NewProject => {
                self.close_project_action_modal(window, cx);
                self.on_new_project_click(window, cx);
            }
            ProjectActionModalEvent::SubmitNewSourceFile {
                project_ix,
                locale,
                raw_name,
                ext,
            } => {
                self.submit_new_locale_file(
                    *project_ix,
                    locale,
                    None,
                    raw_name,
                    Some(ext.as_str()),
                    window,
                    cx,
                );
                if let Some(err) = self.file_dialog_error.clone() {
                    self.project_action_modal.update(cx, |modal, cx| {
                        modal.set_file_error(Some(err), cx);
                    });
                } else {
                    self.close_project_action_modal(window, cx);
                }
            }
            ProjectActionModalEvent::SubmitNewFolder {
                project_ix,
                locale,
                raw_name,
            } => {
                self.submit_new_locale_folder(*project_ix, locale, None, raw_name, window, cx);
                if let Some(err) = self.file_dialog_error.clone() {
                    self.project_action_modal.update(cx, |modal, cx| {
                        modal.set_file_error(Some(err), cx);
                    });
                } else {
                    self.close_project_action_modal(window, cx);
                }
            }
            ProjectActionModalEvent::SelectLanguage {
                project_ix,
                workspace_ix,
                tag,
            } => {
                self.close_project_action_modal(window, cx);
                if let Some(ws_ix) = workspace_ix {
                    self.add_target_locale_to_workspace(*ws_ix, tag.clone(), window, cx);
                } else {
                    self.add_target_locale(*project_ix, tag.clone(), window, cx);
                }
            }
            ProjectActionModalEvent::SelectOutputTarget { project_ix, format } => {
                self.close_project_action_modal(window, cx);
                self.add_output_target(*project_ix, *format, window, cx);
            }
            ProjectActionModalEvent::ConfirmEnforceProtectedTerms {
                project_ix,
                workspace_ix,
            } => {
                self.close_project_action_modal(window, cx);
                self.enforce_protected_terms_for_scope(*project_ix, *workspace_ix, window, cx);
            }
            ProjectActionModalEvent::ConfirmSyncMissingKeys {
                project_ix,
                workspace_ix,
            } => {
                self.close_project_action_modal(window, cx);
                self.sync_missing_keys_for_scope(*project_ix, *workspace_ix, window, cx);
            }
            ProjectActionModalEvent::ConfirmUpdateTranslations {
                project_ix,
                workspace_ix,
            } => {
                self.close_project_action_modal(window, cx);
                self.update_translations_for_scope(*project_ix, *workspace_ix, window, cx);
            }
            ProjectActionModalEvent::ConfirmRemoveStaleKeys {
                project_ix,
                workspace_ix,
            } => {
                self.close_project_action_modal(window, cx);
                self.remove_stale_keys_for_scope(*project_ix, *workspace_ix, window, cx);
            }
            ProjectActionModalEvent::ConfirmManageDatabase {
                project_ix,
                workspace_ix,
            } => {
                self.close_project_action_modal(window, cx);
                self.delete_database_data_for_scope(*project_ix, *workspace_ix, window, cx);
            }
        }
    }

    pub(super) fn on_command_palette_event(
        &mut self,
        _palette: &Entity<CommandPaletteView>,
        event: &CommandPaletteEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            CommandPaletteEvent::Closed => {
                self.close_command_palette(window, cx);
            }
            CommandPaletteEvent::Selected { command_id } => {
                self.close_command_palette(window, cx);
                self.execute_command_palette_item(command_id, window, cx);
            }
            CommandPaletteEvent::ExtensionSelected { command_id } => {
                self.close_command_palette(window, cx);
                self.dispatch_extension_action(command_id, window, cx);
            }
        }
    }

    pub(super) fn execute_command_palette_item(
        &mut self,
        command_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command_id {
            "add-language" => {
                self.open_project_action_modal(ProjectActionKind::AddLanguage, window, cx);
            }
            "edit-ai-prompts" => {
                self.open_prompts_editor(PromptsEditorTab::System, window, cx);
            }
            "update-translations" => {
                self.open_project_action_modal(ProjectActionKind::UpdateTranslations, window, cx);
            }
            "new-glossary" => {
                self.open_new_glossary(window, cx);
            }
            "import-glossary" => {
                self.prompt_import_glossary(cx);
            }
            "enforce-protected-terms" => {
                self.open_project_action_modal(
                    ProjectActionKind::EnforceProtectedTerms,
                    window,
                    cx,
                );
            }
            "sync-missing-keys" => {
                self.open_project_action_modal(ProjectActionKind::SyncMissingKeys, window, cx);
            }
            "remove-stale-keys" => {
                self.open_project_action_modal(ProjectActionKind::RemoveStaleKeys, window, cx);
            }
            "new-project" => {
                self.on_new_project_click(window, cx);
            }
            "open-project" => {
                self.on_open_project_click(window, cx);
            }
            "import-localizations" => {
                self.open_import_wizard(window, cx);
            }
            "open-sandbox" => {
                self.open_or_download_sandbox(false, window, cx);
            }
            "reset-sandbox" => {
                self.open_or_download_sandbox(true, window, cx);
            }
            "manage-database" => {
                self.open_project_action_modal(ProjectActionKind::ManageDatabase, window, cx);
            }
            "show-project" => {
                self.show_active_project_summary(window, cx);
            }
            "build-project" => {
                self.build_all_targets(window, cx);
            }
            "build-messages" => {
                self.build_targets_with_scope(CompileScope::Messages, window, cx);
            }
            "build-documents" => {
                self.build_targets_with_scope(CompileScope::Documents, window, cx);
            }
            "format-files" => {
                self.format_all_project_files(window, cx);
            }
            "new-source-file" => {
                self.open_project_action_modal(ProjectActionKind::NewSourceFile, window, cx);
            }
            "new-folder" => {
                self.open_project_action_modal(ProjectActionKind::NewFolder, window, cx);
            }
            "add-target" => {
                self.open_project_action_modal(ProjectActionKind::AddTarget, window, cx);
            }
            "toggle-sidebar" => {
                self.set_sidebar_visible(!self.show_sidebar, cx);
            }
            "toggle-editor" => {
                self.toggle_editor_panel(window, cx);
            }
            "toggle-diagnostics" => {
                self.set_diagnostics_visible(!self.show_diagnostics, cx);
            }
            "toggle-notes" => {
                self.set_notes_visible(!self.show_notes, cx);
            }
            "toggle-history" => {
                self.set_history_visible(!self.show_history, cx);
            }
            "toggle-ai-assistant" => {
                self.set_ai_chat_visible(!self.show_ai_chat, cx);
            }
            "next-project" => {
                self.select_adjacent_project_tab(1, window, cx);
            }
            "prev-project" => {
                self.select_adjacent_project_tab(-1, window, cx);
            }
            "new-window" => {
                crate::open_new_studio_window(cx);
            }
            "switch-window" => {
                crate::switch_to_next_window(cx);
            }
            _ => {}
        }
    }
}

fn apply_quick_translate_auto_approvals(
    store: &mut TranslationStore,
    root_dir: &Path,
    ws_root: Option<&Path>,
    config: &polyglot_lib::PolyglotConfig,
    key: &str,
    source_text: &str,
    locales: &[String],
) {
    if locales.is_empty() {
        return;
    }
    let _ = store.sync_project_from_disk(root_dir, config);
    let materialize_loanword = glossary::is_plain_loanword_candidate(source_text);
    for loc in locales {
        let _ = store.set_entry_approved_identical(
            root_dir,
            config,
            loc,
            key,
            true,
            Some("ai-assistant"),
        );
        if materialize_loanword {
            let _ = store.record_identical_loanword_in_terminology(
                root_dir,
                ws_root,
                &config.project.source_locale,
                loc,
                source_text,
                Some("ai-assistant"),
            );
        }
    }
}

struct PartitionedQuickTranslations {
    changed_translations: Vec<(String, String)>,
    changed_previous_targets: Vec<(String, Option<String>)>,
    naturally_identical_locales: Vec<String>,
    warning: Option<String>,
    identical_notice: Option<String>,
}

fn partition_quick_translate_outcome(
    outcome: crate::ai::quick_translate::QuickTranslateResult,
    previous_targets: &[(String, Option<String>)],
    source_value: &str,
    source_is_protected: bool,
) -> PartitionedQuickTranslations {
    let mut changed_translations = Vec::new();
    let mut changed_previous_targets = Vec::new();
    let mut unchanged_locales = Vec::new();
    let mut naturally_identical_locales = Vec::new();

    for (loc, new_val) in outcome.translations {
        let prev_val = previous_targets
            .iter()
            .find(|(l, _)| l.eq_ignore_ascii_case(&loc))
            .and_then(|(_, v)| v.as_deref());
        let marked_identical = outcome
            .identical_locales
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&loc));
        let same_as_prev = prev_val.is_some_and(|prev| prev.trim() == new_val.trim());
        let echoed_source = !source_is_protected && new_val.trim() == source_value.trim();

        if marked_identical && echoed_source {
            naturally_identical_locales.push(loc.clone());
            // Still write if the key was previously missing on disk; skip no-op rewrites if already present.
            if prev_val.is_none() {
                changed_previous_targets.push((loc.clone(), None));
                changed_translations.push((loc, new_val));
            }
            continue;
        }
        if same_as_prev || echoed_source {
            unchanged_locales.push(loc);
            continue;
        }
        changed_previous_targets.push((loc.clone(), prev_val.map(str::to_string)));
        changed_translations.push((loc, new_val));
    }

    let issues =
        collect_quick_translate_issues(&outcome.skipped, &outcome.missing, &unchanged_locales);

    let identical_notice = (!naturally_identical_locales.is_empty()).then(|| {
        tf(
            keys::MESSAGE_EDITOR_TRANSLATE_IDENTICAL_NOTICE,
            &[("locales", naturally_identical_locales.join(", ").into())],
        )
    });
    let warning = (!issues.is_empty()).then(|| issues.join("; "));
    PartitionedQuickTranslations {
        changed_translations,
        changed_previous_targets,
        naturally_identical_locales,
        warning,
        identical_notice,
    }
}

fn collect_quick_translate_issues(
    skipped: &[(String, String)],
    missing: &[String],
    unchanged_locales: &[String],
) -> Vec<String> {
    let mut issues = Vec::new();
    for (loc, skip_err) in skipped {
        issues.push(format!("{loc}: {skip_err}"));
    }
    if !missing.is_empty() {
        issues.push(format!("Omitted locale(s): {}", missing.join(", ")));
    }
    if !unchanged_locales.is_empty() {
        issues.push(format!(
            "Unchanged translation(s): {}",
            unchanged_locales.join(", ")
        ));
    }
    if !issues.is_empty() {
        warn!(
            skipped = skipped.len(),
            missing = ?missing,
            unchanged = ?unchanged_locales,
            "quick message translation reported issues"
        );
    }
    issues
}

fn load_translation_prep_context(
    project_root: &Path,
    config: &polyglot_lib::PolyglotConfig,
    ws_root: Option<&Path>,
    key: &str,
    target_locales: &[String],
) -> (Vec<String>, Vec<(String, Option<String>)>) {
    let terms = polyglot_lib::load_protected_terms_from_disk(project_root, config, ws_root)
        .map(|m| m.all_terms())
        .unwrap_or_default();
    let prev_targets = polyglot_lib::load_catalog(project_root, config)
        .ok()
        .and_then(|cat| polyglot_lib::build_message_preview(&cat, key))
        .map(|snap| {
            target_locales
                .iter()
                .map(|loc| {
                    let val = snap
                        .locales
                        .iter()
                        .find(|e| e.locale == *loc)
                        .and_then(|e| e.raw_value.clone());
                    (loc.clone(), val)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    (terms, prev_targets)
}

fn persist_message_editor_edits(
    db_path: Option<&Path>,
    project_root: &Path,
    config: &polyglot_lib::PolyglotConfig,
    key: &str,
    edits: &[(String, String)],
    origin: polyglot_lib::TranslationOrigin,
    commit_message: &str,
) -> Result<Vec<PathBuf>, polyglot_lib::PolyglotError> {
    let mut store = match db_path {
        Some(p) => TranslationStore::open_at(p)?,
        None => TranslationStore::open_default()?,
    };
    let _ = store.sync_project_from_disk(project_root, config)?;
    let canonical_locales: Vec<String> = polyglot_lib::load_catalog(project_root, config)
        .map(|cat| cat.locales.keys().map(|l| l.to_string()).collect())
        .unwrap_or_else(|_| config.project.locales.clone());
    let mut all_written = Vec::new();

    for (raw_locale, raw_value) in edits {
        let locale = canonical_locales
            .iter()
            .find(|c| c.eq_ignore_ascii_case(raw_locale))
            .map(String::as_str)
            .unwrap_or(raw_locale.as_str());
        let upsert = polyglot_lib::EntryUpsert {
            key: key.to_string(),
            body: raw_value.to_string(),
            attributes: Default::default(),
            comment: None,
            file: None,
            approved_identical: false,
        };

        let written = store.upsert_entries(
            project_root,
            config,
            locale,
            &[upsert],
            origin,
            None,
            Some(commit_message),
        )?;
        all_written.extend(written);
    }

    Ok(all_written)
}

fn persist_undo_message_editor_targets(
    db_path: Option<&Path>,
    project_root: &Path,
    config: &polyglot_lib::PolyglotConfig,
    files_by_locale: &[(String, Vec<PathBuf>)],
    key: &str,
    previous_targets: &[(String, Option<String>)],
) -> Result<Vec<PathBuf>, polyglot_lib::PolyglotError> {
    let mut restored_edits = Vec::new();
    let mut deleted_files = Vec::new();
    for (locale, prev_val) in previous_targets {
        if let Some(val) = prev_val {
            restored_edits.push((locale.clone(), val.clone()));
        } else if let Some((_, files)) = files_by_locale.iter().find(|(loc, _)| loc == locale) {
            let _ = polyglot_lib::delete_message_from_project_files(
                files,
                key,
                config.project.source_format,
            )?;
            deleted_files.extend(files.iter().cloned());
        }
    }

    let mut written = if !restored_edits.is_empty() {
        persist_message_editor_edits(
            db_path,
            project_root,
            config,
            key,
            &restored_edits,
            polyglot_lib::TranslationOrigin::Human,
            "Undo AI translation in Message editor",
        )?
    } else {
        Vec::new()
    };

    if !deleted_files.is_empty() {
        let mut store = match db_path {
            Some(p) => TranslationStore::open_at(p)?,
            None => TranslationStore::open_default()?,
        };
        let _ = store.sync_project_from_disk(project_root, config)?;
        written.extend(deleted_files);
    }

    Ok(written)
}
