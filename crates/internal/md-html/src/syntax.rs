//! Syntax highlighting for fenced code blocks.
//!
//! Each token is nested in spans matching its `TextMate` scope stack, with CSS
//! classes naming each scope atom (`hl-keyword hl-control hl-rust`), following
//! syntect's classed HTML format.
//! The rendered HTML is theme-independent; [`css`] compiles a light/dark theme
//! pair into CSS rules targeting those classes.

use std::{ops::Range, sync::LazyLock};

use syntect::{
    easy::ScopeRangeIterator,
    highlighting::Theme,
    html::{ClassStyle, css_for_theme_with_class_style},
    parsing::{ParseState, Scope, ScopeStack, SyntaxSet},
};

const PREFIX: &str = "hl-";

/// Syntax definitions with newline matching enabled, so lines must include
/// `\n`.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// Fence language aliases mapped to tokens recognized by `SYNTAXES`.
const ALIASES: [(&str, &str); 6] = [
    ("shell", "sh"),
    ("jsonc", "json"),
    ("jsonl", "json"),
    ("scheme", "scm"),
    ("mjs", "js"),
    ("cjs", "js"),
];

/// A contiguous run of a code line sharing a single `TextMate` scope stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    /// Byte range within the line.
    pub range: Range<usize>,

    /// Space-separated CSS classes for each scope in the stack, outermost
    /// first.
    pub scopes: Vec<String>,
}

/// Stateful syntax highlighter for a single code block.
///
/// Tracks parser and scope state across lines for multi-line constructs such as
/// block comments and strings.
pub(crate) struct Highlighter {
    parse: ParseState,
    scopes: ScopeStack,
}

impl Highlighter {
    /// Create a highlighter for `language` (a fence info token such as `rs`,
    /// `rust`, or `toml`).
    /// Returns `None` if no syntax definition matches.
    pub(crate) fn new(language: &str) -> Option<Self> {
        let alias = ALIASES
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(language))
            .map_or(language, |(_, known)| known);
        let syntax = SYNTAXES.find_syntax_by_token(alias)?;

        Some(Self {
            parse: ParseState::new(syntax),
            scopes: ScopeStack::new(),
        })
    }

    /// Highlight the next `line` (without its trailing newline) and return the
    /// tokens covering it.
    ///
    /// Returns an empty vector if parsing fails, leaving the line
    /// unhighlighted.
    pub(crate) fn highlight_line(&mut self, line: &str) -> Vec<Token> {
        let text = format!("{line}\n");
        let Ok(ops) = self.parse.parse_line(&text, &SYNTAXES) else {
            return vec![];
        };

        let mut tokens: Vec<Token> = vec![];
        for (range, op) in ScopeRangeIterator::new(&ops, &text) {
            // If the scope stack rejects an op, keep the current scopes so the
            // rest of the line still highlights cleanly.
            drop(self.scopes.apply(op));
            let range = range.start.min(line.len())..range.end.min(line.len());
            if range.is_empty() {
                continue;
            }
            let scopes: Vec<String> = self
                .scopes
                .as_slice()
                .iter()
                .map(|scope| scope_classes(*scope))
                .collect();

            match tokens.last_mut() {
                Some(last) if last.scopes == scopes => last.range.end = range.end,
                _ => tokens.push(Token { range, scopes }),
            }
        }

        tokens
    }
}

/// Format a `TextMate` scope as prefixed CSS classes (e.g.
/// `keyword.control.rust` becomes `hl-keyword hl-control hl-rust`).
fn scope_classes(scope: Scope) -> String {
    scope
        .build_string()
        .split('.')
        .map(|atom| format!("{PREFIX}{atom}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Generate CSS rules for highlighted code blocks using `light` in light mode
/// and `dark` in dark mode.
///
/// Each theme is scoped to its `prefers-color-scheme` media query so higher-
/// specificity rules from one theme do not leak into the other.
/// Unmatched text inside `code.hl` uses the theme's foreground color.
///
/// When `use_theme_background` is `true`, each `<pre>` containing `code.hl`
/// also takes the theme's background color (needed when a single theme is used
/// for both light and dark modes).
#[must_use]
pub fn css(light: &Theme, dark: &Theme, use_theme_background: bool) -> String {
    format!(
        "@media not (prefers-color-scheme: dark) {{\n{}}}\n\n@media (prefers-color-scheme: dark) \
         {{\n{}}}\n",
        theme_rules(light, use_theme_background),
        theme_rules(dark, use_theme_background)
    )
}

/// Generate CSS rules for highlighted code blocks, applying `dark` when
/// `<html>` has `dark_class` and `light` otherwise.
///
/// Each theme's rules are nested inside `html:not(.{dark_class})` or
/// `html.{dark_class}` (requiring browser support for CSS nesting).
/// When `use_theme_background` is `true`, each `<pre>` containing `code.hl`
/// also takes the theme's background color.
#[must_use]
pub fn css_by_class(
    light: &Theme,
    dark: &Theme,
    use_theme_background: bool,
    dark_class: &str,
) -> String {
    format!(
        "html:not(.{dark_class}) {{\n{}}}\n\nhtml.{dark_class} {{\n{}}}\n",
        theme_rules(light, use_theme_background),
        theme_rules(dark, use_theme_background)
    )
}

fn theme_rules(theme: &Theme, use_theme_background: bool) -> String {
    let text = theme.settings.foreground.map_or_else(String::new, |color| {
        format!(
            "code.hl {{ color: #{:02x}{:02x}{:02x}; }}\n",
            color.r, color.g, color.b
        )
    });
    let background = theme
        .settings
        .background
        .filter(|_| use_theme_background)
        .map_or_else(String::new, |color| {
            format!(
                "pre:has(> code.hl) {{ background: #{:02x}{:02x}{:02x}; }}\n",
                color.r, color.g, color.b
            )
        });
    // Strip theme-level foreground/background so syntect does not emit rules on
    // an unused `.hl-code` class; `text` and `background` above handle them.
    let mut scoped = theme.clone();
    scoped.settings.foreground = None;
    scoped.settings.background = None;
    let scopes =
        css_for_theme_with_class_style(&scoped, ClassStyle::SpacedPrefixed { prefix: PREFIX })
            .unwrap_or_default();

    format!("{text}{background}{scopes}")
}

#[cfg(test)]
#[path = "syntax_tests.rs"]
mod tests;
