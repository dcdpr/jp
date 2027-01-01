use indoc::indoc;
use pretty_assertions::assert_eq;

use crate::{Options, render_with};

fn joining() -> Options {
    Options {
        join_wrapped_rows: true,
        ..Options::default()
    }
}

fn body(html: &str) -> &str {
    let (_, rest) = html.split_once("<tbody>\n").unwrap();
    let (body, _) = rest.split_once("</tbody>").unwrap();

    body
}

#[test]
fn a_row_with_an_empty_first_cell_continues_the_row_above() {
    let source = indoc! {"
        | Key      | Meaning           |
        | -------- | ----------------- |
        | `Resize` | Terminal resized, |
        |          | reserved          |
        | `Close`  | Done              |
    "};

    let html = render_with(source, &joining()).html;

    assert_eq!(body(&html), indoc! {r#"
        <tr>
        <td><code><span data-s="69" data-e="75">Resize</span></code></td>
        <td><span data-s="79" data-e="96">Terminal resized,</span>
        <span data-s="112" data-e="120">reserved</span></td>
        </tr>
        <tr>
        <td><code><span data-s="135" data-e="140">Close</span></code></td>
        <td><span data-s="145" data-e="149">Done</span></td>
        </tr>
    "#});
}

#[test]
fn a_code_span_wrapped_onto_the_next_line_is_one_code_span() {
    let source = indoc! {"
        | Key        | Meaning                |
        | ---------- | ---------------------- |
        | `Shutdown` | Request (`conversation |
        |            | kill`)                 |
    "};

    let html = render_with(source, &joining()).html;

    assert_eq!(body(&html), indoc! {r#"
        <tr>
        <td><code><span data-s="83" data-e="91">Shutdown</span></code></td>
        <td><span data-s="95" data-e="104">Request (</span><code><span data-s="105" data-e="117">conversation</span> <span data-s="135" data-e="139">kill</span></code><span data-s="140" data-e="141">)</span></td>
        </tr>
    "#});
}

#[test]
fn escaped_pipe_in_wrapped_cell_renders_as_literal_pipe() {
    let source = indoc! {r"
        | Key | Flags           |
        | --- | --------------- |
        | a   | `One \| Two \|  |
        |     | Three` x \| y   |
    "};

    let html = render_with(source, &joining()).html;

    assert_eq!(body(&html), indoc! {r#"
        <tr>
        <td><span data-s="54" data-e="55">a</span></td>
        <td><code><span data-s="61" data-e="65">One </span><span data-s="65" data-e="67" data-atom>|</span><span data-s="67" data-e="72"> Two </span><span data-s="72" data-e="74" data-atom>|</span> <span data-s="86" data-e="91">Three</span></code><span data-s="92" data-e="95"> x </span><span data-s="95" data-e="97" data-atom>|</span><span data-s="97" data-e="99"> y</span></td>
        </tr>
    "#});
}

#[test]
fn reference_link_in_wrapped_cell_resolves_definition() {
    let source = indoc! {"
        | Format | Strategy             |
        | ------ | -------------------- |
        | TOML   | [`toml_edit`][edit]  |
        |        | or by hand           |

        [edit]: https://docs.rs/toml_edit
    "};
    let options = Options {
        omit_ranges: true,
        ..joining()
    };

    let html = render_with(source, &options).html;

    assert_eq!(body(&html), indoc! {r#"
        <tr>
        <td>TOML</td>
        <td><a href="https://docs.rs/toml_edit"><code>toml_edit</code></a>
        or by hand</td>
        </tr>
    "#});
}

#[test]
fn reference_link_in_wrapped_cell_ignores_definition_in_code_block() {
    let source = indoc! {"
        ```md
        [guide]: ./example.md
        ```

        | Topic | Where              |
        | ----- | ------------------ |
        | Setup | [the guide][guide] |
        |       | has it             |

        [guide]: ./guide.md
    "};
    let options = Options {
        omit_ranges: true,
        ..joining()
    };

    let html = render_with(source, &options).html;

    assert_eq!(body(&html), indoc! {r#"
        <tr>
        <td>Setup</td>
        <td><a href="./guide.md">the guide</a>
        has it</td>
        </tr>
    "#});
}

#[test]
fn the_first_row_of_a_body_continues_nothing() {
    let source = indoc! {"
        |   | A |
        | - | - |
        |   | b |
        | x | c |
    "};

    let html = render_with(source, &joining()).html;

    assert_eq!(body(&html), indoc! {r#"
        <tr>
        <td></td>
        <td><span data-s="26" data-e="27">b</span></td>
        </tr>
        <tr>
        <td><span data-s="32" data-e="33">x</span></td>
        <td><span data-s="36" data-e="37">c</span></td>
        </tr>
    "#});
}

#[test]
fn wrapped_rows_stay_rows_without_the_option() {
    let source = indoc! {"
        | Key | Meaning |
        | --- | ------- |
        | a   | one,    |
        |     | two     |
    "};

    let html = render_with(source, &Options::default()).html;

    assert_eq!(body(&html), indoc! {r#"
        <tr>
        <td><span data-s="38" data-e="39">a</span></td>
        <td><span data-s="44" data-e="48">one,</span></td>
        </tr>
        <tr>
        <td></td>
        <td><span data-s="62" data-e="65">two</span></td>
        </tr>
    "#});
}
