use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

const GROUP: &str = "Z3JvdXA=";
const UUID: &str = "11111111-1111-4111-8111-111111111111";

fn served() -> ServedChats {
    ServedChats::new([GROUP.to_owned()], [UUID.to_owned()])
}

fn group_message(group: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "receive",
        "params": {
            "envelope": {
                "sourceUuid": UUID,
                "dataMessage": { "message": "hi", "groupInfo": { "groupId": group } }
            }
        }
    })
}

#[test]
fn a_response_is_a_response() {
    for message in [
        json!({ "jsonrpc": "2.0", "id": "4", "result": { "timestamp": 999 } }),
        json!({ "jsonrpc": "2.0", "id": 7, "error": { "code": -1, "message": "Unregistered user" } }),
    ] {
        assert_eq!(
            classify(&message, &served()),
            Received::Response,
            "{message}"
        );
    }
}

#[test]
fn a_message_from_a_served_group_is_served() {
    let message = group_message(GROUP);

    assert_eq!(classify(&message, &served()), Received::Served {
        envelope: &message["params"]["envelope"],
        data: &message["params"]["envelope"]["dataMessage"],
        origin: ChatOrigin::Group(GROUP.to_owned()),
    });
}

#[test]
fn a_subscription_envelope_is_read_too() {
    let message = json!({
        "jsonrpc": "2.0",
        "method": "receive",
        "params": {
            "subscription": 0,
            "result": { "envelope": { "sourceUuid": UUID, "dataMessage": { "message": "hi" } } }
        }
    });

    assert_eq!(classify(&message, &served()), Received::Served {
        envelope: &message["params"]["result"]["envelope"],
        data: &message["params"]["result"]["envelope"]["dataMessage"],
        origin: ChatOrigin::Direct(vec![UUID.to_owned()]),
    });
}

#[test]
fn a_message_from_another_group_is_unserved() {
    let message = group_message("b3RoZXI=");

    assert_eq!(classify(&message, &served()), Received::Unserved {
        data: &message["params"]["envelope"]["dataMessage"],
        kind: ChatKind::Group,
    });
}

/// An edit, or a message the account sent from another device, is unserved in a
/// chat that is not served, and nothing else in one that is.
#[test]
fn an_edit_or_a_sent_message_is_unserved_or_other() {
    let edit = |group: &str| {
        json!({
            "method": "receive",
            "params": { "envelope": {
                "sourceUuid": UUID,
                "editMessage": {
                    "targetSentTimestamp": 1,
                    "dataMessage": { "message": "hi!", "groupInfo": { "groupId": group } }
                }
            } }
        })
    };
    let sent = |destination: &str| {
        json!({
            "method": "receive",
            "params": { "envelope": {
                "sourceUuid": "44444444-4444-4444-8444-444444444444",
                "syncMessage": { "sentMessage": { "destinationUuid": destination, "message": "j" } }
            } }
        })
    };

    let unserved_edit = edit("b3RoZXI=");
    assert_eq!(classify(&unserved_edit, &served()), Received::Unserved {
        data: &unserved_edit["params"]["envelope"]["editMessage"]["dataMessage"],
        kind: ChatKind::Group,
    });
    let unserved_sent = sent("99999999-9999-4999-8999-999999999999");
    assert_eq!(classify(&unserved_sent, &served()), Received::Unserved {
        data: &unserved_sent["params"]["envelope"]["syncMessage"]["sentMessage"],
        kind: ChatKind::Direct,
    });
    assert_eq!(classify(&edit(GROUP), &served()), Received::Other);
    assert_eq!(classify(&sent(UUID), &served()), Received::Other);
}

#[test]
fn everything_else_is_other() {
    for message in [
        json!({ "method": "receive", "params": { "envelope": { "sourceUuid": UUID, "receiptMessage": { "isRead": true } } } }),
        json!({ "method": "receive", "params": { "envelope": { "sourceUuid": UUID, "typingMessage": { "action": "STARTED" } } } }),
        json!({ "method": "receive", "params": { "envelope": { "sourceUuid": UUID, "syncMessage": { "readMessages": [] } } } }),
        json!({ "method": "receive", "params": {} }),
        json!({ "method": "somethingNew", "params": { "envelope": { "sourceUuid": UUID, "dataMessage": { "message": "hi" } } } }),
        // A request has a method, so even with an `id` it is no response.
        json!({ "id": "1", "method": "send", "result": {} }),
        json!([1, 2]),
        json!("text"),
    ] {
        assert_eq!(classify(&message, &served()), Received::Other, "{message}");
    }
}
