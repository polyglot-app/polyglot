mod ai;
mod app_menu;
mod config_editor;
mod highlighter;
mod i18n;
mod project_summary;
pub mod settings;
pub mod studio_view;
pub mod themes;
mod workspace_model;

use gpui_kit::component::TitleBar;
use gpui_kit::{AppContext as _, Bounds, Size, TaskExt as _, WindowBounds, WindowOptions, px};
#[cfg(debug_assertions)]
use settings::ThemePreference;
use std::path::PathBuf;
pub use studio_view::PolyglotStudio;
#[cfg(debug_assertions)]
use studio_view::{ScreenshotConfig, ScreenshotScene};
#[cfg(debug_assertions)]
use themes::ThemePalette;
use tracing_subscriber::EnvFilter;

#[cfg(debug_assertions)]
#[derive(Debug, Default, PartialEq)]
struct LaunchArgs {
    paths: Vec<PathBuf>,
    screenshot: Option<ScreenshotConfig>,
    isolated: bool,
}

#[cfg(debug_assertions)]
fn parse_launch_args<I, S>(args: I) -> LaunchArgs
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut iter = args.into_iter().map(Into::into);
    let mut paths = Vec::new();
    let mut scene: Option<ScreenshotScene> = None;
    let mut theme = ThemePreference::Dark;
    let mut palette = ThemePalette::Polyglot;
    let mut width: Option<f32> = None;
    let mut height: Option<f32> = None;
    let mut ready_file: Option<PathBuf> = None;
    let mut isolated = false;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--screenshot-scene" => {
                if let Some(val) = iter.next() {
                    scene = ScreenshotScene::from_arg(&val);
                }
            }
            "--theme" => {
                if let Some(val) = iter.next() {
                    theme = match val.trim().to_ascii_lowercase().as_str() {
                        "light" => ThemePreference::Light,
                        "system" => ThemePreference::System,
                        _ => ThemePreference::Dark,
                    };
                }
            }
            "--palette" => {
                if let Some(val) = iter.next() {
                    palette = ThemePalette::from_slug(&val);
                }
            }
            "--width" => {
                if let Some(val) = iter.next() {
                    width = val.parse::<f32>().ok().filter(|v| *v >= 640.0);
                }
            }
            "--height" => {
                if let Some(val) = iter.next() {
                    height = val.parse::<f32>().ok().filter(|v| *v >= 480.0);
                }
            }
            "--ready-file" => {
                if let Some(val) = iter.next() {
                    ready_file = Some(PathBuf::from(val));
                }
            }
            "--isolated" => {
                isolated = true;
            }
            _ if arg.starts_with("--") => {}
            _ => paths.push(PathBuf::from(arg)),
        }
    }

    let screenshot = scene.map(|s| {
        let (default_w, default_h) = s.default_window_size();
        ScreenshotConfig {
            scene: s,
            theme,
            palette,
            width: width.unwrap_or(default_w),
            height: height.unwrap_or(default_h),
            ready_file,
        }
    });

    LaunchArgs {
        paths,
        screenshot,
        isolated,
    }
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
            paths.push(cwd_toml);
        }
    }
    let bounds = saved
        .layout
        .window_bounds
        .and_then(|wb| wb.to_window_bounds())
        .unwrap_or_else(|| default_window_bounds(cx));
    (saved, paths, bounds)
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(false)
        .init();

    #[cfg(debug_assertions)]
    let (explicit_cli_paths, screenshot, isolated) = {
        let launch = parse_launch_args(std::env::args().skip(1));
        (launch.paths, launch.screenshot, launch.isolated)
    };
    #[cfg(not(debug_assertions))]
    let explicit_cli_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);

            #[cfg(debug_assertions)]
            let (saved_settings, startup_paths, window_bounds) = if let Some(ref shot) = screenshot
            {
                let shot_settings = shot.build_settings();
                let bounds = Bounds::centered(
                    None,
                    Size {
                        width: px(shot.width),
                        height: px(shot.height),
                    },
                    cx,
                );
                (
                    shot_settings,
                    explicit_cli_paths.clone(),
                    WindowBounds::Windowed(bounds),
                )
            } else if isolated {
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
            #[cfg(debug_assertions)]
            let shot_cfg = screenshot.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                #[cfg(debug_assertions)]
                if let Some(shot) = shot_cfg {
                    return cx
                        .new(|cx| PolyglotStudio::new_for_screenshot(initial, shot, window, cx));
                }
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
    fn parses_screenshot_launch_args_and_project_paths() {
        let parsed = parse_launch_args([
            "--screenshot-scene",
            "overview",
            "--theme",
            "light",
            "--palette",
            "polyglot",
            "--width",
            "1280",
            "--height",
            "760",
            "--ready-file",
            "/tmp/polyglot.ready",
            "/tmp/ShopApp/polyglot.toml",
            "/tmp/Website/polyglot.toml",
        ]);
        assert_eq!(
            parsed.paths,
            vec![
                PathBuf::from("/tmp/ShopApp/polyglot.toml"),
                PathBuf::from("/tmp/Website/polyglot.toml"),
            ]
        );
        assert!(!parsed.isolated);
        let shot = parsed.screenshot.expect("screenshot config must parse");
        assert_eq!(shot.scene, ScreenshotScene::Overview);
        assert_eq!(shot.theme, ThemePreference::Light);
        assert_eq!(shot.palette, ThemePalette::Polyglot);
        assert_eq!(shot.width, 1280.0);
        assert_eq!(shot.height, 760.0);
        assert_eq!(shot.ready_file, Some(PathBuf::from("/tmp/polyglot.ready")));
    }

    #[test]
    fn parses_isolated_flag() {
        let parsed = parse_launch_args(["--isolated", "/tmp/my_project"]);
        assert!(parsed.isolated);
        assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/my_project")]);
        assert!(parsed.screenshot.is_none());
    }

    #[test]
    fn normal_launch_leaves_screenshot_config_none() {
        let parsed = parse_launch_args(["/tmp/my_project"]);
        assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/my_project")]);
        assert!(parsed.screenshot.is_none());
        assert!(!parsed.isolated);
    }
}
