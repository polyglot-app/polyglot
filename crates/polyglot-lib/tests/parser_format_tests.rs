//! Integration tests: parser_format_tests.

use polyglot_lib::{format_fluent_source, format_mf2_source};

#[test]
fn formats_mf2_normalizing_whitespace_comments_and_multiline_idempotently() {
    let input = "###Resource Header   \r\n\r\n\r\n##Section One  \r\n\r\n#   Attached note  \r\ngreeting=   Hello world   \r\nfarewell   =Goodbye  \r\n\r\n\r\nplural=\r\n  .input {$n :number}\r\n  .match $n\r\n  one {{1 item}}\r\n  * {{{$n :number} items}}\r\n\r\nempty =\r\n";
    let expected = "\
### Resource Header

## Section One

# Attached note
greeting = Hello world
farewell = Goodbye

plural =
    .input {$n :number}
    .match $n
    one {{1 item}}
    * {{{$n :number} items}}

empty = {{}}
";
    let formatted = format_mf2_source(input);
    assert_eq!(formatted.as_deref(), Ok(expected));
    if let Ok(ref text) = formatted {
        assert_eq!(format_mf2_source(text).as_deref(), Ok(expected));
    }
}

#[test]
fn formats_fluent_preserving_comments_and_normalizing_whitespace() {
    let input = "###  App strings  \r\n\r\n##  Buttons\r\n\r\nsave=   Save   \r\n    .tooltip=Save changes  \r\n\r\n\r\ncancel   =Cancel\r\n";
    let formatted = format_fluent_source(input);
    assert!(formatted.is_ok());
    if let Ok(ref text) = formatted {
        assert!(text.contains("###  App strings\n") || text.contains("### App strings\n"));
        assert!(text.contains("##  Buttons\n") || text.contains("## Buttons\n"));
        assert!(text.contains("save = Save\n    .tooltip = Save changes\n"));
        assert!(text.contains("cancel = Cancel\n"));
        assert_eq!(format_fluent_source(text).as_deref(), Ok(text.as_str()));
    }
}

#[test]
fn skips_broken_mf2_and_fluent_files_with_errors() {
    assert!(format_mf2_source("this is not a valid entry").is_err());
    assert!(format_fluent_source("broken = { $unclosed").is_err());
}
