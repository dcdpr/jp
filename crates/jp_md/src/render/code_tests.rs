use super::*;

#[test]
fn a_code_span_is_padded_when_a_delimiter_would_touch_a_backtick() {
    assert!(code_span_needs_padding(""));
    assert!(code_span_needs_padding("`a"));
    assert!(code_span_needs_padding("a`"));
}

#[test]
fn a_code_span_with_a_space_at_either_end_is_padded() {
    assert!(code_span_needs_padding(" a"));
    assert!(code_span_needs_padding("a "));
    assert!(code_span_needs_padding(" a "));
}

#[test]
fn a_code_span_of_whitespace_only_is_not_padded() {
    assert!(!code_span_needs_padding(" "));
    assert!(!code_span_needs_padding("  "));
    assert!(!code_span_needs_padding(" \n "));
}

#[test]
fn a_code_span_without_a_space_or_backtick_at_its_ends_is_not_padded() {
    assert!(!code_span_needs_padding("a"));
    assert!(!code_span_needs_padding("a b"));
    assert!(!code_span_needs_padding("a`b"));
}
