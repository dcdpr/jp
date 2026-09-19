//! Streaming parser for `xctrace export --xpath` XML results.

use quick_xml::{XmlVersion, escape::resolve_xml_entity, events::BytesRef};

use crate::error::{Error, Result};

pub mod schema;
pub mod stream;
pub mod value;

pub use schema::{Column, EngineeringType, Schema};
pub use stream::{Node, RowReader, RowReaderEvent};
pub use value::Cell;

/// Instruments' exported XML opens with `<?xml version="1.0"?>`. quick-xml
/// needs the declared version to pick its normalization rules.
pub(crate) const XML_VERSION: XmlVersion = XmlVersion::Explicit1_0;

/// Append a numeric character reference or predefined XML entity.
///
/// Unknown entities and invalid character references return an error.
pub(crate) fn append_reference(text: &mut String, reference: &BytesRef<'_>) -> Result<()> {
    if let Some(character) = reference.resolve_char_ref()? {
        text.push(character);
        return Ok(());
    }

    let name = reference.decode()?;
    let value = resolve_xml_entity(&name)
        .ok_or_else(|| Error::Schema(format!("unknown XML entity &{name};")))?;
    text.push_str(value);
    Ok(())
}
