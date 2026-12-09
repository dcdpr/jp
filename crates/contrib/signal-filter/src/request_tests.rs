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
fn a_send_with_data_uri_attachments_is_forwarded() {
    for line in [
        r#"{"jsonrpc":"2.0","id":"1","method":"send","params":{"groupId":"Z3JvdXA=","message":"Same letter?","attachments":["data:image/jpeg;filename=page%201.jpg;base64,/9j/4AAQ"]}}"#,
        r#"{"jsonrpc":"2.0","id":"2","method":"send","params":{"recipient":"+31611111111","attachments":["data:image/jpeg;base64,QQ==","data:application/pdf;filename=a.pdf;base64,QUI="]}}"#,
        r#"{"jsonrpc":"2.0","id":"3","method":"send","params":{"groupId":"Z3JvdXA=","attachments":["data:image/svg+xml;base64,QUJD"]}}"#,
    ] {
        assert_eq!(check(line, &served()), Ok(()), "{line}");
    }
}

/// File paths would make `signal-cli` read local files, and `signal-cli` 0.14.8
/// and older open unparseable `data:` values as file paths.
#[test]
fn an_attachment_that_is_not_a_base64_data_uri_is_refused() {
    for attachments in [
        // `signal-cli` accepts a single string only under the singular
        // `attachment` alias.
        r#""data:image/jpeg;base64,QQ==""#,
        r#"["/home/user/.ssh/id_ed25519"]"#,
        r#"["page.jpg"]"#,
        r#"["data:image/jpeg;base64,QQ==","page.jpg"]"#,
        r#"["DATA:image/jpeg;base64,QQ=="]"#,
        r#"["data:image/jpeg;BASE64,QQ=="]"#,
        r#"["data:image/jpeg,QQ=="]"#,
        r#"["data:image/jpeg;base64"]"#,
        r#"["data:image/jpeg;base64,"]"#,
        r#"["data:image/jpeg;base64,QQ="]"#,
        r#"["data:image/jpeg;base64,QQ==\n"]"#,
        r#"["data:;base64,QQ=="]"#,
        r#"["data:image;base64,QQ=="]"#,
        r#"["data:image/jpeg;name=a.jpg;base64,QQ=="]"#,
        r#"["data:image/jpeg;filename=;base64,QQ=="]"#,
        r#"["data:image/jpeg;filename=a=b.jpg;base64,QQ=="]"#,
        r#"["data:image/jpeg;filename=a\nb.jpg;base64,QQ=="]"#,
        r#"["data:image/jpeg;filename=a.jpg;filename=b.jpg;base64,QQ=="]"#,
        // `signal-cli` fails to percent-decode these, and 0.14.8 and older then
        // open the whole value as a file path.
        r#"["data:image/jpeg;filename=50%.jpg;base64,QQ=="]"#,
        r#"["data:image/jpeg;filename=a%zz.jpg;base64,QQ=="]"#,
        r#"["data:image/jpeg;filename=a%2;base64,QQ=="]"#,
        "[1]",
        r#"{"uri":"data:image/jpeg;base64,QQ=="}"#,
    ] {
        let line = format!(
            r#"{{"id":"1","method":"send","params":{{"groupId":"Z3JvdXA=","attachments":{attachments}}}}}"#
        );

        assert_eq!(reason(&line), Reason::InvalidAttachment, "{attachments}");
    }
}

#[test]
fn attachments_require_send_and_a_served_target() {
    assert_eq!(
        reason(
            r#"{"id":"1","method":"send","params":{"attachments":["data:image/jpeg;base64,QQ=="]}}"#
        ),
        Reason::NoTarget
    );
    assert_eq!(
        reason(
            r#"{"id":"1","method":"send","params":{"groupId":"b3RoZXI=","attachments":["data:image/jpeg;base64,QQ=="]}}"#
        ),
        Reason::UnservedTarget("groupId")
    );
    assert_eq!(
        reason(
            r#"{"id":"1","method":"sendTyping","params":{"groupId":"Z3JvdXA=","attachments":["data:image/jpeg;base64,QQ=="]}}"#
        ),
        Reason::UnknownParameter("attachments".to_owned())
    );
}

#[test]
fn a_poll_request_to_a_served_chat_is_forwarded() {
    for line in [
        r#"{"jsonrpc":"2.0","id":"1","method":"sendPollCreate","params":{"groupId":"Z3JvdXA=","question":"Same letter?","options":["Yes","No"],"noMulti":true}}"#,
        r#"{"jsonrpc":"2.0","id":"2","method":"sendPollVote","params":{"recipient":"+31611111111","pollAuthor":"+31611111111","pollTimestamp":1794057460077,"options":[0],"voteCount":1}}"#,
        r#"{"jsonrpc":"2.0","id":"3","method":"sendPollTerminate","params":{"groupId":["Z3JvdXA="],"pollTimestamp":1794057460077}}"#,
    ] {
        assert_eq!(check(line, &served()), Ok(()), "{line}");
    }
}

#[test]
fn a_poll_request_to_an_unserved_chat_is_refused() {
    for method in ["sendPollCreate", "sendPollVote", "sendPollTerminate"] {
        let line = format!(r#"{{"id":"1","method":"{method}","params":{{"groupId":"b3RoZXI="}}}}"#);

        assert_eq!(reason(&line), Reason::UnservedTarget("groupId"), "{method}");
    }
    assert_eq!(
        reason(
            r#"{"id":"1","method":"sendPollCreate","params":{"question":"Q","options":["A","B"]}}"#
        ),
        Reason::NoTarget
    );
}

/// Poll methods accept the same target aliases as `send`, and `signal-cli` also
/// accepts the singular `option` alias for `options`.
#[test]
fn a_poll_request_with_a_parameter_that_is_not_listed_is_refused() {
    for (method, name) in [
        ("sendPollCreate", "option"),
        ("sendPollCreate", "noteToSelf"),
        ("sendPollCreate", "username"),
        ("sendPollCreate", "notifySelf"),
        ("sendPollVote", "option"),
        ("sendPollVote", "groupIds"),
        ("sendPollTerminate", "noteToSelf"),
        ("sendPollTerminate", "attachments"),
    ] {
        let line = format!(
            r#"{{"id":"1","method":"{method}","params":{{"groupId":"Z3JvdXA=","{name}":"x"}}}}"#
        );

        assert_eq!(
            reason(&line),
            Reason::UnknownParameter(name.to_owned()),
            "{method} {name}"
        );
    }
}

#[test]
fn a_refusal_answers_with_the_requests_id() {
    let refusal =
        refused(r#"{"jsonrpc":"2.0","id":"9","method":"send","params":{"groupId":"b3RoZXI="}}"#);

    assert_eq!(
        serde_json::from_str::<Value>(&refusal.error_response()).unwrap(),
        json!({
            "jsonrpc": "2.0",
            "id": "9",
            "error": {
                "code": -32602,
                "message": "signal-filter refused the request: `groupId` contains an unserved chat"
            }
        })
    );
    assert_eq!(
        serde_json::from_str::<Value>(&refused("not json").error_response()).unwrap(),
        json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": {
                "code": -32700,
                "message": "signal-filter refused the request: invalid JSON"
            }
        })
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            &refused(r#"{"id":1,"method":"listGroups"}"#).error_response()
        )
        .unwrap()["error"],
        json!({
            "code": -32601,
            "message": "signal-filter refused the request: unsupported method; allowed methods are \
                        `send`, `sendTyping`, `sendPollCreate`, `sendPollVote`, `sendPollTerminate`"
        })
    );
}

/// The stderr log line includes only allowlisted method names and reason
/// summaries, never request-supplied target IDs or parameter names.
#[test]
fn refusal_log_omits_request_values() {
    assert_eq!(
        refused(r#"{"id":"1","method":"send","params":{"groupId":"b3RoZXI=","message":"Hi"}}"#)
            .log_line(),
        "signal-filter: refused `send` request: target is not a served chat"
    );
    assert_eq!(
        refused(r#"{"id":"1","method":"send","params":{"+31699999999":"x"}}"#).log_line(),
        "signal-filter: refused `send` request: unsupported parameter"
    );
    assert_eq!(
        refused(r#"{"id":"1","method":"+31699999999"}"#).log_line(),
        "signal-filter: refused request: unsupported method"
    );
}

/// Neither the log line nor the error response echoes the attachment value,
/// which may be a file path or private file contents.
#[test]
fn an_attachment_refusal_omits_the_attachment() {
    let refusal = refused(
        r#"{"id":"7","method":"send","params":{"groupId":"Z3JvdXA=","attachments":["/home/user/letter.pdf"]}}"#,
    );

    assert_eq!(
        refusal.log_line(),
        "signal-filter: refused `send` request: attachment must be a base64 data URI"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&refusal.error_response()).unwrap(),
        json!({
            "jsonrpc": "2.0",
            "id": "7",
            "error": {
                "code": -32602,
                "message": "signal-filter refused the request: `attachments` must be an array of \
                            `data:<type>/<subtype>[;filename=<name>];base64,<data>` URIs"
            }
        })
    );
}
