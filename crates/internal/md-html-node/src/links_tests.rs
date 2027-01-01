use pretty_assertions::assert_eq;

use super::*;

const SITE: Site<'static> = Site {
    page: "rfd/155-title.md",
    root: "docs",
    repository: Some("https://github.com/dcdpr/jp"),
    clean_urls: true,
};

fn link(href: &str) -> String {
    rewrite_links(&format!("<a href=\"{href}\">x</a>"), &SITE).0
}

#[test]
fn collects_page_links_with_source_offsets() {
    let html = concat!(
        r#"<a href="110-acp.md#b"><span data-s="12" data-e="19">RFD 110</span></a>"#,
        r##"<a href="#local"><span data-s="30" data-e="35">local</span></a>"##,
        r#"<a href="https://example.com"><span data-s="40" data-e="44">site</span></a>"#,
        r#"<a href="./diagram.svg"><span data-s="50" data-e="57">diagram</span></a>"#,
        r#"<a href="../wiki/0a1b2c3-x.md"><code><span class="unmapped">W</span></code></a>"#,
    );

    let (_, links) = rewrite_links(html, &SITE);

    assert_eq!(links, [
        PageLink {
            url: "./110-acp#b".to_owned(),
            offset: Some(12),
        },
        PageLink {
            url: "./../wiki/0a1b2c3-x".to_owned(),
            offset: None,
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
        rewrite_links(r#"<a href="110-acp.md?a=1#b">x</a>"#, &site).0,
        r#"<a href="./110-acp.html?a=1#b">x</a>"#
    );
    assert_eq!(
        rewrite_links(r#"<a href="./guide">x</a>"#, &site).0,
        r#"<a href="./guide.html">x</a>"#
    );
}

#[test]
fn slugifies_heading_fragments() {
    assert_eq!(link("#The Spike"), r##"<a href="#the-spike">x</a>"##);
    assert_eq!(link("a.md#Mock%20Tier"), r#"<a href="./a#mock-tier">x</a>"#);
}

#[test]
fn rewrites_repository_links_to_forge_urls() {
    assert_eq!(
        link("../../crates/internal/doc/src/lib.rs#L12-24"),
        concat!(
            r##"<a href="https://github.com/dcdpr/jp/blob/HEAD/crates/internal/doc/src/lib.rs#L12-L24""##,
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
        rewrite_links(r#"<a href="../../justfile">x</a>"#, &site).0,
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
    assert_eq!(link("./diagram.svg"), r#"<a href="./diagram.svg">x</a>"#);
}

#[test]
fn skips_heading_permalink_anchors() {
    let html = r##"<a class="header-anchor" href="#Title">x</a>"##;

    assert_eq!(rewrite_links(html, &SITE).0, html);
}

#[test]
fn parses_line_range_fragments() {
    assert_eq!(line_range("L12"), Some((12, 12)));
    assert_eq!(line_range("L12-L24"), Some((12, 24)));
    assert_eq!(line_range("L12-24"), Some((12, 24)));
    assert_eq!(line_range("12-24"), Some((12, 24)));
    assert_eq!(line_range("12"), None);
    assert_eq!(line_range("labels"), None);
    assert_eq!(line_range("L1a"), None);
}

#[test]
fn normalizes_posix_paths() {
    assert_eq!(normalize("docs/rfd/../../crates/x.rs"), "crates/x.rs");
    assert_eq!(normalize("docs/rfd/../../../x"), "../x");
    assert_eq!(normalize("./docs//rfd/"), "docs/rfd/");
    assert_eq!(normalize("a/.."), ".");
}
