use camino_tempfile::Utf8TempDir;
use pretty_assertions::assert_eq;

use super::*;

fn own() -> Vec<String> {
    vec![
        "+31600000000".to_owned(),
        "44444444-4444-4444-8444-444444444444".to_owned(),
    ]
}

fn account() -> Account {
    Account {
        ids: own(),
        attachments: Some("/data/signal-cli/attachments".into()),
    }
}

const SERVED_GROUP: &str = "Z3JvdXA=";

/// Serves the group in [`SERVED_GROUP`], and the direct chats of the senders in
/// the recorded lines below.
fn served() -> Served {
    Served::new([SERVED_GROUP.to_owned()], [
        "11111111-1111-4111-8111-111111111111".to_owned(),
        "33333333-3333-4333-8333-333333333333".to_owned(),
        "u".to_owned(),
    ])
}

fn read(line: &str) -> Line {
    parse(line, &account(), &served())
}

/// Direct message notification in `signal-cli jsonRpc` default receive mode
/// (`signal-cli-jsonrpc(5)`).
const DIRECT: &str = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"source":"+33123456789","sourceNumber":"+33123456789","sourceUuid":"11111111-1111-4111-8111-111111111111","sourceName":"name","sourceDevice":1,"timestamp":1631458508784,"dataMessage":{"timestamp":1631458508784,"message":"What is being worked on?","expiresInSeconds":0,"viewOnce":false,"mentions":[],"attachments":[],"contacts":[]}},"account":"+31600000000"}}"#;

#[test]
fn a_direct_message_is_from_its_sender_in_a_chat_of_their_own() {
    assert_eq!(
        read(DIRECT),
        Line::Message(Inbound {
            chat: Chat::Direct("11111111-1111-4111-8111-111111111111".to_owned()),
            sender: vec![
                "11111111-1111-4111-8111-111111111111".to_owned(),
                "+33123456789".to_owned()
            ],
            name: Some("name".to_owned()),
            addressed: false,
            text: "What is being worked on?".to_owned(),
            attachments: vec![],
        })
    );
}

#[test]
fn a_group_message_in_subscription_mode_is_in_the_group() {
    let line = r#"{"jsonrpc":"2.0","method":"receive","params":{"subscription":0,"result":{"envelope":{"sourceUuid":"22222222-2222-4222-8222-222222222222","sourceNumber":null,"dataMessage":{"message":"See attached","attachments":[{"contentType":"image/png"}],"groupInfo":{"groupId":"Z3JvdXA=","type":"DELIVER"}}},"account":"+31600000000"}}}"#;

    assert_eq!(
        read(line),
        Line::Message(Inbound {
            chat: Chat::Group("Z3JvdXA=".to_owned()),
            sender: vec!["22222222-2222-4222-8222-222222222222".to_owned()],
            name: None,
            addressed: false,
            text: "See attached".to_owned(),
            attachments: vec![Attachment {
                content_type: "image/png".to_owned(),
                name: None,
                path: None,
            }],
        })
    );
}

/// Real `signal-cli` 0.14.9 envelope (with anonymized IDs) from a sender with
/// phone-number privacy enabled (`sourceNumber: null`).
#[test]
fn a_sender_with_a_hidden_number_is_named_by_account_id() {
    let line = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"source":"33333333-3333-4333-8333-333333333333","sourceNumber":null,"sourceUuid":"33333333-3333-4333-8333-333333333333","sourceName":"Ada Client","sourceDevice":1,"timestamp":1794057460077,"serverReceivedTimestamp":1794057460167,"serverDeliveredTimestamp":1794057503074,"dataMessage":{"timestamp":1794057460077,"message":"ping","expiresInSeconds":0,"isExpirationUpdate":false,"viewOnce":false,"isEndSession":false,"isProfileKeyUpdate":false,"hasProfileKey":true}},"account":"+31600000000"}}"#;

    assert_eq!(
        read(line),
        Line::Message(Inbound {
            chat: Chat::Direct("33333333-3333-4333-8333-333333333333".to_owned()),
            sender: vec!["33333333-3333-4333-8333-333333333333".to_owned()],
            name: Some("Ada Client".to_owned()),
            addressed: false,
            text: "ping".to_owned(),
            attachments: vec![],
        })
    );
}

#[test]
fn an_attachment_is_where_signal_cli_saved_it() {
    let line = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"33333333-3333-4333-8333-333333333333","dataMessage":{"message":null,"attachments":[{"contentType":"image/png","filename":"crash.png","id":"Xd9f-2a_k.png","size":2048}]}},"account":"+31600000000"}}"#;

    let Line::Message(message) = read(line) else {
        panic!("not a message: {:?}", read(line));
    };

    assert_eq!(message.attachments, vec![Attachment {
        content_type: "image/png".to_owned(),
        name: Some("crash.png".to_owned()),
        path: Some("/data/signal-cli/attachments/Xd9f-2a_k.png".into()),
    }]);
}

/// A received line from a served direct chat with one attachment saved as `id`.
fn attachment_line(id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": "receive",
        "params": { "envelope": {
            "sourceUuid": "u",
            "dataMessage": { "attachments": [{ "contentType": "image/png", "id": id }] }
        } }
    })
    .to_string()
}

fn attachment_path_of(id: &str) -> Option<Utf8PathBuf> {
    let line = attachment_line(id);
    let Line::Message(message) = read(&line) else {
        panic!("not a message: {:?}", read(&line));
    };

    message.attachments[0].path.clone()
}

#[test]
fn an_attachment_id_that_is_not_a_file_name_gets_no_path() {
    for id in [
        "../../.ssh/id_ed25519",
        ".hidden",
        "..",
        "a/b.png",
        "a\\b.png",
        "a\0b.png",
    ] {
        assert_eq!(attachment_path_of(id), None, "{id:?}");
    }
}

/// `signal-cli` appends the sent file's extension as it was sent, so a saved
/// file name can hold spaces and any letters.
#[test]
fn an_attachment_id_with_any_extension_gets_a_path() {
    for id in ["Xd9f.Q3 salary", "Xd9f.写真", "Xd9f.résumé"] {
        assert_eq!(
            attachment_path_of(id),
            Some(Utf8PathBuf::from("/data/signal-cli/attachments").join(id)),
            "{id:?}"
        );
    }
}

#[test]
fn a_group_invitation_is_ignored() {
    let line = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"source":"33333333-3333-4333-8333-333333333333","sourceNumber":null,"sourceUuid":"33333333-3333-4333-8333-333333333333","sourceName":"Ada Client","sourceDevice":1,"timestamp":1794057277801,"dataMessage":{"timestamp":1794057277801,"message":null,"expiresInSeconds":0,"hasProfileKey":true,"groupInfo":{"groupId":"Z3JvdXA=","groupName":"Work Log","revision":0,"type":"DELIVER"}}},"account":"+31600000000"}}"#;

    assert_eq!(read(line), Line::Ignored);
}

fn group_message(text: &str, mentions: &str, quote: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"receive","params":{{"envelope":{{"sourceUuid":"33333333-3333-4333-8333-333333333333","sourceNumber":null,"sourceName":"Ada Client","dataMessage":{{"message":{text},"mentions":{mentions}{quote},"groupInfo":{{"groupId":"Z3JvdXA=","type":"DELIVER"}}}}}},"account":"+31600000000"}}}}"#,
        text = serde_json::to_string(text).unwrap(),
    )
}

fn addressed(line: &str) -> (String, bool) {
    match read(line) {
        Line::Message(message) => (message.text, message.addressed),
        other => panic!("expected a message, got {other:?}"),
    }
}

#[test]
fn a_mention_of_the_bridge_addresses_the_message() {
    let by_id = group_message(
        "\u{fffc} what's next?",
        r#"[{"name":"44444444-4444-4444-8444-444444444444","number":null,"uuid":"44444444-4444-4444-8444-444444444444","start":0,"length":1}]"#,
        "",
    );
    assert_eq!(addressed(&by_id), (" what's next?".to_owned(), true));

    let by_number = group_message(
        "so \u{fffc}, what's next?",
        r#"[{"number":"+31600000000","uuid":null,"start":3,"length":1}]"#,
        "",
    );
    assert_eq!(
        addressed(&by_number),
        ("so , what's next?".to_owned(), true)
    );
}

/// Emoji outside the BMP occupy two UTF-16 code units, so mention `start`
/// offsets after an emoji must be indexed in UTF-16 units rather than `char`s.
#[test]
fn a_mention_of_someone_else_is_named_and_not_addressed() {
    let line = group_message(
        "\u{1f389} \u{fffc} and \u{fffc}: done?",
        r#"[{"number":"+31622222222","uuid":"55555555-5555-4555-8555-555555555555","start":3,"length":1},{"number":null,"uuid":"66666666-6666-4666-8666-666666666666","start":9,"length":1}]"#,
        "",
    );

    assert_eq!(
        addressed(&line),
        (
            "\u{1f389} @+31622222222 and @someone: done?".to_owned(),
            false
        )
    );
}

#[test]
fn a_reply_to_the_bridge_addresses_the_message() {
    let to_bridge = group_message(
        "And the one after?",
        "[]",
        r#","quote":{"id":1,"authorNumber":null,"authorUuid":"44444444-4444-4444-8444-444444444444","text":"T-1"}"#,
    );
    assert_eq!(
        addressed(&to_bridge),
        ("And the one after?".to_owned(), true)
    );

    let to_someone = group_message(
        "Agreed",
        "[]",
        r#","quote":{"id":1,"authorNumber":null,"authorUuid":"55555555-5555-4555-8555-555555555555","text":"Lunch?"}"#,
    );
    assert_eq!(addressed(&to_someone), ("Agreed".to_owned(), false));
}

#[test]
fn everything_but_a_written_message_is_ignored() {
    for line in [
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"u","receiptMessage":{"isRead":true}}}}"#,
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"u","typingMessage":{"action":"STARTED"}}}}"#,
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"u","syncMessage":{"readMessages":[]}}}}"#,
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"u","dataMessage":{"message":null,"reaction":{"emoji":"👍"}}}}}"#,
        r#"{"jsonrpc":"2.0","result":{"timestamp":999},"id":"4"}"#,
        "not json",
    ] {
        assert_eq!(read(line), Line::Ignored, "{line}");
    }
}

/// A group message from someone outside the served set, with an attachment.
const UNSERVED_GROUP: &str = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","sourceNumber":"+31677777777","sourceName":"Eve Outsider","dataMessage":{"message":"Secret plans","attachments":[{"contentType":"application/pdf","filename":"plans.pdf","id":"Ab12-c.pdf"}],"groupInfo":{"groupId":"b3RoZXI=","type":"DELIVER"}}},"account":"+31600000000"}}"#;

/// A direct message from a sender the bridge does not serve.
const UNSERVED_DIRECT: &str = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"source":"+31699999999","sourceNumber":"+31699999999","sourceUuid":"99999999-9999-4999-8999-999999999999","sourceName":"Mallory","dataMessage":{"message":"Private"}},"account":"+31600000000"}}"#;

#[test]
fn a_message_from_an_unserved_chat_is_dropped_with_its_files() {
    assert_eq!(read(UNSERVED_GROUP), Line::Dropped {
        kind: Kind::Group,
        files: vec!["/data/signal-cli/attachments/Ab12-c.pdf".into()],
    });
    assert_eq!(read(UNSERVED_DIRECT), Line::Dropped {
        kind: Kind::Direct,
        files: vec![],
    });
}

/// A link preview's image, a quoted attachment's thumbnail, and a shared
/// contact's avatar are saved like attachments, and removed with them.
#[test]
fn a_dropped_message_names_every_file_saved_for_it() {
    let line = json!({
        "jsonrpc": "2.0",
        "method": "receive",
        "params": { "envelope": {
            "sourceUuid": "77777777-7777-4777-8777-777777777777",
            "dataMessage": {
                "message": "See https://example.com",
                "attachments": [{ "contentType": "image/png", "id": "A1.png" }],
                "previews": [{ "url": "https://example.com", "image": { "id": "P1.jpg" } }],
                "quote": {
                    "id": 1,
                    "attachments": [{ "contentType": "image/jpeg", "thumbnail": { "id": "T1.jpg" } }]
                },
                "contacts": [{ "name": {}, "avatar": { "attachment": { "id": "C1.jpg" } } }],
                "groupInfo": { "groupId": "b3RoZXI=" }
            }
        } }
    })
    .to_string();

    assert_eq!(read(&line), Line::Dropped {
        kind: Kind::Group,
        files: ["A1.png", "P1.jpg", "T1.jpg", "C1.jpg"]
            .map(|id| Utf8PathBuf::from("/data/signal-cli/attachments").join(id))
            .to_vec(),
    });
}

/// An edit in an unserved chat carries its files again, and a message the
/// account sent from another device to an unserved chat had its files saved
/// here too.
#[test]
fn an_edit_or_a_sent_message_in_an_unserved_chat_is_dropped_with_its_files() {
    let edit = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","editMessage":{"targetSentTimestamp":1,"dataMessage":{"message":"Fixed","attachments":[{"contentType":"image/png","id":"E1.png"}],"groupInfo":{"groupId":"b3RoZXI="}}}}}}"#;
    let sent = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"44444444-4444-4444-8444-444444444444","syncMessage":{"sentMessage":{"destinationNumber":"+31699999999","destinationUuid":"99999999-9999-4999-8999-999999999999","message":"Photo","attachments":[{"contentType":"image/jpeg","id":"S1.jpg"}]}}}}}"#;
    let sent_edit = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"44444444-4444-4444-8444-444444444444","syncMessage":{"sentMessage":{"editMessage":{"targetSentTimestamp":1,"dataMessage":{"message":"Photo!","attachments":[{"contentType":"image/jpeg","id":"S2.jpg"}],"groupInfo":{"groupId":"b3RoZXI="}}}}}}}}"#;
    let dir = Utf8PathBuf::from("/data/signal-cli/attachments");

    assert_eq!(read(edit), Line::Dropped {
        kind: Kind::Group,
        files: vec![dir.join("E1.png")],
    });
    assert_eq!(read(sent), Line::Dropped {
        kind: Kind::Direct,
        files: vec![dir.join("S1.jpg")],
    });
    assert_eq!(read(sent_edit), Line::Dropped {
        kind: Kind::Group,
        files: vec![dir.join("S2.jpg")],
    });
}

/// Only new messages become turns: an edit, or a message the account sent from
/// another device, is ignored in a served chat as before.
#[test]
fn an_edit_or_a_sent_message_in_a_served_chat_is_ignored() {
    for line in [
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"u","editMessage":{"targetSentTimestamp":1,"dataMessage":{"message":"Fixed","groupInfo":{"groupId":"Z3JvdXA="}}}}}}"#,
        r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"44444444-4444-4444-8444-444444444444","syncMessage":{"sentMessage":{"destinationUuid":"u","message":"j"}}}}}"#,
    ] {
        assert_eq!(read(line), Line::Ignored, "{line}");
    }
}

#[test]
fn a_direct_chat_served_by_number_is_read() {
    let by_number = Served::new([], ["+33123456789".to_owned()]);

    let Line::Message(message) = parse(DIRECT, &account(), &by_number) else {
        panic!("not a message: {:?}", parse(DIRECT, &account(), &by_number));
    };
    assert_eq!(message.text, "What is being worked on?");
}

#[test]
fn an_ignored_attachment_has_no_path() {
    let account = Account {
        ids: own(),
        attachments: None,
    };
    let line = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"u","dataMessage":{"attachments":[{"contentType":"image/png","id":"Xd9f.png"}]}}}}"#;

    let Line::Message(message) = parse(line, &account, &served()) else {
        panic!("not a message: {:?}", parse(line, &account, &served()));
    };
    assert_eq!(message.attachments[0].path, None);
    assert_eq!(parse(UNSERVED_GROUP, &account, &served()), Line::Dropped {
        kind: Kind::Group,
        files: vec![],
    });
}

/// The reader is where unserved messages stop: nothing reaches the bridge, the
/// files `signal-cli` saved are removed, and the log names only the chat kind.
#[test]
fn the_reader_forwards_only_served_chats_and_logs_nothing_identifying() {
    let dir = Utf8TempDir::new().unwrap();
    for name in ["Ab12-c.pdf", "Ab12-c.pdf.preview", "Xd9f.png"] {
        fs::write(dir.path().join(name), "saved").unwrap();
    }
    let account = Account {
        ids: own(),
        attachments: Some(dir.path().to_owned()),
    };
    let served_attachment = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"u","dataMessage":{"message":"Look","attachments":[{"contentType":"image/png","id":"Xd9f.png"}]}}}}"#;
    let lines = [UNSERVED_GROUP, UNSERVED_DIRECT, served_attachment].join("\n");

    let logged = Arc::new(Mutex::new(vec![]));
    let log: Logger = {
        let logged = Arc::clone(&logged);
        Arc::new(move |level: Level, message: &'static str, data| {
            logged
                .lock()
                .unwrap()
                .push((level, message, Value::Object(data)));
        })
    };
    let (tx, mut rx) = mpsc::channel(8);

    read_messages(lines.as_bytes(), &account, &served(), &tx, &log);
    drop(tx);

    let message = rx.try_recv().unwrap();
    assert_eq!(message.text, "Look");
    assert!(
        rx.try_recv().is_err(),
        "only the served message is forwarded"
    );
    assert_eq!(*logged.lock().unwrap(), vec![
        (
            Level::INFO,
            "Dropped message from unserved chat.",
            json!({ "chat": "group" })
        ),
        (
            Level::INFO,
            "Dropped message from unserved chat.",
            json!({ "chat": "direct" })
        ),
        (Level::ERROR, "signal-cli exited.", json!({})),
    ]);
    assert!(!dir.path().join("Ab12-c.pdf").exists());
    assert!(!dir.path().join("Ab12-c.pdf.preview").exists());
    assert!(dir.path().join("Xd9f.png").exists());
}

/// When none of a dropped message's files is where they are looked for,
/// `signal-cli` likely saves them elsewhere, and the reader says so once.
#[test]
fn missing_files_of_dropped_messages_are_warned_about_once() {
    let dir = Utf8TempDir::new().unwrap();
    let account = Account {
        ids: own(),
        attachments: Some(dir.path().to_owned()),
    };
    let lines = [UNSERVED_GROUP, UNSERVED_GROUP].join("\n");

    let logged = Arc::new(Mutex::new(vec![]));
    let log: Logger = {
        let logged = Arc::clone(&logged);
        Arc::new(move |level: Level, message: &'static str, data| {
            logged
                .lock()
                .unwrap()
                .push((level, message, Value::Object(data)));
        })
    };
    let (tx, _rx) = mpsc::channel(8);

    read_messages(lines.as_bytes(), &account, &served(), &tx, &log);

    let dropped = (
        Level::INFO,
        "Dropped message from unserved chat.",
        json!({ "chat": "group" }),
    );
    assert_eq!(*logged.lock().unwrap(), vec![
        dropped.clone(),
        (
            Level::WARN,
            "Found none of a dropped message's files where signal-cli saves attachments. If \
             signal-cli saves them elsewhere, set `signal.attachments_dir`.",
            json!({ "dir": dir.path().as_str() })
        ),
        dropped,
        (Level::ERROR, "signal-cli exited.", json!({})),
    ]);
}

/// `signal-cli` logs the path of an attachment it fails to save, and the file
/// name carries the sent file's extension.
#[test]
fn an_attachment_path_is_cut_from_signal_cli_stderr() {
    assert_eq!(
        scrub_attachment_paths(
            "WARN  AttachmentHelper - Failed to download attachment preview, ignoring: \
             /home/b/.local/share/signal-cli/attachments/Ab12.Q3 salary.preview.81.tmp (No space \
             left on device)"
        ),
        "WARN  AttachmentHelper - Failed to download attachment preview, ignoring: \
         /home/b/.local/share/signal-cli/attachments/…"
    );
    assert_eq!(
        scrub_attachment_paths("WARN  Manager - User is not registered."),
        "WARN  Manager - User is not registered."
    );
}

#[test]
fn signal_cli_runs_with_a_scrubbed_log_and_optionally_without_attachments() {
    let mut options = SignalOptions {
        account: "+31600000000".to_owned(),
        account_id: None,
        command: "signal-cli".to_owned(),
        attachments_dir: None,
        ignore_attachments: false,
    };

    assert_eq!(args(&options), [
        "--scrub-log",
        "-a",
        "+31600000000",
        "jsonRpc",
        "--ignore-avatars",
        "--ignore-stickers",
        "--ignore-stories",
        "--send-read-receipts",
    ]);

    options.ignore_attachments = true;
    assert_eq!(
        args(&options).last().map(String::as_str),
        Some("--ignore-attachments")
    );
}

#[test]
fn a_failed_request_is_reported() {
    assert_eq!(
        read(r#"{"jsonrpc":"2.0","error":{"code":-1,"message":"Unregistered user"},"id":"7"}"#),
        Line::Failed("Unregistered user".to_owned())
    );
}

/// Compared as parsed JSON: key order depends on whether another crate in the
/// build enables `serde_json`'s `preserve_order`.
#[test]
fn a_send_names_its_recipient_and_carries_the_styles() {
    let parsed = |line: String| serde_json::from_str::<Value>(&line).unwrap();

    assert_eq!(
        parsed(request(
            3,
            "send",
            &send_params(&Chat::Direct("+33123456789".to_owned()), "Filed **T-1**")
        )),
        parsed(
            r#"{"id":"3","jsonrpc":"2.0","method":"send","params":{"message":"Filed T-1","recipient":["+33123456789"],"textStyle":["6:3:BOLD"]}}"#
                .to_owned()
        )
    );
    assert_eq!(
        parsed(request(
            4,
            "send",
            &send_params(&Chat::Group("Z3JvdXA=".to_owned()), "Hi")
        )),
        parsed(
            r#"{"id":"4","jsonrpc":"2.0","method":"send","params":{"groupId":"Z3JvdXA=","message":"Hi"}}"#
                .to_owned()
        )
    );
}
