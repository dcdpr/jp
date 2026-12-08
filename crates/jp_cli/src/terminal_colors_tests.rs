use super::*;

#[test]
fn a_terminal_announcing_24_bit_color_draws_it() {
    assert!(supports_true_color(Some("truecolor")));
    assert!(supports_true_color(Some("24bit")));
    assert!(supports_true_color(Some("TrueColor")));
}

/// Apple Terminal sets no `COLORTERM`, and misreads a 24-bit color escape.
#[test]
fn a_terminal_not_announcing_24_bit_color_gets_the_palette() {
    assert!(!supports_true_color(None));
    assert!(!supports_true_color(Some("")));
    assert!(!supports_true_color(Some("yes")));
}
