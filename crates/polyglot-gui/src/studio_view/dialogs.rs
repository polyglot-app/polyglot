use super::*;

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInfoSnapshot {
    pub name: String,
    pub source_format: String,
    pub source_language: String,
    pub target_languages: Vec<String>,
    pub output_formats: Vec<String>,
    pub path: String,
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceInfoSnapshot {
    pub name: String,
    pub path: String,
    pub projects: Vec<ProjectInfoSnapshot>,
}

pub(super) fn format_locale_info_label(tag: &str) -> String {
    let trimmed = tag.trim();
    if let Some(supported) = polyglot_lib::locales::find_supported_locale(trimmed) {
        format!("{} ({})", supported.english_name, supported.tag)
    } else {
        trimmed.to_string()
    }
}

pub(super) fn build_project_info_snapshot(
    proj: &crate::workspace_model::LoadedProject,
) -> ProjectInfoSnapshot {
    let name = if !proj.draft.project.name.trim().is_empty() {
        proj.draft.project.name.trim().to_string()
    } else {
        proj.config.project.name.clone()
    };

    let source_format = proj
        .draft
        .project
        .source_format
        .or_else(|| {
            proj.is_configured
                .then_some(proj.config.project.source_format)
        })
        .map(source_format_label)
        .unwrap_or_else(|| t(keys::DIALOG_INFO_NOT_CONFIGURED));

    let source_tag = proj
        .draft
        .project
        .source_locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let cfg_src = proj.config.project.source_locale.trim();
            (!cfg_src.is_empty()).then_some(cfg_src)
        });

    let source_language = source_tag
        .map(format_locale_info_label)
        .unwrap_or_else(|| t(keys::DIALOG_INFO_NOT_CONFIGURED));

    let mut seen_targets = HashSet::new();
    let mut target_languages = Vec::new();
    for locale in &proj.draft.project.locales {
        let trimmed = locale.trim();
        if trimmed.is_empty() {
            continue;
        }
        if source_tag.is_some_and(|src| src.eq_ignore_ascii_case(trimmed)) {
            continue;
        }
        if seen_targets.insert(trimmed.to_ascii_lowercase()) {
            target_languages.push(format_locale_info_label(trimmed));
        }
    }

    let mut seen_formats = HashSet::new();
    let mut output_formats = Vec::new();
    for target in &proj.draft.targets {
        let label = target_format_label(target.format);
        if seen_formats.insert(label.clone()) {
            output_formats.push(label);
        }
    }

    ProjectInfoSnapshot {
        name,
        source_format,
        source_language,
        target_languages,
        output_formats,
        path: proj.root_dir.display().to_string(),
    }
}

#[doc(hidden)]
pub fn build_workspace_info_snapshot(
    model: &WorkspaceModel,
    workspace_ix: usize,
) -> Option<WorkspaceInfoSnapshot> {
    let ws = model.workspaces.get(workspace_ix)?;
    let projects = model
        .workspace_member_project_indices(workspace_ix)
        .into_iter()
        .filter_map(|ix| model.projects.get(ix))
        .map(build_project_info_snapshot)
        .collect();

    Some(WorkspaceInfoSnapshot {
        name: ws.name.clone(),
        path: ws.root_dir.display().to_string(),
        projects,
    })
}

pub(super) fn render_info_row(
    label: String,
    value: String,
    mono: bool,
    cx: &App,
) -> impl IntoElement {
    let mut val_el = div()
        .flex_1()
        .min_w_0()
        .text_xs()
        .text_color(cx.theme().foreground)
        .child(value);
    if mono {
        val_el = val_el.font_family(cx.theme().mono_font_family.clone());
    }
    h_flex()
        .w_full()
        .items_start()
        .gap_3()
        .child(
            div()
                .w(px(136.))
                .flex_shrink_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(val_el)
}

pub(super) fn render_project_info_section(
    info: &ProjectInfoSnapshot,
    show_heading: bool,
    cx: &App,
) -> impl IntoElement {
    let target_langs_text = if info.target_languages.is_empty() {
        t(keys::DIALOG_INFO_NONE)
    } else {
        info.target_languages.join(", ")
    };
    let output_formats_text = if info.output_formats.is_empty() {
        t(keys::DIALOG_INFO_NONE)
    } else {
        info.output_formats.join(", ")
    };

    let mut section = v_flex().w_full().gap_2();
    if show_heading {
        section = section.child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(info.name.clone()),
        );
    }

    section
        .child(render_info_row(
            t(keys::DIALOG_INFO_SOURCE_FORMAT),
            info.source_format.clone(),
            false,
            cx,
        ))
        .child(render_info_row(
            t(keys::DIALOG_INFO_SOURCE_LANGUAGE),
            info.source_language.clone(),
            false,
            cx,
        ))
        .child(render_info_row(
            t(keys::DIALOG_INFO_TARGET_LANGUAGES),
            target_langs_text,
            false,
            cx,
        ))
        .child(render_info_row(
            t(keys::DIALOG_INFO_OUTPUT_FORMATS),
            output_formats_text,
            false,
            cx,
        ))
        .child(render_info_row(
            t(keys::DIALOG_INFO_PATH),
            info.path.clone(),
            true,
            cx,
        ))
}

impl PolyglotStudio {
    pub(super) fn open_new_file_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        parent_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }
        let Some(default_ext) = self.model.project_source_extension(project_ix) else {
            return;
        };

        self.file_dialog_error = None;
        self.file_dialog_ext = default_ext;
        let placeholder = tf(
            keys::DIALOG_NEW_FILE_PLACEHOLDER,
            &[("ext", default_ext.into())],
        );
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        name_input.read(cx).focus_handle(cx).focus(window, cx);

        let locale_for_enter = locale.clone();
        let parent_for_enter = parent_dir.clone();
        self.file_dialog_sub = Some(cx.subscribe_in(
            &name_input,
            window,
            move |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    if this.file_dialog_error.is_some() {
                        this.file_dialog_error = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let raw = state.read(cx).value().to_string();
                    let ext = this.file_dialog_ext;
                    this.submit_new_locale_file(
                        project_ix,
                        &locale_for_enter,
                        parent_for_enter.as_deref(),
                        &raw,
                        Some(ext),
                        window,
                        cx,
                    );
                }
                _ => {}
            },
        ));

        let options = new_source_file_type_options(default_ext);
        let type_select = cx.new(|cx| {
            SelectState::new(
                gpui_kit::component::select::SearchableVec::new(options),
                Some(IndexPath::default()),
                window,
                cx,
            )
        });
        let input_for_type = name_input.clone();
        self.file_dialog_type_sub = Some(cx.subscribe_in(
            &type_select,
            window,
            move |this,
                  _state,
                  event: &SelectEvent<
                gpui_kit::component::select::SearchableVec<SourceFileTypeOption>,
            >,
                  window,
                  cx| {
                if let SelectEvent::Confirm(Some(ext)) = event {
                    let chosen: &'static str = new_source_file_type_options(default_ext)
                        .into_iter()
                        .find(|o| o.ext.eq_ignore_ascii_case(ext.as_ref()))
                        .map(|o| o.ext)
                        .unwrap_or(default_ext);
                    this.file_dialog_ext = chosen;
                    let ph = tf(keys::DIALOG_NEW_FILE_PLACEHOLDER, &[("ext", chosen.into())]);
                    input_for_type.update(cx, |i, cx| i.set_placeholder(ph, window, cx));
                    cx.notify();
                }
            },
        ));

        let studio = cx.entity().clone();
        let title = tf(
            keys::DIALOG_NEW_FILE_TITLE,
            &[("locale", locale.as_str().into())],
        );
        let locale_for_btn = locale;
        let input_for_btn = name_input.clone();

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let selected_ext = studio.read(cx).file_dialog_ext;
            let hint = tf(keys::DIALOG_NEW_FILE_HINT, &[("ext", selected_ext.into())]);
            let studio_create = studio.clone();
            let input_create = input_for_btn.clone();
            let locale_create = locale_for_btn.clone();
            let parent_create = parent_dir.clone();

            dialog
                .title(title.clone())
                .w(px(440.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(render_new_file_form_body(&name_input, hint, err_msg, cx))
                        .child(render_file_type_dropdown(&type_select, cx)),
                )
                .footer(render_new_file_form_footer(
                    |window, cx| {
                        window.close_dialog(cx);
                    },
                    move |window, cx| {
                        let raw = input_create.read(cx).value().to_string();
                        studio_create.update(cx, |s, cx| {
                            let ext = s.file_dialog_ext;
                            s.submit_new_locale_file(
                                project_ix,
                                &locale_create,
                                parent_create.as_deref(),
                                &raw,
                                Some(ext),
                                window,
                                cx,
                            );
                        });
                    },
                ))
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn submit_new_locale_file(
        &mut self,
        project_ix: usize,
        locale: &str,
        parent_dir: Option<&Path>,
        raw_name: &str,
        ext: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(default_ext) = self.model.project_source_extension(project_ix) else {
            return;
        };
        let chosen_ext = ext.unwrap_or(default_ext);
        match self
            .model
            .create_locale_file_in(project_ix, locale, parent_dir, raw_name, chosen_ext)
        {
            Ok(new_path) => {
                self.file_dialog_error = None;
                self.file_dialog_sub = None;
                window.close_dialog(cx);

                if self.model.active_project_ix != Some(project_ix) {
                    self.model.select_project(project_ix);
                }
                self.load_file_into_editor(&new_path, window, cx);
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    pub(super) fn open_new_folder_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        parent_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }
        self.file_dialog_error = None;
        let name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::DIALOG_NEW_FOLDER_PLACEHOLDER))
        });
        name_input.read(cx).focus_handle(cx).focus(window, cx);

        let locale_for_enter = locale.clone();
        let parent_for_enter = parent_dir.clone();
        self.file_dialog_sub = Some(cx.subscribe_in(
            &name_input,
            window,
            move |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    if this.file_dialog_error.is_some() {
                        this.file_dialog_error = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let raw = state.read(cx).value().to_string();
                    this.submit_new_locale_folder(
                        project_ix,
                        &locale_for_enter,
                        parent_for_enter.as_deref(),
                        &raw,
                        window,
                        cx,
                    );
                }
                _ => {}
            },
        ));

        let studio = cx.entity().clone();
        let title = tf(
            keys::DIALOG_NEW_FOLDER_TITLE,
            &[("locale", locale.as_str().into())],
        );
        let locale_for_btn = locale;
        let input_for_btn = name_input.clone();

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let studio_create = studio.clone();
            let input_create = input_for_btn.clone();
            let locale_create = locale_for_btn.clone();
            let parent_create = parent_dir.clone();

            dialog
                .title(title.clone())
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(t(keys::DIALOG_NEW_FOLDER_LABEL)),
                        )
                        .child(
                            Input::new(&name_input)
                                .accessibility_id("dialog.new-folder.name")
                                .aria_label(t(keys::DIALOG_NEW_FOLDER_LABEL))
                                .small(),
                        )
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("new-folder-cancel-btn")
                                .accessibility_id("dialog.new-folder.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("new-folder-create-btn")
                                .accessibility_id("dialog.new-folder.create")
                                .small()
                                .primary()
                                .icon(IconName::FolderPlus)
                                .label(t(keys::DIALOG_NEW_FILE_BTN))
                                .on_click(move |_, window, cx| {
                                    let raw = input_create.read(cx).value().to_string();
                                    studio_create.update(cx, |s, cx| {
                                        s.submit_new_locale_folder(
                                            project_ix,
                                            &locale_create,
                                            parent_create.as_deref(),
                                            &raw,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        ),
                )
        });
    }

    pub(super) fn submit_new_locale_folder(
        &mut self,
        project_ix: usize,
        locale: &str,
        parent_dir: Option<&Path>,
        raw_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self
            .model
            .create_locale_folder(project_ix, locale, parent_dir, raw_name)
        {
            Ok(_) => {
                self.file_dialog_error = None;
                self.file_dialog_sub = None;
                window.close_dialog(cx);
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                cx.notify();
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    pub(super) fn open_rename_folder_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        old_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }
        let initial_name = old_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.file_dialog_error = None;
        let name_input = cx.new(|cx| InputState::new(window, cx).default_value(initial_name));
        name_input.read(cx).focus_handle(cx).focus(window, cx);

        let locale_for_enter = locale.clone();
        let path_for_enter = old_path.clone();
        self.file_dialog_sub = Some(cx.subscribe_in(
            &name_input,
            window,
            move |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    if this.file_dialog_error.is_some() {
                        this.file_dialog_error = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let raw = state.read(cx).value().to_string();
                    this.submit_rename_locale_folder(
                        project_ix,
                        &locale_for_enter,
                        &path_for_enter,
                        &raw,
                        window,
                        cx,
                    );
                }
                _ => {}
            },
        ));

        let studio = cx.entity().clone();
        let input_for_btn = name_input.clone();

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let studio_ok = studio.clone();
            let input_ok = input_for_btn.clone();
            let locale_ok = locale.clone();
            let path_ok = old_path.clone();

            dialog
                .title(t(keys::DIALOG_RENAME_FOLDER_TITLE))
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_2()
                        .py_1()
                        .child(
                            Input::new(&name_input)
                                .accessibility_id("dialog.rename-folder.name")
                                .aria_label(t(keys::DIALOG_NEW_FOLDER_LABEL))
                                .small(),
                        )
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("rename-folder-cancel-btn")
                                .accessibility_id("dialog.rename-folder.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("rename-folder-confirm-btn")
                                .accessibility_id("dialog.rename-folder.confirm")
                                .small()
                                .primary()
                                .label(t(keys::DIALOG_RENAME_FILE_BTN))
                                .on_click(move |_, window, cx| {
                                    let raw = input_ok.read(cx).value().to_string();
                                    studio_ok.update(cx, |s, cx| {
                                        s.submit_rename_locale_folder(
                                            project_ix, &locale_ok, &path_ok, &raw, window, cx,
                                        );
                                    });
                                }),
                        ),
                )
        });
    }

    pub(super) fn submit_rename_locale_folder(
        &mut self,
        project_ix: usize,
        locale: &str,
        old_path: &Path,
        new_raw_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self
            .model
            .rename_locale_folder(project_ix, locale, old_path, new_raw_name)
        {
            Ok(_) => {
                self.file_dialog_error = None;
                self.file_dialog_sub = None;
                window.close_dialog(cx);
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    pub(super) fn open_delete_folder_dialog(
        &mut self,
        project_ix: usize,
        folder_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }
        let name = folder_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| folder_path.display().to_string());
        let body = tf(keys::DIALOG_DELETE_FOLDER_BODY, &[("name", name.into())]);
        let studio = cx.entity().clone();

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let studio_del = studio.clone();
            let path_del = folder_path.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_FOLDER_TITLE))
                .w(px(420.))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(body.clone()),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("delete-folder-cancel-btn")
                                .accessibility_id("dialog.delete-folder.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("delete-folder-confirm-btn")
                                .accessibility_id("dialog.delete-folder.confirm")
                                .small()
                                .danger()
                                .label(t(keys::DIALOG_DELETE_FILE_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    studio_del.update(cx, |s, cx| {
                                        s.confirm_delete_locale_folder(
                                            project_ix, &path_del, window, cx,
                                        );
                                    });
                                }),
                        ),
                )
        });
    }

    pub(super) fn confirm_delete_locale_folder(
        &mut self,
        project_ix: usize,
        folder_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.model.delete_locale_folder(project_ix, folder_path) {
            Ok(replacement) => {
                if let Some(next_path) = replacement {
                    self.load_file_into_editor(&next_path, window, cx);
                }
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                Self::open_error_dialog(
                    t(keys::DIALOG_DELETE_FOLDER_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
            }
        }
    }

    pub(super) fn open_rename_file_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        old_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }
        let Some(ext) = self.model.project_source_extension(project_ix) else {
            return;
        };

        let current_name = old_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        self.file_dialog_error = None;
        let name_input = cx.new(|cx| InputState::new(window, cx).default_value(current_name));
        name_input.read(cx).focus_handle(cx).focus(window, cx);

        let locale_for_enter = locale.clone();
        let path_for_enter = old_path.clone();
        self.file_dialog_sub = Some(cx.subscribe_in(
            &name_input,
            window,
            move |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    if this.file_dialog_error.is_some() {
                        this.file_dialog_error = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let raw = state.read(cx).value().to_string();
                    this.submit_rename_locale_file(
                        project_ix,
                        &locale_for_enter,
                        &path_for_enter,
                        &raw,
                        window,
                        cx,
                    );
                }
                _ => {}
            },
        ));

        let studio = cx.entity().clone();
        let hint = tf(keys::DIALOG_RENAME_FILE_HINT, &[("ext", ext.into())]);
        let input_for_btn = name_input.clone();

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let studio_rename = studio.clone();
            let input_rename = input_for_btn.clone();
            let locale_rename = locale.clone();
            let path_rename = old_path.clone();

            dialog
                .title(t(keys::DIALOG_RENAME_FILE_TITLE))
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(t(keys::DIALOG_RENAME_FILE_LABEL)),
                        )
                        .child(
                            div()
                                .id("dialog-rename-file-input-wrap")
                                .tooltip(text_tooltip(t(keys::TOOLTIP_DIALOG_RENAME_FILE_INPUT)))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .child(
                                    Input::new(&name_input)
                                        .accessibility_id("dialog.rename-file.name")
                                        .aria_label(t(keys::DIALOG_RENAME_FILE_LABEL))
                                        .small(),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(hint.clone()),
                        )
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(with_tooltip(
                            "rename-file-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("rename-file-cancel-btn")
                                .accessibility_id("dialog.rename-file.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "rename-file-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_RENAME_FILE_CONFIRM),
                            Button::new("rename-file-confirm-btn")
                                .accessibility_id("dialog.rename-file.confirm")
                                .small()
                                .primary()
                                .icon(IconName::Pencil)
                                .label(t(keys::DIALOG_RENAME_FILE_BTN))
                                .on_click(move |_, window, cx| {
                                    let raw = input_rename.read(cx).value().to_string();
                                    studio_rename.update(cx, |s, cx| {
                                        s.submit_rename_locale_file(
                                            project_ix,
                                            &locale_rename,
                                            &path_rename,
                                            &raw,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )),
                )
        });
    }

    pub(super) fn submit_rename_locale_file(
        &mut self,
        project_ix: usize,
        locale: &str,
        old_path: &Path,
        new_raw_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_active_file = self.model.active_project_ix == Some(project_ix)
            && !self.model.is_viewing_output()
            && self.model.active_file().is_some_and(|p| p == old_path);

        match self
            .model
            .rename_locale_file(project_ix, locale, old_path, new_raw_name)
        {
            Ok(new_path) => {
                self.file_dialog_error = None;
                self.file_dialog_sub = None;
                window.close_dialog(cx);

                if was_active_file {
                    self.load_file_into_editor(&new_path, window, cx);
                }
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    pub(super) fn open_delete_file_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }

        self.file_dialog_error = None;
        self.file_dialog_sub = None;

        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let message = tf(
            keys::DIALOG_DELETE_FILE_MESSAGE,
            &[
                ("name", file_name.into()),
                ("locale", locale.as_str().into()),
            ],
        );
        let studio = cx.entity().clone();

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let studio_delete = studio.clone();
            let path_delete = path.clone();

            dialog
                .title(t(keys::DIALOG_DELETE_FILE_TITLE))
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().foreground)
                                .child(message.clone()),
                        )
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(with_tooltip(
                            "delete-file-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-file-cancel-btn")
                                .accessibility_id("dialog.delete-file.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-file-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_DELETE_FILE_CONFIRM),
                            Button::new("delete-file-confirm-btn")
                                .accessibility_id("dialog.delete-file.confirm")
                                .small()
                                .danger()
                                .icon(IconName::Trash)
                                .label(t(keys::DIALOG_DELETE_FILE_BTN))
                                .on_click(move |_, window, cx| {
                                    studio_delete.update(cx, |s, cx| {
                                        s.confirm_delete_locale_file(
                                            project_ix,
                                            &path_delete,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )),
                )
        });
    }

    pub(super) fn confirm_delete_locale_file(
        &mut self,
        project_ix: usize,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.model.delete_locale_file(project_ix, path) {
            Ok(fallback) => {
                self.file_dialog_error = None;
                window.close_dialog(cx);

                if let Some(next_path) = fallback
                    && self.model.active_project_ix == Some(project_ix)
                    && !self.model.is_viewing_output()
                {
                    self.load_file_into_editor(&next_path, window, cx);
                }
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    pub(super) fn open_delete_locale_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        if self.is_project_ai_running(&proj.config_path)
            || proj
                .config
                .project
                .source_locale
                .eq_ignore_ascii_case(&locale)
        {
            return;
        }
        let project_name = proj.config.project.name.clone();
        self.file_dialog_error = None;
        let studio_entity = cx.entity().clone();
        let message = tf(
            keys::DIALOG_DELETE_LOCALE_MESSAGE,
            &[
                ("locale", locale.as_str().into()),
                ("project", project_name.as_str().into()),
            ],
        );

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let err_msg = studio_entity.read(cx).file_dialog_error.clone();
            let studio_delete = studio_entity.clone();
            let locale_delete = locale.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_LOCALE_TITLE))
                .w(px(440.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().foreground)
                                .child(message.clone()),
                        )
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(with_tooltip(
                            "delete-locale-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-locale-cancel-btn")
                                .accessibility_id("dialog.delete-locale.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-locale-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_DELETE_LOCALE_CONFIRM),
                            Button::new("delete-locale-confirm-btn")
                                .accessibility_id("dialog.delete-locale.confirm")
                                .small()
                                .danger()
                                .icon(IconName::Trash)
                                .label(t(keys::DIALOG_DELETE_LOCALE_BTN))
                                .on_click(move |_, window, cx| {
                                    studio_delete.update(cx, |s, cx| {
                                        s.confirm_delete_target_locale(
                                            project_ix,
                                            &locale_delete,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )),
                )
        });
    }

    pub(super) fn confirm_delete_target_locale(
        &mut self,
        project_ix: usize,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fallback = match self.model.delete_target_locale(project_ix, locale) {
            Ok(fallback) => fallback,
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
                return;
            }
        };

        self.file_dialog_error = None;
        window.close_dialog(cx);

        if let Some(next_path) = fallback
            && self.model.active_project_ix == Some(project_ix)
            && !self.model.is_viewing_output()
        {
            self.load_file_into_editor(&next_path, window, cx);
        }
        if self.model.active_project_ix == Some(project_ix)
            && let Some(cfg_path) = self
                .model
                .projects
                .get(project_ix)
                .map(|p| p.config_path.clone())
        {
            if self.model.active_file().is_some_and(|p| p == &cfg_path) {
                self.load_file_into_editor(&cfg_path, window, cx);
            } else {
                self.config_editor.update(cx, |cfg, cx| {
                    cfg.load_from_path(&cfg_path, window, cx);
                });
                self.sync_config_editor_readonly(cx);
            }
        }
        self.refresh_tree(cx);
        self.rebuild_watchers(window, cx);
        self.persist_session(cx);
        self.schedule_compile(
            project_ix,
            Duration::from_millis(COMPILE_DEBOUNCE_MS),
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn open_remove_target_dialog(
        &mut self,
        project_ix: usize,
        display_name: String,
        target_ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target_ids.is_empty()
            || self
                .model
                .projects
                .get(project_ix)
                .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }

        self.file_dialog_error = None;
        self.file_dialog_sub = None;

        let message = tf(
            keys::DIALOG_REMOVE_TARGET_MESSAGE,
            &[("name", display_name.as_str().into())],
        );
        let output_paths = self
            .model
            .target_output_paths_preview(project_ix, &target_ids);
        let studio = cx.entity().clone();

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let studio_remove = studio.clone();
            let ids_remove = target_ids.clone();
            let paths_list = output_paths.clone();

            dialog
                .title(t(keys::DIALOG_REMOVE_TARGET_TITLE))
                .w(px(440.))
                .child(
                    v_flex()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().foreground)
                                .child(message.clone()),
                        )
                        .when(!paths_list.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .gap_0p5()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .bg(cx.theme().secondary.opacity(0.4))
                                    .children(paths_list.into_iter().map(|path| {
                                        div()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().muted_foreground)
                                            .truncate()
                                            .child(path)
                                    })),
                            )
                        })
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(with_tooltip(
                            "remove-target-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("remove-target-cancel-btn")
                                .accessibility_id("dialog.remove-target.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "remove-target-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_REMOVE_TARGET_CONFIRM),
                            Button::new("remove-target-confirm-btn")
                                .accessibility_id("dialog.remove-target.confirm")
                                .small()
                                .danger()
                                .icon(IconName::Trash)
                                .label(t(keys::DIALOG_REMOVE_TARGET_BTN))
                                .on_click(move |_, window, cx| {
                                    studio_remove.update(cx, |s, cx| {
                                        s.confirm_remove_output_targets(
                                            project_ix,
                                            &ids_remove,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )),
                )
        });
    }

    pub(super) fn confirm_remove_output_targets(
        &mut self,
        project_ix: usize,
        target_ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(cfg_path) = self
            .model
            .projects
            .get(project_ix)
            .map(|p| p.config_path.clone())
        {
            self.last_self_save = Some((cfg_path, Instant::now()));
        }

        match self.model.remove_output_targets(project_ix, target_ids) {
            Ok((config_path, toml_text, removed_active_output)) => {
                self.file_dialog_error = None;
                window.close_dialog(cx);

                if self.model.active_file().is_some_and(|p| p == &config_path) {
                    self.last_synced_source_text = Some((config_path.clone(), toml_text.clone()));
                    self.source_editor.update(cx, |editor, cx| {
                        editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                        editor.set_value(toml_text, window, cx);
                    });
                    self.config_editor.update(cx, |cfg, cx| {
                        cfg.load_from_path(&config_path, window, cx);
                    });
                    self.sync_config_editor_readonly(cx);
                }

                let _ = self.model.reload_project(project_ix);

                if removed_active_output && self.model.active_project_ix == Some(project_ix) {
                    self.load_file_into_editor(&config_path, window, cx);
                }

                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);

                if self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.is_configured)
                {
                    if let Some(proj) = self.model.projects.get_mut(project_ix) {
                        proj.status = CompileStatus::Dirty;
                    }
                    cx.notify();
                    self.schedule_compile(project_ix, Duration::ZERO, window, cx);
                } else {
                    cx.notify();
                }
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    pub(super) fn open_project_info_dialog(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        let info = build_project_info_snapshot(proj);

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let info = info.clone();
            dialog
                .title(t(keys::DIALOG_PROJECT_INFO_TITLE))
                .w(px(540.))
                .child(
                    v_flex()
                        .w_full()
                        .max_h(px(520.))
                        .overflow_y_scrollbar()
                        .child(
                            v_flex()
                                .w_full()
                                .min_w_0()
                                .pr_4()
                                .gap_3()
                                .child(render_project_info_section(&info, true, cx)),
                        ),
                )
                .footer(
                    h_flex().w_full().justify_end().child(with_tooltip(
                        "project-info-close-tip",
                        t(keys::TOOLTIP_DIALOG_CLOSE),
                        Button::new("project-info-close-btn")
                            .accessibility_id("dialog.project-info.close")
                            .accessibility_label(t(keys::DIALOG_CLOSE_BTN))
                            .small()
                            .primary()
                            .label(t(keys::DIALOG_CLOSE_BTN))
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )),
                )
        });
    }

    pub(super) fn open_about_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let brand = crate::extension::active_brand(cx);
        let icon_bytes = brand.icon_png.as_deref().unwrap_or(APP_ICON_PNG).to_vec();
        let app_icon = Arc::new(Image::from_bytes(ImageFormat::Png, icon_bytes));
        let version_label = tf(
            keys::DIALOG_ABOUT_VERSION,
            &[("version", env!("CARGO_PKG_VERSION").into())],
        );
        let build_label = if cfg!(debug_assertions) {
            t(keys::DIALOG_ABOUT_BUILD_DEBUG)
        } else {
            t(keys::DIALOG_ABOUT_BUILD_RELEASE)
        };
        let app_name = brand
            .product_name
            .clone()
            .unwrap_or_else(|| t(keys::MENU_APP_NAME));
        let edition_label = brand
            .edition_label
            .clone()
            .or_else(|| crate::edition_label().map(str::to_owned))
            .unwrap_or_else(|| "CE".to_string());
        let tagline = brand
            .tagline
            .clone()
            .unwrap_or_else(|| t(keys::DIALOG_ABOUT_TAGLINE));

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let build_tag = Tag::secondary()
                .xsmall()
                .outline()
                .child(build_label.clone());

            let title_row = h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_lg()
                        .font_bold()
                        .text_color(cx.theme().foreground)
                        .child(app_name.clone()),
                )
                .child(Tag::primary().xsmall().child(edition_label.clone()));

            let body = v_flex()
                .w_full()
                .items_center()
                .gap_3()
                .pt_2()
                .pb_4()
                .child(img(app_icon.clone()).w(px(72.)).h(px(72.)).rounded(px(16.)))
                .child(title_row)
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(version_label.clone()),
                        )
                        .child(build_tag),
                )
                .child(
                    div()
                        .text_xs()
                        .text_center()
                        .text_color(cx.theme().muted_foreground)
                        .child(tagline.clone()),
                );

            dialog.w(px(360.)).child(body)
        });
    }

    pub(super) fn open_workspace_info_dialog(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(info) = build_workspace_info_snapshot(&self.model, workspace_ix) else {
            return;
        };

        self.open_studio_dialog(window, cx, move |dialog, _window, cx| {
            let info = info.clone();
            let mut content = v_flex().w_full().min_w_0().pr_4().gap_3().child(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(info.name.clone()),
            );

            if info.projects.is_empty() {
                content = content.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::DIALOG_INFO_NO_PROJECTS)),
                );
            } else {
                for project in &info.projects {
                    content = content.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .pt_3()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(render_project_info_section(project, true, cx)),
                    );
                }
            }

            content = content.child(
                div()
                    .w_full()
                    .min_w_0()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(render_info_row(
                        t(keys::DIALOG_INFO_WORKSPACE_PATH),
                        info.path.clone(),
                        true,
                        cx,
                    )),
            );

            let body = v_flex()
                .w_full()
                .max_h(px(520.))
                .overflow_y_scrollbar()
                .child(content);

            dialog
                .title(t(keys::DIALOG_WORKSPACE_INFO_TITLE))
                .w(px(580.))
                .child(body)
                .footer(
                    h_flex().w_full().justify_end().child(with_tooltip(
                        "workspace-info-close-tip",
                        t(keys::TOOLTIP_DIALOG_CLOSE),
                        Button::new("workspace-info-close-btn")
                            .accessibility_id("dialog.workspace-info.close")
                            .accessibility_label(t(keys::DIALOG_CLOSE_BTN))
                            .small()
                            .primary()
                            .label(t(keys::DIALOG_CLOSE_BTN))
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )),
                )
        });
    }
}
