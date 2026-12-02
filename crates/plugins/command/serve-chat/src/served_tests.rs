use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

const GROUP: &str = "Z3JvdXA=";
const UUID: &str = "11111111-1111-4111-8111-111111111111";
const NUMBER: &str = "+31611111111";

fn served() -> Served {
    Served::new([GROUP.to_owned()], [UUID.to_owned(), NUMBER.to_owned()])
}

#[test]
fn a_group_message_is_from_its_group() {
    let envelope = json!({
        "sourceUuid": UUID,
        "dataMessage": { "message": "hi", "groupInfo": { "groupId": GROUP, "type": "DELIVER" } }
    });

    assert_eq!(Origin::of(&envelope), Some(Origin::Group(GROUP.to_owned())));
}

#[test]
fn a_direct_message_is_from_every_identifier_of_its_sender() {
    let envelope = json!({
        "source": NUMBER,
        "sourceNumber": NUMBER,
        "sourceUuid": UUID,
        "dataMessage": { "message": "hi" }
    });

    assert_eq!(
        Origin::of(&envelope),
        Some(Origin::Direct(vec![UUID.to_owned(), NUMBER.to_owned()]))
    );
}

#[test]
fn an_envelope_without_a_data_message_has_no_chat() {
    for envelope in [
        json!({ "sourceUuid": UUID, "receiptMessage": { "isRead": true } }),
        json!({ "sourceUuid": UUID, "syncMessage": { "sentMessage": { "message": "j" } } }),
    ] {
        assert_eq!(Origin::of(&envelope), None, "{envelope}");
    }
}

#[test]
fn a_listed_group_is_served_and_another_is_not() {
    assert!(served().serves(&Origin::Group(GROUP.to_owned())));
    assert!(!served().serves(&Origin::Group("b3RoZXI=".to_owned())));
}

#[test]
fn a_direct_chat_is_served_by_account_uuid_or_by_number() {
    let by_uuid = Served::new([], [UUID.to_owned()]);
    let by_number = Served::new([], [NUMBER.to_owned()]);
    let sender = Origin::Direct(vec![UUID.to_owned(), NUMBER.to_owned()]);

    assert!(by_uuid.serves(&sender));
    assert!(by_number.serves(&sender));
    // A sender hiding their number is known only by account UUID.
    assert!(!by_number.serves(&Origin::Direct(vec![UUID.to_owned()])));
}

#[test]
fn a_sender_with_no_identifier_is_not_served() {
    assert!(!served().serves(&Origin::Direct(vec![])));
}

#[test]
fn a_group_id_is_not_an_account() {
    let groups_only = Served::new([GROUP.to_owned()], []);

    assert!(!groups_only.serves(&Origin::Direct(vec![GROUP.to_owned()])));
}

#[test]
fn the_count_is_groups_and_accounts() {
    assert_eq!(served().count(), 3);
}
