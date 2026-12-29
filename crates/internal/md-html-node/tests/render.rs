//! Verify [`render_page`] produces identical output on native hosts and in
//! WebAssembly under Node.
//!
//! `cargo test` runs this suite natively.
//! `cargo test --target wasm32-unknown-unknown --test render` runs it in Node
//! via `wasm-bindgen-test-runner`.
#![cfg_attr(
    not(target_arch = "wasm32"),
    expect(
        clippy::tests_outside_test_module,
        reason = "integration tests need no cfg(test) module: rust-lang/rust-clippy#11024"
    )
)]

use std::collections::BTreeMap;

use md_html_node::{Kind, Part, Request, render_page};
use pretty_assertions::assert_eq;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

/// Fenced Rust block that exercises embedded `two-face` syntax definitions.
const CODE: &str = "```rust\nlet x = 1; // one\n```\n";

/// Full RFD used as a realistic document fixture.
const RFD: &str = include_str!("../../../../docs/rfd/124-source-mapped-markdown-rendering.md");

fn request() -> Request {
    Request {
        page: "rfd/124-source-mapped-markdown-rendering.md".to_owned(),
        kind: Kind::Rfd,
        site: "docs".to_owned(),
        repository: Some("https://github.com/dcdpr/jp".to_owned()),
        clean_urls: true,
        omit_ranges: false,
        documents: BTreeMap::from([(
            "136".to_owned(),
            "rfd/136-review-engine-for-workspace-files.md".to_owned(),
        )]),
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn highlights_fenced_code_block() {
    let page = render_page(CODE, &request());

    assert_eq!(page.parts, [Part::Html(
        concat!(
            r#"<div class="language-rust" dir="ltr">"#,
            r#"<button title="Copy code" data-copied="Copied" class="copy"></button>"#,
            r#"<span class="lang">rust</span>"#,
            r#"<pre tabindex="0" dir="ltr"><code class="language-rust hl">"#,
            r#"<span class="hl-source hl-rust">"#,
            r#"<span class="hl-storage hl-type hl-rust"><span data-s="8" data-e="11">let</span></span>"#,
            r#"<span data-s="11" data-e="14"> x </span>"#,
            r#"<span class="hl-keyword hl-operator hl-assignment hl-rust">"#,
            r#"<span data-s="14" data-e="15">=</span></span>"#,
            r#"<span data-s="15" data-e="16"> </span>"#,
            r#"<span class="hl-constant hl-numeric hl-integer hl-decimal hl-rust">"#,
            r#"<span data-s="16" data-e="17">1</span></span>"#,
            r#"<span class="hl-punctuation hl-terminator hl-rust">"#,
            r#"<span data-s="17" data-e="18">;</span></span>"#,
            r#"<span data-s="18" data-e="19"> </span>"#,
            r#"<span class="hl-comment hl-line hl-double-slash hl-rust">"#,
            r#"<span class="hl-punctuation hl-definition hl-comment hl-rust">"#,
            r#"<span data-s="19" data-e="21">//</span></span>"#,
            r#"<span data-s="21" data-e="25"> one</span></span></span>"#,
            "\n</code></pre></div>\n",
        )
        .to_owned()
    )]);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn renders_rfd_to_expected_parts() {
    let page = render_page(RFD, &request());

    assert_eq!(page.title, "RFD 124: Source-Mapped Markdown Rendering");
    // Expected part kinds and byte sizes matching the native build.
    let sizes: Vec<(bool, usize)> = page
        .parts
        .iter()
        .map(|part| match part {
            Part::Html(html) => (true, html.len()),
            Part::Template(template) => (false, template.len()),
        })
        .collect();
    assert_eq!(sizes, [
        (true, 307),
        (false, 22),
        (true, 233),
        (true, 176),
        (false, 6),
        (true, 42631),
    ]);
}
