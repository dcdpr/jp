use pretty_assertions::assert_eq;

use super::*;
use crate::workspace::Entry;

/// Test lookup where both crates exist and only `doc` is served by the
/// explorer.
fn lookup(path: &str) -> Option<Entry> {
    let (directory, line_count, served) = match path {
        "crates/internal/doc/src/lib.rs" => (false, 40, true),
        "crates/jp_md" => (true, 0, false),
        "crates/jp_md/src/lib.rs" => (false, 40, false),
        "justfile" => (false, 9, false),
        _ => return None,
    };

    Some(Entry {
        directory,
        line_count,
        served,
    })
}

const SITE: Site<'static> = Site {
    page: "rfd/155-title.md",
    root: "docs",
    repository: Some("https://github.com/dcdpr/jp"),
    clean_urls: true,
    lookup: &lookup,
};

fn link(href: &str) -> String {
    rewrite_links(&format!("<a href=\"{href}\">x</a>"), &SITE).html
}

#[test]
fn collects_page_links_with_source_offsets() {
    let html = concat!(
        r#"<a href="110-acp.md#b"><span data-s="12" data-e="19">RFD 110</span></a>"#,
        r##"<a href="#local"><span data-s="30" data-e="35">local</span></a>"##,
        r#"<a href="https://example.com"><span data-s="40" data-e="44">site</span></a>"#,
        r#"<a href="/diagram.svg"><span data-s="50" data-e="57">diagram</span></a>"#,
        r#"<a href="../wiki/0a1b2c3-x.md"><code><span class="unmapped">W</span></code></a>"#,
        r#"<a href="../../crates/jp_md"><span data-s="60" data-e="65">crate</span></a>"#,
        r#"<a href="../../crates/internal/doc/src/lib.rs"><span data-s="70" data-e="73">doc</span></a>"#,
    );

    let rewritten = rewrite_links(html, &SITE);

    assert_eq!(rewritten.broken, []);
    assert_eq!(rewritten.links, [
        PageLink {
            url: "./110-acp#b".to_owned(),
            offset: Some(12),
        },
        PageLink {
            url: "./../wiki/0a1b2c3-x".to_owned(),
            offset: None,
        },
        PageLink {
            url: "/source/".to_owned(),
            offset: Some(70),
        },
    ]);
}

#[test]
fn strips_md_extension_with_clean_urls() {
    assert_eq!(link("110-acp.md"), r#"<a href="./110-acp">x</a>"#);
    assert_eq!(
        link("../wiki/0rhnyj1-acp.md#mock-tier"),
        r#"<a href="./../wiki/0rhnyj1-acp#mock-tier">x</a>"#
    );
    assert_eq!(link("./drafts/index.md"), r#"<a href="./drafts/">x</a>"#);
    assert_eq!(link("/installation"), r#"<a href="/installation">x</a>"#);
}

#[test]
fn replaces_md_with_html_without_clean_urls() {
    let site = Site {
        clean_urls: false,
        ..SITE
    };

    assert_eq!(
        rewrite_links(r#"<a href="110-acp.md?a=1#b">x</a>"#, &site).html,
        r#"<a href="./110-acp.html?a=1#b">x</a>"#
    );
    assert_eq!(
        rewrite_links(r#"<a href="/guide">x</a>"#, &site).html,
        r#"<a href="/guide.html">x</a>"#
    );
}

#[test]
fn slugifies_heading_fragments() {
    assert_eq!(link("#The Spike"), r##"<a href="#the-spike">x</a>"##);
    assert_eq!(link("a.md#Mock%20Tier"), r#"<a href="./a#mock-tier">x</a>"#);
}

// Explorer links are internal routes and omit `target="_blank"`.
#[test]
fn rewrites_links_to_served_files_to_the_explorer() {
    assert_eq!(
        link("../../crates/internal/doc/src/lib.rs#L12-24"),
        r#"<a href="/source/crates/internal/doc/src/lib.rs#L12-L24">x</a>"#
    );
}

#[test]
fn reports_broken_workspace_links_and_leaves_them_as_written() {
    let html = concat!(
        r#"<a href="../../crates/gone.rs"><span data-s="5" data-e="9">gone</span></a>"#,
        r##"<a href="../../justfile#L10">x</a>"##,
    );

    assert_eq!(rewrite_links(html, &SITE), Rewritten {
        html: html.to_owned(),
        links: vec![],
        broken: vec![
            BrokenLink {
                message: "the link `../../crates/gone.rs` points at `crates/gone.rs`, which \
                          doesn't exist."
                    .to_owned(),
                offset: Some(5),
            },
            BrokenLink {
                message: "the link `../../justfile#L10` names lines 10 to 10, and the file has 9."
                    .to_owned(),
                offset: None,
            },
        ],
    });
}

#[test]
fn rewrites_links_to_other_workspace_files_to_forge_urls() {
    assert_eq!(
        link("../../crates/jp_md/src/lib.rs#L12-24"),
        concat!(
            r##"<a href="https://github.com/dcdpr/jp/blob/HEAD/crates/jp_md/src/lib.rs#L12-L24""##,
            r#" target="_blank" rel="noreferrer">x</a>"#,
        )
    );
    assert_eq!(
        link("../../crates/jp_md"),
        concat!(
            r#"<a href="https://github.com/dcdpr/jp/tree/HEAD/crates/jp_md""#,
            r#" target="_blank" rel="noreferrer">x</a>"#,
        )
    );
}

#[test]
fn preserves_links_above_repository_root() {
    assert_eq!(
        link("../../../other"),
        r#"<a href="./../../../other">x</a>"#
    );
}

#[test]
fn preserves_external_relative_links_without_repository() {
    let site = Site {
        repository: None,
        ..SITE
    };

    assert_eq!(
        rewrite_links(r#"<a href="../../justfile">x</a>"#, &site).html,
        r#"<a href="./../../justfile">x</a>"#
    );
}

#[test]
fn adds_external_attributes_to_offsite_links() {
    assert_eq!(
        link("https://example.com/a?b=1&amp;c=2"),
        r#"<a href="https://example.com/a?b=1&amp;c=2" target="_blank" rel="noreferrer">x</a>"#
    );
    assert_eq!(
        link("mailto:jp@example.com"),
        r#"<a href="mailto:jp@example.com" target="_blank" rel="noreferrer">x</a>"#
    );
}

#[test]
fn preserves_static_asset_links() {
    assert_eq!(link("/diagram.svg"), r#"<a href="/diagram.svg">x</a>"#);
}

#[test]
fn skips_heading_permalink_anchors() {
    let html = r##"<a class="header-anchor" href="#Title">x</a>"##;

    assert_eq!(rewrite_links(html, &SITE).html, html);
}
