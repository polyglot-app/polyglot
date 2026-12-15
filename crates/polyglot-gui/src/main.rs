mod ai;
mod app_menu;
mod config_editor;
mod highlighter;
mod i18n;
mod settings;
mod studio_view;
mod themes;
mod workspace_model;

use gpui_kit::component::TitleBar;
use gpui_kit::{AppContext as _, Bounds, Size, TaskExt as _, WindowBounds, WindowOptions, px};
use std::path::PathBuf;
use studio_view::PolyglotStudio;
use tracing_subscriber::EnvFilter;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(false)
        .init();

    let explicit_cli_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let saved_settings = settings::GuiSettings::load();
            app_menu::init_app_menu(
                saved_settings.layout.show_diagnostics,
                saved_settings.layout.show_ai_chat,
                &saved_settings.recent_projects,
                cx,
            );
            saved_settings.theme.apply(saved_settings.palette, None, cx);

            let mut startup_paths = explicit_cli_paths.clone();
            // Only auto-open ./polyglot.toml when the user has no saved session projects.
            if startup_paths.is_empty() && saved_settings.session.open_projects.is_empty() {
                let cwd_toml = PathBuf::from("polyglot.toml");
                if cwd_toml.exists() {
                    startup_paths.push(cwd_toml);
                }
            }

            let window_bounds = saved_settings
                .layout
                .window_bounds
                .and_then(|wb| wb.to_window_bounds())
                .unwrap_or_else(|| {
                    let bounds = Bounds::centered(
                        None,
                        Size {
                            width: px(1320.),
                            height: px(840.),
                        },
                        cx,
                    );
                    WindowBounds::Windowed(bounds)
                });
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
                cx.new(|cx| PolyglotStudio::new(initial, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
