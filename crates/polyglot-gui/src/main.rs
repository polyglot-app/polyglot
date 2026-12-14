mod highlighter;
mod settings;
mod studio_view;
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

    let startup_path = std::env::args_os().nth(1).map(PathBuf::from).or_else(|| {
        let cwd_toml = PathBuf::from("polyglot.toml");
        cwd_toml.exists().then_some(cwd_toml)
    });

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let saved_settings = settings::GuiSettings::load();
            saved_settings.theme.apply(None, cx);

            let bounds = Bounds::centered(
                None,
                Size {
                    width: px(1280.),
                    height: px(820.),
                },
                cx,
            );
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(Size {
                    width: px(880.),
                    height: px(560.),
                }),
                ..TitleBar::window_options()
            };

            let initial = startup_path.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| PolyglotStudio::new(initial, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
