use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

const GROUP: &str = "Z3JvdXA=";
const UUID: &str = "11111111-1111-4111-8111-111111111111";
const NUMBER: &str = "+31611111111";

fn served() -> Served {
    Served::new([GROUP.to_owned()], [UUID.to_owned(), NUMBER.to_owned()])
}

/// The chat and wrapper of the data message in `envelope`.
fn origin(envelope: &Value) -> Option<(Origin, Via)> {
    Carried::of(envelope).map(|carried| (carried.origin, carried.via))
}

#[test]
fn a_group_message_is_from_its_group() {
    let envelope = json!({
        "sourceUuid": UUID,
        "dataMessage": { "message": "hi", "groupInfo": { "groupId": GROUP, "type": "DELIVER" } }
    });

    assert_eq!(
        origin(&envelope),
        Some((Origin::Group(GROUP.to_owned()), Via::Message))
    );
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
        origin(&envelope),
        Some((
            Origin::Direct(vec![UUID.to_owned(), NUMBER.to_owned()]),
            Via::Message
        ))
    );
}

#[test]
fn an_edit_is_from_its_group_or_its_sender() {
    let in_group = json!({
        "sourceUuid": UUID,
        "editMessage": {
            "targetSentTimestamp": 1,
            "dataMessage": { "message": "hi!", "groupInfo": { "groupId": GROUP } }
        }
    });
    let direct = json!({
        "sourceUuid": UUID,
        "editMessage": { "targetSentTimestamp": 1, "dataMessage": { "message": "hi!" } }
    });

    assert_eq!(
        origin(&in_group),
        Some((Origin::Group(GROUP.to_owned()), Via::Edit))
    );
    assert_eq!(
        origin(&direct),
        Some((Origin::Direct(vec![UUID.to_owned()]), Via::Edit))
    );
}

/// A message the account sent from another device belongs to the chat it went
/// to: its group, or its destination, never the account that sent it.
#[test]
fn a_message_sent_from_another_device_is_from_its_destination() {
    let in_group = json!({
        "sourceUuid": "44444444-4444-4444-8444-444444444444",
        "syncMessage": { "sentMessage": { "message": "j", "groupInfo": { "groupId": GROUP } } }
    });
    let direct = json!({
        "sourceUuid": "44444444-4444-4444-8444-444444444444",
        "syncMessage": {
            "sentMessage": {
                "destination": NUMBER,
                "destinationNumber": NUMBER,
                "destinationUuid": UUID,
                "message": "j"
            }
        }
    });
    let edited = json!({
        "sourceUuid": "44444444-4444-4444-8444-444444444444",
        "syncMessage": {
            "sentMessage": {
                "destinationUuid": UUID,
                "editMessage": { "targetSentTimestamp": 1, "dataMessage": { "message": "j!" } }
            }
        }
    });

    assert_eq!(
        origin(&in_group),
        Some((Origin::Group(GROUP.to_owned()), Via::Sent))
    );
    assert_eq!(
        origin(&direct),
        Some((
            Origin::Direct(vec![UUID.to_owned(), NUMBER.to_owned()]),
            Via::Sent
        ))
    );
    assert_eq!(
        Carried::of(&edited).map(|carried| carried.data["message"].clone()),
        Some(json!("j!"))
    );
    assert_eq!(
        origin(&edited),
        Some((Origin::Direct(vec![UUID.to_owned()]), Via::Sent))
    );
}

#[test]
fn an_envelope_without_a_data_message_has_no_chat() {
    for envelope in [
        json!({ "sourceUuid": UUID, "receiptMessage": { "isRead": true } }),
        json!({ "sourceUuid": UUID, "typingMessage": { "action": "STARTED" } }),
        json!({ "sourceUuid": UUID, "syncMessage": { "readMessages": [] } }),
    ] {
        assert_eq!(origin(&envelope), None, "{envelope}");
    }
}

/// Group metadata without a group ID is not a group message, and is never taken
/// for a direct message from its sender either.
#[test]
fn group_metadata_without_a_group_id_has_no_chat() {
    for group in [json!({}), json!({ "groupId": "" }), json!({ "groupId": 7 })] {
        let envelope = json!({
            "sourceUuid": UUID,
            "dataMessage": { "message": "hi", "groupInfo": group }
        });

        assert_eq!(origin(&envelope), None, "{envelope}");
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
