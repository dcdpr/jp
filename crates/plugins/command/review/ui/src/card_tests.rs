use pretty_assertions::assert_eq;

use super::*;

/// The page reads which card a click landed on from the card's id.
#[test]
fn a_cards_id_names_its_comment() {
    assert_eq!(number_of(&id(8)), Some(8));
    assert_eq!(number_of("comment:x"), None);
    assert_eq!(number_of("summary"), None, "a heading's anchor");
}
