use syntect::{highlighting::Highlighter, parsing::Scope};

use super::*;

/// The color `theme` gives text in the scope `scope`, as `#rrggbb`.
fn color_of(theme: &Theme, scope: &str) -> String {
    let style = Highlighter::new(theme).style_for_stack(&[Scope::from_str(scope).unwrap()]);
    let Color { r, g, b, .. } = style.foreground;

    format!("#{r:02x}{g:02x}{b:02x}")
}

#[test]
fn each_rule_parses() {
    for found in RULES {
        assert!(
            ScopeSelectors::from_str(found.scopes).is_ok(),
            "{}",
            found.scopes
        );
    }
}

#[test]
fn both_themes_color_a_keyword_as_github_does() {
    let light = theme("github-light").unwrap();
    let dark = theme("GitHub-Dark").unwrap();

    assert_eq!(color_of(&light, "keyword.control.rust"), "#d73a49");
    assert_eq!(color_of(&dark, "keyword.control.rust"), "#f97583");
    assert_eq!(color_of(&light, "string.quoted.double"), "#032f62");
    assert_eq!(color_of(&light, "source.rust"), "#24292e", "plain text");
}

/// A rule can set a background or a font style alone.
#[test]
fn diffs_are_backed_and_links_underlined() {
    let light = theme("github-light").unwrap();
    let highlighter = Highlighter::new(&light);
    let style = |scope: &str| highlighter.style_for_stack(&[Scope::from_str(scope).unwrap()]);

    let deleted = style("markup.deleted.diff").background;
    assert_eq!((deleted.r, deleted.g, deleted.b), (0xff, 0xee, 0xf0));
    assert!(
        style("markup.underline")
            .font_style
            .contains(FontStyle::UNDERLINE)
    );
}

#[test]
fn other_names_are_not_these_themes() {
    assert!(theme("GitHub").is_none());
}
