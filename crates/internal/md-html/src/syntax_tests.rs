use pretty_assertions::assert_eq;
use two_face::theme::{EmbeddedThemeName, extra};

use super::*;

/// Each token of `line` in `language`, as its text and its innermost scope's
/// classes.
fn tokens(language: &str, line: &str) -> Vec<(String, String)> {
    Code::new(language)
        .unwrap()
        .line(line)
        .into_iter()
        .map(|token| {
            let text = line[token.range].to_owned();
            (text, token.scopes.last().cloned().unwrap_or_default())
        })
        .collect()
}

#[test]
fn a_language_without_a_grammar_has_no_highlighter() {
    assert!(Code::new("no-such-language").is_none());
}

#[test]
fn a_fence_names_its_language_by_extension_or_name() {
    assert!(Code::new("rs").is_some());
    assert!(Code::new("rust").is_some());
    assert!(Code::new("toml").is_some());
}

#[test]
fn each_token_carries_the_scopes_it_is_in() {
    let mut code = Code::new("rust").unwrap();

    let tokens = code.line("let x;");

    assert_eq!(tokens[0].range, 0..3);
    assert_eq!(tokens[0].scopes.first().unwrap(), "hl-source hl-rust");
    assert_eq!(
        tokens[0].scopes.last().unwrap(),
        "hl-storage hl-type hl-rust"
    );
}

#[test]
fn the_tokens_of_a_line_cover_it_in_order() {
    let line = "let answer = \"forty-two\";";

    let text: String = tokens("rust", line)
        .into_iter()
        .map(|(text, _)| text)
        .collect();

    assert_eq!(text, line);
}

/// A block comment opened on one line puts the next line in the comment too.
#[test]
fn a_line_continues_what_the_line_before_left_open() {
    let mut code = Code::new("rust").unwrap();
    drop(code.line("/* first"));

    let continued = code.line("second */");

    assert!(
        continued[0]
            .scopes
            .iter()
            .any(|scope| scope.starts_with("hl-comment hl-block")),
        "{continued:?}"
    );
}

/// Each theme's rules apply on its own page only, and say what the theme says.
#[test]
fn the_stylesheet_holds_each_themes_rules_on_its_page() {
    let themes = extra();
    let css = css(
        &themes[EmbeddedThemeName::InspiredGithub],
        &themes[EmbeddedThemeName::Nord],
        false,
    );

    let (light, dark) = css
        .split_once("@media (prefers-color-scheme: dark) {\n")
        .unwrap();
    assert!(
        light.starts_with("@media not (prefers-color-scheme: dark) {\ncode.hl { color: #"),
        "{light}"
    );
    assert!(dark.starts_with("code.hl { color: #"), "{dark}");
    assert!(light.contains(".hl-keyword"), "{light}");
    assert!(dark.contains(".hl-keyword"), "{dark}");
    // The theme's text and page colors are left to `code.hl` and the page.
    assert_eq!(css.matches(".hl-code {\n}").count(), 2, "{css}");
    assert!(
        !css.contains("pre:has("),
        "the page keeps its background: {css}"
    );
}

/// One dark theme on both pages: on the light page, its light text sits on its
/// own dark background, not on the page's light one.
#[test]
fn a_backed_stylesheet_puts_code_on_the_themes_background() {
    let themes = extra();
    let dark = &themes[EmbeddedThemeName::Nord];
    let background = dark.settings.background.unwrap();
    let rule = format!(
        "pre:has(> code.hl) {{ background: #{:02x}{:02x}{:02x}; }}\n",
        background.r, background.g, background.b
    );

    let css = css(dark, dark, true);

    assert_eq!(css.matches(&rule).count(), 2, "on both pages: {css}");
}
