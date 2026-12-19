use crate::i18n::{keys, t};
use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::{App, SharedString, Window};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::sync::OnceLock;

/// Brand-first Polyglot palette plus 10 classic editor/UI theme families,
/// each providing non-black dark and balanced light modes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePalette {
    /// Default Polyglot brand palette.
    #[default]
    Polyglot,
    /// Tokyo Night palette family.
    TokyoNight,
    /// Catppuccin palette family.
    Catppuccin,
    /// Atom One palette family.
    One,
    /// GitHub palette family.
    GitHub,
    /// Solarized palette family.
    Solarized,
    /// Gruvbox palette family.
    Gruvbox,
    /// Rose Pine palette family.
    RosePine,
    /// Nord palette family.
    Nord,
    /// Ayu palette family.
    Ayu,
    /// Everforest palette family.
    Everforest,
}

impl ThemePalette {
    /// All built-in theme palettes in display order.
    pub const ALL: [Self; 11] = [
        Self::Polyglot,
        Self::TokyoNight,
        Self::Catppuccin,
        Self::One,
        Self::GitHub,
        Self::Solarized,
        Self::Gruvbox,
        Self::RosePine,
        Self::Nord,
        Self::Ayu,
        Self::Everforest,
    ];

    /// Returns the stable serialized slug for this palette.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Polyglot => "polyglot",
            Self::TokyoNight => "tokyo_night",
            Self::Catppuccin => "catppuccin",
            Self::One => "one",
            Self::GitHub => "github",
            Self::Solarized => "solarized",
            Self::Gruvbox => "gruvbox",
            Self::RosePine => "rose_pine",
            Self::Nord => "nord",
            Self::Ayu => "ayu",
            Self::Everforest => "everforest",
        }
    }

    /// Parses a palette from its serialized slug, falling back to [`Self::Polyglot`].
    pub fn from_slug(raw: &str) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|p| p.slug() == raw.trim())
            .unwrap_or_default()
    }

    /// Returns the localized display name for this palette.
    pub fn display_name(self) -> String {
        let key = match self {
            Self::Polyglot => keys::PALETTE_POLYGLOT,
            Self::TokyoNight => keys::PALETTE_TOKYO_NIGHT,
            Self::Catppuccin => keys::PALETTE_CATPPUCCIN,
            Self::One => keys::PALETTE_ONE,
            Self::GitHub => keys::PALETTE_GITHUB,
            Self::Solarized => keys::PALETTE_SOLARIZED,
            Self::Gruvbox => keys::PALETTE_GRUVBOX,
            Self::RosePine => keys::PALETTE_ROSE_PINE,
            Self::Nord => keys::PALETTE_NORD,
            Self::Ayu => keys::PALETTE_AYU,
            Self::Everforest => keys::PALETTE_EVERFOREST,
        };
        t(key)
    }

    /// Returns the registered theme name for this palette's dark variant.
    pub fn dark_theme_name(self) -> &'static str {
        self.spec().dark.name
    }

    /// Returns the registered theme name for this palette's light variant.
    pub fn light_theme_name(self) -> &'static str {
        self.spec().light.name
    }

    /// Preview swatch hex colors: `(dark_bg, dark_accent, light_bg, light_accent)`.
    pub fn preview_swatches(self) -> (&'static str, &'static str, &'static str, &'static str) {
        let s = self.spec();
        (s.dark.bg, s.dark.accent_hi, s.light.bg, s.light.accent_hi)
    }

    const fn spec(self) -> &'static PalettePair {
        match self {
            Self::Polyglot => &POLYGLOT,
            Self::TokyoNight => &TOKYO_NIGHT,
            Self::Catppuccin => &CATPPUCCIN,
            Self::One => &ONE,
            Self::GitHub => &GITHUB,
            Self::Solarized => &SOLARIZED,
            Self::Gruvbox => &GRUVBOX,
            Self::RosePine => &ROSE_PINE,
            Self::Nord => &NORD,
            Self::Ayu => &AYU,
            Self::Everforest => &EVERFOREST,
        }
    }

    const fn variant_overrides(
        self,
    ) -> Option<(&'static VariantOverrides, &'static VariantOverrides)> {
        match self {
            Self::Polyglot => Some((&POLYGLOT_LIGHT_OVERRIDES, &POLYGLOT_DARK_OVERRIDES)),
            _ => None,
        }
    }
}

struct PaletteVariant {
    name: &'static str,
    mode: &'static str,
    bg: &'static str,
    sidebar_bg: &'static str,
    surface_bg: &'static str,
    elevated_bg: &'static str,
    border: &'static str,
    fg: &'static str,
    muted_fg: &'static str,
    accent_hi: &'static str,
    accent_fg: &'static str,
    selection_bg: &'static str,
    active_line_bg: &'static str,
    comment: &'static str,
    keyword: &'static str,
    function: &'static str,
    string: &'static str,
    number: &'static str,
    constant: &'static str,
    attribute: &'static str,
    property: &'static str,
    variable: &'static str,
    tag: &'static str,
    type_: &'static str,
    red: &'static str,
    green: &'static str,
    yellow: &'static str,
    blue: &'static str,
}

struct PalettePair {
    dark: PaletteVariant,
    light: PaletteVariant,
}

/// Optional fine-grained surface and primary button tokens so brand palettes
/// can pair luminous accents with deep rich primary button fills.
struct VariantOverrides {
    button_primary_bg: &'static str,
    button_primary_hover: &'static str,
    button_primary_active: &'static str,
    button_primary_fg: &'static str,
    title_bar_bg: &'static str,
    segmented_bg: &'static str,
    popover_bg: &'static str,
    list_active_bg: &'static str,
    input_border: &'static str,
}

const POLYGLOT_DARK_OVERRIDES: VariantOverrides = VariantOverrides {
    button_primary_bg: "#0e7a5f",
    button_primary_hover: "#159474",
    button_primary_active: "#0a614b",
    button_primary_fg: "#ffffff",
    title_bar_bg: "#131d1c",
    segmented_bg: "#101a19",
    popover_bg: "#1a2826",
    list_active_bg: "#1e3530",
    input_border: "#2a403b",
};

const POLYGLOT_LIGHT_OVERRIDES: VariantOverrides = VariantOverrides {
    button_primary_bg: "#0e7a5f",
    button_primary_hover: "#0a614b",
    button_primary_active: "#084d3c",
    button_primary_fg: "#ffffff",
    title_bar_bg: "#f2f7f4",
    segmented_bg: "#e8f1ec",
    popover_bg: "#ffffff",
    list_active_bg: "#dcf4ea",
    input_border: "#c2d7cd",
};

const POLYGLOT: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "Polyglot Dark",
        mode: "dark",
        bg: "#182322",
        sidebar_bg: "#131d1c",
        surface_bg: "#141e1d",
        elevated_bg: "#1f2e2c",
        border: "#243734",
        fg: "#ecfdf5",
        muted_fg: "#8faea5",
        accent_hi: "#6ee7b7",
        accent_fg: "#101c1b",
        selection_bg: "#2f6f5b66",
        active_line_bg: "#2b4742",
        comment: "#5d7c73",
        keyword: "#a78bfa",
        function: "#7dd3fc",
        string: "#6ee7b7",
        number: "#fbbf24",
        constant: "#fbbf24",
        attribute: "#a78bfa",
        property: "#6ee7b7",
        variable: "#fbbf24",
        tag: "#7dd3fc",
        type_: "#7dd3fc",
        red: "#f87171",
        green: "#6ee7b7",
        yellow: "#fbbf24",
        blue: "#7dd3fc",
    },
    light: PaletteVariant {
        name: "Polyglot Light",
        mode: "light",
        bg: "#ffffff",
        sidebar_bg: "#f2f7f4",
        surface_bg: "#f7faf8",
        elevated_bg: "#e5f2ec",
        border: "#d6e4dd",
        fg: "#101c1b",
        muted_fg: "#546e68",
        accent_hi: "#0e7a5f",
        accent_fg: "#ffffff",
        selection_bg: "#6ee7b74d",
        active_line_bg: "#cdece0",
        comment: "#6b857d",
        keyword: "#7c3aed",
        function: "#0369a1",
        string: "#0a614b",
        number: "#b45309",
        constant: "#b45309",
        attribute: "#7c3aed",
        property: "#0e7a5f",
        variable: "#b45309",
        tag: "#0369a1",
        type_: "#0f766e",
        red: "#dc2626",
        green: "#0e7a5f",
        yellow: "#b45309",
        blue: "#0284c7",
    },
};

const TOKYO_NIGHT: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "Tokyo Night",
        mode: "dark",
        bg: "#1a1b26",
        sidebar_bg: "#16161e",
        surface_bg: "#1f2335",
        elevated_bg: "#292e42",
        border: "#3b4261",
        fg: "#c0caf5",
        muted_fg: "#737aa2",
        accent_hi: "#7aa2f7",
        accent_fg: "#1a1b26",
        selection_bg: "#33467c80",
        active_line_bg: "#343b59",
        comment: "#565f89",
        keyword: "#bb9af7",
        function: "#7aa2f7",
        string: "#9ece6a",
        number: "#ff9e64",
        constant: "#ff9e64",
        attribute: "#7dcfff",
        property: "#73daca",
        variable: "#f7768e",
        tag: "#7aa2f7",
        type_: "#2ac3de",
        red: "#f7768e",
        green: "#9ece6a",
        yellow: "#e0af68",
        blue: "#7aa2f7",
    },
    light: PaletteVariant {
        name: "Tokyo Night Day",
        mode: "light",
        bg: "#e1e2e7",
        sidebar_bg: "#d5d6db",
        surface_bg: "#e9e9ec",
        elevated_bg: "#c4c8da",
        border: "#b4b5b9",
        fg: "#3760bf",
        muted_fg: "#6172b0",
        accent_hi: "#2e7de9",
        accent_fg: "#ffffff",
        selection_bg: "#99a7df66",
        active_line_bg: "#b8c0d8",
        comment: "#848cb5",
        keyword: "#9854f1",
        function: "#2e7de9",
        string: "#587539",
        number: "#b15c00",
        constant: "#b15c00",
        attribute: "#007197",
        property: "#118c74",
        variable: "#f52a65",
        tag: "#2e7de9",
        type_: "#188092",
        red: "#f52a65",
        green: "#587539",
        yellow: "#8c6c3e",
        blue: "#2e7de9",
    },
};

const CATPPUCCIN: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "Catppuccin Mocha",
        mode: "dark",
        bg: "#1e1e2e",
        sidebar_bg: "#181825",
        surface_bg: "#24273a",
        elevated_bg: "#313244",
        border: "#45475a",
        fg: "#cdd6f4",
        muted_fg: "#9399b2",
        accent_hi: "#89b4fa",
        accent_fg: "#1e1e2e",
        selection_bg: "#585b7080",
        active_line_bg: "#3b3d57",
        comment: "#6c7086",
        keyword: "#cba6f7",
        function: "#89b4fa",
        string: "#a6e3a1",
        number: "#fab387",
        constant: "#fab387",
        attribute: "#f9e2af",
        property: "#89dceb",
        variable: "#f38ba8",
        tag: "#89b4fa",
        type_: "#94e2d5",
        red: "#f38ba8",
        green: "#a6e3a1",
        yellow: "#f9e2af",
        blue: "#89b4fa",
    },
    light: PaletteVariant {
        name: "Catppuccin Latte",
        mode: "light",
        bg: "#eff1f5",
        sidebar_bg: "#e6e9ef",
        surface_bg: "#dce0e8",
        elevated_bg: "#ccd0da",
        border: "#bcc0cc",
        fg: "#4c4f69",
        muted_fg: "#6c6f85",
        accent_hi: "#1e66f5",
        accent_fg: "#ffffff",
        selection_bg: "#acb0be66",
        active_line_bg: "#c9d0df",
        comment: "#8c8fa1",
        keyword: "#8839ef",
        function: "#1e66f5",
        string: "#40a02b",
        number: "#fe640b",
        constant: "#fe640b",
        attribute: "#df8e1d",
        property: "#04a5e5",
        variable: "#d20f39",
        tag: "#1e66f5",
        type_: "#179299",
        red: "#d20f39",
        green: "#40a02b",
        yellow: "#df8e1d",
        blue: "#1e66f5",
    },
};

const ONE: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "One Dark",
        mode: "dark",
        bg: "#282c34",
        sidebar_bg: "#21252b",
        surface_bg: "#2c313c",
        elevated_bg: "#353b45",
        border: "#3e4451",
        fg: "#abb2bf",
        muted_fg: "#7f848e",
        accent_hi: "#61afef",
        accent_fg: "#21252b",
        selection_bg: "#3e445199",
        active_line_bg: "#424959",
        comment: "#5c6370",
        keyword: "#c678dd",
        function: "#61afef",
        string: "#98c379",
        number: "#d19a66",
        constant: "#d19a66",
        attribute: "#e5c07b",
        property: "#e06c75",
        variable: "#e06c75",
        tag: "#61afef",
        type_: "#56b6c2",
        red: "#e06c75",
        green: "#98c379",
        yellow: "#e5c07b",
        blue: "#61afef",
    },
    light: PaletteVariant {
        name: "One Light",
        mode: "light",
        bg: "#fafafa",
        sidebar_bg: "#f0f0f0",
        surface_bg: "#eaeaeb",
        elevated_bg: "#dbdbdc",
        border: "#d0d0d1",
        fg: "#383a42",
        muted_fg: "#696c77",
        accent_hi: "#4078f2",
        accent_fg: "#ffffff",
        selection_bg: "#bfceff66",
        active_line_bg: "#d6dae2",
        comment: "#a0a1a7",
        keyword: "#a626a4",
        function: "#4078f2",
        string: "#50a14f",
        number: "#986801",
        constant: "#986801",
        attribute: "#c18401",
        property: "#e45649",
        variable: "#e45649",
        tag: "#4078f2",
        type_: "#0184bc",
        red: "#e45649",
        green: "#50a14f",
        yellow: "#c18401",
        blue: "#4078f2",
    },
};

const GITHUB: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "GitHub Dark Dimmed",
        mode: "dark",
        bg: "#22272e",
        sidebar_bg: "#1c2128",
        surface_bg: "#2d333b",
        elevated_bg: "#373e47",
        border: "#444c56",
        fg: "#adbac7",
        muted_fg: "#768390",
        accent_hi: "#539bf5",
        accent_fg: "#1c2128",
        selection_bg: "#316dca66",
        active_line_bg: "#3d4756",
        comment: "#768390",
        keyword: "#f47067",
        function: "#dcbdfb",
        string: "#96d0ff",
        number: "#6cb6ff",
        constant: "#6cb6ff",
        attribute: "#6cb6ff",
        property: "#6cb6ff",
        variable: "#f69d50",
        tag: "#8ddb8c",
        type_: "#dcbdfb",
        red: "#f47067",
        green: "#57ab5a",
        yellow: "#c69026",
        blue: "#539bf5",
    },
    light: PaletteVariant {
        name: "GitHub Light",
        mode: "light",
        bg: "#ffffff",
        sidebar_bg: "#f6f8fa",
        surface_bg: "#f3f4f6",
        elevated_bg: "#eaeef2",
        border: "#d0d7de",
        fg: "#1f2328",
        muted_fg: "#656d76",
        accent_hi: "#0969da",
        accent_fg: "#ffffff",
        selection_bg: "#54aeff4d",
        active_line_bg: "#d7e3f0",
        comment: "#6e7781",
        keyword: "#cf222e",
        function: "#8250df",
        string: "#0a3069",
        number: "#0550ae",
        constant: "#0550ae",
        attribute: "#0550ae",
        property: "#0550ae",
        variable: "#953800",
        tag: "#116329",
        type_: "#8250df",
        red: "#cf222e",
        green: "#1a7f37",
        yellow: "#9a6700",
        blue: "#0969da",
    },
};

const SOLARIZED: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "Solarized Dark",
        mode: "dark",
        bg: "#002b36",
        sidebar_bg: "#073642",
        surface_bg: "#073642",
        elevated_bg: "#0c4654",
        border: "#1c5463",
        fg: "#93a1a1",
        muted_fg: "#657b83",
        accent_hi: "#268bd2",
        accent_fg: "#fdf6e3",
        selection_bg: "#268bd24d",
        active_line_bg: "#135566",
        comment: "#586e75",
        keyword: "#859900",
        function: "#268bd2",
        string: "#2aa198",
        number: "#d33682",
        constant: "#cb4b16",
        attribute: "#b58900",
        property: "#268bd2",
        variable: "#cb4b16",
        tag: "#268bd2",
        type_: "#b58900",
        red: "#dc322f",
        green: "#859900",
        yellow: "#b58900",
        blue: "#268bd2",
    },
    light: PaletteVariant {
        name: "Solarized Light",
        mode: "light",
        bg: "#fdf6e3",
        sidebar_bg: "#eee8d5",
        surface_bg: "#eee8d5",
        elevated_bg: "#e4ddc8",
        border: "#d3cbb7",
        fg: "#586e75",
        muted_fg: "#839496",
        accent_hi: "#268bd2",
        accent_fg: "#fdf6e3",
        selection_bg: "#268bd233",
        active_line_bg: "#dad0b6",
        comment: "#93a1a1",
        keyword: "#859900",
        function: "#268bd2",
        string: "#2aa198",
        number: "#d33682",
        constant: "#cb4b16",
        attribute: "#b58900",
        property: "#268bd2",
        variable: "#cb4b16",
        tag: "#268bd2",
        type_: "#b58900",
        red: "#dc322f",
        green: "#859900",
        yellow: "#b58900",
        blue: "#268bd2",
    },
};

const GRUVBOX: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "Gruvbox Dark",
        mode: "dark",
        bg: "#282828",
        sidebar_bg: "#1d2021",
        surface_bg: "#32302f",
        elevated_bg: "#3c3836",
        border: "#504945",
        fg: "#ebdbb2",
        muted_fg: "#a89984",
        accent_hi: "#83a598",
        accent_fg: "#1d2021",
        selection_bg: "#50494599",
        active_line_bg: "#4a4440",
        comment: "#928374",
        keyword: "#fb4934",
        function: "#b8bb26",
        string: "#b8bb26",
        number: "#d3869b",
        constant: "#d3869b",
        attribute: "#fabd2f",
        property: "#83a598",
        variable: "#fe8019",
        tag: "#8ec07c",
        type_: "#fabd2f",
        red: "#fb4934",
        green: "#b8bb26",
        yellow: "#fabd2f",
        blue: "#83a598",
    },
    light: PaletteVariant {
        name: "Gruvbox Light",
        mode: "light",
        bg: "#fbf1c7",
        sidebar_bg: "#f2e5bc",
        surface_bg: "#ebdbb2",
        elevated_bg: "#d5c4a1",
        border: "#bdae93",
        fg: "#3c3836",
        muted_fg: "#665c54",
        accent_hi: "#076678",
        accent_fg: "#fbf1c7",
        selection_bg: "#d5c4a180",
        active_line_bg: "#dcc892",
        comment: "#928374",
        keyword: "#9d0006",
        function: "#79740e",
        string: "#79740e",
        number: "#8f3f71",
        constant: "#8f3f71",
        attribute: "#b57614",
        property: "#076678",
        variable: "#af3a03",
        tag: "#427b58",
        type_: "#b57614",
        red: "#9d0006",
        green: "#79740e",
        yellow: "#b57614",
        blue: "#076678",
    },
};

const ROSE_PINE: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "Rosé Pine",
        mode: "dark",
        bg: "#191724",
        sidebar_bg: "#1f1d2e",
        surface_bg: "#26233a",
        elevated_bg: "#312e49",
        border: "#403d52",
        fg: "#e0def4",
        muted_fg: "#908caa",
        accent_hi: "#c4a7e7",
        accent_fg: "#191724",
        selection_bg: "#403d5280",
        active_line_bg: "#3a3558",
        comment: "#6e6a86",
        keyword: "#31748f",
        function: "#ebbcba",
        string: "#f6c177",
        number: "#c4a7e7",
        constant: "#eb6f92",
        attribute: "#9ccfd8",
        property: "#9ccfd8",
        variable: "#eb6f92",
        tag: "#31748f",
        type_: "#c4a7e7",
        red: "#eb6f92",
        green: "#9ccfd8",
        yellow: "#f6c177",
        blue: "#31748f",
    },
    light: PaletteVariant {
        name: "Rosé Pine Dawn",
        mode: "light",
        bg: "#faf4ed",
        sidebar_bg: "#fffaf3",
        surface_bg: "#f2e9e1",
        elevated_bg: "#dfdad9",
        border: "#cecacd",
        fg: "#575279",
        muted_fg: "#797593",
        accent_hi: "#907aa9",
        accent_fg: "#faf4ed",
        selection_bg: "#dfdad980",
        active_line_bg: "#decbbe",
        comment: "#9893a5",
        keyword: "#286983",
        function: "#d7827e",
        string: "#ea9d34",
        number: "#907aa9",
        constant: "#b4637a",
        attribute: "#56949f",
        property: "#56949f",
        variable: "#b4637a",
        tag: "#286983",
        type_: "#907aa9",
        red: "#b4637a",
        green: "#56949f",
        yellow: "#ea9d34",
        blue: "#286983",
    },
};

const NORD: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "Nord",
        mode: "dark",
        bg: "#2e3440",
        sidebar_bg: "#272c36",
        surface_bg: "#3b4252",
        elevated_bg: "#434c5e",
        border: "#4c566a",
        fg: "#eceff4",
        muted_fg: "#9aa5b9",
        accent_hi: "#88c0d0",
        accent_fg: "#2e3440",
        selection_bg: "#4c566a80",
        active_line_bg: "#4c566a",
        comment: "#616e88",
        keyword: "#81a1c1",
        function: "#88c0d0",
        string: "#a3be8c",
        number: "#b48ead",
        constant: "#d08770",
        attribute: "#ebcb8b",
        property: "#8fbcbb",
        variable: "#bf616a",
        tag: "#81a1c1",
        type_: "#8fbcbb",
        red: "#bf616a",
        green: "#a3be8c",
        yellow: "#ebcb8b",
        blue: "#88c0d0",
    },
    light: PaletteVariant {
        name: "Nord Light",
        mode: "light",
        bg: "#eceff4",
        sidebar_bg: "#e5e9f0",
        surface_bg: "#e5e9f0",
        elevated_bg: "#d8dee9",
        border: "#c8d0e0",
        fg: "#2e3440",
        muted_fg: "#4c566a",
        accent_hi: "#5e81ac",
        accent_fg: "#eceff4",
        selection_bg: "#88c0d04d",
        active_line_bg: "#c7d3e3",
        comment: "#7b88a1",
        keyword: "#5e81ac",
        function: "#4c7899",
        string: "#4f7a44",
        number: "#8f5f86",
        constant: "#b55a3c",
        attribute: "#9e7a2b",
        property: "#3c7c7b",
        variable: "#a54242",
        tag: "#5e81ac",
        type_: "#3c7c7b",
        red: "#bf616a",
        green: "#4f7a44",
        yellow: "#9e7a2b",
        blue: "#5e81ac",
    },
};

const AYU: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "Ayu Mirage",
        mode: "dark",
        bg: "#1f2430",
        sidebar_bg: "#191e2a",
        surface_bg: "#242936",
        elevated_bg: "#2d3343",
        border: "#384152",
        fg: "#cbccc6",
        muted_fg: "#707a8c",
        accent_hi: "#73d0ff",
        accent_fg: "#1f2430",
        selection_bg: "#33415e80",
        active_line_bg: "#3a4359",
        comment: "#5c6773",
        keyword: "#ffa759",
        function: "#ffd580",
        string: "#bae67e",
        number: "#ffcc66",
        constant: "#f28779",
        attribute: "#73d0ff",
        property: "#5ccfe6",
        variable: "#f28779",
        tag: "#5ccfe6",
        type_: "#d4bfff",
        red: "#f28779",
        green: "#bae67e",
        yellow: "#ffcc66",
        blue: "#73d0ff",
    },
    light: PaletteVariant {
        name: "Ayu Light",
        mode: "light",
        bg: "#f8f9fa",
        sidebar_bg: "#f0f1f2",
        surface_bg: "#eef0f2",
        elevated_bg: "#e3e6ea",
        border: "#d4d8dd",
        fg: "#5c6166",
        muted_fg: "#8a9199",
        accent_hi: "#399ee6",
        accent_fg: "#ffffff",
        selection_bg: "#399ee633",
        active_line_bg: "#d4dae2",
        comment: "#abb0b6",
        keyword: "#fa8d3e",
        function: "#f2ae49",
        string: "#86b300",
        number: "#a37acc",
        constant: "#ed9366",
        attribute: "#399ee6",
        property: "#55b4d4",
        variable: "#f07171",
        tag: "#55b4d4",
        type_: "#a37acc",
        red: "#f07171",
        green: "#86b300",
        yellow: "#f2ae49",
        blue: "#399ee6",
    },
};

const EVERFOREST: PalettePair = PalettePair {
    dark: PaletteVariant {
        name: "Everforest Dark",
        mode: "dark",
        bg: "#2d353b",
        sidebar_bg: "#232a2e",
        surface_bg: "#343f44",
        elevated_bg: "#3d484d",
        border: "#4f585e",
        fg: "#d3c6aa",
        muted_fg: "#859289",
        accent_hi: "#a7c080",
        accent_fg: "#232a2e",
        selection_bg: "#543a4880",
        active_line_bg: "#48585e",
        comment: "#859289",
        keyword: "#e67e80",
        function: "#a7c080",
        string: "#a7c080",
        number: "#d699b6",
        constant: "#e69875",
        attribute: "#dbbc7f",
        property: "#7fbbb3",
        variable: "#e67e80",
        tag: "#83c092",
        type_: "#dbbc7f",
        red: "#e67e80",
        green: "#a7c080",
        yellow: "#dbbc7f",
        blue: "#7fbbb3",
    },
    light: PaletteVariant {
        name: "Everforest Light",
        mode: "light",
        bg: "#fdf6e3",
        sidebar_bg: "#f4f0d9",
        surface_bg: "#efebd4",
        elevated_bg: "#e6e2cc",
        border: "#d5d0ba",
        fg: "#5c6a72",
        muted_fg: "#829181",
        accent_hi: "#8da101",
        accent_fg: "#fdf6e3",
        selection_bg: "#eaedc8",
        active_line_bg: "#dcd4b0",
        comment: "#939f91",
        keyword: "#f85552",
        function: "#8da101",
        string: "#8da101",
        number: "#df69ba",
        constant: "#f57d26",
        attribute: "#dfa000",
        property: "#3a94c5",
        variable: "#f85552",
        tag: "#35a77c",
        type_: "#dfa000",
        red: "#f85552",
        green: "#8da101",
        yellow: "#dfa000",
        blue: "#3a94c5",
    },
};

fn build_all_themes_json() -> &'static str {
    static JSON: OnceLock<String> = OnceLock::new();
    JSON.get_or_init(|| {
        let mut buf = String::from("{\"name\":\"Polyglot Palettes\",\"themes\":[");
        let mut first = true;
        for palette in ThemePalette::ALL {
            let spec = palette.spec();
            let overrides = palette.variant_overrides();
            let variants = [
                (&spec.light, overrides.map(|(l, _)| l)),
                (&spec.dark, overrides.map(|(_, d)| d)),
            ];
            for (variant, ov) in variants {
                if !first {
                    buf.push(',');
                }
                first = false;
                write_variant_json(&mut buf, variant, ov);
            }
        }
        buf.push_str("]}");
        buf
    })
}

fn write_variant_json(buf: &mut String, v: &PaletteVariant, ov: Option<&VariantOverrides>) {
    let button_primary_bg = ov.map_or(v.accent_hi, |o| o.button_primary_bg);
    let button_primary_hover = ov.map_or(v.accent_hi, |o| o.button_primary_hover);
    let button_primary_active = ov.map_or(v.accent_hi, |o| o.button_primary_active);
    let button_primary_fg = ov.map_or(v.accent_fg, |o| o.button_primary_fg);
    let title_bar_bg = ov.map_or(v.surface_bg, |o| o.title_bar_bg);
    let segmented_bg = ov.map_or(v.surface_bg, |o| o.segmented_bg);
    let popover_bg = ov.map_or(v.surface_bg, |o| o.popover_bg);
    let list_active_bg = ov.map_or(v.selection_bg, |o| o.list_active_bg);
    let input_border = ov.map_or(v.border, |o| o.input_border);

    let _ = write!(
        buf,
        r###"{{
  "name": "{name}",
  "mode": "{mode}",
  "colors": {{
    "accent.background": "{elevated_bg}",
    "accent.foreground": "{fg}",
    "accordion.background": "{bg}",
    "background": "{bg}",
    "border": "{border}",
    "button.primary.background": "{button_primary_bg}",
    "button.primary.hover.background": "{button_primary_hover}",
    "button.primary.active.background": "{button_primary_active}",
    "button.primary.foreground": "{button_primary_fg}",
    "group_box.background": "{surface_bg}",
    "group_box.foreground": "{fg}",
    "caret": "{accent_hi}",
    "danger.background": "{red}",
    "danger.foreground": "{accent_fg}",
    "drag_border": "{accent_hi}",
    "drop_target.background": "{selection_bg}",
    "foreground": "{fg}",
    "info.background": "{blue}",
    "info.foreground": "{accent_fg}",
    "input.border": "{input_border}",
    "link": "{accent_hi}",
    "link.active": "{accent_hi}",
    "link.hover": "{fg}",
    "list.background": "{sidebar_bg}",
    "list.active.background": "{list_active_bg}",
    "list.active.border": "{accent_hi}",
    "list.even.background": "{surface_bg}",
    "list.head.background": "{surface_bg}",
    "list.hover.background": "{elevated_bg}",
    "list.highlight.foreground": "{accent_hi}",
    "muted.background": "{surface_bg}",
    "muted.foreground": "{muted_fg}",
    "popover.background": "{popover_bg}",
    "popover.foreground": "{fg}",
    "primary.background": "{accent_hi}",
    "primary.active.background": "{accent_hi}",
    "primary.foreground": "{accent_fg}",
    "primary.hover.background": "{accent_hi}",
    "progress_bar.background": "{accent_hi}",
    "ring": "{accent_hi}",
    "scrollbar.background": "{sidebar_bg}00",
    "scrollbar.thumb.background": "{border}",
    "scrollbar.thumb.hover.background": "{muted_fg}",
    "secondary.background": "{surface_bg}",
    "secondary.active.background": "{elevated_bg}",
    "secondary.foreground": "{fg}",
    "secondary.hover.background": "{elevated_bg}",
    "selection.background": "{selection_bg}",
    "sidebar.background": "{sidebar_bg}",
    "sidebar.accent.background": "{elevated_bg}",
    "sidebar.accent.foreground": "{fg}",
    "sidebar.border": "{border}",
    "sidebar.foreground": "{fg}",
    "sidebar.primary.background": "{accent_hi}",
    "sidebar.primary.foreground": "{accent_fg}",
    "success.background": "{green}",
    "success.foreground": "{accent_fg}",
    "switch.background": "{border}",
    "tab.background": "#00000000",
    "tab.active.background": "{bg}",
    "tab.active.foreground": "{fg}",
    "tab_bar.background": "{surface_bg}",
    "tab_bar.segmented.background": "{segmented_bg}",
    "tab.foreground": "{muted_fg}",
    "title_bar.background": "{title_bar_bg}",
    "title_bar.border": "{border}",
    "status_bar.background": "{surface_bg}",
    "status_bar.border": "{border}",
    "warning.background": "{yellow}",
    "warning.foreground": "{accent_fg}",
    "window.border": "{border}",
    "base.red": "{red}",
    "base.green": "{green}",
    "base.blue": "{blue}",
    "base.yellow": "{yellow}"
  }},
  "highlight": {{
    "editor.foreground": "{fg}",
    "editor_foreground": "{fg}",
    "editor.background": "{bg}",
    "editor_background": "{bg}",
    "editor.active_line.background": "{active_line_bg}",
    "editor_active_line": "{active_line_bg}",
    "editor.line_number": "{muted_fg}",
    "editor_line_number": "{muted_fg}",
    "editor.active_line_number": "{fg}",
    "editor_active_line_number": "{fg}",
    "syntax": {{
      "attribute": {{ "color": "{attribute}" }},
      "boolean": {{ "color": "{constant}" }},
      "comment": {{ "color": "{comment}", "font_style": "italic" }},
      "comment.doc": {{ "color": "{comment}", "font_style": "italic" }},
      "constant": {{ "color": "{constant}" }},
      "constructor": {{ "color": "{type_}" }},
      "function": {{ "color": "{function}" }},
      "keyword": {{ "color": "{keyword}" }},
      "number": {{ "color": "{number}" }},
      "operator": {{ "color": "{muted_fg}" }},
      "property": {{ "color": "{property}" }},
      "string": {{ "color": "{string}" }},
      "tag": {{ "color": "{tag}" }},
      "type": {{ "color": "{type_}" }},
      "variable": {{ "color": "{variable}" }},
      "variable.special": {{ "color": "{variable}" }}
    }}
  }}
}}"###,
        name = v.name,
        mode = v.mode,
        bg = v.bg,
        sidebar_bg = v.sidebar_bg,
        surface_bg = v.surface_bg,
        elevated_bg = v.elevated_bg,
        border = v.border,
        button_primary_bg = button_primary_bg,
        button_primary_hover = button_primary_hover,
        button_primary_active = button_primary_active,
        button_primary_fg = button_primary_fg,
        title_bar_bg = title_bar_bg,
        segmented_bg = segmented_bg,
        popover_bg = popover_bg,
        list_active_bg = list_active_bg,
        input_border = input_border,
        fg = v.fg,
        muted_fg = v.muted_fg,
        accent_hi = v.accent_hi,
        accent_fg = v.accent_fg,
        selection_bg = v.selection_bg,
        active_line_bg = v.active_line_bg,
        comment = v.comment,
        keyword = v.keyword,
        function = v.function,
        string = v.string,
        number = v.number,
        constant = v.constant,
        attribute = v.attribute,
        property = v.property,
        variable = v.variable,
        tag = v.tag,
        type_ = v.type_,
        red = v.red,
        green = v.green,
        yellow = v.yellow,
        blue = v.blue,
    );
}

/// Registers all 11 Polyglot dark/light theme palettes in `ThemeRegistry` (idempotent).
pub fn register_palettes(cx: &mut App) {
    let json = build_all_themes_json();
    let _ = ThemeRegistry::global_mut(cx).load_themes_from_str(json);
}

/// Installs the selected palette's light & dark theme configs and applies `mode` (`None` = system).
pub fn apply_palette_and_mode(
    palette: ThemePalette,
    forced_mode: Option<ThemeMode>,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    register_palettes(cx);
    let light_name = SharedString::from(palette.light_theme_name());
    let dark_name = SharedString::from(palette.dark_theme_name());

    let light_cfg = ThemeRegistry::global(cx).themes().get(&light_name).cloned();
    let dark_cfg = ThemeRegistry::global(cx).themes().get(&dark_name).cloned();

    Theme::update(cx, |theme| {
        if let Some(cfg) = light_cfg {
            theme.light_theme = cfg;
        }
        if let Some(cfg) = dark_cfg {
            theme.dark_theme = cfg;
        }
    });

    match forced_mode {
        Some(mode) => Theme::change(mode, window, cx),
        None => Theme::sync_system_appearance(window, cx),
    }

    Theme::update(cx, |theme| {
        theme.font_size = gpui_kit::px(crate::UI_REM_SIZE_PX);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_eleven_palettes_have_non_black_dark_backgrounds_and_unique_names() {
        assert_eq!(ThemePalette::ALL.len(), 11);
        assert_eq!(ThemePalette::ALL[0], ThemePalette::Polyglot);
        assert!(ThemePalette::ALL.contains(&ThemePalette::TokyoNight));
        assert_eq!(ThemePalette::default(), ThemePalette::Polyglot);
        assert_eq!(ThemePalette::from_slug("polyglot"), ThemePalette::Polyglot);
        assert_eq!(
            ThemePalette::from_slug("tokyo_night"),
            ThemePalette::TokyoNight
        );

        let mut names = std::collections::HashSet::new();
        for p in ThemePalette::ALL {
            let (dark_bg, _, light_bg, _) = p.preview_swatches();
            assert_ne!(dark_bg, "#000000");
            assert_ne!(dark_bg, "#0a0a0a");
            assert_ne!(light_bg, dark_bg);
            assert!(names.insert(p.dark_theme_name()));
            assert!(names.insert(p.light_theme_name()));
        }
        assert_eq!(names.len(), 22);
        // Ensure generated ThemeSet JSON parses cleanly with gpui-component's ThemeRegistry
        let json = build_all_themes_json();
        let mut reg = ThemeRegistry::default();
        reg.load_themes_from_str(json)
            .expect("all 22 generated themes must parse cleanly");
        assert_eq!(reg.themes().len(), 22);
        assert!(
            reg.themes()
                .contains_key(&SharedString::from("Polyglot Dark"))
        );
        assert!(
            reg.themes()
                .contains_key(&SharedString::from("Polyglot Light"))
        );
        for (name, cfg) in reg.themes() {
            let hl = cfg
                .highlight
                .as_ref()
                .expect("every theme must have highlight config");
            assert!(
                hl.editor_active_line.is_some(),
                "theme {name} must define editor.active_line.background"
            );
            assert_ne!(
                hl.editor_active_line, hl.editor_background,
                "theme {name} active line background must differ from editor background"
            );
        }
    }
}
