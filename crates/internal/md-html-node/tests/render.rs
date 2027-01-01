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

use indoc::indoc;
use md_html_node::{Entry, Kind, Link, Page, Part, Request, render_page};
use pretty_assertions::assert_eq;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

/// Fenced Rust block that exercises embedded `two-face` syntax definitions.
const CODE: &str = "```rust\nlet x = 1; // one\n```\n";

/// Sample RFD exercising a metadata block, document mention, repository link,
/// wrapped table row, alert, task list, and HTML comment.
///
/// This fixture is kept inline so its line endings are LF on every platform.
/// The byte ranges in the expected HTML count each line ending as one byte, and
/// a file read from a Windows checkout has CRLF line endings.
const RFD: &str = indoc! {"
    # RFD 124: Source-Mapped Rendering

    - **Status**: Implemented
    - **Category**: Design
    - **Authors**: Jean Mertz <git@example.com>
    - **Date**: 2026-11-02
    - **Label**: domain=tooling

    RFD 136 reads the ranges [the crate](../../crates/internal/md-html) writes.

    ## Spans

    | Span   | Carries      |
    | ------ | ------------ |
    | mapped | `data-s` and |
    |        | `data-e`     |

    > [!NOTE]
    > Offsets count bytes.

    - [x] Render

    <!-- end list -->
"};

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

/// A workspace holding the crate [`RFD`] links to, which the source explorer
/// does not show.
fn lookup(path: &str) -> Option<Entry> {
    (path == "crates/internal/md-html").then_some(Entry {
        directory: true,
        line_count: 0,
        served: false,
    })
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn highlights_fenced_code_block() {
    let page = render_page(CODE, &request(), &lookup);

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
fn renders_rfd_to_expected_page() {
    let page = render_page(RFD, &request(), &lookup);

    assert_eq!(page, Page {
        title: "RFD 124: Source-Mapped Rendering".to_owned(),
        parts: vec![
            Part::Html(
                concat!(
                    r##"<h1 id="rfd-124-source-mapped-rendering" tabindex="-1">"##,
                    r##"<span data-s="2" data-e="34">RFD 124: Source-Mapped Rendering</span> "##,
                    r##"<a class="header-anchor" href="#rfd-124-source-mapped-rendering" "##,
                    r##"aria-label="Permalink to “RFD 124: Source-Mapped Rendering”">"##,
                    "&#8203;</a></h1>\n",
                )
                .to_owned()
            ),
            Part::Template(r#"<div class="doc-meta">"#.to_owned()),
            Part::Html(
                concat!(
                    r#"<p class="doc-meta-line">"#,
                    r#"<span class="doc-badge doc-badge--implemented">Implemented</span>"#,
                    r#"<span class="doc-meta-category">Design</span>"#,
                    r#"<span class="doc-meta-date">2026-11-02</span>"#,
                    r#"<span class="doc-meta-authors">Jean Mertz</span></p>"#,
                    "\n",
                )
                .to_owned()
            ),
            Part::Template(r#"<DocLabels kind="rfd" labels="domain%3Dtooling" />"#.to_owned()),
            Part::Template("</div>".to_owned()),
            Part::Html(
                concat!(
                    "\n",
                    r#"<p><a href="./136-review-engine-for-workspace-files">"#,
                    r#"<span data-s="181" data-e="188">RFD 136</span></a>"#,
                    r#"<span data-s="188" data-e="206"> reads the ranges </span>"#,
                    r#"<a href="https://github.com/dcdpr/jp/tree/HEAD/crates/internal/md-html" "#,
                    r#"target="_blank" rel="noreferrer">"#,
                    r#"<span data-s="207" data-e="216">the crate</span></a>"#,
                    r#"<span data-s="248" data-e="256"> writes.</span></p>"#,
                    "\n",
                    r##"<h2 id="spans" tabindex="-1"><span data-s="261" data-e="266">Spans</span> "##,
                    r##"<a class="header-anchor" href="#spans" "##,
                    r##"aria-label="Permalink to “Spans”">&#8203;</a></h2>"##,
                    "\n",
                    "<table tabindex=\"0\">\n<thead>\n<tr>\n",
                    r#"<th><span data-s="270" data-e="274">Span</span></th>"#,
                    "\n",
                    r#"<th><span data-s="279" data-e="286">Carries</span></th>"#,
                    "\n</tr>\n</thead>\n<tbody>\n<tr>\n",
                    r#"<td><span data-s="322" data-e="328">mapped</span></td>"#,
                    "\n",
                    r#"<td><code><span data-s="332" data-e="338">data-s</span></code>"#,
                    r#"<span data-s="339" data-e="343"> and</span>"#,
                    "\n",
                    r#"<code><span data-s="358" data-e="364">data-e</span></code></td>"#,
                    "\n</tr>\n</tbody>\n</table>\n",
                    "<div class=\"note custom-block github-alert\">\n",
                    r#"<p class="custom-block-title">"#,
                    r#"<span data-s="375" data-e="382" data-atom>NOTE</span></p>"#,
                    "\n",
                    r#"<p><span data-s="385" data-e="405">Offsets count bytes.</span></p>"#,
                    "\n</div>\n",
                    "<ul class=\"contains-task-list\">\n",
                    r#"<li class="task-list-item">"#,
                    r#"<input type="checkbox" class="task-list-item-checkbox" disabled checked> "#,
                    r#"<span data-s="413" data-e="419">Render</span></li>"#,
                    "\n</ul>\n",
                )
                .to_owned()
            ),
        ],
        links: vec![Link {
            url: "./136-review-engine-for-workspace-files".to_owned(),
            line: Some(9),
        }],
        problems: vec![],
    });
}
