//! Centered multi-step Import Wizard modal for scanning a folder of localizations
//! (single or mixed formats), picking the source language, and emitting a new Polyglot project
//! in ICU MessageFormat 2 (`.mf2`, default) or Project Fluent (`.ftl`).

use crate::i18n::{keys, source_format_label, t, target_format_label, tf};
use crate::{text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, list, px,
};
use polyglot_core::{
    DiscoveredImportFile, DuplicateKeyCandidate, DuplicateKeyReport, DuplicateKeyStrategy,
    ImportDuplicateAnalysis, ImportOptions, ImportSelection, KeyConflictResolution, ScanResult,
    SourceFormat, analyze_import_duplicates, import_sources, scan_directory_for_imports,
    write_imported_project,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MODAL_WIDTH_PX: f32 = 680.0;
const MODAL_MAX_HEIGHT_PX: f32 = 680.0;
const LIST_MAX_HEIGHT_PX: f32 = 260.0;
const LIST_OVERDRAW_PX: f32 = 300.0;

/// Events emitted by [`ImportWizardModal`] back to [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportWizardEvent {
    /// Emitted when the modal is closed or cancelled.
    Closed,
    /// Emitted when the user requests a folder picker for the source directory.
    PickSourceFolder,
    /// Emitted when the user requests a folder picker for the destination directory.
    PickDestFolder,
    /// Emitted after localization files are imported into a new project.
    ImportCompleted {
        /// Path to the generated `polyglot.toml` configuration file.
        config_path: PathBuf,
        /// Number of imported localization files written.
        file_count: usize,
        /// Display name of the newly created project.
        project_name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WizardStep {
    SelectFolder,
    ReviewFiles,
    ResolveDuplicates,
    ConfigureOutput,
}

#[derive(Debug, Clone)]
struct SelectableFile {
    discovered: DiscoveredImportFile,
    selected: bool,
}

/// Centered modal wizard for importing localizations from any supported format into a new project.
pub struct ImportWizardModal {
    focus_handle: FocusHandle,
    step: WizardStep,
    scan_result: Option<ScanResult>,
    files: Vec<SelectableFile>,
    source_locale: Option<String>,
    dest_dir: Option<PathBuf>,
    output_format: SourceFormat,
    include_comments: bool,
    add_imported_targets: bool,
    project_name_input: Entity<InputState>,
    duplicate_analysis: ImportDuplicateAnalysis,
    duplicate_strategy: DuplicateKeyStrategy,
    key_resolutions: BTreeMap<String, KeyConflictResolution>,
    error_message: Option<String>,
    files_list_state: ListState,
    conflicts_list_state: ListState,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ImportWizardEvent> for ImportWizardModal {}

impl Focusable for ImportWizardModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ImportWizardModal {
    /// Creates a new [`ImportWizardModal`] positioned at the initial folder-selection step.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let project_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::IMPORT_WIZARD_PROJECT_NAME_PLACEHOLDER))
        });
        let name_sub = cx.subscribe_in(
            &project_name_input,
            window,
            |this, _state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.error_message = None;
                    cx.notify();
                }
            },
        );
        Self {
            focus_handle: cx.focus_handle(),
            step: WizardStep::SelectFolder,
            scan_result: None,
            files: Vec::new(),
            source_locale: None,
            dest_dir: None,
            output_format: SourceFormat::IcuV2,
            include_comments: true,
            add_imported_targets: true,
            project_name_input,
            duplicate_analysis: ImportDuplicateAnalysis::default(),
            duplicate_strategy: DuplicateKeyStrategy::Deduplicate,
            key_resolutions: BTreeMap::new(),
            error_message: None,
            files_list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            conflicts_list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            _subscriptions: vec![name_sub],
        }
    }

    /// Resets the wizard to Step 1 and focuses the modal.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = WizardStep::SelectFolder;
        self.scan_result = None;
        self.files.clear();
        self.files_list_state.reset(0);
        self.source_locale = None;
        self.dest_dir = None;
        self.output_format = SourceFormat::IcuV2;
        self.include_comments = true;
        self.add_imported_targets = true;
        self.duplicate_analysis = ImportDuplicateAnalysis::default();
        self.conflicts_list_state.reset(0);
        self.duplicate_strategy = DuplicateKeyStrategy::Deduplicate;
        self.key_resolutions.clear();
        self.error_message = None;
        self.project_name_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Scans `source_dir` for supported localization files and advances to Step 2 if any are found.
    pub fn load_source_folder(
        &mut self,
        source_dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match scan_directory_for_imports(source_dir) {
            Ok(scan) => {
                if scan.files.is_empty() {
                    self.error_message = Some(tf(
                        keys::IMPORT_WIZARD_NO_FILES,
                        &[("path", source_dir.display().to_string().into())],
                    ));
                    cx.notify();
                    return;
                }
                self.files = scan
                    .files
                    .iter()
                    .cloned()
                    .map(|discovered| SelectableFile {
                        discovered,
                        selected: true,
                    })
                    .collect();
                self.source_locale = scan.suggested_source_locale.clone();
                self.scan_result = Some(scan);
                self.error_message = None;
                self.step = WizardStep::ReviewFiles;
                self.files_list_state.reset(self.files.len());
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            Err(err) => {
                self.error_message = Some(tf(
                    keys::IMPORT_WIZARD_SCAN_ERROR,
                    &[("error", err.to_string().into())],
                ));
                cx.notify();
            }
        }
    }

    /// Sets the parent destination folder where the new project subfolder will be created.
    pub fn set_dest_folder(&mut self, dest_dir: PathBuf, cx: &mut Context<Self>) {
        self.dest_dir = Some(dest_dir);
        self.error_message = None;
        cx.notify();
    }

    /// Returns the current project name entered in the wizard.
    pub fn project_name(&self, cx: &App) -> String {
        self.project_name_input.read(cx).value().to_string()
    }

    /// Sets the project name input value and clears any validation error.
    pub fn set_project_name(
        &mut self,
        name: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = name.into();
        self.project_name_input.update(cx, |inp, cx| {
            inp.set_value(name, window, cx);
        });
        self.error_message = None;
        cx.notify();
    }

    /// Computes `<dest_dir>/<sanitized_project_name>` when both a destination folder and a valid
    /// project name have been entered.
    pub fn resolved_project_dir(&self, cx: &App) -> Option<PathBuf> {
        let dest_dir = self.dest_dir.as_ref()?;
        let folder_name = sanitize_project_dir_name(&self.project_name_input.read(cx).value())?;
        Some(dest_dir.join(folder_name))
    }

    /// Returns the total number of localization files discovered during the scan.
    pub fn discovered_file_count(&self) -> usize {
        self.files.len()
    }

    /// Returns the number of discovered files currently selected for import.
    pub fn selected_file_count(&self) -> usize {
        self.files.iter().filter(|f| f.selected).count()
    }

    /// Returns the currently selected source locale, if any.
    pub fn selected_source_locale(&self) -> Option<&str> {
        self.source_locale.as_deref()
    }

    /// Sets the source locale used for the imported project.
    pub fn set_source_locale(&mut self, locale: String, cx: &mut Context<Self>) {
        self.source_locale = Some(locale);
        self.error_message = None;
        cx.notify();
    }

    /// Sets the output source format for the imported project.
    pub fn set_output_format(&mut self, format: SourceFormat, cx: &mut Context<Self>) {
        self.output_format = format;
        cx.notify();
    }

    /// Returns the total number of duplicate keys found in the selected files.
    pub fn duplicate_count(&self) -> usize {
        self.duplicate_analysis.total_count()
    }

    /// Returns the number of duplicate keys whose values conflict across files.
    pub fn conflicting_duplicate_count(&self) -> usize {
        self.duplicate_analysis.conflicting_count()
    }

    /// Sets the global strategy for handling duplicate keys and clears per-key overrides.
    pub fn set_duplicate_strategy(
        &mut self,
        strategy: DuplicateKeyStrategy,
        cx: &mut Context<Self>,
    ) {
        self.duplicate_strategy = strategy;
        self.key_resolutions.clear();
        self.error_message = None;
        cx.notify();
    }

    /// Records a per-key conflict resolution for `key`.
    pub fn set_key_resolution(
        &mut self,
        key: String,
        resolution: KeyConflictResolution,
        cx: &mut Context<Self>,
    ) {
        self.key_resolutions.insert(key, resolution);
        self.error_message = None;
        cx.notify();
    }

    /// Analyzes selected files for duplicate keys and advances either to the duplicate conflict
    /// resolver step (when duplicates exist) or directly to output configuration.
    pub fn advance_from_review(&mut self, cx: &mut Context<Self>) {
        let Some(source_locale) = self.source_locale.clone() else {
            return;
        };
        let selections = self.selected_import_selections();
        if selections.is_empty() {
            return;
        }
        match analyze_import_duplicates(&selections, &source_locale, self.output_format) {
            Ok(analysis) => {
                self.key_resolutions.clear();
                self.error_message = None;
                if analysis.is_empty() {
                    self.duplicate_analysis = analysis;
                    self.conflicts_list_state.reset(0);
                    self.step = WizardStep::ConfigureOutput;
                } else {
                    let count = analysis.duplicates.len();
                    self.duplicate_analysis = analysis;
                    self.conflicts_list_state.reset(count);
                    self.step = WizardStep::ResolveDuplicates;
                }
                cx.notify();
            }
            Err(err) => {
                self.error_message = Some(tf(
                    keys::IMPORT_WIZARD_IMPORT_ERROR,
                    &[("error", err.to_string().into())],
                ));
                cx.notify();
            }
        }
    }

    fn selected_import_selections(&self) -> Vec<ImportSelection> {
        self.files
            .iter()
            .filter(|f| f.selected)
            .map(|f| ImportSelection {
                path: f.discovered.path.clone(),
                format: f.discovered.format,
                logical_stem: Some(f.discovered.logical_stem.clone()),
                locale_override: None,
            })
            .collect()
    }

    /// Executes the import using the configured options and emits [`ImportWizardEvent::ImportCompleted`] on success.
    pub fn execute_import(&mut self, cx: &mut Context<Self>) {
        let project_name = self.project_name_input.read(cx).value().trim().to_string();
        if project_name.is_empty() {
            return;
        }
        let Some(project_dir) = self.resolved_project_dir(cx) else {
            return;
        };
        if project_dir.join("polyglot.toml").exists() {
            self.error_message = Some(tf(
                keys::IMPORT_WIZARD_DEST_EXISTS,
                &[("path", project_dir.display().to_string().into())],
            ));
            cx.notify();
            return;
        }
        let Some(source_locale) = self.source_locale.clone() else {
            return;
        };
        let selections = self.selected_import_selections();
        if selections.is_empty() {
            return;
        }

        let options = ImportOptions {
            project_name,
            source_locale,
            output_format: self.output_format,
            include_comments: self.include_comments,
            add_imported_targets: self.add_imported_targets,
            selected_files: selections,
            duplicate_strategy: self.duplicate_strategy,
            key_resolutions: self.key_resolutions.clone(),
        };

        match import_sources(&options).and_then(|res| {
            let cfg_path = write_imported_project(&project_dir, &res)?;
            Ok((cfg_path, res.files.len(), res.config.project.name))
        }) {
            Ok((config_path, file_count, project_name)) => {
                self.error_message = None;
                cx.emit(ImportWizardEvent::ImportCompleted {
                    config_path,
                    file_count,
                    project_name,
                });
                cx.notify();
            }
            Err(err) => {
                self.error_message = Some(tf(
                    keys::IMPORT_WIZARD_IMPORT_ERROR,
                    &[("error", err.to_string().into())],
                ));
                cx.notify();
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(ImportWizardEvent::Closed);
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.function {
            return;
        }
        if event.keystroke.key.as_str() == "escape" {
            self.close(cx);
            cx.stop_propagation();
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(IconName::FolderOpen)
                            .size_4()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::IMPORT_WIZARD_TITLE)),
                    ),
            )
            .child(with_tooltip(
                "import-wizard-close-tip",
                t(keys::TOOLTIP_MODAL_CLOSE),
                Button::new("import-wizard-close-btn")
                    .accessibility_id("import-wizard.close")
                    .accessibility_label(t(keys::TOOLTIP_MODAL_CLOSE))
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close(cx);
                    })),
            ))
    }

    fn render_select_folder_step(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .id("import-wizard-step-folder")
            .test_support()
            .p_5()
            .gap_4()
            .items_center()
            .child(
                Icon::new(IconName::FolderOpen)
                    .size_8()
                    .text_color(cx.theme().primary),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::IMPORT_WIZARD_STEP_FOLDER)),
            )
            .when_some(self.error_message.clone(), |col, err| {
                col.child(
                    div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.45))
                        .bg(cx.theme().danger.opacity(0.10))
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(err),
                )
            })
            .child(with_tooltip(
                "import-wizard-pick-source-tip",
                t(keys::TOOLTIP_IMPORT_PICK_SOURCE),
                Button::new("import-wizard-pick-source-btn")
                    .accessibility_id("import-wizard.pick-source")
                    .accessibility_label(t(keys::IMPORT_WIZARD_PICK_FOLDER_BTN))
                    .primary()
                    .icon(IconName::FolderOpen)
                    .label(t(keys::IMPORT_WIZARD_PICK_FOLDER_BTN))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(ImportWizardEvent::PickSourceFolder);
                    })),
            ))
            .into_any_element()
    }

    fn render_review_files_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected_count = self.selected_file_count();
        let total_count = self.files.len();
        let summary_label = tf(
            keys::IMPORT_WIZARD_FOUND_SUMMARY,
            &[
                ("selected", selected_count.into()),
                ("total", total_count.into()),
            ],
        );
        let candidates = self
            .scan_result
            .as_ref()
            .map(|s| s.candidate_locales.clone())
            .unwrap_or_default();
        let can_next = selected_count > 0 && self.source_locale.is_some();
        let file_list_h = (self.files.len() as f32 * 40.0 + 12.0).clamp(52.0, LIST_MAX_HEIGHT_PX);
        let view = cx.entity().clone();

        v_flex()
            .id("import-wizard-step-review")
            .test_support()
            .p_4()
            .gap_3()
            .child(self.render_source_language_picker(&candidates, cx))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary_label),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(with_tooltip(
                                "import-wizard-select-all-tip",
                                t(keys::TOOLTIP_IMPORT_SELECT_ALL),
                                Button::new("import-wizard-select-all-btn")
                                    .accessibility_id("import-wizard.select-all")
                                    .ghost()
                                    .xsmall()
                                    .label(t(keys::IMPORT_WIZARD_SELECT_ALL))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        for f in &mut this.files {
                                            f.selected = true;
                                        }
                                        cx.notify();
                                    })),
                            ))
                            .child(with_tooltip(
                                "import-wizard-deselect-all-tip",
                                t(keys::TOOLTIP_IMPORT_DESELECT_ALL),
                                Button::new("import-wizard-deselect-all-btn")
                                    .accessibility_id("import-wizard.deselect-all")
                                    .ghost()
                                    .xsmall()
                                    .label(t(keys::IMPORT_WIZARD_DESELECT_ALL))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        for f in &mut this.files {
                                            f.selected = false;
                                        }
                                        cx.notify();
                                    })),
                            )),
                    ),
            )
            .child(
                div()
                    .id("import-wizard-file-list")
                    .accessibility_id("import-wizard.file-list")
                    .relative()
                    .w_full()
                    .h(px(file_list_h))
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .overflow_hidden()
                    .child(
                        list(self.files_list_state.clone(), move |ix, _window, cx| {
                            view.update(cx, |this, cx| {
                                this.render_virtual_discovered_file_row(ix, cx)
                            })
                        })
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.files_list_state),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .pt_1()
                    .child(with_tooltip(
                        "import-wizard-review-back-tip",
                        t(keys::TOOLTIP_IMPORT_BACK),
                        Button::new("import-wizard-review-back-btn")
                            .accessibility_id("import-wizard.review.back")
                            .outline()
                            .small()
                            .label(t(keys::IMPORT_WIZARD_BACK_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step = WizardStep::SelectFolder;
                                this.error_message = None;
                                cx.notify();
                            })),
                    ))
                    .child(with_tooltip(
                        "import-wizard-review-next-tip",
                        t(keys::TOOLTIP_IMPORT_NEXT),
                        Button::new("import-wizard-review-next-btn")
                            .accessibility_id("import-wizard.review.next")
                            .primary()
                            .small()
                            .disabled(!can_next)
                            .label(t(keys::IMPORT_WIZARD_NEXT_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.advance_from_review(cx);
                            })),
                    )),
            )
            .into_any_element()
    }

    fn render_source_language_picker(
        &self,
        candidates: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut buttons = Vec::with_capacity(candidates.len());
        for loc in candidates {
            let is_selected = self.source_locale.as_deref() == Some(loc.as_str());
            let loc_owned = loc.clone();
            let tip = tf(
                keys::TOOLTIP_IMPORT_SOURCE_LANGUAGE,
                &[("locale", loc.as_str().into())],
            );
            let btn = Button::new(SharedString::from(format!("import-src-lang-{loc}")))
                .accessibility_id(format!("import-wizard.source-lang.{loc}"))
                .accessibility_label(tip.clone())
                .xsmall()
                .label(loc.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_source_locale(loc_owned.clone(), cx);
                }));
            let styled_btn = if is_selected {
                btn.primary()
            } else {
                btn.outline()
            };
            buttons.push(with_tooltip(
                SharedString::from(format!("import-src-lang-tip-{loc}")),
                tip,
                styled_btn,
            ));
        }

        v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::IMPORT_WIZARD_SOURCE_LANGUAGE_LABEL)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::IMPORT_WIZARD_SOURCE_LANGUAGE_HINT)),
            )
            .child(h_flex().flex_wrap().gap_1p5().pt_0p5().children(buttons))
    }

    fn render_virtual_discovered_file_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.files.get(ix) else {
            return div().into_any_element();
        };
        let is_first = ix == 0;
        let is_last = ix + 1 == self.files.len();
        div()
            .w_full()
            .px_1p5()
            .when(is_first, |el| el.pt_1p5())
            .pb(if is_last { px(6.) } else { px(4.) })
            .child(self.render_discovered_file_row(ix, item, cx))
            .into_any_element()
    }

    fn render_discovered_file_row(
        &self,
        ix: usize,
        item: &SelectableFile,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rel_text = item
            .discovered
            .relative_path
            .to_string_lossy()
            .replace('\\', "/");
        let fmt_label = target_format_label(item.discovered.format);
        let locs_label = if item.discovered.detected_locales.is_empty() {
            self.source_locale
                .clone()
                .unwrap_or_else(|| "default".to_string())
        } else {
            item.discovered.detected_locales.join(", ")
        };

        h_flex()
            .id(("import-wizard-file-row", ix))
            .accessibility_id(format!("import-wizard.file.{ix}"))
            .aria_label(format!("{rel_text} ({fmt_label})"))
            .w_full()
            .px_2p5()
            .py_1p5()
            .gap_2()
            .items_center()
            .justify_between()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .bg(if item.selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().background
            })
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.35)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(entry) = this.files.get_mut(ix) {
                    entry.selected = !entry.selected;
                    cx.notify();
                }
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(if item.selected {
                            IconName::Check
                        } else {
                            IconName::Square
                        })
                        .size_3p5()
                        .text_color(if item.selected {
                            cx.theme().primary
                        } else {
                            cx.theme().muted_foreground
                        }),
                    )
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(SharedString::from(rel_text)),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Tag::secondary()
                            .xsmall()
                            .child(SharedString::from(locs_label)),
                    )
                    .child(
                        Tag::secondary()
                            .xsmall()
                            .child(SharedString::from(fmt_label)),
                    ),
            )
            .into_any_element()
    }

    fn effective_resolution_for_key(
        &self,
        report: &DuplicateKeyReport,
    ) -> Option<KeyConflictResolution> {
        if let Some(explicit) = self.key_resolutions.get(&report.key) {
            return Some(explicit.clone());
        }
        match self.duplicate_strategy {
            DuplicateKeyStrategy::Deduplicate => report
                .candidates
                .first()
                .map(|c| KeyConflictResolution::KeepStem(c.stem.clone())),
            DuplicateKeyStrategy::PrefixWithStem => Some(KeyConflictResolution::PrefixWithStem),
            DuplicateKeyStrategy::KeepAll => None,
        }
    }

    fn render_resolve_duplicates_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let total = self.duplicate_analysis.total_count();
        let conflicting = self.duplicate_analysis.conflicting_count();
        let identical = self.duplicate_analysis.identical_count();
        let summary = tf(
            keys::IMPORT_WIZARD_DUPLICATES_SUMMARY,
            &[
                ("total", total.into()),
                ("conflicting", conflicting.into()),
                ("identical", identical.into()),
            ],
        );

        let conflicts_list_h = (self.duplicate_analysis.duplicates.len() as f32 * 124.0 + 16.0)
            .clamp(96.0, LIST_MAX_HEIGHT_PX);
        let view = cx.entity().clone();

        v_flex()
            .id("import-wizard-step-duplicates")
            .test_support()
            .p_4()
            .gap_3()
            .child(
                v_flex()
                    .w_full()
                    .px_3()
                    .py_2()
                    .gap_0p5()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().warning.opacity(0.45))
                    .bg(cx.theme().warning.opacity(0.10))
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(summary),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::IMPORT_WIZARD_DUPLICATES_HINT)),
                    ),
            )
            .child(self.render_duplicate_strategy_picker(cx))
            .child(
                div()
                    .id("import-wizard-duplicates-list")
                    .accessibility_id("import-wizard.duplicates.list")
                    .relative()
                    .w_full()
                    .h(px(conflicts_list_h))
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .overflow_hidden()
                    .child(
                        list(self.conflicts_list_state.clone(), move |ix, _window, cx| {
                            view.update(cx, |this, cx| {
                                this.render_virtual_duplicate_key_card(ix, cx)
                            })
                        })
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.conflicts_list_state),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .pt_1()
                    .child(with_tooltip(
                        "import-wizard-dup-back-tip",
                        t(keys::TOOLTIP_IMPORT_BACK),
                        Button::new("import-wizard-dup-back-btn")
                            .accessibility_id("import-wizard.duplicates.back")
                            .outline()
                            .small()
                            .label(t(keys::IMPORT_WIZARD_BACK_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step = WizardStep::ReviewFiles;
                                this.error_message = None;
                                cx.notify();
                            })),
                    ))
                    .child(with_tooltip(
                        "import-wizard-dup-next-tip",
                        t(keys::TOOLTIP_IMPORT_NEXT),
                        Button::new("import-wizard-dup-next-btn")
                            .accessibility_id("import-wizard.duplicates.next")
                            .primary()
                            .small()
                            .label(t(keys::IMPORT_WIZARD_NEXT_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step = WizardStep::ConfigureOutput;
                                this.error_message = None;
                                cx.notify();
                            })),
                    )),
            )
            .into_any_element()
    }

    fn render_duplicate_strategy_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let strategies = [
            (
                DuplicateKeyStrategy::Deduplicate,
                "import-dup-dedup-btn",
                "import-wizard.dup-strategy.deduplicate",
                "import-dup-dedup-tip",
                t(keys::IMPORT_WIZARD_DUP_STRATEGY_DEDUPLICATE),
                t(keys::TOOLTIP_IMPORT_DUP_DEDUPLICATE),
            ),
            (
                DuplicateKeyStrategy::PrefixWithStem,
                "import-dup-prefix-btn",
                "import-wizard.dup-strategy.prefix",
                "import-dup-prefix-tip",
                t(keys::IMPORT_WIZARD_DUP_STRATEGY_PREFIX),
                t(keys::TOOLTIP_IMPORT_DUP_PREFIX),
            ),
            (
                DuplicateKeyStrategy::KeepAll,
                "import-dup-keep-btn",
                "import-wizard.dup-strategy.keep",
                "import-dup-keep-tip",
                t(keys::IMPORT_WIZARD_DUP_STRATEGY_KEEP),
                t(keys::TOOLTIP_IMPORT_DUP_KEEP),
            ),
        ];

        let mut btns = Vec::with_capacity(strategies.len());
        for (strategy, id, acc_id, tip_id, label, tip) in strategies {
            let selected = self.duplicate_strategy == strategy && self.key_resolutions.is_empty();
            let btn = Button::new(id)
                .accessibility_id(acc_id)
                .accessibility_label(label.clone())
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_duplicate_strategy(strategy, cx);
                }));
            let styled = if selected {
                btn.primary()
            } else {
                btn.outline()
            };
            btns.push(with_tooltip(tip_id, tip, styled));
        }

        v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::IMPORT_WIZARD_DUP_STRATEGY_LABEL)),
            )
            .child(h_flex().flex_wrap().gap_1p5().children(btns))
    }

    fn render_virtual_duplicate_key_card(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(report) = self.duplicate_analysis.duplicates.get(ix) else {
            return div().into_any_element();
        };
        let is_first = ix == 0;
        div()
            .w_full()
            .px_2()
            .when(is_first, |el| el.pt_2())
            .pb_2()
            .child(self.render_duplicate_key_card(ix, report, cx))
            .into_any_element()
    }

    fn render_duplicate_key_card(
        &self,
        ix: usize,
        report: &DuplicateKeyReport,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let effective = self.effective_resolution_for_key(report);
        let is_prefixed = matches!(effective, Some(KeyConflictResolution::PrefixWithStem));
        let key_owned = report.key.clone();
        let prefix_tip = tf(
            keys::TOOLTIP_IMPORT_DUP_PREFIX_KEY,
            &[("key", report.key.as_str().into())],
        );

        let prefix_btn = Button::new(SharedString::from(format!("import-dup-prefix-key-{ix}")))
            .accessibility_id(format!("import-wizard.conflict.{ix}.prefix"))
            .accessibility_label(prefix_tip.clone())
            .xsmall()
            .label(t(keys::IMPORT_WIZARD_DUP_PREFIX_KEY_BTN))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_key_resolution(
                    key_owned.clone(),
                    KeyConflictResolution::PrefixWithStem,
                    cx,
                );
            }));
        let styled_prefix_btn = if is_prefixed {
            prefix_btn.primary()
        } else {
            prefix_btn.outline()
        };

        let badge = if report.has_value_conflict {
            Tag::danger()
                .xsmall()
                .child(t(keys::IMPORT_WIZARD_DUP_BADGE_CONFLICT))
        } else {
            Tag::secondary()
                .xsmall()
                .child(t(keys::IMPORT_WIZARD_DUP_BADGE_IDENTICAL))
        };

        let mut candidate_rows = Vec::with_capacity(report.candidates.len());
        for (c_ix, cand) in report.candidates.iter().enumerate() {
            let is_winner = matches!(
                effective.as_ref(),
                Some(KeyConflictResolution::KeepStem(stem)) if stem == &cand.stem
            );
            candidate_rows.push(self.render_duplicate_candidate_row(
                ix,
                c_ix,
                &report.key,
                cand,
                is_winner,
                is_prefixed,
                cx,
            ));
        }

        v_flex()
            .id(("import-wizard-conflict-card", ix))
            .w_full()
            .p_2()
            .gap_1p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.15))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .min_w_0()
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(SharedString::from(report.key.clone())),
                            )
                            .child(badge),
                    )
                    .child(with_tooltip(
                        SharedString::from(format!("import-dup-prefix-key-tip-{ix}")),
                        prefix_tip,
                        styled_prefix_btn,
                    )),
            )
            .child(v_flex().gap_1().children(candidate_rows))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_duplicate_candidate_row(
        &self,
        key_ix: usize,
        cand_ix: usize,
        key: &str,
        cand: &DuplicateKeyCandidate,
        is_winner: bool,
        is_prefixed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key_owned = key.to_string();
        let stem_owned = cand.stem.clone();
        let fmt_label = target_format_label(cand.format);
        let tip = tf(
            keys::TOOLTIP_IMPORT_DUP_KEEP_STEM,
            &[("key", key.into()), ("stem", cand.stem.as_str().into())],
        );

        let row = h_flex()
            .id(("import-wizard-cand", key_ix * 100 + cand_ix))
            .accessibility_id(format!(
                "import-wizard.conflict.{key_ix}.candidate.{cand_ix}"
            ))
            .aria_label(tip.clone())
            .w_full()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .justify_between()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .bg(if is_winner || is_prefixed {
                cx.theme().primary.opacity(0.10)
            } else {
                cx.theme().background
            })
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.35)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_key_resolution(
                    key_owned.clone(),
                    KeyConflictResolution::KeepStem(stem_owned.clone()),
                    cx,
                );
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(if is_winner || is_prefixed {
                            IconName::Check
                        } else {
                            IconName::Square
                        })
                        .size_3p5()
                        .text_color(if is_winner || is_prefixed {
                            cx.theme().primary
                        } else {
                            cx.theme().muted_foreground
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(SharedString::from(cand.preview.clone())),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .child(
                        Tag::secondary()
                            .xsmall()
                            .child(SharedString::from(cand.stem.clone())),
                    )
                    .child(
                        Tag::secondary()
                            .xsmall()
                            .child(SharedString::from(fmt_label)),
                    ),
            );

        with_tooltip(
            SharedString::from(format!("import-cand-tip-{key_ix}-{cand_ix}")),
            tip,
            row,
        )
        .into_any_element()
    }

    fn render_configure_output_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let dest_text = self
            .dest_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| t(keys::IMPORT_WIZARD_DEST_FOLDER_PLACEHOLDER));
        let resolved_dir = self.resolved_project_dir(cx);
        let can_import = resolved_dir.is_some();

        v_flex()
            .id("import-wizard-step-output")
            .test_support()
            .p_4()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::IMPORT_WIZARD_PROJECT_NAME_LABEL)),
                    )
                    .child(
                        Input::new(&self.project_name_input)
                            .accessibility_id("import-wizard.project-name")
                            .aria_label(t(keys::IMPORT_WIZARD_PROJECT_NAME_LABEL))
                            .small(),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::IMPORT_WIZARD_DEST_FOLDER_LABEL)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(cx.theme().radius)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .bg(cx.theme().secondary.opacity(0.25))
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xs()
                                    .text_color(if self.dest_dir.is_some() {
                                        cx.theme().foreground
                                    } else {
                                        cx.theme().muted_foreground
                                    })
                                    .truncate()
                                    .child(SharedString::from(dest_text)),
                            )
                            .child(with_tooltip(
                                "import-wizard-pick-dest-tip",
                                t(keys::TOOLTIP_IMPORT_PICK_DEST),
                                Button::new("import-wizard-pick-dest-btn")
                                    .accessibility_id("import-wizard.pick-dest")
                                    .accessibility_label(t(keys::TOOLTIP_IMPORT_PICK_DEST))
                                    .outline()
                                    .small()
                                    .icon(IconName::FolderOpen)
                                    .label(t(keys::IMPORT_WIZARD_PICK_FOLDER_BTN))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(ImportWizardEvent::PickDestFolder);
                                    })),
                            )),
                    )
                    .when_some(resolved_dir, |col, path| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(SharedString::from(tf(
                                    keys::IMPORT_WIZARD_RESOLVED_PATH,
                                    &[("path", path.display().to_string().into())],
                                ))),
                        )
                    }),
            )
            .child(self.render_format_selector(cx))
            .child(self.render_option_switches(cx))
            .when_some(self.error_message.clone(), |col, err| {
                col.child(
                    div()
                        .w_full()
                        .px_3()
                        .py_2()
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
                h_flex()
                    .w_full()
                    .justify_between()
                    .pt_1()
                    .child(with_tooltip(
                        "import-wizard-output-back-tip",
                        t(keys::TOOLTIP_IMPORT_BACK),
                        Button::new("import-wizard-output-back-btn")
                            .accessibility_id("import-wizard.output.back")
                            .outline()
                            .small()
                            .label(t(keys::IMPORT_WIZARD_BACK_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step = if this.duplicate_analysis.is_empty() {
                                    WizardStep::ReviewFiles
                                } else {
                                    WizardStep::ResolveDuplicates
                                };
                                this.error_message = None;
                                cx.notify();
                            })),
                    ))
                    .child(with_tooltip(
                        "import-wizard-submit-tip",
                        t(keys::TOOLTIP_IMPORT_SUBMIT),
                        Button::new("import-wizard-submit-btn")
                            .accessibility_id("import-wizard.submit")
                            .primary()
                            .small()
                            .disabled(!can_import)
                            .label(t(keys::IMPORT_WIZARD_IMPORT_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.execute_import(cx);
                            })),
                    )),
            )
            .into_any_element()
    }

    fn render_format_selector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mf2_label = source_format_label(SourceFormat::IcuV2);
        let ftl_label = source_format_label(SourceFormat::Fluent);
        let mf2_tip = tf(
            keys::TOOLTIP_IMPORT_FORMAT_OPTION,
            &[("format", mf2_label.as_str().into())],
        );
        let ftl_tip = tf(
            keys::TOOLTIP_IMPORT_FORMAT_OPTION,
            &[("format", ftl_label.as_str().into())],
        );

        let mf2_btn = Button::new("import-format-mf2-btn")
            .accessibility_id("import-wizard.format.icu-v2")
            .accessibility_label(mf2_label.clone())
            .small()
            .label(mf2_label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_output_format(SourceFormat::IcuV2, cx);
            }));
        let ftl_btn = Button::new("import-format-ftl-btn")
            .accessibility_id("import-wizard.format.fluent")
            .accessibility_label(ftl_label.clone())
            .small()
            .label(ftl_label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_output_format(SourceFormat::Fluent, cx);
            }));

        v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::IMPORT_WIZARD_OUTPUT_FORMAT_LABEL)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(with_tooltip(
                        "import-format-mf2-tip",
                        mf2_tip,
                        if self.output_format == SourceFormat::IcuV2 {
                            mf2_btn.primary()
                        } else {
                            mf2_btn.outline()
                        },
                    ))
                    .child(with_tooltip(
                        "import-format-ftl-tip",
                        ftl_tip,
                        if self.output_format == SourceFormat::Fluent {
                            ftl_btn.primary()
                        } else {
                            ftl_btn.outline()
                        },
                    )),
            )
    }

    fn render_option_switches(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_2()
            .child(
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
                    .bg(cx.theme().secondary.opacity(0.2))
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
                                    .child(t(keys::IMPORT_WIZARD_PRESERVE_COMMENTS)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::IMPORT_WIZARD_PRESERVE_COMMENTS_DESC)),
                            ),
                    )
                    .child(
                        div()
                            .id("import-wizard-comments-wrap")
                            .accessibility_id("import-wizard.preserve-comments")
                            .tooltip(text_tooltip(t(keys::TOOLTIP_IMPORT_PRESERVE_COMMENTS)))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .child(
                                Switch::new("import-wizard-comments-switch")
                                    .accessibility_label(t(keys::IMPORT_WIZARD_PRESERVE_COMMENTS))
                                    .small()
                                    .checked(self.include_comments)
                                    .on_click(cx.listener(|this, checked, _, cx| {
                                        this.include_comments = *checked;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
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
                    .bg(cx.theme().secondary.opacity(0.2))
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
                                    .child(t(keys::IMPORT_WIZARD_ADD_TARGETS)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::IMPORT_WIZARD_ADD_TARGETS_DESC)),
                            ),
                    )
                    .child(
                        div()
                            .id("import-wizard-targets-wrap")
                            .accessibility_id("import-wizard.add-targets")
                            .tooltip(text_tooltip(t(keys::TOOLTIP_IMPORT_ADD_TARGETS)))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .child(
                                Switch::new("import-wizard-targets-switch")
                                    .accessibility_label(t(keys::IMPORT_WIZARD_ADD_TARGETS))
                                    .small()
                                    .checked(self.add_imported_targets)
                                    .on_click(cx.listener(|this, checked, _, cx| {
                                        this.add_imported_targets = *checked;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }
}

impl Render for ImportWizardModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let panel_w = MODAL_WIDTH_PX.min((f32::from(viewport.width) - 32.0).max(320.0));
        let panel_max_h = MODAL_MAX_HEIGHT_PX.min((f32::from(viewport.height) - 48.0).max(320.0));

        let body = match self.step {
            WizardStep::SelectFolder => self.render_select_folder_step(cx),
            WizardStep::ReviewFiles => self.render_review_files_step(cx),
            WizardStep::ResolveDuplicates => self.render_resolve_duplicates_step(cx),
            WizardStep::ConfigureOutput => self.render_configure_output_step(cx),
        };

        div()
            .id("import-wizard-overlay")
            .test_support()
            .accessibility_id("import-wizard.overlay")
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().background.opacity(0.45))
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close(cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                v_flex()
                    .id("import-wizard-panel")
                    .test_support()
                    .accessibility_id("import-wizard.panel")
                    .w(px(panel_w))
                    .max_h(px(panel_max_h))
                    .overflow_hidden()
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().popover)
                    .text_color(cx.theme().popover_foreground)
                    .shadow_xl()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(self.render_header(cx))
                    .child(body),
            )
    }
}

/// Converts a user-entered project name into a safe single directory component.
fn sanitize_project_dir_name(raw_name: &str) -> Option<String> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let sanitized: String = trimmed
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let cleaned = sanitized.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return None;
    }
    Some(cleaned.to_string())
}
