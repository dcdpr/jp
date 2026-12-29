//! Spike for T-25sh4wz: render documentation site RFDs, tickets, and wiki pages
//! with `md-html` via WebAssembly for the Node build, replacing markdown-it.
//!
//! [`render_page`] is the entry point.
//! It renders a document with `md-html` using `VitePress` markup and applies
//! the site rules: converting the metadata block to a compact header
//! ([`header`]), linking document mentions ([`mentions`]), resolving custom
//! heading anchors, and rewriting link destinations ([`links`]).
//! The result is a list of [`Part`]s containing static HTML and framework
//! component tags that the site joins into a page.
//!
//! [`render`] and [`highlight_css`] expose the same functionality over JSON and
//! strings as WebAssembly exports.
//! `just spike-md-html-build` compiles this crate for `wasm32-unknown-unknown`
//! and runs `wasm-bindgen --target nodejs`.

mod header;
mod links;
mod mentions;
mod page;
mod source;

use jp_md::theme;
use wasm_bindgen::prelude::{JsError, wasm_bindgen};

pub use crate::page::{Kind, Link, Page, Part, Request, render as render_page};

/// Light-mode syntax theme used by [`highlight_css`].
const LIGHT_THEME: &str = "github-light";

/// Dark-mode syntax theme used by [`highlight_css`].
const DARK_THEME: &str = "github-dark";

/// Render Markdown `source` according to the JSON-encoded [`Request`] and
/// return the resulting [`Page`] as JSON.
///
/// # Errors
///
/// Returns an error if `request` is not valid [`Request`] JSON or if the
/// [`Page`] fails to serialize.
#[wasm_bindgen]
pub fn render(source: &str, request: &str) -> Result<String, JsError> {
    let request: Request =
        serde_json::from_str(request).map_err(|error| JsError::new(&error.to_string()))?;

    serde_json::to_string(&render_page(source, &request))
        .map_err(|error| JsError::new(&error.to_string()))
}

/// CSS class `VitePress` sets on `<html>` in dark mode.
const DARK_CLASS: &str = "dark";

/// Return the syntax-highlighting stylesheet for code blocks rendered by
/// [`render`].
///
/// Applies the dark theme when `<html>` has the `dark` class and the light
/// theme otherwise.
#[wasm_bindgen]
#[must_use]
pub fn highlight_css() -> String {
    md_html::highlight_css_by_class(
        &theme::resolve(Some(LIGHT_THEME)),
        &theme::resolve(Some(DARK_THEME)),
        false,
        DARK_CLASS,
    )
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
