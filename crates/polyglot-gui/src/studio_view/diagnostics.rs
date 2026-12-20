use super::*;

pub(super) fn format_diagnostic_location(
    file: &Path,
    project_root: Option<&Path>,
    line: Option<usize>,
    column: Option<usize>,
) -> SharedString {
    let rel = project_root
        .and_then(|root| file.strip_prefix(root).ok())
        .unwrap_or(file);
    let mut loc = rel.display().to_string();
    if let Some(line) = line {
        loc.push_str(&format!(":{line}"));
        if let Some(col) = column {
            loc.push_str(&format!(":{col}"));
        }
    }
    SharedString::from(loc)
}

impl PolyglotStudio {
    /// Returns the diagnostics for the currently active project.
    pub fn active_diagnostics(&self) -> Vec<polyglot_lib::CompilerDiagnostic> {
        self.model.active_diagnostics()
    }

    /// Toggles expansion of a grouped diagnostic row in the Diagnostics panel.
    pub fn toggle_diagnostic_group(&mut self, key: DiagnosticGroupKey, cx: &mut Context<Self>) {
        if !self.expanded_diagnostic_groups.remove(&key) {
            self.expanded_diagnostic_groups.insert(key);
        }
        cx.notify();
    }

    /// Returns whether the given diagnostic group is currently expanded.
    pub fn is_diagnostic_group_expanded(&self, key: &DiagnosticGroupKey) -> bool {
        self.expanded_diagnostic_groups.contains(key)
    }

    /// Jumps to a diagnostic's primary span, falling back to its first related definition span.
    pub fn jump_to_diagnostic(
        &mut self,
        diag: &polyglot_lib::CompilerDiagnostic,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(span) = diag.primary_span().or_else(|| {
            diag.related
                .iter()
                .find(|r| r.span.file.is_some())
                .map(|r| r.span.clone())
        }) {
            self.jump_to_span(&span, window, cx);
        }
    }

    /// Jumps the source editor to the given [`SpanInfo`], loading the file and focusing the editor.
    pub fn jump_to_span(&mut self, span: &SpanInfo, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .model
            .active_project()
            .and_then(|proj| crate::project_summary::resolve_span_path(&proj.root_dir, span))
            .or_else(|| span.file.clone())
        else {
            return;
        };
        if !path.is_file() {
            warn!(path = %path.display(), "jump_to_span target file does not exist");
            return;
        }
        self.ensure_editor_visible(cx);
        let already_open = !self.model.is_viewing_output()
            && self.model.active_workspace_summary_ix.is_none()
            && self
                .model
                .active_file()
                .is_some_and(|active| active == path.as_path());
        if !already_open {
            self.load_file_into_editor(&path, window, cx);
        }
        if span.line.is_some()
            && path.file_name().is_some_and(|n| n == "polyglot.toml")
            && self.effective_config_editor_mode() == ConfigEditorMode::Gui
        {
            self.set_config_editor_mode(ConfigEditorMode::Toml, window, cx);
        }
        if let Some(line) = span.line {
            let row = line.saturating_sub(1) as u32;
            let col = span.column.unwrap_or(1).saturating_sub(1) as u32;
            self.source_editor.update(cx, |editor, cx| {
                editor.set_cursor_position(EditorPosition::new(row, col), window, cx);
                editor.focus(window, cx);
            });
        } else {
            self.source_editor.update(cx, |editor, cx| {
                editor.focus(window, cx);
            });
        }
        self.sync_tree_selection_to_active_doc(cx);
        self.persist_session(cx);
    }

    pub(super) fn render_diagnostics_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let diagnostics = self.model.active_diagnostics();
        let last_err = self.model.last_compile_error().map(str::to_owned);
        let project_root = self.model.active_project().map(|p| p.root_dir.clone());
        let (err_count, warn_count) = grouped_diagnostic_counts(&diagnostics);

        v_flex()
            .size_full()
            .min_w_0()
            .bg(cx.theme().sidebar)
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::DIAGNOSTICS_HEADING)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(Tag::danger().small().outline().child(tf(
                                keys::DIAGNOSTICS_ERROR_COUNT,
                                &[("count", err_count.into())],
                            )))
                            .child(Tag::warning().small().outline().child(tf(
                                keys::DIAGNOSTICS_WARNING_COUNT,
                                &[("count", warn_count.into())],
                            )))
                            .child(self.panel_close_button(
                                "close-diagnostics-btn",
                                "diagnostics.close",
                                t(keys::TOOLTIP_DIAGNOSTICS_CLOSE),
                                |this, cx| this.set_diagnostics_visible(false, cx),
                                cx,
                            )),
                    ),
            )
            .child(self.render_diagnostics_list_body(diagnostics, last_err, project_root, cx))
    }

    pub(super) fn render_diagnostics_list_body(
        &self,
        diagnostics: Vec<polyglot_lib::CompilerDiagnostic>,
        last_err: Option<String>,
        project_root: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = build_diagnostic_rows(
            &diagnostics,
            last_err.as_deref(),
            &self.expanded_diagnostic_groups,
        );
        let total_items = rows.len();
        if self.diagnostics_list_state.item_count() != total_items {
            self.diagnostics_list_state.reset(total_items);
        }

        if total_items == 0 {
            return div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(
                    div()
                        .id("diagnostics-scroll")
                        .size_full()
                        .p_4()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::DIAGNOSTICS_EMPTY)),
                )
                .into_any_element();
        }

        let rows = Arc::new(rows);
        let view = cx.entity().clone();
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .id("diagnostics-scroll")
                    .accessibility_id("diagnostics.list")
                    .relative()
                    .size_full()
                    .child(
                        list(
                            self.diagnostics_list_state.clone(),
                            move |ix, _window, cx| {
                                let rows = Arc::clone(&rows);
                                let project_root = project_root.clone();
                                view.update(cx, |this, cx| {
                                    this.render_virtual_diagnostic_row(
                                        ix,
                                        total_items,
                                        &rows,
                                        project_root.as_deref(),
                                        cx,
                                    )
                                })
                            },
                        )
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.diagnostics_list_state),
            )
            .into_any_element()
    }

    pub(super) fn render_virtual_diagnostic_row(
        &self,
        ix: usize,
        total_items: usize,
        rows: &[DiagnosticListRow],
        project_root: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_first = ix == 0;
        let is_last = ix + 1 == total_items;
        let connects_below = matches!(
            rows.get(ix),
            Some(
                DiagnosticListRow::GroupHeader { expanded: true, .. }
                    | DiagnosticListRow::GroupChild {
                        is_last_child: false,
                        ..
                    }
            )
        );
        let inner = match rows.get(ix) {
            Some(DiagnosticListRow::CompileError(msg)) => h_flex()
                .items_start()
                .gap_2()
                .p_2()
                .rounded(cx.theme().radius)
                .bg(cx.theme().danger.opacity(0.12))
                .child(
                    Icon::new(IconName::CircleX)
                        .size_3p5()
                        .flex_none()
                        .mt_0p5()
                        .text_color(cx.theme().danger),
                )
                .child(div().flex_1().min_w_0().text_xs().child(msg.clone()))
                .into_any_element(),
            Some(DiagnosticListRow::Single { diag_ix, diag }) => {
                self.render_diagnostic_row(*diag_ix, diag, project_root, None, cx)
            }
            Some(DiagnosticListRow::GroupHeader {
                group_key,
                representative,
                locales,
                count,
                expanded,
            }) => self.render_diagnostic_group_header(
                ix,
                group_key,
                representative,
                locales,
                *count,
                *expanded,
                cx,
            ),
            Some(DiagnosticListRow::GroupChild {
                is_last_child,
                diag,
                ..
            }) => self.render_diagnostic_row(ix, diag, project_root, Some(*is_last_child), cx),
            None => div().into_any_element(),
        };
        div()
            .w_full()
            .px_2()
            .when(is_first, |el| el.pt_2())
            .pb(if connects_below {
                px(0.)
            } else if is_last {
                px(8.)
            } else {
                px(6.)
            })
            .child(inner)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_diagnostic_group_header(
        &self,
        ix: usize,
        group_key: &DiagnosticGroupKey,
        representative: &polyglot_lib::CompilerDiagnostic,
        locales: &[String],
        count: usize,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_err = group_key.severity == Severity::Error;
        let icon = if is_err {
            IconName::CircleX
        } else {
            IconName::TriangleAlert
        };
        let icon_color = if is_err {
            cx.theme().danger
        } else {
            cx.theme().warning
        };
        let chevron = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let code_label = SharedString::from(group_key.code.as_str());
        let target_label = group_key
            .target_id
            .as_deref()
            .map(|id| SharedString::from(format!("target:{id}")));
        let msg_id_label = group_key
            .message_id
            .as_deref()
            .map(|id| SharedString::from(id.to_string()));
        let locales_preview = format_locales_preview(locales, 3);
        let locales_badge = if locales.is_empty() {
            None
        } else if locales.len() <= 3 {
            Some(SharedString::from(locales_preview.clone()))
        } else {
            Some(SharedString::from(tf(
                keys::DIAGNOSTICS_GROUP_LOCALES_COUNT,
                &[("count", locales.len().into())],
            )))
        };
        let summary_text: SharedString = match group_key.code {
            polyglot_lib::WarningCode::MissingLocaleMessage => SharedString::from(tf(
                keys::DIAGNOSTICS_MISSING_IN_LOCALES,
                &[
                    (
                        "key",
                        group_key.message_id.as_deref().unwrap_or_default().into(),
                    ),
                    ("count", locales.len().max(count).into()),
                    ("locales", locales_preview.as_str().into()),
                ],
            )),
            polyglot_lib::WarningCode::UnsupportedComment => SharedString::from(tf(
                keys::DIAGNOSTICS_OMITTED_COMMENTS_GROUP,
                &[
                    ("count", locales.len().max(count).into()),
                    ("locales", locales_preview.as_str().into()),
                ],
            )),
            _ => SharedString::from(representative.message.clone()),
        };
        let tip = if expanded {
            t(keys::TOOLTIP_DIAGNOSTICS_GROUP_COLLAPSE)
        } else {
            tf(
                keys::TOOLTIP_DIAGNOSTICS_GROUP_EXPAND,
                &[("count", count.into())],
            )
        };
        let toggle_key = group_key.clone();

        v_flex()
            .id(("diag-group", ix))
            .accessibility_id(format!("diagnostics.group.{ix}"))
            .aria_label(summary_text.clone())
            .tooltip(text_tooltip(tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .gap_1()
            .px_2p5()
            .py_1p5()
            .when(!expanded, |el| el.rounded(cx.theme().radius))
            .when(expanded, |el| el.rounded_t(cx.theme().radius))
            .border_1()
            .border_color(cx.theme().border.opacity(0.6))
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().accent))
            .on_click(cx.listener(move |studio, _, _, cx| {
                studio.toggle_diagnostic_group(toggle_key.clone(), cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(chevron)
                                    .size_3()
                                    .flex_none()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                Icon::new(icon)
                                    .size_3p5()
                                    .flex_none()
                                    .text_color(icon_color),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.))
                                    .bg(icon_color.opacity(0.14))
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(icon_color)
                                    .child(code_label),
                            )
                            .when_some(target_label, |row, target| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.))
                                        .bg(cx.theme().secondary)
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(target),
                                )
                            })
                            .when_some(locales_badge, |row, loc| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.))
                                        .bg(cx.theme().secondary)
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(loc),
                                )
                            })
                            .when_some(msg_id_label, |row, msg_id| {
                                row.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .child(msg_id),
                                )
                            }),
                    )
                    .child(Tag::secondary().small().child(count.to_string())),
            )
            .child(
                div()
                    .pl_5()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(summary_text),
            )
            .into_any_element()
    }

    pub(super) fn render_diagnostic_row(
        &self,
        ix: usize,
        diag: &polyglot_lib::CompilerDiagnostic,
        project_root: Option<&Path>,
        group_child_last: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_err = diag.severity == Severity::Error;
        let icon = if is_err {
            IconName::CircleX
        } else {
            IconName::TriangleAlert
        };
        let icon_color = if is_err {
            cx.theme().danger
        } else {
            cx.theme().warning
        };
        let code_label = SharedString::from(diag.code.as_str());
        let target_label = diag
            .target_id
            .as_deref()
            .map(|id| SharedString::from(format!("target:{id}")));
        let locale_label = diag
            .locale
            .as_deref()
            .map(|l| SharedString::from(l.to_string()));
        let msg_id_label = diag
            .message_id
            .as_deref()
            .map(|id| SharedString::from(id.to_string()));
        let message_text = SharedString::from(diag.message.clone());
        let location_text = diag
            .file
            .as_ref()
            .map(|file| format_diagnostic_location(file, project_root, diag.line, diag.column));
        let diag_span = diag.primary_span().or_else(|| {
            diag.related
                .iter()
                .find(|r| r.span.file.is_some())
                .map(|r| r.span.clone())
        });
        let tip_location = location_text.clone().or_else(|| {
            diag_span.as_ref().and_then(|s| {
                s.file
                    .as_ref()
                    .map(|f| format_diagnostic_location(f, project_root, s.line, s.column))
            })
        });
        let diag_tip = if let Some(ref loc) = tip_location {
            tf(
                keys::TOOLTIP_DIAGNOSTICS_ROW,
                &[("location", loc.as_ref().into())],
            )
        } else {
            tf(
                keys::TOOLTIP_DIAGNOSTICS_ROW_NO_LOCATION,
                &[("code", diag.code.as_str().into())],
            )
        };
        let help_text = diag.help.as_ref().map(|h| SharedString::from(h.clone()));
        let related_elements = self.render_diagnostic_related_links(ix, diag, project_root, cx);

        let card_border = cx.theme().border.opacity(0.6);
        let radius = cx.theme().radius;

        v_flex()
            .id(("diag-row", ix))
            .accessibility_id(if group_child_last.is_some() {
                format!("diagnostics.group.child.{ix}")
            } else {
                format!("diagnostics.row.{ix}")
            })
            .aria_label(diag_tip.clone())
            .tooltip(text_tooltip(diag_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .gap_1()
            .py_1p5()
            .map(|row| match group_child_last {
                Some(is_last_child) => row
                    .pl_6()
                    .pr_2p5()
                    .bg(cx.theme().secondary.opacity(0.22))
                    .border_l_1()
                    .border_r_1()
                    .border_b_1()
                    .border_color(card_border)
                    .when(is_last_child, |r| r.rounded_b(radius)),
                None => row
                    .px_2p5()
                    .rounded(radius)
                    .border_1()
                    .border_color(card_border),
            })
            .hover(|s| s.bg(cx.theme().accent))
            .when_some(diag_span, |row, span| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |studio, _, window, cx| {
                        studio.jump_to_span(&span, window, cx);
                    }))
            })
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(icon)
                            .size_3p5()
                            .flex_none()
                            .text_color(icon_color),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.))
                            .bg(icon_color.opacity(0.14))
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .font_semibold()
                            .text_color(icon_color)
                            .child(code_label),
                    )
                    .when_some(target_label, |row, target| {
                        row.child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.))
                                .bg(cx.theme().secondary)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(target),
                        )
                    })
                    .when_some(locale_label, |row, loc| {
                        row.child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.))
                                .bg(cx.theme().secondary)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(loc),
                        )
                    })
                    .when_some(msg_id_label, |row, msg_id| {
                        row.child(
                            div()
                                .flex_none()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(msg_id),
                        )
                    }),
            )
            .child(
                div()
                    .pl_5()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(message_text),
            )
            .when_some(location_text, |col, loc| {
                col.child(
                    div()
                        .pl_5()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .whitespace_nowrap()
                        .text_color(cx.theme().muted_foreground)
                        .child(loc),
                )
            })
            .children(related_elements)
            .when_some(help_text, |col, help| {
                col.child(
                    div()
                        .pl_5()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("help: {help}")),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_diagnostic_related_links(
        &self,
        row_ix: usize,
        diag: &polyglot_lib::CompilerDiagnostic,
        project_root: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut links = Vec::new();
        for (rel_ix, rel) in diag.related.iter().enumerate() {
            let Some(file) = rel.span.file.as_ref() else {
                continue;
            };
            let loc =
                format_diagnostic_location(file, project_root, rel.span.line, rel.span.column);
            let tip = tf(
                keys::TOOLTIP_DIAGNOSTICS_RELATED,
                &[("location", loc.as_ref().into())],
            );
            let rel_span = rel.span.clone();
            let label = SharedString::from(format!("↳ {} · {}", rel.label, loc));
            links.push(
                div()
                    .id(("diag-rel", row_ix * 1024 + rel_ix))
                    .accessibility_id(format!("diagnostics.row.{row_ix}.related.{rel_ix}"))
                    .aria_label(tip.clone())
                    .tooltip(text_tooltip(tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .pl_5()
                    .py_0p5()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.theme().primary)
                    .hover(|s| s.underline())
                    .on_click(cx.listener(move |studio, _, window, cx| {
                        cx.stop_propagation();
                        studio.jump_to_span(&rel_span, window, cx);
                    }))
                    .child(label)
                    .into_any_element(),
            );
        }
        links
    }
}
