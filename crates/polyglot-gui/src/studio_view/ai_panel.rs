use super::*;

impl PolyglotStudio {
    pub(super) fn render_ai_chat_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_project = self.model.active_project().is_some();
        let session = self.active_ai_session();
        let is_streaming = has_project && session.streaming;
        let is_auto_translating = self.is_message_editor_translating();
        let is_empty_conversation = session.is_empty_conversation();
        let show_no_keys = has_project && !self.ai_models_loading && !self.ai_has_models;
        let controls_disabled = !has_project || show_no_keys || is_auto_translating;
        let active_project_format = self
            .model
            .active_project()
            .and_then(|p| p.draft.project.source_format)
            .map(source_format_label);
        let quick_prompts = self.effective_quick_prompts_list();

        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(
                h_flex()
                    .h(px(PANEL_HEADER_HEIGHT_PX))
                    .px_2p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::Bot)
                            .size_3p5()
                            .flex_shrink_0()
                            .text_color(if has_project {
                                cx.theme().primary
                            } else {
                                cx.theme().muted_foreground
                            }),
                    )
                    .child(div().flex_1().min_w_0().child(
                        if has_project && self.ai_models_loading {
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .px_2()
                                .child(Spinner::new().xsmall())
                                .child(
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(t(keys::AI_CHAT_MODELS_LOADING)),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .id("ai-model-select-wrap")
                                .accessibility_id("ai.model-select")
                                .w_full()
                                .tooltip(text_tooltip(t(keys::TOOLTIP_AI_MODEL_SELECT)))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .child(
                                    Select::new(&self.model_select)
                                        .accessibility_label(t(keys::TOOLTIP_AI_MODEL_SELECT))
                                        .xsmall()
                                        .disabled(controls_disabled || is_streaming)
                                        .placeholder(t(keys::AI_CHAT_MODEL_PLACEHOLDER))
                                        .search_placeholder(t(keys::AI_CHAT_MODEL_SEARCH))
                                        .menu_width(px((self.ai_panel_width - 36.0).max(240.0)))
                                        .menu_max_h(px(320.))
                                        .w_full(),
                                )
                                .into_any_element()
                        },
                    ))
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_0p5()
                            .child(with_tooltip(
                                "ai-edit-prompts-tip",
                                t(keys::TOOLTIP_AI_EDIT_PROMPTS),
                                Button::new("ai-edit-prompts-btn")
                                    .accessibility_id("ai.edit-prompts")
                                    .accessibility_label(t(keys::TOOLTIP_AI_EDIT_PROMPTS))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::File)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_prompts_editor(
                                            PromptsEditorTab::System,
                                            window,
                                            cx,
                                        );
                                    })),
                            ))
                            .child(with_tooltip(
                                "ai-open-keys-tip",
                                t(keys::TOOLTIP_AI_OPEN_KEYS),
                                Button::new("ai-open-keys-btn")
                                    .accessibility_id("ai.open-keys")
                                    .accessibility_label(t(keys::TOOLTIP_AI_OPEN_KEYS))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::KeyRound)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_settings_dialog(2, window, cx);
                                    })),
                            ))
                            .child(with_tooltip(
                                "ai-refresh-models-tip",
                                t(keys::TOOLTIP_AI_REFRESH_MODELS),
                                Button::new("ai-refresh-models-btn")
                                    .accessibility_id("ai.refresh-models")
                                    .accessibility_label(t(keys::TOOLTIP_AI_REFRESH_MODELS))
                                    .xsmall()
                                    .ghost()
                                    .disabled(!has_project || is_auto_translating)
                                    .icon(IconName::RefreshCw)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.refresh_ai_models(window, cx);
                                    })),
                            ))
                            .when(has_project && !is_empty_conversation, |row| {
                                row.child(with_tooltip(
                                    "clear-ai-chat-tip",
                                    t(keys::TOOLTIP_AI_CLEAR_CHAT),
                                    Button::new("clear-ai-chat-btn")
                                        .accessibility_id("ai.clear-chat")
                                        .xsmall()
                                        .ghost()
                                        .disabled(is_auto_translating)
                                        .label(t(keys::AI_CHAT_CLEAR_BTN))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_chat(window, cx);
                                        })),
                                ))
                            })
                            .child(self.panel_close_button(
                                "close-ai-chat-btn",
                                "ai.close",
                                t(keys::TOOLTIP_AI_CLOSE),
                                |this, cx| this.set_ai_chat_visible(false, cx),
                                cx,
                            )),
                    ),
            )
            .child(self.render_ai_chat_list_body(
                has_project,
                show_no_keys,
                is_empty_conversation
                    && self.ai_has_models
                    && !is_streaming
                    && !is_auto_translating
                    && !quick_prompts.is_empty(),
                session.entries.len(),
                quick_prompts,
                active_project_format,
                cx,
            ))
            .when(
                has_project
                    && (session.streaming
                        || !session.session_usage.is_empty()
                        || !session.session_duration.is_zero()),
                |panel| {
                    panel.child(Self::render_ai_usage_bar(
                        session.session_usage,
                        session.live_session_duration(),
                        cx,
                    ))
                },
            )
            .child({
                let line_h = self.chat_input.read(cx).line_height().unwrap_or(px(20.));
                // Medium Textarea height = rows * line_height + 2 * 8px (input_py) + 2px border.
                let send_btn_size = line_h + px(18.);
                let max_input_h = line_h * 5.0 + px(18.);
                let circle_radius = ButtonRounded::Size(send_btn_size * 0.5);
                h_flex()
                    .p_2p5()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .items_center()
                    .when(!has_project || is_auto_translating, |footer| {
                        footer.opacity(0.55)
                    })
                    .child(
                        div()
                            .id("ai-chat-input-wrap")
                            .flex_1()
                            .min_w_0()
                            .tooltip(text_tooltip(t(keys::TOOLTIP_AI_CHAT_INPUT)))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .on_action(cx.listener(|this, _: &InputEscape, window, cx| {
                                this.focus_handle.focus(window, cx);
                            }))
                            .child(
                                Textarea::new(&self.chat_input)
                                    .accessibility_id("ai.chat-input")
                                    .aria_label(t(keys::TOOLTIP_AI_CHAT_INPUT))
                                    .max_h(max_input_h)
                                    .disabled(controls_disabled),
                            ),
                    )
                    .child(if is_streaming {
                        with_tooltip(
                            "chat-stop-tip",
                            t(keys::TOOLTIP_AI_CHAT_STOP),
                            Button::new("chat-stop-btn")
                                .accessibility_id("ai.chat-stop")
                                .accessibility_label(t(keys::TOOLTIP_AI_CHAT_STOP))
                                .with_size(ComponentSize::Size(px(24.)))
                                .danger()
                                .rounded(circle_radius)
                                .w(send_btn_size)
                                .h(send_btn_size)
                                .icon(IconName::Square)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.stop_active_ai_turn(window, cx);
                                })),
                        )
                        .into_any_element()
                    } else {
                        with_tooltip(
                            "chat-send-tip",
                            t(keys::TOOLTIP_AI_CHAT_SEND),
                            Button::new("chat-send-btn")
                                .accessibility_id("ai.chat-send")
                                .accessibility_label(t(keys::TOOLTIP_AI_CHAT_SEND))
                                .with_size(ComponentSize::Size(px(26.)))
                                .primary()
                                .rounded(circle_radius)
                                .w(send_btn_size)
                                .h(send_btn_size)
                                .disabled(controls_disabled || self.selected_model.is_none())
                                .icon(IconName::ArrowUp)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_chat_input(window, cx);
                                })),
                        )
                        .into_any_element()
                    })
            })
    }

    pub(super) fn render_ai_chat_no_project(cx: &App) -> AnyElement {
        v_flex()
            .h_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .opacity(0.7)
            .child(
                Icon::new(IconName::Bot)
                    .size_6()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::AI_CHAT_NO_PROJECT_TITLE)),
            )
            .child(
                div()
                    .text_xs()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::AI_CHAT_NO_PROJECT_HINT)),
            )
            .into_any_element()
    }

    pub(super) fn render_ai_chat_no_keys(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap_3()
            .p_3()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::KeyRound)
                            .size_4()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .child(t(keys::AI_CHAT_NO_KEYS_TITLE)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::AI_CHAT_NO_KEYS_INTRO)),
            )
            .child(
                div()
                    .p_2()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.45))
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(
                        "export ANTHROPIC_API_KEY=\"...\"\nexport OPENAI_API_KEY=\"...\"\nexport GEMINI_API_KEY=\"...\"\nexport OPEN_ROUTER_API_KEY=\"...\"",
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::AI_CHAT_NO_KEYS_MACOS)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_1()
                    .child(with_tooltip(
                        "no-keys-configure-tip",
                        t(keys::TOOLTIP_AI_CONFIGURE_KEYS),
                        Button::new("no-keys-configure-btn")
                            .accessibility_id("ai.no-keys.configure")
                            .xsmall()
                            .primary()
                            .icon(IconName::KeyRound)
                            .label(t(keys::AI_CHAT_CONFIGURE_KEYS_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings_dialog(2, window, cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "no-keys-refresh-tip",
                        t(keys::TOOLTIP_AI_REFRESH_MODELS),
                        Button::new("no-keys-refresh-btn")
                            .accessibility_id("ai.no-keys.refresh")
                            .xsmall()
                            .outline()
                            .icon(IconName::RefreshCw)
                            .label(t(keys::AI_CHAT_REFRESH_MODELS_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh_ai_models(window, cx);
                            })),
                    )),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_ai_chat_list_body(
        &self,
        has_project: bool,
        show_no_keys: bool,
        show_quick_prompts: bool,
        entry_count: usize,
        quick_prompts: Vec<QuickPromptItem>,
        active_project_format: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !has_project {
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("ai-chat-scroll")
                        .size_full()
                        .p_3()
                        .child(Self::render_ai_chat_no_project(cx)),
                )
                .into_any_element();
        }
        if show_no_keys {
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("ai-chat-scroll")
                        .size_full()
                        .p_3()
                        .child(self.render_ai_chat_no_keys(cx)),
                )
                .into_any_element();
        }

        let total_items = entry_count + usize::from(show_quick_prompts);
        let current = self.ai_chat_list_state.item_count();
        if current != total_items {
            self.ai_chat_list_state.splice(0..current, total_items);
        }

        let view = cx.entity().clone();
        let quick_prompts = Arc::new(quick_prompts);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("ai-chat-scroll")
                    .accessibility_id("ai.chat.list")
                    .relative()
                    .size_full()
                    .child(
                        list(self.ai_chat_list_state.clone(), move |ix, _window, cx| {
                            let quick_prompts = Arc::clone(&quick_prompts);
                            let active_project_format = active_project_format.clone();
                            view.update(cx, |this, cx| {
                                this.render_virtual_ai_chat_row(
                                    ix,
                                    entry_count,
                                    total_items,
                                    show_quick_prompts,
                                    &quick_prompts,
                                    active_project_format.as_deref(),
                                    cx,
                                )
                            })
                        })
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.ai_chat_list_state),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_virtual_ai_chat_row(
        &self,
        ix: usize,
        entry_count: usize,
        total_items: usize,
        show_quick_prompts: bool,
        quick_prompts: &[QuickPromptItem],
        active_project_format: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_first = ix == 0;
        let is_last = ix + 1 == total_items;
        let inner = if let Some(entry) = self.ai_session.entries.get(ix).cloned() {
            self.render_chat_entry(ix, &entry, active_project_format, cx)
        } else if show_quick_prompts && ix == entry_count {
            self.render_ai_quick_prompts(quick_prompts.to_vec(), cx)
                .into_any_element()
        } else {
            div().into_any_element()
        };
        div()
            .w_full()
            .px_3()
            .when(is_first, |el| el.pt_3())
            .pb(if is_last { px(12.) } else { px(8.) })
            .child(inner)
            .into_any_element()
    }

    pub(super) fn render_chat_entry(
        &self,
        ix: usize,
        entry: &ChatEntry,
        active_project_format: Option<&str>,
        cx: &App,
    ) -> AnyElement {
        match entry {
            ChatEntry::Welcome => v_flex()
                .id(("chat-welcome", ix))
                .gap_1p5()
                .p_2p5()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_1p5()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Icon::new(IconName::Bot)
                                        .size_3()
                                        .text_color(cx.theme().primary),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .child(t(keys::AI_CHAT_HEADING)),
                                ),
                        )
                        .when_some(active_project_format.map(str::to_owned), |hdr, fmt| {
                            hdr.child(Tag::secondary().small().outline().child(fmt))
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(t(keys::AI_CHAT_WELCOME)),
                )
                .when(self.model.active_project().is_none(), |card| {
                    card.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::AI_CHAT_NO_PROJECT_HINT)),
                    )
                })
                .into_any_element(),
            ChatEntry::User { content } => v_flex()
                .id(("chat-user", ix))
                .gap_1()
                .p_2p5()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().primary.opacity(0.35))
                .bg(cx.theme().primary.opacity(0.14))
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().primary)
                        .child(t(keys::AI_CHAT_AUTHOR_YOU)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(content.clone()),
                )
                .into_any_element(),
            ChatEntry::Assistant {
                provider_label,
                content,
                streaming,
                usage,
                duration,
                ..
            } => {
                let effective_duration = if *streaming {
                    self.ai_session.live_turn_elapsed()
                } else {
                    *duration
                };
                Self::render_assistant_chat_entry(
                    ix,
                    provider_label,
                    content,
                    *streaming,
                    *usage,
                    effective_duration,
                    cx,
                )
            }
            ChatEntry::ToolCall {
                name,
                summary,
                status,
                detail,
                ..
            } => {
                Self::render_tool_call_chat_entry(ix, name, summary, *status, detail.as_deref(), cx)
            }
            ChatEntry::Notice { is_error, content } => div()
                .id(("chat-notice", ix))
                .px_2p5()
                .py_1p5()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(if *is_error {
                    cx.theme().danger.opacity(0.45)
                } else {
                    cx.theme().border
                })
                .bg(if *is_error {
                    cx.theme().danger.opacity(0.10)
                } else {
                    cx.theme().secondary.opacity(0.35)
                })
                .text_xs()
                .text_color(if *is_error {
                    cx.theme().danger
                } else {
                    cx.theme().muted_foreground
                })
                .child(content.clone())
                .into_any_element(),
        }
    }

    pub(super) fn render_ai_usage_bar(
        usage: TokenUsage,
        session_duration: Duration,
        cx: &App,
    ) -> AnyElement {
        let duration_str = format_turn_duration(session_duration);
        let summary_text = if !usage.is_empty() {
            tf(
                keys::AI_CHAT_USAGE_SUMMARY,
                &[
                    ("input", format_compact_tokens(usage.input_tokens).into()),
                    ("output", format_compact_tokens(usage.output_tokens).into()),
                    ("total", format_compact_tokens(usage.total_tokens()).into()),
                ],
            )
        } else {
            String::new()
        };
        let tooltip_text = format_usage_tooltip(usage, Some(session_duration), true);
        let a11y_label = if !summary_text.is_empty() {
            summary_text.clone()
        } else {
            duration_str.clone()
        };

        h_flex()
            .id("ai-token-usage-bar")
            .test_support()
            .accessibility_id("ai.token-usage")
            .aria_label(a11y_label)
            .tooltip(text_tooltip(tooltip_text))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .px_2p5()
            .py_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.25))
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().truncate().child(summary_text))
            .when(!session_duration.is_zero(), |row| {
                row.child(div().flex_shrink_0().child(duration_str))
            })
            .into_any_element()
    }

    pub(super) fn render_assistant_chat_entry(
        ix: usize,
        provider_label: &str,
        content: &str,
        streaming: bool,
        usage: Option<TokenUsage>,
        duration: Option<Duration>,
        cx: &App,
    ) -> AnyElement {
        let turn_badge = (!streaming)
            .then(|| format_turn_usage_badge(usage, duration))
            .flatten();

        v_flex()
            .id(("chat-asst", ix))
            .gap_1()
            .p_2p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(IconName::Bot)
                                    .size_3()
                                    .text_color(cx.theme().primary),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(provider_label.to_string()),
                            ),
                    )
                    .when(streaming, |hdr| {
                        let status_label = match duration {
                            Some(d) => format!(
                                "{} · {}",
                                t(keys::AI_CHAT_STREAMING_STATUS),
                                format_turn_duration(d)
                            ),
                            None => t(keys::AI_CHAT_STREAMING_STATUS),
                        };
                        hdr.child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(Spinner::new().xsmall().color(cx.theme().primary))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(status_label),
                                ),
                        )
                    })
                    .when_some(turn_badge, |hdr, (badge_text, tooltip_text)| {
                        hdr.child(
                            div()
                                .id(("chat-asst-usage", ix))
                                .test_support()
                                .accessibility_id(format!("ai.message.{ix}.usage"))
                                .aria_label(badge_text.clone())
                                .tooltip(text_tooltip(tooltip_text))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(badge_text),
                        )
                    }),
            )
            .child(if streaming {
                div()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(content.to_string())
                    .into_any_element()
            } else {
                div()
                    .text_xs()
                    .child(TextView::markdown(
                        ("chat-asst-md", ix),
                        content.to_string(),
                    ))
                    .into_any_element()
            })
            .into_any_element()
    }

    pub(super) fn render_tool_call_chat_entry(
        ix: usize,
        name: &str,
        summary: &str,
        status: ToolCallStatus,
        detail: Option<&str>,
        cx: &App,
    ) -> AnyElement {
        let status_elem = match status {
            ToolCallStatus::Preparing | ToolCallStatus::Running => Spinner::new()
                .xsmall()
                .color(cx.theme().primary)
                .into_any_element(),
            ToolCallStatus::Done => Icon::new(IconName::CircleCheck)
                .size_3p5()
                .text_color(cx.theme().success)
                .into_any_element(),
            ToolCallStatus::Error => Icon::new(IconName::CircleX)
                .size_3p5()
                .text_color(cx.theme().danger)
                .into_any_element(),
        };
        let border_col = match status {
            ToolCallStatus::Error => cx.theme().danger.opacity(0.4),
            ToolCallStatus::Preparing | ToolCallStatus::Running => cx.theme().primary.opacity(0.35),
            ToolCallStatus::Done => cx.theme().border,
        };

        v_flex()
            .id(("chat-tool", ix))
            .gap_1()
            .px_2p5()
            .py_1p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(border_col)
            .bg(cx.theme().secondary.opacity(0.35))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(status_elem)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(summary.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(name.to_string()),
                    ),
            )
            .when_some(detail.map(str::to_owned), |card, d| {
                card.child(
                    div()
                        .text_xs()
                        .text_color(if status == ToolCallStatus::Error {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(d),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_ai_quick_prompts(
        &self,
        quick_prompts: Vec<QuickPromptItem>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .pt_1()
            .gap_1p5()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::AI_CHAT_QUICK_PROMPTS_LABEL)),
                    )
                    .child(with_tooltip(
                        "chat-customize-quick-prompts-tip",
                        t(keys::TOOLTIP_AI_EDIT_PROMPTS),
                        Button::new("chat-customize-quick-prompts-btn")
                            .accessibility_id("ai.quick-prompts.customize")
                            .accessibility_label(t(keys::AI_CHAT_CUSTOMIZE_PROMPTS_BTN))
                            .xsmall()
                            .ghost()
                            .label(t(keys::AI_CHAT_CUSTOMIZE_PROMPTS_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_prompts_editor(
                                    PromptsEditorTab::QuickPrompts,
                                    window,
                                    cx,
                                );
                            })),
                    )),
            )
            .children(quick_prompts.into_iter().enumerate().map(|(ix, item)| {
                let prompt_owned = item.prompt.clone();
                let tooltip_text = if item.label != item.prompt {
                    item.prompt.clone()
                } else {
                    t(keys::TOOLTIP_AI_QUICK_PROMPT)
                };
                with_tooltip(
                    ("chat-quick-prompt-tip", ix),
                    tooltip_text,
                    Button::new(("chat-quick-prompt", ix))
                        .accessibility_id(format!("ai.quick-prompt.{ix}"))
                        .accessibility_label(item.label.clone())
                        .outline()
                        .w_full()
                        .h_auto()
                        .px_3()
                        .py_2()
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2p5()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_left()
                                        .text_xs()
                                        .whitespace_normal()
                                        .child(item.label),
                                )
                                .child(
                                    Icon::new(IconName::Play)
                                        .size_3p5()
                                        .flex_shrink_0()
                                        .text_color(cx.theme().muted_foreground),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_ai_turn(prompt_owned.clone(), window, cx);
                        })),
                )
            }))
    }
}
