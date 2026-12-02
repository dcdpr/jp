use pretty_assertions::assert_eq;

use super::*;

const GROUP: &str = "Z3JvdXA=";
const UUID: &str = "11111111-1111-4111-8111-111111111111";
const NUMBER: &str = "+31611111111";

fn served() -> ServedChats {
    ServedChats::new([GROUP.to_owned()], [UUID.to_owned(), NUMBER.to_owned()])
}

fn refused(line: &str) -> Refusal {
    match check(line, &served()) {
        Ok(()) => panic!("forwarded: {line}"),
        Err(refusal) => refusal,
    }
}

fn reason(line: &str) -> Reason {
    refused(line).reason
}

#[test]
fn a_request_to_served_chats_is_forwarded() {
    for line in [
        r#"{"jsonrpc":"2.0","id":"1","method":"send","params":{"groupId":"Z3JvdXA=","message":"Hi","textStyle":["0:2:BOLD"]}}"#,
        r#"{"jsonrpc":"2.0","id":"2","method":"send","params":{"recipient":["+31611111111","11111111-1111-4111-8111-111111111111"],"message":"Hi"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"send","params":{"recipient":"+31611111111","message":"Re","quoteTimestamp":1,"quoteAuthor":"+31611111111","quoteMessage":"Q"}}"#,
        r#"{"jsonrpc":"2.0","id":"4","method":"sendTyping","params":{"groupId":["Z3JvdXA="],"stop":true}}"#,
    ] {
        assert_eq!(check(line, &served()), Ok(()), "{line}");
    }
}

#[test]
fn a_request_to_an_unserved_chat_is_refused() {
    assert_eq!(
        reason(r#"{"id":"1","method":"send","params":{"groupId":"b3RoZXI=","message":"Hi"}}"#),
        Reason::UnservedTarget("groupId")
    );
    assert_eq!(
        reason(
            r#"{"id":"1","method":"send","params":{"recipient":"+31699999999","message":"Hi"}}"#
        ),
        Reason::UnservedTarget("recipient")
    );
    // One unserved target refuses the whole request, which would reach both.
    assert_eq!(
        reason(
            r#"{"id":"1","method":"send","params":{"recipient":["+31611111111","+31699999999"],"message":"Hi"}}"#
        ),
        Reason::UnservedTarget("recipient")
    );
    // A group ID is not an account, and an account is not a group.
    assert_eq!(
        reason(r#"{"id":"1","method":"send","params":{"recipient":"Z3JvdXA=","message":"Hi"}}"#),
        Reason::UnservedTarget("recipient")
    );
    assert_eq!(
        reason(r#"{"id":"1","method":"send","params":{"groupId":"+31611111111","message":"Hi"}}"#),
        Reason::UnservedTarget("groupId")
    );
}

/// `signal-cli` reads a target under names other than the two checked, so any
/// parameter that is not listed is refused, whatever it holds.
#[test]
fn a_parameter_that_is_not_listed_is_refused() {
    for name in [
        "groupIds",
        "group-id",
        "group-ids",
        "recipients",
        "username",
        "noteToSelf",
        "account",
        "attachment",
    ] {
        let line = format!(
            r#"{{"id":"1","method":"send","params":{{"groupId":"Z3JvdXA=","{name}":"x","message":"Hi"}}}}"#
        );

        assert_eq!(
            reason(&line),
            Reason::UnknownParameter(name.to_owned()),
            "{name}"
        );
    }
}

#[test]
fn a_method_that_is_not_listed_is_refused() {
    for method in [
        "listGroups",
        "subscribeReceive",
        "sendReaction",
        "updateGroup",
    ] {
        let line = format!(r#"{{"id":"1","method":"{method}","params":{{}}}}"#);

        assert_eq!(reason(&line), Reason::UnknownMethod, "{method}");
    }
    assert_eq!(reason(r#"{"id":"1"}"#), Reason::UnknownMethod);
}

#[test]
fn a_line_that_is_not_one_request_object_is_refused() {
    assert_eq!(reason("not json"), Reason::NotJson);
    assert_eq!(
        reason(r#"[{"id":"1","method":"send","params":{"groupId":"Z3JvdXA="}}]"#),
        Reason::NotRequest
    );
    assert_eq!(
        reason(r#"{"id":"1","method":"send","params":{"groupId":"Z3JvdXA="},"extra":1}"#),
        Reason::NotRequest
    );
    assert_eq!(
        reason(r#"{"id":"1","method":"send","params":["Z3JvdXA="]}"#),
        Reason::ParamsNotObject
    );
}

#[test]
fn a_request_needs_a_target_of_the_right_shape() {
    assert_eq!(
        reason(r#"{"id":"1","method":"send","params":{"message":"Hi"}}"#),
        Reason::NoTarget
    );
    assert_eq!(
        reason(r#"{"id":"1","method":"send","params":{"recipient":[],"message":"Hi"}}"#),
        Reason::NoTarget
    );
    assert_eq!(
        reason(r#"{"id":"1","method":"send","params":{"groupId":{"id":"Z3JvdXA="}}}"#),
        Reason::InvalidTarget("groupId")
    );
    assert_eq!(
        reason(r#"{"id":"1","method":"send","params":{"recipient":[31611111111]}}"#),
        Reason::InvalidTarget("recipient")
    );
}

#[test]
fn a_refusal_answers_with_the_requests_id() {
    let refusal =
        refused(r#"{"jsonrpc":"2.0","id":"9","method":"send","params":{"groupId":"b3RoZXI="}}"#);

    assert_eq!(
        serde_json::from_str::<Value>(&refusal.reply()).unwrap(),
        json!({
            "jsonrpc": "2.0",
            "id": "9",
            "error": {
                "code": -32602,
                "message": "signal-filter refused the request: a `groupId` is not a served chat"
            }
        })
    );
    assert_eq!(
        serde_json::from_str::<Value>(&refused("not json").reply()).unwrap(),
        json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": {
                "code": -32700,
                "message": "signal-filter refused the request: the line is not JSON"
            }
        })
    );
    assert_eq!(
        serde_json::from_str::<Value>(&refused(r#"{"id":1,"method":"listGroups"}"#).reply())
            .unwrap()["error"],
        json!({
            "code": -32601,
            "message": "signal-filter refused the request: the method is not one signal-filter \
                        forwards: `send`, `sendTyping`"
        })
    );
}

/// The log line names a known method and the kind of problem, never a target or
/// a parameter the request chose.
#[test]
fn a_refusal_is_noted_without_what_the_request_carried() {
    assert_eq!(
        refused(r#"{"id":"1","method":"send","params":{"groupId":"b3RoZXI=","message":"Hi"}}"#)
            .note(),
        "signal-filter: refused a `send` request: a target is not a served chat"
    );
    assert_eq!(
        refused(r#"{"id":"1","method":"send","params":{"+31699999999":"x"}}"#).note(),
        "signal-filter: refused a `send` request: it has a parameter signal-filter does not \
         forward"
    );
    assert_eq!(
        refused(r#"{"id":"1","method":"+31699999999"}"#).note(),
        "signal-filter: refused a request: its method is not one signal-filter forwards"
    );
}
