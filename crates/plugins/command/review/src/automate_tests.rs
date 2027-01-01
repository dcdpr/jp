use std::io::{self, BufReader, Cursor};

use jp_plugin::message::{CreatedResponse, HostToPlugin};
use pretty_assertions::assert_eq;

use super::*;

/// The host's messages, one JSON value a line, as the plugin reads them.
fn lines(messages: &[HostToPlugin]) -> Cursor<Vec<u8>> {
    let mut text = String::new();
    for message in messages {
        text.push_str(&serde_json::to_string(message).unwrap());
        text.push('\n');
    }

    Cursor::new(text.into_bytes())
}

fn created() -> HostToPlugin {
    HostToPlugin::Created(CreatedResponse {
        id: Some("pass".to_owned()),
        conversation: "jp-c17629384710".to_owned(),
    })
}

/// A minute from now: long enough that a wait for it only ends early.
fn in_a_minute() -> DateTime<Utc> {
    Utc::now() + Duration::seconds(60)
}

#[test]
fn a_message_of_whitespace_is_none() {
    assert_eq!(
        Request::new(
            Some("rfd".to_owned()),
            Some(3),
            None,
            Some(" \n".to_owned())
        ),
        Request {
            profile: Some("rfd".to_owned()),
            max_rounds: Some(3),
            escalate: None,
            message: None,
        }
    );
}

#[test]
fn a_wait_ends_at_once_when_the_host_asks_to_stop() {
    let mut inbox = Inbox::new(lines(&[HostToPlugin::Shutdown]));

    assert_eq!(inbox.wait_until(in_a_minute()), Waited::Stopped);
    assert!(inbox.stopped);
}

/// What the host sends during a wait other than `shutdown` answers nothing, so
/// the wait goes on to the `shutdown` after it.
#[test]
fn a_wait_drops_what_else_the_host_sends() {
    let mut inbox = Inbox::new(lines(&[created(), HostToPlugin::Shutdown]));

    assert_eq!(inbox.wait_until(in_a_minute()), Waited::Stopped);
}

#[test]
fn a_wait_ends_when_the_host_goes_away() {
    let mut inbox = Inbox::new(lines(&[]));

    let waited = inbox.wait_until(in_a_minute());

    assert!(matches!(waited, Waited::Gone(_)), "{waited:?}");
    assert!(!inbox.stopped);
}

/// A run that is due already is waited for without reading anything.
#[test]
fn a_run_that_is_due_is_not_waited_for() {
    let mut inbox = Inbox::new(lines(&[HostToPlugin::Shutdown]));

    assert_eq!(
        inbox.wait_until(Utc::now() - Duration::seconds(1)),
        Waited::Due
    );
    assert!(!inbox.stopped);
    assert!(!inbox.asked);
}

/// A host that stays silent lets the wait run out, and the message it sends
/// afterwards is the next one read: the read the wait asked for is not asked
/// for twice.
#[test]
fn a_wait_that_runs_out_leaves_the_next_message_to_be_read() {
    let (reader, mut writer) = io::pipe().unwrap();
    let mut inbox = Inbox::new(BufReader::new(reader));

    assert_eq!(
        inbox.wait_until(Utc::now() + Duration::milliseconds(50)),
        Waited::Due
    );
    assert!(inbox.asked);

    writeln!(writer, "{}", serde_json::to_string(&created()).unwrap()).unwrap();
    writeln!(
        writer,
        "{}",
        serde_json::to_string(&HostToPlugin::Shutdown).unwrap()
    )
    .unwrap();

    assert!(matches!(inbox.receive(), Ok(HostToPlugin::Created(_))));
    assert!(!inbox.stopped);
    assert!(matches!(inbox.receive(), Ok(HostToPlugin::Shutdown)));
    assert!(inbox.stopped);

    drop(writer);
    assert!(inbox.receive().is_err());
}
