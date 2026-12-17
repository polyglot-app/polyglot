mod ai;
pub mod app_menu;
pub mod command_palette;
mod config_editor;
mod highlighter;
mod i18n;
pub mod import_wizard_modal;
pub mod message_preview_modal;
pub mod project_action_modal;
mod project_summary;
pub mod settings;
pub mod studio_view;
pub mod themes;
mod workspace_model;

use gpui_kit::component::TitleBar;
use gpui_kit::component::tooltip::{Tooltip, TooltipDefaults};
use gpui_kit::{
    AnyView, App, AppContext as _, Bounds, ElementId, InteractiveElement as _, IntoElement,
    KeyBinding, NoAction, ParentElement as _, SharedString, Size, StatefulInteractiveElement as _,
    Styled as _, TaskExt as _, Window, WindowBounds, WindowOptions, div, px,
};
use std::path::PathBuf;
use std::time::Duration;
pub use studio_view::PolyglotStudio;
use tracing_subscriber::EnvFilter;

/// Base root `rem` size for the GUI window (GPUI default is `16px`).
/// Scales all `rems(...)`-based text and spacing utilities proportionally.
pub const UI_REM_SIZE_PX: f32 = 14.0;

/// Hover delay before tooltips appear across the GUI (up from the 500ms default).
pub const TOOLTIP_SHOW_DELAY: Duration = Duration::from_millis(900);

/// Builds a compact tooltip view slightly smaller than the default menu/body size.
pub fn text_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |window, cx| {
        Tooltip::new(text.clone())
            .text_xs()
            .px_1p5()
            .build(window, cx)
    }
}

/// Wraps a control (such as a `Button` or `Switch`) with our compact, delayed tooltip.
pub fn with_tooltip(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    child: impl IntoElement,
) -> impl IntoElement {
    div()
        .id(id)
        .tooltip(text_tooltip(text))
        .tooltip_show_delay(TOOLTIP_SHOW_DELAY)
        .child(child)
}

#[cfg(debug_assertions)]
#[derive(Debug, Default, PartialEq)]
struct LaunchArgs {
    paths: Vec<PathBuf>,
    isolated: bool,
}

#[cfg(debug_assertions)]
fn parse_launch_args<I, S>(args: I) -> LaunchArgs
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut paths = Vec::new();
    let mut isolated = false;

    for arg in args.into_iter().map(Into::into) {
        match arg.as_str() {
            "--isolated" => isolated = true,
            _ if arg.starts_with("--") => {}
            _ => paths.push(PathBuf::from(arg)),
        }
    }

    LaunchArgs { paths, isolated }
}

fn default_window_bounds(cx: &gpui_kit::App) -> WindowBounds {
    let bounds = Bounds::centered(
        None,
        Size {
            width: px(1320.),
            height: px(840.),
        },
        cx,
    );
    WindowBounds::Windowed(bounds)
}

fn default_startup(
    explicit_cli_paths: &[PathBuf],
    cx: &gpui_kit::App,
) -> (settings::GuiSettings, Vec<PathBuf>, WindowBounds) {
    let saved = settings::GuiSettings::load();
    let mut paths = explicit_cli_paths.to_vec();
    // Only auto-open ./polyglot.toml when the user has no saved session projects or workspaces.
    if paths.is_empty()
        && saved.session.open_projects.is_empty()
        && saved.session.open_workspaces.is_empty()
    {
        let cwd_toml = PathBuf::from("polyglot.toml");
        if cwd_toml.exists() {
            let abs = std::path::absolute(&cwd_toml).unwrap_or(cwd_toml);
            paths.push(abs);
        }
    }
    let bounds = saved
        .layout
        .window_bounds
        .and_then(|wb| wb.to_window_bounds())
        .unwrap_or_else(|| default_window_bounds(cx));
    (saved, paths, bounds)
}

/// Initializes `gpui-kit` and installs Polyglot's dialog accessibility keybindings.
///
/// Unbinds `gpui-base`'s `Dialog` `"enter" -> Confirm` keybinding so pressing Return on any
/// keyboard-focused button inside a dialog invokes that focused button's `on_click` action
/// via GPUI's native keyboard activation instead of being swallowed by the dialog's `Confirm`
/// action (while preserving `Escape` -> `Cancel` to dismiss dialogs).
pub fn init_gui_kit(cx: &mut App) {
    gpui_kit::init(cx);
    cx.bind_keys([KeyBinding::new("enter", NoAction, Some("Dialog"))]);
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(false)
        .init();

    #[cfg(debug_assertions)]
    let (explicit_cli_paths, isolated) = {
        let launch = parse_launch_args(std::env::args().skip(1));
        (launch.paths, launch.isolated)
    };
    #[cfg(not(debug_assertions))]
    let explicit_cli_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            init_gui_kit(cx);
            cx.set_global(TooltipDefaults::new().with_show_delay(TOOLTIP_SHOW_DELAY));

            #[cfg(debug_assertions)]
            let (saved_settings, startup_paths, window_bounds) = if isolated {
                (
                    settings::GuiSettings::default(),
                    explicit_cli_paths.clone(),
                    default_window_bounds(cx),
                )
            } else {
                default_startup(&explicit_cli_paths, cx)
            };

            #[cfg(not(debug_assertions))]
            let (saved_settings, startup_paths, window_bounds) =
                default_startup(&explicit_cli_paths, cx);

            app_menu::init_app_menu(
                saved_settings.layout.show_diagnostics,
                saved_settings.layout.show_ai_chat,
                &saved_settings.recent_projects,
                cx,
            );
            saved_settings.theme.apply(saved_settings.palette, None, cx);

            let options = WindowOptions {
                window_bounds: Some(window_bounds),
                window_min_size: Some(Size {
                    width: px(900.),
                    height: px(580.),
                }),
                ..TitleBar::window_options()
            };

            let initial = startup_paths;
            gpui_kit::open_window(options, cx, move |window, cx| {
                #[cfg(debug_assertions)]
                if isolated {
                    return cx.new(|cx| PolyglotStudio::new_isolated(initial, window, cx));
                }
                cx.new(|cx| PolyglotStudio::new(initial, window, cx))
            })
            .detach_and_log_err(cx);
        });
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn parses_isolated_flag() {
        let parsed = parse_launch_args(["--isolated", "/tmp/my_project"]);
        assert!(parsed.isolated);
        assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/my_project")]);
    }

    #[test]
    fn normal_launch_leaves_isolated_false() {
        let parsed = parse_launch_args(["/tmp/my_project"]);
        assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/my_project")]);
        assert!(!parsed.isolated);
    }
}
