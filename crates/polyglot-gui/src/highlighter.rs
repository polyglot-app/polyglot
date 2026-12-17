use crate::i18n::{keys, t};
use gpui_kit::component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
    InputHighlighterFactory, Rope,
};
use gpui_kit::{Context, HighlightStyle, SharedString, Window};
use polyglot_core::TargetFormat;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

/// Languages highlighted by [`PolyglotHighlighter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolyglotLanguage {
    Fluent,
    IcuMf2,
    Toml,
    Json,
    Xml,
    AppleStrings,
    GettextPo,
    Csv,
    Tsv,
    Rust,
    Properties,
    Yaml,
    Php,
    PlainText,
}

impl PolyglotLanguage {
    pub fn from_name(name: &str) -> Self {
        match name {
            "fluent" | "ftl" => Self::Fluent,
            "mf2" | "icu_mf2" => Self::IcuMf2,
            "toml" => Self::Toml,
            "json" | "xcstrings" | "icu_v1" | "icu_v2" | "i18next" | "next_intl" => Self::Json,
            "xml" | "stringsdict" | "xlf" | "xliff" | "ts" | "qt_ts_id" | "qt_ts_context"
            | "wxl" | "xaml" | "resx" | "resw" | "plist" | "dtd" => Self::Xml,
            "apple_strings" | "strings" => Self::AppleStrings,
            "gettext_po" | "po" | "pot" => Self::GettextPo,
            "csv" => Self::Csv,
            "tsv" => Self::Tsv,
            "rust" | "rs" => Self::Rust,
            "properties" | "java_properties" => Self::Properties,
            "yaml" | "yml" | "ruby_i18n" | "vue_i18n_yaml" | "neon" | "nette_neon" => Self::Yaml,
            "php" | "php_array" => Self::Php,
            _ => Self::PlainText,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fluent => "fluent",
            Self::IcuMf2 => "mf2",
            Self::Toml => "toml",
            Self::Json => "json",
            Self::Xml => "xml",
            Self::AppleStrings => "apple_strings",
            Self::GettextPo => "gettext_po",
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Rust => "rust",
            Self::Properties => "properties",
            Self::Yaml => "yaml",
            Self::Php => "php",
            Self::PlainText => "plaintext",
        }
    }

    pub fn display_name(self) -> String {
        let key = match self {
            Self::Fluent => keys::LANG_FLUENT,
            Self::IcuMf2 => keys::LANG_ICU_MF2,
            Self::Toml => keys::LANG_TOML,
            Self::Json => keys::LANG_JSON,
            Self::Xml => keys::LANG_XML,
            Self::AppleStrings => keys::LANG_APPLE_STRINGS,
            Self::GettextPo => keys::LANG_GETTEXT_PO,
            Self::Csv => keys::LANG_CSV,
            Self::Tsv => keys::LANG_TSV,
            Self::Rust => keys::LANG_RUST,
            Self::Properties => keys::LANG_JAVA_PROPERTIES,
            Self::Yaml => keys::LANG_YAML,
            Self::Php => keys::LANG_PHP,
            Self::PlainText => keys::LANG_PLAIN_TEXT,
        };
        t(key)
    }

    pub fn from_source_path(path: &Path) -> Self {
        match path.extension().and_then(|e| e.to_str()) {
            Some("ftl") => Self::Fluent,
            Some("mf2") => Self::IcuMf2,
            Some("toml") => Self::Toml,
            Some("json") | Some("xcstrings") | Some("arb") => Self::Json,
            Some("xml") | Some("stringsdict") | Some("xlf") | Some("xliff") | Some("ts")
            | Some("resx") | Some("resw") => Self::Xml,
            Some("strings") => Self::AppleStrings,
            Some("po") | Some("pot") => Self::GettextPo,
            Some("csv") => Self::Csv,
            Some("tsv") => Self::Tsv,
            Some("rs") => Self::Rust,
            Some("properties") => Self::Properties,
            Some("yaml") | Some("yml") | Some("neon") => Self::Yaml,
            Some("php") => Self::Php,
            _ => Self::PlainText,
        }
    }

    pub fn from_target_file(format: TargetFormat, relative_path: &Path) -> Self {
        match format {
            TargetFormat::Fluent => Self::Fluent,
            TargetFormat::RustKeys => Self::Rust,
            TargetFormat::AppleXcstrings
            | TargetFormat::FlutterArb
            | TargetFormat::IcuV1
            | TargetFormat::IcuV2
            | TargetFormat::I18next
            | TargetFormat::NextIntl
            | TargetFormat::WindowsResjson
            | TargetFormat::GoI18nJson
            | TargetFormat::VueI18nJson
            | TargetFormat::LaravelJson
            | TargetFormat::ChromeJson
            | TargetFormat::ReactIntlJson
            | TargetFormat::AngularTranslateJson => Self::Json,
            TargetFormat::GoI18nToml | TargetFormat::Toml => Self::Toml,
            TargetFormat::AppleStrings => {
                if relative_path
                    .extension()
                    .is_some_and(|e| e == "stringsdict")
                {
                    Self::Xml
                } else {
                    Self::AppleStrings
                }
            }
            TargetFormat::AppleXcloc => {
                if relative_path.extension().is_some_and(|e| e == "json") {
                    Self::Json
                } else {
                    Self::Xml
                }
            }
            TargetFormat::AndroidXml
            | TargetFormat::XliffV1
            | TargetFormat::XliffV2
            | TargetFormat::XliffV21
            | TargetFormat::XliffV22
            | TargetFormat::QtTsId
            | TargetFormat::QtTsContext
            | TargetFormat::WixWxl
            | TargetFormat::WpfXaml
            | TargetFormat::DotnetResx
            | TargetFormat::WindowsResw
            | TargetFormat::ApplePlist
            | TargetFormat::MozillaDtd
            | TargetFormat::ComposeResources => Self::Xml,
            TargetFormat::Csv => Self::Csv,
            TargetFormat::Tsv => Self::Tsv,
            TargetFormat::GettextPo | TargetFormat::GettextPot => Self::GettextPo,
            TargetFormat::JavaProperties => Self::Properties,
            TargetFormat::Yaml
            | TargetFormat::RubyI18n
            | TargetFormat::VueI18nYaml
            | TargetFormat::NetteNeon => Self::Yaml,
            TargetFormat::PhpArray => Self::Php,
            TargetFormat::WindowsRc => Self::PlainText,
        }
    }
}

/// Factory registered on [`EditorState`] for source and compiled output syntax highlighting.
pub fn polyglot_highlighter_factory() -> InputHighlighterFactory {
    Rc::new(|lang| {
        Some(
            Box::new(PolyglotHighlighter::new(PolyglotLanguage::from_name(lang)))
                as Box<dyn InputHighlighter>,
        )
    })
}

/// Lightweight, deterministic syntax highlighter for `.ftl`, `polyglot.toml`, and all target outputs.
pub struct PolyglotHighlighter {
    language: PolyglotLanguage,
    tokens: Vec<(Range<usize>, &'static str)>,
}

impl PolyglotHighlighter {
    pub fn new(language: PolyglotLanguage) -> Self {
        Self {
            language,
            tokens: Vec::new(),
        }
    }

    fn retokenize(&mut self, text: &str) {
        self.tokens = tokenize(self.language, text);
    }
}

impl InputHighlighter for PolyglotHighlighter {
    fn language(&self) -> SharedString {
        self.language.as_str().into()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.retokenize(&text.to_string());
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        if range.is_empty() {
            return Vec::new();
        }

        let mut runs = Vec::new();
        let mut cursor = range.start;

        // Binary-search first token whose end > range.start
        let start_idx = self
            .tokens
            .partition_point(|(tok, _)| tok.end <= range.start);
        for (tok, capture) in &self.tokens[start_idx..] {
            if tok.start >= range.end {
                break;
            }
            let seg_start = tok.start.max(cursor).min(range.end);
            let seg_end = tok.end.min(range.end);
            if seg_start > cursor {
                runs.push((cursor..seg_start, HighlightStyle::default()));
            }
            if seg_end > seg_start {
                let style = resolver.style(capture).unwrap_or_default();
                runs.push((seg_start..seg_end, style));
                cursor = seg_end;
            }
        }

        if cursor < range.end {
            runs.push((cursor..range.end, HighlightStyle::default()));
        }
        runs
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

fn tokenize(lang: PolyglotLanguage, text: &str) -> Vec<(Range<usize>, &'static str)> {
    let raw = match lang {
        PolyglotLanguage::Fluent => tokenize_fluent(text),
        PolyglotLanguage::IcuMf2 => tokenize_mf2(text),
        PolyglotLanguage::Toml => tokenize_toml(text),
        PolyglotLanguage::Json => tokenize_json(text),
        PolyglotLanguage::Xml => tokenize_xml(text),
        PolyglotLanguage::AppleStrings => tokenize_apple_strings(text),
        PolyglotLanguage::GettextPo => tokenize_gettext_po(text),
        PolyglotLanguage::Csv => tokenize_delimited(text, ','),
        PolyglotLanguage::Tsv => tokenize_delimited(text, '\t'),
        PolyglotLanguage::Rust => tokenize_rust(text),
        PolyglotLanguage::Properties => tokenize_properties(text),
        PolyglotLanguage::Yaml => tokenize_yaml(text),
        PolyglotLanguage::Php => tokenize_php(text),
        PolyglotLanguage::PlainText => Vec::new(),
    };
    normalize_spans(raw, text)
}

fn normalize_spans(
    mut spans: Vec<(Range<usize>, &'static str)>,
    text: &str,
) -> Vec<(Range<usize>, &'static str)> {
    let max_len = text.len();
    spans.retain(|(r, _)| {
        r.start < r.end
            && r.end <= max_len
            && text.is_char_boundary(r.start)
            && text.is_char_boundary(r.end)
    });
    spans.sort_by_key(|(r, _)| (r.start, r.end));
    let mut clean: Vec<(Range<usize>, &'static str)> = Vec::with_capacity(spans.len());
    let mut end_cursor = 0usize;
    for (r, cap) in spans {
        if r.start < end_cursor {
            continue;
        }
        end_cursor = r.end;
        clean.push((r, cap));
    }
    clean
}

/// Advances `idx` by one UTF-8 character (`idx` must be a valid char boundary in `s`).
#[inline]
fn advance_char(s: &str, idx: usize) -> usize {
    let bytes = s.as_bytes();
    if bytes[idx] < 0x80 {
        idx + 1
    } else {
        idx + s[idx..].chars().next().map(char::len_utf8).unwrap_or(1)
    }
}

/// Line-by-line iteration yielding `(line_start_byte, line_without_newline)`.
fn lines_with_offsets(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut offset = 0usize;
    text.split('\n').map(move |line| {
        let start = offset;
        offset += line.len() + 1;
        let trimmed_cr = line.strip_suffix('\r').unwrap_or(line);
        (start, trimmed_cr)
    })
}

fn tokenize_fluent(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    for (line_start, line) in lines_with_offsets(text) {
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();
        let abs_trimmed = line_start + leading;

        if trimmed.starts_with('#') {
            let cap = if trimmed.starts_with("###") {
                "comment.doc"
            } else {
                "comment"
            };
            spans.push((abs_trimmed..(line_start + line.len()), cap));
            continue;
        }

        // Top-level message or term definition: `id = ...` or `-term = ...`
        if leading == 0
            && let Some(eq_idx) = trimmed.find('=')
        {
            let key_part = trimmed[..eq_idx].trim_end();
            if !key_part.is_empty() && is_fluent_ident(key_part) {
                let cap = if key_part.starts_with('-') {
                    "constant"
                } else {
                    "property"
                };
                spans.push((abs_trimmed..(abs_trimmed + key_part.len()), cap));
                spans.push((
                    (abs_trimmed + eq_idx)..(abs_trimmed + eq_idx + 1),
                    "keyword",
                ));
                tokenize_fluent_inline(line, line_start, leading + eq_idx + 1, &mut spans);
                continue;
            }
        }

        // Attribute line: `    .attr = ...`
        if trimmed.starts_with('.')
            && let Some(eq_idx) = trimmed.find('=')
        {
            let attr_part = trimmed[..eq_idx].trim_end();
            if attr_part.len() > 1 && is_fluent_ident(&attr_part[1..]) {
                spans.push((abs_trimmed..(abs_trimmed + attr_part.len()), "attribute"));
                spans.push((
                    (abs_trimmed + eq_idx)..(abs_trimmed + eq_idx + 1),
                    "keyword",
                ));
                tokenize_fluent_inline(line, line_start, leading + eq_idx + 1, &mut spans);
                continue;
            }
        }

        // Variant line: `   *[other] ...` or `   [one] ...`
        let variant_slice = trimmed.strip_prefix('*');
        let (is_default, after_star, star_offset) = match variant_slice {
            Some(rest) => (true, rest, abs_trimmed + 1),
            None => (false, trimmed, abs_trimmed),
        };
        if after_star.starts_with('[')
            && let Some(close_idx) = after_star.find(']')
        {
            if is_default {
                spans.push((abs_trimmed..(abs_trimmed + 1), "keyword"));
            }
            spans.push((star_offset..(star_offset + close_idx + 1), "tag"));
            let after_close = (star_offset - line_start) + close_idx + 1;
            tokenize_fluent_inline(line, line_start, after_close, &mut spans);
            continue;
        }

        tokenize_fluent_inline(line, line_start, leading, &mut spans);
    }
    spans
}

fn tokenize_mf2(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    for (line_start, line) in lines_with_offsets(text) {
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();
        let abs_trimmed = line_start + leading;

        if trimmed.starts_with('#') {
            let cap = if trimmed.starts_with("###") {
                "comment.doc"
            } else {
                "comment"
            };
            spans.push((abs_trimmed..(line_start + line.len()), cap));
            continue;
        }

        // Top-level message definition: `key = ...`
        if leading == 0
            && let Some(eq_idx) = trimmed.find('=')
        {
            let key_part = trimmed[..eq_idx].trim_end();
            if !key_part.is_empty() && is_mf2_resource_ident(key_part) {
                spans.push((abs_trimmed..(abs_trimmed + key_part.len()), "property"));
                spans.push((
                    (abs_trimmed + eq_idx)..(abs_trimmed + eq_idx + 1),
                    "keyword",
                ));
                tokenize_mf2_inline(line, line_start, leading + eq_idx + 1, &mut spans);
                continue;
            }
        }

        // MF2 declarations and matcher keywords: `.input`, `.local`, `.match`
        if let Some(kw) = [".input", ".local", ".match"]
            .into_iter()
            .find(|k| trimmed.starts_with(k) && trimmed[k.len()..].starts_with([' ', '\t', '{']))
        {
            spans.push((abs_trimmed..(abs_trimmed + kw.len()), "keyword"));
            tokenize_mf2_inline(line, line_start, leading + kw.len(), &mut spans);
            continue;
        }

        // Matcher row variant keys before `{{`
        if let Some(double_brace) = trimmed.find("{{") {
            let key_section = &trimmed[..double_brace];
            tokenize_mf2_variant_keys(key_section, abs_trimmed, &mut spans);
            spans.push((
                (abs_trimmed + double_brace)..(abs_trimmed + double_brace + 2),
                "keyword",
            ));
            let body_start = leading + double_brace + 2;
            tokenize_mf2_inline(line, line_start, body_start, &mut spans);
            continue;
        }

        tokenize_mf2_inline(line, line_start, leading, &mut spans);
    }
    spans
}

fn tokenize_mf2_variant_keys(
    keys_slice: &str,
    abs_start: usize,
    spans: &mut Vec<(Range<usize>, &'static str)>,
) {
    let bytes = keys_slice.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i = advance_char(keys_slice, i);
        }
        let tok = &keys_slice[start..i];
        let cap = if tok == "*" { "keyword" } else { "tag" };
        spans.push(((abs_start + start)..(abs_start + i), cap));
    }
}

fn tokenize_mf2_inline(
    line: &str,
    line_start: usize,
    from: usize,
    spans: &mut Vec<(Range<usize>, &'static str)>,
) {
    let bytes = line.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next = advance_char(line, i + 1);
            spans.push(((line_start + i)..(line_start + next), "string.escape"));
            i = next;
            continue;
        }
        if bytes[i] == b'}' && i + 1 < bytes.len() && bytes[i + 1] == b'}' {
            spans.push(((line_start + i)..(line_start + i + 2), "keyword"));
            i += 2;
            continue;
        }
        if bytes[i] == b'{'
            && i + 1 < bytes.len()
            && bytes[i + 1] != b'{'
            && let Some(close_rel) = find_matching_brace(&line[i..])
        {
            let block_end = i + close_rel + 1;
            spans.push(((line_start + i)..(line_start + i + 1), "keyword"));
            tokenize_mf2_expr(&line[i + 1..i + close_rel], line_start + i + 1, spans);
            spans.push((
                (line_start + i + close_rel)..(line_start + block_end),
                "keyword",
            ));
            i = block_end;
            continue;
        }
        i = advance_char(line, i);
    }
}

fn tokenize_mf2_expr(expr: &str, abs_start: usize, spans: &mut Vec<(Range<usize>, &'static str)>) {
    let bytes = expr.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'|' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'|' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i = advance_char(expr, i + 1);
                } else {
                    i = advance_char(expr, i);
                }
            }
            if i < bytes.len() {
                i += 1;
            }
            spans.push(((abs_start + start)..(abs_start + i), "string"));
            continue;
        }
        if bytes[i] == b'$' {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_'))
            {
                i += 1;
            }
            spans.push(((abs_start + start)..(abs_start + i), "variable"));
            continue;
        }
        if bytes[i] == b':' {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
            {
                i += 1;
            }
            spans.push(((abs_start + start)..(abs_start + i), "function"));
            continue;
        }
        if bytes[i] == b'#' || (i == 0 && bytes[i] == b'/') {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
            {
                i += 1;
            }
            spans.push(((abs_start + start)..(abs_start + i), "tag"));
            continue;
        }
        if bytes[i] == b'=' {
            spans.push(((abs_start + i)..(abs_start + i + 1), "operator"));
            i += 1;
            continue;
        }
        i = advance_char(expr, i);
    }
}

fn is_mf2_resource_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn tokenize_fluent_inline(
    line: &str,
    line_start: usize,
    from: usize,
    spans: &mut Vec<(Range<usize>, &'static str)>,
) {
    let bytes = line.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && let Some(close_rel) = find_matching_brace(&line[i..])
        {
            let block_end = i + close_rel + 1;
            spans.push(((line_start + i)..(line_start + i + 1), "keyword"));
            tokenize_fluent_placeable(&line[i + 1..i + close_rel], line_start + i + 1, spans);
            spans.push((
                (line_start + block_end - 1)..(line_start + block_end),
                "keyword",
            ));
            i = block_end;
            continue;
        }
        i = advance_char(line, i);
    }
}

fn tokenize_fluent_placeable(
    inner: &str,
    base_offset: usize,
    spans: &mut Vec<(Range<usize>, &'static str)>,
) {
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let end = scan_quoted_string(inner, i);
                spans.push(((base_offset + i)..(base_offset + end), "string"));
                i = end;
            }
            b'$' => {
                let start = i;
                i += 1;
                while i < bytes.len() && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                if i > start + 1 {
                    spans.push(((base_offset + start)..(base_offset + i), "variable.special"));
                }
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() => {
                let start = i;
                i += 1;
                while i < bytes.len() && (is_ident_byte(bytes[i]) || bytes[i] == b'.') {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'(' {
                    spans.push(((base_offset + start)..(base_offset + i), "function"));
                } else {
                    spans.push(((base_offset + start)..(base_offset + i), "constant"));
                }
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'>' => {
                spans.push(((base_offset + i)..(base_offset + i + 2), "keyword"));
                i += 2;
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                spans.push(((base_offset + start)..(base_offset + i), "number"));
            }
            b if b.is_ascii_alphabetic() => {
                let start = i;
                while i < bytes.len() && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                let word = &inner[start..i];
                if i < bytes.len() && bytes[i] == b'(' {
                    spans.push(((base_offset + start)..(base_offset + i), "function"));
                } else if i < bytes.len() && bytes[i] == b':' {
                    spans.push(((base_offset + start)..(base_offset + i), "attribute"));
                } else if word.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                    spans.push(((base_offset + start)..(base_offset + i), "function"));
                } else {
                    spans.push(((base_offset + start)..(base_offset + i), "property"));
                }
            }
            _ => i = advance_char(inner, i),
        }
    }
}

fn find_matching_brace(slice: &str) -> Option<usize> {
    let bytes = slice.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i = scan_quoted_string(slice, i);
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i = advance_char(slice, i);
    }
    None
}

fn tokenize_toml(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    for (line_start, line) in lines_with_offsets(text) {
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();
        let abs_trimmed = line_start + leading;

        if trimmed.starts_with('#') {
            spans.push((abs_trimmed..(line_start + line.len()), "comment"));
            continue;
        }
        if trimmed.starts_with('[')
            && let Some(close) = trimmed.rfind(']')
        {
            spans.push((abs_trimmed..(abs_trimmed + close + 1), "type"));
            continue;
        }
        if let Some(eq_idx) = trimmed.find('=') {
            let key = trimmed[..eq_idx].trim_end();
            if !key.is_empty() {
                spans.push((abs_trimmed..(abs_trimmed + key.len()), "property"));
                spans.push((
                    (abs_trimmed + eq_idx)..(abs_trimmed + eq_idx + 1),
                    "keyword",
                ));
                tokenize_toml_or_code_values(line, line_start, leading + eq_idx + 1, &mut spans);
            }
        }
    }
    spans
}

fn tokenize_toml_or_code_values(
    line: &str,
    line_start: usize,
    from: usize,
    spans: &mut Vec<(Range<usize>, &'static str)>,
) {
    let bytes = line.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                spans.push(((line_start + i)..(line_start + line.len()), "comment"));
                break;
            }
            b'"' => {
                let end = scan_quoted_string(line, i);
                spans.push(((line_start + i)..(line_start + end), "string"));
                i = end;
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                spans.push(((line_start + start)..(line_start + i), "number"));
            }
            b if b.is_ascii_alphabetic() => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &line[start..i];
                if matches!(word, "true" | "false") {
                    spans.push(((line_start + start)..(line_start + i), "boolean"));
                }
            }
            _ => i = advance_char(line, i),
        }
    }
}

fn tokenize_json(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let end = scan_quoted_string(text, i);
                let mut look = end;
                while look < bytes.len() && bytes[look].is_ascii_whitespace() {
                    look += 1;
                }
                if look < bytes.len() && bytes[look] == b':' {
                    spans.push((i..end, "property"));
                } else {
                    tokenize_string_with_placeholders(text, i, end, &mut spans);
                }
                i = end;
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < bytes.len()
                    && (bytes[i].is_ascii_digit()
                        || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
                {
                    i += 1;
                }
                spans.push((start..i, "number"));
            }
            b if b.is_ascii_alphabetic() => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                match &text[start..i] {
                    "true" | "false" => spans.push((start..i, "boolean")),
                    "null" => spans.push((start..i, "constant")),
                    _ => {}
                }
            }
            _ => i = advance_char(text, i),
        }
    }
    spans
}

fn tokenize_xml(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if text[i..].starts_with("<!--") {
            let end = text[i..]
                .find("-->")
                .map(|rel| i + rel + 3)
                .unwrap_or(bytes.len());
            spans.push((i..end, "comment"));
            i = end;
        } else if text[i..].starts_with("<?") {
            let end = text[i..]
                .find("?>")
                .map(|rel| i + rel + 2)
                .unwrap_or(bytes.len());
            spans.push((i..end, "comment.doc"));
            i = end;
        } else if bytes[i] == b'<' {
            let close = text[i..]
                .find('>')
                .map(|rel| i + rel + 1)
                .unwrap_or(bytes.len());
            tokenize_xml_tag(&text[i..close], i, &mut spans);
            i = close;
        } else if bytes[i] == b'{' {
            let start = i;
            if let Some(rel_end) = text[i..].find('}') {
                spans.push((start..(i + rel_end + 1), "variable.special"));
                i += rel_end + 1;
            } else {
                i += 1;
            }
        } else {
            i = advance_char(text, i);
        }
    }
    spans
}

fn tokenize_xml_tag(tag: &str, base: usize, spans: &mut Vec<(Range<usize>, &'static str)>) {
    let bytes = tag.as_bytes();
    let mut i = 1usize;
    if i < bytes.len() && bytes[i] == b'/' {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i = advance_char(tag, i);
    }
    if i > name_start {
        spans.push(((base + name_start)..(base + i), "tag"));
    }
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let end = scan_quoted_string(tag, i);
            spans.push(((base + i)..(base + end), "string"));
            i = end;
        } else if bytes[i].is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
            {
                i += 1;
            }
            spans.push(((base + start)..(base + i), "attribute"));
        } else {
            i = advance_char(tag, i);
        }
    }
}

fn tokenize_apple_strings(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if text[i..].starts_with("/*") {
            let end = text[i..]
                .find("*/")
                .map(|rel| i + rel + 2)
                .unwrap_or(bytes.len());
            spans.push((i..end, "comment"));
            i = end;
        } else if text[i..].starts_with("//") {
            let end = text[i..]
                .find('\n')
                .map(|rel| i + rel)
                .unwrap_or(bytes.len());
            spans.push((i..end, "comment"));
            i = end;
        } else if bytes[i] == b'"' {
            let end = scan_quoted_string(text, i);
            let mut look = end;
            while look < bytes.len() && bytes[look].is_ascii_whitespace() {
                look += 1;
            }
            if look < bytes.len() && bytes[look] == b'=' {
                spans.push((i..end, "property"));
            } else {
                tokenize_string_with_placeholders(text, i, end, &mut spans);
            }
            i = end;
        } else if bytes[i] == b'=' {
            spans.push((i..(i + 1), "keyword"));
            i += 1;
        } else {
            i = advance_char(text, i);
        }
    }
    spans
}

fn tokenize_gettext_po(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    for (line_start, line) in lines_with_offsets(text) {
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();
        let abs_trimmed = line_start + leading;

        if trimmed.starts_with('#') {
            spans.push((abs_trimmed..(line_start + line.len()), "comment"));
            continue;
        }

        let mut pos = leading;
        for kw in ["msgid_plural", "msgctxt", "msgid", "msgstr"] {
            if trimmed.starts_with(kw) {
                let mut kw_end = kw.len();
                if kw == "msgstr"
                    && trimmed[kw_end..].starts_with('[')
                    && let Some(close) = trimmed[kw_end..].find(']')
                {
                    kw_end += close + 1;
                }
                spans.push((abs_trimmed..(abs_trimmed + kw_end), "keyword"));
                pos = leading + kw_end;
                break;
            }
        }

        while pos < line.len() {
            if line.as_bytes()[pos] == b'"' {
                let end = scan_quoted_string(line, pos);
                tokenize_string_with_placeholders(
                    line,
                    pos,
                    end,
                    &mut spans_with_offset(&mut spans, line_start),
                );
                pos = end;
            } else {
                pos = advance_char(line, pos);
            }
        }
    }
    spans
}

struct OffsetSink<'a> {
    inner: &'a mut Vec<(Range<usize>, &'static str)>,
    offset: usize,
}

impl OffsetSink<'_> {
    fn push(&mut self, item: (Range<usize>, &'static str)) {
        self.inner.push((
            (item.0.start + self.offset)..(item.0.end + self.offset),
            item.1,
        ));
    }
}

fn spans_with_offset<'a>(
    inner: &'a mut Vec<(Range<usize>, &'static str)>,
    offset: usize,
) -> OffsetSink<'a> {
    OffsetSink { inner, offset }
}

fn tokenize_delimited(text: &str, delim: char) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    for (idx, (line_start, line)) in lines_with_offsets(text).enumerate() {
        if idx == 0 && !line.is_empty() {
            spans.push((line_start..(line_start + line.len()), "keyword"));
            continue;
        }
        let mut col_idx = 0usize;
        let mut cell_start = 0usize;
        let mut in_quotes = false;
        for (i, ch) in line.char_indices() {
            if ch == '"' {
                in_quotes = !in_quotes;
            } else if ch == delim && !in_quotes {
                if cell_start < i {
                    let cap = match col_idx {
                        0 => "property",
                        1 => "comment",
                        _ => "string",
                    };
                    spans.push(((line_start + cell_start)..(line_start + i), cap));
                }
                spans.push((
                    (line_start + i)..(line_start + i + ch.len_utf8()),
                    "keyword",
                ));
                col_idx += 1;
                cell_start = i + ch.len_utf8();
            }
        }
        if cell_start < line.len() {
            let cap = match col_idx {
                0 => "property",
                1 => "comment",
                _ => "string",
            };
            spans.push(((line_start + cell_start)..(line_start + line.len()), cap));
        }
    }
    spans
}

fn tokenize_rust(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    for (line_start, line) in lines_with_offsets(text) {
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();
        if trimmed.starts_with("//") {
            let cap = if trimmed.starts_with("///") {
                "comment.doc"
            } else {
                "comment"
            };
            spans.push(((line_start + leading)..(line_start + line.len()), cap));
            continue;
        }
        let bytes = line.as_bytes();
        let mut i = leading;
        while i < bytes.len() {
            if bytes[i] == b'"' {
                let end = scan_quoted_string(line, i);
                spans.push(((line_start + i)..(line_start + end), "string"));
                i = end;
            } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &line[start..i];
                if matches!(word, "pub" | "const" | "mod" | "fn" | "let" | "struct") {
                    spans.push(((line_start + start)..(line_start + i), "keyword"));
                } else if word == "str" {
                    spans.push(((line_start + start)..(line_start + i), "type"));
                } else if word
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                {
                    spans.push(((line_start + start)..(line_start + i), "constant"));
                }
            } else {
                i = advance_char(line, i);
            }
        }
    }
    spans
}

trait SpanPush {
    fn push_span(&mut self, range: Range<usize>, capture: &'static str);
}

impl SpanPush for Vec<(Range<usize>, &'static str)> {
    fn push_span(&mut self, range: Range<usize>, capture: &'static str) {
        self.push((range, capture));
    }
}

impl SpanPush for OffsetSink<'_> {
    fn push_span(&mut self, range: Range<usize>, capture: &'static str) {
        self.push((range, capture));
    }
}

fn tokenize_string_with_placeholders<S: SpanPush>(
    text: &str,
    start: usize,
    end: usize,
    sink: &mut S,
) {
    let slice = &text[start..end];
    let bytes = slice.as_bytes();
    let mut i = 0usize;
    let mut seg_start = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if let Some(rel_close) = slice[i..].find('}') {
                if i > seg_start {
                    sink.push_span((start + seg_start)..(start + i), "string");
                }
                let ph_end = i + rel_close + 1;
                sink.push_span((start + i)..(start + ph_end), "variable.special");
                i = ph_end;
                seg_start = i;
                continue;
            }
        } else if bytes[i] == b'%'
            && i + 1 < bytes.len()
            && (bytes[i + 1] == b'@' || bytes[i + 1].is_ascii_digit() || bytes[i + 1] == b'l')
        {
            let mut ph_end = i + 2;
            while ph_end < bytes.len()
                && (bytes[ph_end].is_ascii_digit()
                    || matches!(bytes[ph_end], b'$' | b'@' | b'l' | b'd' | b's'))
            {
                let stop = matches!(bytes[ph_end], b'@' | b'd' | b's');
                ph_end += 1;
                if stop {
                    break;
                }
            }
            if i > seg_start {
                sink.push_span((start + seg_start)..(start + i), "string");
            }
            sink.push_span((start + i)..(start + ph_end), "variable.special");
            i = ph_end;
            seg_start = i;
            continue;
        }
        i = advance_char(slice, i);
    }
    if seg_start < bytes.len() {
        sink.push_span((start + seg_start)..end, "string");
    }
}

fn scan_quoted_string(text: &str, open_quote: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = open_quote + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                i = advance_char(text, i);
            }
            continue;
        }
        if bytes[i] == b'"' {
            return i + 1;
        }
        if bytes[i] == b'\n' {
            return i;
        }
        i = advance_char(text, i);
    }
    bytes.len()
}

fn is_fluent_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let ok_first = first.is_ascii_alphabetic() || first == '-';
    ok_first && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')
}

fn tokenize_properties(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut out = Vec::new();
    let mut offset = 0usize;

    for raw_line in text.split_inclusive('\n') {
        let line_len = raw_line.len();
        let content_end = raw_line.trim_end_matches(['\r', '\n']).len();
        let line = &raw_line[..content_end];
        let trimmed_start = line.len() - line.trim_start_matches([' ', '\t', '\u{000C}']).len();
        let trimmed = &line[trimmed_start..];

        if trimmed.starts_with('#') || trimmed.starts_with('!') {
            out.push((offset + trimmed_start..offset + content_end, "comment"));
        } else if !trimmed.is_empty() {
            tokenize_properties_entry(line, offset, trimmed_start, &mut out);
        }

        offset += line_len;
    }

    out
}

fn tokenize_properties_entry(
    line: &str,
    offset: usize,
    key_start: usize,
    out: &mut Vec<(Range<usize>, &'static str)>,
) {
    let bytes = line.as_bytes();
    let mut i = key_start;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if matches!(b, b'=' | b':' | b' ' | b'\t' | 0x0C) {
            break;
        }
        i += 1;
    }
    if i > key_start {
        out.push((offset + key_start..offset + i, "property"));
    }

    let mut j = i;
    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | 0x0C) {
        j += 1;
    }
    if j < bytes.len() && matches!(bytes[j], b'=' | b':') {
        out.push((offset + j..offset + j + 1, "operator"));
        j += 1;
        while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | 0x0C) {
            j += 1;
        }
    }

    if j < line.len() {
        out.push((offset + j..offset + line.len(), "string"));
    }
}

fn tokenize_yaml(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut out = Vec::new();
    let mut offset = 0usize;

    for raw_line in text.split_inclusive('\n') {
        let line_len = raw_line.len();
        let content_end = raw_line.trim_end_matches(['\r', '\n']).len();
        let line = &raw_line[..content_end];
        let trimmed_start = line.len() - line.trim_start_matches(' ').len();
        let trimmed = &line[trimmed_start..];

        if trimmed.starts_with('#') {
            out.push((offset + trimmed_start..offset + content_end, "comment"));
        } else if let Some(colon_rel) = trimmed.find(':') {
            let key_end = trimmed_start + colon_rel;
            if key_end > trimmed_start {
                out.push((offset + trimmed_start..offset + key_end, "property"));
            }
            out.push((offset + key_end..offset + key_end + 1, "operator"));
            let val_part = &line[key_end + 1..];
            let val_ws = val_part.len() - val_part.trim_start().len();
            let val_start = key_end + 1 + val_ws;
            if val_start < content_end {
                out.push((offset + val_start..offset + content_end, "string"));
            }
        }
        offset += line_len;
    }
    out
}

fn tokenize_php(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i..].starts_with(b"<?php") {
            out.push((i..i + 5, "keyword"));
            i += 5;
            continue;
        }
        if bytes[i..].starts_with(b"//") || bytes[i] == b'#' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push((start..i, "comment"));
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push((start..i, "comment"));
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push((start..i, "string"));
            continue;
        }
        if bytes[i..].starts_with(b"=>") {
            out.push((i..i + 2, "operator"));
            i += 2;
            continue;
        }
        if bytes[i..].starts_with(b"return")
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
            && bytes.get(i + 6).is_none_or(|b| !b.is_ascii_alphanumeric())
        {
            out.push((i..i + 6, "keyword"));
            i += 6;
            continue;
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestResolver;
    impl HighlightStyleResolver for TestResolver {
        fn style(&self, name: &str) -> Option<HighlightStyle> {
            let st = HighlightStyle {
                color: Some(match name {
                    "comment" | "comment.doc" => gpui_kit::hsla(0.3, 0.5, 0.5, 1.0),
                    "keyword" => gpui_kit::hsla(0.6, 0.8, 0.5, 1.0),
                    "string" => gpui_kit::hsla(0.4, 0.7, 0.4, 1.0),
                    _ => gpui_kit::hsla(0.1, 0.6, 0.5, 1.0),
                }),
                ..Default::default()
            };
            Some(st)
        }
    }

    fn assert_contiguous_styles(lang: PolyglotLanguage, sample: &str) {
        let mut hl = PolyglotHighlighter::new(lang);
        hl.retokenize(sample);
        assert!(
            !hl.tokens.is_empty() || lang == PolyglotLanguage::PlainText,
            "expected tokens for {lang:?}"
        );
        for (r, _) in &hl.tokens {
            assert!(sample.is_char_boundary(r.start));
            assert!(sample.is_char_boundary(r.end));
        }
        let full = 0..sample.len();
        let runs = hl.styles(&full, &TestResolver);
        let mut cursor = 0usize;
        for (r, _) in &runs {
            assert_eq!(r.start, cursor, "gap/overlap in {lang:?} runs: {runs:?}");
            assert!(sample.is_char_boundary(r.start));
            assert!(sample.is_char_boundary(r.end));
            assert!(r.start < r.end);
            cursor = r.end;
        }
        assert_eq!(cursor, sample.len());
    }

    #[test]
    fn highlights_fluent_and_all_output_formats_contiguously_including_multibyte_utf8() {
        let ftl = "### Header 日本語\n-brand = Polyglot\n# Note ¡Hola!\ngreeting = ¡Bienvenido, { $user }! 🎉\n    .tip = { NUMBER($n) }\nitems = { $n ->\n    [one] One\n   *[other] Many\n}\n";
        assert_contiguous_styles(PolyglotLanguage::Fluent, ftl);

        let mf2 = "### Header 日本語\n# Note ¡Hola!\nwelcome = ¡Bienvenido, {$user}! 🎉\nitems =\n    .input {$n :number}\n    .match $n\n    one {{{$n} día}}\n    *   {{{#bold}{$n} días{/bold}}}\n";
        assert_contiguous_styles(PolyglotLanguage::IcuMf2, mf2);

        let toml = "version = 1\n[project]\nname = \"App 🚀\"\nstrict = false\n";
        assert_contiguous_styles(PolyglotLanguage::Toml, toml);

        let json = "{\n  \"sourceLanguage\": \"en\",\n  \"es\": \"¡Bienvenido, {user}! 🎉\",\n  \"count\": 2,\n  \"ok\": true\n}\n";
        assert_contiguous_styles(PolyglotLanguage::Json, json);

        let xml = "<?xml version=\"1.0\"?>\n<resources>\n  <!-- cmt 日本語 -->\n  <string name=\"hi\">¡Bienvenido, {user}! 🎉</string>\n</resources>\n";
        assert_contiguous_styles(PolyglotLanguage::Xml, xml);

        let strings = "/* cmt 日本語 */\n\"hi\" = \"¡Hola %@! 🎉\";\n";
        assert_contiguous_styles(PolyglotLanguage::AppleStrings, strings);

        let po =
            "#. Note 日本語\nmsgctxt \"hi\"\nmsgid \"Hi\"\nmsgstr \"¡Bienvenido {user}! 🎉\"\n";
        assert_contiguous_styles(PolyglotLanguage::GettextPo, po);

        let csv = "key,comment,en,es\nwelcome,Greeting,\"Welcome, {user}!\",\"¡Bienvenido a Polyglot, {user}! 🎉\"\n";
        assert_contiguous_styles(PolyglotLanguage::Csv, csv);
        // Also ensure XML tokenizer never panics even on raw CSV text containing multi-byte UTF-8
        assert_contiguous_styles(PolyglotLanguage::Xml, csv);

        let tsv = "key\tcomment\ten\tes\nwelcome\tGreeting\tHello\t¡Hola 日本語!\n";
        assert_contiguous_styles(PolyglotLanguage::Tsv, tsv);

        let rust = "// @generated 日本語\npub const HI: &str = \"¡hola!\";\n";
        assert_contiguous_styles(PolyglotLanguage::Rust, rust);

        let props = "# Comment 日本語\n! Alt comment\ngreeting = ¡Bienvenido, {user}! 🎉\npath\\:key: value\\nline2\n";
        assert_contiguous_styles(PolyglotLanguage::Properties, props);

        let yaml = "# Comment 日本語\nen:\n  welcome: \"¡Hola %{user}! 🎉\"\n";
        assert_contiguous_styles(PolyglotLanguage::Yaml, yaml);

        let php = "<?php\n// Note 日本語\nreturn [\n    'welcome' => '¡Hola :user! 🎉',\n];\n";
        assert_contiguous_styles(PolyglotLanguage::Php, php);
    }
}
