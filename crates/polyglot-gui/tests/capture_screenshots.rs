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
//!   --highlights-config <path> TOML config for detail crop rects (default: website/screenshot-highlights.toml)
//!   --no-details               Skip generating cropped `-detail-` screenshots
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
        AppContext as _, HeadlessAppContext, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
        PlatformInput, Size, assets::AllAssets, base::Root, point, px, size,
        test::TestWindowExt as _,
    };
    use polyglot_gui::{
        PolyglotStudio,
        settings::{ConfigEditorMode, GuiSettings, ThemePreference},
        studio_view::{AiChatEntryFixture, AiChatStateFixture, AiModelGroupFixture},
        themes::ThemePalette,
    };
    use polyglot_lib::{
        GlossaryKind, GlossaryTermUpsert, HistoryChangeAction, HistoryItemKind, LocaleHistoryItem,
        TranslationStore,
    };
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

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum Scene {
        Overview,
        Summary,
        Editor,
        Search,
        Glossary,
        History,
        Config,
        Import,
        Ai,
        Themes,
    }

    impl Scene {
        const ALL: [Self; 10] = [
            Self::Overview,
            Self::Summary,
            Self::Editor,
            Self::Search,
            Self::Glossary,
            Self::History,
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
                | Self::History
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
                "history" | "feature-history" => Some(Self::History),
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
                Self::History => "history",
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
                Self::History => "feature-history",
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
                | Self::History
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
                Self::History => {
                    settings.layout.show_diagnostics = false;
                    settings.layout.show_history = true;
                    settings.layout.show_ai_chat = false;
                    settings.layout.left_sidebar_width = Some(220.0);
                    settings.layout.history_panel_width = Some(390.0);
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

    #[derive(Debug, Clone, Copy)]
    struct HighlightRect {
        x: f32,
        y: f32,
        width: f32,
    }

    impl HighlightRect {
        fn resolve_bounds(
            self,
            win_w: f32,
            win_h: f32,
            scene: Scene,
        ) -> Result<(f32, f32, f32, f32)> {
            if self.x < 0.0 || self.y < 0.0 || self.width <= 0.0 {
                bail!(
                    "invalid highlight rect for scene `{}`: x={}, y={}, width={} must be non-negative and width > 0",
                    scene.slug(),
                    self.x,
                    self.y,
                    self.width
                );
            }
            let height = self.width * (win_h / win_w);
            if self.x + self.width > win_w + 0.5 || self.y + height > win_h + 0.5 {
                bail!(
                    "highlight rect for scene `{}` ({:.1},{:.1} {:.1}x{:.1}) exceeds window bounds ({:.0}x{:.0})",
                    scene.slug(),
                    self.x,
                    self.y,
                    self.width,
                    height,
                    win_w,
                    win_h
                );
            }
            Ok((self.x, self.y, self.width, height))
        }
    }

    #[derive(Default)]
    struct HighlightDraft {
        x: Option<f32>,
        y: Option<f32>,
        width: Option<f32>,
    }

    impl HighlightDraft {
        fn set_field(&mut self, key: &str, val: f32, path: &Path, line_no: usize) -> Result<()> {
            match key {
                "x" => self.x = Some(val),
                "y" => self.y = Some(val),
                "width" => self.width = Some(val),
                other => bail!(
                    "{}:{}: unknown highlight key `{other}` (expected `x`, `y` or `width`)",
                    path.display(),
                    line_no
                ),
            }
            Ok(())
        }

        fn finish(self, scene: Scene, path: &Path) -> Result<HighlightRect> {
            let x = self.x.with_context(|| {
                format!("{}: missing `x` in [{}]", path.display(), scene.slug())
            })?;
            let y = self.y.with_context(|| {
                format!("{}: missing `y` in [{}]", path.display(), scene.slug())
            })?;
            let width = self.width.with_context(|| {
                format!("{}: missing `width` in [{}]", path.display(), scene.slug())
            })?;
            Ok(HighlightRect { x, y, width })
        }
    }

    fn strip_toml_comment(line: &str) -> &str {
        line.split('#').next().unwrap_or("").trim()
    }

    fn parse_highlights_toml(content: &str, path: &Path) -> Result<HashMap<Scene, HighlightRect>> {
        let mut map = HashMap::new();
        let mut current: Option<(Scene, HighlightDraft)> = None;

        for (idx, raw_line) in content.lines().enumerate() {
            let line_no = idx + 1;
            let line = strip_toml_comment(raw_line);
            if line.is_empty() {
                continue;
            }
            if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                if let Some((prev_scene, draft)) = current.take() {
                    map.insert(prev_scene, draft.finish(prev_scene, path)?);
                }
                let scene_name = inner.trim();
                let scene = Scene::from_arg(scene_name).with_context(|| {
                    format!(
                        "{}:{}: unknown scene `[{scene_name}]`",
                        path.display(),
                        line_no
                    )
                })?;
                current = Some((scene, HighlightDraft::default()));
                continue;
            }
            let (raw_key, raw_val) = line.split_once('=').with_context(|| {
                format!(
                    "{}:{}: expected `key = value` or `[scene]`",
                    path.display(),
                    line_no
                )
            })?;
            let (_, draft) = current.as_mut().with_context(|| {
                format!(
                    "{}:{}: key `{}` found before any `[scene]` header",
                    path.display(),
                    line_no,
                    raw_key.trim()
                )
            })?;
            let val = raw_val.trim().parse::<f32>().with_context(|| {
                format!(
                    "{}:{}: invalid numeric value `{}` for `{}`",
                    path.display(),
                    line_no,
                    raw_val.trim(),
                    raw_key.trim()
                )
            })?;
            draft.set_field(raw_key.trim(), val, path, line_no)?;
        }

        if let Some((last_scene, draft)) = current.take() {
            map.insert(last_scene, draft.finish(last_scene, path)?);
        }
        Ok(map)
    }

    fn load_highlights_config(
        path: &Path,
        explicit: bool,
    ) -> Result<HashMap<Scene, HighlightRect>> {
        if !path.is_file() {
            if explicit {
                bail!("highlights config not found at {}", path.display());
            }
            return Ok(HashMap::new());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read highlights config {}", path.display()))?;
        parse_highlights_toml(&raw, path)
    }

    fn catmull_rom_weight(d: f32) -> f32 {
        let x = d.abs();
        if x <= 1.0 {
            1.5 * x * x * x - 2.5 * x * x + 1.0
        } else if x < 2.0 {
            -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0
        } else {
            0.0
        }
    }

    fn build_axis_taps(
        dst_len: usize,
        src_len: usize,
        crop_start: f32,
        crop_len: f32,
    ) -> Vec<([usize; 4], [f32; 4])> {
        let max_idx = src_len.saturating_sub(1) as i32;
        let mut taps = Vec::with_capacity(dst_len);
        for dst_i in 0..dst_len {
            let center = crop_start + ((dst_i as f32 + 0.5) / dst_len as f32) * crop_len - 0.5;
            let base = center.floor() as i32;
            let frac = center - base as f32;
            let mut indices = [0usize; 4];
            let mut weights = [0.0f32; 4];
            for (slot, offset) in (-1i32..=2).enumerate() {
                indices[slot] = (base + offset).clamp(0, max_idx) as usize;
                weights[slot] = catmull_rom_weight(frac - offset as f32);
            }
            taps.push((indices, weights));
        }
        taps
    }

    fn resample_crop_into(
        src: &[u8],
        dst: &mut [u8],
        img_w: u32,
        img_h: u32,
        crop: (f32, f32, f32, f32),
    ) {
        let w = img_w as usize;
        let h = img_h as usize;
        let (crop_x, crop_y, crop_w, crop_h) = crop;

        let x_taps = build_axis_taps(w, w, crop_x, crop_w);
        let y_taps = build_axis_taps(h, h, crop_y, crop_h);

        let min_src_y = y_taps.first().map_or(0, |(idx, _)| idx[0]);
        let max_src_y = y_taps.last().map_or(h.saturating_sub(1), |(idx, _)| idx[3]);
        let band_h = max_src_y - min_src_y + 1;

        // Horizontal pass over only the source rows referenced by the crop window.
        let mut horiz = vec![0.0f32; band_h * w * 4];
        for band_y in 0..band_h {
            let src_row_off = (min_src_y + band_y) * w * 4;
            let dst_row_off = band_y * w * 4;
            for (dx, (xs, ws)) in x_taps.iter().enumerate() {
                let mut acc = [0.0f32; 4];
                for tap in 0..4 {
                    let off = src_row_off + xs[tap] * 4;
                    let weight = ws[tap];
                    for ch in 0..4 {
                        acc[ch] += f32::from(src[off + ch]) * weight;
                    }
                }
                let out_off = dst_row_off + dx * 4;
                horiz[out_off..out_off + 4].copy_from_slice(&acc);
            }
        }

        // Vertical pass into the destination RGBA buffer.
        for (dy, (ys, ws)) in y_taps.iter().enumerate() {
            let dst_row_off = dy * w * 4;
            for dx in 0..w {
                let mut acc = [0.0f32; 4];
                for tap in 0..4 {
                    let off = (ys[tap] - min_src_y) * w * 4 + dx * 4;
                    let weight = ws[tap];
                    for ch in 0..4 {
                        acc[ch] += horiz[off + ch] * weight;
                    }
                }
                let out_off = dst_row_off + dx * 4;
                for ch in 0..4 {
                    dst[out_off + ch] = acc[ch].round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    struct CliOptions {
        modes: Vec<ThemePreference>,
        palette: ThemePalette,
        out_dir: PathBuf,
        scenes: Vec<Scene>,
        scale: f32,
        highlights_config: PathBuf,
        highlights_config_explicit: bool,
        generate_details: bool,
    }

    fn parse_cli(repo_root: &Path) -> Result<Option<CliOptions>> {
        let mut suite = Suite::All;
        let mut theme_arg = String::from("both");
        let mut palette = ThemePalette::Polyglot;
        let mut out_dir = repo_root.join("website/public/screenshots");
        let mut only_scene: Option<Scene> = None;
        let mut scale: f32 = 2.0;
        let mut highlights_config = repo_root.join("website/screenshot-highlights.toml");
        let mut highlights_config_explicit = false;
        let mut generate_details = true;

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
                "--highlights-config" => {
                    let val = args
                        .next()
                        .context("--highlights-config requires a value")?;
                    let path = PathBuf::from(val);
                    highlights_config = if path.is_absolute() {
                        path
                    } else {
                        repo_root.join(path)
                    };
                    highlights_config_explicit = true;
                }
                "--no-details" => {
                    generate_details = false;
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
                         --scale <1|2>              Backing scale factor (default: 2)\n  \
                         --highlights-config <path> TOML config for detail crop rects (default: website/screenshot-highlights.toml)\n  \
                         --no-details               Skip generating cropped `-detail-` screenshots"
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
            highlights_config,
            highlights_config_explicit,
            generate_details,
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

    fn build_demo_history_items() -> Vec<LocaleHistoryItem> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(1_770_000_000_000);
        let min = 60_000i64;
        let hr = 60 * min;
        let day = 24 * hr;

        let item = |hash: &str,
                    offset_ms: i64,
                    author: &str,
                    key: &str,
                    action: HistoryChangeAction,
                    prev: Option<&str>,
                    val: &str| LocaleHistoryItem {
            change_hash_hex: hash.to_string(),
            created_at: now_ms - offset_ms,
            author_label: author.to_string(),
            author_person_id: None,
            actor_id: "demo".to_string(),
            commit_message: None,
            locale: "en-US".to_string(),
            file_path: "checkout.mf2".to_string(),
            entry_key: key.to_string(),
            attribute_name: None,
            kind: HistoryItemKind::Message,
            action,
            previous_value: prev.map(str::to_string),
            value: Some(val.to_string()),
        };

        vec![
            // cart.promo (3 revisions — expanded in screenshot)
            item(
                "a1000001",
                14 * min,
                "Maya Lin",
                "cart.promo",
                HistoryChangeAction::Modified,
                Some("Free delivery on orders over {#strong}{$limit}{/strong}"),
                "Free shipping on orders over {#strong}{$limit}{/strong}",
            ),
            item(
                "a1000002",
                3 * hr,
                "Alex Rivera",
                "cart.promo",
                HistoryChangeAction::Modified,
                Some("Free shipping over {$limit}"),
                "Free delivery on orders over {#strong}{$limit}{/strong}",
            ),
            item(
                "a1000003",
                2 * day,
                "Sam Patel",
                "cart.promo",
                HistoryChangeAction::Added,
                None,
                "Free shipping over {$limit}",
            ),
            // cart.greeting (2 revisions)
            item(
                "a1000004",
                hr,
                "Maya Lin",
                "cart.greeting",
                HistoryChangeAction::Modified,
                Some("Ready to checkout, {$customer}?"),
                "Ready to check out, {$customer}?",
            ),
            item(
                "a1000005",
                2 * day,
                "Sam Patel",
                "cart.greeting",
                HistoryChangeAction::Added,
                None,
                "Ready to checkout, {$customer}?",
            ),
            // cart.title (2 revisions)
            item(
                "a1000006",
                5 * hr,
                "Alex Rivera",
                "cart.title",
                HistoryChangeAction::Modified,
                Some("Shopping cart"),
                "Your bag",
            ),
            item(
                "a1000007",
                3 * day,
                "Sam Patel",
                "cart.title",
                HistoryChangeAction::Added,
                None,
                "Shopping cart",
            ),
            // cart.express_hint (2 revisions)
            item(
                "a1000008",
                day,
                "Maya Lin",
                "cart.express_hint",
                HistoryChangeAction::Modified,
                Some("Ships tomorrow if ordered before {$cutoff}."),
                "Arrives tomorrow if ordered before {$cutoff}.",
            ),
            item(
                "a1000009",
                3 * day,
                "Sam Patel",
                "cart.express_hint",
                HistoryChangeAction::Added,
                None,
                "Ships tomorrow if ordered before {$cutoff}.",
            ),
        ]
    }

    fn capture_scene(
        scene: Scene,
        theme: ThemePreference,
        palette: ThemePalette,
        scale: f32,
        highlight: Option<HighlightRect>,
        workspace_toml: &Path,
        shop_root: &Path,
        ai_fixture: &AiTranscriptFile,
        out_dir: &Path,
    ) -> Result<()> {
        let mode_slug = theme.slug();
        let scene_dir = match scene.output_subdir() {
            Some(subdir) => out_dir.join(subdir),
            None => out_dir.to_path_buf(),
        };
        let out_png = scene_dir.join(format!("{}-{mode_slug}.png", scene.filename_prefix()));
        fs::create_dir_all(&scene_dir)
            .with_context(|| format!("create {}", scene_dir.display()))?;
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
                    | Scene::History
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

        if scene == Scene::History {
            let items = build_demo_history_items();
            let shop_root_buf = shop_root.to_path_buf();
            cx.update_window(handle.into(), |_, window, cx| {
                let panel = studio.read(cx).history_panel();
                panel.update(cx, |p, cx| {
                    p.set_locale_history(
                        shop_root_buf.clone(),
                        "ShopApp".to_string(),
                        "en-US".to_string(),
                        vec![
                            "en-US".to_string(),
                            "es".to_string(),
                            "fr".to_string(),
                            "de".to_string(),
                        ],
                        true,
                        items,
                        cx,
                    );
                    p.toggle_group_at_row(0, cx);
                });
                window.render_frame(cx);
            })
            .context("populate demo history sidebar")?;

            cx.run_until_parked();

            // Right-click the first older child revision to show the Revert context menu.
            cx.update_window(handle.into(), |_, window, cx| {
                window.render_frame(cx);
                let filter_bounds = window.find("history.filter.all").bounds();
                let menu_pos = point(
                    filter_bounds.origin.x + px(150.),
                    filter_bounds.bottom() + px(165.),
                );
                let _ = window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position: menu_pos,
                        modifiers: Modifiers::default(),
                        button: MouseButton::Right,
                        click_count: 1,
                        first_mouse: false,
                    }),
                    cx,
                );
                let _ = window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position: menu_pos,
                        modifiers: Modifiers::default(),
                        button: MouseButton::Right,
                        click_count: 1,
                    }),
                    cx,
                );
                window.render_frame(cx);
            })
            .context("open context menu on history child row")?;

            cx.run_until_parked();
        }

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

        if let Some(rect) = highlight {
            let win_size = scene.window_size();
            let win_w: f32 = win_size.width.into();
            let win_h: f32 = win_size.height.into();
            let (lx, ly, lw, lh) = rect.resolve_bounds(win_w, win_h, scene)?;
            let scale_x = w as f32 / win_w;
            let scale_y = h as f32 / win_h;
            let phys_crop = (lx * scale_x, ly * scale_y, lw * scale_x, lh * scale_y);

            let mut detail = image.clone();
            resample_crop_into(image.as_raw(), detail.as_mut(), w, h, phys_crop);
            let detail_png = scene_dir.join(format!(
                "{}-detail-{mode_slug}.png",
                scene.filename_prefix()
            ));
            detail
                .save(&detail_png)
                .with_context(|| format!("save detail PNG to {}", detail_png.display()))?;
            println!(
                "    Saved {} ({w}x{h}px, logical crop ({lx:.0},{ly:.0} {lw:.0}x{lh:.0}))",
                detail_png.display()
            );
        }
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

        let highlights = if opts.generate_details {
            load_highlights_config(&opts.highlights_config, opts.highlights_config_explicit)?
        } else {
            HashMap::new()
        };

        let workspace_toml = temp_root.join("polyglot.toml");
        let shop_root = temp_root.join("ShopApp");

        for &mode in &opts.modes {
            for &scene in &opts.scenes {
                capture_scene(
                    scene,
                    mode,
                    opts.palette,
                    opts.scale,
                    highlights.get(&scene).copied(),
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
