use crate::app_menu::{
    BuildProject, CloseProjectTab, MinimizeWindow, NewSampleProject, NextProjectTab, OpenProject,
    OpenSettings, PrevProjectTab, ToggleDiagnosticsPanel, ToggleOutputPanel, ZoomWindow,
    set_app_menus,
};
use crate::highlighter::{PolyglotLanguage, polyglot_highlighter_factory};
use crate::settings::{GuiSettings, ThemePreference};
use crate::themes::ThemePalette;
use crate::workspace_model::{
    CompileStatus, TreeDescriptor, TreeNodeKind, WorkspaceModel, compile_and_write_async,
    create_sample_project_with_format,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tree::{TreeItem, TreeState, tree};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, TitleBar,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px, rgb,
};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use polyglot_core::{Severity, SourceFormat};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{error, info, warn};

const COMPILE_DEBOUNCE_MS: u64 = 250;

/// Main Polyglot localization studio window view supporting multiple open project tabs.
pub struct PolyglotStudio {
    focus_handle: FocusHandle,
    model: WorkspaceModel,
    settings: GuiSettings,
    tree_state: Entity<TreeState>,
    node_meta: HashMap<String, TreeNodeKind>,
    source_editor: Entity<EditorState>,
    output_editor: Entity<EditorState>,
    show_output: bool,
    show_diagnostics: bool,
    tokio_rt: Arc<tokio::runtime::Runtime>,
    compile_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
    _watcher: Option<RecommendedWatcher>,
    last_self_save: Option<(PathBuf, Instant)>,
    _subscriptions: Vec<Subscription>,
}

impl PolyglotStudio {
    pub fn new(
        initial_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = GuiSettings::load();
        settings.theme.apply(settings.palette, Some(window), cx);

        let tokio_rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("failed to initialize Tokio runtime"),
        );

        let tree_state = cx.new(|cx| TreeState::new(cx));
        let source_editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .default_value("// Open a project folder containing polyglot.toml to begin.");
            state.set_highlighter_factory(polyglot_highlighter_factory(), cx);
            state.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            state
        });
        let output_editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .default_value("// Compiled output will appear here.");
            state.set_highlighter_factory(polyglot_highlighter_factory(), cx);
            state.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            state
        });

        let sub = cx.subscribe_in(&source_editor, window, Self::on_source_editor_event);
        let weak = cx.entity().downgrade();
        let appearance_sub = window.observe_window_appearance(move |window, cx| {
            let _ = weak.update(cx, |studio, cx| {
                if studio.settings.theme == ThemePreference::System {
                    ThemePreference::System.apply(studio.settings.palette, Some(window), cx);
                    cx.notify();
                }
            });
        });

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let mut studio = Self {
            focus_handle,
            model: WorkspaceModel::new(),
            settings,
            tree_state,
            node_meta: HashMap::new(),
            source_editor,
            output_editor,
            show_output: true,
            show_diagnostics: true,
            tokio_rt,
            compile_task: None,
            watch_task: None,
            _watcher: None,
            last_self_save: None,
            _subscriptions: vec![sub, appearance_sub],
        };

        for path in initial_paths {
            if let Err(err) = studio.open_project_path(&path, window, cx) {
                warn!(error = %err, path = %path.display(), "failed to open startup project");
            }
        }

        studio
    }

    fn open_project_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let proj_ix = self.model.open_project(path)?;
        self.activate_project_ui(proj_ix, window, cx);
        self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
        Ok(())
    }

    fn switch_project_tab(
        &mut self,
        proj_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.active_project_ix == Some(proj_ix) {
            return;
        }
        if self.model.select_project(proj_ix).is_some() {
            self.activate_project_ui(proj_ix, window, cx);
            if self
                .model
                .active_project()
                .is_some_and(|p| p.report.is_none())
            {
                self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
            }
        }
    }

    fn close_project_tab(
        &mut self,
        proj_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next_active = self.model.close_project(proj_ix);
        if let Some(active_ix) = next_active {
            self.activate_project_ui(active_ix, window, cx);
        } else {
            self.refresh_tree(cx);
            self.source_editor.update(cx, |editor, cx| {
                editor.set_value(
                    "// Open a project folder containing polyglot.toml to begin.",
                    window,
                    cx,
                );
                editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            });
            self.sync_output_preview(window, cx);
            self._watcher = None;
            self.watch_task = None;
        }
        cx.notify();
    }

    fn activate_project_ui(
        &mut self,
        proj_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_file = self
            .model
            .projects
            .get(proj_ix)
            .and_then(|p| p.active_file.clone());
        if let Some(file) = active_file {
            self.load_file_into_editor(&file, window, cx);
        }
        self.refresh_tree(cx);
        self.sync_output_preview(window, cx);
        self.rebuild_watchers(window, cx);
        cx.notify();
    }

    fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        let descriptors = self.model.build_tree_descriptors();
        self.node_meta = self.model.node_lookup.clone();
        let items: Vec<TreeItem> = descriptors.iter().map(descriptor_to_tree_item).collect();
        let selected_id = self.find_tree_id_for_active_file();

        self.tree_state.update(cx, |tree, cx| {
            tree.set_items(items, cx);
            if let Some(id) = selected_id {
                let target = TreeItem::new(id, "");
                tree.set_selected_item(Some(&target), cx);
            }
        });
    }

    fn find_tree_id_for_active_file(&self) -> Option<String> {
        let active_proj_ix = self.model.active_project_ix?;
        let active_file = self.model.active_file()?;
        self.node_meta.iter().find_map(|(id, kind)| match kind {
            TreeNodeKind::SourceFile {
                project_ix, path, ..
            }
            | TreeNodeKind::ConfigFile { project_ix, path }
                if *project_ix == active_proj_ix && path == active_file =>
            {
                Some(id.clone())
            }
            _ => None,
        })
    }

    fn load_file_into_editor(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = std::fs::read_to_string(path)
            .unwrap_or_else(|err| format!("// Unable to read {}: {err}", path.display()));
        if let Some(proj) = self.model.active_project_mut() {
            proj.active_file = Some(path.to_path_buf());
            proj.active_file_locale = proj.locale_for_file(path);
        }
        let lang = PolyglotLanguage::from_source_path(path);
        self.source_editor.update(cx, |editor, cx| {
            editor.set_highlighter(lang.as_str(), cx);
            editor.set_value(content, window, cx);
        });
        cx.notify();
    }

    fn on_source_editor_event(
        &mut self,
        state: &Entity<EditorState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let Some(project_ix) = self.model.active_project_ix else {
            return;
        };
        let Some(active_file) = self.model.active_file().cloned() else {
            return;
        };

        let text = state.read(cx).value().to_string();
        self.last_self_save = Some((active_file.clone(), Instant::now()));
        if let Err(err) = self.model.save_file(&active_file, &text) {
            error!(error = %err, file = %active_file.display(), "auto-save failed");
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return;
        }

        if active_file.file_name().is_some_and(|n| n == "polyglot.toml") {
            let _ = self.model.reload_project(project_ix);
            self.refresh_tree(cx);
        }

        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            proj.status = CompileStatus::Dirty;
        }
        cx.notify();
        self.schedule_compile(
            project_ix,
            Duration::from_millis(COMPILE_DEBOUNCE_MS),
            window,
            cx,
        );
    }

    fn schedule_compile(
        &mut self,
        project_ix: usize,
        debounce: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        let config_path = proj.config_path.clone();
        let rt = self.tokio_rt.clone();

        self.compile_task = Some(cx.spawn_in(window, async move |this, cx| {
            if !debounce.is_zero() {
                cx.background_executor().timer(debounce).await;
            }

            let _ = this.update(cx, |studio, cx| {
                if let Some(proj) = studio.model.projects.get_mut(project_ix) {
                    proj.status = CompileStatus::Compiling;
                    cx.notify();
                }
            });

            let result = cx
                .background_spawn(async move {
                    rt.block_on(compile_and_write_async(config_path, true))
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                match result {
                    Ok((cfg, report)) => {
                        studio.model.apply_compile_result(project_ix, cfg, report);
                        if studio.model.active_project_ix == Some(project_ix) {
                            studio.sync_output_preview(window, cx);
                        }
                    }
                    Err(err) => {
                        if let Some(proj) = studio.model.projects.get_mut(project_ix) {
                            proj.last_compile_error = Some(err.to_string());
                            proj.status = CompileStatus::Errors(1);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    fn sync_output_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.model.selected_output_text();
        let lang = self
            .model
            .selected_target_result()
            .and_then(|t| {
                let out_ix = self
                    .model
                    .active_project()
                    .map(|p| p.selected_output_file_ix)
                    .unwrap_or(0);
                t.files
                    .get(out_ix)
                    .map(|f| PolyglotLanguage::from_target_file(t.format, &f.relative_path))
            })
            .unwrap_or(PolyglotLanguage::PlainText);

        self.output_editor.update(cx, |editor, cx| {
            editor.set_highlighter(lang.as_str(), cx);
            editor.set_value(text, window, cx);
        });
    }

    fn rebuild_watchers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.projects.is_empty() {
            self._watcher = None;
            self.watch_task = None;
            return;
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<PathBuf>();

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res
                && !event.kind.is_access()
            {
                for p in event.paths {
                    if p.extension().is_some_and(|e| e == "ftl" || e == "toml") {
                        let _ = tx.send(p);
                    }
                }
            }
        });

        match watcher_res {
            Ok(mut watcher) => {
                for proj in &self.model.projects {
                    let source_dir = proj.root_dir.join(&proj.config.project.source_dir);
                    if source_dir.exists() {
                        let _ = watcher.watch(&source_dir, RecursiveMode::Recursive);
                    }
                    let _ = watcher.watch(&proj.config_path, RecursiveMode::NonRecursive);
                }
                self._watcher = Some(watcher);
            }
            Err(err) => {
                warn!(error = %err, "failed to initialize filesystem watcher");
                self._watcher = None;
                return;
            }
        }

        self.watch_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(changed_path) = rx.recv().await {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                while rx.try_recv().is_ok() {}

                let _ = this.update_in(cx, |studio, window, cx| {
                    if let Some((saved_path, saved_at)) = &studio.last_self_save
                        && saved_path == &changed_path
                        && saved_at.elapsed() < Duration::from_millis(600)
                    {
                        return;
                    }
                    let affected_ix = studio
                        .model
                        .projects
                        .iter()
                        .position(|p| changed_path.starts_with(&p.root_dir));
                    if let Some(proj_ix) = affected_ix {
                        let is_active_file = studio
                            .model
                            .projects
                            .get(proj_ix)
                            .and_then(|p| p.active_file.as_ref())
                            == Some(&changed_path);
                        if is_active_file && studio.model.active_project_ix == Some(proj_ix) {
                            studio.load_file_into_editor(&changed_path, window, cx);
                        }
                        let _ = studio.model.reload_project(proj_ix);
                        studio.refresh_tree(cx);
                        studio.schedule_compile(proj_ix, Duration::from_millis(20), window, cx);
                    }
                });
            }
        }));
    }

    fn on_open_project_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select Folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |studio, window, cx| {
                    if let Err(err) = studio.open_project_path(&dir, window, cx) {
                        warn!(error = %err, dir = %dir.display(), "failed to open project folder");
                        let detail = if !dir.join("polyglot.toml").exists() {
                            format!(
                                "No polyglot.toml found in '{}'. Select an existing Polyglot project folder or run `polyglot init` first.",
                                dir.display()
                            )
                        } else {
                            err.to_string()
                        };
                        window.open_dialog(cx, move |dialog, _, cx| {
                            dialog.title("Unable to Open Project").w(px(460.)).child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().foreground)
                                    .child(detail.clone()),
                            )
                        });
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn on_new_sample_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let studio = cx.entity().clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let studio_mf2 = studio.clone();
            let studio_ftl = studio.clone();

            dialog
                .title("New Sample Project")
                .w(px(460.))
                .child(
                    v_flex()
                        .gap_3()
                        .py_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Choose the source catalog format for the sample workspace:"),
                        )
                        .child(
                            v_flex()
                                .gap_2()
                                .child(
                                    v_flex()
                                        .p_3()
                                        .gap_1p5()
                                        .border_1()
                                        .border_color(cx.theme().primary)
                                        .rounded(cx.theme().radius)
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .child("ICU MessageFormat v2 (.mf2)"),
                                                )
                                                .child(Tag::primary().small().child("Default")),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child("Unicode MF2 messages in human-editable .mf2 files (.input, .match, # comments)."),
                                        )
                                        .child(
                                            h_flex().pt_1().child(
                                                Button::new("sample-mf2-btn")
                                                    .small()
                                                    .primary()
                                                    .icon(IconName::FilePlus)
                                                    .label("Create MF2 Sample")
                                                    .on_click(move |_, window, cx| {
                                                        window.close_dialog(cx);
                                                        studio_mf2.update(cx, |s, cx| {
                                                            s.open_sample_with_format(
                                                                SourceFormat::IcuV2,
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    }),
                                            ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .p_3()
                                        .gap_1p5()
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .rounded(cx.theme().radius)
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .child("Project Fluent (.ftl)"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child("Fluent messages, -terms, attributes, and selectors."),
                                        )
                                        .child(
                                            h_flex().pt_1().child(
                                                Button::new("sample-fluent-btn")
                                                    .small()
                                                    .secondary()
                                                    .icon(IconName::FilePlus)
                                                    .label("Create Fluent Sample")
                                                    .on_click(move |_, window, cx| {
                                                        window.close_dialog(cx);
                                                        studio_ftl.update(cx, |s, cx| {
                                                            s.open_sample_with_format(
                                                                SourceFormat::Fluent,
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    }),
                                            ),
                                        ),
                                ),
                        ),
                )
        });
    }

    fn open_sample_with_format(
        &mut self,
        source_format: SourceFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slug = match source_format {
            SourceFormat::IcuV2 => "mf2",
            SourceFormat::Fluent => "fluent",
        };
        let same_format_count = self
            .model
            .projects
            .iter()
            .filter(|p| p.config.project.source_format == source_format)
            .count();
        let dir_name = if same_format_count == 0 {
            format!("polyglot-sample-{slug}")
        } else {
            format!("polyglot-sample-{slug}-{}", same_format_count + 1)
        };
        let sample_dir = std::env::temp_dir().join(dir_name);
        let already_open = self.model.projects.iter().any(|p| p.root_dir == sample_dir);
        if !already_open && sample_dir.exists() {
            let _ = std::fs::remove_dir_all(&sample_dir);
        }
        if let Err(err) = create_sample_project_with_format(&sample_dir, source_format) {
            if let Some(proj) = self.model.active_project_mut() {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return;
        }
        info!(dir = %sample_dir.display(), ?source_format, "opened sample Polyglot project");
        if let Err(err) = self.open_project_path(&sample_dir, window, cx)
            && let Some(proj) = self.model.active_project_mut()
        {
            proj.last_compile_error = Some(err.to_string());
            proj.status = CompileStatus::Errors(1);
        }
        cx.notify();
    }

    fn on_open_settings_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let studio = cx.entity().clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let current_pref = studio.read(cx).settings.theme;
            let current_palette = studio.read(cx).settings.palette;
            let studio_for_mode = studio.clone();

            dialog
                .title("Settings")
                .w(px(520.))
                .child(
                    v_flex()
                        .gap_4()
                        .py_1()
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
                                                .child("Appearance Mode"),
                                        )
                                        .child(
                                            Tag::secondary().small().child(current_pref.label()),
                                        ),
                                )
                                .child(
                                    TabBar::new("settings-theme-tabs")
                                        .segmented()
                                        .selected_index(current_pref.index())
                                        .children(
                                            ThemePreference::ALL
                                                .iter()
                                                .map(|pref| Tab::new().label(pref.label())),
                                        )
                                        .on_click(move |ix, window, cx| {
                                            let chosen = ThemePreference::from_index(*ix);
                                            studio_for_mode.update(cx, |studio, cx| {
                                                studio.settings.theme = chosen;
                                                chosen.apply(
                                                    studio.settings.palette,
                                                    Some(window),
                                                    cx,
                                                );
                                                if let Err(err) = studio.settings.save() {
                                                    warn!(error = %err, "failed to save GUI settings");
                                                }
                                                cx.notify();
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
                                                .child("Color Palette (Dark & Light)"),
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
                                            ThemePalette::ALL.iter().enumerate().map(
                                                |(ix, &palette)| {
                                                    let is_selected = palette == current_palette;
                                                    let (dark_bg, dark_acc, light_bg, light_acc) =
                                                        palette.preview_swatches();
                                                    let studio_for_palette = studio.clone();

                                                    ListItem::new(("palette-opt", ix))
                                                        .h(px(36.))
                                                        .px_2()
                                                        .rounded(cx.theme().radius)
                                                        .selected(is_selected)
                                                        .on_click(move |_, window, cx| {
                                                            studio_for_palette.update(
                                                                cx,
                                                                |studio, cx| {
                                                                    studio.settings.palette =
                                                                        palette;
                                                                    studio.settings.theme.apply(
                                                                        palette,
                                                                        Some(window),
                                                                        cx,
                                                                    );
                                                                    if let Err(err) =
                                                                        studio.settings.save()
                                                                    {
                                                                        warn!(error = %err, "failed to save GUI settings");
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            );
                                                        })
                                                        .child(
                                                            h_flex()
                                                                .w_full()
                                                                .items_center()
                                                                .justify_between()
                                                                .child(
                                                                    h_flex()
                                                                        .items_center()
                                                                        .gap_2()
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
                                                                            v_flex()
                                                                                .child(
                                                                                    div()
                                                                                        .text_xs()
                                                                                        .font_semibold()
                                                                                        .child(palette.display_name()),
                                                                                )
                                                                                .child(
                                                                                    div()
                                                                                        .text_xs()
                                                                                        .text_color(cx.theme().muted_foreground)
                                                                                        .child(format!(
                                                                                            "{} / {}",
                                                                                            palette.dark_theme_name(),
                                                                                            palette.light_theme_name()
                                                                                        )),
                                                                                ),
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
                                                },
                                            ),
                                        )),
                                ),
                        ),
                )
        });
    }

    fn on_tree_item_activated(
        &mut self,
        node_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.node_meta.get(node_id).cloned() else {
            return;
        };
        match kind {
            TreeNodeKind::ProjectRoot { project_ix } => {
                self.switch_project_tab(project_ix, window, cx);
            }
            TreeNodeKind::ConfigFile { project_ix, path } => {
                if self.model.active_project_ix != Some(project_ix) {
                    self.model.select_project(project_ix);
                    self.sync_output_preview(window, cx);
                }
                self.load_file_into_editor(&path, window, cx);
            }
            TreeNodeKind::SourceFile {
                project_ix,
                locale,
                path,
            } => {
                if self.model.active_project_ix != Some(project_ix) {
                    self.model.select_project(project_ix);
                    self.sync_output_preview(window, cx);
                }
                if let Some(proj) = self.model.active_project_mut() {
                    proj.active_file_locale = Some(locale);
                }
                self.load_file_into_editor(&path, window, cx);
            }
            TreeNodeKind::LocaleFolder { project_ix, .. } => {
                if self.model.active_project_ix != Some(project_ix) {
                    self.switch_project_tab(project_ix, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn set_output_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_output = visible;
        set_app_menus(self.show_output, self.show_diagnostics, cx);
        cx.notify();
    }

    fn set_diagnostics_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_diagnostics = visible;
        set_app_menus(self.show_output, self.show_diagnostics, cx);
        cx.notify();
    }

    fn panel_close_button(
        &self,
        id: &'static str,
        on_close: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Button::new(id)
            .xsmall()
            .ghost()
            .icon(IconName::X)
            .on_click(cx.listener(move |this, _, _, cx| on_close(this, cx)))
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (status_icon, status_tag) = self.build_status_badge(cx);

        TitleBar::new().child(
            h_flex()
                .w_full()
                .h_full()
                .self_stretch()
                .items_stretch()
                .justify_between()
                .pr_3()
                .child(self.render_project_tabs(cx))
                .child(
                    h_flex()
                        .flex_none()
                        .h_full()
                        .items_center()
                        .gap_1()
                        .pl_2()
                        .child(status_icon)
                        .child(status_tag),
                ),
        )
    }

    fn render_project_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_ix = self.model.active_project_ix;

        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_stretch()
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_none()
                    .h_full()
                    .items_center()
                    .px_1p5()
                    .border_l_1()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("add-project-tab-btn")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Plus)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_open_project_click(window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .id("open-projects-tab-bar")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_stretch()
                    .overflow_x_scroll()
                    .children(self.model.projects.iter().enumerate().map(|(ix, proj)| {
                        let is_active = active_ix == Some(ix);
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

                        h_flex()
                            .id(("project-tab", ix))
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
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.switch_project_tab(ix, window, cx);
                            }))
                            .child(status_icon)
                            .child(
                                div()
                                    .text_xs()
                                    .whitespace_nowrap()
                                    .when(is_active, |d| d.font_medium())
                                    .child(format!(
                                        "{} ({})",
                                        proj.config.project.name, proj.config.project.source_locale
                                    )),
                            )
                            .child(
                                Button::new(("close-proj-tab", ix))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::X)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_project_tab(ix, window, cx);
                                    })),
                            )
                    })),
            )
    }

    fn build_status_badge(&self, cx: &App) -> (Icon, Tag) {
        let status = self.model.status();
        let label = status.label();
        match status {
            CompileStatus::NoProject => (
                status_icon_for(status, cx),
                Tag::secondary().small().child(label),
            ),
            CompileStatus::UpToDate => (
                status_icon_for(status, cx),
                Tag::success().small().outline().child(label),
            ),
            CompileStatus::Dirty => (
                status_icon_for(status, cx),
                Tag::info().small().outline().child(label),
            ),
            CompileStatus::Compiling => (
                status_icon_for(status, cx),
                Tag::primary().small().outline().child(label),
            ),
            CompileStatus::Warnings(_) => (
                status_icon_for(status, cx),
                Tag::warning().small().outline().child(label),
            ),
            CompileStatus::Errors(_) => (
                status_icon_for(status, cx),
                Tag::danger().small().outline().child(label),
            ),
        }
    }

    fn render_left_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().clone();
        let node_meta = self.node_meta.clone();

        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(if self.model.projects.is_empty() {
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("No project loaded"),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .p_1()
                    .child(tree(&self.tree_state, move |ix, entry, selected, _, cx| {
                        let item_id = entry.item().id.to_string();
                        let icon = match node_meta.get(&item_id) {
                            Some(TreeNodeKind::ProjectRoot { .. }) => IconName::Languages,
                            Some(TreeNodeKind::ConfigFile { .. }) => IconName::FileCog,
                            Some(TreeNodeKind::LocaleFolder { .. }) => {
                                if entry.is_expanded() {
                                    IconName::FolderOpen
                                } else {
                                    IconName::Folder
                                }
                            }
                            Some(TreeNodeKind::SourceFile { .. }) | None => IconName::FileCode,
                        };
                        let indent = px((entry.depth() as f32) * 14.0 + 6.0);
                        let view_handle = view.clone();
                        let clicked_id = item_id.clone();

                        ListItem::new(ix)
                            .h(px(26.))
                            .pl(indent)
                            .pr_2()
                            .selected(selected)
                            .on_click(move |_, window, cx| {
                                view_handle.update(cx, |studio, cx| {
                                    studio.on_tree_item_activated(&clicked_id, window, cx);
                                });
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Icon::new(icon)
                                            .size_3p5()
                                            .text_color(cx.theme().muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .truncate()
                                            .child(entry.item().label.clone()),
                                    ),
                            )
                    }))
                    .into_any_element()
            })
    }

    fn render_center_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let header_path = self
            .model
            .active_file()
            .map(|p| {
                self.model
                    .active_project()
                    .and_then(|proj| p.strip_prefix(&proj.root_dir).ok())
                    .unwrap_or(p)
                    .display()
                    .to_string()
            })
            .unwrap_or_else(|| "No file selected".to_string());

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(IconName::FileCode).size_4())
                            .child(div().text_xs().font_semibold().child(header_path))
                            .when_some(self.model.active_file_locale().map(str::to_owned), |row, loc| {
                                row.child(Tag::secondary().small().child(loc))
                            }),
                    ),
            )
            .child(if self.model.active_file().is_some() {
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(&self.source_editor)
                            .bordered(false)
                            .size_full(),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child("Open a Polyglot project or create a sample workspace"),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("empty-open-btn")
                                    .xsmall()
                                    .text_xs()
                                    .primary()
                                    .icon(IconName::FolderOpen)
                                    .label("Open Project Folder")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.on_open_project_click(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("empty-sample-btn")
                                    .xsmall()
                                    .text_xs()
                                    .secondary()
                                    .icon(IconName::FilePlus)
                                    .label("Load Sample Project")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.on_new_sample_click(window, cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            })
    }

    fn render_right_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_resizable("polyglot-right-split")
            .child(
                resizable_panel()
                    .visible(self.show_output)
                    .child(self.render_output_preview(cx)),
            )
            .child(
                resizable_panel()
                    .visible(self.show_diagnostics)
                    .size(px(210.))
                    .size_range(px(110.)..px(480.))
                    .child(self.render_diagnostics_panel(cx)),
            )
    }

    fn render_output_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let targets = self
            .model
            .active_project()
            .and_then(|p| p.report.as_ref())
            .map(|r| r.targets.as_slice())
            .unwrap_or(&[]);

        let output_files = self
            .model
            .selected_target_result()
            .map(|t| t.files.as_slice())
            .unwrap_or(&[]);

        let selected_target_ix = self
            .model
            .active_project()
            .map(|p| p.selected_target_ix)
            .unwrap_or(0);
        let selected_output_file_ix = self
            .model
            .active_project()
            .map(|p| p.selected_output_file_ix)
            .unwrap_or(0);

        let selected_output_file_path = output_files
            .get(selected_output_file_ix)
            .or_else(|| output_files.first())
            .map(|f| f.relative_path.display().to_string());

        v_flex()
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .when(!targets.is_empty() || output_files.len() > 1, |root| {
                root.child(
                    v_flex()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .when(!targets.is_empty(), |col| {
                            col.child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            TabBar::new("target-tabs")
                                                .small()
                                                .selected_index(selected_target_ix)
                                                .children(
                                                    targets
                                                        .iter()
                                                        .map(|t| Tab::new().label(t.target_id.clone())),
                                                )
                                                .on_click(cx.listener(|this, ix, window, cx| {
                                                    if let Some(proj) =
                                                        this.model.active_project_mut()
                                                    {
                                                        proj.selected_target_ix = *ix;
                                                        proj.selected_output_file_ix = 0;
                                                    }
                                                    this.sync_output_preview(window, cx);
                                                    cx.notify();
                                                })),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .px_1()
                                            .child(self.panel_close_button(
                                                "close-output-btn",
                                                |this, cx| this.set_output_visible(false, cx),
                                                cx,
                                            )),
                                    ),
                            )
                        })
                        .when(output_files.len() > 1, |col| {
                            col.child(
                                div()
                                    .border_t_1()
                                    .border_color(cx.theme().border)
                                    .child(
                                        TabBar::new("output-file-tabs")
                                            .xsmall()
                                            .selected_index(selected_output_file_ix)
                                            .children(output_files.iter().map(|f| {
                                                Tab::new()
                                                    .label(f.relative_path.display().to_string())
                                            }))
                                            .on_click(cx.listener(|this, ix, window, cx| {
                                                if let Some(proj) = this.model.active_project_mut()
                                                {
                                                    proj.selected_output_file_ix = *ix;
                                                }
                                                this.sync_output_preview(window, cx);
                                                cx.notify();
                                            })),
                                    ),
                            )
                        }),
                )
            })
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.output_editor)
                        .readonly(true)
                        .bordered(false)
                        .size_full(),
                ),
            )
            .when(targets.is_empty(), |root| {
                root.child(
                    div()
                        .absolute()
                        .top_1()
                        .right_1p5()
                        .child(self.panel_close_button(
                            "close-output-empty-btn",
                            |this, cx| this.set_output_visible(false, cx),
                            cx,
                        )),
                )
            })
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .min_h(px(26.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().tab_bar)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(
                                selected_output_file_path
                                    .unwrap_or_else(|| "No compiled output".to_string()),
                            ),
                    )
                    .when_some(self.model.selected_target_result(), |row, t| {
                        row.child(Tag::secondary().small().child(t.format.display_name()))
                    }),
            )
    }

    fn render_diagnostics_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let diagnostics = self.model.active_diagnostics();
        let last_err = self.model.last_compile_error().map(str::to_owned);
        let err_count = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count();
        let warn_count = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count();

        v_flex()
            .size_full()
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
                            .child("DIAGNOSTICS & WARNINGS"),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Tag::danger()
                                    .small()
                                    .outline()
                                    .child(format!("{err_count} errors")),
                            )
                            .child(
                                Tag::warning()
                                    .small()
                                    .outline()
                                    .child(format!("{warn_count} warnings")),
                            )
                            .child(self.panel_close_button(
                                "close-diagnostics-btn",
                                |this, cx| this.set_diagnostics_visible(false, cx),
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .id("diagnostics-scroll")
                    .flex_1()
                    .overflow_y_scrollbar()
                    .p_2()
                    .child(
                        v_flex()
                            .gap_1()
                            .when_some(last_err.clone(), |col, msg| {
                                col.child(
                                    h_flex()
                                        .gap_2()
                                        .p_1p5()
                                        .rounded(cx.theme().radius)
                                        .bg(cx.theme().danger.opacity(0.12))
                                        .child(
                                            Icon::new(IconName::CircleX)
                                                .size_3p5()
                                                .text_color(cx.theme().danger),
                                        )
                                        .child(div().text_xs().child(msg)),
                                )
                            })
                            .when(diagnostics.is_empty() && last_err.is_none(), |col| {
                                col.child(
                                    div()
                                        .p_2()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("No warnings or errors."),
                                )
                            })
                            .children(diagnostics.into_iter().enumerate().map(|(ix, diag)| {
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
                                let file_to_open = diag.file.clone();
                                let diag_text = SharedString::from(diag.to_string());

                                h_flex()
                                    .id(("diag-row", ix))
                                    .items_start()
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .rounded(cx.theme().radius)
                                    .hover(|s| s.bg(cx.theme().accent))
                                    .when_some(file_to_open, |row, file| {
                                        row.cursor_pointer().on_click(cx.listener(
                                            move |studio, _, window, cx| {
                                                if file.exists() {
                                                    studio.load_file_into_editor(&file, window, cx);
                                                    studio.refresh_tree(cx);
                                                }
                                            },
                                        ))
                                    })
                                    .child(Icon::new(icon).size_3p5().text_color(icon_color))
                                    .child(div().text_xs().flex_1().child(diag_text))
                            })),
                    ),
            )
    }
}

impl Focusable for PolyglotStudio {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PolyglotStudio {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("polyglot-studio-root")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &OpenProject, window, cx| {
                this.on_open_project_click(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewSampleProject, window, cx| {
                this.on_new_sample_click(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseProjectTab, window, cx| {
                if let Some(ix) = this.model.active_project_ix {
                    this.close_project_tab(ix, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &BuildProject, window, cx| {
                if let Some(ix) = this.model.active_project_ix {
                    this.schedule_compile(ix, Duration::ZERO, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.on_open_settings_click(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleOutputPanel, _, cx| {
                this.set_output_visible(!this.show_output, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDiagnosticsPanel, _, cx| {
                this.set_diagnostics_visible(!this.show_diagnostics, cx);
            }))
            .on_action(cx.listener(|this, _: &NextProjectTab, window, cx| {
                let len = this.model.projects.len();
                if len > 1
                    && let Some(cur) = this.model.active_project_ix
                {
                    this.switch_project_tab((cur + 1) % len, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PrevProjectTab, window, cx| {
                let len = this.model.projects.len();
                if len > 1
                    && let Some(cur) = this.model.active_project_ix
                {
                    this.switch_project_tab((cur + len - 1) % len, window, cx);
                }
            }))
            .on_action(|_: &MinimizeWindow, window, _| {
                window.minimize_window();
            })
            .on_action(|_: &ZoomWindow, window, _| {
                window.zoom_window();
            })
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_toolbar(cx))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("polyglot-main-split")
                        .child(
                            resizable_panel()
                                .size(px(250.))
                                .size_range(px(170.)..px(420.))
                                .child(self.render_left_sidebar(cx)),
                        )
                        .child(resizable_panel().child(self.render_center_editor(cx)))
                        .child(
                            resizable_panel()
                                .visible(self.show_output || self.show_diagnostics)
                                .size(px(440.))
                                .size_range(px(280.)..px(720.))
                                .child(self.render_right_panel(cx)),
                        ),
                ),
            )
    }
}

fn descriptor_to_tree_item(desc: &TreeDescriptor) -> TreeItem {
    TreeItem::new(desc.id.clone(), desc.label.clone())
        .expanded(desc.expanded)
        .children(desc.children.iter().map(descriptor_to_tree_item))
}

fn status_icon_for(status: CompileStatus, cx: &App) -> Icon {
    match status {
        CompileStatus::NoProject => Icon::new(IconName::Circle)
            .size_3p5()
            .text_color(cx.theme().muted_foreground),
        CompileStatus::UpToDate => Icon::new(IconName::CircleCheck)
            .size_3p5()
            .text_color(cx.theme().success),
        CompileStatus::Dirty => Icon::new(IconName::CircleDot)
            .size_3p5()
            .text_color(cx.theme().info),
        CompileStatus::Compiling => Icon::new(IconName::LoaderCircle)
            .size_3p5()
            .text_color(cx.theme().primary),
        CompileStatus::Warnings(_) => Icon::new(IconName::TriangleAlert)
            .size_3p5()
            .text_color(cx.theme().warning),
        CompileStatus::Errors(_) => Icon::new(IconName::CircleX)
            .size_3p5()
            .text_color(cx.theme().danger),
    }
}

fn swatch_dot(hex: &str, cx: &App) -> impl IntoElement {
    let color = parse_hex_color(hex);
    div()
        .w(px(11.))
        .h(px(11.))
        .rounded(px(3.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(color)
}

fn parse_hex_color(hex: &str) -> Hsla {
    let trimmed = hex.trim_start_matches('#');
    if trimmed.len() >= 6
        && let Ok(val) = u32::from_str_radix(&trimmed[..6], 16)
    {
        return rgb(val).into();
    }
    rgb(0x888888).into()
}
