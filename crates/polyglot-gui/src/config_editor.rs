//! Visual GUI editor for `polyglot.toml` project metadata and build targets.

use crate::i18n::{keys, source_format_label, t, target_format_label, tf};
use crate::{text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use polyglot_core::{
    AndroidPluralStyle, PolyglotConfigDraft, SUPPORTED_LOCALES, SourceFormat, TargetConfig,
    TargetFormat, find_supported_locale,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Events emitted by [`ConfigEditorView`] back to `PolyglotStudio`.
#[derive(Debug, Clone)]
pub enum ConfigEditorEvent {
    /// User updated metadata or targets; host should persist `polyglot.toml`, reload, and compile.
    Changed {
        config_path: PathBuf,
        draft: PolyglotConfigDraft,
    },
    /// User clicked "Edit TOML Source" from a parse-error banner.
    SwitchToToml,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LocaleOption {
    tag: SharedString,
    english_name: SharedString,
    native_name: SharedString,
}

impl LocaleOption {
    fn from_tag(tag: &str) -> Self {
        if let Some(info) = find_supported_locale(tag) {
            Self {
                tag: SharedString::from(info.tag),
                english_name: SharedString::from(info.english_name),
                native_name: SharedString::from(info.native_name),
            }
        } else {
            Self {
                tag: SharedString::from(tag.to_string()),
                english_name: SharedString::from(tag.to_string()),
                native_name: SharedString::new_static(""),
            }
        }
    }
}

impl SelectItem for LocaleOption {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        if self.english_name == self.tag {
            self.tag.clone()
        } else {
            SharedString::from(format!("{} ({})", self.english_name, self.tag))
        }
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .truncate()
                    .text_color(cx.theme().foreground)
                    .child(self.title()),
            )
            .when(
                !self.native_name.is_empty() && self.native_name != self.english_name,
                |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.native_name.clone()),
                    )
                },
            )
    }

    fn value(&self) -> &Self::Value {
        &self.tag
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        self.tag.to_lowercase().contains(&q)
            || self.english_name.to_lowercase().contains(&q)
            || self.native_name.to_lowercase().contains(&q)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TargetFormatOption {
    format: TargetFormat,
    label: SharedString,
}

impl SelectItem for TargetFormatOption {
    type Value = TargetFormat;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.format
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        self.label.to_lowercase().contains(&q)
            || self.format.default_id().to_lowercase().contains(&q)
    }
}

struct TargetRowWidgets {
    id_input: Entity<InputState>,
    output_input: Entity<InputState>,
    format_select: Entity<SelectState<SearchableVec<TargetFormatOption>>>,
    _subscriptions: Vec<Subscription>,
}

/// Interactive visual editor for `polyglot.toml` metadata, locales, and targets.
pub struct ConfigEditorView {
    config_path: Option<PathBuf>,
    draft: Option<PolyglotConfigDraft>,
    parse_error: Option<String>,
    validation_error: Option<String>,
    readonly: bool,
    suppress_events: bool,
    name_input: Entity<InputState>,
    source_dir_input: Entity<InputState>,
    include_input: Entity<InputState>,
    source_locale_select: Entity<SelectState<SearchableVec<LocaleOption>>>,
    add_locale_select: Entity<SelectState<SearchableVec<LocaleOption>>>,
    target_rows: Vec<TargetRowWidgets>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ConfigEditorEvent> for ConfigEditorView {}

impl ConfigEditorView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::CONFIG_EDITOR_FIELD_NAME_PLACEHOLDER))
        });
        let source_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t(keys::CONFIG_EDITOR_FIELD_SOURCE_DIR_PLACEHOLDER))
        });
        let include_input = cx.new(|cx| InputState::new(window, cx));

        let locale_options = build_locale_options(None);
        let source_locale_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(locale_options.clone()), None, window, cx)
                .searchable(true)
        });
        let add_locale_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(locale_options), None, window, cx).searchable(true)
        });

        let sub_name = cx.subscribe_in(&name_input, window, Self::on_name_input_event);
        let sub_src_dir =
            cx.subscribe_in(&source_dir_input, window, Self::on_source_dir_input_event);
        let sub_include = cx.subscribe_in(&include_input, window, Self::on_include_input_event);
        let sub_src_loc = cx.subscribe_in(
            &source_locale_select,
            window,
            Self::on_source_locale_select_event,
        );
        let sub_add_loc =
            cx.subscribe_in(&add_locale_select, window, Self::on_add_locale_select_event);

        Self {
            config_path: None,
            draft: None,
            parse_error: None,
            validation_error: None,
            readonly: false,
            suppress_events: false,
            name_input,
            source_dir_input,
            include_input,
            source_locale_select,
            add_locale_select,
            target_rows: Vec::new(),
            _subscriptions: vec![sub_name, sub_src_dir, sub_include, sub_src_loc, sub_add_loc],
        }
    }

    /// Sets whether controls should be disabled (e.g. while an AI assistant turn is active).
    pub fn set_readonly(&mut self, readonly: bool, cx: &mut Context<Self>) {
        if self.readonly != readonly {
            self.readonly = readonly;
            cx.notify();
        }
    }

    /// Loads `config_path` from disk and synchronizes all form controls.
    pub fn load_from_path(
        &mut self,
        config_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config_path = Some(config_path.to_path_buf());
        match PolyglotConfigDraft::load(config_path) {
            Ok(draft) => {
                self.parse_error = None;
                self.validation_error = validate_draft_warning(&draft);
                self.sync_widgets_from_draft(&draft, window, cx);
                self.draft = Some(draft);
            }
            Err(err) => {
                self.draft = None;
                self.target_rows.clear();
                self.validation_error = None;
                self.parse_error = Some(err.to_string());
            }
        }
        cx.notify();
    }

    fn sync_widgets_from_draft(
        &mut self,
        draft: &PolyglotConfigDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.suppress_events = true;

        let name = draft.project.name.clone();
        self.name_input.update(cx, |inp, cx| {
            inp.set_value(name, window, cx);
        });

        let src_dir = draft.project.source_dir.to_string_lossy().into_owned();
        self.source_dir_input.update(cx, |inp, cx| {
            inp.set_value(src_dir, window, cx);
        });

        let include_str = draft.project.include.join(", ");
        let default_globs = draft
            .project
            .source_format
            .map(|f| f.default_include().join(", "))
            .unwrap_or_else(|| "**/*.mf2 / **/*.ftl".to_string());
        let include_ph = tf(
            keys::CONFIG_EDITOR_FIELD_INCLUDE_PLACEHOLDER,
            &[("default", default_globs.into())],
        );
        self.include_input.update(cx, |inp, cx| {
            inp.set_placeholder(include_ph, window, cx);
            inp.set_value(include_str, window, cx);
        });

        let src_loc_options = build_locale_options(draft.project.source_locale.as_deref());
        let selected_src = draft
            .project
            .source_locale
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| SharedString::from(s.to_string()));
        self.source_locale_select.update(cx, |sel, cx| {
            sel.set_items(SearchableVec::new(src_loc_options), window, cx);
            if let Some(ref val) = selected_src {
                sel.set_selected_value(val, window, cx);
            } else {
                sel.set_selected_index(None, window, cx);
            }
        });

        let add_loc_options = build_add_locale_options(draft);
        self.add_locale_select.update(cx, |sel, cx| {
            sel.set_items(SearchableVec::new(add_loc_options), window, cx);
            sel.set_selected_index(None, window, cx);
        });

        self.rebuild_target_rows(&draft.targets, window, cx);
        self.suppress_events = false;
    }

    fn rebuild_target_rows(
        &mut self,
        targets: &[TargetConfig],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.target_rows.clear();
        let format_options = build_target_format_options();

        for (ix, target) in targets.iter().enumerate() {
            let id_val = target.id.clone();
            let output_val = target.output.to_string_lossy().into_owned();
            let format_val = target.format;

            let id_input = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(id_val, window, cx);
                state
            });
            let output_input = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(output_val, window, cx);
                state
            });
            let format_select = cx.new(|cx| {
                let mut sel =
                    SelectState::new(SearchableVec::new(format_options.clone()), None, window, cx)
                        .searchable(true);
                sel.set_selected_value(&format_val, window, cx);
                sel
            });

            let sub_id = Self::subscribe_target_id(&id_input, ix, window, cx);
            let sub_out = Self::subscribe_target_output(&output_input, ix, window, cx);
            let sub_fmt = Self::subscribe_target_format(
                &format_select,
                id_input.clone(),
                output_input.clone(),
                ix,
                window,
                cx,
            );

            self.target_rows.push(TargetRowWidgets {
                id_input,
                output_input,
                format_select,
                _subscriptions: vec![sub_id, sub_out, sub_fmt],
            });
        }
    }

    fn emit_changed(&mut self, cx: &mut Context<Self>) {
        if let (Some(path), Some(draft)) = (self.config_path.clone(), self.draft.clone()) {
            self.validation_error = validate_draft_warning(&draft);
            cx.emit(ConfigEditorEvent::Changed {
                config_path: path,
                draft,
            });
            cx.notify();
        }
    }

    fn on_name_input_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) || self.suppress_events || self.readonly {
            return;
        }
        let val = state.read(cx).value().to_string();
        if let Some(draft) = self.draft.as_mut() {
            if draft.project.name == val {
                return;
            }
            draft.project.name = val;
            self.emit_changed(cx);
        }
    }

    fn on_source_dir_input_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) || self.suppress_events || self.readonly {
            return;
        }
        let val = state.read(cx).value().to_string();
        if let Some(draft) = self.draft.as_mut() {
            let trimmed = val.trim();
            let next_dir = if trimmed.is_empty() {
                PathBuf::from("locales")
            } else {
                PathBuf::from(trimmed)
            };
            if draft.project.source_dir == next_dir {
                return;
            }
            draft.project.source_dir = next_dir;
            self.emit_changed(cx);
        }
    }

    fn on_include_input_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) || self.suppress_events || self.readonly {
            return;
        }
        let val = state.read(cx).value().to_string();
        if let Some(draft) = self.draft.as_mut() {
            let next_include: Vec<String> = val
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            if draft.project.include == next_include {
                return;
            }
            draft.project.include = next_include;
            self.emit_changed(cx);
        }
    }

    fn on_source_locale_select_event(
        &mut self,
        _state: &Entity<SelectState<SearchableVec<LocaleOption>>>,
        event: &SelectEvent<SearchableVec<LocaleOption>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_events || self.readonly {
            return;
        }
        let SelectEvent::Confirm(Some(tag)) = event else {
            return;
        };
        let tag_str = tag.to_string();
        if let Some(draft) = self.draft.as_mut() {
            if draft.project.source_locale.as_deref() == Some(tag_str.as_str()) {
                return;
            }
            draft.project.source_locale = Some(tag_str.clone());
            if !draft
                .project
                .locales
                .iter()
                .any(|l| l.eq_ignore_ascii_case(&tag_str))
            {
                draft.project.locales.insert(0, tag_str);
            }
            let updated_add_opts = build_add_locale_options(draft);
            self.suppress_events = true;
            self.add_locale_select.update(cx, |sel, cx| {
                sel.set_items(SearchableVec::new(updated_add_opts), window, cx);
                sel.set_selected_index(None, window, cx);
            });
            self.suppress_events = false;
            self.emit_changed(cx);
        }
    }

    fn on_add_locale_select_event(
        &mut self,
        _state: &Entity<SelectState<SearchableVec<LocaleOption>>>,
        event: &SelectEvent<SearchableVec<LocaleOption>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_events || self.readonly {
            return;
        }
        let SelectEvent::Confirm(Some(tag)) = event else {
            return;
        };
        let tag_str = tag.to_string();
        if let Some(draft) = self.draft.as_mut() {
            if draft
                .project
                .locales
                .iter()
                .any(|l| l.eq_ignore_ascii_case(&tag_str))
            {
                return;
            }
            draft.project.locales.push(tag_str);
            let updated_add_opts = build_add_locale_options(draft);
            self.suppress_events = true;
            self.add_locale_select.update(cx, |sel, cx| {
                sel.set_items(SearchableVec::new(updated_add_opts), window, cx);
                sel.set_selected_index(None, window, cx);
            });
            self.suppress_events = false;
            self.emit_changed(cx);
        }
    }

    fn select_source_format(
        &mut self,
        format: SourceFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        if let Some(draft) = self.draft.as_mut() {
            if draft.project.source_format == Some(format) {
                return;
            }
            draft.project.source_format = Some(format);
            let ph = tf(
                keys::CONFIG_EDITOR_FIELD_INCLUDE_PLACEHOLDER,
                &[("default", format.default_include().join(", ").into())],
            );
            self.include_input.update(cx, |inp, cx| {
                inp.set_placeholder(ph, window, cx);
            });
            self.emit_changed(cx);
        }
    }

    fn subscribe_target_id(
        id_input: &Entity<InputState>,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(id_input, window, move |this, state, event, _w, cx| {
            if !matches!(event, InputEvent::Change) || this.suppress_events || this.readonly {
                return;
            }
            let val = state.read(cx).value().to_string();
            let Some(t) = this.draft.as_mut().and_then(|d| d.targets.get_mut(ix)) else {
                return;
            };
            if t.id != val {
                t.id = val;
                this.emit_changed(cx);
            }
        })
    }

    fn subscribe_target_output(
        output_input: &Entity<InputState>,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(output_input, window, move |this, state, event, _w, cx| {
            if !matches!(event, InputEvent::Change) || this.suppress_events || this.readonly {
                return;
            }
            let next = PathBuf::from(state.read(cx).value().to_string());
            let Some(t) = this.draft.as_mut().and_then(|d| d.targets.get_mut(ix)) else {
                return;
            };
            if t.output != next {
                t.output = next;
                this.emit_changed(cx);
            }
        })
    }

    fn subscribe_target_format(
        format_select: &Entity<SelectState<SearchableVec<TargetFormatOption>>>,
        id_input: Entity<InputState>,
        output_input: Entity<InputState>,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            format_select,
            window,
            move |this, _state, event: &SelectEvent<SearchableVec<TargetFormatOption>>, w, cx| {
                this.handle_target_format_change(ix, event, &id_input, &output_input, w, cx);
            },
        )
    }

    fn handle_target_format_change(
        &mut self,
        ix: usize,
        event: &SelectEvent<SearchableVec<TargetFormatOption>>,
        id_input: &Entity<InputState>,
        output_input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_events || self.readonly {
            return;
        }
        let SelectEvent::Confirm(Some(new_fmt)) = event else {
            return;
        };
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        let Some(old_fmt) = draft.targets.get(ix).map(|t| t.format) else {
            return;
        };
        if old_fmt == *new_fmt {
            return;
        }

        let existing_ids: HashSet<String> = draft
            .targets
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != ix)
            .map(|(_, t)| t.id.clone())
            .collect();
        let next_id = unique_target_id(new_fmt.default_id(), &existing_ids);
        let next_output = new_fmt.default_output();

        let (updated_id, updated_out) =
            update_target_defaults_for_format(draft, ix, old_fmt, *new_fmt, next_id, next_output);

        self.suppress_events = true;
        if let Some(id_str) = updated_id {
            id_input.update(cx, |inp, cx| inp.set_value(id_str, window, cx));
        }
        if let Some(out_str) = updated_out {
            output_input.update(cx, |inp, cx| inp.set_value(out_str, window, cx));
        }
        self.suppress_events = false;
        self.emit_changed(cx);
    }

    fn render_remove_locale_button(
        &self,
        ix: usize,
        loc_owned: String,
        rm_tip: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        with_tooltip(
            ("rm-locale-tip", ix),
            rm_tip.clone(),
            Button::new(("rm-locale-btn", ix))
                .accessibility_id(format!("config.project.locale.{}.remove", loc_owned))
                .accessibility_label(rm_tip)
                .xsmall()
                .ghost()
                .icon(IconName::X)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.remove_locale(&loc_owned, window, cx);
                })),
        )
    }

    fn on_plural_style_click(
        view: Entity<Self>,
        ix: usize,
    ) -> impl Fn(&usize, &mut Window, &mut App) + 'static {
        move |sel_ix, _, cx| {
            let style = if *sel_ix == 1 {
                AndroidPluralStyle::PluralsXml
            } else {
                AndroidPluralStyle::Icu
            };
            view.update(cx, |this, cx| {
                this.set_target_plural_style(ix, style, cx);
            });
        }
    }

    fn remove_locale(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        if let Some(draft) = self.draft.as_mut() {
            if draft
                .project
                .source_locale
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(tag))
            {
                return;
            }
            draft
                .project
                .locales
                .retain(|l| !l.eq_ignore_ascii_case(tag));
            let updated_add_opts = build_add_locale_options(draft);
            self.suppress_events = true;
            self.add_locale_select.update(cx, |sel, cx| {
                sel.set_items(SearchableVec::new(updated_add_opts), window, cx);
                sel.set_selected_index(None, window, cx);
            });
            self.suppress_events = false;
            self.emit_changed(cx);
        }
    }

    fn set_strict(&mut self, strict: bool, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        if let Some(draft) = self.draft.as_mut() {
            draft.project.strict = strict;
            self.emit_changed(cx);
        }
    }

    fn add_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        let used_formats: HashSet<TargetFormat> = draft.targets.iter().map(|t| t.format).collect();
        let next_format = TargetFormat::ALL
            .iter()
            .copied()
            .find(|f| !used_formats.contains(f))
            .unwrap_or(TargetFormat::AppleXcstrings);
        let existing_ids: HashSet<String> = draft.targets.iter().map(|t| t.id.clone()).collect();
        let id = unique_target_id(next_format.default_id(), &existing_ids);

        draft.targets.push(TargetConfig {
            id,
            format: next_format,
            output: next_format.default_output(),
            plural_style: AndroidPluralStyle::default(),
            plist_format: Default::default(),
            include_comments: true,
        });
        let targets_clone = draft.targets.clone();
        self.suppress_events = true;
        self.rebuild_target_rows(&targets_clone, window, cx);
        self.suppress_events = false;
        self.emit_changed(cx);
    }

    fn remove_target(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        if ix >= draft.targets.len() {
            return;
        }
        draft.targets.remove(ix);
        let targets_clone = draft.targets.clone();
        self.suppress_events = true;
        self.rebuild_target_rows(&targets_clone, window, cx);
        self.suppress_events = false;
        self.emit_changed(cx);
    }

    fn set_target_include_comments(&mut self, ix: usize, enabled: bool, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        if let Some(draft) = self.draft.as_mut()
            && let Some(t) = draft.targets.get_mut(ix)
        {
            t.include_comments = enabled;
            self.emit_changed(cx);
        }
    }

    fn set_target_plural_style(
        &mut self,
        ix: usize,
        style: AndroidPluralStyle,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        if let Some(draft) = self.draft.as_mut()
            && let Some(t) = draft.targets.get_mut(ix)
        {
            t.plural_style = style;
            self.emit_changed(cx);
        }
    }
}

impl Render for ConfigEditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(err) = self.parse_error.clone() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .p_6()
                .bg(cx.theme().background)
                .child(
                    v_flex()
                        .max_w(px(520.))
                        .gap_3()
                        .p_4()
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.45))
                        .bg(cx.theme().danger.opacity(0.08))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Icon::new(IconName::CircleAlert)
                                        .size_4()
                                        .text_color(cx.theme().danger),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .text_color(cx.theme().foreground)
                                        .child(t(keys::CONFIG_EDITOR_TITLE)),
                                ),
                        )
                        .child(div().text_xs().text_color(cx.theme().foreground).child(tf(
                            keys::CONFIG_EDITOR_PARSE_ERROR,
                            &[("error", err.into())],
                        )))
                        .child(
                            h_flex().child(with_tooltip(
                                "config-parse-err-switch-toml-tip",
                                t(keys::TOOLTIP_CONFIG_SWITCH_TOML),
                                Button::new("config-parse-err-switch-toml")
                                    .accessibility_id("config.parse-error.switch-toml")
                                    .small()
                                    .primary()
                                    .icon(IconName::FileCode)
                                    .label(t(keys::CONFIG_EDITOR_SWITCH_TO_TOML_BTN))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(ConfigEditorEvent::SwitchToToml);
                                    })),
                            )),
                        ),
                )
                .into_any_element();
        }

        let Some(draft) = self.draft.clone() else {
            return div()
                .size_full()
                .bg(cx.theme().background)
                .into_any_element();
        };

        let readonly = self.readonly;
        let needs_setup = draft.project.source_format.is_none()
            || draft
                .project
                .source_locale
                .as_deref()
                .is_none_or(|s| s.trim().is_empty());
        let selected_format = draft.project.source_format;
        let source_locale = draft.project.source_locale.clone();
        let target_locales: Vec<String> = draft.project.locales.clone();
        let strict = draft.project.strict;
        let targets = draft.targets.clone();

        div()
            .id("config-gui-editor-scroll")
            .size_full()
            .overflow_y_scrollbar()
            .bg(cx.theme().background)
            .p_5()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(760.))
                    .gap_6()
                    // Header
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(t(keys::CONFIG_EDITOR_TITLE)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::CONFIG_EDITOR_SUBTITLE)),
                            ),
                    )
                    // Setup banner when format or source language has not yet been selected
                    .when(needs_setup, |col| {
                        col.child(
                            h_flex()
                                .px_3()
                                .py_2()
                                .gap_2()
                                .items_center()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().primary.opacity(0.4))
                                .bg(cx.theme().primary.opacity(0.10))
                                .child(
                                    Icon::new(IconName::Info)
                                        .size_4()
                                        .text_color(cx.theme().primary),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().foreground)
                                        .child(t(keys::CONFIG_EDITOR_SETUP_BANNER)),
                                ),
                        )
                    })
                    // Validation warning (e.g. duplicate target ID)
                    .when_some(self.validation_error.clone(), |col, err| {
                        col.child(
                            h_flex()
                                .px_3()
                                .py_2()
                                .gap_2()
                                .items_center()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().warning.opacity(0.45))
                                .bg(cx.theme().warning.opacity(0.10))
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .size_4()
                                        .text_color(cx.theme().warning),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().foreground)
                                        .child(err),
                                ),
                        )
                    })
                    // Project Metadata section
                    .child(
                        v_flex()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(t(keys::CONFIG_EDITOR_SECTION_PROJECT)),
                            )
                            // Project Name
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(field_label(t(keys::CONFIG_EDITOR_FIELD_NAME), cx))
                                    .child(
                                        div()
                                            .id("cfg-project-name-wrap")
                                            .tooltip(text_tooltip(t(
                                                keys::TOOLTIP_CONFIG_PROJECT_NAME,
                                            ))).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                            .child(
                                                Input::new(&self.name_input)
                                                    .accessibility_id("config.project.name")
                                                    .aria_label(t(keys::CONFIG_EDITOR_FIELD_NAME))
                                                    .small()
                                                    .disabled(readonly),
                                            ),
                                    ),
                            )
                            // Source Format (explicit choice; unselected on a brand-new project)
                            .child(
                                v_flex()
                                    .gap_1p5()
                                    .child(field_label(t(keys::CONFIG_EDITOR_FIELD_FORMAT), cx))
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .child(self.render_format_card(
                                                "cfg-fmt-mf2",
                                                "config.project.format.mf2",
                                                SourceFormat::IcuV2,
                                                selected_format == Some(SourceFormat::IcuV2),
                                                t(keys::CONFIG_EDITOR_FIELD_FORMAT_MF2_DESC),
                                                t(keys::TOOLTIP_CONFIG_FORMAT_MF2),
                                                readonly,
                                                cx,
                                            ))
                                            .child(self.render_format_card(
                                                "cfg-fmt-fluent",
                                                "config.project.format.fluent",
                                                SourceFormat::Fluent,
                                                selected_format == Some(SourceFormat::Fluent),
                                                t(keys::CONFIG_EDITOR_FIELD_FORMAT_FTL_DESC),
                                                t(keys::TOOLTIP_CONFIG_FORMAT_FLUENT),
                                                readonly,
                                                cx,
                                            )),
                                    )
                                    .when(selected_format.is_none(), |col| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(t(
                                                    keys::CONFIG_EDITOR_FIELD_FORMAT_UNSELECTED,
                                                )),
                                        )
                                    }),
                            )
                            // Source Language (BCP 47 searchable select)
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(field_label(
                                        t(keys::CONFIG_EDITOR_FIELD_SOURCE_LOCALE),
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .id("cfg-source-locale-wrap")
                                            .accessibility_id("config.project.source-locale")
                                            .tooltip(text_tooltip(t(
                                                keys::TOOLTIP_CONFIG_SOURCE_LOCALE,
                                            ))).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                            .child(
                                                Select::new(&self.source_locale_select)
                                                    .accessibility_label(t(
                                                        keys::CONFIG_EDITOR_FIELD_SOURCE_LOCALE,
                                                    ))
                                                    .small()
                                                    .disabled(readonly)
                                                    .placeholder(t(
                                                        keys::CONFIG_EDITOR_FIELD_SOURCE_LOCALE_PLACEHOLDER,
                                                    ))
                                                    .search_placeholder(t(
                                                        keys::CONFIG_EDITOR_FIELD_SOURCE_LOCALE_SEARCH,
                                                    ))
                                                    .menu_max_h(px(280.))
                                                    .w_full(),
                                            ),
                                    ),
                            )
                            // Target Locales chips + Add Target Language select
                            .child(
                                v_flex()
                                    .gap_1p5()
                                    .child(field_label(t(keys::CONFIG_EDITOR_FIELD_LOCALES), cx))
                                    .child(if target_locales.is_empty() {
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(t(keys::CONFIG_EDITOR_FIELD_LOCALES_EMPTY))
                                            .into_any_element()
                                    } else {
                                        h_flex()
                                            .flex_wrap()
                                            .gap_1p5()
                                            .children(target_locales.iter().enumerate().map(
                                                |(ix, loc)| {
                                                    let is_source = source_locale
                                                        .as_deref()
                                                        .is_some_and(|s| s.eq_ignore_ascii_case(loc));
                                                    let loc_owned = loc.clone();
                                                    let label = if let Some(info) =
                                                        find_supported_locale(loc)
                                                    {
                                                        format!("{} ({})", info.english_name, loc)
                                                    } else {
                                                        loc.clone()
                                                    };

                                                    h_flex()
                                                        .id(("cfg-locale-chip", ix))
                                                        .items_center()
                                                        .gap_1()
                                                        .px_2()
                                                        .py_0p5()
                                                        .rounded(cx.theme().radius)
                                                        .border_1()
                                                        .border_color(if is_source {
                                                            cx.theme().primary.opacity(0.45)
                                                        } else {
                                                            cx.theme().border
                                                        })
                                                        .bg(if is_source {
                                                            cx.theme().primary.opacity(0.12)
                                                        } else {
                                                            cx.theme().background
                                                        })
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(cx.theme().foreground)
                                                                .child(if is_source {
                                                                    tf(
                                                                        keys::TREE_LOCALE_SOURCE,
                                                                        &[("locale", label.into())],
                                                                    )
                                                                } else {
                                                                    label
                                                                }),
                                                        )
                                                        .when(!is_source && !readonly, |chip| {
                                                            let rm_tip = tf(
                                                                keys::TOOLTIP_CONFIG_REMOVE_LOCALE,
                                                                &[("locale", loc_owned.as_str().into())],
                                                            );
                                                            chip.child(self.render_remove_locale_button(
                                                                ix,
                                                                loc_owned,
                                                                rm_tip,
                                                                cx,
                                                            ))
                                                        })
                                                },
                                            ))
                                            .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .id("cfg-add-locale-wrap")
                                            .accessibility_id("config.project.add-locale")
                                            .tooltip(text_tooltip(t(
                                                keys::TOOLTIP_CONFIG_ADD_LOCALE,
                                            ))).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                            .child(
                                                Select::new(&self.add_locale_select)
                                                    .accessibility_label(t(
                                                        keys::CONFIG_EDITOR_FIELD_ADD_LOCALE_PLACEHOLDER,
                                                    ))
                                                    .small()
                                                    .disabled(readonly)
                                                    .placeholder(t(
                                                        keys::CONFIG_EDITOR_FIELD_ADD_LOCALE_PLACEHOLDER,
                                                    ))
                                                    .search_placeholder(t(
                                                        keys::CONFIG_EDITOR_FIELD_SOURCE_LOCALE_SEARCH,
                                                    ))
                                                    .menu_max_h(px(280.))
                                                    .w_full(),
                                            ),
                                    ),
                            )
                            // Source Directory & Include Globs row
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_1()
                                            .child(field_label(
                                                t(keys::CONFIG_EDITOR_FIELD_SOURCE_DIR),
                                                cx,
                                            ))
                                            .child(
                                                div()
                                                    .id("cfg-source-dir-wrap")
                                                    .tooltip(text_tooltip(t(
                                                        keys::TOOLTIP_CONFIG_SOURCE_DIR,
                                                    ))).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                    .child(
                                                        Input::new(&self.source_dir_input)
                                                            .accessibility_id(
                                                                "config.project.source-dir",
                                                            )
                                                            .aria_label(t(
                                                                keys::CONFIG_EDITOR_FIELD_SOURCE_DIR,
                                                            ))
                                                            .small()
                                                            .disabled(readonly),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_1()
                                            .child(field_label(
                                                t(keys::CONFIG_EDITOR_FIELD_INCLUDE),
                                                cx,
                                            ))
                                            .child(
                                                div()
                                                    .id("cfg-include-wrap")
                                                    .tooltip(text_tooltip(t(
                                                        keys::TOOLTIP_CONFIG_INCLUDE,
                                                    ))).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                    .child(
                                                        Input::new(&self.include_input)
                                                            .accessibility_id(
                                                                "config.project.include",
                                                            )
                                                            .aria_label(t(
                                                                keys::CONFIG_EDITOR_FIELD_INCLUDE,
                                                            ))
                                                            .small()
                                                            .disabled(readonly),
                                                    ),
                                            ),
                                    ),
                            )
                            // Strict Mode switch
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .pt_1()
                                    .child(
                                        v_flex()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_medium()
                                                    .text_color(cx.theme().foreground)
                                                    .child(t(keys::CONFIG_EDITOR_FIELD_STRICT)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(t(
                                                        keys::CONFIG_EDITOR_FIELD_STRICT_DESC,
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("cfg-strict-switch-wrap")
                                            .accessibility_id("config.project.strict")
                                            .tooltip(text_tooltip(t(keys::TOOLTIP_CONFIG_STRICT)))
                                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                            .child(
                                                Switch::new("cfg-strict-switch")
                                                    .accessibility_label(t(
                                                        keys::CONFIG_EDITOR_FIELD_STRICT,
                                                    ))
                                                    .small()
                                                    .checked(strict)
                                                    .disabled(readonly)
                                                    .on_click(cx.listener(|this, checked, _, cx| {
                                                        this.set_strict(*checked, cx);
                                                    })),
                                            ),
                                    ),
                            ),
                    )
                    // Build Targets section
                    .child(
                        v_flex()
                            .gap_3()
                            .pt_5()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .text_color(cx.theme().foreground)
                                                    .child(t(keys::CONFIG_EDITOR_SECTION_TARGETS)),
                                            )
                                            .child(
                                                Tag::secondary()
                                                    .small()
                                                    .child(targets.len().to_string()),
                                            ),
                                    )
                                    .child(with_tooltip(
                                        "cfg-add-target-tip",
                                        t(keys::TOOLTIP_CONFIG_ADD_TARGET),
                                        Button::new("cfg-add-target-btn")
                                            .accessibility_id("config.targets.add")
                                            .xsmall()
                                            .primary()
                                            .disabled(readonly)
                                            .icon(IconName::Plus)
                                            .label(t(keys::CONFIG_EDITOR_ADD_TARGET_BTN))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_target(window, cx);
                                            })),
                                    )),
                            )
                            .child(if targets.is_empty() {
                                div()
                                    .py_2()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::CONFIG_EDITOR_TARGETS_EMPTY))
                                    .into_any_element()
                            } else {
                                v_flex()
                                    .gap_4()
                                    .children(
                                        targets.iter().zip(self.target_rows.iter()).enumerate().map(
                                            |(ix, (target, row))| {
                                                let is_android =
                                                    target.format == TargetFormat::AndroidXml;
                                                let plural_ix = match target.plural_style {
                                                    AndroidPluralStyle::Icu => 0,
                                                    AndroidPluralStyle::PluralsXml => 1,
                                                };
                                                let include_comments = target.include_comments;
                                                let target_id_display = target.id.clone();
                                                let rm_target_tip = tf(
                                                    keys::TOOLTIP_CONFIG_TARGET_REMOVE,
                                                    &[("id", target_id_display.as_str().into())],
                                                );
                                                let view = cx.entity().clone();

                                                v_flex()
                                                    .id(("cfg-target-card", ix))
                                                    .gap_2()
                                                    .when(ix > 0, |row| {
                                                        row.pt_4()
                                                            .border_t_1()
                                                            .border_color(cx.theme().border)
                                                    })
                                                    .child(
                                                        h_flex()
                                                            .items_end()
                                                            .gap_2()
                                                            .child(
                                                                v_flex()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .gap_1()
                                                                    .child(field_label(
                                                                        t(keys::CONFIG_EDITOR_TARGET_FORMAT),
                                                                        cx,
                                                                    ))
                                                                    .child(
                                                                        div()
                                                                            .id((
                                                                                "cfg-target-fmt-wrap",
                                                                                ix,
                                                                            ))
                                                                            .accessibility_id(
                                                                                format!(
                                                                                    "config.target.{ix}.format"
                                                                                ),
                                                                            )
                                                                            .tooltip(text_tooltip(
                                                                                t(keys::TOOLTIP_CONFIG_TARGET_FORMAT),
                                                                            )).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                                            .child(
                                                                                Select::new(
                                                                                    &row.format_select,
                                                                                )
                                                                                .accessibility_label(
                                                                                    t(keys::CONFIG_EDITOR_TARGET_FORMAT),
                                                                                )
                                                                                .small()
                                                                                .disabled(readonly)
                                                                                .search_placeholder(
                                                                                    t(keys::CONFIG_EDITOR_TARGET_FORMAT_SEARCH),
                                                                                )
                                                                                .menu_max_h(px(
                                                                                    260.,
                                                                                ))
                                                                                .w_full(),
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(
                                                                v_flex()
                                                                    .w(px(140.))
                                                                    .gap_1()
                                                                    .child(field_label(
                                                                        t(keys::CONFIG_EDITOR_TARGET_ID),
                                                                        cx,
                                                                    ))
                                                                    .child(
                                                                        div()
                                                                            .id((
                                                                                "cfg-target-id-wrap",
                                                                                ix,
                                                                            ))
                                                                            .tooltip(text_tooltip(
                                                                                t(keys::TOOLTIP_CONFIG_TARGET_ID),
                                                                            )).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                                            .child(
                                                                                Input::new(
                                                                                    &row.id_input,
                                                                                )
                                                                                .accessibility_id(
                                                                                    format!(
                                                                                        "config.target.{ix}.id"
                                                                                    ),
                                                                                )
                                                                                .aria_label(t(
                                                                                    keys::CONFIG_EDITOR_TARGET_ID,
                                                                                ))
                                                                                .small()
                                                                                .disabled(readonly),
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(with_tooltip(
                                                                ("cfg-rm-target-tip", ix),
                                                                rm_target_tip.clone(),
                                                                Button::new(("cfg-rm-target", ix))
                                                                    .accessibility_id(format!(
                                                                        "config.target.{ix}.remove"
                                                                    ))
                                                                    .accessibility_label(
                                                                        rm_target_tip,
                                                                    )
                                                                    .small()
                                                                    .ghost()
                                                                    .disabled(readonly)
                                                                    .icon(IconName::Trash)
                                                                    .on_click(cx.listener(
                                                                        move |this, _, window, cx| {
                                                                            this.remove_target(
                                                                                ix, window, cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            )),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .items_end()
                                                            .gap_3()
                                                            .child(
                                                                v_flex()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .gap_1()
                                                                    .child(field_label(
                                                                        t(keys::CONFIG_EDITOR_TARGET_OUTPUT),
                                                                        cx,
                                                                    ))
                                                                    .child(
                                                                        div()
                                                                            .id((
                                                                                "cfg-target-output-wrap",
                                                                                ix,
                                                                            ))
                                                                            .tooltip(text_tooltip(
                                                                                t(keys::TOOLTIP_CONFIG_TARGET_OUTPUT),
                                                                            )).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                                            .child(
                                                                                Input::new(
                                                                                    &row.output_input,
                                                                                )
                                                                                .accessibility_id(
                                                                                    format!(
                                                                                        "config.target.{ix}.output"
                                                                                    ),
                                                                                )
                                                                                .aria_label(t(
                                                                                    keys::CONFIG_EDITOR_TARGET_OUTPUT,
                                                                                ))
                                                                                .small()
                                                                                .disabled(readonly),
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(
                                                                h_flex()
                                                                    .items_center()
                                                                    .gap_1p5()
                                                                    .pb_1()
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(
                                                                                cx.theme()
                                                                                    .muted_foreground,
                                                                            )
                                                                            .child(t(
                                                                                keys::CONFIG_EDITOR_TARGET_COMMENTS,
                                                                            )),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .id((
                                                                                "cfg-target-comments-wrap",
                                                                                ix,
                                                                            ))
                                                                            .accessibility_id(
                                                                                format!(
                                                                                    "config.target.{ix}.include-comments"
                                                                                ),
                                                                            )
                                                                            .tooltip(text_tooltip(t(
                                                                                keys::TOOLTIP_CONFIG_TARGET_COMMENTS,
                                                                            )))
                                                                            .tooltip_show_delay(
                                                                                crate::TOOLTIP_SHOW_DELAY,
                                                                            )
                                                                            .child(
                                                                                Switch::new((
                                                                                    "cfg-target-comments",
                                                                                    ix,
                                                                                ))
                                                                                .accessibility_label(
                                                                                    t(keys::CONFIG_EDITOR_TARGET_COMMENTS),
                                                                                )
                                                                                .small()
                                                                                .checked(
                                                                                    include_comments,
                                                                                )
                                                                                .disabled(readonly)
                                                                                .on_click(cx.listener(
                                                                                    move |this,
                                                                                          checked,
                                                                                          _,
                                                                                          cx| {
                                                                                        this.set_target_include_comments(
                                                                                            ix, *checked, cx,
                                                                                        );
                                                                                    },
                                                                                )),
                                                                            ),
                                                                    ),
                                                            ),
                                                    )
                                                    .when(is_android, |card| {
                                                        card.child(
                                                            h_flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .gap_2()
                                                                .child(field_label(
                                                                    t(keys::CONFIG_EDITOR_TARGET_PLURAL_STYLE),
                                                                    cx,
                                                                ))
                                                                .child(
                                                                    TabBar::new((
                                                                        "cfg-android-plural",
                                                                        ix,
                                                                    ))
                                                                    .segmented()
                                                                    .xsmall()
                                                                    .selected_index(plural_ix)
                                                                    .child(
                                                                        Tab::new()
                                                                            .accessibility_id(
                                                                                format!(
                                                                                    "config.target.{ix}.plural-style.icu"
                                                                                ),
                                                                            )
                                                                            .aria_label(t(
                                                                                keys::CONFIG_EDITOR_TARGET_PLURAL_ICU,
                                                                            ))
                                                                            .tooltip(text_tooltip(
                                                                                t(keys::TOOLTIP_CONFIG_TARGET_PLURAL_ICU),
                                                                            )).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                                            .label(t(
                                                                                keys::CONFIG_EDITOR_TARGET_PLURAL_ICU,
                                                                            )),
                                                                    )
                                                                    .child(
                                                                        Tab::new()
                                                                            .accessibility_id(
                                                                                format!(
                                                                                    "config.target.{ix}.plural-style.xml"
                                                                                ),
                                                                            )
                                                                            .aria_label(t(
                                                                                keys::CONFIG_EDITOR_TARGET_PLURAL_XML,
                                                                            ))
                                                                            .tooltip(text_tooltip(
                                                                                t(keys::TOOLTIP_CONFIG_TARGET_PLURAL_XML),
                                                                            )).tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                                            .label(t(
                                                                                keys::CONFIG_EDITOR_TARGET_PLURAL_XML,
                                                                            )),
                                                                    )
                                                                    .on_click(
                                                                        Self::on_plural_style_click(
                                                                            view, ix,
                                                                        ),
                                                                    ),
                                                                ),
                                                        )
                                                    })
                                            },
                                        ),
                                    )
                                    .into_any_element()
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl ConfigEditorView {
    #[allow(clippy::too_many_arguments)]
    fn render_format_card(
        &self,
        id: &'static str,
        accessibility_id: &'static str,
        format: SourceFormat,
        selected: bool,
        desc: String,
        tooltip_text: String,
        readonly: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let format_label = source_format_label(format);
        v_flex()
            .id(id)
            .accessibility_id(accessibility_id)
            .aria_label(format_label.clone())
            .tooltip(text_tooltip(tooltip_text))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .flex_1()
            .min_w_0()
            .gap_1()
            .p_2p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(if selected {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if selected {
                cx.theme().primary.opacity(0.12)
            } else {
                cx.theme().background
            })
            .when(!readonly, |card| {
                card.cursor_pointer()
                    .hover(|s| s.border_color(cx.theme().primary.opacity(0.7)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_source_format(format, window, cx);
                    }))
            })
            .when(readonly, |card| card.opacity(0.6))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(format_label),
                    )
                    .when(selected, |hdr| {
                        hdr.child(
                            Icon::new(IconName::Check)
                                .size_3p5()
                                .text_color(cx.theme().primary),
                        )
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(desc),
            )
    }
}

fn field_label(text: String, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .font_medium()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn build_locale_options(extra_tag: Option<&str>) -> Vec<LocaleOption> {
    let mut opts: Vec<LocaleOption> = SUPPORTED_LOCALES
        .iter()
        .map(|l| LocaleOption {
            tag: SharedString::from(l.tag),
            english_name: SharedString::from(l.english_name),
            native_name: SharedString::from(l.native_name),
        })
        .collect();
    if let Some(raw) = extra_tag.map(str::trim).filter(|s| !s.is_empty())
        && !opts.iter().any(|o| o.tag.eq_ignore_ascii_case(raw))
    {
        opts.insert(0, LocaleOption::from_tag(raw));
    }
    opts
}

fn build_add_locale_options(draft: &PolyglotConfigDraft) -> Vec<LocaleOption> {
    SUPPORTED_LOCALES
        .iter()
        .filter(|l| {
            !draft
                .project
                .locales
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(l.tag))
        })
        .map(|l| LocaleOption {
            tag: SharedString::from(l.tag),
            english_name: SharedString::from(l.english_name),
            native_name: SharedString::from(l.native_name),
        })
        .collect()
}

fn build_target_format_options() -> Vec<TargetFormatOption> {
    TargetFormat::ALL
        .iter()
        .copied()
        .map(|format| TargetFormatOption {
            format,
            label: SharedString::from(target_format_label(format)),
        })
        .collect()
}

fn update_target_defaults_for_format(
    draft: &mut PolyglotConfigDraft,
    ix: usize,
    old_fmt: TargetFormat,
    new_fmt: TargetFormat,
    next_id: String,
    next_output: PathBuf,
) -> (Option<String>, Option<String>) {
    let Some(target) = draft.targets.get_mut(ix) else {
        return (None, None);
    };
    target.format = new_fmt;
    let updated_id = if target.id == old_fmt.default_id()
        || target.id.starts_with(&format!("{}_", old_fmt.default_id()))
    {
        target.id = next_id.clone();
        Some(next_id)
    } else {
        None
    };
    let updated_out = if target.output == old_fmt.default_output() {
        target.output = next_output.clone();
        Some(next_output.to_string_lossy().into_owned())
    } else {
        None
    };
    (updated_id, updated_out)
}

pub(crate) fn unique_target_id(base: &str, existing: &HashSet<String>) -> String {
    if !existing.contains(base) {
        return base.to_string();
    }
    for n in 2..=999 {
        let candidate = format!("{base}_{n}");
        if !existing.contains(&candidate) {
            return candidate;
        }
    }
    format!("{base}_extra")
}

fn validate_draft_warning(draft: &PolyglotConfigDraft) -> Option<String> {
    if draft.project.name.trim().is_empty() {
        return Some("Project name cannot be empty.".to_string());
    }
    let mut seen = HashSet::new();
    for t in &draft.targets {
        if t.id.trim().is_empty() {
            return Some("Every target must have a non-empty Target ID.".to_string());
        }
        if !seen.insert(t.id.as_str()) {
            return Some(format!("Duplicate target ID '{}'.", t.id));
        }
    }
    None
}
