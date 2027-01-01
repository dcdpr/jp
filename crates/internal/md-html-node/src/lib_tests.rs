use pretty_assertions::assert_eq;

use super::*;

#[test]
fn renders_page_from_json_request() {
    let request = r#"{"page":"rfd/042-a.md","kind":"rfd","site":"docs","clean_urls":true}"#;

    let Ok(json) = render("Text.\n", request) else {
        panic!("valid request JSON");
    };

    assert_eq!(
        json,
        concat!(
            r#"{"title":"","parts":[{"html":"<p><span data-s=\"0\" data-e=\"5\">Text.</span></p>\n"}],"#,
            r#""links":[]}"#,
        )
    );
}

#[test]
fn highlight_css_includes_light_theme_foreground() {
    let css = highlight_css();

    assert_eq!(css.lines().take(2).collect::<Vec<_>>(), [
        "html:not(.dark) {",
        "code.hl { color: #24292e; }",
    ]);
}

#[test]
fn highlight_css_includes_dark_theme_foreground() {
    let css = highlight_css();

    assert_eq!(
        css.matches("html.dark {\ncode.hl { color: #e1e4e8; }\n")
            .count(),
        1
    );
}
