//! Integration tests for the `signal-filter` binary using `sh` scripts to
//! simulate `signal-cli`.
#![cfg(unix)]
#![expect(
    clippy::tests_outside_test_module,
    reason = "integration tests need no cfg(test) module: rust-lang/rust-clippy#11024"
)]

use std::{
    fs,
    io::{BufRead as _, BufReader, Write as _},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use camino::Utf8Path;
use camino_tempfile::Utf8TempDir;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

const FILTER: &str = env!("CARGO_BIN_EXE_signal-filter");

/// Upper bound for any test run before treating it as hung.
const TEST_TIMEOUT: Duration = Duration::from_secs(10);

const SERVED_GROUP: &str = "Z3JvdXA=";

/// What the stand-in `signal-cli` writes: a response, a message from the served
/// group, one from another group with an attachment, one from a direct chat
/// that is not served, a receipt, and a line that is not JSON.
const FROM_SIGNAL: [&str; 6] = [
    r#"{"jsonrpc":"2.0","result":{"timestamp":999},"id":"1"}"#,
    r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"77777777-7777-4777-8777-777777777777","dataMessage":{"message":"For us","groupInfo":{"groupId":"Z3JvdXA="}}}}}"#,
    r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceUuid":"88888888-8888-4888-8888-888888888888","sourceName":"Eve Outsider","dataMessage":{"message":"Secret plans","attachments":[{"contentType":"application/pdf","filename":"plans.pdf","id":"Ab12-c.pdf"}],"groupInfo":{"groupId":"b3RoZXI="}}}}}"#,
    r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceNumber":"+31699999999","sourceName":"Mallory","dataMessage":{"message":"Private"}}}}"#,
    r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"sourceNumber":"+31699999999","receiptMessage":{"isRead":true}}}}"#,
    "signal-cli is starting",
];

/// Run `signal-filter` serving [`SERVED_GROUP`] around `script`, with `stdin`
/// written to it and then closed.
fn run_filter(script: &str, attachments: &Utf8Path, stdin: &str) -> Output {
    let mut child = Command::new(FILTER)
        .args([
            "--group",
            SERVED_GROUP,
            "--attachments-dir",
            attachments.as_str(),
        ])
        .args(["--", "sh", "-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();

    child.wait_with_output().unwrap()
}

/// Each line of `bytes` as JSON, sorted.
///
/// Compared as JSON because the key order `serde_json` writes depends on
/// whether another crate in the build enables its `preserve_order` feature.
fn sorted_json(bytes: &[u8]) -> Vec<Value> {
    let mut values: Vec<Value> = String::from_utf8_lossy(bytes)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    values.sort_by_key(Value::to_string);
    values
}

fn sorted_lines(bytes: &[u8]) -> Vec<String> {
    let mut lines: Vec<String> = String::from_utf8_lossy(bytes)
        .lines()
        .map(ToOwned::to_owned)
        .collect();
    lines.sort();
    lines
}

/// The stand-in writes its lines, then reads what the filter forwards until its
/// stdin closes.
/// Both relays run at once, so lines are compared sorted.
#[test]
fn only_served_chats_pass_either_way() {
    let dir = Utf8TempDir::new().unwrap();
    fs::write(dir.path().join("Ab12-c.pdf"), "saved").unwrap();
    fs::write(dir.path().join("Ab12-c.pdf.preview"), "saved").unwrap();
    let lines = dir.path().join("lines.jsonl");
    fs::write(&lines, FROM_SIGNAL.join("\n") + "\n").unwrap();
    let forwarded = dir.path().join("forwarded.jsonl");
    let script = format!("cat '{lines}'; exec cat > '{forwarded}'");

    let requests = [
        r#"{"jsonrpc":"2.0","id":"1","method":"send","params":{"groupId":"Z3JvdXA=","message":"Hi"}}"#,
        r#"{"jsonrpc":"2.0","id":"2","method":"send","params":{"groupId":"b3RoZXI=","message":"Hi"}}"#,
        r#"{"jsonrpc":"2.0","id":"3","method":"send","params":{"groupIds":["b3RoZXI="],"message":"Hi"}}"#,
        r#"{"jsonrpc":"2.0","id":"4","method":"listGroups"}"#,
        "",
        "not json",
    ];
    let output = run_filter(&script, dir.path(), &(requests.join("\n") + "\n"));

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        fs::read_to_string(&forwarded).unwrap(),
        format!("{}\n", requests[0])
    );
    let refused = |id: Value, code: i64, detail: &str| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": format!("signal-filter refused the request: {detail}") }
        })
    };
    let mut expected = vec![
        serde_json::from_str(FROM_SIGNAL[0]).unwrap(),
        serde_json::from_str(FROM_SIGNAL[1]).unwrap(),
        refused(json!("2"), -32602, "`groupId` contains an unserved chat"),
        refused(
            json!("3"),
            -32602,
            "unsupported parameter `groupIds` for `send`",
        ),
        refused(
            json!("4"),
            -32601,
            "unsupported method; allowed methods are `send`, `sendTyping`, `sendPollCreate`, \
             `sendPollVote`, `sendPollTerminate`",
        ),
        refused(Value::Null, -32700, "invalid JSON"),
    ];
    expected.sort_by_key(Value::to_string);
    assert_eq!(sorted_json(&output.stdout), expected);
    // Stderr logs dropped messages and refused requests without exposing chat
    // IDs, senders, or message text.
    assert_eq!(
        sorted_lines(&output.stderr),
        sorted_lines(
            b"signal-filter: dropped a message from an unserved group chat\n\
          signal-filter: dropped a message from an unserved direct chat\n\
          signal-filter: refused `send` request: target is not a served chat\n\
          signal-filter: refused `send` request: unsupported parameter\n\
          signal-filter: refused request: unsupported method\n\
          signal-filter: refused request: invalid JSON\n"
        )
    );
    assert!(!dir.path().join("Ab12-c.pdf").exists());
    assert!(!dir.path().join("Ab12-c.pdf.preview").exists());
}

/// A `send` request with a base64 attachment produces a long JSON-RPC line,
/// which `signal-filter` forwards without truncation.
#[test]
fn a_send_with_a_large_attachment_is_forwarded_whole() {
    let dir = Utf8TempDir::new().unwrap();
    let forwarded = dir.path().join("forwarded.jsonl");
    let request = format!(
        r#"{{"jsonrpc":"2.0","id":"1","method":"send","params":{{"groupId":"Z3JvdXA=","message":"Same letter?","attachments":["data:image/jpeg;filename=page.jpg;base64,{}"]}}}}"#,
        "QUJD".repeat(256 * 1024)
    );
    assert!(request.len() > 1024 * 1024);

    let output = run_filter(
        &format!("exec cat > '{forwarded}'"),
        dir.path(),
        &format!("{request}\n"),
    );

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(
        fs::read_to_string(&forwarded).unwrap() == format!("{request}\n"),
        "the forwarded line differs from the request"
    );
}

/// When none of a dropped message's files is where the filter looks,
/// `signal-cli` likely saves them elsewhere, and the filter says so once.
#[test]
fn missing_files_of_dropped_messages_are_noted_once() {
    let dir = Utf8TempDir::new().unwrap();
    let lines = dir.path().join("lines.jsonl");
    fs::write(&lines, [FROM_SIGNAL[2], FROM_SIGNAL[2]].join("\n") + "\n").unwrap();

    let output = run_filter(&format!("cat '{lines}'"), dir.path(), "");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "signal-filter: dropped a message from an unserved group chat\nsignal-filter: none of \
             the dropped message's attachments were found in {}; if the command saves attachments \
             elsewhere, pass `--attachments-dir`\nsignal-filter: dropped a message from an \
             unserved group chat\n",
            dir.path()
        )
    );
}

/// A program that stops reading cannot keep the filter alive after the command
/// exits.
///
/// The stand-in exits at once, leaving a background `cat` to write more than
/// the filter's stdout can hold; the test never reads that stdout and keeps the
/// filter's stdin open, so only the filter giving up on its output ends it.
#[test]
fn a_program_that_stops_reading_does_not_keep_the_filter_running() {
    let dir = Utf8TempDir::new().unwrap();
    let lines = dir.path().join("lines.jsonl");
    fs::write(&lines, format!("{}\n", FROM_SIGNAL[0]).repeat(20_000)).unwrap();
    let mut child = Command::new(FILTER)
        .args([
            "--group",
            SERVED_GROUP,
            "--attachments-dir",
            dir.path().as_str(),
        ])
        .args(["--", "sh", "-c", &format!("cat '{lines}' & exit 5")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _stdin = child.stdin.take().unwrap();
    let _stdout = child.stdout.take().unwrap();

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > TEST_TIMEOUT {
            drop(child.kill());
            panic!("the filter did not stop");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(5));
}

#[test]
fn the_filter_exits_with_the_commands_status() {
    let dir = Utf8TempDir::new().unwrap();

    let output = run_filter("exit 3", dir.path(), "");

    assert_eq!(output.status.code(), Some(3));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn a_filter_serving_no_chat_does_not_start() {
    let output = Command::new(FILTER)
        .args(["--", "sh", "-c", "echo started >&2"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "signal-filter: specify at least one served chat with `--group` or `--direct`\n"
    );
}

/// A terminated filter closes the command's stdin and waits for it to exit.
///
/// The stand-in writes a response first: the filter relays it only once it is
/// listening for signals, so `SIGTERM` is sent after that line arrives.
/// The stand-in then waits on stdin, which the test keeps open, so only the
/// filter closing it ends the run.
#[test]
fn a_terminated_filter_stops_the_command_and_waits_for_it() {
    let dir = Utf8TempDir::new().unwrap();
    let stopped = dir.path().join("stopped");
    let script = format!(
        "echo '{}'; cat > /dev/null; echo done > '{stopped}'; exit 4",
        FROM_SIGNAL[0]
    );
    let mut child = Command::new(FILTER)
        .args([
            "--group",
            SERVED_GROUP,
            "--attachments-dir",
            dir.path().as_str(),
        ])
        .args(["--", "sh", "-c", &script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut first = String::new();
    stdout.read_line(&mut first).unwrap();
    assert_eq!(first.trim_end(), FROM_SIGNAL[0]);

    let killed = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(started.elapsed() < TEST_TIMEOUT, "the filter did not stop");
        thread::sleep(Duration::from_millis(10));
    };
    // Exit 4 is the stand-in's, reached only after its stdin closed; a filter
    // killed by the signal would report no code.
    assert_eq!(status.code(), Some(4));
    assert_eq!(fs::read_to_string(&stopped).unwrap(), "done\n");
}
