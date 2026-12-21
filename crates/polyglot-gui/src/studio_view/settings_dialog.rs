use super::*;

pub(super) fn swatch_dot(hex: &str, cx: &App) -> impl IntoElement {
    let color = parse_hex_color(hex);
    div()
        .w(px(11.))
        .h(px(11.))
        .rounded(px(3.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(color)
}

pub(super) fn parse_hex_color(hex: &str) -> Hsla {
    let trimmed = hex.trim_start_matches('#');
    if trimmed.len() >= 6
        && let Ok(val) = u32::from_str_radix(&trimmed[..6], 16)
    {
        return rgb(val).into();
    }
    rgb(0x888888).into()
}

impl PolyglotStudio {
    /// Opens the Settings dialog to the given tab index (used by deterministic tests).
    #[cfg(debug_assertions)]
    pub fn open_settings(&mut self, tab_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_dialog(tab_ix, window, cx);
        cx.notify();
    }

    pub(super) fn on_open_settings_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_dialog(0, window, cx);
    }

    pub(super) fn open_settings_dialog(
        &mut self,
        initial_tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ext_tabs = crate::extension::active_extension(cx).settings_tabs();
        self.settings_active_tab = initial_tab.min(2 + ext_tabs.len());
        self.settings_key_error = None;

        // Create (or clear) the AI providers search filter input so reopening starts unfiltered.
        let search_input = if let Some(existing) = self.settings_provider_search.clone() {
            existing.update(cx, |inp, cx| {
                inp.set_value("", window, cx);
                inp.set_placeholder(t(keys::SETTINGS_AI_SEARCH_PLACEHOLDER), window, cx);
            });
            existing
        } else {
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(t(keys::SETTINGS_AI_SEARCH_PLACEHOLDER))
                    .clean_on_escape()
            });
            self.settings_provider_search = Some(state.clone());
            state
        };
        self.settings_provider_search_sub = Some(cx.subscribe_in(
            &search_input,
            window,
            |_this, _state, event, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));

        let max_tool_rounds_str = self.settings.ai_max_tool_rounds.to_string();
        let max_tool_rounds_input =
            if let Some(existing) = self.settings_max_tool_rounds_input.clone() {
                existing.update(cx, |inp, cx| {
                    inp.set_value(max_tool_rounds_str.clone(), window, cx);
                });
                existing
            } else {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(max_tool_rounds_str.clone())
                        .placeholder(crate::ai::MAX_TOOL_ROUNDS.to_string())
                });
                self.settings_max_tool_rounds_input = Some(state.clone());
                state
            };
        self.settings_max_tool_rounds_sub = Some(cx.subscribe_in(
            &max_tool_rounds_input,
            window,
            |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    let raw = state.read(cx).value().trim().to_string();
                    if let Ok(parsed) = raw.parse::<usize>() {
                        this.set_ai_max_tool_rounds(parsed, cx);
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let normalized = this.settings.ai_max_tool_rounds.to_string();
                    if state.read(cx).value().as_ref() != normalized {
                        state.update(cx, |inp, cx| {
                            inp.set_value(normalized, window, cx);
                        });
                    }
                }
                _ => {}
            },
        ));

        self.settings_expanded_provider = None;
        // Pre-create masked InputState entities for every configurable AI provider.
        let configurable = all_configurable_providers();
        for provider in &configurable {
            let Some(env_name) = provider.key_env else {
                continue;
            };
            let source = self.ai_keystore.key_source(env_name, process_env);
            let placeholder = match source {
                KeySource::Keyring => t(keys::SETTINGS_AI_KEY_PLACEHOLDER_SAVED),
                KeySource::Env => t(keys::SETTINGS_AI_KEY_PLACEHOLDER_ENV),
                KeySource::None => t(keys::SETTINGS_AI_KEY_PLACEHOLDER),
            };
            if let Some(existing) = self.settings_key_inputs.get(env_name).cloned() {
                existing.update(cx, |input, cx| {
                    input.set_placeholder(placeholder, window, cx);
                });
            } else {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder(placeholder)
                });
                self.settings_key_inputs.insert(env_name, state);
            }
        }

        let studio = cx.entity().clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            let active_tab = studio.read(cx).settings_active_tab;
            let current_pref = studio.read(cx).settings.theme;
            let current_palette = studio.read(cx).settings.palette;
            let auto_translate_new_language = studio.read(cx).settings.auto_translate_new_language;
            let studio_for_tabs = studio.clone();

            let tab_body = if active_tab == 0 {
                Self::render_settings_general_tab(
                    &studio,
                    auto_translate_new_language,
                    &max_tool_rounds_input,
                    cx,
                )
            } else if active_tab == 1 {
                Self::render_settings_appearance_tab(&studio, current_pref, current_palette, cx)
            } else if active_tab >= 3
                && let Some(ext_tab) = ext_tabs.get(active_tab - 3)
            {
                crate::extension::active_extension(cx)
                    .render_settings_tab(&ext_tab.id, window, cx)
                    .unwrap_or_else(|| div().into_any_element())
            } else {
                let backend_err = studio
                    .read(cx)
                    .ai_keystore
                    .backend_error()
                    .map(str::to_owned);
                let save_err = studio.read(cx).settings_key_error.clone();
                let keystore_writable = studio.read(cx).ai_keystore.is_available();
                let search_entity = search_input.clone();
                let search_query = search_entity.read(cx).value().trim().to_lowercase();
                let providers = all_configurable_providers();
                let mut visible_count = 0usize;
                let filtered_rows: Vec<_> = providers
                    .into_iter()
                    .enumerate()
                    .filter_map(|(ix, provider)| {
                        let row = Self::render_ai_provider_key_row(
                            &studio,
                            ix,
                            visible_count > 0,
                            &provider,
                            &search_query,
                            keystore_writable,
                            cx,
                        )?;
                        visible_count += 1;
                        Some(row)
                    })
                    .collect();

                v_flex()
                    .gap_2p5()
                    .child(Self::render_settings_ai_prompts_row(&studio, cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::SETTINGS_AI_KEYS_DESC)),
                    )
                    .when_some(backend_err, |col, err| {
                        col.child(
                            div()
                                .px_2p5()
                                .py_2()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().warning.opacity(0.45))
                                .bg(cx.theme().warning.opacity(0.10))
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child(tf(
                                    keys::SETTINGS_AI_KEYRING_UNAVAILABLE,
                                    &[("error", err.into())],
                                )),
                        )
                    })
                    .when_some(save_err, |col, err| {
                        col.child(
                            div()
                                .px_2p5()
                                .py_1p5()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().danger.opacity(0.45))
                                .bg(cx.theme().danger.opacity(0.10))
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(tf(keys::SETTINGS_AI_SAVE_ERROR, &[("error", err.into())])),
                        )
                    })
                    .child(
                        div()
                            .id("settings-ai-search-wrap")
                            .tooltip(text_tooltip(t(keys::TOOLTIP_SETTINGS_AI_SEARCH)))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .child(
                                Input::new(&search_entity)
                                    .accessibility_id("settings.ai.search")
                                    .aria_label(t(keys::TOOLTIP_SETTINGS_AI_SEARCH))
                                    .small()
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .size_3p5()
                                            .text_color(cx.theme().muted_foreground),
                                    )
                                    .cleanable(true),
                            ),
                    )
                    .child(
                        div()
                            .id("ai-provider-keys-scroll")
                            .h(px(304.))
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .overflow_y_scrollbar()
                            .child(if filtered_rows.is_empty() {
                                v_flex()
                                    .py_8()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(t(keys::SETTINGS_AI_SEARCH_EMPTY)),
                                    )
                                    .into_any_element()
                            } else {
                                v_flex().children(filtered_rows).into_any_element()
                            }),
                    )
                    .into_any_element()
            };

            let mut tab_bar = TabBar::new("settings-section-tabs")
                .segmented()
                .selected_index(active_tab)
                .child(
                    Tab::new()
                        .accessibility_id("settings.tab.general")
                        .aria_label(t(keys::SETTINGS_TAB_GENERAL))
                        .tooltip(text_tooltip(t(keys::TOOLTIP_SETTINGS_TAB_GENERAL)))
                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                        .label(t(keys::SETTINGS_TAB_GENERAL)),
                )
                .child(
                    Tab::new()
                        .accessibility_id("settings.tab.appearance")
                        .aria_label(t(keys::SETTINGS_TAB_APPEARANCE))
                        .tooltip(text_tooltip(t(keys::TOOLTIP_SETTINGS_TAB_APPEARANCE)))
                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                        .label(t(keys::SETTINGS_TAB_APPEARANCE)),
                )
                .child(
                    Tab::new()
                        .accessibility_id("settings.tab.ai-providers")
                        .aria_label(t(keys::SETTINGS_TAB_AI_PROVIDERS))
                        .tooltip(text_tooltip(t(keys::TOOLTIP_SETTINGS_TAB_AI)))
                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                        .label(t(keys::SETTINGS_TAB_AI_PROVIDERS)),
                );
            for ext_tab in &ext_tabs {
                let mut tab = Tab::new()
                    .accessibility_id(format!("settings.tab.{}", ext_tab.id))
                    .aria_label(ext_tab.label.clone())
                    .label(ext_tab.label.clone());
                if let Some(tip) = &ext_tab.tooltip {
                    tab = tab
                        .tooltip(text_tooltip(tip.clone()))
                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY);
                }
                tab_bar = tab_bar.child(tab);
            }

            dialog
                .title(t(keys::DIALOG_SETTINGS_TITLE))
                .w(px(600.))
                .child(
                    v_flex()
                        .gap_3()
                        .py_1()
                        .child(tab_bar.on_click(move |ix, _, cx| {
                            let chosen = *ix;
                            studio_for_tabs.update(cx, |studio, cx| {
                                studio.settings_active_tab = chosen;
                                cx.notify();
                            });
                        }))
                        .child(tab_body),
                )
        });
    }

    pub(super) fn apply_theme_preference(
        &mut self,
        chosen: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.theme = chosen;
        chosen.apply(self.settings.palette, Some(window), cx);
        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to save GUI settings");
        }
        cx.notify();
    }

    pub(super) fn apply_theme_palette(
        &mut self,
        palette: ThemePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.palette = palette;
        self.settings.theme.apply(palette, Some(window), cx);
        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to save GUI settings");
        }
        cx.notify();
    }

    pub(super) fn save_ai_provider_key(
        &mut self,
        env_name: &str,
        raw: &str,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.ai_keystore.set_key(env_name, raw) {
            Ok(()) => {
                self.settings_key_error = None;
                input.update(cx, |inp, cx| {
                    inp.set_value("", window, cx);
                    inp.set_placeholder(t(keys::SETTINGS_AI_KEY_PLACEHOLDER_SAVED), window, cx);
                });
                self.refresh_ai_models(window, cx);
            }
            Err(err) => {
                self.settings_key_error = Some(err.to_string());
            }
        }
        cx.notify();
    }

    pub(super) fn remove_ai_provider_key(
        &mut self,
        env_name: &str,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.ai_keystore.remove_key(env_name) {
            Ok(()) => {
                self.settings_key_error = None;
                let next_src = self.ai_keystore.key_source(env_name, process_env);
                let next_ph = match next_src {
                    KeySource::Env => t(keys::SETTINGS_AI_KEY_PLACEHOLDER_ENV),
                    _ => t(keys::SETTINGS_AI_KEY_PLACEHOLDER),
                };
                input.update(cx, |inp, cx| {
                    inp.set_placeholder(next_ph, window, cx);
                });
                self.refresh_ai_models(window, cx);
            }
            Err(err) => {
                self.settings_key_error = Some(err.to_string());
            }
        }
        cx.notify();
    }

    /// Enables or disables automatic AI translation when adding a new language.
    pub fn set_auto_translate_new_language(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.auto_translate_new_language == enabled {
            return;
        }
        self.settings.auto_translate_new_language = enabled;
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist auto-translate setting");
        }
        cx.notify();
    }

    /// Sets the maximum number of tool-calling rounds allowed per AI assistant turn.
    pub fn set_ai_max_tool_rounds(&mut self, rounds: usize, cx: &mut Context<Self>) {
        let clamped = crate::ai::clamp_tool_rounds(rounds);
        if self.settings.ai_max_tool_rounds == clamped {
            return;
        }
        self.settings.ai_max_tool_rounds = clamped;
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist AI max tool rounds setting");
        }
        cx.notify();
    }

    pub(super) fn render_settings_general_tab(
        studio: &Entity<Self>,
        auto_translate_new_language: bool,
        max_tool_rounds_input: &Entity<InputState>,
        cx: &App,
    ) -> AnyElement {
        let studio_for_switch = studio.clone();
        let switch_label = t(keys::SETTINGS_TRANSLATE_AUTO_NEW_LANG);
        let switch_tip = t(keys::TOOLTIP_SETTINGS_TRANSLATE_AUTO_NEW_LANG);
        let min_rounds = crate::ai::MIN_TOOL_ROUNDS as i64;
        let max_rounds = crate::ai::MAX_CONFIGURABLE_TOOL_ROUNDS as i64;
        let max_rounds_label = t(keys::SETTINGS_GENERAL_MAX_TOOL_ROUNDS);
        let max_rounds_desc = tf(
            keys::SETTINGS_GENERAL_MAX_TOOL_ROUNDS_DESC,
            &[("min", min_rounds.into()), ("max", max_rounds.into())],
        );
        let max_rounds_tip = tf(
            keys::TOOLTIP_SETTINGS_GENERAL_MAX_TOOL_ROUNDS,
            &[("min", min_rounds.into()), ("max", max_rounds.into())],
        );

        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(t(keys::SETTINGS_GENERAL_HEADING)),
            )
            .child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2p5()
                    .gap_4()
                    .items_center()
                    .justify_between()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.25))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(switch_label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::SETTINGS_TRANSLATE_AUTO_NEW_LANG_DESC)),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-general-auto-new-lang-wrap")
                            .flex_shrink_0()
                            .accessibility_id("settings.general.auto-new-language")
                            .tooltip(text_tooltip(switch_tip))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .child(
                                Switch::new("settings-general-auto-new-lang-switch")
                                    .accessibility_label(switch_label)
                                    .small()
                                    .checked(auto_translate_new_language)
                                    .on_click(move |checked, _, cx| {
                                        let enabled = *checked;
                                        studio_for_switch.update(cx, |studio, cx| {
                                            studio.set_auto_translate_new_language(enabled, cx);
                                        });
                                    }),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2p5()
                    .gap_4()
                    .items_center()
                    .justify_between()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.25))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(max_rounds_label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(max_rounds_desc),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-general-max-tool-rounds-wrap")
                            .w(px(88.))
                            .flex_shrink_0()
                            .tooltip(text_tooltip(max_rounds_tip))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .child(
                                Input::new(max_tool_rounds_input)
                                    .accessibility_id("settings.general.max-tool-rounds")
                                    .aria_label(max_rounds_label)
                                    .small(),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_settings_appearance_tab(
        studio: &Entity<Self>,
        current_pref: ThemePreference,
        current_palette: ThemePalette,
        cx: &App,
    ) -> AnyElement {
        let studio_for_mode = studio.clone();
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child(t(keys::SETTINGS_APPEARANCE_HEADING)),
                            )
                            .child(Tag::secondary().small().child(current_pref.label())),
                    )
                    .child(
                        TabBar::new("settings-theme-tabs")
                            .segmented()
                            .selected_index(current_pref.index())
                            .children(ThemePreference::ALL.iter().map(|pref| {
                                let mode_label = pref.label();
                                let mode_tip = tf(
                                    keys::TOOLTIP_SETTINGS_THEME_MODE,
                                    &[("mode", mode_label.as_str().into())],
                                );
                                Tab::new()
                                    .accessibility_id(format!(
                                        "settings.appearance.theme.{}",
                                        pref.slug()
                                    ))
                                    .aria_label(mode_label.clone())
                                    .tooltip(text_tooltip(mode_tip))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .label(mode_label)
                            }))
                            .on_click(move |ix, window, cx| {
                                let chosen = ThemePreference::from_index(*ix);
                                studio_for_mode.update(cx, |studio, cx| {
                                    studio.apply_theme_preference(chosen, window, cx);
                                });
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(current_pref.description()),
                    ),
            )
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child(t(keys::SETTINGS_PALETTE_HEADING)),
                            )
                            .child(
                                Tag::secondary()
                                    .small()
                                    .child(current_palette.display_name()),
                            ),
                    )
                    .child(
                        div()
                            .id("palette-list-scroll")
                            .h(px(280.))
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .overflow_y_scrollbar()
                            .p_1()
                            .child(v_flex().gap_0p5().children(
                                ThemePalette::ALL.iter().enumerate().map(|(ix, &palette)| {
                                    Self::render_palette_option_row(
                                        studio,
                                        ix,
                                        palette,
                                        current_palette,
                                        cx,
                                    )
                                }),
                            )),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_palette_option_row(
        studio: &Entity<Self>,
        ix: usize,
        palette: ThemePalette,
        current_palette: ThemePalette,
        cx: &App,
    ) -> impl IntoElement {
        let is_selected = palette == current_palette;
        let (dark_bg, dark_acc, light_bg, light_acc) = palette.preview_swatches();
        let studio_for_palette = studio.clone();
        let palette_name = palette.display_name();
        let palette_tip = tf(
            keys::TOOLTIP_SETTINGS_PALETTE,
            &[("palette", palette_name.as_str().into())],
        );

        ListItem::new(("palette-opt", ix))
            .accessibility_id(format!("settings.appearance.palette.{}", palette.slug()))
            .accessibility_label(palette_name)
            .tooltip(text_tooltip(palette_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .h(px(32.))
            .px_2()
            .rounded(cx.theme().radius)
            .selected(is_selected)
            .on_click(move |_, window, cx| {
                studio_for_palette.update(cx, |studio, cx| {
                    studio.apply_theme_palette(palette, window, cx);
                });
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(swatch_dot(dark_bg, cx))
                                    .child(swatch_dot(dark_acc, cx))
                                    .child(swatch_dot(light_bg, cx))
                                    .child(swatch_dot(light_acc, cx)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .when(is_selected, |d| d.font_semibold())
                                    .child(palette.display_name()),
                            ),
                    )
                    .when(is_selected, |row| {
                        row.child(
                            Icon::new(IconName::Check)
                                .size_4()
                                .text_color(cx.theme().primary),
                        )
                    }),
            )
    }

    pub(super) fn render_settings_ai_prompts_row(studio: &Entity<Self>, cx: &App) -> AnyElement {
        let studio_for_prompts = studio.clone();
        h_flex()
            .p_2p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.25))
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::SETTINGS_AI_PROMPTS_LABEL)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::SETTINGS_AI_PROMPTS_DESC)),
                    ),
            )
            .child(with_tooltip(
                "settings-ai-open-prompts-tip",
                t(keys::TOOLTIP_SETTINGS_AI_OPEN_PROMPTS),
                Button::new("settings-ai-open-prompts-btn")
                    .accessibility_id("settings.ai.open-prompts")
                    .accessibility_label(t(keys::SETTINGS_AI_OPEN_PROMPTS_BTN))
                    .outline()
                    .xsmall()
                    .label(t(keys::SETTINGS_AI_OPEN_PROMPTS_BTN))
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        studio_for_prompts.update(cx, |s, cx| {
                            s.open_prompts_editor(PromptsEditorTab::System, window, cx);
                        });
                    }),
            ))
            .into_any_element()
    }

    pub(super) fn render_ai_provider_key_row(
        studio: &Entity<Self>,
        ix: usize,
        show_top_divider: bool,
        provider: &crate::ai::providers::ProviderInfo,
        search_query: &str,
        keystore_writable: bool,
        cx: &App,
    ) -> Option<AnyElement> {
        let env_name = provider.key_env?;
        if !search_query.is_empty()
            && !provider.label.to_lowercase().contains(search_query)
            && !provider.kind.as_str().to_lowercase().contains(search_query)
            && !env_name.to_lowercase().contains(search_query)
        {
            return None;
        }
        let input_entity = studio.read(cx).settings_key_inputs.get(env_name).cloned()?;
        let source = studio
            .read(cx)
            .ai_keystore
            .key_source(env_name, process_env);
        let badge = match source {
            KeySource::Keyring => Tag::primary()
                .small()
                .child(t(keys::SETTINGS_AI_SOURCE_KEYRING)),
            KeySource::Env => Tag::secondary()
                .small()
                .outline()
                .child(t(keys::SETTINGS_AI_SOURCE_ENV)),
            KeySource::None => Tag::secondary()
                .small()
                .child(t(keys::SETTINGS_AI_SOURCE_NONE)),
        };
        let is_expanded = studio.read(cx).settings_expanded_provider == Some(env_name);
        let studio_toggle = studio.clone();
        let input_focus = input_entity.clone();
        let editor_row = is_expanded.then(|| {
            Self::render_ai_provider_key_editor(
                studio,
                ix,
                env_name,
                &provider.label,
                &input_entity,
                source,
                keystore_writable,
            )
        });

        Some(
            v_flex()
                .id(("ai-provider-key-row", ix))
                .when(show_top_divider, |row| {
                    row.border_t_1().border_color(cx.theme().border)
                })
                .child(
                    h_flex()
                        .id(("ai-provider-key-header", ix))
                        .accessibility_id(format!("settings.ai.provider.{ix}.toggle"))
                        .aria_label(provider.label.clone())
                        .px_3()
                        .py_2()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .cursor_pointer()
                        .hover(|s| s.bg(cx.theme().list_hover))
                        .on_click(move |_, window, cx| {
                            let expanded = studio_toggle.update(cx, |studio, cx| {
                                let next = if studio.settings_expanded_provider == Some(env_name) {
                                    None
                                } else {
                                    Some(env_name)
                                };
                                studio.settings_expanded_provider = next;
                                cx.notify();
                                next.is_some()
                            });
                            if expanded && keystore_writable {
                                input_focus.update(cx, |input, cx| {
                                    input.focus(window, cx);
                                });
                            }
                        })
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .child(provider.label.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(env_name),
                                ),
                        )
                        .child(badge),
                )
                .when_some(editor_row, |row, editor| row.child(editor))
                .into_any_element(),
        )
    }

    pub(super) fn render_ai_provider_key_editor(
        studio: &Entity<Self>,
        ix: usize,
        env_name: &'static str,
        provider_label: &str,
        input_entity: &Entity<InputState>,
        source: KeySource,
        keystore_writable: bool,
    ) -> AnyElement {
        let studio_save = studio.clone();
        let input_save = input_entity.clone();
        let studio_remove = studio.clone();
        let input_remove = input_entity.clone();
        let key_input_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_KEY_INPUT,
            &[
                ("provider", provider_label.into()),
                ("env", env_name.into()),
            ],
        );
        let key_save_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_KEY_SAVE,
            &[("provider", provider_label.into())],
        );
        let key_remove_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_KEY_REMOVE,
            &[("provider", provider_label.into())],
        );

        h_flex()
            .px_3()
            .pb_2p5()
            .pt_0p5()
            .items_center()
            .gap_1p5()
            .child(
                div()
                    .id(("ai-provider-key-input-wrap", ix))
                    .flex_1()
                    .min_w_0()
                    .tooltip(text_tooltip(key_input_tip.clone()))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Input::new(input_entity)
                            .accessibility_id(format!("settings.ai.provider.{ix}.key-input"))
                            .aria_label(key_input_tip)
                            .small()
                            .disabled(!keystore_writable),
                    ),
            )
            .child(with_tooltip(
                ("save-key-tip", ix),
                key_save_tip,
                Button::new(("save-key-btn", ix))
                    .accessibility_id(format!("settings.ai.provider.{ix}.save"))
                    .small()
                    .primary()
                    .disabled(!keystore_writable)
                    .label(t(keys::SETTINGS_AI_KEY_SAVE))
                    .on_click(move |_, window, cx| {
                        let raw = input_save.read(cx).value().to_string();
                        if raw.trim().is_empty() {
                            return;
                        }
                        studio_save.update(cx, |studio, cx| {
                            studio.save_ai_provider_key(env_name, &raw, &input_save, window, cx);
                        });
                    }),
            ))
            .when(source == KeySource::Keyring, |row| {
                row.child(with_tooltip(
                    ("remove-key-tip", ix),
                    key_remove_tip,
                    Button::new(("remove-key-btn", ix))
                        .accessibility_id(format!("settings.ai.provider.{ix}.remove"))
                        .small()
                        .ghost()
                        .icon(IconName::Trash)
                        .label(t(keys::SETTINGS_AI_KEY_REMOVE))
                        .on_click(move |_, window, cx| {
                            studio_remove.update(cx, |studio, cx| {
                                studio.remove_ai_provider_key(env_name, &input_remove, window, cx);
                            });
                        }),
                ))
            })
            .into_any_element()
    }
}
