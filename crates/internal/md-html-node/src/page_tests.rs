use indoc::indoc;
use pretty_assertions::assert_eq;

use super::*;
use crate::workspace::Entry;

fn request(page: &str, kind: Kind, documents: &[(&str, &str)]) -> Request {
    Request {
        page: page.to_owned(),
        kind,
        site: "docs".to_owned(),
        repository: Some("https://github.com/dcdpr/jp".to_owned()),
        clean_urls: true,
        omit_ranges: false,
        documents: documents
            .iter()
            .map(|(label, file)| ((*label).to_owned(), (*file).to_owned()))
            .collect(),
    }
}

/// Render `source` in a workspace without files.
fn render(source: &str, request: &Request) -> Page {
    super::render(source, request, &|_| None)
}

fn html(text: &str) -> Part {
    Part::Html(text.to_owned())
}

fn template(text: &str) -> Part {
    Part::Template(text.to_owned())
}

#[test]
fn rfd_renders_status_line_labels_and_extra_fields() {
    let source = indoc! {"
        # RFD 155: Title

        - **Status**: Discussion
        - **Category**: Design
        - **Authors**: Jean Mertz <git@example.com>
        - **Date**: 2026-12-16
        - **Label**: domain=llm
        - **Extends**: [RFD 110](110-acp.md)
        - **Summary**: Left to the index.

        Text.
    "};

    let page = render(source, &request("rfd/155-title.md", Kind::Rfd, &[]));

    assert_eq!(page, Page {
        title: "RFD 155: Title".to_owned(),
        parts: vec![
            html(concat!(
                r##"<h1 id="rfd-155-title" tabindex="-1">"##,
                r##"<span data-s="2" data-e="16">RFD 155: Title</span> "##,
                r##"<a class="header-anchor" href="#rfd-155-title" "##,
                r##"aria-label="Permalink to “RFD 155: Title”">&#8203;</a></h1>"##,
                "\n",
            )),
            template(r#"<div class="doc-meta">"#),
            html(concat!(
                r#"<p class="doc-meta-line">"#,
                r#"<span class="doc-badge doc-badge--discussion">Discussion</span>"#,
                r#"<span class="doc-meta-category">Design</span>"#,
                r#"<span class="doc-meta-date">2026-12-16</span>"#,
                r#"<span class="doc-meta-authors">Jean Mertz</span></p>"#,
                "\n",
            )),
            template(r#"<DocLabels kind="rfd" labels="domain%3Dllm" />"#),
            html(concat!(
                r#"<p class="doc-meta-field"><span class="doc-meta-key">Extends</span>"#,
                r#"<a href="./110-acp"><span data-s="173" data-e="180">RFD 110</span></a></p>"#,
                "\n",
            )),
            template("</div>"),
            html("\n<p><span data-s=\"229\" data-e=\"234\">Text.</span></p>\n"),
        ],
        links: vec![Link {
            url: "./110-acp".to_owned(),
            line: Some(8),
        }],
        problems: vec![],
    });
}

#[test]
fn ticket_mounts_children_and_omits_parent_field() {
    let source = indoc! {"
        # Title

        - **Status**: In Progress
        - **Parent**: T-1r71cfg

        Text.
    "};

    let page = render(
        source,
        &request("ticket/25sh4wz-title.md", Kind::Ticket, &[]),
    );

    assert_eq!(page.parts, vec![
        html(concat!(
            r##"<h1 id="title" tabindex="-1"><span data-s="2" data-e="7">Title</span> "##,
            r##"<a class="header-anchor" href="#title" "##,
            r##"aria-label="Permalink to “Title”">&#8203;</a></h1>"##,
            "\n",
        )),
        template(r#"<div class="doc-meta">"#),
        html(concat!(
            r#"<p class="doc-meta-line">"#,
            r#"<span class="doc-badge doc-badge--in-progress">In Progress</span></p>"#,
            "\n",
        )),
        template("</div>"),
        template("<TicketChildren />"),
        html("\n<p><span data-s=\"60\" data-e=\"65\">Text.</span></p>\n"),
    ]);
}

#[test]
fn ticket_annotates_description_checklist_items_only() {
    let source = indoc! {"
        # Title

        - [ ] Add the `config` types
        - [x] Enforce the cap

        ## Comments

        -----

        - **From**: jp
        - **Date**: 2026-01-01T00:00:00Z

        - [ ] Proposed in a comment
    "};

    let page = render(
        source,
        &request("ticket/25sh4wz-title.md", Kind::Ticket, &[]),
    );

    let Some(Part::Html(body)) = page.parts.last() else {
        panic!("expected trailing HTML body part");
    };
    let checkboxes: Vec<&str> = body
        .split("<input ")
        .skip(1)
        .map(|rest| rest.split('>').next().unwrap_or_default())
        .collect();
    assert_eq!(checkboxes, [
        r#"type="checkbox" class="task-list-item-checkbox" disabled data-checklist-item="Add the `config` types""#,
        r#"type="checkbox" class="task-list-item-checkbox" disabled checked data-checklist-item="Enforce the cap""#,
        r#"type="checkbox" class="task-list-item-checkbox" disabled"#,
    ]);
}

#[test]
fn ticket_description_starting_with_checklist_keeps_list_in_one_part() {
    let source = indoc! {"
        # Title

        - **Status**: Todo

        - [ ] Add a test
        - [x] Fix it
    "};

    let page = render(
        source,
        &request("ticket/25sh4wz-title.md", Kind::Ticket, &[]),
    );

    assert_eq!(page.parts, vec![
        html(concat!(
            r##"<h1 id="title" tabindex="-1"><span data-s="2" data-e="7">Title</span> "##,
            r##"<a class="header-anchor" href="#title" "##,
            r##"aria-label="Permalink to “Title”">&#8203;</a></h1>"##,
            "\n",
        )),
        template(r#"<div class="doc-meta">"#),
        html(concat!(
            r#"<p class="doc-meta-line">"#,
            r#"<span class="doc-badge doc-badge--todo">Todo</span></p>"#,
            "\n",
        )),
        template("</div>"),
        template("<TicketChildren />"),
        html(concat!(
            "\n<ul class=\"contains-task-list\">\n",
            r#"<li class="task-list-item">"#,
            r#"<input type="checkbox" class="task-list-item-checkbox" disabled "#,
            r#"data-checklist-item="Add a test"> "#,
            r#"<span data-s="35" data-e="45">Add a test</span></li>"#,
            "\n",
            r#"<li class="task-list-item">"#,
            r#"<input type="checkbox" class="task-list-item-checkbox" disabled checked "#,
            r#"data-checklist-item="Fix it"> "#,
            r#"<span data-s="52" data-e="58">Fix it</span></li>"#,
            "\n</ul>\n",
        )),
    ]);
}

// The link is on line 7, below the frontmatter.
#[test]
fn reports_link_lines_when_ranges_are_omitted() {
    let source = indoc! {"
        ---
        aside: false
        ---

        # Title

        See [the guide](missing.md).
    "};
    let request = Request {
        omit_ranges: true,
        ..request("guide.md", Kind::Page, &[])
    };

    let page = render(source, &request);

    assert_eq!(page.links, [Link {
        url: "./missing".to_owned(),
        line: Some(7),
    }]);
    assert_eq!(page.parts, vec![html(concat!(
        r##"<h1 id="title" tabindex="-1">Title "##,
        r##"<a class="header-anchor" href="#title" "##,
        r##"aria-label="Permalink to “Title”">&#8203;</a></h1>"##,
        "\n",
        r#"<p>See <a href="./missing">the guide</a>.</p>"#,
        "\n",
    ))]);
}

// The header's fields are rendered apart from the body, so both are covered.
#[test]
fn reports_broken_workspace_links_with_their_lines() {
    let source = indoc! {"
        # RFD 155: Title

        - **Status**: Discussion
        - **Extends**: [a file](../../gone.rs)

        See [the code](../../src/lib.rs#L9).
    "};
    let lookup = |path: &str| {
        (path == "src/lib.rs").then_some(Entry {
            directory: false,
            line_count: 3,
            served: true,
        })
    };

    for omit_ranges in [false, true] {
        let request = Request {
            omit_ranges,
            ..request("rfd/155-title.md", Kind::Rfd, &[])
        };

        assert_eq!(super::render(source, &request, &lookup).problems, [
            Problem {
                message: "the link `../../gone.rs` points at `gone.rs`, which doesn't exist."
                    .to_owned(),
                line: Some(4),
            },
            Problem {
                message: "the link `../../src/lib.rs#L9` names lines 9 to 9, and the file has 3."
                    .to_owned(),
                line: Some(6),
            },
        ]);
    }
}

#[test]
fn wiki_page_adds_status_badge_to_title_and_moves_summary_to_footer() {
    let source = indoc! {"
        # Test Layout

        - **Status**: Reference
        - **Authors**: jp
        - **Date**: 2026-11-26
        - **Summary**: Where `tests` live.

        Text.
    "};

    let page = render(
        source,
        &request("wiki/0e0vd74-test-layout.md", Kind::Wiki, &[]),
    );

    assert_eq!(page.parts, vec![
        html(concat!(
            r##"<h1 id="test-layout" tabindex="-1">"##,
            r##"<span data-s="2" data-e="13">Test Layout</span>"##,
            r##"<span class="doc-status doc-status--reference" data-letter="R" role="img" "##,
            r##"aria-label="Reference" "##,
            r##"title="Reference: describes the system as it is, and changes with it"></span> "##,
            r##"<a class="header-anchor" href="#test-layout" "##,
            r##"aria-label="Permalink to “Test Layout”">&#8203;</a></h1>"##,
            "\n",
        )),
        html("\n<p><span data-s=\"116\" data-e=\"121\">Text.</span></p>\n"),
        html(concat!(
            r#"<div class="doc-meta-footer">"#,
            r#"<p class="doc-meta-field"><span class="doc-meta-key">Summary</span>"#,
            r#"<span data-s="95" data-e="101">Where </span>"#,
            r#"<code><span data-s="102" data-e="107">tests</span></code>"#,
            r#"<span data-s="108" data-e="114"> live.</span></p>"#,
            "\n",
            r#"<p class="doc-meta-field"><span class="doc-meta-key">Authors</span>jp</p>"#,
            "\n",
            r#"<p class="doc-meta-field"><span class="doc-meta-key">Date</span>"#,
            r#"<span data-s="69" data-e="79">2026-11-26</span></p>"#,
            "\n</div>\n",
        )),
    ]);
}

#[test]
fn empty_wiki_hub_mounts_wiki_children() {
    let source = "# Guides\n\n- **Status**: Reference\n";

    let page = render(source, &request("wiki/00pe50b-guides.md", Kind::Wiki, &[]));

    assert_eq!(page.parts, vec![
        html(concat!(
            r##"<h1 id="guides" tabindex="-1"><span data-s="2" data-e="8">Guides</span>"##,
            r##"<span class="doc-status doc-status--reference" data-letter="R" role="img" "##,
            r##"aria-label="Reference" "##,
            r##"title="Reference: describes the system as it is, and changes with it"></span> "##,
            r##"<a class="header-anchor" href="#guides" "##,
            r##"aria-label="Permalink to “Guides”">&#8203;</a></h1>"##,
            "\n",
        )),
        template("<WikiChildren />"),
    ]);
}

#[test]
fn links_known_document_mentions_in_body() {
    let source = "See RFD 042, T-005zd00#steps, RFD 155, and RFD 999.\n";
    let documents = [
        ("042", "rfd/042-tool-options.md"),
        ("155", "rfd/155-title.md"),
        ("T-005zd00", "ticket/005zd00-prepare.md"),
    ];

    let page = render(source, &request("rfd/155-title.md", Kind::Rfd, &documents));

    assert_eq!(page.parts, vec![html(concat!(
        r#"<p><span data-s="0" data-e="4">See </span>"#,
        r#"<a href="./042-tool-options"><span data-s="4" data-e="11">RFD 042</span></a>"#,
        r#"<span data-s="11" data-e="13">, </span>"#,
        r##"<a href="./../ticket/005zd00-prepare#steps">"##,
        r#"<span data-s="13" data-e="28">T-005zd00#steps</span></a>"#,
        r#"<span data-s="28" data-e="51">, RFD 155, and RFD 999.</span></p>"#,
        "\n",
    ))]);
}

#[test]
fn skips_document_mentions_in_headings() {
    let source = "## After RFD 042\n";
    let documents = [("042", "rfd/042-tool-options.md")];

    let page = render(source, &request("rfd/155-title.md", Kind::Rfd, &documents));

    assert_eq!(page.parts, vec![html(concat!(
        r##"<h2 id="after-rfd-042" tabindex="-1">"##,
        r##"<span data-s="3" data-e="16">After RFD 042</span> "##,
        r##"<a class="header-anchor" href="#after-rfd-042" "##,
        r##"aria-label="Permalink to “After RFD 042”">&#8203;</a></h2>"##,
        "\n",
    ))]);
}

#[test]
fn applies_custom_heading_anchor_and_strips_syntax() {
    let source = "## Phase 6: Cleanup {#stale-file-cleanup}\n";

    let page = render(source, &request("rfd/020-title.md", Kind::Rfd, &[]));

    assert_eq!(page.parts, vec![html(concat!(
        r##"<h2 id="stale-file-cleanup" tabindex="-1">"##,
        r##"<span data-s="3" data-e="19">Phase 6: Cleanup</span> "##,
        r##"<a class="header-anchor" href="#stale-file-cleanup" "##,
        r##"aria-label="Permalink to “Phase 6: Cleanup”">&#8203;</a></h2>"##,
        "\n",
    ))]);
}

#[test]
fn extracts_mounted_component_as_template_part() {
    let source = "Before.\n\n<WikiChildren />\n\nAfter.\n";

    let page = render(
        source,
        &request("wiki/00fjx0a-architecture.md", Kind::Wiki, &[]),
    );

    assert_eq!(page.parts, vec![
        html("<p><span data-s=\"0\" data-e=\"7\">Before.</span></p>\n"),
        template("<WikiChildren />"),
        html("\n<p><span data-s=\"27\" data-e=\"33\">After.</span></p>\n"),
    ]);
}

#[test]
fn standalone_page_skips_metadata_header_and_mention_links() {
    let source = indoc! {"
        ---
        aside: false
        ---

        # Features

        - **Queries**: see RFD 042

        <RfdIndex />
    "};
    let documents = [("042", "rfd/042-tool-options.md")];

    let page = render(source, &request("features.md", Kind::Page, &documents));

    assert_eq!(page.title, "Features");
    assert_eq!(page.parts, vec![
        html(concat!(
            r##"<h1 id="features" tabindex="-1">"##,
            r##"<span data-s="24" data-e="32">Features</span> "##,
            r##"<a class="header-anchor" href="#features" "##,
            r##"aria-label="Permalink to “Features”">&#8203;</a></h1>"##,
            "\n<ul>\n",
            r#"<li><strong><span data-s="38" data-e="45">Queries</span></strong>"#,
            r#"<span data-s="47" data-e="60">: see RFD 042</span></li>"#,
            "\n</ul>\n",
        )),
        template("<RfdIndex />"),
    ]);
}

#[test]
fn serializes_parts_with_variant_tags() {
    let page = Page {
        title: "T".to_owned(),
        parts: vec![html("<p>a</p>"), template("<TicketChildren />")],
        links: vec![
            Link {
                url: "./a".to_owned(),
                line: Some(3),
            },
            Link {
                url: "./b".to_owned(),
                line: None,
            },
        ],
        problems: vec![Problem {
            message: "broken".to_owned(),
            line: Some(4),
        }],
    };

    assert_eq!(
        serde_json::to_string(&page).unwrap(),
        concat!(
            r#"{"title":"T","#,
            r#""parts":[{"html":"<p>a</p>"},{"template":"<TicketChildren />"}],"#,
            r#""links":[{"url":"./a","line":3},{"url":"./b","line":null}],"#,
            r#""problems":[{"message":"broken","line":4}]}"#,
        )
    );
}

#[test]
fn deserializes_request_from_json() {
    let json = concat!(
        r#"{"page":"rfd/042-a.md","kind":"rfd","site":"docs","clean_urls":true,"#,
        r#""repository":"https://github.com/dcdpr/jp","documents":{"042":"rfd/042-a.md"}}"#,
    );

    assert_eq!(
        serde_json::from_str::<Request>(json).unwrap(),
        request("rfd/042-a.md", Kind::Rfd, &[("042", "rfd/042-a.md")])
    );
}
