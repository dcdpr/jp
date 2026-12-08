use pretty_assertions::assert_eq;

use super::*;

const SERVED_GROUP: &str = "Z3JvdXA=";
const UUID: &str = "11111111-1111-4111-8111-111111111111";
const NUMBER: &str = "+31611111111";

fn dir() -> &'static Utf8Path {
    Utf8Path::new("/data/signal-cli/attachments")
}

fn decide(line: &str, served: &ServedChats) -> InboundAction {
    from_signal(line, served, dir())
}

/// A group message in `signal-cli`'s default receive mode.
const GROUP: &str = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","sourceName":"Ada","dataMessage":{"message":"Hi","groupInfo":{"groupId":"Z3JvdXA=","type":"DELIVER"}}},"account":"+31600000000"}}"#;

/// The same group message, received through a `subscribeReceive` subscription.
const GROUP_SUBSCRIBED: &str = r#"{"jsonrpc":"2.0","method":"receive","params":{"subscription":0,"result":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","dataMessage":{"message":"Hi","groupInfo":{"groupId":"Z3JvdXA=","type":"DELIVER"}}},"account":"+31600000000"}}}"#;

/// A direct message from a sender known by number and account UUID.
const DIRECT: &str = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"source":"+31611111111","sourceNumber":"+31611111111","sourceUuid":"11111111-1111-4111-8111-111111111111","dataMessage":{"message":"Hi"}},"account":"+31600000000"}}"#;

/// A group message with an attachment, from a group that is not served.
const OTHER_GROUP: &str = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","dataMessage":{"message":"Secret","attachments":[{"contentType":"application/pdf","filename":"plans.pdf","id":"Ab12-c.pdf"}],"groupInfo":{"groupId":"b3RoZXI=","type":"DELIVER"}}},"account":"+31600000000"}}"#;

#[test]
fn a_message_from_a_served_group_passes_in_both_forms() {
    let served = ServedChats::new([SERVED_GROUP.to_owned()], []);

    assert_eq!(decide(GROUP, &served), InboundAction::Pass);
    assert_eq!(decide(GROUP_SUBSCRIBED, &served), InboundAction::Pass);
}

#[test]
fn a_message_from_a_served_direct_chat_passes_by_number_or_account_uuid() {
    assert_eq!(
        decide(DIRECT, &ServedChats::new([], [NUMBER.to_owned()])),
        InboundAction::Pass
    );
    assert_eq!(
        decide(DIRECT, &ServedChats::new([], [UUID.to_owned()])),
        InboundAction::Pass
    );
}

#[test]
fn a_message_from_an_unserved_chat_is_dropped_with_its_files() {
    let served = ServedChats::new([SERVED_GROUP.to_owned()], []);

    assert_eq!(decide(OTHER_GROUP, &served), InboundAction::Unserved {
        kind: ChatKind::Group,
        files: vec!["/data/signal-cli/attachments/Ab12-c.pdf".into()],
    });
    assert_eq!(decide(DIRECT, &served), InboundAction::Unserved {
        kind: ChatKind::Direct,
        files: vec![],
    });
}

/// Poll creations, votes, and terminations arrive as data messages and are
/// filtered by chat like any other message.
#[test]
fn a_poll_passes_or_is_dropped_by_its_chat() {
    let served = ServedChats::new([SERVED_GROUP.to_owned()], []);

    for (line, action) in [
        (
            r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","dataMessage":{"timestamp":1794057460077,"message":null,"pollCreate":{"question":"Same letter?","allowMultiple":false,"options":["Yes","No"]},"groupInfo":{"groupId":"Z3JvdXA=","type":"DELIVER"}}},"account":"+31600000000"}}"#,
            InboundAction::Pass,
        ),
        (
            r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","dataMessage":{"timestamp":1794057460078,"message":null,"pollVote":{"author":"+31600000000","authorNumber":"+31600000000","authorUuid":"44444444-4444-4444-8444-444444444444","targetSentTimestamp":1794057460077,"optionIndexes":[0],"voteCount":1},"groupInfo":{"groupId":"Z3JvdXA=","type":"DELIVER"}}},"account":"+31600000000"}}"#,
            InboundAction::Pass,
        ),
        (
            r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","dataMessage":{"timestamp":1794057460079,"message":null,"pollTerminate":{"targetSentTimestamp":1794057460077},"groupInfo":{"groupId":"b3RoZXI=","type":"DELIVER"}}},"account":"+31600000000"}}"#,
            InboundAction::Unserved {
                kind: ChatKind::Group,
                files: vec![],
            },
        ),
        (
            r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceNumber":"+31699999999","dataMessage":{"timestamp":1794057460080,"message":null,"pollCreate":{"question":"Lunch?","allowMultiple":true,"options":["A","B"]}}},"account":"+31600000000"}}"#,
            InboundAction::Unserved {
                kind: ChatKind::Direct,
                files: vec![],
            },
        ),
    ] {
        assert_eq!(decide(line, &served), action, "{line}");
    }
}

#[test]
fn a_response_passes() {
    let served = ServedChats::new([SERVED_GROUP.to_owned()], []);

    for line in [
        r#"{"jsonrpc":"2.0","result":{"timestamp":999},"id":"4"}"#,
        r#"{"jsonrpc":"2.0","error":{"code":-1,"message":"Unregistered user"},"id":"7"}"#,
    ] {
        assert_eq!(decide(line, &served), InboundAction::Pass, "{line}");
    }
}

#[test]
fn every_other_line_is_dropped_silently() {
    let served = ServedChats::new([SERVED_GROUP.to_owned()], [UUID.to_owned()]);

    for line in [
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"11111111-1111-4111-8111-111111111111","receiptMessage":{"isRead":true}}}}"#,
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"11111111-1111-4111-8111-111111111111","typingMessage":{"action":"STARTED"}}}}"#,
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"11111111-1111-4111-8111-111111111111","syncMessage":{"sentMessage":{"message":"j","groupInfo":{"groupId":"Z3JvdXA="}}}}}}"#,
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"11111111-1111-4111-8111-111111111111","storyMessage":{}}}}"#,
        r#"{"jsonrpc":"2.0","method":"somethingNew","params":{}}"#,
        "not json",
        "",
    ] {
        assert_eq!(decide(line, &served), InboundAction::Drop, "{line}");
    }
}

#[test]
fn a_dropped_message_is_noted_by_its_kind_alone() {
    assert_eq!(
        dropped_log_line(ChatKind::Group),
        "signal-filter: dropped a message from an unserved group chat"
    );
    assert_eq!(
        dropped_log_line(ChatKind::Direct),
        "signal-filter: dropped a message from an unserved direct chat"
    );
}

/// An edit in an unserved chat carries its files again, and a message the
/// account sent from another device to an unserved chat had its files saved
/// here too.
#[test]
fn an_edit_or_a_sent_message_in_an_unserved_chat_is_dropped_with_its_files() {
    let served = ServedChats::new([SERVED_GROUP.to_owned()], [UUID.to_owned()]);
    let edit = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","editMessage":{"targetSentTimestamp":1,"dataMessage":{"message":"Fixed","attachments":[{"contentType":"image/png","id":"E1.png"}],"groupInfo":{"groupId":"b3RoZXI="}}}}}}"#;
    let sent = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"44444444-4444-4444-8444-444444444444","syncMessage":{"sentMessage":{"destinationUuid":"99999999-9999-4999-8999-999999999999","message":"Photo","attachments":[{"contentType":"image/jpeg","id":"S1.jpg"}]}}}}}"#;

    assert_eq!(decide(edit, &served), InboundAction::Unserved {
        kind: ChatKind::Group,
        files: vec![dir().join("E1.png")],
    });
    assert_eq!(decide(sent, &served), InboundAction::Unserved {
        kind: ChatKind::Direct,
        files: vec![dir().join("S1.jpg")],
    });
}
