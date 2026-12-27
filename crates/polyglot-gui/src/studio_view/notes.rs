use super::*;
use crate::notes_panel::{NotesFilter, NotesPanelEvent, NotesScope, ScopedNoteItem};
use polyglot_lib::{LocaleNoteRecord, NoteTargetKind, TranslationStore};
use std::collections::BTreeSet;

enum NotesRefreshRequest {
    Empty,
    Project {
        project_root: PathBuf,
        project_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
    },
    Workspace {
        workspace_root: PathBuf,
        workspace_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        members: Vec<(PathBuf, String)>,
    },
}

struct NotesSnapshot {
    scope: NotesScope,
    items: Vec<ScopedNoteItem>,
    total_unfiltered_count: usize,
}

fn open_notes_store(
    db_path: Option<&Path>,
) -> Result<TranslationStore, polyglot_lib::PolyglotError> {
    match db_path {
        Some(path) => TranslationStore::open_at(path),
        None => TranslationStore::open_default(),
    }
}

fn load_notes_snapshot(
    db_path: Option<&Path>,
    req: NotesRefreshRequest,
    filter: NotesFilter,
    query: &str,
) -> NotesSnapshot {
    let target_kind = filter.to_target_kind();
    let trimmed_query = query.trim();
    let query_opt = (!trimmed_query.is_empty()).then_some(trimmed_query);

    match req {
        NotesRefreshRequest::Empty => NotesSnapshot {
            scope: NotesScope::None,
            items: Vec::new(),
            total_unfiltered_count: 0,
        },
        NotesRefreshRequest::Project {
            project_root,
            project_name,
            locale,
            available_locales,
        } => {
            let mut items = Vec::new();
            let mut total_unfiltered_count = 0usize;
            if let Ok(store) = open_notes_store(db_path)
                && let Ok(Some(proj)) = store.get_project_by_root(&project_root)
            {
                if let Ok(all) = store.list_project_notes(proj.id, None, None, None) {
                    total_unfiltered_count = all.len();
                }
                if let Ok(filtered) =
                    store.list_project_notes(proj.id, locale.as_deref(), target_kind, query_opt)
                {
                    items.extend(filtered.into_iter().map(|note| ScopedNoteItem {
                        project_root: project_root.clone(),
                        project_name: project_name.clone(),
                        note,
                    }));
                }
            }
            NotesSnapshot {
                scope: NotesScope::Project {
                    project_root,
                    project_name,
                    locale,
                    available_locales,
                },
                items,
                total_unfiltered_count,
            }
        }
        NotesRefreshRequest::Workspace {
            workspace_root,
            workspace_name,
            locale,
            available_locales,
            members,
        } => {
            let mut items = Vec::new();
            let mut total_unfiltered_count = 0usize;
            if let Ok(store) = open_notes_store(db_path) {
                for (member_root, member_name) in members {
                    let Ok(Some(proj)) = store.get_project_by_root(&member_root) else {
                        continue;
                    };
                    if let Ok(all) = store.list_project_notes(proj.id, None, None, None) {
                        total_unfiltered_count += all.len();
                    }
                    if let Ok(filtered) =
                        store.list_project_notes(proj.id, locale.as_deref(), target_kind, query_opt)
                    {
                        items.extend(filtered.into_iter().map(|note| ScopedNoteItem {
                            project_root: member_root.clone(),
                            project_name: member_name.clone(),
                            note,
                        }));
                    }
                }
            }
            items.sort_by(|a, b| {
                b.note
                    .updated_at
                    .cmp(&a.note.updated_at)
                    .then_with(|| a.note.locale.cmp(&b.note.locale))
                    .then_with(|| a.note.target_key.cmp(&b.note.target_key))
                    .then_with(|| a.note.line_number.cmp(&b.note.line_number))
            });
            NotesSnapshot {
                scope: NotesScope::Workspace {
                    workspace_root,
                    workspace_name,
                    locale,
                    available_locales,
                },
                items,
                total_unfiltered_count,
            }
        }
    }
}

impl PolyglotStudio {
    /// Shows or hides the right-hand Notes panel and updates menu checkmarks and persisted layout.
    pub fn set_notes_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_notes = visible;
        self.sync_app_menus(cx);
        self.persist_session(cx);
        if visible {
            self.refresh_notes_panel(cx);
        }
        cx.notify();
    }

    fn build_notes_refresh_request(&self) -> NotesRefreshRequest {
        if let Some(ws_ix) = self.model.active_workspace_summary_ix
            && let Some(ws) = self.model.workspaces.get(ws_ix)
        {
            let mut locales = BTreeSet::new();
            let mut members = Vec::new();
            for proj_ix in self.model.workspace_member_project_indices(ws_ix) {
                let Some(proj) = self.model.projects.get(proj_ix) else {
                    continue;
                };
                if !proj.is_configured || proj.is_missing {
                    continue;
                }
                locales.insert(proj.config.project.source_locale.clone());
                locales.extend(proj.config.project.locales.iter().cloned());
                members.push((proj.root_dir.clone(), proj.config.project.name.clone()));
            }
            let available_locales: Vec<String> = locales.into_iter().collect();
            let locale = self
                .notes_locale_override
                .as_ref()
                .filter(|loc| available_locales.iter().any(|a| a == *loc))
                .cloned();
            return NotesRefreshRequest::Workspace {
                workspace_root: ws.root_dir.clone(),
                workspace_name: ws.name.clone(),
                locale,
                available_locales,
                members,
            };
        }

        if let Some(proj) = self.model.active_project() {
            let mut locales = BTreeSet::new();
            locales.insert(proj.config.project.source_locale.clone());
            for loc in &proj.config.project.locales {
                locales.insert(loc.clone());
            }
            let available_locales: Vec<String> = locales.into_iter().collect();
            let locale = self
                .notes_locale_override
                .as_ref()
                .filter(|loc| available_locales.iter().any(|a| a == *loc))
                .cloned();
            return NotesRefreshRequest::Project {
                project_root: proj.root_dir.clone(),
                project_name: proj.config.project.name.clone(),
                locale,
                available_locales,
            };
        }

        NotesRefreshRequest::Empty
    }

    /// Asynchronously refreshes the right-hand Notes panel if it is currently visible.
    pub fn refresh_notes_panel(&mut self, cx: &mut Context<Self>) {
        if !self.show_notes {
            return;
        }
        let req = self.build_notes_refresh_request();
        if matches!(req, NotesRefreshRequest::Empty) {
            self.notes_refresh_task = None;
            self.notes_panel.update(cx, |panel, cx| panel.clear(cx));
            return;
        }

        self.notes_refresh_gen = self.notes_refresh_gen.wrapping_add(1);
        let generation = self.notes_refresh_gen;
        let db_path = self.db_path.clone();
        let filter = self.notes_filter;
        let query = self.notes_search_query.clone();

        self.notes_panel
            .update(cx, |panel, cx| panel.set_loading(true, cx));

        self.notes_refresh_task = Some(cx.spawn(async move |this, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { load_notes_snapshot(db_path.as_deref(), req, filter, &query) })
                .await;
            let _ = this.update(cx, |studio, cx| {
                if studio.notes_refresh_gen != generation || !studio.show_notes {
                    return;
                }
                studio.notes_panel.update(cx, |panel, cx| {
                    panel.set_notes(
                        snapshot.scope,
                        snapshot.items,
                        snapshot.total_unfiltered_count,
                        cx,
                    );
                });
            });
        }));
    }

    pub(super) fn on_notes_panel_event(
        &mut self,
        _panel: &Entity<NotesPanelView>,
        event: &NotesPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            NotesPanelEvent::Close => self.set_notes_visible(false, cx),
            NotesPanelEvent::SelectLocale(locale) => {
                self.notes_locale_override = locale.clone();
                self.refresh_notes_panel(cx);
            }
            NotesPanelEvent::SetFilter(filter) => {
                self.notes_filter = *filter;
                self.refresh_notes_panel(cx);
                self.schedule_session_save(window, cx);
            }
            NotesPanelEvent::SetSearchQuery(query) => {
                self.notes_search_query = query.clone();
                self.refresh_notes_panel(cx);
            }
            NotesPanelEvent::JumpToNote { project_root, note } => {
                self.jump_to_note_target(project_root, note, window, cx);
            }
            NotesPanelEvent::OpenInMessageEditor {
                project_root,
                locale: _,
                entry_key,
            } => {
                self.open_note_in_message_editor(project_root, entry_key, window, cx);
            }
            NotesPanelEvent::DeleteNote { project_root, note } => {
                self.delete_note_from_panel(project_root, note, window, cx);
            }
        }
    }

    fn jump_to_note_target(
        &mut self,
        project_root: &Path,
        note: &LocaleNoteRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj_ix) = self
            .model
            .projects
            .iter()
            .position(|p| p.root_dir == project_root)
        else {
            return;
        };
        let Some(proj) = self.model.projects.get(proj_ix) else {
            return;
        };
        let source_root = proj.root_dir.join(&proj.config.project.source_dir);

        let target_span = match note.target_kind {
            NoteTargetKind::Message => {
                let resolved = self.open_translation_store().ok().and_then(|store| {
                    let db_proj = store.get_project_by_root(&proj.root_dir).ok()??;
                    store
                        .resolve_entry_location(
                            db_proj.id,
                            &source_root,
                            &note.locale,
                            &note.target_key,
                        )
                        .ok()?
                });
                resolved.map(|(file, line)| SpanInfo {
                    file: Some(file),
                    line,
                    column: Some(1),
                    byte_range: None,
                })
            }
            NoteTargetKind::Document => {
                let nested = source_root.join(&note.locale).join(&note.target_key);
                let path = if nested.is_file() {
                    nested
                } else {
                    source_root.join(&note.target_key)
                };
                path.is_file().then(|| SpanInfo {
                    file: Some(path),
                    line: Some(note.line_number.unwrap_or(0) + 1),
                    column: Some(1),
                    byte_range: None,
                })
            }
        };

        let Some(span) = target_span else {
            return;
        };

        if self.model.active_project_ix != Some(proj_ix)
            || self.model.active_workspace_summary_ix.is_some()
        {
            self.focus_project_from_tree(proj_ix, false, window, cx);
            self.model.clear_workspace_summary();
        }
        self.jump_to_span_in_source_editor(&span, window, cx);
        cx.notify();
    }

    fn open_note_in_message_editor(
        &mut self,
        project_root: &Path,
        entry_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj_ix) = self
            .model
            .projects
            .iter()
            .position(|p| p.root_dir == project_root)
        else {
            return;
        };
        let key = entry_key.to_string();
        self.guard_unsaved_source_editor(window, cx, move |studio, window, cx| {
            studio.editing_ai_prompts = false;
            studio.editing_workspace_config = false;
            studio.model.clear_workspace_summary();
            if studio.model.active_project_ix != Some(proj_ix) {
                studio.model.select_project(proj_ix);
            }
            if let Some(proj) = studio.model.projects.get_mut(proj_ix) {
                proj.set_active_project_summary();
            }
            studio.ensure_editor_visible(cx);
            studio.sync_project_summary_view(false, window, cx);
            studio.project_summary.update(cx, |summary, cx| {
                summary.set_active_tab(crate::project_summary::SummaryTab::Messages, window, cx);
            });
            studio.open_message_editor(None, &key, window, cx);
            studio.sync_tree_selection_to_active_doc(cx);
            studio.persist_session(cx);
        });
    }

    fn delete_note_from_panel(
        &mut self,
        project_root: &Path,
        note: &LocaleNoteRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self
            .model
            .projects
            .iter()
            .find(|p| p.root_dir == project_root)
            .cloned()
        else {
            return;
        };
        let Ok(mut store) = self.open_translation_store() else {
            return;
        };
        let res = match note.target_kind {
            NoteTargetKind::Message => store
                .upsert_message_note(
                    &proj.root_dir,
                    &proj.config,
                    &note.locale,
                    &note.target_key,
                    "",
                )
                .map(|_| ()),
            NoteTargetKind::Document => store
                .upsert_document_note(
                    &proj.root_dir,
                    &proj.config,
                    &note.locale,
                    &note.target_key,
                    Some(&note.id),
                    note.line_number.unwrap_or(0),
                    "",
                )
                .map(|_| ()),
        };
        if let Err(err) = res {
            tracing::warn!(error = %err, "Failed to delete note from Notes panel");
            return;
        }
        self.refresh_notes_panel(cx);
        self.reload_active_file_notes(cx);
        self.refresh_summary_noted_targets(cx);
        self.sync_project_summary_view(false, window, cx);
        self.invalidate_history_cache();
        self.schedule_history_refresh(history::HistoryRefreshReason::DataChanged, cx);
    }
}
