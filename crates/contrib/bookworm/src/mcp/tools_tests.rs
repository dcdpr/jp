use serde_json::json;

use super::format_xml;

#[test]
fn cdata_terminators_remain_literal_in_scalar_xml() {
    assert_eq!(
        format_xml(&"]]><literal>]]>", "Documentation").unwrap(),
        concat!(
            "<Documentation>\n",
            "  <![CDATA[]]]]><![CDATA[><literal>]]]]><![CDATA[>]]>\n",
            "</Documentation>",
        ),
    );
}

#[test]
fn cdata_terminators_remain_literal_in_multiline_xml() {
    let sample = json!({"documentation": "A CDATA section ends with ]]>.\n<tag> is literal too."});

    assert_eq!(
        format_xml(&sample, "Item").unwrap(),
        concat!(
            "<Item>\n",
            "  <documentation>\n",
            "    <![CDATA[A CDATA section ends with ]]]]><![CDATA[>.]]>\n",
            "    <![CDATA[<tag> is literal too.]]>\n",
            "  </documentation>\n",
            "</Item>",
        ),
    );
}

#[test]
fn ampersands_are_literal_content_in_xml() {
    let sample = json!({
        "type_info": "pub fn inspect(value: &str)",
        "documentation": "Use &str.\nThe literal entity spelling is &amp;.",
    });

    assert_eq!(
        format_xml(&sample, "Item").unwrap(),
        concat!(
            "<Item>\n",
            "  <type_info><![CDATA[pub fn inspect(value: &str)]]></type_info>\n",
            "  <documentation>\n",
            "    <![CDATA[Use &str.]]>\n",
            "    <![CDATA[The literal entity spelling is &amp;.]]>\n",
            "  </documentation>\n",
            "</Item>",
        ),
    );
}

#[test]
fn format_xml_breaks_multiline_strings_onto_indented_lines() {
    let sample = json!({
        "path": "Foo",
        "kind": "Enum",
        "type_info": "pub enum Foo<T> {\n    A(T),\n    B,\n}",
    });

    assert_eq!(
        format_xml(&sample, "Item").unwrap(),
        concat!(
            "<Item>\n",
            "  <path>Foo</path>\n",
            "  <kind>Enum</kind>\n",
            "  <type_info>\n",
            "    <![CDATA[pub enum Foo<T> {]]>\n",
            "        A(T),\n",
            "        B,\n",
            "    }\n",
            "  </type_info>\n",
            "</Item>",
        ),
    );
}

#[test]
fn multiline_plain_text_keeps_blank_lines_without_cdata() {
    let sample = json!({"documentation": "First paragraph.\n\nSecond paragraph."});

    assert_eq!(
        format_xml(&sample, "Item").unwrap(),
        concat!(
            "<Item>\n",
            "  <documentation>\n",
            "    First paragraph.\n",
            "    \n",
            "    Second paragraph.\n",
            "  </documentation>\n",
            "</Item>",
        ),
    );
}
