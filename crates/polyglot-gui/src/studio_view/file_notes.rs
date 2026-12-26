use super::*;
use crate::editor_notes::{
    DeleteEditorNote, EditEditorNote, FileNoteCard, FileNoteTarget, Mf2LineIndex,
    OpenInMessageEditor,
};
use gpui_kit::ScrollEvent;
use gpui_kit::component::input::{default_context_menu, spelling_context_menu};

const NOTE_BUBBLE_WIDTH_PX: f32 = 264.0;
const NOTE_ICON_HEIGHT_PX: f32 = 20.0;
const NOTE_CARD_MIN_HEIGHT_PX: f32 = 58.0;
const NOTE_CARD_EDIT_HEIGHT_PX: f32 = 136.0;
const NOTE_CARD_GAP_PX: f32 = 6.0;
const NOTE_OVERLAY_RIGHT_PX: f32 = 18.0;

#[derive(Clone)]
enum ActiveNoteFileKind {
    Mf2 {
        root_dir: PathBuf,
        locale: String,
        index: Mf2LineIndex,
    },
    Document {
        root_dir: PathBuf,
        locale: String,
        rel_path: String,
    },
}

fn resolve_active_note_file(
    root_dir: &Path,
    config: &polyglot_lib::PolyglotConfig,
    locale: Option<String>,
    active_path: &Path,
    editor_text: &str,
) -> Option<ActiveNoteFileKind> {
    if active_path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("polyglot.toml"))
    {
        return None;
    }
    let locale = locale?;
    let source_root = root_dir.join(&config.project.source_dir);

    if PlainTextFormat::is_plain_text_path(active_path) {
        let locale_dir = source_root.join(&locale);
        let rel_path = active_path
            .strip_prefix(&locale_dir)
            .or_else(|_| active_path.strip_prefix(&source_root))
            .ok()?
            .to_string_lossy()
            .replace('\\', "/");
        return Some(ActiveNoteFileKind::Document {
            root_dir: root_dir.to_path_buf(),
            locale,
            rel_path,
        });
    }

    let is_mf2 = active_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mf2"));
    if !is_mf2 {
        return None;
    }

    let index = build_mf2_line_index(active_path, &locale, editor_text);
    Some(ActiveNoteFileKind::Mf2 {
        root_dir: root_dir.to_path_buf(),
        locale,
        index,
    })
}

fn build_mf2_line_index(path: &Path, locale: &str, text: &str) -> Mf2LineIndex {
    let parsed = polyglot_lib::parser::icu_mf2::parse_mf2_resource(text, path, locale);
    let decls: Vec<(String, usize)> = parsed
        .messages
        .values()
        .filter_map(|m| m.span.line.map(|line| (m.id.clone(), line)))
        .collect();
    let total_lines = text.lines().count().max(1);
    Mf2LineIndex::from_declarations(decls, total_lines)
}

fn load_notes_for_active_file(
    db_path: Option<&Path>,
    kind: &ActiveNoteFileKind,
) -> Vec<FileNoteCard> {
    let store = match db_path {
        Some(p) => TranslationStore::open_at(p).ok(),
        None => TranslationStore::open_default().ok(),
    };
    let Some(store) = store else {
        return Vec::new();
    };
    match kind {
        ActiveNoteFileKind::Mf2 {
            root_dir,
            locale,
            index,
        } => {
            let Ok(Some(rec)) = store.get_project_by_root(root_dir) else {
                return Vec::new();
            };
            let notes = store
                .list_notes_for_locale_messages(rec.id, locale)
                .unwrap_or_default();
            let mut cards: Vec<FileNoteCard> = notes
                .into_iter()
                .filter_map(|(key, note)| {
                    let row = index.declaration_row_for_key(&key)?;
                    Some(FileNoteCard {
                        row,
                        target: FileNoteTarget::Message {
                            key: key.clone(),
                            declaration_row: row,
                        },
                        label: key,
                        body: note.body,
                    })
                })
                .collect();
            cards.sort_by_key(|c| c.row);
            cards
        }
        ActiveNoteFileKind::Document {
            root_dir,
            locale,
            rel_path,
        } => {
            let Ok(Some(rec)) = store.get_project_by_root(root_dir) else {
                return Vec::new();
            };
            store
                .list_document_notes(rec.id, locale, rel_path)
                .unwrap_or_default()
                .into_iter()
                .map(|note| {
                    let row = note.line_number.unwrap_or(0);
                    FileNoteCard {
                        row,
                        target: FileNoteTarget::Document {
                            rel_path: rel_path.clone(),
                            note_id: Some(note.id),
                            row,
                        },
                        label: tf(
                            keys::EDITOR_NOTE_LINE_LABEL,
                            &[("line", ((row + 1) as i64).into())],
                        ),
                        body: note.body,
                    }
                })
                .collect()
        }
    }
}

type NotedTargetSet = HashSet<(Option<usize>, String)>;

fn load_noted_targets_batch(
    db_path: Option<&Path>,
    targets: Vec<(Option<usize>, PathBuf)>,
) -> (NotedTargetSet, NotedTargetSet) {
    let store = match db_path {
        Some(p) => TranslationStore::open_at(p).ok(),
        None => TranslationStore::open_default().ok(),
    };
    let mut msgs = HashSet::new();
    let mut docs = HashSet::new();
    let Some(store) = store else {
        return (msgs, docs);
    };
    for (proj_ix, root_dir) in targets {
        let Ok(Some(rec)) = store.get_project_by_root(&root_dir) else {
            continue;
        };
        let Ok((m, d)) = store.list_noted_target_keys(rec.id) else {
            continue;
        };
        msgs.extend(m.into_iter().map(|k| (proj_ix, k)));
        docs.extend(d.into_iter().map(|p| (proj_ix, p)));
    }
    (msgs, docs)
}

impl PolyglotStudio {
    /// Returns the sorted list of 0-based rows currently marked with note gutter icons.
    pub fn file_note_gutter_rows(&self) -> Vec<usize> {
        self.file_note_gutter_rows
            .borrow()
            .iter()
            .copied()
            .collect()
    }

    /// Returns the number of cached notes for the currently open file in the File Editor.
    pub fn file_notes_count(&self) -> usize {
        self.file_notes_cards.len()
    }

    /// Returns whether the File Editor's collapsible Notes rail is currently visible.
    pub fn is_file_notes_open(&self) -> bool {
        self.file_notes_open || self.editing_file_note.is_some()
    }

    /// Toggles visibility of the File Editor's collapsible Notes rail.
    pub fn toggle_file_notes_pane(&mut self, cx: &mut Context<Self>) {
        self.file_notes_open = !self.file_notes_open;
        if !self.file_notes_open {
            self.editing_file_note = None;
            self.file_note_input = None;
        }
        cx.notify();
    }

    /// Asynchronously loads `(project_ix, key/rel_path)` sets of messages and documents that
    /// have notes in any locale and updates [`ProjectSummaryView`] in O(1) without UI-thread I/O.
    pub(super) fn refresh_summary_noted_targets(&self, cx: &mut Context<Self>) {
        let targets: Vec<(Option<usize>, PathBuf)> =
            if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                self.model
                    .workspace_member_project_indices(ws_ix)
                    .into_iter()
                    .filter_map(|ix| {
                        self.model
                            .projects
                            .get(ix)
                            .map(|p| (Some(ix), p.root_dir.clone()))
                    })
                    .collect()
            } else if let Some(proj) = self.model.active_project() {
                vec![(None, proj.root_dir.clone())]
            } else {
                Vec::new()
            };

        let summary = self.project_summary.clone();
        if targets.is_empty() {
            summary.update(cx, |view, cx| {
                view.set_noted_targets(HashSet::new(), HashSet::new(), cx);
            });
            return;
        }
        let db_path = self.db_path.clone();
        cx.spawn(async move |_this, cx| {
            let (msg_keys, doc_paths) = cx
                .background_spawn(
                    async move { load_noted_targets_batch(db_path.as_deref(), targets) },
                )
                .await;
            summary.update(cx, |view, cx| {
                view.set_noted_targets(msg_keys, doc_paths, cx);
            });
        })
        .detach();
    }

    pub(super) fn clear_active_file_notes(&mut self, cx: &mut Context<Self>) {
        *self.file_notes_mf2_index.borrow_mut() = Mf2LineIndex::default();
        self.file_notes_cards.clear();
        self.editing_file_note = None;
        self.file_note_input = None;
        self.file_notes_open = false;
        self.file_note_gutter_rows.borrow_mut().clear();
        self.source_editor.update(cx, |_, cx| cx.notify());
    }

    /// Asynchronously loads locale-specific notes for the active file in the File Editor and
    /// updates its O(log N + visible) gutter icon set without blocking the UI thread.
    pub(super) fn reload_active_file_notes(&mut self, cx: &mut Context<Self>) {
        if self.model.is_viewing_output() || self.model.active_workspace_summary_ix.is_some() {
            self.clear_active_file_notes(cx);
            return;
        }
        let Some(proj) = self.model.active_project() else {
            self.clear_active_file_notes(cx);
            return;
        };
        let Some(active_path) = self.model.active_file().cloned() else {
            self.clear_active_file_notes(cx);
            return;
        };
        let editor_text = self.source_editor.read(cx).value().to_string();
        let Some(kind) = resolve_active_note_file(
            &proj.root_dir,
            &proj.config,
            proj.locale_for_file(&active_path),
            &active_path,
            &editor_text,
        ) else {
            self.clear_active_file_notes(cx);
            return;
        };

        if let ActiveNoteFileKind::Mf2 { ref index, .. } = kind {
            *self.file_notes_mf2_index.borrow_mut() = index.clone();
        } else {
            *self.file_notes_mf2_index.borrow_mut() = Mf2LineIndex::default();
        }

        let db_path = self.db_path.clone();
        let expected_path = active_path;
        cx.spawn(async move |this, cx| {
            let cards = cx
                .background_spawn(
                    async move { load_notes_for_active_file(db_path.as_deref(), &kind) },
                )
                .await;
            let _ = this.update(cx, |studio, cx| {
                if studio.model.active_file().map(PathBuf::as_path) != Some(expected_path.as_path())
                {
                    return;
                }
                studio.apply_loaded_file_notes(cards, cx);
            });
        })
        .detach();
    }

    fn apply_loaded_file_notes(&mut self, cards: Vec<FileNoteCard>, cx: &mut Context<Self>) {
        {
            let mut rows = self.file_note_gutter_rows.borrow_mut();
            rows.clear();
            for card in &cards {
                rows.insert(card.row);
            }
        }
        let has_notes = !cards.is_empty();
        self.file_notes_cards = cards;
        if !has_notes && self.editing_file_note.is_none() {
            self.file_notes_open = false;
        }
        self.source_editor.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub(super) fn open_file_note_editor_for_context_row(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self
            .context_menu_note_row
            .get()
            .unwrap_or_else(|| self.source_editor.read(cx).cursor_position().line as usize);
        self.open_file_note_editor_for_row(row, window, cx);
    }

    /// Opens the inline note editor in the File Editor Notes rail for 0-based `row`.
    /// For `.mf2` files, maps any row inside a multiline message to its declaration line.
    pub fn open_file_note_editor_for_row(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.active_project() else {
            return;
        };
        let Some(active_path) = self.model.active_file().cloned() else {
            return;
        };
        let editor_text = self.source_editor.read(cx).value().to_string();
        let Some(kind) = resolve_active_note_file(
            &proj.root_dir,
            &proj.config,
            proj.locale_for_file(&active_path),
            &active_path,
            &editor_text,
        ) else {
            return;
        };

        let (target, initial_body) = match kind {
            ActiveNoteFileKind::Mf2 { index, .. } => {
                *self.file_notes_mf2_index.borrow_mut() = index;
                let resolved = self
                    .file_notes_mf2_index
                    .borrow()
                    .resolve_row(row)
                    .map(|(k, r)| (k.to_string(), r));
                let Some((key, decl_row)) = resolved else {
                    return;
                };
                let existing_body = self
                    .file_notes_cards
                    .iter()
                    .find(|c| {
                        matches!(&c.target, FileNoteTarget::Message { key: k, .. } if k == &key)
                    })
                    .map(|c| c.body.clone())
                    .unwrap_or_default();
                (
                    FileNoteTarget::Message {
                        key,
                        declaration_row: decl_row,
                    },
                    existing_body,
                )
            }
            ActiveNoteFileKind::Document { rel_path, .. } => {
                let existing = self.file_notes_cards.iter().find(|c| c.row == row);
                let (note_id, body) = match existing {
                    Some(card) => {
                        let nid = match &card.target {
                            FileNoteTarget::Document { note_id, .. } => note_id.clone(),
                            _ => None,
                        };
                        (nid, card.body.clone())
                    }
                    None => (None, String::new()),
                };
                (
                    FileNoteTarget::Document {
                        rel_path,
                        note_id,
                        row,
                    },
                    body,
                )
            }
        };

        self.start_editing_file_note_target(target, initial_body, window, cx);
    }

    fn start_editing_file_note_target(
        &mut self,
        target: FileNoteTarget,
        initial_body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end_offset = initial_body.len();
        let input = cx.new(|cx| {
            let mut state =
                TextareaState::new(window, cx).placeholder(t(keys::EDITOR_NOTE_PLACEHOLDER));
            state.set_value(initial_body, window, cx);
            state.set_selected_range(end_offset..end_offset, cx);
            state
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.editing_file_note = Some(target);
        self.file_note_input = Some(input);
        cx.notify();
    }

    fn handle_file_note_edit_key_down(
        &mut self,
        ev: &gpui_kit::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = ev.keystroke.key.as_str();
        let mods = ev.keystroke.modifiers;
        if key == "escape" && !mods.platform && !mods.control && !mods.alt {
            cx.stop_propagation();
            self.cancel_editing_file_note(cx);
            self.source_editor.update(cx, |ed, cx| ed.focus(window, cx));
        } else if key == "s" && (mods.platform || mods.control) && !mods.alt && !mods.shift {
            cx.stop_propagation();
            self.save_editing_file_note(false, window, cx);
            self.source_editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
    }

    /// Cancels editing the active File Editor note without saving.
    pub fn cancel_editing_file_note(&mut self, cx: &mut Context<Self>) {
        self.editing_file_note = None;
        self.file_note_input = None;
        if self.file_notes_cards.is_empty() {
            self.file_notes_open = false;
        }
        cx.notify();
    }

    pub(super) fn open_message_editor_for_context_row(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self
            .context_menu_note_row
            .get()
            .unwrap_or_else(|| self.source_editor.read(cx).cursor_position().line as usize);
        let Some(proj_ix) = self.model.active_project_ix else {
            return;
        };
        let Some(active_path) = self.model.active_file().cloned() else {
            return;
        };
        let is_mf2 = active_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mf2"));
        if !is_mf2 {
            return;
        }
        // Refresh the `.mf2` line index from the live buffer in case lines shifted before save.
        if let Some(proj) = self.model.projects.get(proj_ix)
            && let Some(locale) = proj.locale_for_file(&active_path)
        {
            let text = self.source_editor.read(cx).value().to_string();
            *self.file_notes_mf2_index.borrow_mut() =
                build_mf2_line_index(&active_path, &locale, &text);
        }
        let Some((key, _)) = self
            .file_notes_mf2_index
            .borrow()
            .resolve_row(row)
            .map(|(k, r)| (k.to_string(), r))
        else {
            return;
        };
        self.guard_unsaved_source_editor(window, cx, move |studio, window, cx| {
            studio.editing_ai_prompts = false;
            studio.editing_workspace_config = false;
            studio.model.clear_workspace_summary();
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

    pub(super) fn delete_file_note_for_context_row(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self
            .context_menu_note_row
            .get()
            .unwrap_or_else(|| self.source_editor.read(cx).cursor_position().line as usize);
        self.delete_file_note_for_row(row, window, cx);
    }

    /// Deletes any existing note on `row` (for `.mf2`, resolves multiline message rows to the
    /// message's declaration line).
    pub fn delete_file_note_for_row(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resolved_row = self
            .file_notes_mf2_index
            .borrow()
            .resolve_row(row)
            .map(|(_, decl)| decl)
            .unwrap_or(row);
        let Some(target) = self
            .file_notes_cards
            .iter()
            .find(|c| c.row == resolved_row)
            .map(|c| c.target.clone())
        else {
            return;
        };
        self.delete_file_note_target(target, window, cx);
    }

    /// Deletes `target` immediately from Automerge + SQLite + FTS5 and refreshes the Notes rail.
    pub(super) fn delete_file_note_target(
        &mut self,
        target: FileNoteTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .editing_file_note
            .as_ref()
            .is_some_and(|t| t.slot_key() == target.slot_key())
        {
            self.editing_file_note = None;
            self.file_note_input = None;
        }
        self.persist_file_note_target(target, String::new(), window, cx);
    }

    /// Saves (or deletes when `force_delete == true` or trimmed text is empty) the currently
    /// edited File Editor note to Automerge + SQLite without modifying source files on disk.
    pub fn save_editing_file_note(
        &mut self,
        force_delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.editing_file_note.take() else {
            return;
        };
        let body = if force_delete {
            String::new()
        } else {
            self.file_note_input
                .take()
                .map(|inp| inp.read(cx).value().to_string())
                .unwrap_or_default()
        };
        self.file_note_input = None;
        self.persist_file_note_target(target, body, window, cx);
    }

    fn persist_file_note_target(
        &mut self,
        target: FileNoteTarget,
        body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.active_project() else {
            return;
        };
        let Some(active_path) = self.model.active_file().cloned() else {
            return;
        };
        let Some(locale) = proj.locale_for_file(&active_path) else {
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
                    match target {
                        FileNoteTarget::Message { key, .. } => {
                            store.upsert_message_note(&root_dir, &config, &locale, &key, &body)?;
                        }
                        FileNoteTarget::Document {
                            rel_path,
                            note_id,
                            row,
                        } => {
                            store.upsert_document_note(
                                &root_dir,
                                &config,
                                &locale,
                                &rel_path,
                                note_id.as_deref(),
                                row,
                                &body,
                            )?;
                        }
                    }
                    Ok::<_, polyglot_lib::PolyglotError>(())
                })
                .await;
            if let Err(err) = res {
                warn!(error = %err, "failed to persist file editor note");
            }
            let _ = this.update_in(cx, |studio, _window, cx| {
                studio.invalidate_history_cache();
                if studio.show_history {
                    studio.schedule_history_refresh(
                        history::HistoryRefreshReason::ExplicitControl,
                        cx,
                    );
                }
                studio.reload_active_file_notes(cx);
                studio.refresh_summary_noted_targets(cx);
                studio.refresh_notes_panel(cx);
            });
        })
        .detach();
    }

    pub(super) fn render_source_editor_with_notes(
        &self,
        is_ai_locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor_state = self.source_editor.clone();
        let ctx_row_cell = self.context_menu_note_row.clone();
        let gutter_rows = self.file_note_gutter_rows.clone();
        let mf2_index = self.file_notes_mf2_index.clone();
        let can_note = !is_ai_locked
            && self.model.active_file().is_some_and(|p| {
                !p.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("polyglot.toml"))
            });
        let is_mf2_file = self.model.active_file().is_some_and(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mf2"))
        });

        let editor_el = Editor::new(&self.source_editor)
            .aria_label(t(keys::TOOLTIP_EDITOR_SOURCE))
            .readonly(is_ai_locked)
            .bordered(false)
            .size_full()
            .context_menu(move |menu, _, cx| {
                let state = editor_state.read(cx);
                let misspelling = state.context_menu_misspelling(cx);
                let menu = spelling_context_menu(menu, misspelling.as_ref());
                let menu = default_context_menu(menu, state.context_menu_capabilities());
                let row = state
                    .context_menu_hit()
                    .and_then(|hit| hit.row)
                    .unwrap_or_else(|| state.cursor_position().line as usize);
                ctx_row_cell.set(Some(row));
                let mf2_match = if is_mf2_file {
                    mf2_index.borrow().resolve_row(row).map(|(_, decl)| decl)
                } else {
                    None
                };
                let mut menu = menu;
                let mut added_sep = false;
                if mf2_match.is_some() {
                    menu = menu.separator().menu(
                        t(keys::EDITOR_CTX_OPEN_MESSAGE_EDITOR),
                        Box::new(OpenInMessageEditor),
                    );
                    added_sep = true;
                }
                if !can_note {
                    return menu;
                }
                let resolved_row = mf2_match.unwrap_or(row);
                let has_existing = gutter_rows.borrow().contains(&resolved_row);
                if !added_sep {
                    menu = menu.separator();
                }
                if has_existing {
                    menu.menu(t(keys::EDITOR_CTX_EDIT_NOTE), Box::new(EditEditorNote))
                        .menu(t(keys::EDITOR_CTX_DELETE_NOTE), Box::new(DeleteEditorNote))
                } else {
                    menu.menu(t(keys::EDITOR_CTX_ADD_NOTE), Box::new(EditEditorNote))
                }
            });

        let has_overlay_items =
            !self.file_notes_cards.is_empty() || self.editing_file_note.is_some();
        div()
            .id("editor-source-wrap")
            .test_support()
            .accessibility_id("editor.source")
            .relative()
            .flex_1()
            .min_h_0()
            .size_full()
            .overflow_hidden()
            .child(div().size_full().child(editor_el))
            .when(has_overlay_items, |container| {
                container.children(self.render_editor_note_overlays(is_ai_locked, cx))
            })
            .into_any_element()
    }

    fn render_editor_note_overlays(
        &self,
        is_ai_locked: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (scroll_y, line_height, viewport_h, display_rows) = {
            let editor_ref = self.source_editor.read(cx);
            let scroll_y = editor_ref.scroll_y_f64() as f32;
            let line_height = editor_ref
                .line_height()
                .map(f32::from)
                .unwrap_or_else(|| (f32::from(cx.theme().font_size) * 1.45).max(18.0));
            let bounds_h = f32::from(editor_ref.input_bounds().size.height);
            let viewport_h = if bounds_h > 1.0 { bounds_h } else { 480.0 };
            let display_map = editor_ref.display_map();
            let mut rows =
                std::collections::HashMap::with_capacity(self.file_notes_cards.len() + 1);
            for card in &self.file_notes_cards {
                rows.entry(card.row)
                    .or_insert_with(|| display_map.buffer_line_to_display_row(card.row));
            }
            if let Some(ref target) = self.editing_file_note {
                let r = target.row();
                rows.entry(r)
                    .or_insert_with(|| display_map.buffer_line_to_display_row(r));
            }
            (scroll_y, line_height, viewport_h, rows)
        };

        // Build combined list of saved notes + any brand-new note currently being created.
        let mut items: Vec<(FileNoteCard, bool)> =
            Vec::with_capacity(self.file_notes_cards.len() + 1);
        let editing_slot = self
            .editing_file_note
            .as_ref()
            .map(FileNoteTarget::slot_key);
        let mut matched_editing = false;
        for card in &self.file_notes_cards {
            let is_editing = editing_slot.as_deref() == Some(card.target.slot_key().as_str());
            if is_editing {
                matched_editing = true;
            }
            items.push((card.clone(), is_editing));
        }
        if !matched_editing && let Some(ref target) = self.editing_file_note {
            let label = match target {
                FileNoteTarget::Message { key, .. } => key.clone(),
                FileNoteTarget::Document { row, .. } => tf(
                    keys::EDITOR_NOTE_LINE_LABEL,
                    &[("line", ((row + 1) as i64).into())],
                ),
            };
            items.push((
                FileNoteCard {
                    row: target.row(),
                    target: target.clone(),
                    label,
                    body: String::new(),
                },
                true,
            ));
            items.sort_by_key(|(c, _)| c.row);
        }

        let bubbles_expanded = self.file_notes_open;
        let top_padding = f32::from(gpui_kit::component::Size::Medium.input_py());
        let mut positioned: Vec<(f32, FileNoteCard, bool)> = Vec::with_capacity(items.len());
        let mut min_next_y = f32::NEG_INFINITY;
        for (card, is_editing) in items {
            let display_row = display_rows.get(&card.row).copied().unwrap_or(card.row);
            let est_h = if is_editing {
                NOTE_CARD_EDIT_HEIGHT_PX
            } else if bubbles_expanded {
                let extra_lines = card.body.lines().count().saturating_sub(1).min(4) as f32;
                NOTE_CARD_MIN_HEIGHT_PX + extra_lines * 16.0
            } else {
                NOTE_ICON_HEIGHT_PX
            };
            let line_top = top_padding + (display_row as f32 * line_height) + scroll_y;
            let top_y = if is_editing {
                let max_edit_y = (viewport_h - est_h - 12.0).max(8.0);
                line_top.clamp(8.0, max_edit_y)
            } else if bubbles_expanded {
                let stacked = line_top.max(min_next_y);
                min_next_y = stacked + est_h + NOTE_CARD_GAP_PX;
                stacked
            } else {
                // Vertically center the compact speech-bubble icon inside its display row.
                line_top + ((line_height - NOTE_ICON_HEIGHT_PX) * 0.5)
            };
            if is_editing || (top_y + est_h >= -40.0 && top_y <= viewport_h + 40.0) {
                positioned.push((top_y, card, is_editing));
            }
        }

        // Partition so the actively-edited note card is emitted LAST and always paints on top
        // of other floating note badges and bubbles.
        let mut normal_els: Vec<AnyElement> = Vec::with_capacity(positioned.len());
        let mut editing_els: Vec<AnyElement> = Vec::with_capacity(1);
        for (ix, (top_y, card, is_editing)) in positioned.into_iter().enumerate() {
            if is_editing {
                editing_els.push(self.render_editor_note_card(
                    ix,
                    top_y,
                    card,
                    true,
                    is_ai_locked,
                    cx,
                ));
            } else if bubbles_expanded {
                normal_els.push(self.render_editor_note_card(
                    ix,
                    top_y,
                    card,
                    false,
                    is_ai_locked,
                    cx,
                ));
            } else {
                normal_els.push(self.render_editor_note_icon_badge(
                    ix,
                    top_y,
                    card,
                    is_ai_locked,
                    cx,
                ));
            }
        }
        normal_els.extend(editing_els);
        normal_els
    }

    fn render_editor_note_icon_badge(
        &self,
        ix: usize,
        top_y: f32,
        card: FileNoteCard,
        is_ai_locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target_click = card.target.clone();
        let body_click = card.body.clone();
        let studio_ctx = cx.entity().clone();
        let target_ctx = card.target.clone();
        let body_ctx = card.body.clone();
        let tip = format!("{}: {}", card.label, card.body);

        let badge = h_flex()
            .id(("editor-note-badge", ix))
            .test_support()
            .accessibility_id(format!("editor.notes-overlay.badge.{ix}"))
            .aria_label(tip.clone())
            .tooltip(text_tooltip(tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .absolute()
            .top(px(top_y))
            .right(px(NOTE_OVERLAY_RIGHT_PX))
            .h(px(NOTE_ICON_HEIGHT_PX))
            .px_1p5()
            .items_center()
            .justify_center()
            .rounded(px(999.0))
            .border_1()
            .border_color(cx.theme().info.opacity(0.45))
            .bg(cx.theme().popover)
            .shadow_xs()
            .cursor_pointer()
            .hover(|s| {
                s.border_color(cx.theme().info)
                    .bg(cx.theme().info.opacity(0.14))
            })
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if !is_ai_locked {
                    this.start_editing_file_note_target(
                        target_click.clone(),
                        body_click.clone(),
                        window,
                        cx,
                    );
                }
            }))
            .child(
                Icon::new(IconName::MessageSquareText)
                    .size_3p5()
                    .text_color(cx.theme().info),
            );

        if is_ai_locked {
            badge.into_any_element()
        } else {
            badge
                .context_menu(move |menu, _window, _cx| {
                    build_editor_note_card_context_menu(
                        menu,
                        studio_ctx.clone(),
                        target_ctx.clone(),
                        body_ctx.clone(),
                    )
                })
                .into_any_element()
        }
    }

    fn render_editor_note_card(
        &self,
        ix: usize,
        top_y: f32,
        card: FileNoteCard,
        is_editing: bool,
        is_ai_locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if is_editing && let Some(ref input) = self.file_note_input {
            let has_existing = self
                .file_notes_cards
                .iter()
                .any(|c| c.target.slot_key() == card.target.slot_key());
            let editor_for_wheel = self.source_editor.clone();
            return v_flex()
                .id(("editor-note-card-edit", ix))
                .test_support()
                .accessibility_id(format!("editor.notes-rail.edit.{ix}"))
                .absolute()
                .top(px(top_y))
                .right(px(NOTE_OVERLAY_RIGHT_PX))
                .w(px(NOTE_BUBBLE_WIDTH_PX))
                .occlude()
                .p_2()
                .gap_1p5()
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(cx.theme().info)
                .bg(cx.theme().popover)
                .shadow_md()
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .capture_key_down(cx.listener(Self::handle_file_note_edit_key_down))
                .on_scroll(move |ev: &ScrollEvent, _window, cx| {
                    forward_note_scroll_to_editor(&editor_for_wheel, ev, cx);
                })
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().info)
                                .truncate()
                                .child(SharedString::from(card.label)),
                        ),
                )
                .child(
                    Textarea::new(input)
                        .accessibility_id("editor.notes-rail.input")
                        .aria_label(t(keys::EDITOR_NOTE_PLACEHOLDER))
                        .h(px(64.0))
                        .w_full(),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(div().when(has_existing, |d| {
                            d.child(
                                Button::new(("editor-note-delete", ix))
                                    .accessibility_id("editor.notes-rail.delete")
                                    .accessibility_label(t(keys::EDITOR_NOTE_DELETE_BTN))
                                    .xsmall()
                                    .ghost()
                                    .danger()
                                    .label(t(keys::EDITOR_NOTE_DELETE_BTN))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_editing_file_note(true, window, cx);
                                        this.source_editor
                                            .update(cx, |ed, cx| ed.focus(window, cx));
                                    })),
                            )
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new(("editor-note-cancel", ix))
                                        .accessibility_id("editor.notes-rail.cancel")
                                        .accessibility_label(t(keys::EDITOR_NOTE_CANCEL_BTN))
                                        .xsmall()
                                        .ghost()
                                        .label(t(keys::EDITOR_NOTE_CANCEL_BTN))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_editing_file_note(cx);
                                            this.source_editor
                                                .update(cx, |ed, cx| ed.focus(window, cx));
                                        })),
                                )
                                .child(
                                    Button::new(("editor-note-save", ix))
                                        .accessibility_id("editor.notes-rail.save")
                                        .accessibility_label(t(keys::EDITOR_NOTE_SAVE_BTN))
                                        .xsmall()
                                        .primary()
                                        .label(t(keys::EDITOR_NOTE_SAVE_BTN))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.save_editing_file_note(false, window, cx);
                                            this.source_editor
                                                .update(cx, |ed, cx| ed.focus(window, cx));
                                        })),
                                ),
                        ),
                )
                .into_any_element();
        }

        let target_click = card.target.clone();
        let body_click = card.body.clone();
        let target_delete = card.target.clone();
        let studio_ctx = cx.entity().clone();
        let target_ctx = card.target.clone();
        let body_ctx = card.body.clone();
        let editor_for_wheel = self.source_editor.clone();
        let card_el = v_flex()
            .id(("editor-note-card", ix))
            .test_support()
            .accessibility_id(format!("editor.notes-rail.card.{ix}"))
            .aria_label(card.label.clone())
            .absolute()
            .top(px(top_y))
            .right(px(NOTE_OVERLAY_RIGHT_PX))
            .w(px(NOTE_BUBBLE_WIDTH_PX))
            .occlude()
            .p_2()
            .gap_1()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().info.opacity(0.45))
            .bg(cx.theme().popover)
            .shadow_md()
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_scroll(move |ev: &ScrollEvent, _window, cx| {
                forward_note_scroll_to_editor(&editor_for_wheel, ev, cx);
            })
            .when(!is_ai_locked, |d| {
                d.cursor_pointer()
                    .hover(|s| s.border_color(cx.theme().info))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_editing_file_note_target(
                            target_click.clone(),
                            body_click.clone(),
                            window,
                            cx,
                        );
                    }))
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().info)
                            .truncate()
                            .child(SharedString::from(card.label)),
                    )
                    .when(!is_ai_locked, |row| {
                        row.child(
                            h_flex()
                                .items_center()
                                .gap_0p5()
                                .child(
                                    Icon::new(IconName::Pencil)
                                        .size_3()
                                        .text_color(cx.theme().muted_foreground),
                                )
                                .child(with_tooltip(
                                    ("editor-note-card-del-tip", ix),
                                    t(keys::TOOLTIP_EDITOR_NOTE_DELETE),
                                    Button::new(("editor-note-card-del-btn", ix))
                                        .accessibility_id(format!(
                                            "editor.notes-rail.card.{ix}.delete"
                                        ))
                                        .accessibility_label(t(keys::TOOLTIP_EDITOR_NOTE_DELETE))
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::Trash)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.delete_file_note_target(
                                                target_delete.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(SharedString::from(card.body)),
            );

        if is_ai_locked {
            card_el.into_any_element()
        } else {
            card_el
                .context_menu(move |menu, _window, _cx| {
                    build_editor_note_card_context_menu(
                        menu,
                        studio_ctx.clone(),
                        target_ctx.clone(),
                        body_ctx.clone(),
                    )
                })
                .into_any_element()
        }
    }
}

fn forward_note_scroll_to_editor(editor: &Entity<EditorState>, ev: &ScrollEvent, cx: &mut App) {
    let delta_y = match ev.delta {
        gpui_kit::ScrollDelta::Pixels(p) => f32::from(p.y) as f64,
        gpui_kit::ScrollDelta::Lines(l) => (l.y as f64) * 24.0,
    };
    if delta_y.abs() > 0.01 {
        editor.update(cx, |ed, cx| {
            ed.scroll_by_y_f64(delta_y, cx);
        });
    }
    cx.stop_propagation();
}

fn build_editor_note_card_context_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    studio: Entity<PolyglotStudio>,
    target: FileNoteTarget,
    body: String,
) -> gpui_kit::component::menu::PopupMenu {
    let studio_edit = studio.clone();
    let target_edit = target.clone();
    menu.item(
        gpui_kit::component::menu::PopupMenuItem::new(t(keys::EDITOR_CTX_EDIT_NOTE))
            .icon(IconName::Pencil)
            .on_click(move |_, window, cx| {
                studio_edit.update(cx, |s, cx| {
                    s.start_editing_file_note_target(target_edit.clone(), body.clone(), window, cx);
                });
            }),
    )
    .separator()
    .item(
        gpui_kit::component::menu::PopupMenuItem::new(t(keys::EDITOR_CTX_DELETE_NOTE))
            .icon(IconName::Trash)
            .danger()
            .on_click(move |_, window, cx| {
                studio.update(cx, |s, cx| {
                    s.delete_file_note_target(target.clone(), window, cx);
                });
            }),
    )
}
