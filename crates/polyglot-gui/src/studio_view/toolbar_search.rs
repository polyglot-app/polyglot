use super::*;

pub(super) fn run_toolbar_fts_search(
    query: &str,
    targets: &[(usize, String, PathBuf)],
) -> Vec<FlatSearchRow> {
    let Ok(store) = TranslationStore::open_default() else {
        return Vec::new();
    };
    let mut all_hits = Vec::new();
    let mut seen_glossary_refs: HashSet<String> = HashSet::new();
    for (project_ix, project_name, root_dir) in targets {
        let Ok(Some(proj)) = store.get_project_by_root(root_dir) else {
            continue;
        };
        if let Ok(hits) = store.search_project(proj.id, query, None, None, 40) {
            for hit in hits {
                if hit.doc_type == SearchDocType::GlossaryTerm
                    && !seen_glossary_refs.insert(hit.source_ref.clone())
                {
                    continue;
                }
                all_hits.push(ScopedSearchHit {
                    project_ix: *project_ix,
                    project_name: project_name.clone(),
                    hit,
                });
            }
        }
    }
    all_hits.sort_by(|a, b| {
        a.hit
            .rank
            .partial_cmp(&b.hit.rank)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.hit.entry_key.cmp(&b.hit.entry_key))
    });
    all_hits.truncate(60);
    group_search_hits(all_hits)
}

pub(super) fn search_doc_type_color(doc_type: SearchDocType, cx: &App) -> Hsla {
    match doc_type {
        SearchDocType::Message | SearchDocType::Attribute => cx.theme().primary,
        SearchDocType::Term => cx.theme().info,
        SearchDocType::Comment | SearchDocType::ResourceComment => cx.theme().muted_foreground,
        SearchDocType::GlossaryTerm => cx.theme().warning,
        SearchDocType::Document => cx.theme().primary,
        SearchDocType::Note => cx.theme().info,
    }
}

pub(super) fn search_doc_type_badge_label(doc_type: SearchDocType) -> Option<String> {
    match doc_type {
        SearchDocType::Message | SearchDocType::Attribute => None,
        SearchDocType::Term => Some(t(keys::TOOLBAR_SEARCH_TYPE_TERM)),
        SearchDocType::Comment => Some(t(keys::TOOLBAR_SEARCH_TYPE_COMMENT)),
        SearchDocType::ResourceComment => Some(t(keys::TOOLBAR_SEARCH_TYPE_RESOURCE_COMMENT)),
        SearchDocType::GlossaryTerm => Some(t(keys::TOOLBAR_SEARCH_TYPE_GLOSSARY)),
        SearchDocType::Document => Some(t(keys::TOOLBAR_SEARCH_TYPE_DOCUMENT)),
        SearchDocType::Note => Some(t(keys::TOOLBAR_SEARCH_TYPE_NOTE)),
    }
}

impl PolyglotStudio {
    /// Focuses the toolbar search input and reopens results if a non-empty query is present.
    pub fn focus_toolbar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toolbar_search_focused = true;
        if !self.toolbar_search_query.trim().is_empty() {
            self.open_overlay(OverlayId::ToolbarSearch, window, cx);
            self.schedule_toolbar_search(cx);
        }
        self.toolbar_search_input.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Synchronously indexes the open projects in an in-memory FTS5 store, populates the
    /// toolbar search query and opens the floating results dropdown.
    ///
    /// Intended for headless screenshot capture and deterministic UI tests where the user's
    /// default SQLite store should not be touched.
    pub fn open_toolbar_search_with_query(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = query.trim().to_string();
        self.toolbar_search_input.update(cx, |input, cx| {
            input.set_value(&trimmed, window, cx);
        });
        self.toolbar_search_query = trimmed.clone();
        self.toolbar_search_focused = true;
        if trimmed.is_empty() {
            self.close_overlay_without_focus(&OverlayId::ToolbarSearch);
        } else {
            self.open_overlay(OverlayId::ToolbarSearch, window, cx);
        }
        // Cancel any debounced search task scheduled by `InputEvent::Change`.
        self.toolbar_search_task = None;

        let mut all_hits = Vec::new();
        if !trimmed.is_empty()
            && let Ok(mut store) = TranslationStore::open_in_memory()
        {
            for (project_ix, project) in self.model.projects.iter().enumerate() {
                if !project.is_configured || project.is_missing {
                    continue;
                }
                let Ok(report) = store.sync_project_from_disk(&project.root_dir, &project.config)
                else {
                    continue;
                };
                let Ok(hits) = store.search_project(report.project_id, &trimmed, None, None, 40)
                else {
                    continue;
                };
                let project_name = &project.config.project.name;
                all_hits.extend(hits.into_iter().map(|hit| ScopedSearchHit {
                    project_ix,
                    project_name: project_name.clone(),
                    hit,
                }));
            }
        }
        all_hits.sort_by(|a, b| {
            a.hit
                .rank
                .partial_cmp(&b.hit.rank)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.hit.entry_key.cmp(&b.hit.entry_key))
        });
        all_hits.truncate(60);
        let rows = group_search_hits(all_hits);
        self.toolbar_search_selected_ix = first_selectable_index(&rows);
        self.toolbar_search_rows = rows;
        self.toolbar_search_list_state
            .reset(self.toolbar_search_rows.len());
        cx.notify();
    }

    pub(super) fn close_toolbar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toolbar_search_focused = false;
        self.toolbar_search_task = None;
        self.close_overlay(&OverlayId::ToolbarSearch, window, cx);
    }

    pub(super) fn clear_toolbar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toolbar_search_query.clear();
        self.toolbar_search_rows.clear();
        self.toolbar_search_list_state.reset(0);
        self.toolbar_search_selected_ix = None;
        self.close_overlay_without_focus(&OverlayId::ToolbarSearch);
        self.toolbar_search_task = None;
        self.toolbar_search_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    pub(super) fn on_toolbar_search_input_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Focus => {
                self.toolbar_search_focused = true;
                if !self.toolbar_search_query.trim().is_empty() {
                    self.open_overlay(OverlayId::ToolbarSearch, window, cx);
                    self.schedule_toolbar_search(cx);
                }
                cx.notify();
            }
            InputEvent::Blur => {
                self.toolbar_search_focused = false;
                self.close_overlay_without_focus(&OverlayId::ToolbarSearch);
                cx.notify();
            }
            InputEvent::Change => {
                let query = state.read(cx).value().to_string();
                self.toolbar_search_query = query.clone();
                if query.trim().is_empty() {
                    self.close_overlay_without_focus(&OverlayId::ToolbarSearch);
                    self.toolbar_search_rows.clear();
                    self.toolbar_search_list_state.reset(0);
                    self.toolbar_search_selected_ix = None;
                    self.toolbar_search_task = None;
                } else {
                    self.open_overlay(OverlayId::ToolbarSearch, window, cx);
                    self.schedule_toolbar_search(cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                self.activate_selected_toolbar_search_hit(window, cx);
            }
        }
    }

    pub(super) fn on_toolbar_search_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "down" => {
                if self.overlays.is_open(&OverlayId::ToolbarSearch)
                    && !self.toolbar_search_rows.is_empty()
                {
                    self.toolbar_search_selected_ix = step_selectable_index(
                        &self.toolbar_search_rows,
                        self.toolbar_search_selected_ix,
                        1,
                    );
                    if let Some(ix) = self.toolbar_search_selected_ix {
                        self.toolbar_search_list_state.scroll_to_reveal_item(ix);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            "up" => {
                if self.overlays.is_open(&OverlayId::ToolbarSearch)
                    && !self.toolbar_search_rows.is_empty()
                {
                    self.toolbar_search_selected_ix = step_selectable_index(
                        &self.toolbar_search_rows,
                        self.toolbar_search_selected_ix,
                        -1,
                    );
                    if let Some(ix) = self.toolbar_search_selected_ix {
                        self.toolbar_search_list_state.scroll_to_reveal_item(ix);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            "escape" => {
                self.close_toolbar_search(window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub(super) fn schedule_toolbar_search(&mut self, cx: &mut Context<Self>) {
        let query = self.toolbar_search_query.trim().to_string();
        if query.is_empty() {
            return;
        }
        let targets: Vec<(usize, String, PathBuf)> = self
            .model
            .projects
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_configured && !p.is_missing)
            .map(|(ix, p)| (ix, p.config.project.name.clone(), p.root_dir.clone()))
            .collect();

        let ext = crate::extension::active_extension(cx);
        let project_roots: Vec<PathBuf> = targets.iter().map(|(_, _, r)| r.clone()).collect();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(70))
                .await;
            let q = query.clone();
            let mut rows = cx
                .background_executor()
                .spawn(async move {
                    let mut out = run_toolbar_fts_search(&q, &targets);
                    let ext_hits =
                        ext.search_extension_documents(&crate::extension::ExtensionSearchQuery {
                            query: q,
                            project_roots,
                            limit: 20,
                        });
                    for hit in ext_hits {
                        out.push(FlatSearchRow::ExtensionHit { hit });
                    }
                    out
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.toolbar_search_query.trim() != query {
                    return;
                }
                this.toolbar_search_selected_ix = first_selectable_index(&rows);
                this.toolbar_search_rows = std::mem::take(&mut rows);
                this.toolbar_search_list_state
                    .reset(this.toolbar_search_rows.len());
                cx.notify();
            });
        });
        self.toolbar_search_task = Some(task);
    }

    pub(super) fn activate_selected_toolbar_search_hit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self
            .toolbar_search_selected_ix
            .and_then(|ix| self.toolbar_search_rows.get(ix))
            .cloned();
        match selected {
            Some(FlatSearchRow::Hit { item, .. }) => {
                self.jump_to_search_hit(&item, window, cx);
            }
            Some(FlatSearchRow::ExtensionHit { hit }) => {
                self.close_overlay_without_focus(&OverlayId::ToolbarSearch);
                self.toolbar_search_focused = false;
                self.toolbar_search_task = None;
                let host = self.extension_host.clone();
                crate::extension::active_extension(cx).on_search_hit_selected(&hit, &host);
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn jump_to_search_hit(
        &mut self,
        scoped: &ScopedSearchHit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlay_without_focus(&OverlayId::ToolbarSearch);
        self.toolbar_search_focused = false;
        self.toolbar_search_task = None;

        if let Some(glossary_id) = &scoped.hit.glossary_id {
            let term_id = scoped
                .hit
                .source_ref
                .strip_prefix(&format!("glossary:{glossary_id}:"));
            self.model.select_project(scoped.project_ix);
            self.open_glossary_document(scoped.project_ix, glossary_id, cx);
            self.glossary_view.update(cx, |view, cx| {
                view.scroll_to_term(term_id, &scoped.hit.entry_key, window, cx);
            });
            self.sync_window_title_and_menus(window, cx);
            cx.notify();
            return;
        }

        if self.model.active_project_ix != Some(scoped.project_ix)
            || self.model.active_workspace_summary_ix.is_some()
        {
            self.model.select_project(scoped.project_ix);
            self.activate_project_ui(scoped.project_ix, window, cx);
        }

        let span = SpanInfo {
            file: scoped.hit.file_path.clone(),
            line: scoped.hit.line,
            column: Some(1),
            byte_range: None,
        };
        self.jump_to_span(&span, window, cx);
        cx.notify();
    }

    pub(super) fn render_toolbar_search_input(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.toolbar_search_focused
            || self.overlays.is_open(&OverlayId::ToolbarSearch)
            || !self.toolbar_search_query.is_empty();
        let width = if expanded { px(300.) } else { px(165.) };
        let has_query = !self.toolbar_search_query.is_empty();

        let suffix: AnyElement = if has_query {
            with_tooltip(
                "toolbar-search-clear-tip",
                t(keys::TOOLBAR_SEARCH_CLEAR_TOOLTIP),
                Button::new("toolbar-search-clear-btn")
                    .accessibility_id("toolbar.search.clear")
                    .accessibility_label(t(keys::TOOLBAR_SEARCH_CLEAR_TOOLTIP))
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_toolbar_search(window, cx);
                    })),
            )
            .into_any_element()
        } else {
            kbd_for_shortcut(FOCUS_SEARCH_SHORTCUT).into_any_element()
        };

        div()
            .id("toolbar-search-box")
            .aria_label(t(keys::TOOLBAR_SEARCH_ARIA_LABEL))
            .w(width)
            .pl_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_up(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_key_down(cx.listener(Self::on_toolbar_search_key_down))
            .child(with_tooltip(
                "toolbar-search-tip",
                t(keys::TOOLBAR_SEARCH_TOOLTIP),
                Input::new(&self.toolbar_search_input)
                    .accessibility_id("toolbar.search.input")
                    .xsmall()
                    .w_full()
                    .prefix(
                        Icon::new(IconName::Search)
                            .xsmall()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .suffix(suffix),
            ))
    }

    pub(super) fn render_toolbar_search_dropdown(&self, cx: &mut Context<Self>) -> AnyElement {
        let multi_project = self.model.projects.len() > 1;
        let has_projects = self
            .model
            .projects
            .iter()
            .any(|p| p.is_configured && !p.is_missing);

        let list_content: AnyElement = if !has_projects {
            div()
                .px_3()
                .py_4()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::TOOLBAR_SEARCH_NO_PROJECTS))
                .into_any_element()
        } else if self.toolbar_search_rows.is_empty() {
            div()
                .px_3()
                .py_4()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::TOOLBAR_SEARCH_NO_RESULTS))
                .into_any_element()
        } else {
            let list_h = (self.toolbar_search_rows.len() as f32 * 44.0 + 8.0).clamp(48.0, 400.0);
            let view = cx.entity().clone();
            div()
                .id("toolbar-search-results-list")
                .accessibility_id("toolbar.search.results")
                .relative()
                .w_full()
                .h(px(list_h))
                .child(
                    list(
                        self.toolbar_search_list_state.clone(),
                        move |ix, _window, cx| {
                            view.update(cx, |this, cx| {
                                this.render_virtual_toolbar_search_row(ix, multi_project, cx)
                            })
                        },
                    )
                    .size_full(),
                )
                .vertical_scrollbar(&self.toolbar_search_list_state)
                .into_any_element()
        };

        div()
            .id("toolbar-search-overlay")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_toolbar_search(window, cx);
                }),
            )
            .child(
                div()
                    .id("toolbar-search-dropdown")
                    .test_support()
                    .accessibility_id("toolbar.search.dropdown")
                    .aria_label(t(keys::TOOLBAR_SEARCH_ARIA_LABEL))
                    .absolute()
                    .top(px(38.))
                    .right_3()
                    .w(px(460.))
                    .occlude()
                    .bg(cx.theme().popover)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(px(8.))
                    .shadow_lg()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_mouse_down(MouseButton::Right, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_scroll(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(list_content),
            )
            .into_any_element()
    }

    pub(super) fn render_virtual_toolbar_search_row(
        &self,
        ix: usize,
        multi_project: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.toolbar_search_rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let is_first = ix == 0;
        let is_last = ix + 1 == self.toolbar_search_rows.len();
        div()
            .w_full()
            .when(is_first, |el| el.pt_1())
            .when(is_last, |el| el.pb_1())
            .child(self.render_toolbar_search_row(ix, &row, multi_project, cx))
            .into_any_element()
    }

    pub(super) fn render_toolbar_search_row(
        &self,
        ix: usize,
        row: &FlatSearchRow,
        multi_project: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            FlatSearchRow::GroupHeader {
                project_name,
                entry_key,
                ..
            } => h_flex()
                .w_full()
                .items_center()
                .gap_1p5()
                .px_3()
                .pt_2()
                .pb_0p5()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(entry_key.clone()),
                )
                .when(multi_project, |el| {
                    el.child(Tag::secondary().xsmall().child(project_name.clone()))
                })
                .into_any_element(),
            FlatSearchRow::ExtensionHit { hit } => {
                let is_selected = self.toolbar_search_selected_ix == Some(ix);
                let hit_clone = hit.clone();
                let snippet = format_search_snippet(&hit.snippet, 80);
                let aria = format!("{} {} {}", hit.badge_label, hit.title, snippet);
                h_flex()
                    .id(("toolbar-search-ext-hit", ix))
                    .accessibility_id(format!("toolbar.search.result.{ix}"))
                    .aria_label(aria)
                    .w_full()
                    .items_center()
                    .gap_2()
                    .py_1p5()
                    .px_3()
                    .cursor_pointer()
                    .when(is_selected, |el| el.bg(cx.theme().list_active))
                    .hover(|s| s.bg(cx.theme().list_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_overlay_without_focus(&OverlayId::ToolbarSearch);
                            this.toolbar_search_focused = false;
                            this.toolbar_search_task = None;
                            let host = this.extension_host.clone();
                            crate::extension::active_extension(cx)
                                .on_search_hit_selected(&hit_clone, &host);
                            cx.notify();
                        }),
                    )
                    .child(Icon::new(hit.icon).xsmall().text_color(cx.theme().primary))
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .flex_shrink_0()
                            .child(hit.title.clone()),
                    )
                    .when_some(hit.locale.clone(), |el, loc| {
                        el.child(Tag::secondary().xsmall().child(loc))
                    })
                    .child(Tag::secondary().xsmall().child(hit.badge_label.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .flex_1()
                            .child(snippet),
                    )
                    .into_any_element()
            }
            FlatSearchRow::Hit { item, indented } => {
                let is_selected = self.toolbar_search_selected_ix == Some(ix);
                let hit_clone = item.clone();
                let icon_name = icon_for_doc_type(item.hit.doc_type);
                let icon_color = search_doc_type_color(item.hit.doc_type, cx);
                let type_badge = search_doc_type_badge_label(item.hit.doc_type);
                let snippet = format_search_snippet(&item.hit.content, 80);
                let aria = format!("{} ({}) {}", item.hit.entry_key, item.hit.locale, snippet);

                h_flex()
                    .id(("toolbar-search-hit", ix))
                    .accessibility_id(format!("toolbar.search.result.{ix}"))
                    .aria_label(aria)
                    .w_full()
                    .items_center()
                    .gap_2()
                    .py_1p5()
                    .pr_3()
                    .when(*indented, |el| el.pl_6())
                    .when(!*indented, |el| el.pl_3())
                    .cursor_pointer()
                    .when(is_selected, |el| el.bg(cx.theme().list_active))
                    .hover(|s| s.bg(cx.theme().list_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.jump_to_search_hit(&hit_clone, window, cx);
                        }),
                    )
                    .child(Icon::new(icon_name).xsmall().text_color(icon_color))
                    .when(!*indented && !item.hit.entry_key.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(cx.theme().foreground)
                                .flex_shrink_0()
                                .child(item.hit.entry_key.clone()),
                        )
                    })
                    .when(!item.hit.locale.is_empty(), |el| {
                        el.child(Tag::secondary().xsmall().child(item.hit.locale.clone()))
                    })
                    .when_some(type_badge, |el, badge| {
                        el.child(Tag::primary().xsmall().outline().child(badge))
                    })
                    .when(!*indented && multi_project, |el| {
                        el.child(Tag::secondary().xsmall().child(item.project_name.clone()))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(snippet),
                    )
                    .into_any_element()
            }
        }
    }
}
