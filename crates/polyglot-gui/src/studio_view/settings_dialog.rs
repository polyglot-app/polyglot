use super::*;

/// Selectable BCP 47 language option for the General Settings Profile languages picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProfileLanguageOption {
    pub tag: SharedString,
    pub label: SharedString,
}

impl SelectItem for ProfileLanguageOption {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.tag
    }
}

fn build_profile_language_options(selected: &[String]) -> SearchableVec<ProfileLanguageOption> {
    let items: Vec<ProfileLanguageOption> = SUPPORTED_LOCALES
        .iter()
        .filter(|loc| !selected.iter().any(|s| s.eq_ignore_ascii_case(loc.tag)))
        .map(|loc| ProfileLanguageOption {
            tag: SharedString::from(loc.tag),
            label: SharedString::from(format!("{} ({})", loc.english_name, loc.tag)),
        })
        .collect();
    SearchableVec::new(items)
}

fn format_profile_language_chip(tag: &str) -> String {
    if let Some(loc) = polyglot_lib::find_supported_locale(tag) {
        format!("{} ({})", loc.english_name, loc.tag)
    } else {
        tag.to_string()
    }
}

/// Live probe state displayed next to each local AI inference server in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LocalProbeStatus {
    /// Currently probing the server endpoint.
    Probing,
    /// Last probe succeeded and discovered `count` models.
    Found(usize),
    /// Last probe failed with an error message.
    Error(String),
}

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

        let username_str = self.settings.profile.username.clone();
        let profile_username_input =
            if let Some(existing) = self.settings_profile_username_input.clone() {
                existing.update(cx, |inp, cx| {
                    inp.set_value(username_str.clone(), window, cx);
                    inp.set_placeholder(t(keys::SETTINGS_PROFILE_USERNAME_PLACEHOLDER), window, cx);
                });
                existing
            } else {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(username_str.clone())
                        .placeholder(t(keys::SETTINGS_PROFILE_USERNAME_PLACEHOLDER))
                });
                self.settings_profile_username_input = Some(state.clone());
                state
            };
        self.settings_profile_username_sub = Some(cx.subscribe_in(
            &profile_username_input,
            window,
            |this, state, event, window, cx| match event {
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let raw = state.read(cx).value().to_string();
                    this.set_profile_username(&raw, cx);
                    let normalized = this.settings.profile.username.clone();
                    if state.read(cx).value().as_ref() != normalized {
                        state.update(cx, |inp, cx| {
                            inp.set_value(normalized, window, cx);
                        });
                    }
                }
                _ => {}
            },
        ));

        let lang_options = build_profile_language_options(&self.settings.profile.languages);
        let profile_lang_select = if let Some(existing) = self.settings_profile_lang_select.clone()
        {
            existing.update(cx, |sel, cx| {
                sel.set_items(lang_options, window, cx);
                sel.set_selected_index(None, window, cx);
            });
            existing
        } else {
            let state =
                cx.new(|cx| SelectState::new(lang_options, None, window, cx).searchable(true));
            self.settings_profile_lang_select = Some(state.clone());
            state
        };
        self.settings_profile_lang_sub = Some(cx.subscribe_in(
            &profile_lang_select,
            window,
            |this,
             _state,
             event: &SelectEvent<SearchableVec<ProfileLanguageOption>>,
             window,
             cx| {
                if let SelectEvent::Confirm(Some(tag)) = event {
                    this.add_profile_language(tag.as_ref(), window, cx);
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

        let transcript_retention_str = self.settings.ai_transcript_retention_days.to_string();
        let transcript_retention_input =
            if let Some(existing) = self.settings_transcript_retention_input.clone() {
                existing.update(cx, |inp, cx| {
                    inp.set_value(transcript_retention_str.clone(), window, cx);
                });
                existing
            } else {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(transcript_retention_str.clone())
                        .placeholder(
                            crate::ai::transcript::DEFAULT_TRANSCRIPT_RETENTION_DAYS.to_string(),
                        )
                });
                self.settings_transcript_retention_input = Some(state.clone());
                state
            };
        self.settings_transcript_retention_sub = Some(cx.subscribe_in(
            &transcript_retention_input,
            window,
            |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    let raw = state.read(cx).value().trim().to_string();
                    if let Ok(parsed) = raw.parse::<u32>() {
                        this.set_ai_transcript_retention_days(parsed, cx);
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let normalized = this.settings.ai_transcript_retention_days.to_string();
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
        self.settings_show_all_providers = false;
        self.settings_expanded_local_provider = None;
        self.settings_local_error = None;
        // Pre-create host & port InputState entities for every supported local provider.
        for cfg in self.settings.all_local_provider_configs() {
            let host_str = cfg.host.clone();
            let port_str = cfg.port.to_string();
            if let Some(existing) = self.settings_local_host_inputs.get(&cfg.kind).cloned() {
                existing.update(cx, |inp, cx| {
                    inp.set_value(host_str.clone(), window, cx);
                    inp.set_placeholder(t(keys::SETTINGS_AI_LOCAL_HOST_PLACEHOLDER), window, cx);
                });
            } else {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(host_str)
                        .placeholder(t(keys::SETTINGS_AI_LOCAL_HOST_PLACEHOLDER))
                });
                self.settings_local_host_inputs.insert(cfg.kind, state);
            }
            if let Some(existing) = self.settings_local_port_inputs.get(&cfg.kind).cloned() {
                existing.update(cx, |inp, cx| {
                    inp.set_value(port_str.clone(), window, cx);
                    inp.set_placeholder(cfg.kind.default_port().to_string(), window, cx);
                });
            } else {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(port_str)
                        .placeholder(cfg.kind.default_port().to_string())
                });
                self.settings_local_port_inputs.insert(cfg.kind, state);
            }
        }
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
        self.open_studio_dialog(window, cx, move |dialog, window, cx| {
            let active_tab = studio.read(cx).settings_active_tab;
            let current_pref = studio.read(cx).settings.theme;
            let current_palette = studio.read(cx).settings.palette;
            let studio_for_tabs = studio.clone();

            let tab_body = if active_tab == 0 {
                Self::render_settings_general_tab(
                    &studio,
                    &profile_username_input,
                    &profile_lang_select,
                    &max_tool_rounds_input,
                    &transcript_retention_input,
                    window,
                    cx,
                )
            } else if active_tab == 1 {
                let current_font_size = studio.read(cx).settings.base_font_size;
                Self::render_settings_appearance_tab(
                    &studio,
                    current_pref,
                    current_palette,
                    current_font_size,
                    cx,
                )
            } else if active_tab >= 3
                && let Some(ext_tab) = ext_tabs.get(active_tab - 3)
            {
                crate::extension::active_extension(cx)
                    .render_settings_tab(&ext_tab.id, window, cx)
                    .unwrap_or_else(|| div().into_any_element())
            } else {
                Self::render_settings_ai_providers_tab(&studio, &search_input, cx)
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

    /// Updates the base UI font size (clamped to `12..=22` px), applies it live across all open
    /// windows and persists the preference.
    pub fn apply_base_font_size(
        &mut self,
        size_px: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clamped = crate::settings::clamp_base_font_size(size_px);
        if self.settings.base_font_size == clamped {
            return;
        }
        self.settings.base_font_size = clamped;
        crate::themes::apply_base_font_size(clamped, Some(window), cx);
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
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

    /// Enables or disables automatic background AI translation when saving source edits in the
    /// Message editor.
    pub fn set_auto_translate_message_editor(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.auto_translate_message_editor == enabled {
            return;
        }
        self.settings.auto_translate_message_editor = enabled;
        self.sync_message_editor_auto_translate_flag(cx);
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist message editor auto-translate setting");
        }
        cx.notify();
    }

    /// Returns whether AI translation automatically manages terminology glossaries for loan words.
    pub fn auto_manage_terminology_loanwords(&self) -> bool {
        self.settings.auto_manage_terminology_loanwords
    }

    /// Enables or disables automatic AI management of terminology glossaries for loan words
    /// and auto-acceptance of identical target translations.
    pub fn set_auto_manage_terminology_loanwords(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.auto_manage_terminology_loanwords == enabled {
            return;
        }
        self.settings.auto_manage_terminology_loanwords = enabled;
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist loan-word terminology glossary setting");
        }
        cx.notify();
    }

    /// Updates the local user's profile username in `GuiSettings` and the SQLite/Automerge store.
    pub fn set_profile_username(&mut self, raw: &str, cx: &mut Context<Self>) {
        let trimmed = raw.trim();
        let next = if trimmed.is_empty() {
            polyglot_lib::detect_os_display_name()
        } else {
            trimmed.to_string()
        };
        if self.settings.profile.username == next {
            return;
        }
        self.settings.profile.username = next;
        self.persist_profile_settings(cx);
        cx.notify();
    }

    /// Adds a BCP 47 language tag to the local user's profile and syncs it to `PersonDoc`.
    pub fn add_profile_language(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = tag.trim();
        if trimmed.is_empty()
            || self
                .settings
                .profile
                .languages
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            return;
        }
        self.settings.profile.languages.push(trimmed.to_string());
        self.settings.profile.languages.sort();
        self.refresh_profile_lang_select(window, cx);
        self.persist_profile_settings(cx);
        cx.notify();
    }

    /// Removes a BCP 47 language tag from the local user's profile and syncs it to `PersonDoc`.
    pub fn remove_profile_language(
        &mut self,
        tag: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.settings.profile.languages.len();
        self.settings
            .profile
            .languages
            .retain(|existing| !existing.eq_ignore_ascii_case(tag));
        if self.settings.profile.languages.len() == before {
            return;
        }
        self.refresh_profile_lang_select(window, cx);
        self.persist_profile_settings(cx);
        cx.notify();
    }

    fn refresh_profile_lang_select(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sel) = self.settings_profile_lang_select.as_ref() {
            let options = build_profile_language_options(&self.settings.profile.languages);
            sel.update(cx, |state, cx| {
                state.set_items(options, window, cx);
                state.set_selected_index(None, window, cx);
            });
        }
    }

    fn persist_profile_settings(&self, cx: &App) {
        if !self.is_persist_disabled() {
            if let Err(err) = self.settings.save() {
                warn!(error = %err, "failed to persist user profile settings");
            }
            if let Err(err) = self.sync_profile_to_store() {
                warn!(error = %err, "failed to sync user profile to Automerge store");
            }
        }
        self.emit_extension_event(
            StudioEvent::ProfileUpdated {
                display_name: self.settings.profile.username.clone(),
                email: self.settings.profile.email.clone(),
                languages: self.settings.profile.languages.clone(),
            },
            cx,
        );
    }

    fn sync_profile_to_store(&self) -> Result<(), polyglot_lib::PolyglotError> {
        let store = match self.db_path.as_deref() {
            Some(path) => TranslationStore::open_at(path)?,
            None => TranslationStore::open_default()?,
        };
        store.update_local_profile(
            &self.settings.profile.username,
            self.settings.profile.email.as_deref(),
            &self.settings.profile.languages,
        )?;
        Ok(())
    }

    /// Enables or disables preferring the Message Editor when jumping to message definitions.
    pub fn set_prefer_message_editor(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.prefer_message_editor == enabled {
            return;
        }
        self.settings.prefer_message_editor = enabled;
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist prefer_message_editor setting");
        }
        cx.notify();
    }

    /// Enables or disables automatically saving unsaved file edits when navigating away.
    pub fn set_auto_save_on_leave(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.auto_save_on_leave == enabled {
            return;
        }
        self.settings.auto_save_on_leave = enabled;
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist auto_save_on_leave setting");
        }
        cx.notify();
    }

    /// Enables or disables native OS spell checking in the Message Editor.
    pub fn set_spellcheck_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.spellcheck_enabled == enabled {
            return;
        }
        self.settings.spellcheck_enabled = enabled;
        self.message_editor_panel.update(cx, |panel, cx| {
            panel.set_spellcheck_enabled(enabled, cx);
        });
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist spellcheck setting");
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

    /// Enables or disables daily JSONL transcript logging of AI prompts and responses.
    pub fn set_ai_transcript_logging(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.ai_transcript_logging == enabled {
            return;
        }
        self.settings.ai_transcript_logging = enabled;
        self.ai_transcript_logger.set_enabled(enabled);
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist AI transcript logging setting");
        }
        cx.notify();
    }

    /// Sets the number of days to retain daily AI transcript logs (`0` keeps them forever).
    pub fn set_ai_transcript_retention_days(&mut self, days: u32, cx: &mut Context<Self>) {
        if self.settings.ai_transcript_retention_days == days {
            return;
        }
        self.settings.ai_transcript_retention_days = days;
        self.ai_transcript_logger.set_retention_days(days);
        if !self.is_persist_disabled() {
            if let Err(err) = self.settings.save() {
                warn!(error = %err, "failed to persist AI transcript retention setting");
            }
            if days > 0 {
                let logger = self.ai_transcript_logger.clone();
                cx.background_executor()
                    .spawn(async move {
                        let _ = logger.prune_expired();
                    })
                    .detach();
            }
        }
        cx.notify();
    }

    /// Opens the AI transcripts folder in the OS file manager, creating it first if absent.
    pub fn open_ai_transcripts_folder(&self, cx: &App) {
        let dir = self
            .ai_transcript_logger
            .dir()
            .or_else(|| crate::ai::transcript::transcripts_dir().ok());
        let Some(dir) = dir else {
            return;
        };
        if !dir.exists() {
            let _ = std::fs::create_dir_all(&dir);
        }
        cx.reveal_path(&dir);
    }

    pub(super) fn render_settings_general_tab(
        studio: &Entity<Self>,
        profile_username_input: &Entity<InputState>,
        profile_lang_select: &Entity<SelectState<SearchableVec<ProfileLanguageOption>>>,
        max_tool_rounds_input: &Entity<InputState>,
        transcript_retention_input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let (
            auto_translate_new_language,
            auto_translate_message_editor,
            auto_manage_terminology_loanwords,
            prefer_message_editor,
            auto_save_on_leave,
            spellcheck_enabled,
            ai_transcript_logging,
        ) = {
            let s = &studio.read(cx).settings;
            (
                s.auto_translate_new_language,
                s.auto_translate_message_editor,
                s.auto_manage_terminology_loanwords,
                s.prefer_message_editor,
                s.auto_save_on_leave,
                s.spellcheck_enabled,
                s.ai_transcript_logging,
            )
        };
        #[cfg(not(feature = "spellcheck"))]
        let _ = spellcheck_enabled;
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

        div()
            .id("settings-general-tab-scroll")
            .max_h(px(460.))
            .overflow_y_scrollbar()
            .pr_1()
            .child(
                v_flex()
                    .gap_3()
                    .child(Self::render_settings_profile_section(
                        studio,
                        profile_username_input,
                        profile_lang_select,
                        window,
                        cx,
                    ))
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
                                                    studio.set_auto_translate_new_language(
                                                        enabled, cx,
                                                    );
                                                });
                                            }),
                                    ),
                            ),
                    )
                    .child(Self::render_settings_auto_translate_editor_row(
                        studio,
                        auto_translate_message_editor,
                        cx,
                    ))
                    .child(Self::render_settings_auto_manage_loanwords_row(
                        studio,
                        auto_manage_terminology_loanwords,
                        cx,
                    ))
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
                    .child(Self::render_settings_transcript_logging_section(
                        studio,
                        ai_transcript_logging,
                        transcript_retention_input,
                        cx,
                    ))
                    .child(Self::render_settings_prefer_message_editor_row(
                        studio,
                        prefer_message_editor,
                        cx,
                    ))
                    .child(Self::render_settings_auto_save_on_leave_row(
                        studio,
                        auto_save_on_leave,
                        cx,
                    ))
                    .when(cfg!(feature = "spellcheck"), |col| {
                        col.child(Self::render_settings_spellcheck_row(
                            studio,
                            spellcheck_enabled,
                            cx,
                        ))
                    }),
            )
            .into_any_element()
    }

    fn render_settings_profile_section(
        studio: &Entity<Self>,
        username_input: &Entity<InputState>,
        lang_select: &Entity<SelectState<SearchableVec<ProfileLanguageOption>>>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let profile_extra =
            crate::extension::active_extension(cx).render_settings_profile_extra(window, cx);
        let username_label = t(keys::SETTINGS_PROFILE_USERNAME);
        let username_desc = t(keys::SETTINGS_PROFILE_USERNAME_DESC);
        let username_tip = t(keys::TOOLTIP_SETTINGS_PROFILE_USERNAME);
        let langs_label = t(keys::SETTINGS_PROFILE_LANGUAGES);
        let langs_desc = t(keys::SETTINGS_PROFILE_LANGUAGES_DESC);
        let lang_add_tip = t(keys::TOOLTIP_SETTINGS_PROFILE_LANGUAGE_ADD);
        let selected_langs = studio.read(cx).settings.profile.languages.clone();

        let chips: Vec<AnyElement> = selected_langs
            .iter()
            .enumerate()
            .map(|(ix, tag)| {
                let tag_owned = tag.clone();
                let chip_label = format_profile_language_chip(tag);
                let remove_tip = tf(
                    keys::TOOLTIP_SETTINGS_PROFILE_LANGUAGE_REMOVE,
                    &[("language", chip_label.as_str().into())],
                );
                let studio_remove = studio.clone();
                h_flex()
                    .id(("profile-lang-chip", ix))
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .child(div().text_xs().child(chip_label))
                    .child(with_tooltip(
                        ("profile-lang-remove-tip", ix),
                        remove_tip.clone(),
                        Button::new(("profile-lang-remove-btn", ix))
                            .accessibility_id(format!(
                                "settings.general.profile.language.{tag}.remove"
                            ))
                            .accessibility_label(remove_tip)
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .on_click(move |_, window, cx| {
                                studio_remove.update(cx, |s, cx| {
                                    s.remove_profile_language(&tag_owned, window, cx);
                                });
                            }),
                    ))
                    .into_any_element()
            })
            .collect();

        v_flex()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(t(keys::SETTINGS_PROFILE_HEADING)),
            )
            .when_some(profile_extra, |col, el| col.child(el))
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
                                    .child(username_label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(username_desc),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-profile-username-wrap")
                            .w(px(210.))
                            .flex_shrink_0()
                            .tooltip(text_tooltip(username_tip))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .child(
                                Input::new(username_input)
                                    .accessibility_id("settings.general.profile.username")
                                    .aria_label(username_label)
                                    .small(),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .px_3()
                    .py_2p5()
                    .gap_2()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.25))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_4()
                            .items_center()
                            .justify_between()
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
                                            .child(langs_label),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(langs_desc),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-profile-lang-select-wrap")
                                    .w(px(210.))
                                    .flex_shrink_0()
                                    .accessibility_id("settings.general.profile.language-select")
                                    .tooltip(text_tooltip(lang_add_tip.clone()))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .child(
                                        Select::new(lang_select)
                                            .accessibility_label(lang_add_tip)
                                            .small()
                                            .placeholder(t(
                                                keys::SETTINGS_PROFILE_LANGUAGES_ADD_PLACEHOLDER,
                                            )),
                                    ),
                            ),
                    )
                    .child(if chips.is_empty() {
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::SETTINGS_PROFILE_LANGUAGES_EMPTY))
                            .into_any_element()
                    } else {
                        h_flex()
                            .flex_wrap()
                            .gap_1p5()
                            .children(chips)
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    fn render_settings_auto_translate_editor_row(
        studio: &Entity<Self>,
        auto_translate_message_editor: bool,
        cx: &App,
    ) -> AnyElement {
        let studio_for_editor_auto = studio.clone();
        let label = t(keys::SETTINGS_GENERAL_AUTO_TRANSLATE_EDITOR);
        let desc = t(keys::SETTINGS_GENERAL_AUTO_TRANSLATE_EDITOR_DESC);
        let tip = t(keys::TOOLTIP_SETTINGS_GENERAL_AUTO_TRANSLATE_EDITOR);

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
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc),
                    ),
            )
            .child(
                div()
                    .id("settings-general-auto-translate-editor-wrap")
                    .flex_shrink_0()
                    .accessibility_id("settings.general.auto-translate-message-editor")
                    .tooltip(text_tooltip(tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Switch::new("settings-general-auto-translate-editor-switch")
                            .accessibility_label(label)
                            .small()
                            .checked(auto_translate_message_editor)
                            .on_click(move |checked, _, cx| {
                                let enabled = *checked;
                                studio_for_editor_auto.update(cx, |studio, cx| {
                                    studio.set_auto_translate_message_editor(enabled, cx);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_auto_manage_loanwords_row(
        studio: &Entity<Self>,
        auto_manage_terminology_loanwords: bool,
        cx: &App,
    ) -> AnyElement {
        let studio_for_loanwords = studio.clone();
        let label = t(keys::SETTINGS_GENERAL_AUTO_MANAGE_TERMINOLOGY_LOANWORDS);
        let desc = t(keys::SETTINGS_GENERAL_AUTO_MANAGE_TERMINOLOGY_LOANWORDS_DESC);
        let tip = t(keys::TOOLTIP_SETTINGS_GENERAL_AUTO_MANAGE_TERMINOLOGY_LOANWORDS);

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
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc),
                    ),
            )
            .child(
                div()
                    .id("settings-general-auto-manage-loanwords-wrap")
                    .flex_shrink_0()
                    .accessibility_id("settings.general.auto-manage-terminology-loanwords")
                    .tooltip(text_tooltip(tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Switch::new("settings-general-auto-manage-loanwords-switch")
                            .accessibility_label(label)
                            .small()
                            .checked(auto_manage_terminology_loanwords)
                            .on_click(move |checked, _, cx| {
                                let enabled = *checked;
                                studio_for_loanwords.update(cx, |studio, cx| {
                                    studio.set_auto_manage_terminology_loanwords(enabled, cx);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_transcript_logging_section(
        studio: &Entity<Self>,
        logging_enabled: bool,
        retention_input: &Entity<InputState>,
        cx: &App,
    ) -> AnyElement {
        let studio_for_switch = studio.clone();
        let studio_for_open = studio.clone();
        let logging_label = t(keys::SETTINGS_GENERAL_AI_TRANSCRIPT_LOGGING);
        let logging_desc = t(keys::SETTINGS_GENERAL_AI_TRANSCRIPT_LOGGING_DESC);
        let logging_tip = t(keys::TOOLTIP_SETTINGS_GENERAL_AI_TRANSCRIPT_LOGGING);
        let retention_label = t(keys::SETTINGS_GENERAL_AI_TRANSCRIPT_RETENTION);
        let retention_desc = t(keys::SETTINGS_GENERAL_AI_TRANSCRIPT_RETENTION_DESC);
        let retention_tip = t(keys::TOOLTIP_SETTINGS_GENERAL_AI_TRANSCRIPT_RETENTION);
        let open_label = t(keys::SETTINGS_GENERAL_AI_TRANSCRIPT_OPEN_FOLDER);
        let open_tip = t(keys::TOOLTIP_SETTINGS_GENERAL_AI_TRANSCRIPT_OPEN_FOLDER);

        v_flex()
            .w_full()
            .px_3()
            .py_2p5()
            .gap_2p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.25))
            .child(
                h_flex()
                    .w_full()
                    .gap_4()
                    .items_center()
                    .justify_between()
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
                                    .child(logging_label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(logging_desc),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_2()
                            .child(with_tooltip(
                                "settings-general-ai-transcript-open-tip",
                                open_tip,
                                Button::new("settings-general-ai-transcript-open-btn")
                                    .accessibility_id("settings.general.ai-transcript-open-folder")
                                    .accessibility_label(open_label.clone())
                                    .xsmall()
                                    .outline()
                                    .icon(IconName::FolderOpen)
                                    .label(open_label)
                                    .on_click(move |_, _, cx| {
                                        studio_for_open.read(cx).open_ai_transcripts_folder(cx);
                                    }),
                            ))
                            .child(
                                div()
                                    .id("settings-general-ai-transcript-logging-wrap")
                                    .flex_shrink_0()
                                    .accessibility_id("settings.general.ai-transcript-logging")
                                    .tooltip(text_tooltip(logging_tip))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .child(
                                        Switch::new(
                                            "settings-general-ai-transcript-logging-switch",
                                        )
                                        .accessibility_label(logging_label)
                                        .small()
                                        .checked(logging_enabled)
                                        .on_click(
                                            move |checked, _, cx| {
                                                let enabled = *checked;
                                                studio_for_switch.update(cx, |studio, cx| {
                                                    studio.set_ai_transcript_logging(enabled, cx);
                                                });
                                            },
                                        ),
                                    ),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_4()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(retention_label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(retention_desc),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-general-ai-transcript-retention-wrap")
                            .w(px(88.))
                            .flex_shrink_0()
                            .tooltip(text_tooltip(retention_tip))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .child(
                                Input::new(retention_input)
                                    .accessibility_id(
                                        "settings.general.ai-transcript-retention-days",
                                    )
                                    .aria_label(retention_label)
                                    .small(),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_prefer_message_editor_row(
        studio: &Entity<Self>,
        prefer_message_editor: bool,
        cx: &App,
    ) -> AnyElement {
        let studio_for_switch = studio.clone();
        let label = t(keys::SETTINGS_GENERAL_PREFER_MESSAGE_EDITOR);
        let desc = t(keys::SETTINGS_GENERAL_PREFER_MESSAGE_EDITOR_DESC);
        let tip = t(keys::TOOLTIP_SETTINGS_GENERAL_PREFER_MESSAGE_EDITOR);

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
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc),
                    ),
            )
            .child(
                div()
                    .id("settings-general-prefer-message-editor-wrap")
                    .flex_shrink_0()
                    .accessibility_id("settings.general.prefer-message-editor")
                    .tooltip(text_tooltip(tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Switch::new("settings-general-prefer-message-editor-switch")
                            .accessibility_label(label)
                            .small()
                            .checked(prefer_message_editor)
                            .on_click(move |checked, _, cx| {
                                let enabled = *checked;
                                studio_for_switch.update(cx, |studio, cx| {
                                    studio.set_prefer_message_editor(enabled, cx);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_auto_save_on_leave_row(
        studio: &Entity<Self>,
        auto_save_on_leave: bool,
        cx: &App,
    ) -> AnyElement {
        let studio_for_switch = studio.clone();
        let label = t(keys::SETTINGS_AUTO_SAVE_ON_LEAVE_LABEL);
        let desc = t(keys::SETTINGS_AUTO_SAVE_ON_LEAVE_DESC);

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
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc.clone()),
                    ),
            )
            .child(
                div()
                    .id("settings-general-auto-save-on-leave-wrap")
                    .flex_shrink_0()
                    .accessibility_id("settings.general.auto-save-on-leave")
                    .tooltip(text_tooltip(desc))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Switch::new("settings-general-auto-save-on-leave-switch")
                            .accessibility_label(label)
                            .small()
                            .checked(auto_save_on_leave)
                            .on_click(move |checked, _, cx| {
                                let enabled = *checked;
                                studio_for_switch.update(cx, |studio, cx| {
                                    studio.set_auto_save_on_leave(enabled, cx);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_spellcheck_row(
        studio: &Entity<Self>,
        spellcheck_enabled: bool,
        cx: &App,
    ) -> AnyElement {
        let studio_for_spellcheck = studio.clone();
        let label = t(keys::SETTINGS_GENERAL_SPELLCHECK);
        let desc = t(keys::SETTINGS_GENERAL_SPELLCHECK_DESC);
        let tip = t(keys::TOOLTIP_SETTINGS_GENERAL_SPELLCHECK);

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
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc),
                    ),
            )
            .child(
                div()
                    .id("settings-general-spellcheck-wrap")
                    .flex_shrink_0()
                    .accessibility_id("settings.general.spellcheck")
                    .tooltip(text_tooltip(tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Switch::new("settings-general-spellcheck-switch")
                            .accessibility_label(label)
                            .small()
                            .checked(spellcheck_enabled)
                            .on_click(move |checked, _, cx| {
                                let enabled = *checked;
                                studio_for_spellcheck.update(cx, |studio, cx| {
                                    studio.set_spellcheck_enabled(enabled, cx);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_settings_appearance_tab(
        studio: &Entity<Self>,
        current_pref: ThemePreference,
        current_palette: ThemePalette,
        current_font_size: u16,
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
            .child(Self::render_settings_font_size_row(
                studio,
                current_font_size,
                cx,
            ))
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
                            .h(px(220.))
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

    fn render_settings_font_size_row(
        studio: &Entity<Self>,
        current_font_size: u16,
        cx: &App,
    ) -> AnyElement {
        let default_size = crate::settings::DEFAULT_BASE_FONT_SIZE;
        let min_size = crate::settings::MIN_BASE_FONT_SIZE;
        let max_size = crate::settings::MAX_BASE_FONT_SIZE;
        let studio_dec = studio.clone();
        let studio_inc = studio.clone();
        let studio_reset = studio.clone();
        let desc = tf(
            keys::SETTINGS_FONT_SIZE_DESC,
            &[("default", (default_size as i64).into())],
        );
        let dec_tip = t(keys::TOOLTIP_SETTINGS_FONT_SIZE_DECREASE);
        let inc_tip = t(keys::TOOLTIP_SETTINGS_FONT_SIZE_INCREASE);
        let reset_tip = tf(
            keys::TOOLTIP_SETTINGS_FONT_SIZE_RESET,
            &[("default", (default_size as i64).into())],
        );

        h_flex()
            .w_full()
            .px_3()
            .py_2()
            .gap_3()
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
                            .child(t(keys::SETTINGS_FONT_SIZE_HEADING)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .when(current_font_size != default_size, |row| {
                        row.child(with_tooltip(
                            "settings-font-size-reset-tip",
                            reset_tip.clone(),
                            Button::new("settings-font-size-reset-btn")
                                .accessibility_id("settings.appearance.font-size.reset")
                                .accessibility_label(reset_tip)
                                .xsmall()
                                .ghost()
                                .label(t(keys::SETTINGS_FONT_SIZE_RESET))
                                .on_click(move |_, window, cx| {
                                    studio_reset.update(cx, |studio, cx| {
                                        studio.apply_base_font_size(default_size, window, cx);
                                    });
                                }),
                        ))
                    })
                    .child(with_tooltip(
                        "settings-font-size-dec-tip",
                        dec_tip.clone(),
                        Button::new("settings-font-size-dec-btn")
                            .accessibility_id("settings.appearance.font-size.decrease")
                            .accessibility_label(dec_tip)
                            .xsmall()
                            .secondary()
                            .disabled(current_font_size <= min_size)
                            .label("−")
                            .on_click(move |_, window, cx| {
                                studio_dec.update(cx, |studio, cx| {
                                    let next = current_font_size.saturating_sub(1);
                                    studio.apply_base_font_size(next, window, cx);
                                });
                            }),
                    ))
                    .child(
                        div()
                            .min_w(px(46.))
                            .text_center()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(format!("{current_font_size} px")),
                    )
                    .child(with_tooltip(
                        "settings-font-size-inc-tip",
                        inc_tip.clone(),
                        Button::new("settings-font-size-inc-btn")
                            .accessibility_id("settings.appearance.font-size.increase")
                            .accessibility_label(inc_tip)
                            .xsmall()
                            .secondary()
                            .disabled(current_font_size >= max_size)
                            .label("+")
                            .on_click(move |_, window, cx| {
                                studio_inc.update(cx, |studio, cx| {
                                    let next = current_font_size.saturating_add(1);
                                    studio.apply_base_font_size(next, window, cx);
                                });
                            }),
                    )),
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

    pub(super) fn sync_local_ai_registry(&self) {
        let mut guard = self
            .local_ai_registry
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *guard = self.settings.all_local_provider_configs();
    }

    fn persist_local_provider_config(&mut self, cfg: LocalProviderConfig) {
        self.settings.set_local_provider_config(cfg);
        self.sync_local_ai_registry();
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist local AI provider settings");
        }
    }

    fn read_local_provider_draft(
        &self,
        kind: LocalProviderKind,
        cx: &App,
    ) -> Result<LocalProviderConfig, String> {
        let current = self.settings.local_provider_config(kind);
        let host = self
            .settings_local_host_inputs
            .get(&kind)
            .map(|inp| inp.read(cx).value().trim().to_string())
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| current.host.clone());
        let port_raw = self
            .settings_local_port_inputs
            .get(&kind)
            .map(|inp| inp.read(cx).value().trim().to_string())
            .unwrap_or_else(|| current.port.to_string());
        let port = port_raw
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| t(keys::SETTINGS_AI_LOCAL_INVALID_PORT))?;
        Ok(LocalProviderConfig {
            kind,
            enabled: current.enabled,
            host,
            port,
        })
    }

    pub(super) fn toggle_local_provider_enabled(
        &mut self,
        kind: LocalProviderKind,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut cfg = self
            .read_local_provider_draft(kind, cx)
            .unwrap_or_else(|_| self.settings.local_provider_config(kind));
        cfg.enabled = enabled;
        self.settings_local_error = None;
        self.persist_local_provider_config(cfg);
        self.refresh_ai_models(window, cx);
        cx.notify();
    }

    pub(super) fn save_local_provider_inputs(
        &mut self,
        kind: LocalProviderKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.read_local_provider_draft(kind, cx) {
            Ok(cfg) => {
                let was_enabled = cfg.enabled;
                self.settings_local_error = None;
                self.persist_local_provider_config(cfg);
                if was_enabled {
                    self.refresh_ai_models(window, cx);
                }
            }
            Err(err) => {
                self.settings_local_error = Some(err);
            }
        }
        cx.notify();
    }

    pub(super) fn probe_local_provider_now(
        &mut self,
        kind: LocalProviderKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cfg = match self.read_local_provider_draft(kind, cx) {
            Ok(cfg) => {
                self.settings_local_error = None;
                self.persist_local_provider_config(cfg.clone());
                cfg
            }
            Err(err) => {
                self.settings_local_error = Some(err);
                cx.notify();
                return;
            }
        };

        self.settings_local_probe_status
            .insert(kind, LocalProbeStatus::Probing);
        let client = self.ai_client.clone();
        let rt = self.tokio_rt.clone();
        cx.notify();

        let task = cx.spawn_in(window, async move |this, cx| {
            let probe_res = cx
                .background_spawn(async move { rt.block_on(probe_local_provider(&client, &cfg)) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_local_provider_probe(kind, probe_res, window, cx);
            });
        });
        self.settings_local_probe_tasks.insert(kind, task);
    }

    fn finish_local_provider_probe(
        &mut self,
        kind: LocalProviderKind,
        probe_res: Result<Vec<crate::ai::providers::ModelChoice>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_local_probe_tasks.remove(&kind);
        match probe_res {
            Ok(models) => {
                let count = models.len();
                self.settings_local_probe_status
                    .insert(kind, LocalProbeStatus::Found(count));
                let mut saved = self.settings.local_provider_config(kind);
                if count > 0 && !saved.enabled {
                    saved.enabled = true;
                    self.persist_local_provider_config(saved.clone());
                }
                if saved.enabled {
                    self.refresh_ai_models(window, cx);
                }
            }
            Err(err) => {
                self.settings_local_probe_status
                    .insert(kind, LocalProbeStatus::Error(err));
            }
        }
        cx.notify();
    }

    pub(super) fn render_settings_ai_providers_tab(
        studio: &Entity<Self>,
        search_input: &Entity<InputState>,
        cx: &App,
    ) -> AnyElement {
        let backend_err = studio
            .read(cx)
            .ai_keystore
            .backend_error()
            .map(str::to_owned);
        let save_err = studio.read(cx).settings_key_error.clone();
        let keystore_writable = studio.read(cx).ai_keystore.is_available();
        let search_entity = search_input.clone();
        let search_query = search_entity.read(cx).value().trim().to_lowercase();

        div()
            .id("settings-ai-tab-scroll")
            .max_h(px(460.))
            .overflow_y_scrollbar()
            .pr_1()
            .child(
                v_flex()
                    .gap_2p5()
                    .child(Self::render_settings_ai_prompts_row(studio, cx))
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
                    .child(Self::render_cloud_providers_section(
                        studio,
                        &search_query,
                        keystore_writable,
                        cx,
                    ))
                    .child(Self::render_local_models_section(studio, cx)),
            )
            .into_any_element()
    }

    fn render_cloud_providers_section(
        studio: &Entity<Self>,
        search_query: &str,
        keystore_writable: bool,
        cx: &App,
    ) -> AnyElement {
        let show_all = studio.read(cx).settings_show_all_providers || !search_query.is_empty();
        let providers = all_configurable_providers();
        let hidden_count = providers
            .iter()
            .filter(|p| !is_featured_provider(p.kind))
            .count();

        let mut visible_count = 0usize;
        let filtered_rows: Vec<_> = providers
            .into_iter()
            .enumerate()
            .filter(|(_, p)| show_all || is_featured_provider(p.kind))
            .filter_map(|(ix, provider)| {
                let row = Self::render_ai_provider_key_row(
                    studio,
                    ix,
                    visible_count > 0,
                    &provider,
                    search_query,
                    keystore_writable,
                    cx,
                )?;
                visible_count += 1;
                Some(row)
            })
            .collect();

        let toggle_row = if search_query.is_empty() && hidden_count > 0 {
            let expanded = studio.read(cx).settings_show_all_providers;
            let studio_toggle = studio.clone();
            let (label, tip, acc_id) = if expanded {
                (
                    t(keys::SETTINGS_AI_SHOW_LESS),
                    t(keys::TOOLTIP_SETTINGS_AI_SHOW_LESS),
                    "settings.ai.providers.show-less",
                )
            } else {
                (
                    tf(
                        keys::SETTINGS_AI_SHOW_MORE,
                        &[("count", (hidden_count as i64).into())],
                    ),
                    t(keys::TOOLTIP_SETTINGS_AI_SHOW_MORE),
                    "settings.ai.providers.show-more",
                )
            };
            Some(
                h_flex()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .px_3()
                    .py_1p5()
                    .justify_center()
                    .child(with_tooltip(
                        "settings-ai-show-more-tip",
                        tip,
                        Button::new("settings-ai-show-more-btn")
                            .accessibility_id(acc_id)
                            .accessibility_label(label.clone())
                            .link()
                            .xsmall()
                            .label(label)
                            .on_click(move |_, _, cx| {
                                studio_toggle.update(cx, |s, cx| {
                                    s.settings_show_all_providers = !s.settings_show_all_providers;
                                    cx.notify();
                                });
                            }),
                    )),
            )
        } else {
            None
        };

        div()
            .id("ai-provider-keys-scroll")
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .child(if filtered_rows.is_empty() {
                v_flex()
                    .py_6()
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
                v_flex()
                    .children(filtered_rows)
                    .when_some(toggle_row, |col, row| col.child(row))
                    .into_any_element()
            })
            .into_any_element()
    }

    fn render_local_models_section(studio: &Entity<Self>, cx: &App) -> AnyElement {
        let local_err = studio.read(cx).settings_local_error.clone();
        let configs = studio.read(cx).settings.all_local_provider_configs();
        let rows: Vec<AnyElement> = configs
            .into_iter()
            .enumerate()
            .map(|(ix, cfg)| Self::render_local_provider_row(studio, ix, ix > 0, cfg, cx))
            .collect();

        v_flex()
            .pt_1p5()
            .gap_1p5()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::SETTINGS_AI_LOCAL_HEADING)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::SETTINGS_AI_LOCAL_DESC)),
            )
            .when_some(local_err, |col, err| {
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
                        .child(err),
                )
            })
            .child(
                div()
                    .id("ai-local-providers-card")
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .child(v_flex().children(rows)),
            )
            .into_any_element()
    }

    fn render_local_provider_row(
        studio: &Entity<Self>,
        ix: usize,
        show_top_divider: bool,
        cfg: LocalProviderConfig,
        cx: &App,
    ) -> AnyElement {
        let kind = cfg.kind;
        let slug = kind.slug();
        let label = kind.display_label();
        let address = cfg.display_address();
        let is_expanded = studio.read(cx).settings_expanded_local_provider == Some(kind);
        let probe_status = studio
            .read(cx)
            .settings_local_probe_status
            .get(&kind)
            .cloned();
        let is_probing = matches!(probe_status, Some(LocalProbeStatus::Probing));

        let status_badge = match &probe_status {
            Some(LocalProbeStatus::Probing) => Tag::secondary()
                .small()
                .child(t(keys::SETTINGS_AI_LOCAL_PROBING)),
            Some(LocalProbeStatus::Found(0)) => Tag::secondary()
                .small()
                .outline()
                .child(t(keys::SETTINGS_AI_LOCAL_NO_MODELS)),
            Some(LocalProbeStatus::Found(n)) => Tag::primary().small().child(tf(
                keys::SETTINGS_AI_LOCAL_MODELS_FOUND,
                &[("count", (*n as i64).into())],
            )),
            Some(LocalProbeStatus::Error(_)) => Tag::danger()
                .small()
                .child(t(keys::SETTINGS_AI_LOCAL_UNREACHABLE)),
            None if cfg.enabled => Tag::primary()
                .small()
                .child(t(keys::SETTINGS_AI_LOCAL_ENABLED)),
            None => Tag::secondary()
                .small()
                .child(t(keys::SETTINGS_AI_LOCAL_DISABLED)),
        };

        let probe_error_detail = match &probe_status {
            Some(LocalProbeStatus::Error(err)) => Some(err.clone()),
            _ => None,
        };

        let studio_toggle = studio.clone();
        let studio_probe = studio.clone();
        let toggle_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_LOCAL_TOGGLE,
            &[("provider", label.into())],
        );
        let probe_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_LOCAL_PROBE,
            &[
                ("provider", label.into()),
                ("address", address.as_str().into()),
            ],
        );

        let editor_row = is_expanded.then(|| Self::render_local_provider_editor(studio, &cfg, cx));

        v_flex()
            .id(("ai-local-provider-row", ix))
            .when(show_top_divider, |row| {
                row.border_t_1().border_color(cx.theme().border)
            })
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .hover(|s| s.bg(cx.theme().list_hover))
                    .child(
                        h_flex()
                            .id(("ai-local-provider-header", ix))
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .accessibility_id(format!("settings.ai.local.{slug}.toggle"))
                            .aria_label(label)
                            .tooltip(text_tooltip(toggle_tip))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .on_click(move |_, _, cx| {
                                studio_toggle.update(cx, |s, cx| {
                                    s.settings_expanded_local_provider =
                                        if s.settings_expanded_local_provider == Some(kind) {
                                            None
                                        } else {
                                            Some(kind)
                                        };
                                    s.settings_local_error = None;
                                    cx.notify();
                                });
                            })
                            .child(div().text_xs().font_semibold().child(label))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(address),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .child(status_badge)
                            .child(with_tooltip(
                                ("ai-local-probe-tip", ix),
                                probe_tip,
                                Button::new(("ai-local-probe-btn", ix))
                                    .accessibility_id(format!("settings.ai.local.{slug}.probe"))
                                    .accessibility_label(format!(
                                        "{} {}",
                                        t(keys::SETTINGS_AI_LOCAL_PROBE),
                                        label
                                    ))
                                    .outline()
                                    .xsmall()
                                    .disabled(is_probing)
                                    .label(if is_probing {
                                        t(keys::SETTINGS_AI_LOCAL_PROBING)
                                    } else {
                                        t(keys::SETTINGS_AI_LOCAL_PROBE)
                                    })
                                    .on_click(move |_, window, cx| {
                                        studio_probe.update(cx, |s, cx| {
                                            s.probe_local_provider_now(kind, window, cx);
                                        });
                                    }),
                            )),
                    ),
            )
            .when_some(probe_error_detail, |col, err| {
                col.child(
                    div()
                        .px_3()
                        .pb_1p5()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(err),
                )
            })
            .when_some(editor_row, |col, editor| col.child(editor))
            .into_any_element()
    }

    fn render_local_provider_editor(
        studio: &Entity<Self>,
        cfg: &LocalProviderConfig,
        cx: &App,
    ) -> AnyElement {
        let kind = cfg.kind;
        let slug = kind.slug();
        let label = kind.display_label();
        let Some(host_input) = studio
            .read(cx)
            .settings_local_host_inputs
            .get(&kind)
            .cloned()
        else {
            return div().into_any_element();
        };
        let Some(port_input) = studio
            .read(cx)
            .settings_local_port_inputs
            .get(&kind)
            .cloned()
        else {
            return div().into_any_element();
        };

        let studio_enable = studio.clone();
        let studio_save = studio.clone();
        let enable_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_LOCAL_ENABLE,
            &[("provider", label.into())],
        );
        let host_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_LOCAL_HOST,
            &[("provider", label.into())],
        );
        let port_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_LOCAL_PORT,
            &[("provider", label.into())],
        );
        let save_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_LOCAL_SAVE,
            &[("provider", label.into())],
        );

        h_flex()
            .px_3()
            .pb_2p5()
            .pt_0p5()
            .items_center()
            .gap_2()
            .child(
                h_flex()
                    .id(format!("ai-local-enable-wrap-{slug}"))
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .accessibility_id(format!("settings.ai.local.{slug}.enabled"))
                    .tooltip(text_tooltip(enable_tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Switch::new(format!("ai-local-enable-switch-{slug}"))
                            .accessibility_label(format!(
                                "{} {}",
                                t(keys::SETTINGS_AI_LOCAL_ENABLE),
                                label
                            ))
                            .small()
                            .checked(cfg.enabled)
                            .on_click(move |checked, window, cx| {
                                let enabled = *checked;
                                studio_enable.update(cx, |s, cx| {
                                    s.toggle_local_provider_enabled(kind, enabled, window, cx);
                                });
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::SETTINGS_AI_LOCAL_ENABLE)),
                    ),
            )
            .child(
                div()
                    .id(format!("ai-local-host-wrap-{slug}"))
                    .flex_1()
                    .min_w_0()
                    .tooltip(text_tooltip(host_tip.clone()))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Input::new(&host_input)
                            .accessibility_id(format!("settings.ai.local.{slug}.host"))
                            .aria_label(host_tip)
                            .small(),
                    ),
            )
            .child(
                div()
                    .id(format!("ai-local-port-wrap-{slug}"))
                    .w(px(76.))
                    .flex_shrink_0()
                    .tooltip(text_tooltip(port_tip.clone()))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Input::new(&port_input)
                            .accessibility_id(format!("settings.ai.local.{slug}.port"))
                            .aria_label(port_tip)
                            .small(),
                    ),
            )
            .child(with_tooltip(
                format!("ai-local-save-tip-{slug}"),
                save_tip,
                Button::new(format!("ai-local-save-btn-{slug}"))
                    .accessibility_id(format!("settings.ai.local.{slug}.save"))
                    .small()
                    .primary()
                    .label(t(keys::SETTINGS_AI_KEY_SAVE))
                    .on_click(move |_, window, cx| {
                        studio_save.update(cx, |s, cx| {
                            s.save_local_provider_inputs(kind, window, cx);
                        });
                    }),
            ))
            .into_any_element()
    }
}
