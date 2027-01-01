use std::collections::BTreeMap;

use indoc::indoc;
use pretty_assertions::assert_eq;

use crate::{Markup, Options, TextLink, render_fragments, render_with};

fn vitepress() -> Options {
    Options {
        markup: Markup::VitePress,
        ..Options::default()
    }
}

#[test]
fn omits_front_matter() {
    let source = "---\nlayout: home\n---\n\nText.\n";
    let options = Options {
        front_matter: true,
        ..Options::default()
    };

    let html = render_with(source, &options).html;

    assert_eq!(html, indoc! {r#"
        <p><span data-s="22" data-e="27">Text.</span></p>
    "#});
}

#[test]
fn front_matter_is_markdown_without_the_option() {
    let source = "---\nlayout: home\n---\n";

    let html = render_with(source, &Options::default()).html;

    assert_eq!(html, indoc! {r#"
        <hr />
        <h2><span data-s="4" data-e="16">layout: home</span></h2>
    "#});
}

#[test]
fn text_is_written_without_spans_when_ranges_are_omitted() {
    let source = "A **b** `c` \\* d.\n\n| x \\| y |\n| - |\n\n```toml\na = 1\n```\n";
    let options = Options {
        omit_ranges: true,
        ..Options::default()
    };

    let html = render_with(source, &options).html;

    assert_eq!(html, indoc! {r#"
        <p>A <strong>b</strong> <code>c</code> * d.</p>
        <table>
        <thead>
        <tr>
        <th>x | y</th>
        </tr>
        </thead>
        </table>
        <pre><code class="language-toml hl"><span class="hl-source hl-toml"><span class="hl-meta hl-tag hl-key hl-toml"><span class="hl-entity hl-name hl-tag hl-toml">a</span></span> <span class="hl-punctuation hl-definition hl-key-value hl-toml">=</span> <span class="hl-constant hl-numeric hl-integer hl-toml">1</span></span>
        </code></pre>
    "#});
}

#[test]
fn vitepress_code_block_sits_in_a_labeled_box_with_a_copy_button() {
    let html = render_with("```toml\na = 1\n```\n", &vitepress()).html;

    assert_eq!(
        html,
        concat!(
            r#"<div class="language-toml" dir="ltr">"#,
            r#"<button title="Copy code" data-copied="Copied" class="copy"></button>"#,
            r#"<span class="lang">toml</span>"#,
            r#"<pre tabindex="0" dir="ltr"><code class="language-toml hl">"#,
            r#"<span class="hl-source hl-toml"><span class="hl-meta hl-tag hl-key hl-toml">"#,
            r#"<span class="hl-entity hl-name hl-tag hl-toml">"#,
            r#"<span data-s="8" data-e="9">a</span></span></span>"#,
            r#"<span data-s="9" data-e="10"> </span>"#,
            r#"<span class="hl-punctuation hl-definition hl-key-value hl-toml">"#,
            r#"<span data-s="10" data-e="11">=</span></span>"#,
            r#"<span data-s="11" data-e="12"> </span>"#,
            r#"<span class="hl-constant hl-numeric hl-integer hl-toml">"#,
            r#"<span data-s="12" data-e="13">1</span></span></span>"#,
            "\n</code></pre></div>\n",
        )
    );
}

#[test]
fn vitepress_code_block_without_a_language_has_an_empty_label() {
    let html = render_with("```\nplain\n```\n", &vitepress()).html;

    assert_eq!(
        html,
        concat!(
            r#"<div class="language-" dir="ltr">"#,
            r#"<button title="Copy code" data-copied="Copied" class="copy"></button>"#,
            r#"<span class="lang"></span>"#,
            r#"<pre tabindex="0" dir="ltr"><code><span data-s="4" data-e="9">plain</span>"#,
            "\n</code></pre></div>\n",
        )
    );
}

#[test]
fn vitepress_alert_is_a_custom_block_titled_in_capitals() {
    let html = render_with("> [!TIP]\n> Text.\n", &vitepress()).html;

    assert_eq!(html, indoc! {r#"
        <div class="tip custom-block github-alert">
        <p class="custom-block-title"><span data-s="2" data-e="8" data-atom>TIP</span></p>
        <p><span data-s="11" data-e="16">Text.</span></p>
        </div>
    "#});
}

#[test]
fn vitepress_task_list_items_carry_the_classes_and_the_checklist_text() {
    let options = Options {
        checklist: BTreeMap::from([(1, "Second `item`".to_owned())]),
        ..vitepress()
    };

    let html = render_with("- [x] First\n- [ ] Second `item`\n", &options).html;

    assert_eq!(html, indoc! {r#"
        <ul class="contains-task-list">
        <li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled checked> <span data-s="6" data-e="11">First</span></li>
        <li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled data-checklist-item="Second `item`"> <span data-s="18" data-e="25">Second </span><code><span data-s="26" data-e="30">item</span></code></li>
        </ul>
    "#});
}

#[test]
fn vitepress_loose_task_list_places_checkbox_in_paragraph() {
    let html = render_with("- [ ] One\n\n- [x] Two\n", &vitepress()).html;

    assert_eq!(html, indoc! {r#"
        <ul class="contains-task-list">
        <li class="task-list-item">
        <p><input type="checkbox" class="task-list-item-checkbox" disabled> <span data-s="6" data-e="9">One</span></p>
        </li>
        <li class="task-list-item">
        <p><input type="checkbox" class="task-list-item-checkbox" disabled checked> <span data-s="17" data-e="20">Two</span></p>
        </li>
        </ul>
    "#});
}

#[test]
fn vitepress_table_can_take_focus() {
    let html = render_with("| A |\n| - |\n| b |\n", &vitepress()).html;

    assert_eq!(html, indoc! {r#"
        <table tabindex="0">
        <thead>
        <tr>
        <th><span data-s="2" data-e="3">A</span></th>
        </tr>
        </thead>
        <tbody>
        <tr>
        <td><span data-s="14" data-e="15">b</span></td>
        </tr>
        </tbody>
        </table>
    "#});
}

#[test]
fn vitepress_heading_with_an_anchor_ends_in_a_permalink() {
    let options = Options {
        anchors: BTreeMap::from([(0, "a-b".to_owned())]),
        ..vitepress()
    };

    let html = render_with("## A & `b`\n\n### Bare\n", &options).html;

    assert_eq!(html, indoc! {r##"
        <h2 id="a-b" tabindex="-1"><span data-s="3" data-e="7">A &amp; </span><code><span data-s="8" data-e="9">b</span></code> <a class="header-anchor" href="#a-b" aria-label="Permalink to “A &amp; b”">&#8203;</a></h2>
        <h3><span data-s="16" data-e="20">Bare</span></h3>
    "##});
}

#[test]
fn vitepress_omits_comments() {
    let source = "<!-- a block -->\n\nText <!-- inline --> more.\n";

    let html = render_with(source, &vitepress()).html;

    assert_eq!(html, indoc! {r#"
        <p><span data-s="18" data-e="23">Text </span><span data-s="38" data-e="44"> more.</span></p>
    "#});
}

#[test]
fn plain_comments_are_written_as_text() {
    let html = render_with("<!-- a block -->\n", &Options::default()).html;

    assert_eq!(html, indoc! {r#"
        <pre><span data-s="0" data-e="16">&lt;!-- a block --&gt;</span>
        </pre>
    "#});
}

#[test]
fn vitepress_emits_component_comment_and_escapes_regular_html() {
    let source = "Before.\n\n<WikiChildren kind=\"a\" />\n\n<div>\n";

    let html = render_with(source, &vitepress()).html;

    assert_eq!(html, indoc! {r#"
        <p><span data-s="0" data-e="7">Before.</span></p>
        <!--component &lt;WikiChildren kind=&quot;a&quot; /&gt;-->
        <pre><span data-s="36" data-e="41">&lt;div&gt;</span>
        </pre>
    "#});
}

#[test]
fn an_omitted_block_leaves_one_comment_in_its_place() {
    let source = "# T\n\n- **A**: 1\n- **B**: 2\n\nText.\n";
    let list = 5..27;
    let options = Options {
        omit: vec![list],
        ..Options::default()
    };

    let html = render_with(source, &options).html;

    assert_eq!(html, indoc! {r#"
        <h1><span data-s="2" data-e="3">T</span></h1>
        <!--omitted 0-->
        <p><span data-s="28" data-e="33">Text.</span></p>
    "#});
}

// The two fields are bytes 5..26; comrak reads them and the two items below
// the blank line as one loose list.
#[test]
fn omitting_leading_list_items_leaves_the_rest_a_list_of_its_own() {
    let source = "# T\n\n- **A**: 1\n- **B**: 2\n\n- one\n- two\n\nText.\n";
    let fields = 5..26;
    let options = Options {
        omit: vec![fields],
        ..Options::default()
    };

    let html = render_with(source, &options).html;

    assert_eq!(html, indoc! {r#"
        <h1><span data-s="2" data-e="3">T</span></h1>
        <!--omitted 0-->
        <ul>
        <li><span data-s="30" data-e="33">one</span></li>
        <li><span data-s="36" data-e="39">two</span></li>
        </ul>
        <p><span data-s="41" data-e="46">Text.</span></p>
    "#});
}

#[test]
fn items_left_after_an_omission_stay_loose_when_blank_lines_separate_them() {
    let source = "- **A**: 1\n\n- one\n\n- two\n";
    let field = 0..10;
    let options = Options {
        omit: vec![field],
        ..Options::default()
    };

    let html = render_with(source, &options).html;

    assert_eq!(html, indoc! {r#"
        <!--omitted 0-->
        <ul>
        <li>
        <p><span data-s="14" data-e="17">one</span></p>
        </li>
        <li>
        <p><span data-s="21" data-e="24">two</span></p>
        </li>
        </ul>
    "#});
}

#[test]
fn omitted_text_is_removed_from_span_and_permalink() {
    let source = "## Title {#custom}\n";
    let custom_anchor = 8..18;
    let options = Options {
        anchors: BTreeMap::from([(0, "custom".to_owned())]),
        omit: vec![custom_anchor],
        ..vitepress()
    };

    let html = render_with(source, &options).html;

    assert_eq!(html, indoc! {r##"
        <h2 id="custom" tabindex="-1"><span data-s="3" data-e="8">Title</span> <a class="header-anchor" href="#custom" aria-label="Permalink to “Title”">&#8203;</a></h2>
    "##});
}

// `RFD 042` is bytes 4..11; `T-005zd00` inside backticks is bytes 17..26.
#[test]
fn wraps_text_and_code_span_in_configured_links() {
    let source = "See RFD 042 and `T-005zd00`.\n";
    let options = Options {
        links: vec![
            TextLink {
                range: 4..11,
                href: "./042-a.md".to_owned(),
            },
            TextLink {
                range: 17..26,
                href: "../ticket/005zd00-b.md#c".to_owned(),
            },
        ],
        ..Options::default()
    };

    let html = render_with(source, &options).html;

    assert_eq!(html, indoc! {r#"
        <p><span data-s="0" data-e="4">See </span><a href="./042-a.md"><span data-s="4" data-e="11">RFD 042</span></a><span data-s="11" data-e="16"> and </span><a href="../ticket/005zd00-b.md#c"><code><span data-s="17" data-e="26">T-005zd00</span></code></a><span data-s="27" data-e="28">.</span></p>
    "#});
}

// `RFD\n  139` spans bytes 5..14 across the line break.
#[test]
fn wraps_multiline_code_span_in_configured_link() {
    let source = "See `RFD\n  139` here.\n";
    let options = Options {
        omit_ranges: true,
        links: vec![TextLink {
            range: 5..14,
            href: "./139-a.md".to_owned(),
        }],
        ..Options::default()
    };

    let html = render_with(source, &options).html;

    assert_eq!(html, indoc! {r#"
        <p>See <a href="./139-a.md"><code>RFD 139</code></a> here.</p>
    "#});
}

// Ranges target link text (1..8), text split by bold (20..29), and a code block
// (37..44).
#[test]
fn ignores_links_inside_existing_links_code_blocks_or_across_markup() {
    let source = "[RFD 042](x.md) and RFD **042**\n\n```\nRFD 042\n```\n";
    let options = Options {
        links: vec![
            TextLink {
                range: 1..8,
                href: "a".to_owned(),
            },
            TextLink {
                range: 20..29,
                href: "b".to_owned(),
            },
            TextLink {
                range: 37..44,
                href: "c".to_owned(),
            },
        ],
        ..Options::default()
    };

    let html = render_with(source, &options).html;

    assert_eq!(html, indoc! {r#"
        <p><a href="x.md"><span data-s="1" data-e="8">RFD 042</span></a><span data-s="15" data-e="24"> and RFD </span><strong><span data-s="26" data-e="29">042</span></strong></p>
        <pre><code><span data-s="37" data-e="44">RFD 042</span>
        </code></pre>
    "#});
}

// Ranges cover the two field values: bytes 20..50 and byte 60..61.
#[test]
fn fragment_renders_inline_content_of_range() {
    let source = "# T\n\n- **Extends**: [RFD 110](110-a.md) and `code`\n- **B**: 2\n";

    let fragments = render_fragments(source, &Options::default(), &[20..50, 60..61]);

    assert_eq!(fragments, [
        concat!(
            r#"<a href="110-a.md"><span data-s="21" data-e="28">RFD 110</span></a>"#,
            r#"<span data-s="39" data-e="44"> and </span>"#,
            r#"<code><span data-s="45" data-e="49">code</span></code>"#,
        ),
        r#"<span data-s="60" data-e="61">2</span>"#,
    ]);
}

#[test]
fn a_fragment_keeps_the_line_break_of_a_wrapped_value() {
    let source = "- **Summary**: One sentence, long enough to wrap onto\n  an indented line.\n";
    let value = 15..74;

    let fragments = render_fragments(source, &Options::default(), &[value]);

    assert_eq!(fragments, [concat!(
        r#"<span data-s="15" data-e="53">One sentence, long enough to wrap onto</span>"#,
        "\n",
        r#"<span data-s="56" data-e="73">an indented line.</span>"#,
    )]);
}

#[test]
fn fragment_omits_tags_of_partially_overlapping_elements() {
    let source = "Some **bold text** here.\n";
    let from_text_on = 12..24;

    let fragments = render_fragments(source, &Options::default(), &[from_text_on]);

    assert_eq!(fragments, [concat!(
        r#"<span data-s="12" data-e="16">text</span>"#,
        r#"<span data-s="18" data-e="24"> here.</span>"#,
    )]);
}

#[test]
fn a_fragment_splitting_a_character_is_empty() {
    let inside_e_acute = 0..2;

    let fragments = render_fragments("hé\n", &Options::default(), &[inside_e_acute]);

    assert_eq!(fragments, [""]);
}
