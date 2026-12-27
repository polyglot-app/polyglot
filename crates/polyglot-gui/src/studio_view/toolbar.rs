use super::*;

pub(super) fn project_tab_label(proj: &crate::workspace_model::LoadedProject) -> String {
    proj.config.project.name.clone()
}

impl PolyglotStudio {
    pub(super) fn select_adjacent_project_tab(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.model.projects.len();
        if len > 1
            && let Some(cur) = self.model.active_project_ix
        {
            let next = (cur as isize + delta).rem_euclid(len as isize) as usize;
            self.switch_project_tab(next, window, cx);
        }
    }

    pub(super) fn render_toolbar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (status_icon, status_tag) = self.build_status_badge(cx);
        let ext_toolbar_status =
            crate::extension::active_extension(cx).render_toolbar_status(window, cx);
        let compile_status = self.model.status();
        let has_diagnostics = matches!(
            compile_status,
            CompileStatus::Warnings(_) | CompileStatus::Errors(_)
        );
        let status_label = compile_status.label();
        let status_tip = tf(
            keys::TOOLTIP_TOOLBAR_BUILD_STATUS,
            &[("status", status_label.as_str().into())],
        );
        let is_ai_running = self.is_any_ai_control_active();
        let is_sandbox = self.active_tab_is_in_sandbox();

        TitleBar::new().w_full().overflow_hidden().child(
            h_flex()
                .flex_1()
                .w_full()
                .min_w_0()
                .h_full()
                .self_stretch()
                .items_stretch()
                .justify_between()
                .overflow_hidden()
                .pr_3()
                .child(self.render_project_tabs(cx))
                .child(
                    h_flex()
                        .flex_none()
                        .h_full()
                        .items_center()
                        .gap_1p5()
                        .pl_2()
                        .when(is_sandbox, |row| {
                            row.child(
                                h_flex()
                                    .id("toolbar-sandbox-badge")
                                    .test_support()
                                    .accessibility_id("toolbar.sandbox-badge")
                                    .aria_label(t(keys::TOOLTIP_TOOLBAR_SANDBOX))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_TOOLBAR_SANDBOX)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .items_center()
                                    .child(
                                        Tag::warning().small().outline().child(
                                            h_flex()
                                                .items_center()
                                                .gap_1()
                                                .child(Icon::new(IconName::FlaskConical).size_3())
                                                .child(t(keys::STATUS_SANDBOX)),
                                        ),
                                    ),
                            )
                        })
                        .when(self.db_sync_progress.active, |row| {
                            let completed = self.db_sync_progress.completed;
                            let total = self.db_sync_progress.total.max(1);
                            let project = self
                                .db_sync_progress
                                .current_project
                                .as_deref()
                                .unwrap_or("");
                            let (label, tip) = if total > 1 {
                                (
                                    tf(
                                        keys::STATUS_DB_SYNCING_PROGRESS,
                                        &[
                                            ("completed", completed.min(total).into()),
                                            ("total", total.into()),
                                        ],
                                    ),
                                    tf(
                                        keys::TOOLTIP_TOOLBAR_DB_SYNC_PROGRESS,
                                        &[
                                            ("project", project.into()),
                                            ("completed", completed.min(total).into()),
                                            ("total", total.into()),
                                        ],
                                    ),
                                )
                            } else {
                                (
                                    t(keys::STATUS_DB_SYNCING),
                                    tf(
                                        keys::TOOLTIP_TOOLBAR_DB_SYNC,
                                        &[("project", project.into())],
                                    ),
                                )
                            };
                            row.child(
                                h_flex()
                                    .id("toolbar-db-sync")
                                    .test_support()
                                    .accessibility_id("toolbar.db-sync")
                                    .aria_label(tip.clone())
                                    .tooltip(text_tooltip(tip))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .items_center()
                                    .gap_1()
                                    .child(Spinner::new().xsmall().color(cx.theme().primary))
                                    .child(Tag::secondary().small().outline().child(label)),
                            )
                        })
                        .when(is_ai_running, |row| {
                            row.child(
                                h_flex()
                                    .id("toolbar-ai-editing")
                                    .test_support()
                                    .accessibility_id("toolbar.ai-editing")
                                    .aria_label(t(keys::TOOLTIP_TOOLBAR_AI_EDITING))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_TOOLBAR_AI_EDITING)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .items_center()
                                    .gap_1()
                                    .child(Spinner::new().xsmall().color(cx.theme().primary))
                                    .child(
                                        Tag::primary()
                                            .small()
                                            .outline()
                                            .child(t(keys::STATUS_AI_EDITING)),
                                    ),
                            )
                        })
                        .when_some(ext_toolbar_status, |row, el| {
                            row.child(
                                div()
                                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    })
                                    .on_mouse_up(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .child(el),
                            )
                        })
                        .child(
                            h_flex()
                                .id("toolbar-build-status")
                                .test_support()
                                .accessibility_id("toolbar.build-status")
                                .aria_label(status_tip.clone())
                                .tooltip(text_tooltip(status_tip))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .items_center()
                                .gap_1p5()
                                .when(has_diagnostics, |el| {
                                    el.cursor_pointer()
                                        .hover(|s| s.opacity(0.85))
                                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                            window.prevent_default();
                                            cx.stop_propagation();
                                        })
                                        .on_mouse_up(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.set_diagnostics_visible(true, cx);
                                        }))
                                })
                                .child(status_icon)
                                .child(status_tag),
                        )
                        .child(self.render_toolbar_search_input(cx))
                        .child(
                            div()
                                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                })
                                .on_mouse_up(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(with_tooltip(
                                    "toolbar-notes-panel-tip",
                                    t(keys::TOOLTIP_TOOLBAR_NOTES_PANEL),
                                    Button::new("toolbar-toggle-notes")
                                        .accessibility_id("toolbar.toggle-notes")
                                        .accessibility_label(t(keys::TOOLTIP_TOOLBAR_NOTES_PANEL))
                                        .xsmall()
                                        .icon(IconName::MessageSquareText)
                                        .map(|b| {
                                            if self.show_notes {
                                                b.primary()
                                            } else {
                                                b.ghost()
                                            }
                                        })
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            cx.stop_propagation();
                                            this.set_notes_visible(!this.show_notes, cx);
                                        })),
                                )),
                        )
                        .child(
                            div()
                                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                })
                                .on_mouse_up(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(with_tooltip(
                                    "toolbar-ai-assistant-tip",
                                    t(keys::TOOLTIP_TOOLBAR_AI_ASSISTANT),
                                    Button::new("toolbar-toggle-ai-assistant")
                                        .accessibility_id("toolbar.toggle-ai-assistant")
                                        .accessibility_label(t(keys::TOOLTIP_TOOLBAR_AI_ASSISTANT))
                                        .xsmall()
                                        .icon(IconName::Bot)
                                        .map(|b| {
                                            if self.show_ai_chat {
                                                b.primary()
                                            } else {
                                                b.ghost()
                                            }
                                        })
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            cx.stop_propagation();
                                            this.set_ai_chat_visible(!this.show_ai_chat, cx);
                                        })),
                                )),
                        ),
                ),
        )
    }

    pub(super) fn render_project_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_ix = self.model.active_project_ix;
        let project_count = self.model.projects.len();
        let has_projects = project_count > 0;
        let tab_scroll = self.project_tabs_scroll.clone();
        let scroll_for_prepaint = self.project_tabs_scroll.clone();
        let scroll_for_menu = self.project_tabs_scroll.clone();
        let view_for_prepaint = cx.entity().downgrade();
        let view_for_menu = cx.entity().clone();
        let view_for_tab_menu = cx.entity().clone();
        let show_overflow_btn = has_projects
            && (self.project_tabs_overflow || self.project_tabs_scroll.max_offset().x > px(1.));

        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_stretch()
            .overflow_hidden()
            .when(has_projects, |bar| {
                bar.border_l_1().border_color(cx.theme().border)
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_hidden()
                    .on_prepaint(move |_bounds, window, cx| {
                        let overflows = scroll_for_prepaint.max_offset().x > px(1.);
                        Self::defer_project_tabs_overflow(
                            view_for_prepaint.clone(),
                            overflows,
                            window,
                            cx,
                        );
                    })
                    .child(
                        h_flex()
                            .id("open-projects-tab-bar")
                            .absolute()
                            .inset_0()
                            .items_stretch()
                            .overflow_x_scroll()
                            .lock_scroll_axis()
                            .track_scroll(&tab_scroll)
                            .children(self.model.projects.iter().enumerate().map(|(ix, proj)| {
                                let is_active = active_ix == Some(ix);
                                let is_ai_running = self.is_project_ai_running(&proj.config_path);
                                let is_sandbox = is_in_sandbox(&proj.root_dir);
                                let status_icon = status_icon_for(proj.status, cx);
                                let tab_bg = if is_active {
                                    cx.theme().tab_active
                                } else {
                                    cx.theme().transparent
                                };
                                let tab_fg = if is_active {
                                    cx.theme().tab_active_foreground
                                } else {
                                    cx.theme().tab_foreground
                                };
                                let tab_path = abbreviate_home(&proj.root_dir);
                                let tab_tip = tf(
                                    keys::TOOLTIP_TOOLBAR_PROJECT_TAB,
                                    &[
                                        ("name", proj.config.project.name.as_str().into()),
                                        ("path", tab_path.as_str().into()),
                                    ],
                                );
                                let close_tip = tf(
                                    keys::TOOLTIP_TOOLBAR_CLOSE_PROJECT,
                                    &[("name", proj.config.project.name.as_str().into())],
                                );
                                let tab_menu_view = view_for_tab_menu.clone();
                                let has_other_tabs = project_count > 1;

                                h_flex()
                                    .id(("project-tab", ix))
                                    .test_support()
                                    .accessibility_id(format!("toolbar.project-tab.{ix}"))
                                    .aria_label(tab_tip.clone())
                                    .tooltip(text_tooltip(tab_tip))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .flex_shrink_0()
                                    .h_full()
                                    .items_center()
                                    .gap_1p5()
                                    .px_2p5()
                                    .bg(tab_bg)
                                    .text_color(tab_fg)
                                    .border_r_1()
                                    .border_color(cx.theme().border)
                                    .cursor_pointer()
                                    .when(!is_active, |tab| {
                                        tab.hover(|s| {
                                            s.bg(cx.theme().secondary_hover)
                                                .text_color(cx.theme().tab_active_foreground)
                                        })
                                    })
                                    // Stop propagation on MouseDown so Windows' TitleBar
                                    // HTCAPTION drag loop does not swallow MouseUp before
                                    // `on_click` fires.
                                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    })
                                    .on_mouse_up(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.switch_project_tab(ix, window, cx);
                                    }))
                                    .child(if is_ai_running {
                                        Spinner::new()
                                            .xsmall()
                                            .color(cx.theme().primary)
                                            .into_any_element()
                                    } else {
                                        status_icon.into_any_element()
                                    })
                                    .child(
                                        div()
                                            .text_sm()
                                            .whitespace_nowrap()
                                            .when(is_active, |d| d.font_medium())
                                            .child(project_tab_label(proj)),
                                    )
                                    .when(is_sandbox, |tab| {
                                        tab.child(
                                            Icon::new(IconName::FlaskConical)
                                                .size_3()
                                                .text_color(cx.theme().warning),
                                        )
                                    })
                                    .when(is_ai_running, |tab| {
                                        tab.child(
                                            Icon::new(IconName::Bot)
                                                .size_3()
                                                .text_color(cx.theme().primary),
                                        )
                                    })
                                    .child(with_tooltip(
                                        ("close-proj-tab-tip", ix),
                                        close_tip.clone(),
                                        Button::new(("close-proj-tab", ix))
                                            .accessibility_id(format!(
                                                "toolbar.project-tab.{ix}.close"
                                            ))
                                            .accessibility_label(close_tip)
                                            .xsmall()
                                            .ghost()
                                            .icon(IconName::X)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.close_project_tab(ix, window, cx);
                                            })),
                                    ))
                                    .context_menu(move |menu, _window, _cx| {
                                        build_project_tab_context_menu(
                                            tab_menu_view.clone(),
                                            ix,
                                            has_other_tabs,
                                            menu,
                                        )
                                    })
                            })),
                    )
                    .child(ScrollableMask::vertical_wheel(&self.project_tabs_scroll)),
            )
            .when(show_overflow_btn, |bar| {
                bar.child(
                    h_flex()
                        .flex_none()
                        .h_full()
                        .items_center()
                        .px_1()
                        .border_l_1()
                        .border_r_1()
                        .border_color(cx.theme().border)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_mouse_up(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(with_tooltip(
                            "overflow-project-tabs-tip",
                            t(keys::TOOLTIP_TOOLBAR_OVERFLOW_PROJECTS),
                            Button::new("overflow-project-tabs-btn")
                                .accessibility_id("toolbar.overflow-projects")
                                .accessibility_label(t(keys::TOOLTIP_TOOLBAR_OVERFLOW_PROJECTS))
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronRight)
                                .dropdown_menu(move |menu, _window, cx| {
                                    Self::build_overflow_projects_menu(
                                        &view_for_menu,
                                        &scroll_for_menu,
                                        menu,
                                        cx,
                                    )
                                })
                                .anchor(Anchor::TopRight),
                        )),
                )
            })
    }

    pub(super) fn defer_project_tabs_overflow(
        weak: gpui_kit::WeakEntity<Self>,
        overflows: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(entity) = weak.upgrade() else {
            return;
        };
        if entity.read(cx).project_tabs_overflow == overflows {
            return;
        }
        window.defer(cx, move |_, cx| {
            _ = weak.update(cx, |studio, cx| {
                if studio.project_tabs_overflow != overflows {
                    studio.project_tabs_overflow = overflows;
                    cx.notify();
                }
            });
        });
    }

    pub(super) fn build_overflow_projects_menu(
        view: &Entity<Self>,
        scroll: &ScrollHandle,
        mut menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        menu = menu.scrollable(true);
        let viewport = scroll.bounds();
        let studio = view.read(cx);
        let active = studio.model.active_project_ix;
        let all_items: Vec<(usize, String, bool)> = studio
            .model
            .projects
            .iter()
            .enumerate()
            .map(|(ix, proj)| {
                let label = project_tab_label(proj);
                let is_hidden = match scroll.bounds_for_item(ix) {
                    Some(item_bounds) if viewport.size.width > px(0.) => {
                        item_bounds.left() < viewport.left() + px(1.)
                            || item_bounds.right() > viewport.right() - px(1.)
                    }
                    _ => true,
                };
                (ix, label, is_hidden)
            })
            .collect();

        let has_hidden = all_items.iter().any(|(_, _, hidden)| *hidden);
        for (ix, label, hidden) in all_items {
            if has_hidden && !hidden {
                continue;
            }
            let view_click = view.clone();
            menu = menu.item(
                PopupMenuItem::new(label)
                    .checked(active == Some(ix))
                    .on_click(move |_, window, cx| {
                        view_click.update(cx, |studio, cx| {
                            studio.switch_project_tab(ix, window, cx);
                        });
                    }),
            );
        }
        menu
    }
}
