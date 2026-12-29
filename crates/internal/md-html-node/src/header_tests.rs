use pretty_assertions::assert_eq;

use super::*;

#[test]
fn encodes_labels_like_encode_uri_component() {
    let labels = [
        "domain=llm".to_owned(),
        "a b\"<{{'}}".to_owned(),
        "é".to_owned(),
    ];

    assert_eq!(
        encode_labels(&labels),
        "domain%3Dllm a%20b%22%3C%7B%7B'%7D%7D %C3%A9"
    );
}

#[test]
fn strips_email_addresses_from_authors() {
    assert_eq!(
        strip_email_addresses("Jean Mertz <git@example.com>, jp <jp@example.com>"),
        "Jean Mertz, jp"
    );
    assert_eq!(strip_email_addresses("jp"), "jp");
    assert_eq!(strip_email_addresses("a < b"), "a < b");
}

#[test]
fn normalizes_multi_word_status_to_css_class() {
    assert_eq!(class_key("In  Progress"), "in-progress");
}

#[test]
fn returns_none_without_metadata_block() {
    let source = Source::new("# T\n\n## Summary\n\n- **Status**: x\n");

    assert_eq!(header(&source, Kind::Rfd, &Options::default()), None);
}

// Value starts after `- **Summary**: ` (byte 20) and ends after `two.` (byte
// 30).
#[test]
fn value_range_spans_wrapped_lines() {
    let source = Source::new("# T\n\n- **Summary**: One\n  two.\n\nText.\n");
    let fields = metadata::Header::of(&source.lines).fields();

    assert_eq!(value_range(&source, &fields[0]), 20..30);
}

#[test]
fn places_fields_by_key_and_page_kind() {
    assert_eq!(place("label", Kind::Wiki), Place::Labels);
    assert_eq!(place("status", Kind::Rfd), Place::StatusLine);
    assert_eq!(place("status", Kind::Wiki), Place::StatusLine);
    assert_eq!(place("date", Kind::Ticket), Place::StatusLine);
    assert_eq!(place("date", Kind::Wiki), Place::Footer);
    assert_eq!(place("summary", Kind::Wiki), Place::Footer);
    assert_eq!(place("summary", Kind::Rfd), Place::Omitted);
    assert_eq!(place("parent", Kind::Ticket), Place::Omitted);
    assert_eq!(place("parent", Kind::Rfd), Place::Standalone);
    assert_eq!(place("category", Kind::Wiki), Place::Standalone);
    assert_eq!(place("extends", Kind::Rfd), Place::Standalone);
}
