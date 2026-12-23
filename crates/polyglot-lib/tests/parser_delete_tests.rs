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
