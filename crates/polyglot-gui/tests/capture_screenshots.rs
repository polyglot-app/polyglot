//! Headless website and documentation screenshot generator using GPUI's offscreen
//! GPU renderer (Metal on macOS, WGPU on Linux). Never opens visible windows on screen.
//!
//! Run via:
//!   just capture-screenshots [options]
//!
//! Options:
//!   --suite <all|website|docs> Scene suite to capture (default: all)
//!   --theme <both|dark|light>  Appearance mode(s) to capture (default: both)
//!   --palette <slug>           Color palette slug (default: polyglot)
//!   --out-dir <path>           Output directory (default: website/public/screenshots)
//!   --scene <name>             Capture only one scene: overview|summary|editor|search|glossary|config|import|ai|themes
//!   --scale <1|2>              Backing scale factor (default: 2)
//!   -h, --help                 Show this help message

fn main() {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let Err(err) = headless::run() {
        eprintln!("Error: {err:#}");
        std::process::exit(1);
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        eprintln!(
            "Error: GPUI does not supply a headless offscreen renderer on this platform (requires macOS Metal or Linux WGPU)."
        );
        std::process::exit(1);
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod headless {
    use anyhow::{Context as _, Result, bail};
    use gpui_kit::{
        AppContext as _, HeadlessAppContext, Size, assets::AllAssets, base::Root, px, size,
        test::TestWindowExt as _,
    };
    use polyglot_gui::{
        PolyglotStudio,
        settings::{ConfigEditorMode, GuiSettings, ThemePreference},
        studio_view::{AiChatEntryFixture, AiChatStateFixture, AiModelGroupFixture},
        themes::ThemePalette,
    };
    use polyglot_lib::{GlossaryKind, GlossaryTermUpsert, TranslationStore};
    use serde::Deserialize;
    use std::{
        collections::HashMap,
        fs,
        path::{Path, PathBuf},
        sync::Arc,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Suite {
        Website,
        Docs,
        All,
    }

    impl Suite {
        fn from_arg(raw: &str) -> Option<Self> {
            match raw.trim().to_ascii_lowercase().as_str() {
                "all" => Some(Self::All),
                "website" => Some(Self::Website),
                "docs" => Some(Self::Docs),
                _ => None,
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Scene {
        Overview,
        Summary,
        Editor,
        Search,
        Glossary,
        Config,
        Import,
        Ai,
        Themes,
    }

    impl Scene {
        const ALL: [Self; 9] = [
            Self::Overview,
            Self::Summary,
            Self::Editor,
            Self::Search,
            Self::Glossary,
            Self::Config,
            Self::Import,
            Self::Ai,
            Self::Themes,
        ];

        fn suite(self) -> Suite {
            match self {
                Self::Overview
                | Self::Summary
                | Self::Editor
                | Self::Search
                | Self::Glossary
                | Self::Config
                | Self::Import
                | Self::Ai
                | Self::Themes => Suite::Website,
            }
        }

        fn for_suite(suite: Suite) -> Vec<Self> {
            match suite {
                Suite::All => Self::ALL.to_vec(),
                target => Self::ALL
                    .iter()
                    .copied()
                    .filter(|scene| scene.suite() == target)
                    .collect(),
            }
        }

        fn output_subdir(self) -> Option<&'static str> {
            match self.suite() {
                Suite::Docs => Some("docs"),
                Suite::Website | Suite::All => None,
            }
        }

        fn from_arg(raw: &str) -> Option<Self> {
            match raw.trim().to_ascii_lowercase().as_str() {
                "overview" | "studio-overview" => Some(Self::Overview),
                "summary" | "feature-summary" => Some(Self::Summary),
                "editor" | "feature-editor" => Some(Self::Editor),
                "search" | "feature-search" => Some(Self::Search),
                "glossary" | "glossaries" | "feature-glossary" => Some(Self::Glossary),
                "config" | "feature-config" => Some(Self::Config),
                "import" | "feature-import" => Some(Self::Import),
                "ai" | "feature-ai" => Some(Self::Ai),
                "themes" | "settings" | "feature-themes" => Some(Self::Themes),
                _ => None,
            }
        }

        fn slug(self) -> &'static str {
            match self {
                Self::Overview => "overview",
                Self::Summary => "summary",
                Self::Editor => "editor",
                Self::Search => "search",
                Self::Glossary => "glossary",
                Self::Config => "config",
                Self::Import => "import",
                Self::Ai => "ai",
                Self::Themes => "themes",
            }
        }

        fn filename_prefix(self) -> &'static str {
            match self {
                Self::Overview => "studio-overview",
                Self::Summary => "feature-summary",
                Self::Editor => "feature-editor",
                Self::Search => "feature-search",
                Self::Glossary => "feature-glossary",
                Self::Config => "feature-config",
                Self::Import => "feature-import",
                Self::Ai => "feature-ai",
                Self::Themes => "feature-themes",
            }
        }

        fn window_size(self) -> Size<gpui_kit::Pixels> {
            match self {
                Self::Overview => size(px(1280.), px(780.)),
                Self::Summary
                | Self::Editor
                | Self::Search
                | Self::Glossary
                | Self::Config
                | Self::Import
                | Self::Ai
                | Self::Themes => size(px(1160.), px(740.)),
            }
        }

        fn build_settings(self, theme: ThemePreference, palette: ThemePalette) -> GuiSettings {
            let mut settings = GuiSettings {
                theme,
                palette,
                config_editor_mode: ConfigEditorMode::Gui,
                ..GuiSettings::default()
            };
            match self {
                Self::Overview => {
                    settings.layout.show_diagnostics = true;
                    settings.layout.show_ai_chat = true;
                    settings.layout.left_sidebar_width = Some(236.0);
                    settings.layout.ai_panel_width = Some(350.0);
                    settings.layout.diagnostics_height = Some(185.0);
                }
                Self::Summary => {
                    settings.layout.show_diagnostics = false;
                    settings.layout.show_ai_chat = false;
                    settings.layout.left_sidebar_width = Some(232.0);
                }
                Self::Editor => {
                    settings.layout.show_diagnostics = true;
                    settings.layout.show_ai_chat = false;
                    settings.layout.left_sidebar_width = Some(228.0);
                    settings.layout.diagnostics_height = Some(250.0);
                }
                Self::Search | Self::Glossary | Self::Config | Self::Import => {
                    settings.layout.show_diagnostics = false;
                    settings.layout.show_ai_chat = false;
                    settings.layout.left_sidebar_width = Some(232.0);
                }
                Self::Ai => {
                    settings.layout.show_diagnostics = false;
                    settings.layout.show_ai_chat = true;
                    settings.layout.left_sidebar_width = Some(220.0);
                    settings.layout.ai_panel_width = Some(460.0);
                }
                Self::Themes => {
                    settings.layout.show_diagnostics = false;
                    settings.layout.show_ai_chat = false;
                    settings.layout.left_sidebar_width = Some(228.0);
                }
            }
            settings
        }
    }

    #[derive(Debug, Deserialize)]
    struct AiTranscriptFile {
        selected_model: String,
        groups: Vec<AiModelGroupFixture>,
        transcripts: HashMap<String, Vec<AiChatEntryFixture>>,
    }

    impl AiTranscriptFile {
        fn state_for(&self, key: &str) -> Result<AiChatStateFixture> {
            let entries = self
                .transcripts
                .get(key)
                .with_context(|| format!("missing `{key}` transcript in ai-transcript.json"))?
                .clone();
            Ok(AiChatStateFixture {
                selected_model: self.selected_model.clone(),
                groups: self.groups.clone(),
                entries,
            })
        }
    }

    struct CliOptions {
        modes: Vec<ThemePreference>,
        palette: ThemePalette,
        out_dir: PathBuf,
        scenes: Vec<Scene>,
        scale: f32,
    }

    fn parse_cli(repo_root: &Path) -> Result<Option<CliOptions>> {
        let mut suite = Suite::All;
        let mut theme_arg = String::from("both");
        let mut palette = ThemePalette::Polyglot;
        let mut out_dir = repo_root.join("website/public/screenshots");
        let mut only_scene: Option<Scene> = None;
        let mut scale: f32 = 2.0;

        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--suite" => {
                    let val = args.next().context("--suite requires a value")?;
                    suite = Suite::from_arg(&val).with_context(|| {
                        format!("unknown suite `{val}` (use 'all', 'website' or 'docs')")
                    })?;
                }
                "--theme" => {
                    theme_arg = args.next().context("--theme requires a value")?;
                }
                "--palette" => {
                    let val = args.next().context("--palette requires a value")?;
                    palette = ThemePalette::from_slug(&val);
                }
                "--out-dir" => {
                    let val = args.next().context("--out-dir requires a value")?;
                    let path = PathBuf::from(val);
                    out_dir = if path.is_absolute() {
                        path
                    } else {
                        repo_root.join(path)
                    };
                }
                "--scene" => {
                    let val = args.next().context("--scene requires a value")?;
                    only_scene = Some(
                        Scene::from_arg(&val).with_context(|| format!("unknown scene `{val}`"))?,
                    );
                }
                "--scale" => {
                    let val = args.next().context("--scale requires a value")?;
                    scale = val
                        .parse::<f32>()
                        .ok()
                        .filter(|v| *v >= 1.0 && *v <= 4.0)
                        .with_context(|| format!("invalid --scale value `{val}` (use 1..=4)"))?;
                }
                "-h" | "--help" => {
                    println!(
                        "Usage: just capture-screenshots [options]\n\n\
                         Options:\n  \
                         --suite <all|website|docs> Scene suite to capture (default: all)\n  \
                         --theme <both|dark|light>  Appearance mode(s) to capture (default: both)\n  \
                         --palette <slug>           Color palette slug (default: polyglot)\n  \
                         --out-dir <path>           Output directory (default: website/public/screenshots)\n  \
                         --scene <name>             Capture one scene: overview|summary|editor|search|glossary|config|import|ai|themes\n  \
                         --scale <1|2>              Backing scale factor (default: 2)"
                    );
                    return Ok(None);
                }
                other => bail!("unknown option `{other}` (use --help)"),
            }
        }

        let modes = match theme_arg.trim().to_ascii_lowercase().as_str() {
            "both" => vec![ThemePreference::Dark, ThemePreference::Light],
            "dark" => vec![ThemePreference::Dark],
            "light" => vec![ThemePreference::Light],
            other => bail!("--theme must be 'both', 'dark', or 'light' (got '{other}')"),
        };

        let scenes = match only_scene {
            Some(scene) => vec![scene],
            None => Scene::for_suite(suite),
        };

        Ok(Some(CliOptions {
            modes,
            palette,
            out_dir,
            scenes,
            scale,
        }))
    }

    struct TempDirGuard(PathBuf);

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
        fs::create_dir_all(dst).with_context(|| format!("create {}", dst.display()))?;
        for entry in fs::read_dir(src).with_context(|| format!("read {}", src.display()))? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            if name == "build" {
                continue;
            }
            let target = dst.join(name);
            if path.is_dir() {
                copy_dir_recursive(&path, &target)?;
            } else {
                fs::copy(&path, &target)
                    .with_context(|| format!("copy {} -> {}", path.display(), target.display()))?;
            }
        }
        Ok(())
    }

    fn build_demo_glossary(
        workspace_root: &Path,
    ) -> Result<(
        polyglot_lib::GlossaryRecord,
        Vec<polyglot_lib::GlossaryTermRecord>,
    )> {
        let mut store = TranslationStore::open_in_memory()?;
        let glossary = store.create_glossary_with_workspace(
            "Commerce Terminology",
            GlossaryKind::Terminology,
            "en-US",
            Some("Approved storefront and checkout terms shared across Acme apps"),
            false,
            Some(workspace_root),
            None,
        )?;
        let entries: &[(&str, &[(&str, &str)])] = &[
            (
                "bag",
                &[("de", "Warenkorb"), ("es", "Bolsa"), ("fr", "Panier")],
            ),
            (
                "checkout",
                &[("de", "Kasse"), ("es", "Pago"), ("fr", "Commande")],
            ),
            (
                "express delivery",
                &[
                    ("de", "Expressversand"),
                    ("es", "Envío exprés"),
                    ("fr", "Livraison express"),
                ],
            ),
            (
                "free shipping",
                &[
                    ("de", "Kostenloser Versand"),
                    ("es", "Envío gratis"),
                    ("fr", "Livraison gratuite"),
                ],
            ),
            (
                "gift card",
                &[
                    ("de", "Geschenkkarte"),
                    ("es", "Tarjeta regalo"),
                    ("fr", "Carte cadeau"),
                ],
            ),
            (
                "order summary",
                &[
                    ("de", "Bestellübersicht"),
                    ("es", "Resumen del pedido"),
                    ("fr", "Récapitulatif de commande"),
                ],
            ),
            (
                "promo code",
                &[
                    ("de", "Aktionscode"),
                    ("es", "Código promocional"),
                    ("fr", "Code promo"),
                ],
            ),
            (
                "subtotal",
                &[
                    ("de", "Zwischensumme"),
                    ("es", "Subtotal"),
                    ("fr", "Sous-total"),
                ],
            ),
            (
                "tracking number",
                &[
                    ("de", "Sendungsnummer"),
                    ("es", "Número de seguimiento"),
                    ("fr", "Numéro de suivi"),
                ],
            ),
            (
                "wishlist",
                &[
                    ("de", "Wunschliste"),
                    ("es", "Lista de deseos"),
                    ("fr", "Liste d'envies"),
                ],
            ),
        ];
        let upserts: Vec<GlossaryTermUpsert> = entries
            .iter()
            .map(|(term, translations)| {
                let mut u = GlossaryTermUpsert {
                    term: (*term).to_string(),
                    ..GlossaryTermUpsert::default()
                };
                for (loc, val) in *translations {
                    u.translations
                        .insert((*loc).to_string(), (*val).to_string());
                }
                u
            })
            .collect();
        let terms = store.upsert_glossary_terms(&glossary.id, &upserts, None)?;
        let glossary = store.get_glossary(&glossary.id)?.unwrap_or(glossary);
        Ok((glossary, terms))
    }

    fn capture_scene(
        scene: Scene,
        theme: ThemePreference,
        palette: ThemePalette,
        scale: f32,
        workspace_toml: &Path,
        shop_root: &Path,
        ai_fixture: &AiTranscriptFile,
        out_dir: &Path,
    ) -> Result<()> {
        let mode_slug = theme.slug();
        let out_png = match scene.output_subdir() {
            Some(subdir) => out_dir.join(subdir),
            None => out_dir.to_path_buf(),
        }
        .join(format!("{}-{mode_slug}.png", scene.filename_prefix()));
        if let Some(parent) = out_png.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        println!(
            "==> Capturing {} (scene={}, palette={}, theme={}, scale={}x)...",
            out_png.display(),
            scene.slug(),
            palette.slug(),
            mode_slug,
            scale
        );

        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(AllAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(polyglot_gui::init_gui_kit);

        let settings = scene.build_settings(theme, palette);
        let initial_paths = vec![workspace_toml.to_path_buf()];
        let mut studio = None;
        let handle = cx
            .open_window(scene.window_size(), |window, cx| {
                cx.new(|cx| {
                    let view = cx.new(|cx| {
                        PolyglotStudio::new_isolated_with_settings(
                            settings,
                            initial_paths,
                            window,
                            cx,
                        )
                    });
                    studio = Some(view.clone());
                    Root::new(view, window, cx)
                })
            })
            .context("open headless screenshot window")?;
        let studio = studio.expect("studio view must be created");

        cx.simulate_window_scale_factor_change(handle.into(), scale);

        let checkout_mf2 = shop_root.join("locales/en-US/checkout.mf2");
        let shop_config = shop_root.join("polyglot.toml");
        let ai_state = match scene {
            Scene::Overview => Some(ai_fixture.state_for("overview")?),
            Scene::Ai => Some(ai_fixture.state_for("ai")?),
            _ => None,
        };

        let demo_glossary = if scene == Scene::Glossary {
            let ws_root = workspace_toml.parent().unwrap_or(shop_root);
            Some(build_demo_glossary(ws_root)?)
        } else {
            None
        };

        cx.update_window(handle.into(), |_, window, cx| {
            studio.update(cx, |studio, cx| {
                studio.compile_all_projects_sync(window, cx);
                match scene {
                    Scene::Summary => {
                        studio.open_active_project_summary(window, cx);
                    }
                    Scene::Glossary => {
                        if let Some((glossary, terms)) = demo_glossary {
                            studio.open_glossary_fixture(glossary, terms, cx);
                        }
                    }
                    Scene::Config => {
                        studio.open_editor_file(&shop_config, window, cx);
                    }
                    Scene::Overview
                    | Scene::Editor
                    | Scene::Search
                    | Scene::Import
                    | Scene::Ai
                    | Scene::Themes => {
                        studio.open_editor_file(&checkout_mf2, window, cx);
                    }
                }
                if let Some(state) = ai_state {
                    studio.load_ai_chat_state(state, window, cx);
                }
                if scene == Scene::Search {
                    studio.open_toolbar_search_with_query("cart", window, cx);
                }
                if scene == Scene::Import {
                    let import_dir = shop_root.join("build");
                    studio.open_import_wizard(window, cx);
                    studio.import_wizard().update(cx, |wizard, cx| {
                        wizard.load_source_folder(&import_dir, window, cx);
                    });
                }
                if scene == Scene::Themes {
                    studio.open_settings(0, window, cx);
                }
            });
            window.render_frame(cx);
        })
        .context("configure scene state")?;

        cx.run_until_parked();

        // Render a final settled frame before reading back pixels.
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
        })
        .context("render final headless frame")?;

        let image = cx
            .capture_screenshot(handle.into())
            .context("capture offscreen GPUI screenshot")?;
        let (w, h) = (image.width(), image.height());
        image
            .save(&out_png)
            .with_context(|| format!("save PNG to {}", out_png.display()))?;
        println!("    Saved {} ({w}x{h}px)", out_png.display());
        Ok(())
    }

    pub fn run() -> Result<()> {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .context("resolve workspace root from CARGO_MANIFEST_DIR")?
            .to_path_buf();

        let Some(opts) = parse_cli(&repo_root)? else {
            return Ok(());
        };

        if opts.scenes.is_empty() {
            println!("==> No scenes registered for the selected suite; nothing to capture.");
            return Ok(());
        }

        let fixture_src = repo_root.join("fixtures/demo");
        if !fixture_src.join("polyglot.toml").is_file() {
            bail!(
                "demo workspace fixture not found at {}",
                fixture_src.display()
            );
        }

        let transcript_raw = fs::read_to_string(fixture_src.join("ai-transcript.json"))
            .context("read fixtures/demo/ai-transcript.json")?;
        let ai_fixture: AiTranscriptFile =
            serde_json::from_str(&transcript_raw).context("parse ai-transcript.json")?;

        let temp_root = std::env::temp_dir().join(format!(
            "polyglot-headless-screenshots-{}",
            std::process::id()
        ));
        if temp_root.exists() {
            let _ = fs::remove_dir_all(&temp_root);
        }
        let _guard = TempDirGuard(temp_root.clone());
        copy_dir_recursive(&fixture_src, &temp_root)?;

        fs::create_dir_all(&opts.out_dir)
            .with_context(|| format!("create {}", opts.out_dir.display()))?;

        let workspace_toml = temp_root.join("polyglot.toml");
        let shop_root = temp_root.join("ShopApp");

        for &mode in &opts.modes {
            for &scene in &opts.scenes {
                capture_scene(
                    scene,
                    mode,
                    opts.palette,
                    opts.scale,
                    &workspace_toml,
                    &shop_root,
                    &ai_fixture,
                    &opts.out_dir,
                )?;
            }
        }

        println!(
            "==> Done! Captured headless screenshots into {}.",
            opts.out_dir.display()
        );
        Ok(())
    }
}
