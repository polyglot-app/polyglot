//! Integration tests: parser_delete_tests.

use polyglot_lib::{SourceFormat, delete_message_from_source};

#[test]
fn deletes_single_and_multiline_mf2_messages_with_attached_comments() {
    let src = concat!(
        "### Resource header\n\n",
        "# Greeting comment\n",
        "welcome = Hello, {$name}!\n\n",
        "# Multiline plural message\n",
        "items-count =\n",
        "    .input {$count :number}\n",
        "    .match $count\n",
        "    one {{{$count} item}}\n",
        "    *   {{{$count} items}}\n\n",
        "footer = Goodbye\n",
    );

    let (after_plural, removed) =
        delete_message_from_source(src, "items-count", SourceFormat::IcuV2);
    assert_eq!(removed, 1);
    assert!(after_plural.contains("### Resource header"));
    assert!(after_plural.contains("# Greeting comment\nwelcome = Hello, {$name}!"));
    assert!(!after_plural.contains("items-count"));
    assert!(!after_plural.contains(".input"));
    assert!(!after_plural.contains(".match"));
    assert!(!after_plural.contains("# Multiline plural message"));
    assert!(after_plural.contains("footer = Goodbye"));
}

#[test]
fn deletes_multiline_fluent_select_with_column_zero_closing_brace_and_attributes() {
    let src = concat!(
        "### Header\n\n",
        "# Plural items\n",
        "inbox-count = { $count ->\n",
        "    [0] No messages\n",
        "    [one] { NUMBER($count) } message\n",
        "   *[other] { NUMBER($count) } messages\n",
        "}\n\n",
        "# Greeting with attr\n",
        "greeting = Hello\n",
        "    .tooltip = Tip text\n",
        "    .aria = Aria text\n",
    );

    let (after_select, removed) =
        delete_message_from_source(src, "inbox-count", SourceFormat::Fluent);
    assert_eq!(removed, 1);
    assert!(!after_select.contains("inbox-count"));
    assert!(!after_select.contains("[0] No messages"));
    assert!(!after_select.contains("}\n"));
    assert!(after_select.contains("greeting = Hello"));

    // Delete just one attribute from `greeting`.
    let (after_attr, attr_removed) =
        delete_message_from_source(&after_select, "greeting.tooltip", SourceFormat::Fluent);
    assert_eq!(attr_removed, 1);
    assert!(after_attr.contains("greeting = Hello"));
    assert!(!after_attr.contains(".tooltip"));
    assert!(after_attr.contains("    .aria = Aria text"));

    // Delete the entire `greeting` message including remaining attributes.
    let (after_msg, msg_removed) =
        delete_message_from_source(&after_attr, "greeting", SourceFormat::Fluent);
    assert_eq!(msg_removed, 1);
    assert!(!after_msg.contains("greeting"));
    assert!(!after_msg.contains(".aria"));
    assert!(after_msg.contains("### Header"));
}
