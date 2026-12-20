//! Integration tests targeting high line coverage across all target format emitters.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use indexmap::IndexMap;
use polyglot_lib::config::{AndroidPluralStyle, SourceFormat, TargetConfig, TargetFormat};
use polyglot_lib::emitters::compile_target;
use polyglot_lib::ir::{
    InlineExpr, LocaleResource, MarkupKind, MatchVariant, MessageEntry, Pattern, PatternElement,
    ProjectCatalog, SelectVariant, SpanInfo, TermEntry, VariantKey,
};
use std::path::PathBuf;
use unic_langid::LanguageIdentifier;

fn lang(s: &str) -> LanguageIdentifier {
    s.parse().unwrap()
}

fn target(id: &str, format: TargetFormat) -> TargetConfig {
    TargetConfig {
        id: id.to_string(),
        format,
        output: PathBuf::from(format!("build/{id}")),
        plural_style: AndroidPluralStyle::Icu,
        include_comments: true,
    }
}

fn target_no_comments(id: &str, format: TargetFormat) -> TargetConfig {
    TargetConfig {
        include_comments: false,
        ..target(id, format)
    }
}

fn span(file: Option<&str>) -> SpanInfo {
    SpanInfo {
        file: file.map(PathBuf::from),
        line: Some(1),
        column: Some(1),
        byte_range: None,
    }
}

fn pat(elements: Vec<PatternElement>) -> Pattern {
    Pattern { elements }
}

fn text_pat(s: &str) -> Pattern {
    pat(vec![PatternElement::Text(s.to_string())])
}

fn msg(id: &str, value: Pattern, comment: Option<&str>) -> MessageEntry {
    MessageEntry {
        id: id.to_string(),
        comment: comment.map(str::to_string),
        value: Some(value),
        attributes: IndexMap::new(),
        span: span(Some("locales/en/main.ftl")),
    }
}

fn variant(key: VariantKey, is_default: bool, pattern: Pattern) -> SelectVariant {
    SelectVariant {
        key,
        is_default,
        pattern,
    }
}

fn plural_select(var: &str, variants: Vec<SelectVariant>) -> PatternElement {
    PatternElement::Select {
        selector: InlineExpr::Variable(var.to_string()),
        variants,
    }
}

fn multi_select(selectors: Vec<InlineExpr>, variants: Vec<MatchVariant>) -> PatternElement {
    PatternElement::MultiSelect {
        selectors,
        variants,
    }
}

fn make_catalog(locales: Vec<(&str, LocaleResource)>) -> ProjectCatalog {
    let mut map = IndexMap::new();
    for (code, res) in locales {
        map.insert(lang(code), res);
    }
    ProjectCatalog {
        source_format: SourceFormat::Fluent,
        source_locale: lang("en"),
        locales: map,
        diagnostics: Vec::new(),
    }
}

fn empty_locale(code: &str) -> LocaleResource {
    LocaleResource::new(lang(code), SourceFormat::Fluent)
}

fn fn_call(
    name: &str,
    positional: Vec<InlineExpr>,
    named: Vec<(&str, InlineExpr)>,
) -> PatternElement {
    let mut named_map = IndexMap::new();
    for (k, v) in named {
        named_map.insert(k.to_string(), v);
    }
    PatternElement::FunctionCall {
        name: name.to_string(),
        positional,
        named: named_map,
    }
}

fn inline_fn_call(
    name: &str,
    positional: Vec<InlineExpr>,
    named: Vec<(&str, InlineExpr)>,
) -> InlineExpr {
    let mut named_map = IndexMap::new();
    for (k, v) in named {
        named_map.insert(k.to_string(), v);
    }
    InlineExpr::FunctionCall {
        name: name.to_string(),
        positional,
        named: named_map,
    }
}

// ============================================================================
// XLIFF 1.2 / 2.0 / 2.1 / 2.2 coverage tests
// ============================================================================

fn build_xliff_edge_catalog() -> ProjectCatalog {
    let mut en = empty_locale("en");
    let mut es = empty_locale("es");

    // 1. Entry with leading/trailing whitespace, literals, adjacent text merge, unresolved refs, markup
    let complex_pat = pat(vec![
        PatternElement::Text("  Lead ".to_string()),
        PatternElement::StringLiteral("str".to_string()),
        PatternElement::NumberLiteral("42".to_string()),
        PatternElement::Text(String::new()),
        PatternElement::MessageRef {
            id: "missing_msg".to_string(),
            attribute: None,
        },
        PatternElement::TermRef {
            id: "missing_term".to_string(),
            attribute: None,
            named_args: IndexMap::new(),
        },
        PatternElement::Markup {
            name: "b".to_string(),
            kind: MarkupKind::Open,
            options: IndexMap::new(),
        },
    ]);
    en.messages.insert(
        "complex".to_string(),
        msg("complex", complex_pat.clone(), Some("Complex note")),
    );
    es.messages
        .insert("complex".to_string(), msg("complex", complex_pat, None));

    // 2. Function call with nested InlineExpr variants and space-preserving orig
    let fn_pat = pat(vec![fn_call(
        "FMT",
        vec![
            InlineExpr::NumberLiteral("10".to_string()),
            inline_fn_call(
                "INNER",
                vec![InlineExpr::StringLiteral("a  b".to_string())],
                vec![("k", InlineExpr::Variable("v".to_string()))],
            ),
            InlineExpr::MessageRef {
                id: "m1".to_string(),
                attribute: Some("attr".to_string()),
            },
            InlineExpr::MessageRef {
                id: "m2".to_string(),
                attribute: None,
            },
            InlineExpr::TermRef {
                id: "t1".to_string(),
                attribute: Some("case".to_string()),
                named_args: IndexMap::new(),
            },
            InlineExpr::TermRef {
                id: "t2".to_string(),
                attribute: None,
                named_args: IndexMap::new(),
            },
        ],
        vec![("opt", InlineExpr::StringLiteral("val".to_string()))],
    )]);
    en.messages
        .insert("fn-rich".to_string(), msg("fn-rich", fn_pat.clone(), None));
    es.messages
        .insert("fn-rich".to_string(), msg("fn-rich", fn_pat, None));

    // 3. Missing in target locale with a top-level Select (untranslated plural group)
    let plural_pat = pat(vec![plural_select(
        "count",
        vec![
            variant(
                VariantKey::Identifier("one".to_string()),
                false,
                text_pat("One"),
            ),
            variant(
                VariantKey::Identifier("other".to_string()),
                true,
                text_pat("Many"),
            ),
        ],
    )]);
    en.messages.insert(
        "missing-plural".to_string(),
        msg("missing-plural", plural_pat, Some("Plural note")),
    );

    // 4. Target has Select, source does NOT have Select
    en.messages.insert(
        "src-flat-trg-select".to_string(),
        msg("src-flat-trg-select", text_pat("Flat source"), None),
    );
    es.messages.insert(
        "src-flat-trg-select".to_string(),
        msg(
            "src-flat-trg-select",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(
                        VariantKey::Identifier("one".to_string()),
                        false,
                        text_pat("Uno"),
                    ),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        text_pat("Varios"),
                    ),
                ],
            )]),
            None,
        ),
    );

    // 5. Target has extra variant key not in source (triggers fallback to default_variant)
    en.messages.insert(
        "variant-mismatch".to_string(),
        msg(
            "variant-mismatch",
            pat(vec![plural_select(
                "n",
                vec![variant(
                    VariantKey::Identifier("other".to_string()),
                    true,
                    text_pat("Other"),
                )],
            )]),
            None,
        ),
    );
    es.messages.insert(
        "variant-mismatch".to_string(),
        msg(
            "variant-mismatch",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(
                        VariantKey::Identifier("few".to_string()),
                        false,
                        text_pat("Pocos"),
                    ),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        text_pat("Otros"),
                    ),
                ],
            )]),
            None,
        ),
    );

    // 6. Nested Select and MultiSelect
    let nested_select = pat(vec![plural_select(
        "a",
        vec![variant(
            VariantKey::Identifier("other".to_string()),
            true,
            pat(vec![plural_select(
                "b",
                vec![variant(
                    VariantKey::Identifier("other".to_string()),
                    true,
                    text_pat("Nested"),
                )],
            )]),
        )],
    )]);
    en.messages.insert(
        "nested-sel".to_string(),
        msg("nested-sel", nested_select, None),
    );

    let multi_pat = pat(vec![multi_select(
        vec![
            InlineExpr::Variable("a".to_string()),
            InlineExpr::Variable("b".to_string()),
        ],
        vec![MatchVariant {
            keys: vec![
                VariantKey::Identifier("other".to_string()),
                VariantKey::Identifier("other".to_string()),
            ],
            is_default: true,
            pattern: text_pat("Multi"),
        }],
    )]);
    en.messages
        .insert("multi-sel".to_string(), msg("multi-sel", multi_pat, None));

    // 7. NMTOKEN collisions & empty key & invalid chars
    en.messages
        .insert("".to_string(), msg("", text_pat("Empty key"), None));
    en.messages
        .insert("a/b".to_string(), msg("a/b", text_pat("First"), None));
    en.messages
        .insert("a?b".to_string(), msg("a?b", text_pat("Second"), None));
    en.messages
        .insert("a!b".to_string(), msg("a!b", text_pat("Third"), None));

    // 8. Target-only entry not present in source locale
    es.messages.insert(
        "target-only".to_string(),
        msg("target-only", text_pat("Solo destino"), None),
    );

    make_catalog(vec![("en", en), ("es", es)])
}

#[test]
fn xliff_v1_and_v2_cover_edge_branches() {
    let catalog = build_xliff_edge_catalog();

    for (id, fmt) in [
        ("xlf1", TargetFormat::XliffV1),
        ("xlf2", TargetFormat::XliffV2),
        ("xlf21", TargetFormat::XliffV21),
        ("xlf22", TargetFormat::XliffV22),
    ] {
        let res = compile_target(&catalog, &target(id, fmt)).unwrap();
        assert_eq!(res.files.len(), 2);
        let es_xml = &res.files[1].content;
        assert!(es_xml.contains("target-only"));
        assert!(es_xml.contains("xml:space=\"preserve\""));
        assert!(es_xml.contains("a_b_3"));

        // Also test include_comments = false
        let res_no_comments = compile_target(&catalog, &target_no_comments(id, fmt)).unwrap();
        assert!(!res_no_comments.files[0].content.contains("Complex note"));
    }
}

// ============================================================================
// ICU v1 & v2 coverage tests
// ============================================================================

fn build_icu_edge_catalog() -> ProjectCatalog {
    let mut en = empty_locale("en");

    // Literals, unresolved refs, markup with all option types & kinds
    let mut open_opts = IndexMap::new();
    open_opts.insert("s".to_string(), InlineExpr::StringLiteral("v".to_string()));
    open_opts.insert("n".to_string(), InlineExpr::NumberLiteral("3".to_string()));
    open_opts.insert("x".to_string(), InlineExpr::Variable("user".to_string()));
    open_opts.insert(
        "other".to_string(),
        InlineExpr::MessageRef {
            id: "m".to_string(),
            attribute: None,
        },
    );
    en.messages.insert(
        "literals-and-markup".to_string(),
        msg(
            "literals-and-markup",
            pat(vec![
                PatternElement::StringLiteral("lit".to_string()),
                PatternElement::NumberLiteral("9".to_string()),
                PatternElement::MessageRef {
                    id: "ghost_msg".to_string(),
                    attribute: None,
                },
                PatternElement::TermRef {
                    id: "ghost_term".to_string(),
                    attribute: None,
                    named_args: IndexMap::new(),
                },
                PatternElement::Markup {
                    name: "link".to_string(),
                    kind: MarkupKind::Open,
                    options: open_opts,
                },
                PatternElement::Markup {
                    name: "icon".to_string(),
                    kind: MarkupKind::Standalone,
                    options: IndexMap::new(),
                },
                PatternElement::Markup {
                    name: "link".to_string(),
                    kind: MarkupKind::Close,
                    options: IndexMap::new(),
                },
            ]),
            Some("ICU comment"),
        ),
    );

    // Functions: NUMBER with number & variable options, custom function
    en.messages.insert(
        "funcs".to_string(),
        msg(
            "funcs",
            pat(vec![
                fn_call(
                    "NUMBER",
                    vec![InlineExpr::Variable("n".to_string())],
                    vec![
                        ("min", InlineExpr::NumberLiteral("2".to_string())),
                        ("dyn", InlineExpr::Variable("v".to_string())),
                    ],
                ),
                fn_call(
                    "CUSTOM",
                    vec![InlineExpr::Variable("x".to_string())],
                    vec![],
                ),
            ]),
            None,
        ),
    );

    // Select embedded with prefix & suffix (promoted to MF2 matcher)
    en.messages.insert(
        "promoted-select".to_string(),
        msg(
            "promoted-select",
            pat(vec![
                PatternElement::Text("Prefix: ".to_string()),
                plural_select(
                    "count",
                    vec![
                        variant(
                            VariantKey::Identifier("one".to_string()),
                            false,
                            text_pat("1 item"),
                        ),
                        variant(
                            VariantKey::Identifier("other".to_string()),
                            false, // intentionally no default to test fallback `*`
                            text_pat("many"),
                        ),
                    ],
                ),
                PatternElement::Text(".".to_string()),
            ]),
            None,
        ),
    );

    // Nested Select and nested MultiSelect inside a Select variant
    en.messages.insert(
        "nested-in-select".to_string(),
        msg(
            "nested-in-select",
            pat(vec![plural_select(
                "a",
                vec![variant(
                    VariantKey::Identifier("other".to_string()),
                    true,
                    pat(vec![
                        PatternElement::Text("Outer ".to_string()),
                        plural_select(
                            "b",
                            vec![variant(
                                VariantKey::Identifier("other".to_string()),
                                true,
                                text_pat("InnerSel"),
                            )],
                        ),
                        multi_select(
                            vec![InlineExpr::Variable("c".to_string())],
                            vec![MatchVariant {
                                keys: vec![VariantKey::Identifier("other".to_string())],
                                is_default: true,
                                pattern: text_pat("InnerMulti"),
                            }],
                        ),
                    ]),
                )],
            )]),
            None,
        ),
    );

    // Top-level MultiSelect with non-function selector + nested Select in variant
    en.messages.insert(
        "top-multi".to_string(),
        msg(
            "top-multi",
            pat(vec![multi_select(
                vec![
                    InlineExpr::Variable("role".to_string()),
                    inline_fn_call(
                        "NUMBER",
                        vec![InlineExpr::Variable("n".to_string())],
                        vec![],
                    ),
                ],
                vec![
                    MatchVariant {
                        keys: vec![
                            VariantKey::Identifier("admin".to_string()),
                            VariantKey::Identifier("other".to_string()),
                        ],
                        is_default: false,
                        pattern: pat(vec![plural_select(
                            "sub",
                            vec![variant(
                                VariantKey::Identifier("other".to_string()),
                                true,
                                text_pat("Sub"),
                            )],
                        )]),
                    },
                    MatchVariant {
                        keys: vec![
                            VariantKey::Identifier("other".to_string()),
                            VariantKey::Identifier("other".to_string()),
                        ],
                        is_default: true,
                        pattern: text_pat("Fallback"),
                    },
                ],
            )]),
            None,
        ),
    );

    // Two MultiSelects at top-level so format_icu_v2_quoted_body sees MultiSelect directly
    en.messages.insert(
        "double-multi".to_string(),
        msg(
            "double-multi",
            pat(vec![
                multi_select(
                    vec![InlineExpr::Variable("a".to_string())],
                    vec![MatchVariant {
                        keys: vec![VariantKey::Identifier("other".to_string())],
                        is_default: true,
                        pattern: text_pat("A"),
                    }],
                ),
                multi_select(
                    vec![InlineExpr::Variable("b".to_string())],
                    vec![MatchVariant {
                        keys: vec![VariantKey::Identifier("other".to_string())],
                        is_default: true,
                        pattern: text_pat("B"),
                    }],
                ),
            ]),
            None,
        ),
    );

    make_catalog(vec![("en", en)])
}

#[test]
fn icu_v1_and_v2_cover_edge_branches() {
    let catalog = build_icu_edge_catalog();

    let v1 = compile_target(&catalog, &target("icu1", TargetFormat::IcuV1)).unwrap();
    let v1_json = &v1.files[0].content;
    assert!(v1_json.contains("lit9"));
    assert!(v1_json.contains("{n, number}"));

    let v2 = compile_target(&catalog, &target("icu2", TargetFormat::IcuV2)).unwrap();
    let v2_json = &v2.files[0].content;
    assert!(v2_json.contains(".match $count"));
    assert!(v2_json.contains("{#icon /}"));
    assert!(v2_json.contains(".input {$role :string}"));
}

// ============================================================================
// Qt Linguist TS coverage tests
// ============================================================================

fn build_qt_edge_catalog() -> ProjectCatalog {
    let mut en = empty_locale("en");
    let mut cs = empty_locale("cs");
    let mut lv = empty_locale("lv");
    let mut sl = empty_locale("sl");
    let mut mt = empty_locale("mt");
    let mut ga = empty_locale("ga");
    let mut ar = empty_locale("ar");

    // Source message with file named "en.ftl" so resolve_context_name falls back to "messages"
    let mut loc_file_msg = msg(
        "plain",
        pat(vec![
            PatternElement::Variable("a".to_string()),
            fn_call(
                "CUSTOM",
                vec![InlineExpr::StringLiteral("x".to_string())],
                vec![],
            ),
            PatternElement::MessageRef {
                id: "missing_ref".to_string(),
                attribute: None,
            },
            PatternElement::Markup {
                name: "b".to_string(),
                kind: MarkupKind::Open,
                options: IndexMap::new(),
            },
        ]),
        Some("Note"),
    );
    loc_file_msg.span = span(Some("locales/en/en.ftl"));
    en.messages.insert("plain".to_string(), loc_file_msg);

    // Plural with only `one` (no `other`, no default) to trigger fallback branches
    let one_only_plural = pat(vec![plural_select(
        "n",
        vec![variant(
            VariantKey::Identifier("one".to_string()),
            false,
            pat(vec![
                PatternElement::Variable("n".to_string()),
                PatternElement::Text(" item".to_string()),
            ]),
        )],
    )]);
    en.messages.insert(
        "plural-one-only".to_string(),
        msg("plural-one-only", one_only_plural.clone(), None),
    );

    // Source flat, target plural (triggers render_plural_source non-select path)
    en.messages.insert(
        "src-flat-trg-plural".to_string(),
        msg(
            "src-flat-trg-plural",
            pat(vec![
                PatternElement::Variable("n".to_string()),
                PatternElement::Text(" flat".to_string()),
            ]),
            None,
        ),
    );

    // Target has extra variable not in source + target-only entry
    cs.messages.insert(
        "plain".to_string(),
        msg(
            "plain",
            pat(vec![
                PatternElement::Variable("a".to_string()),
                PatternElement::Variable("extra".to_string()),
            ]),
            None,
        ),
    );
    cs.messages.insert(
        "src-flat-trg-plural".to_string(),
        msg("src-flat-trg-plural", one_only_plural.clone(), None),
    );
    cs.messages.insert(
        "cs-only".to_string(),
        msg("cs-only", text_pat("Jen v cs"), None),
    );

    for loc in [&mut cs, &mut lv, &mut sl, &mut mt, &mut ga, &mut ar] {
        loc.messages.insert(
            "plural-one-only".to_string(),
            msg("plural-one-only", one_only_plural.clone(), None),
        );
    }

    make_catalog(vec![
        ("en", en),
        ("cs", cs),
        ("lv", lv),
        ("sl", sl),
        ("mt", mt),
        ("ga", ga),
        ("ar", ar),
    ])
}

#[test]
fn qt_ts_covers_plural_families_and_edge_branches() {
    let catalog = build_qt_edge_catalog();

    let id_res = compile_target(&catalog, &target("qt-id", TargetFormat::QtTsId)).unwrap();
    assert_eq!(id_res.files.len(), 7);
    let cs_xml = &id_res.files[1].content;
    assert!(cs_xml.contains("cs-only"));
    assert!(cs_xml.contains("%n"));

    let ctx_res = compile_target(
        &catalog,
        &target_no_comments("qt-ctx", TargetFormat::QtTsContext),
    )
    .unwrap();
    assert!(ctx_res.files[0].content.contains("<name>messages</name>"));
    assert!(!ctx_res.files[0].content.contains("<extracomment>"));
}

// ============================================================================
// next-intl, i18next, Vue I18n, go-i18n, Flutter ARB, and web_formats tests
// ============================================================================

#[test]
fn next_intl_covers_collisions_markup_and_functions() {
    let mut en = empty_locale("en");
    // Empty key (ignored by insert_nested_key)
    en.messages
        .insert(String::new(), msg("", text_pat("Empty"), None));
    // Child first, then parent leaf -> collides with namespace object (`ns_value`)
    en.messages.insert(
        "ns.child".to_string(),
        msg("ns.child", text_pat("Child"), None),
    );
    en.messages
        .insert("ns".to_string(), msg("ns", text_pat("Parent"), None));

    // Literals, MultiSelect, Markup with options & Standalone, unresolved refs, NUMBER w/ opts, custom fn
    let mut m_opts = IndexMap::new();
    m_opts.insert(
        "href".to_string(),
        InlineExpr::StringLiteral("/".to_string()),
    );
    en.messages.insert(
        "rich".to_string(),
        msg(
            "rich",
            pat(vec![
                PatternElement::StringLiteral("s".to_string()),
                PatternElement::NumberLiteral("7".to_string()),
                multi_select(
                    vec![InlineExpr::Variable("a".to_string())],
                    vec![MatchVariant {
                        keys: vec![VariantKey::Identifier("other".to_string())],
                        is_default: true,
                        pattern: text_pat("M"),
                    }],
                ),
                PatternElement::Markup {
                    name: "a".to_string(),
                    kind: MarkupKind::Open,
                    options: m_opts,
                },
                PatternElement::Markup {
                    name: "br".to_string(),
                    kind: MarkupKind::Standalone,
                    options: IndexMap::new(),
                },
                PatternElement::Markup {
                    name: "a".to_string(),
                    kind: MarkupKind::Close,
                    options: IndexMap::new(),
                },
                PatternElement::MessageRef {
                    id: "bad-ref".to_string(),
                    attribute: None,
                },
                fn_call(
                    "NUMBER",
                    vec![InlineExpr::Variable("n".to_string())],
                    vec![("style", InlineExpr::StringLiteral("percent".to_string()))],
                ),
                fn_call(
                    "CUSTOM",
                    vec![InlineExpr::Variable("x".to_string())],
                    vec![],
                ),
            ]),
            None,
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);
    let res = compile_target(&catalog, &target("next", TargetFormat::NextIntl)).unwrap();
    let json = &res.files[0].content;
    assert!(json.contains("\"ns_value\""));
    assert!(json.contains("<br/>"));
    assert!(json.contains("{n, number}"));
    // Also exercise sanitize_next_intl_var with a hyphenated variable name
    let mut en2 = empty_locale("en");
    en2.messages.insert(
        "var-san".to_string(),
        msg(
            "var-san",
            pat(vec![PatternElement::Variable("bad-var".to_string())]),
            None,
        ),
    );
    let res2 = compile_target(
        &make_catalog(vec![("en", en2)]),
        &target("next2", TargetFormat::NextIntl),
    )
    .unwrap();
    assert!(res2.files[0].content.contains("{bad_var}"));
}

#[test]
fn i18next_covers_combined_context_plural_and_fallbacks() {
    let mut en = empty_locale("en");

    // 1. MultiSelect with 3 selectors -> cannot combine -> fallback to default
    en.messages.insert(
        "multi3".to_string(),
        msg(
            "multi3",
            pat(vec![multi_select(
                vec![
                    InlineExpr::Variable("a".to_string()),
                    InlineExpr::Variable("b".to_string()),
                    InlineExpr::Variable("c".to_string()),
                ],
                vec![MatchVariant {
                    keys: vec![
                        VariantKey::Identifier("other".to_string()),
                        VariantKey::Identifier("other".to_string()),
                        VariantKey::Identifier("other".to_string()),
                    ],
                    is_default: true,
                    pattern: text_pat("Three"),
                }],
            )]),
            None,
        ),
    );

    // 2. MultiSelect with 2 non-plural axes -> cannot combine -> fallback
    en.messages.insert(
        "multi-nonplural".to_string(),
        msg(
            "multi-nonplural",
            pat(vec![multi_select(
                vec![
                    InlineExpr::Variable("a".to_string()),
                    InlineExpr::Variable("b".to_string()),
                ],
                vec![MatchVariant {
                    keys: vec![
                        VariantKey::Identifier("foo".to_string()),
                        VariantKey::Identifier("bar".to_string()),
                    ],
                    is_default: true,
                    pattern: text_pat("NonPlural"),
                }],
            )]),
            None,
        ),
    );

    // 3. MultiSelect with context on axis 0 and plural (including Number("0")) on axis 1
    en.messages.insert(
        "ctx-then-plural".to_string(),
        msg(
            "ctx-then-plural",
            pat(vec![multi_select(
                vec![
                    InlineExpr::Variable("gender".to_string()),
                    InlineExpr::Variable("count".to_string()),
                ],
                vec![
                    MatchVariant {
                        keys: vec![
                            VariantKey::Identifier("female".to_string()),
                            VariantKey::Number("0".to_string()),
                        ],
                        is_default: false,
                        pattern: text_pat("None F"),
                    },
                    MatchVariant {
                        keys: vec![
                            VariantKey::Identifier("*".to_string()),
                            VariantKey::Identifier("one".to_string()),
                        ],
                        is_default: false,
                        pattern: text_pat("One"),
                    },
                    MatchVariant {
                        keys: vec![
                            VariantKey::Identifier("*".to_string()),
                            VariantKey::Identifier("*".to_string()),
                        ],
                        is_default: true,
                        pattern: text_pat("Other"),
                    },
                ],
            )]),
            None,
        ),
    );

    // 4. Plural with unsupported exact numeric `[2]`
    en.messages.insert(
        "exact-two".to_string(),
        msg(
            "exact-two",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(VariantKey::Number("2".to_string()), false, text_pat("Two")),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        text_pat("Other"),
                    ),
                ],
            )]),
            None,
        ),
    );

    // 5. EnumSelect with no default / no "other" -> triggers base key fallback
    en.messages.insert(
        "enum-nodef".to_string(),
        msg(
            "enum-nodef",
            pat(vec![plural_select(
                "role",
                vec![
                    variant(
                        VariantKey::Identifier("admin".to_string()),
                        false,
                        text_pat("Admin"),
                    ),
                    variant(
                        VariantKey::Identifier("guest".to_string()),
                        false,
                        text_pat("Guest"),
                    ),
                ],
            )]),
            None,
        ),
    );

    // 6. Unresolved ref, markup, custom fn, NUMBER with NumberLiteral & Variable opts, NUMBER with only Variable opt
    en.messages.insert(
        "funcs-and-refs".to_string(),
        msg(
            "funcs-and-refs",
            pat(vec![
                PatternElement::MessageRef {
                    id: "ghost".to_string(),
                    attribute: None,
                },
                PatternElement::Markup {
                    name: "b".to_string(),
                    kind: MarkupKind::Open,
                    options: IndexMap::new(),
                },
                fn_call(
                    "CUSTOM",
                    vec![InlineExpr::Variable("x".to_string())],
                    vec![],
                ),
                fn_call(
                    "NUMBER",
                    vec![InlineExpr::Variable("a".to_string())],
                    vec![
                        ("min", InlineExpr::NumberLiteral("2".to_string())),
                        ("dyn", InlineExpr::Variable("v".to_string())),
                    ],
                ),
                fn_call(
                    "NUMBER",
                    vec![InlineExpr::Variable("b".to_string())],
                    vec![("only_dyn", InlineExpr::Variable("v".to_string()))],
                ),
            ]),
            None,
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);
    let res = compile_target(&catalog, &target("i18next", TargetFormat::I18next)).unwrap();
    let json = &res.files[0].content;
    assert!(json.contains("ctx-then-plural_female_zero"));
    assert!(json.contains("\"enum-nodef\""));
    assert!(json.contains("{{a, number(min: 2)}}"));
    assert!(json.contains("{{b, number}}"));
}

#[test]
fn vue_i18n_covers_yaml_escaping_and_plural_branches() {
    let mut en = empty_locale("en");
    // Numeric key, leading-dash key, empty key, special YAML escapes
    en.messages.insert(
        "123".to_string(),
        msg("123", text_pat("a\\b\nc\rd\te\x07"), Some("Line1\n\nLine2")),
    );
    en.messages
        .insert("-dash".to_string(), msg("-dash", text_pat("Dash"), None));
    en.messages
        .insert(String::new(), msg("", text_pat("Empty"), None));

    // Plural with unsupported `[few]` and no `other`
    en.messages.insert(
        "plural-zero-only".to_string(),
        msg(
            "plural-zero-only",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(
                        VariantKey::Identifier("zero".to_string()),
                        true,
                        text_pat("Zero | pipe"),
                    ),
                    variant(
                        VariantKey::Identifier("few".to_string()),
                        false,
                        text_pat("Few"),
                    ),
                ],
            )]),
            None,
        ),
    );

    // Plural with only `other` + markup fallback in format_inline
    en.messages.insert(
        "plural-other-only".to_string(),
        msg(
            "plural-other-only",
            pat(vec![plural_select(
                "n",
                vec![variant(
                    VariantKey::Identifier("other".to_string()),
                    true,
                    pat(vec![
                        PatternElement::Text("Only other".to_string()),
                        PatternElement::Markup {
                            name: "b".to_string(),
                            kind: MarkupKind::Open,
                            options: IndexMap::new(),
                        },
                    ]),
                )],
            )]),
            None,
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);
    let yaml_res = compile_target(&catalog, &target("vue-y", TargetFormat::VueI18nYaml)).unwrap();
    let yaml = &yaml_res.files[0].content;
    assert!(yaml.contains("\"123\":"));
    assert!(yaml.contains("\\u0007"));
    assert!(yaml.contains("{'|'}"));

    let no_cmt = compile_target(
        &catalog,
        &target_no_comments("vue-nc", TargetFormat::VueI18nYaml),
    )
    .unwrap();
    assert!(!no_cmt.files[0].content.contains("# Line1"));

    // Empty locale for YAML
    let empty_cat = make_catalog(vec![("en", empty_locale("en"))]);
    let empty_res =
        compile_target(&empty_cat, &target("vue-empty", TargetFormat::VueI18nYaml)).unwrap();
    assert_eq!(empty_res.files.len(), 1);
}

#[test]
fn go_i18n_covers_all_plural_categories_and_fallbacks() {
    let mut en = empty_locale("en");
    en.messages.insert(
        "all-plurals".to_string(),
        msg(
            "all-plurals",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(
                        VariantKey::Identifier("zero".to_string()),
                        false,
                        text_pat("Z"),
                    ),
                    variant(
                        VariantKey::Identifier("one".to_string()),
                        false,
                        text_pat("O"),
                    ),
                    variant(
                        VariantKey::Identifier("two".to_string()),
                        false,
                        text_pat("T"),
                    ),
                    variant(
                        VariantKey::Identifier("few".to_string()),
                        false,
                        text_pat("F"),
                    ),
                    variant(
                        VariantKey::Identifier("many".to_string()),
                        false,
                        text_pat("M"),
                    ),
                    variant(
                        VariantKey::Number("3".to_string()),
                        false,
                        text_pat("Three"),
                    ),
                ],
            )]),
            Some("All plurals"),
        ),
    );
    // Markup fallback
    en.messages.insert(
        "markup-only".to_string(),
        msg(
            "markup-only",
            pat(vec![PatternElement::Markup {
                name: "b".to_string(),
                kind: MarkupKind::Open,
                options: IndexMap::new(),
            }]),
            None,
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);
    let json_res = compile_target(
        &catalog,
        &target_no_comments("go-j", TargetFormat::GoI18nJson),
    )
    .unwrap();
    let json = &json_res.files[0].content;
    assert!(json.contains("\"two\": \"T\""));
    assert!(json.contains("\"few\": \"F\""));
    assert!(json.contains("\"many\": \"M\""));
    assert!(!json.contains("All plurals"));

    let toml_res = compile_target(&catalog, &target("go-t", TargetFormat::GoI18nToml)).unwrap();
    assert!(
        toml_res.files[0]
            .content
            .contains("description = \"All plurals\"")
    );
}

#[test]
fn flutter_arb_covers_placeholder_upgrades_and_edge_elements() {
    let mut en = empty_locale("en");
    en.messages.insert(
        "123start".to_string(),
        msg(
            "123start",
            pat(vec![
                PatternElement::StringLiteral("S".to_string()),
                PatternElement::NumberLiteral("5".to_string()),
                // Repeat String var to hit (String, String) upgrade
                PatternElement::Variable("s".to_string()),
                PatternElement::Variable("s".to_string()),
                // Upgrade String -> DateTime
                PatternElement::Variable("dt".to_string()),
                fn_call(
                    "DATETIME",
                    vec![InlineExpr::Variable("dt".to_string())],
                    vec![],
                ),
                // NUMBER with named options
                fn_call(
                    "NUMBER",
                    vec![InlineExpr::Variable("num".to_string())],
                    vec![("style", InlineExpr::StringLiteral("currency".to_string()))],
                ),
                // Custom function
                fn_call(
                    "CUSTOM",
                    vec![InlineExpr::Variable("c".to_string())],
                    vec![],
                ),
                // MultiSelect, Markup, unresolved MessageRef (with & without attr), TermRef
                multi_select(
                    vec![InlineExpr::Variable("a".to_string())],
                    vec![MatchVariant {
                        keys: vec![VariantKey::Identifier("other".to_string())],
                        is_default: true,
                        pattern: text_pat("M"),
                    }],
                ),
                PatternElement::Markup {
                    name: "i".to_string(),
                    kind: MarkupKind::Open,
                    options: IndexMap::new(),
                },
                PatternElement::MessageRef {
                    id: "m1".to_string(),
                    attribute: Some("a1".to_string()),
                },
                PatternElement::MessageRef {
                    id: "m2".to_string(),
                    attribute: None,
                },
                PatternElement::TermRef {
                    id: "t1".to_string(),
                    attribute: None,
                    named_args: IndexMap::new(),
                },
            ]),
            Some("Desc"),
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);
    let res = compile_target(
        &catalog,
        &target_no_comments("arb", TargetFormat::FlutterArb),
    )
    .unwrap();
    let arb = &res.files[0].content;
    assert!(arb.contains("\"_123start\""));
    assert!(arb.contains("\"DateTime\""));
    assert!(!arb.contains("Desc"));
}

#[test]
fn web_formats_cover_toml_chrome_and_angular_edges() {
    let mut en = empty_locale("en");
    en.messages.insert(
        "escapes".to_string(),
        msg(
            "escapes",
            text_pat("a\\b\nc\rd\t$1"),
            Some("First line\n\nSecond line"),
        ),
    );
    en.messages.insert(
        "complex".to_string(),
        msg(
            "complex",
            pat(vec![
                PatternElement::Variable("x".to_string()),
                PatternElement::Variable("x".to_string()),
                fn_call(
                    "NUMBER",
                    vec![InlineExpr::Variable("n".to_string())],
                    vec![],
                ),
                fn_call("NOARG", vec![], vec![]),
                multi_select(
                    vec![InlineExpr::Variable("a".to_string())],
                    vec![MatchVariant {
                        keys: vec![VariantKey::Identifier("other".to_string())],
                        is_default: true,
                        pattern: pat(vec![plural_select(
                            "b",
                            vec![variant(
                                VariantKey::Identifier("other".to_string()),
                                true,
                                text_pat("Nested"),
                            )],
                        )]),
                    }],
                ),
                PatternElement::MessageRef {
                    id: "ghost".to_string(),
                    attribute: None,
                },
                PatternElement::Markup {
                    name: "b".to_string(),
                    kind: MarkupKind::Open,
                    options: IndexMap::new(),
                },
            ]),
            None,
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);
    let toml_res = compile_target(&catalog, &target("toml", TargetFormat::Toml)).unwrap();
    assert!(toml_res.files[0].content.contains("#\n# Second line"));
    assert!(toml_res.files[0].content.contains("\\\\"));

    let chrome_res = compile_target(&catalog, &target("chrome", TargetFormat::ChromeJson)).unwrap();
    assert!(chrome_res.files[0].content.contains("$X$"));

    let ngx_res =
        compile_target(&catalog, &target("ngx", TargetFormat::AngularTranslateJson)).unwrap();
    assert!(ngx_res.files[0].content.contains("{{x}}"));
}

// ============================================================================
// Windows RC, Fluent/RustKeys, XCLOC, common, YAML/Ruby i18n, and WiX tests
// ============================================================================

#[test]
fn windows_rc_covers_languages_escapes_long_strings_and_collisions() {
    let mut en = empty_locale("en");
    // Duplicate normalized RC identifiers + trailing underscore + punctuation-only
    en.messages.insert(
        "foo-bar".to_string(),
        msg("foo-bar", text_pat("A\\B\nC\rD\tE"), Some("Line1\n\nLine2")),
    );
    en.messages
        .insert("foo_bar".to_string(), msg("foo_bar", text_pat("Dup"), None));
    en.messages
        .insert("trail_".to_string(), msg("trail_", text_pat("Trail"), None));
    en.messages
        .insert("---".to_string(), msg("---", text_pat("Unnamed"), None));
    // Over 4097 chars warning + unresolved ref fallback
    en.messages.insert(
        "very-long".to_string(),
        msg(
            "very-long",
            pat(vec![
                PatternElement::Text("x".repeat(4100)),
                PatternElement::MessageRef {
                    id: "ghost".to_string(),
                    attribute: None,
                },
            ]),
            None,
        ),
    );

    let extra_locales = [
        "en-GB", "en-CA", "en-AU", "es-MX", "fr-CA", "fr-CH", "de-AT", "de-CH", "de", "it",
        "pt-BR", "pt", "ja", "ko", "zh-TW", "zh-CN", "ru", "nl", "pl", "sv", "ar", "he", "hi",
        "tr", "uk", "vi", "eo",
    ];
    let mut locales = vec![("en", en)];
    for code in extra_locales {
        let mut loc = empty_locale(code);
        loc.messages
            .insert("foo-bar".to_string(), msg("foo-bar", text_pat("Hi"), None));
        locales.push((code, loc));
    }

    let catalog = make_catalog(locales);
    let res = compile_target(&catalog, &target("rc", TargetFormat::WindowsRc)).unwrap();
    assert_eq!(res.files.len(), 1 + 1 + extra_locales.len());
    assert!(res.files[0].content.contains("IDS_FOO_BAR_2"));
    assert!(res.files[0].content.contains("IDS_UNNAMED"));
    assert!(res.files[1].content.contains("\\\\"));
}

#[test]
fn fluent_and_rust_keys_cover_mf2_lossy_and_collisions() {
    let mut en = empty_locale("en");
    en.resource_comments.push("Header comment".to_string());

    // Rust keys collisions: msg+msg and attr+msg, plus digit-leading key
    let mut m_foo = msg("foo-bar", text_pat("A"), Some("Doc"));
    m_foo.attributes.insert("baz".to_string(), text_pat("Attr"));
    en.messages.insert("foo-bar".to_string(), m_foo);
    en.messages
        .insert("foo_bar".to_string(), msg("foo_bar", text_pat("B"), None));
    en.messages.insert(
        "foo_bar_baz".to_string(),
        msg("foo_bar_baz", text_pat("C"), None),
    );
    en.messages
        .insert("123num".to_string(), msg("123num", text_pat("D"), None));

    // Dotted key for MF2 grouping + invalid fluent idents
    en.messages.insert(
        "grp.sub".to_string(),
        msg("grp.sub", text_pat("Grouped {brace}"), Some("Grp note")),
    );
    en.messages
        .insert("!bang".to_string(), msg("!bang", text_pat("Bang"), None));
    en.messages
        .insert(String::new(), msg("", text_pat("Empty"), None));

    // Rich elements: StringLiteral, NumberLiteral, MessageRef w/ & w/o attr, TermRef w/ attr,
    // MultiSelect, Markup, and FunctionCall exercising all serialize_inline variants
    let mut term_args = IndexMap::new();
    term_args.insert(
        "case".to_string(),
        InlineExpr::NumberLiteral("2".to_string()),
    );
    en.messages.insert(
        "rich-ftl".to_string(),
        msg(
            "rich-ftl",
            pat(vec![
                PatternElement::StringLiteral("s".to_string()),
                PatternElement::NumberLiteral("42".to_string()),
                PatternElement::MessageRef {
                    id: "m1".to_string(),
                    attribute: Some("a1".to_string()),
                },
                PatternElement::MessageRef {
                    id: "m2".to_string(),
                    attribute: None,
                },
                PatternElement::TermRef {
                    id: "brand".to_string(),
                    attribute: Some("case".to_string()),
                    named_args: IndexMap::new(),
                },
                fn_call(
                    "WRAP",
                    vec![
                        inline_fn_call(
                            "string",
                            vec![InlineExpr::Variable("v".to_string())],
                            vec![],
                        ),
                        inline_fn_call(
                            "OTHER",
                            vec![InlineExpr::NumberLiteral("3".to_string())],
                            vec![("k", InlineExpr::StringLiteral("v".to_string()))],
                        ),
                        InlineExpr::MessageRef {
                            id: "m1".to_string(),
                            attribute: Some("a1".to_string()),
                        },
                        InlineExpr::MessageRef {
                            id: "m2".to_string(),
                            attribute: None,
                        },
                        InlineExpr::TermRef {
                            id: "t1".to_string(),
                            attribute: Some("c".to_string()),
                            named_args: term_args,
                        },
                        InlineExpr::TermRef {
                            id: "t2".to_string(),
                            attribute: None,
                            named_args: IndexMap::new(),
                        },
                    ],
                    vec![],
                ),
                multi_select(
                    vec![InlineExpr::Variable("x".to_string())],
                    vec![MatchVariant {
                        keys: vec![VariantKey::Identifier("other".to_string())],
                        is_default: true,
                        pattern: text_pat("MultiFallback"),
                    }],
                ),
                PatternElement::Markup {
                    name: "b".to_string(),
                    kind: MarkupKind::Open,
                    options: IndexMap::new(),
                },
            ]),
            None,
        ),
    );

    let mut catalog = make_catalog(vec![("en", en)]);
    catalog.source_format = SourceFormat::IcuV2;

    let ftl_res = compile_target(
        &catalog,
        &target_no_comments("ftl-nc", TargetFormat::Fluent),
    )
    .unwrap();
    let ftl = &ftl_res.files[0].content;
    assert!(ftl.contains(".sub = Grouped"));
    assert!(ftl.contains("MultiFallback"));
    assert!(!ftl.contains("Header comment"));

    let rust_res = compile_target(&catalog, &target("rk", TargetFormat::RustKeys)).unwrap();
    assert!(rust_res.files[0].content.contains("KEY_123NUM"));
    assert!(!rust_res.diagnostics.is_empty());

    // Empty catalog (no source locale) for emit_rust_keys
    let empty_cat = ProjectCatalog {
        source_format: SourceFormat::Fluent,
        source_locale: lang("en"),
        locales: IndexMap::new(),
        diagnostics: Vec::new(),
    };
    let empty_rk = compile_target(&empty_cat, &target("rk-empty", TargetFormat::RustKeys)).unwrap();
    assert_eq!(empty_rk.files.len(), 1);
}

#[test]
fn xcloc_covers_single_locale_target_only_and_multi_vars() {
    // 1. Single-locale catalog
    let mut en_single = empty_locale("en");
    en_single.messages.insert(
        "two-vars".to_string(),
        msg(
            "two-vars",
            pat(vec![
                PatternElement::Variable("a".to_string()),
                PatternElement::Text(" and ".to_string()),
                PatternElement::Variable("b".to_string()),
                PatternElement::MessageRef {
                    id: "ghost".to_string(),
                    attribute: None,
                },
            ]),
            Some("Single note"),
        ),
    );
    let single_cat = make_catalog(vec![("en", en_single.clone())]);
    let single_res =
        compile_target(&single_cat, &target("xcloc-s", TargetFormat::AppleXcloc)).unwrap();
    assert_eq!(single_res.files.len(), 2);
    assert!(single_res.files[1].content.contains("%1$@"));
    assert!(single_res.files[1].content.contains("%2$@"));

    // 2. Multi-locale catalog with target-only key & target-only comment
    let mut es = empty_locale("es");
    es.messages.insert(
        "target-only".to_string(),
        msg("target-only", text_pat("Solo"), Some("Nota destino")),
    );
    let multi_cat = make_catalog(vec![("en", en_single), ("es", es)]);
    let multi_res =
        compile_target(&multi_cat, &target("xcloc-m", TargetFormat::AppleXcloc)).unwrap();
    let xliff = &multi_res.files[1].content;
    assert!(xliff.contains("target-only"));
    assert!(xliff.contains("Nota destino"));
}

#[test]
fn common_helpers_cover_direct_edge_cases() {
    use polyglot_lib::emitters::common::{
        android_values_dir, collect_ordered_vars, deduplicate_identifier, default_match_variant,
        default_variant, icu_variant_branch_key, warn_missing_locale_messages,
        warn_standalone_terms,
    };
    use std::collections::HashSet;

    // warn_standalone_terms returns early for native Fluent
    let mut en = empty_locale("en");
    en.terms.insert(
        "brand".to_string(),
        TermEntry {
            id: "brand".to_string(),
            comment: None,
            value: text_pat("Polyglot"),
            attributes: IndexMap::new(),
            span: span(None),
        },
    );
    let cat = make_catalog(vec![("en", en)]);
    let mut diags = Vec::new();
    warn_standalone_terms(&cat, &target("f", TargetFormat::Fluent), &mut diags);
    assert!(diags.is_empty());

    // warn_missing_locale_messages returns early when source_locale absent
    let empty_cat = ProjectCatalog {
        source_format: SourceFormat::Fluent,
        source_locale: lang("en"),
        locales: IndexMap::new(),
        diagnostics: Vec::new(),
    };
    warn_missing_locale_messages(&empty_cat, &target("i", TargetFormat::IcuV1), &mut diags);
    assert!(diags.is_empty());

    // default_variant & default_match_variant fallbacks
    let v_other = vec![
        variant(
            VariantKey::Identifier("a".to_string()),
            false,
            text_pat("A"),
        ),
        variant(
            VariantKey::Identifier("other".to_string()),
            false,
            text_pat("O"),
        ),
    ];
    assert_eq!(default_variant(&v_other).unwrap().key.as_str(), "other");
    let v_last = vec![
        variant(
            VariantKey::Identifier("a".to_string()),
            false,
            text_pat("A"),
        ),
        variant(
            VariantKey::Identifier("b".to_string()),
            false,
            text_pat("B"),
        ),
    ];
    assert_eq!(default_variant(&v_last).unwrap().key.as_str(), "b");

    let mv = vec![MatchVariant {
        keys: vec![VariantKey::Identifier("x".to_string())],
        is_default: false,
        pattern: text_pat("X"),
    }];
    assert_eq!(default_match_variant(&mv).unwrap().keys[0].as_str(), "x");

    // collect_ordered_vars with Select, MultiSelect, Markup
    let vars = collect_ordered_vars(&pat(vec![
        plural_select(
            "s1",
            vec![variant(
                VariantKey::Identifier("other".to_string()),
                true,
                pat(vec![PatternElement::Variable("v1".to_string())]),
            )],
        ),
        multi_select(
            vec![InlineExpr::Variable("m1".to_string())],
            vec![MatchVariant {
                keys: vec![VariantKey::Identifier("other".to_string())],
                is_default: true,
                pattern: pat(vec![PatternElement::Variable("v2".to_string())]),
            }],
        ),
        PatternElement::Markup {
            name: "b".to_string(),
            kind: MarkupKind::Open,
            options: IndexMap::new(),
        },
    ]));
    assert_eq!(vars, vec!["s1", "v1", "m1", "v2"]);

    // android_values_dir with region, script, script+region
    let src = lang("en");
    assert_eq!(android_values_dir(&lang("es-MX"), &src), "values-es-rMX");
    assert_eq!(
        android_values_dir(&lang("zh-Hans"), &src),
        "values-b+zh+Hans"
    );
    assert_eq!(
        android_values_dir(&lang("zh-Hans-CN"), &src),
        "values-b+zh+Hans+CN"
    );

    // deduplicate_identifier 3-way collision
    let mut used = HashSet::new();
    assert_eq!(
        deduplicate_identifier("id".to_string(), &mut used),
        ("id".to_string(), false)
    );
    assert_eq!(
        deduplicate_identifier("id".to_string(), &mut used),
        ("id_2".to_string(), true)
    );
    assert_eq!(
        deduplicate_identifier("id".to_string(), &mut used),
        ("id_3".to_string(), true)
    );

    // icu_variant_branch_key default non-"other" in select
    let def_non_other = variant(
        VariantKey::Identifier("fallback".to_string()),
        true,
        text_pat("F"),
    );
    assert_eq!(icu_variant_branch_key(&def_non_other, "select"), "other");
}

#[test]
fn yaml_and_ruby_i18n_cover_nesting_escapes_and_plurals() {
    let mut en = empty_locale("en");
    en.messages.insert(
        "sec.sub.item".to_string(),
        msg("sec.sub.item", text_pat("a\\b\nc\rd\te"), Some("L1\n\nL2")),
    );
    // Colliding leaf + prefix
    en.messages
        .insert("col".to_string(), msg("col", text_pat("Leaf"), None));
    en.messages.insert(
        "col.child".to_string(),
        msg("col.child", text_pat("Child"), None),
    );

    // Plural with Number("1"), Number("2"), and nested patterns
    en.messages.insert(
        "num-plural".to_string(),
        msg(
            "num-plural",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(VariantKey::Number("1".to_string()), false, text_pat("One")),
                    variant(VariantKey::Number("2".to_string()), false, text_pat("Two")),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        pat(vec![
                            fn_call("NOARG", vec![], vec![]),
                            plural_select(
                                "inner",
                                vec![variant(
                                    VariantKey::Identifier("other".to_string()),
                                    true,
                                    text_pat("In"),
                                )],
                            ),
                            multi_select(
                                vec![InlineExpr::Variable("m".to_string())],
                                vec![MatchVariant {
                                    keys: vec![VariantKey::Identifier("other".to_string())],
                                    is_default: true,
                                    pattern: text_pat("M"),
                                }],
                            ),
                            PatternElement::MessageRef {
                                id: "ghost".to_string(),
                                attribute: None,
                            },
                            PatternElement::Markup {
                                name: "b".to_string(),
                                kind: MarkupKind::Open,
                                options: IndexMap::new(),
                            },
                        ]),
                    ),
                ],
            )]),
            None,
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);
    let yml = compile_target(&catalog, &target("yml", TargetFormat::Yaml)).unwrap();
    assert!(yml.files[0].content.contains("sec:\n  sub:\n"));

    let rb = compile_target(&catalog, &target_no_comments("rb", TargetFormat::RubyI18n)).unwrap();
    assert!(!rb.files[0].content.contains("# L1"));

    // Empty catalog for generic YAML
    let empty_cat = make_catalog(vec![("en", empty_locale("en"))]);
    let empty_y = compile_target(&empty_cat, &target("yml-e", TargetFormat::Yaml)).unwrap();
    assert_eq!(empty_y.files.len(), 1);
}

#[test]
fn wix_covers_duplicate_ids_digit_keys_and_fallbacks() {
    let mut en = empty_locale("en");
    en.messages.insert(
        "foo-bar".to_string(),
        msg("foo-bar", text_pat("A"), Some("A--B")),
    );
    en.messages
        .insert("foo_bar".to_string(), msg("foo_bar", text_pat("B"), None));
    en.messages
        .insert("9num".to_string(), msg("9num", text_pat("Nine"), None));
    en.messages.insert(
        String::new(),
        msg(
            "",
            pat(vec![PatternElement::MessageRef {
                id: "ghost".to_string(),
                attribute: None,
            }]),
            None,
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);
    let res = compile_target(&catalog, &target("wix", TargetFormat::WixWxl)).unwrap();
    let xml = &res.files[0].content;
    assert!(xml.contains("foo_bar_2"));
    assert!(xml.contains("_9num"));
    assert!(xml.contains("_unnamed"));
}

// ============================================================================
// Android, Gettext, MF2 source, PHP, Compose, Apple, XAML, DTD, Java, ResX, Tabular, ResJSON
// ============================================================================

#[test]
fn android_and_compose_cover_escapes_plurals_and_collisions() {
    let mut en = empty_locale("en");
    // Escapes: &, <, >, \, \n, \t, leading @ and leading ?
    en.messages.insert(
        "esc-at".to_string(),
        msg(
            "esc-at",
            pat(vec![
                PatternElement::Text("@a & <b> \\ \n\t".to_string()),
                PatternElement::MessageRef {
                    id: "ghost".to_string(),
                    attribute: None,
                },
            ]),
            Some("Cmt -- test"),
        ),
    );
    en.messages
        .insert("esc-q".to_string(), msg("esc-q", text_pat("?query"), None));
    // Compose duplicate sanitized names, empty key, digit-leading key
    en.messages
        .insert("dup-key".to_string(), msg("dup-key", text_pat("1"), None));
    en.messages
        .insert("dup_key".to_string(), msg("dup_key", text_pat("2"), None));
    en.messages
        .insert("9lead".to_string(), msg("9lead", text_pat("9"), None));
    en.messages
        .insert(String::new(), msg("", text_pat("empty"), None));

    let catalog = make_catalog(vec![("en", en)]);

    let mut android_legacy = target("and-leg", TargetFormat::AndroidXml);
    android_legacy.plural_style = AndroidPluralStyle::PluralsXml;
    let res = compile_target(&catalog, &android_legacy).unwrap();
    let xml = &res.files[0].content;
    assert!(xml.contains("&amp;"));
    assert!(xml.contains("\\@a"));
    assert!(xml.contains("\\?query"));

    let compose_res =
        compile_target(&catalog, &target("cmp", TargetFormat::ComposeResources)).unwrap();
    let cxml = &compose_res.files[0].content;
    assert!(cxml.contains("dup_key_2"));
    assert!(cxml.contains("_9lead"));
    assert!(cxml.contains("_unnamed"));
}

#[test]
fn gettext_covers_pot_po_edge_cases_and_fallbacks() {
    let mut en = empty_locale("en");
    let mut es = empty_locale("es");

    // Source has flat message, target has plural -> extract_source_plural non-select path
    en.messages.insert(
        "src-flat".to_string(),
        msg(
            "src-flat",
            pat(vec![
                PatternElement::Text("Flat".to_string()),
                PatternElement::MessageRef {
                    id: "ghost".to_string(),
                    attribute: None,
                },
            ]),
            Some("Note"),
        ),
    );
    es.messages.insert(
        "src-flat".to_string(),
        msg(
            "src-flat",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(
                        VariantKey::Identifier("one".to_string()),
                        false,
                        text_pat("Uno"),
                    ),
                    variant(
                        VariantKey::Identifier("few".to_string()),
                        false,
                        text_pat("Pocos"),
                    ),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        text_pat("Otros"),
                    ),
                ],
            )]),
            None,
        ),
    );
    // Target-only singular and target-only plural (source_entry = None)
    es.messages.insert(
        "es-only".to_string(),
        msg("es-only", text_pat("Solo"), None),
    );
    es.messages.insert(
        "es-only-plural".to_string(),
        msg(
            "es-only-plural",
            pat(vec![plural_select(
                "n",
                vec![variant(
                    VariantKey::Identifier("few".to_string()),
                    false,
                    text_pat("Pocos"),
                )],
            )]),
            None,
        ),
    );

    let catalog = make_catalog(vec![("en", en), ("es", es)]);
    let po_res =
        compile_target(&catalog, &target_no_comments("po", TargetFormat::GettextPo)).unwrap();
    assert!(po_res.files[1].content.contains("es-only-plural_plural"));

    let pot_res = compile_target(
        &catalog,
        &target_no_comments("pot", TargetFormat::GettextPot),
    )
    .unwrap();
    assert_eq!(pot_res.files.len(), 1);

    // Empty catalog (no source locale) for emit_gettext_pot
    let empty_cat = ProjectCatalog {
        source_format: SourceFormat::Fluent,
        source_locale: lang("en"),
        locales: IndexMap::new(),
        diagnostics: Vec::new(),
    };
    let empty_pot = compile_target(&empty_cat, &target("pot-e", TargetFormat::GettextPot)).unwrap();
    assert_eq!(empty_pot.files.len(), 1);
}

#[test]
fn mf2_source_covers_comments_leading_dot_empty_and_emit_catalog() {
    use polyglot_lib::emitters::mf2_source::{
        emit_source_catalog, sanitize_mf2_key, serialize_locale_mf2,
    };

    let mut en = empty_locale("en");
    en.resource_comments
        .push("Header line 1\n\nHeader line 2".to_string());
    en.messages.insert(
        "dot-msg".to_string(),
        msg("dot-msg", text_pat(".leading-dot"), Some("C1\n\nC2")),
    );
    en.messages.insert(
        "empty-msg".to_string(),
        msg("empty-msg", text_pat(""), None),
    );
    en.messages
        .insert("9num".to_string(), msg("9num", text_pat("Nine"), None));
    en.messages
        .insert("!sym".to_string(), msg("!sym", text_pat("Sym"), None));
    en.messages
        .insert(String::new(), msg("", text_pat("EmptyKey"), None));

    let mut diags = Vec::new();
    let mf2 = serialize_locale_mf2(&en, true, &mut diags);
    assert!(mf2.contains("###\n### Header line 2"));
    assert!(mf2.contains("#\n# C2"));
    assert!(mf2.contains("{{.leading-dot}}"));
    assert!(mf2.contains("empty-msg = {{}}"));
    assert_eq!(sanitize_mf2_key("9a"), "k_9a");
    assert_eq!(sanitize_mf2_key("!a"), "k__a");
    assert_eq!(sanitize_mf2_key(""), "key");

    let catalog = make_catalog(vec![("en", en)]);
    let (by_loc_mf2, _) = emit_source_catalog(&catalog, SourceFormat::IcuV2, "main", true);
    assert!(by_loc_mf2.contains_key(&lang("en")));
    let (by_loc_ftl, _) = emit_source_catalog(&catalog, SourceFormat::Fluent, "main", false);
    assert!(by_loc_ftl.contains_key(&lang("en")));
}

#[test]
fn php_covers_nesting_escapes_plurals_and_no_comments() {
    let mut en = empty_locale("en");
    en.messages.insert(
        "sec.sub.k".to_string(),
        msg("sec.sub.k", text_pat("a\\b'c"), Some("L1\n\nL2")),
    );
    en.messages
        .insert("col".to_string(), msg("col", text_pat("Leaf"), None));
    en.messages.insert(
        "col.child".to_string(),
        msg("col.child", text_pat("Child"), None),
    );
    en.messages.insert(
        "pl".to_string(),
        msg(
            "pl",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(VariantKey::Number("1".to_string()), false, text_pat("One")),
                    variant(
                        VariantKey::Identifier("few".to_string()),
                        false,
                        text_pat("Few"),
                    ),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        pat(vec![
                            fn_call("NOARG", vec![], vec![]),
                            plural_select(
                                "inner",
                                vec![variant(
                                    VariantKey::Identifier("other".to_string()),
                                    true,
                                    text_pat("In"),
                                )],
                            ),
                            multi_select(
                                vec![InlineExpr::Variable("m".to_string())],
                                vec![MatchVariant {
                                    keys: vec![VariantKey::Identifier("other".to_string())],
                                    is_default: true,
                                    pattern: text_pat("M"),
                                }],
                            ),
                            PatternElement::MessageRef {
                                id: "ghost".to_string(),
                                attribute: None,
                            },
                            PatternElement::Markup {
                                name: "b".to_string(),
                                kind: MarkupKind::Open,
                                options: IndexMap::new(),
                            },
                        ]),
                    ),
                ],
            )]),
            None,
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);
    let res = compile_target(&catalog, &target("php", TargetFormat::PhpArray)).unwrap();
    assert!(res.files[0].content.contains("'sec' => ["));
    assert!(res.files[0].content.contains("//\n"));

    let nc = compile_target(
        &catalog,
        &target_no_comments("php-nc", TargetFormat::PhpArray),
    )
    .unwrap();
    assert!(!nc.files[0].content.contains("// L1"));
}

#[test]
fn apple_xaml_dtd_java_resx_tabular_and_resjson_cover_edges() {
    let mut en = empty_locale("en");
    // Multi-var + NUMBER w/ options + unresolved ref (covers apple positional %1$@, NUMBER opts, _ fallback)
    en.messages.insert(
        "multi-var".to_string(),
        msg(
            "multi-var",
            pat(vec![
                PatternElement::Text(" ".to_string()),
                PatternElement::Variable("a".to_string()),
                PatternElement::Text(" & <tag> ".to_string()),
                fn_call(
                    "NUMBER",
                    vec![InlineExpr::Variable("n".to_string())],
                    vec![("style", InlineExpr::StringLiteral("decimal".to_string()))],
                ),
                PatternElement::MessageRef {
                    id: "ghost".to_string(),
                    attribute: None,
                },
            ]),
            Some("Cmt 1\n\nCmt 2"),
        ),
    );
    // Java properties special key/value chars, ResX attribute chars, XAML leading `{` & whitespace
    en.messages.insert(
        "k\\=: \t\n\r\u{000C}&<>\"'".to_string(),
        msg(
            "k\\=: \t\n\r\u{000C}&<>\"'",
            text_pat(" \tval\\a\tb\nc\rd\u{000C}"),
            Some("Prop note"),
        ),
    );
    // DTD duplicate names, digit-leading, empty key
    en.messages
        .insert("dup/a".to_string(), msg("dup/a", text_pat("A"), None));
    en.messages
        .insert("dup?a".to_string(), msg("dup?a", text_pat("B"), None));
    en.messages
        .insert("9dtd".to_string(), msg("9dtd", text_pat("9"), None));
    en.messages
        .insert(String::new(), msg("", text_pat("E"), None));
    // Select for tabular no-comments
    en.messages.insert(
        "sel".to_string(),
        msg(
            "sel",
            pat(vec![plural_select(
                "n",
                vec![variant(
                    VariantKey::Identifier("other".to_string()),
                    true,
                    text_pat("Other"),
                )],
            )]),
            Some("Sel cmt"),
        ),
    );

    let catalog = make_catalog(vec![("en", en)]);

    // Apple formats
    let xc = compile_target(&catalog, &target("xc", TargetFormat::AppleXcstrings)).unwrap();
    assert!(xc.files[0].content.contains("%1$@"));
    let st = compile_target(&catalog, &target("st", TargetFormat::AppleStrings)).unwrap();
    assert!(!st.files.is_empty());
    let pl = compile_target(&catalog, &target("pl", TargetFormat::ApplePlist)).unwrap();
    assert!(!pl.files.is_empty());

    // XAML
    let xaml = compile_target(&catalog, &target("xaml", TargetFormat::WpfXaml)).unwrap();
    assert!(xaml.files[0].content.contains("xml:space=\"preserve\""));

    // Mozilla DTD
    let dtd = compile_target(&catalog, &target("dtd", TargetFormat::MozillaDtd)).unwrap();
    assert!(dtd.files[0].content.contains("dup_a_2"));
    assert!(dtd.files[0].content.contains("_9dtd"));
    assert!(dtd.files[0].content.contains("_unnamed"));

    // Java Properties
    let props = compile_target(&catalog, &target("jp", TargetFormat::JavaProperties)).unwrap();
    assert!(props.files[0].content.contains("\\f"));
    assert!(props.files[0].content.contains("\\t"));

    // ResX & ResW
    let resx = compile_target(&catalog, &target("resx", TargetFormat::DotnetResx)).unwrap();
    assert!(resx.files[0].content.contains("&lt;tag&gt;"));
    assert!(resx.files[0].content.contains("&apos;"));

    // Tabular (CSV with include_comments = false)
    let csv = compile_target(&catalog, &target_no_comments("csv", TargetFormat::Csv)).unwrap();
    assert!(!csv.files[0].content.contains("Sel cmt"));

    // ResJSON
    let resjson = compile_target(&catalog, &target("rj", TargetFormat::WindowsResjson)).unwrap();
    assert!(!resjson.files[0].content.is_empty());
}

#[test]
fn icu_direct_formatters_cover_unresolved_refs() {
    use polyglot_lib::emitters::common::FlattenedEntry;
    use polyglot_lib::emitters::icu::{format_icu_v1_pattern, format_icu_v2_pattern};

    let p = pat(vec![
        PatternElement::MessageRef {
            id: "mref".to_string(),
            attribute: None,
        },
        PatternElement::TermRef {
            id: "tref".to_string(),
            attribute: None,
            named_args: IndexMap::new(),
        },
    ]);
    let entry = FlattenedEntry {
        key: "k".to_string(),
        comment: None,
        pattern: p.clone(),
        span: span(None),
        is_attribute: false,
    };
    let mut diags = Vec::new();
    let v1 = format_icu_v1_pattern(
        &p,
        &entry,
        "en",
        &target("i1", TargetFormat::IcuV1),
        &mut diags,
    );
    assert_eq!(v1, "{mref}{tref}");
    let v2 = format_icu_v2_pattern(
        &p,
        &entry,
        "en",
        &target("i2", TargetFormat::IcuV2),
        &mut diags,
    );
    assert_eq!(v2, "{$mref}{$tref}");
}

#[test]
fn remaining_reachable_branches_in_common_mf2_php_flutter_web_gettext() {
    use polyglot_lib::emitters::common::{
        FlattenedEntry, render_flat_pattern, resolve_locale_entries,
    };
    use polyglot_lib::emitters::mf2_source::{sanitize_mf2_key, serialize_locale_mf2};

    // 1. common.rs: resolve_locale_entries with Fluent (no FlattenedAttribute warning),
    //    and render_flat_pattern with empty Select/MultiSelect variants & Markup
    let mut en = empty_locale("en");
    let mut m_attr = msg("m", text_pat("val"), None);
    m_attr.attributes.insert("a".to_string(), text_pat("attr"));
    en.messages.insert("m".to_string(), m_attr);
    let mut diags = Vec::new();
    let fl_entries =
        resolve_locale_entries(&en, &target("f", TargetFormat::Fluent), ".", &mut diags);
    assert_eq!(fl_entries.len(), 2);
    assert!(diags.is_empty());

    let flat_entry = FlattenedEntry {
        key: "k".to_string(),
        comment: None,
        pattern: text_pat(""),
        span: span(None),
        is_attribute: false,
    };
    let empty_sel_pat = pat(vec![
        plural_select("x", vec![]),
        multi_select(vec![InlineExpr::Variable("y".to_string())], vec![]),
        PatternElement::Markup {
            name: "b".to_string(),
            kind: MarkupKind::Open,
            options: IndexMap::new(),
        },
    ]);
    let rendered = render_flat_pattern(
        &empty_sel_pat,
        &target("rc", TargetFormat::WindowsRc),
        "en",
        &flat_entry,
        &mut diags,
        &|_, _| String::new(),
    );
    assert!(rendered.is_empty());

    // 2. mf2_source.rs: multiline select message, include_comments = false, mid-key invalid char
    let mut mf2_en = empty_locale("en");
    mf2_en.messages.insert(
        "a!b".to_string(),
        msg(
            "a!b",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(
                        VariantKey::Identifier("one".to_string()),
                        false,
                        text_pat("1"),
                    ),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        text_pat("N"),
                    ),
                ],
            )]),
            Some("Ignored comment"),
        ),
    );
    let mf2_out = serialize_locale_mf2(&mf2_en, false, &mut diags);
    assert!(mf2_out.contains("a_b =\n"));
    assert!(!mf2_out.contains("Ignored comment"));
    assert_eq!(sanitize_mf2_key("a!b"), "a_b");

    // 3. php.rs: Identifier("zero") in plural
    let mut php_en = empty_locale("en");
    php_en.messages.insert(
        "z".to_string(),
        msg(
            "z",
            pat(vec![plural_select(
                "n",
                vec![
                    variant(
                        VariantKey::Identifier("zero".to_string()),
                        false,
                        text_pat("Zero"),
                    ),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        text_pat("Other"),
                    ),
                ],
            )]),
            None,
        ),
    );
    let php_res = compile_target(
        &make_catalog(vec![("en", php_en)]),
        &target("p", TargetFormat::PhpArray),
    )
    .unwrap();
    assert!(php_res.files[0].content.contains("{0} Zero"));

    // 4. flutter.rs: upgrade Int -> Num and Num -> Int on same variable
    let mut arb_en = empty_locale("en");
    arb_en.messages.insert(
        "upg".to_string(),
        msg(
            "upg",
            pat(vec![plural_select(
                "c",
                vec![
                    variant(
                        VariantKey::Identifier("one".to_string()),
                        false,
                        pat(vec![fn_call(
                            "NUMBER",
                            vec![InlineExpr::Variable("c".to_string())],
                            vec![],
                        )]),
                    ),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        pat(vec![PatternElement::Variable("c".to_string())]),
                    ),
                ],
            )]),
            None,
        ),
    );
    let arb_res = compile_target(
        &make_catalog(vec![("en", arb_en)]),
        &target("arb2", TargetFormat::FlutterArb),
    )
    .unwrap();
    assert!(arb_res.files[0].content.contains("\"num\""));

    // 5. web_formats.rs: Angular nested keys + collision, Chrome key sanitization, no comments
    let mut web_en = empty_locale("en");
    web_en.messages.insert(
        "sec.sub.leaf".to_string(),
        msg("sec.sub.leaf", text_pat("Nested"), Some("Note")),
    );
    web_en
        .messages
        .insert("col".to_string(), msg("col", text_pat("Leaf"), None));
    web_en.messages.insert(
        "col.child".to_string(),
        msg("col.child", text_pat("Child"), None),
    );
    let web_cat = make_catalog(vec![("en", web_en)]);
    let ngx_res = compile_target(
        &web_cat,
        &target_no_comments("ngx2", TargetFormat::AngularTranslateJson),
    )
    .unwrap();
    assert!(ngx_res.files[0].content.contains("\"leaf\": \"Nested\""));
    assert!(ngx_res.files[0].content.contains("\"col.child\""));
    let chr_res = compile_target(
        &web_cat,
        &target_no_comments("chr2", TargetFormat::ChromeJson),
    )
    .unwrap();
    assert!(chr_res.files[0].content.contains("sec_sub_leaf"));

    // 6. gettext.rs: enum select in .pot & source plural with `few` + no `one`/`other`
    let mut po_en = empty_locale("en");
    po_en.messages.insert(
        "enum-pot".to_string(),
        msg(
            "enum-pot",
            pat(vec![plural_select(
                "gender",
                vec![
                    variant(
                        VariantKey::Identifier("female".to_string()),
                        false,
                        text_pat("She"),
                    ),
                    variant(
                        VariantKey::Identifier("other".to_string()),
                        true,
                        text_pat("They"),
                    ),
                ],
            )]),
            None,
        ),
    );
    po_en.messages.insert(
        "few-only".to_string(),
        msg(
            "few-only",
            pat(vec![plural_select(
                "n",
                vec![variant(
                    VariantKey::Identifier("few".to_string()),
                    false,
                    text_pat("Few"),
                )],
            )]),
            None,
        ),
    );
    let po_cat = make_catalog(vec![("en", po_en)]);
    let pot_res = compile_target(&po_cat, &target("pot2", TargetFormat::GettextPot)).unwrap();
    assert!(pot_res.files[0].content.contains("They"));
    assert!(pot_res.files[0].content.contains("few-only"));
}
