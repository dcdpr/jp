//! Syntax highlighting for fenced code blocks.
//!
//! Each token sits in a span per scope of the grammar's scope stack, its
//! classes naming the scope's atoms (`hl-keyword hl-control hl-rust`), as
//! syntect's classed HTML does.
//! The HTML is the same whatever theme colors it, and [`css`] turns a pair of
//! themes, one for a light page and one for a dark one, into the stylesheet
//! that colors it: each rule of a theme becomes a CSS rule on those classes.

use std::{ops::Range, sync::LazyLock};

use syntect::{
    easy::ScopeRangeIterator,
    highlighting::Theme,
    html::{ClassStyle, css_for_theme_with_class_style},
    parsing::{ParseState, Scope, ScopeStack, SyntaxSet},
};

/// The prefix of every class naming a scope atom.
const PREFIX: &str = "hl-";

/// The grammars, which match line endings, so each line is parsed with one.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// A run of a code line's text in one scope stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    /// The run's bytes within the line.
    pub range: Range<usize>,

    /// The classes of each scope the run is in, outermost first.
    pub scopes: Vec<String>,
}

/// The highlighter of one code block, which carries what a line leaves open (a
/// string, a block comment) to the next.
pub(crate) struct Code {
    parse: ParseState,
    scopes: ScopeStack,
}

impl Code {
    /// A highlighter for a block of `language`, a fence's info word such as
    /// `rs`, `rust`, or `toml`; `None` for a language it has no grammar for.
    pub(crate) fn new(language: &str) -> Option<Self> {
        let syntax = SYNTAXES.find_syntax_by_token(language)?;

        Some(Self {
            parse: ParseState::new(syntax),
            scopes: ScopeStack::new(),
        })
    }

    /// The runs of `line`, the block's next line without its line ending, which
    /// together cover all of it.
    ///
    /// Empty when the grammar fails on the line, which is then left plain.
    pub(crate) fn line(&mut self, line: &str) -> Vec<Token> {
        let text = format!("{line}\n");
        let Ok(ops) = self.parse.parse_line(&text, &SYNTAXES) else {
            return vec![];
        };

        let mut tokens: Vec<Token> = vec![];
        for (range, op) in ScopeRangeIterator::new(&ops, &text) {
            // An operation the stack refuses leaves the scopes as they were,
            // which puts the rest of the line in the scopes of what came
            // before it.
            drop(self.scopes.apply(op));
            let range = range.start.min(line.len())..range.end.min(line.len());
            if range.is_empty() {
                continue;
            }
            let scopes: Vec<String> = self
                .scopes
                .as_slice()
                .iter()
                .map(|scope| classes(*scope))
                .collect();

            match tokens.last_mut() {
                Some(last) if last.scopes == scopes => last.range.end = range.end,
                _ => tokens.push(Token { range, scopes }),
            }
        }

        tokens
    }
}

/// The classes naming the atoms of `scope`: `hl-keyword hl-control hl-rust` of
/// `keyword.control.rust`.
fn classes(scope: Scope) -> String {
    scope
        .build_string()
        .split('.')
        .map(|atom| format!("{PREFIX}{atom}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The stylesheet that colors highlighted code as `light` colors it on a light
/// page, and as `dark` does on a dark one.
///
/// Each theme's rules apply only on its own page, so a rule of one theme more
/// specific than any of the other's never colors the other's page.
/// The code of a highlighted block (`code.hl`) that no rule colors is in the
/// theme's text color.
/// A highlighted block keeps the page's own background, unless `backed`, when
/// it takes the theme's: one theme colors both pages, and its text is made for
/// its own background, not for the page's.
#[must_use]
pub fn css(light: &Theme, dark: &Theme, backed: bool) -> String {
    format!(
        "@media not (prefers-color-scheme: dark) {{\n{}}}\n\n@media (prefers-color-scheme: dark) \
         {{\n{}}}\n",
        rules(light, backed),
        rules(dark, backed)
    )
}

/// The rules that color highlighted code as `theme` does, on the theme's own
/// background when `backed`.
fn rules(theme: &Theme, backed: bool) -> String {
    let text = theme.settings.foreground.map_or_else(String::new, |color| {
        format!(
            "code.hl {{ color: #{:02x}{:02x}{:02x}; }}\n",
            color.r, color.g, color.b
        )
    });
    let background =
        theme
            .settings
            .background
            .filter(|_| backed)
            .map_or_else(String::new, |color| {
                format!(
                    "pre:has(> code.hl) {{ background: #{:02x}{:02x}{:02x}; }}\n",
                    color.r, color.g, color.b
                )
            });
    // The theme's own text and page colors would land on a class no element
    // carries; the page sets them.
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
