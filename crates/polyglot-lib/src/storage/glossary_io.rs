//! Standard CAT glossary import and export codecs:
//! - **TBX v3 (ISO 30042 / TBX-Basic)** via `quick-xml`
//! - **CSV / TSV** via `csv`
//! - **Polyglot JSON** via `serde_json`

use crate::error::PolyglotError;
use crate::storage::TranslationStore;
use crate::storage::glossary::{
    GlossaryKind, GlossaryRecord, GlossaryTermRecord, GlossaryTermUpsert,
};
use indexmap::IndexMap;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::Path;

/// Supported CAT glossary interchange formats.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum GlossaryExchangeFormat {
    /// TermBase eXchange v3 (ISO 30042 / TBX-Basic) XML format.
    Tbx,
    /// Comma-separated values format.
    Csv,
    /// Tab-separated values format.
    Tsv,
    /// Polyglot JSON glossary format.
    Json,
}

impl GlossaryExchangeFormat {
    /// Detects the glossary exchange format from a file path's extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "tbx" | "xml" => Some(Self::Tbx),
            "csv" => Some(Self::Csv),
            "tsv" => Some(Self::Tsv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    /// Returns the canonical lowercase file extension for this format.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Tbx => "tbx",
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Json => "json",
        }
    }
}

/// Parsed preview of a glossary file before committing it into SQLite.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryImportPreview {
    /// Detected or specified interchange format of the source payload.
    pub format: GlossaryExchangeFormat,
    /// Suggested glossary name extracted from the payload or file stem.
    pub suggested_name: Option<String>,
    /// Suggested glossary kind inferred from the parsed contents.
    pub suggested_kind: GlossaryKind,
    /// Source locale tag for the glossary terms.
    pub source_locale: String,
    /// Parsed term entries ready to be upserted.
    pub terms: Vec<GlossaryTermUpsert>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PolyglotGlossaryJson {
    schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    name: String,
    kind: GlossaryKind,
    source_locale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_global: bool,
    terms: Vec<GlossaryTermUpsert>,
}

/// Parsed materialized glossary payload read from `glossaries/*.json`.
#[derive(Debug, Clone)]
pub(crate) struct MaterializedGlossaryPayload {
    pub id: Option<String>,
    pub name: String,
    pub kind: GlossaryKind,
    pub source_locale: String,
    pub description: Option<String>,
    pub terms: Vec<GlossaryTermUpsert>,
}

/// Parses a `.tbx`, `.csv`, `.tsv` or `.json` glossary payload into a [`GlossaryImportPreview`].
pub fn parse_glossary_str(
    format: GlossaryExchangeFormat,
    content: &str,
    default_source_locale: &str,
    default_kind: GlossaryKind,
) -> Result<GlossaryImportPreview, PolyglotError> {
    match format {
        GlossaryExchangeFormat::Json => parse_json_glossary(content),
        GlossaryExchangeFormat::Csv => {
            parse_delimited_glossary(content, b',', format, default_source_locale, default_kind)
        }
        GlossaryExchangeFormat::Tsv => {
            parse_delimited_glossary(content, b'\t', format, default_source_locale, default_kind)
        }
        GlossaryExchangeFormat::Tbx => {
            parse_tbx_glossary(content, default_source_locale, default_kind)
        }
    }
}

/// Reads and parses a glossary file from disk, detecting format from its extension.
pub fn parse_glossary_file(
    path: &Path,
    default_source_locale: &str,
    default_kind: GlossaryKind,
) -> Result<GlossaryImportPreview, PolyglotError> {
    let format = GlossaryExchangeFormat::from_path(path).ok_or_else(|| {
        PolyglotError::Storage(format!(
            "unsupported glossary file extension: {}",
            path.display()
        ))
    })?;
    let content = std::fs::read_to_string(path).map_err(|source| PolyglotError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut preview = parse_glossary_str(format, &content, default_source_locale, default_kind)?;
    if preview.suggested_name.is_none() {
        preview.suggested_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string);
    }
    Ok(preview)
}

/// Serializes a glossary and its terms to TBX v3, CSV, TSV or JSON.
pub fn export_glossary_to_string(
    glossary: &GlossaryRecord,
    terms: &[GlossaryTermRecord],
    format: GlossaryExchangeFormat,
) -> Result<String, PolyglotError> {
    match format {
        GlossaryExchangeFormat::Json => export_json_glossary(glossary, terms),
        GlossaryExchangeFormat::Csv => export_delimited_glossary(glossary, terms, b','),
        GlossaryExchangeFormat::Tsv => export_delimited_glossary(glossary, terms, b'\t'),
        GlossaryExchangeFormat::Tbx => export_tbx_glossary(glossary, terms),
    }
}

impl TranslationStore {
    /// Imports a glossary file into a newly created glossary (or appends into an existing one).
    pub fn import_glossary_file(
        &mut self,
        path: &Path,
        project_id: Option<i64>,
        source_locale: &str,
        kind_override: Option<GlossaryKind>,
        name_override: Option<&str>,
        is_global: bool,
    ) -> Result<(GlossaryRecord, usize), PolyglotError> {
        let preview = parse_glossary_file(
            path,
            source_locale,
            kind_override.unwrap_or(GlossaryKind::Protected),
        )?;
        let name = name_override
            .map(str::to_string)
            .or(preview.suggested_name)
            .unwrap_or_else(|| "Imported Glossary".to_string());
        let kind = kind_override.unwrap_or(preview.suggested_kind);
        let glossary = self.create_glossary(
            &name,
            kind,
            &preview.source_locale,
            None,
            is_global,
            project_id,
        )?;
        let saved = self.upsert_glossary_terms(&glossary.id, &preview.terms, Some("import"))?;
        let refreshed = self.get_glossary(&glossary.id)?.unwrap_or(glossary);
        Ok((refreshed, saved.len()))
    }

    /// Exports an existing glossary to TBX v3, CSV, TSV or JSON text.
    pub fn export_glossary(
        &self,
        glossary_id: &str,
        format: GlossaryExchangeFormat,
    ) -> Result<String, PolyglotError> {
        let glossary = self
            .get_glossary(glossary_id)?
            .ok_or_else(|| PolyglotError::Storage(format!("glossary '{glossary_id}' not found")))?;
        let terms = self.list_glossary_terms(glossary_id, None)?;
        export_glossary_to_string(&glossary, &terms, format)
    }
}

// ---------------------------------------------------------------------------
// JSON codec
// ---------------------------------------------------------------------------

fn parse_json_glossary(content: &str) -> Result<GlossaryImportPreview, PolyglotError> {
    let parsed: PolyglotGlossaryJson = serde_json::from_str(content)?;
    Ok(GlossaryImportPreview {
        format: GlossaryExchangeFormat::Json,
        suggested_name: Some(parsed.name),
        suggested_kind: parsed.kind,
        source_locale: parsed.source_locale,
        terms: parsed.terms,
    })
}

pub(crate) fn parse_materialized_glossary_json(
    content: &str,
) -> Result<MaterializedGlossaryPayload, PolyglotError> {
    let parsed: PolyglotGlossaryJson = serde_json::from_str(content)?;
    Ok(MaterializedGlossaryPayload {
        id: parsed.id.filter(|s| !s.trim().is_empty()),
        name: parsed.name,
        kind: parsed.kind,
        source_locale: parsed.source_locale,
        description: parsed.description,
        terms: parsed.terms,
    })
}

pub(crate) fn serialize_glossary_materialized_json(
    glossary: &GlossaryRecord,
    terms: &[GlossaryTermRecord],
) -> Result<String, PolyglotError> {
    let mut sorted_terms: Vec<&GlossaryTermRecord> = terms.iter().collect();
    sorted_terms.sort_by(|a, b| {
        a.term
            .to_ascii_lowercase()
            .cmp(&b.term.to_ascii_lowercase())
            .then_with(|| a.term.cmp(&b.term))
    });

    let payload = PolyglotGlossaryJson {
        schema_version: 1,
        id: Some(glossary.id.clone()),
        name: glossary.name.clone(),
        kind: glossary.kind,
        source_locale: glossary.source_locale.clone(),
        description: glossary.description.clone(),
        is_global: false,
        terms: sorted_terms
            .into_iter()
            .map(|t| {
                let mut pairs: Vec<(&String, &String)> = t
                    .translations
                    .iter()
                    .map(|(k, v)| (k, &v.translation))
                    .collect();
                pairs.sort_by_key(|(a, _)| *a);
                let translations = pairs
                    .into_iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                GlossaryTermUpsert {
                    term: t.term.clone(),
                    case_sensitive: t.case_sensitive,
                    exact_match: t.exact_match,
                    part_of_speech: t.part_of_speech.clone(),
                    definition: t.definition.clone(),
                    notes: t.notes.clone(),
                    replacement: t.replacement.clone(),
                    translations,
                }
            })
            .collect(),
    };
    let mut out = serde_json::to_string_pretty(&payload)?;
    out.push('\n');
    Ok(out)
}

fn export_json_glossary(
    glossary: &GlossaryRecord,
    terms: &[GlossaryTermRecord],
) -> Result<String, PolyglotError> {
    let payload = PolyglotGlossaryJson {
        schema_version: 1,
        id: Some(glossary.id.clone()),
        name: glossary.name.clone(),
        kind: glossary.kind,
        source_locale: glossary.source_locale.clone(),
        description: glossary.description.clone(),
        is_global: glossary.is_global,
        terms: terms
            .iter()
            .map(|t| GlossaryTermUpsert {
                term: t.term.clone(),
                case_sensitive: t.case_sensitive,
                exact_match: t.exact_match,
                part_of_speech: t.part_of_speech.clone(),
                definition: t.definition.clone(),
                notes: t.notes.clone(),
                replacement: t.replacement.clone(),
                translations: t
                    .translations
                    .iter()
                    .map(|(k, v)| (k.clone(), v.translation.clone()))
                    .collect(),
            })
            .collect(),
    };
    Ok(serde_json::to_string_pretty(&payload)?)
}

// ---------------------------------------------------------------------------
// CSV / TSV codec
// ---------------------------------------------------------------------------

fn parse_delimited_glossary(
    content: &str,
    delimiter: u8,
    format: GlossaryExchangeFormat,
    default_source_locale: &str,
    default_kind: GlossaryKind,
) -> Result<GlossaryImportPreview, PolyglotError> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(content.as_bytes());
    let headers: Vec<String> = reader
        .headers()?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();

    let mut term_col = None;
    let mut case_col = None;
    let mut exact_col = None;
    let mut pos_col = None;
    let mut def_col = None;
    let mut notes_col = None;
    let mut replacement_col = None;
    let mut locale_cols: Vec<(usize, String)> = Vec::new();

    for (ix, h) in headers.iter().enumerate() {
        match h.to_ascii_lowercase().as_str() {
            "term" | "source" | "keyword" | "source_term" => term_col = Some(ix),
            "case_sensitive" | "case" => case_col = Some(ix),
            "exact_match" | "exact" => exact_col = Some(ix),
            "part_of_speech" | "pos" => pos_col = Some(ix),
            "definition" | "description" => def_col = Some(ix),
            "notes" | "note" | "comment" => notes_col = Some(ix),
            "replacement" | "preferred" => replacement_col = Some(ix),
            "dnt" | "do_not_translate" | "protected" => {}
            _ if !h.is_empty() => locale_cols.push((ix, h.clone())),
            _ => {}
        }
    }
    let term_ix = term_col.unwrap_or(0);
    let mut terms = Vec::new();
    let mut has_translations = false;

    for record in reader.records() {
        let rec = record?;
        let term = rec.get(term_ix).unwrap_or("").trim().to_string();
        if term.is_empty() {
            continue;
        }
        let mut translations = IndexMap::new();
        for (col_ix, loc) in &locale_cols {
            if let Some(val) = rec.get(*col_ix).map(str::trim).filter(|v| !v.is_empty()) {
                translations.insert(loc.clone(), val.to_string());
                has_translations = true;
            }
        }
        terms.push(GlossaryTermUpsert {
            term,
            case_sensitive: case_col
                .and_then(|i| rec.get(i))
                .map(parse_bool_cell)
                .unwrap_or(true),
            exact_match: exact_col
                .and_then(|i| rec.get(i))
                .map(parse_bool_cell)
                .unwrap_or(true),
            part_of_speech: non_empty_cell(&rec, pos_col),
            definition: non_empty_cell(&rec, def_col),
            notes: non_empty_cell(&rec, notes_col),
            replacement: non_empty_cell(&rec, replacement_col),
            translations,
        });
    }

    let suggested_kind = if has_translations {
        GlossaryKind::Terminology
    } else {
        default_kind
    };

    Ok(GlossaryImportPreview {
        format,
        suggested_name: None,
        suggested_kind,
        source_locale: default_source_locale.to_string(),
        terms,
    })
}

fn export_delimited_glossary(
    glossary: &GlossaryRecord,
    terms: &[GlossaryTermRecord],
    delimiter: u8,
) -> Result<String, PolyglotError> {
    let mut locales: Vec<String> = Vec::new();
    for t in terms {
        for loc in t.translations.keys() {
            if !locales.contains(loc) {
                locales.push(loc.clone());
            }
        }
    }
    locales.sort();

    let mut wtr = csv::WriterBuilder::new()
        .delimiter(delimiter)
        .from_writer(Vec::new());

    let mut header = vec![
        "term".to_string(),
        "case_sensitive".to_string(),
        "exact_match".to_string(),
        "part_of_speech".to_string(),
        "definition".to_string(),
        "notes".to_string(),
    ];
    if glossary.kind == GlossaryKind::Forbidden {
        header.push("replacement".to_string());
    }
    header.extend(locales.iter().cloned());
    wtr.write_record(&header)?;

    for t in terms {
        let mut row = vec![
            t.term.clone(),
            t.case_sensitive.to_string(),
            t.exact_match.to_string(),
            t.part_of_speech.clone().unwrap_or_default(),
            t.definition.clone().unwrap_or_default(),
            t.notes.clone().unwrap_or_default(),
        ];
        if glossary.kind == GlossaryKind::Forbidden {
            row.push(t.replacement.clone().unwrap_or_default());
        }
        for loc in &locales {
            row.push(
                t.translations
                    .get(loc)
                    .map(|tr| tr.translation.clone())
                    .unwrap_or_default(),
            );
        }
        wtr.write_record(&row)?;
    }

    let bytes = wtr
        .into_inner()
        .map_err(|e| PolyglotError::Storage(format!("CSV flush error: {e}")))?;
    String::from_utf8(bytes).map_err(|e| PolyglotError::Storage(format!("UTF-8 encode error: {e}")))
}

fn parse_bool_cell(raw: &str) -> bool {
    !matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "n"
    )
}

fn non_empty_cell(rec: &csv::StringRecord, col: Option<usize>) -> Option<String> {
    col.and_then(|i| rec.get(i))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

// ---------------------------------------------------------------------------
// TBX v3 (ISO 30042 / TBX-Basic) codec
// ---------------------------------------------------------------------------

fn parse_tbx_glossary(
    content: &str,
    default_source_locale: &str,
    default_kind: GlossaryKind,
) -> Result<GlossaryImportPreview, PolyglotError> {
    let mut reader = Reader::from_str(content);
    reader.config_mut().trim_text(true);

    let mut suggested_name: Option<String> = None;
    let mut source_locale = default_source_locale.to_string();
    let mut terms = Vec::new();
    let mut saw_dnt = false;
    let mut saw_forbidden = false;
    let mut saw_translations = false;

    let mut cur_lang: Option<String> = None;
    let mut cur_term: Option<String> = None;
    let mut cur_def: Option<String> = None;
    let mut cur_pos: Option<String> = None;
    let mut cur_note: Option<String> = None;
    let mut cur_translations: IndexMap<String, String> = IndexMap::new();
    let mut active_tag: Option<String> = None;
    let mut active_type: Option<String> = None;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = e.name().as_ref().to_string();
                let attr_type = get_xml_attr(e, "type");
                match name.as_str() {
                    "tbx" => {
                        if let Some(lang) = get_xml_attr(e, "xml:lang") {
                            source_locale = lang;
                        }
                    }
                    "conceptEntry" | "termEntry" => {
                        cur_term = None;
                        cur_def = None;
                        cur_pos = None;
                        cur_note = None;
                        cur_translations.clear();
                    }
                    "langSet" => {
                        cur_lang = get_xml_attr(e, "xml:lang");
                    }
                    "title" | "term" | "descrip" | "termNote" | "note" => {
                        active_tag = Some(name);
                        active_type = attr_type;
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(ref e)) => {
                let text = e.xml10_content().trim().to_string();
                if text.is_empty() {
                    buf.clear();
                    continue;
                }
                match active_tag.as_deref() {
                    Some("title") => suggested_name = Some(text),
                    Some("term") => {
                        let lang = cur_lang.as_deref().unwrap_or(&source_locale);
                        if lang.eq_ignore_ascii_case(&source_locale) || cur_term.is_none() {
                            cur_term = Some(text);
                        } else {
                            cur_translations.insert(lang.to_string(), text);
                            saw_translations = true;
                        }
                    }
                    Some("descrip") => match active_type.as_deref() {
                        Some("definition") => cur_def = Some(text),
                        Some("nonTranslatable") if text.eq_ignore_ascii_case("true") => {
                            saw_dnt = true;
                        }
                        _ => {}
                    },
                    Some("termNote") => match active_type.as_deref() {
                        Some("partOfSpeech") => cur_pos = Some(text),
                        Some("transferComment")
                            if text.to_ascii_lowercase().contains("non-translatable")
                                || text.to_ascii_lowercase().contains("do not translate") =>
                        {
                            saw_dnt = true;
                        }
                        Some("administrativeStatus")
                            if text.contains("superseded") || text.contains("notRecommended") =>
                        {
                            saw_forbidden = true;
                        }
                        _ => {}
                    },
                    Some("note") => cur_note = Some(text),
                    _ => {}
                }
            }
            Ok(Event::End(ref e)) => {
                let name = e.name().as_ref().to_string();
                if matches!(name.as_str(), "conceptEntry" | "termEntry")
                    && let Some(term) = cur_term.take()
                {
                    terms.push(GlossaryTermUpsert {
                        term,
                        case_sensitive: true,
                        exact_match: true,
                        part_of_speech: cur_pos.take(),
                        definition: cur_def.take(),
                        notes: cur_note.take(),
                        replacement: None,
                        translations: std::mem::take(&mut cur_translations),
                    });
                }
                if active_tag.as_deref() == Some(name.as_str()) {
                    active_tag = None;
                    active_type = None;
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(PolyglotError::Xml(err.to_string())),
            _ => {}
        }
        buf.clear();
    }

    let suggested_kind = if saw_forbidden {
        GlossaryKind::Forbidden
    } else if saw_dnt {
        GlossaryKind::Protected
    } else if saw_translations {
        GlossaryKind::Terminology
    } else {
        default_kind
    };

    Ok(GlossaryImportPreview {
        format: GlossaryExchangeFormat::Tbx,
        suggested_name,
        suggested_kind,
        source_locale,
        terms,
    })
}

fn export_tbx_glossary(
    glossary: &GlossaryRecord,
    terms: &[GlossaryTermRecord],
) -> Result<String, PolyglotError> {
    let mut writer = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 2);
    writer
        .write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))
        .map_err(xml_err)?;

    let mut tbx = BytesStart::new("tbx");
    tbx.push_attribute(("type", "TBX-Basic"));
    tbx.push_attribute(("style", "dca"));
    tbx.push_attribute(("xml:lang", glossary.source_locale.as_str()));
    tbx.push_attribute(("xmlns", "urn:iso:std:iso:30042:ed-2"));
    writer.write_event(Event::Start(tbx)).map_err(xml_err)?;

    write_tbx_header(&mut writer, glossary)?;

    writer
        .write_event(Event::Start(BytesStart::new("text")))
        .map_err(xml_err)?;
    writer
        .write_event(Event::Start(BytesStart::new("body")))
        .map_err(xml_err)?;

    for term in terms {
        write_tbx_concept(&mut writer, glossary, term)?;
    }

    writer
        .write_event(Event::End(BytesEnd::new("body")))
        .map_err(xml_err)?;
    writer
        .write_event(Event::End(BytesEnd::new("text")))
        .map_err(xml_err)?;
    writer
        .write_event(Event::End(BytesEnd::new("tbx")))
        .map_err(xml_err)?;

    let bytes = writer.into_inner().into_inner();
    String::from_utf8(bytes).map_err(|e| PolyglotError::Storage(format!("UTF-8 encode error: {e}")))
}

fn write_tbx_header(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    glossary: &GlossaryRecord,
) -> Result<(), PolyglotError> {
    writer
        .write_event(Event::Start(BytesStart::new("tbxHeader")))
        .map_err(xml_err)?;
    writer
        .write_event(Event::Start(BytesStart::new("fileDesc")))
        .map_err(xml_err)?;
    writer
        .write_event(Event::Start(BytesStart::new("titleStmt")))
        .map_err(xml_err)?;
    write_xml_text_elem(writer, "title", None, &glossary.name)?;
    writer
        .write_event(Event::End(BytesEnd::new("titleStmt")))
        .map_err(xml_err)?;
    writer
        .write_event(Event::End(BytesEnd::new("fileDesc")))
        .map_err(xml_err)?;
    writer
        .write_event(Event::End(BytesEnd::new("tbxHeader")))
        .map_err(xml_err)?;
    Ok(())
}

fn write_tbx_concept(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    glossary: &GlossaryRecord,
    term: &GlossaryTermRecord,
) -> Result<(), PolyglotError> {
    let mut entry = BytesStart::new("conceptEntry");
    entry.push_attribute(("id", term.id.as_str()));
    writer.write_event(Event::Start(entry)).map_err(xml_err)?;

    if let Some(def) = &term.definition
        && !def.trim().is_empty()
    {
        write_xml_text_elem(writer, "descrip", Some(("type", "definition")), def)?;
    }
    if glossary.kind == GlossaryKind::Protected {
        write_xml_text_elem(writer, "descrip", Some(("type", "nonTranslatable")), "true")?;
    }

    let mut src_lang = BytesStart::new("langSet");
    src_lang.push_attribute(("xml:lang", glossary.source_locale.as_str()));
    writer
        .write_event(Event::Start(src_lang))
        .map_err(xml_err)?;
    writer
        .write_event(Event::Start(BytesStart::new("termSec")))
        .map_err(xml_err)?;
    write_xml_text_elem(writer, "term", None, &term.term)?;
    if let Some(pos) = &term.part_of_speech
        && !pos.trim().is_empty()
    {
        write_xml_text_elem(writer, "termNote", Some(("type", "partOfSpeech")), pos)?;
    }
    if glossary.kind == GlossaryKind::Protected {
        write_xml_text_elem(
            writer,
            "termNote",
            Some(("type", "transferComment")),
            "non-translatable",
        )?;
    } else if glossary.kind == GlossaryKind::Forbidden {
        write_xml_text_elem(
            writer,
            "termNote",
            Some(("type", "administrativeStatus")),
            "supersededTerm-admn-sts",
        )?;
    }
    if let Some(note) = &term.notes
        && !note.trim().is_empty()
    {
        write_xml_text_elem(writer, "note", None, note)?;
    }
    writer
        .write_event(Event::End(BytesEnd::new("termSec")))
        .map_err(xml_err)?;
    writer
        .write_event(Event::End(BytesEnd::new("langSet")))
        .map_err(xml_err)?;

    for (loc, tr) in &term.translations {
        let mut tgt_lang = BytesStart::new("langSet");
        tgt_lang.push_attribute(("xml:lang", loc.as_str()));
        writer
            .write_event(Event::Start(tgt_lang))
            .map_err(xml_err)?;
        writer
            .write_event(Event::Start(BytesStart::new("termSec")))
            .map_err(xml_err)?;
        write_xml_text_elem(writer, "term", None, &tr.translation)?;
        writer
            .write_event(Event::End(BytesEnd::new("termSec")))
            .map_err(xml_err)?;
        writer
            .write_event(Event::End(BytesEnd::new("langSet")))
            .map_err(xml_err)?;
    }

    writer
        .write_event(Event::End(BytesEnd::new("conceptEntry")))
        .map_err(xml_err)?;
    Ok(())
}

fn write_xml_text_elem(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    tag: &str,
    attr: Option<(&str, &str)>,
    text: &str,
) -> Result<(), PolyglotError> {
    let mut start = BytesStart::new(tag);
    if let Some((k, v)) = attr {
        start.push_attribute((k, v));
    }
    writer.write_event(Event::Start(start)).map_err(xml_err)?;
    writer
        .write_event(Event::Text(BytesText::new(text)))
        .map_err(xml_err)?;
    writer
        .write_event(Event::End(BytesEnd::new(tag)))
        .map_err(xml_err)?;
    Ok(())
}

fn get_xml_attr(e: &BytesStart<'_>, key: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == key {
            return Some(attr.value.into_owned());
        }
    }
    None
}

fn xml_err(err: std::io::Error) -> PolyglotError {
    PolyglotError::Xml(err.to_string())
}
