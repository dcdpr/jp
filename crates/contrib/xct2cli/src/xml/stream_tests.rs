use std::{io::Cursor, rc::Rc};

use super::{RowReader, RowReaderEvent};
use crate::error::Error;

#[test]
fn cell_text_preserves_xml_references() {
    let xml = concat!(
        "<trace-query-result><node><row>",
        r#"<string id="1" fmt="A&amp;B">A&amp;B &lt;T&gt; &quot;x&quot; &apos;y&apos; &#65;&#x1F680; &amp;lt;</string>"#,
        "<string><![CDATA[&lt;raw>]]></string></row>",
        r#"<row><string ref="1"/></row>"#,
        "</node></trace-query-result>",
    );
    let mut reader = RowReader::new(Cursor::new(xml));
    assert!(matches!(
        reader.next_event().unwrap(),
        Some(RowReaderEvent::NodeStart(_))
    ));
    let Some(RowReaderEvent::Row(cells)) = reader.next_event().unwrap() else {
        panic!("expected the first row");
    };
    assert_eq!(cells.len(), 2);
    assert_eq!(cells[0].fmt(), Some("A&B"));
    assert_eq!(cells[0].text(), Some("A&B <T> \"x\" 'y' A🚀 &lt;"));
    assert_eq!(cells[1].text(), Some("&lt;raw>"));

    let Some(RowReaderEvent::Row(reused)) = reader.next_event().unwrap() else {
        panic!("expected the reference row");
    };
    assert_eq!(reused.len(), 1);
    assert!(Rc::ptr_eq(&cells[0], &reused[0]));
    assert!(matches!(
        reader.next_event().unwrap(),
        Some(RowReaderEvent::NodeEnd)
    ));
    assert!(reader.next_event().unwrap().is_none());
}

#[test]
fn schema_text_preserves_xml_references() {
    let xml = concat!(
        "<trace-query-result><node>",
        r#"<schema name="strings" documentation="Names &amp; values"><col>"#,
        "<mnemonic>str&#105;ng</mnemonic><name>Names &amp; &lt;values&gt;</name>",
        "<engineering-type>str&#x69;ng</engineering-type>",
        "</col></schema></node></trace-query-result>",
    );
    let mut reader = RowReader::new(Cursor::new(xml));
    let Some(RowReaderEvent::NodeStart(node)) = reader.next_event().unwrap() else {
        panic!("expected the node schema");
    };
    let schema = node.schema.unwrap();
    assert_eq!(schema.name, "strings");
    assert_eq!(schema.documentation.as_deref(), Some("Names & values"));
    assert_eq!(schema.columns.len(), 1);
    let column = &schema.columns[0];
    assert_eq!(
        (
            column.mnemonic.as_str(),
            column.name.as_str(),
            column.engineering_type.as_str()
        ),
        ("string", "Names & <values>", "string")
    );
    assert!(matches!(
        reader.next_event().unwrap(),
        Some(RowReaderEvent::NodeEnd)
    ));
    assert!(reader.next_event().unwrap().is_none());
}

#[test]
fn expanded_cell_references_preserve_following_cells() {
    let xml = concat!(
        "<trace-query-result><node><row>",
        r#"<frame id="1" fmt="main">0x10</frame></row>"#,
        "<row><backtrace>",
        r#"<frame ref="1"></frame><frame ref="1"/>"#,
        "</backtrace><duration>7</duration></row>",
        "</node></trace-query-result>",
    );
    let mut reader = RowReader::new(Cursor::new(xml));
    assert!(matches!(
        reader.next_event().unwrap(),
        Some(RowReaderEvent::NodeStart(_))
    ));
    let Some(RowReaderEvent::Row(original)) = reader.next_event().unwrap() else {
        panic!("expected the original frame row");
    };
    assert_eq!(original.len(), 1);
    assert_eq!(original[0].text(), Some("0x10"));
    assert_eq!(original[0].fmt(), Some("main"));

    let Some(RowReaderEvent::Row(cells)) = reader.next_event().unwrap() else {
        panic!("expected the backtrace row");
    };
    assert_eq!(cells.len(), 2);
    assert_eq!(cells[0].element(), Some("backtrace"));
    let frames = cells[0].children();
    assert_eq!(frames.len(), 2);
    assert!(Rc::ptr_eq(&frames[0], &original[0]));
    assert!(Rc::ptr_eq(&frames[1], &original[0]));
    assert_eq!(cells[1].element(), Some("duration"));
    assert_eq!(cells[1].text(), Some("7"));
    assert!(matches!(
        reader.next_event().unwrap(),
        Some(RowReaderEvent::NodeEnd)
    ));
    assert!(reader.next_event().unwrap().is_none());
}

#[test]
fn an_unknown_cell_entity_is_not_silently_discarded() {
    let xml = "<trace-query-result><node><row><string>A&unknown;B</string></row></node></\
               trace-query-result>";
    let mut reader = RowReader::new(Cursor::new(xml));
    assert!(matches!(
        reader.next_event(),
        Err(Error::Schema(message)) if message == "unknown XML entity &unknown;"
    ));
}
