use std::ffi::OsStr;

use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, BufReader};

use super::*;

#[derive(Serialize)]
struct Ping {}

impl rpc::Request for Ping {
    const METHOD: &'static str = "test/ping";

    type Response = Value;
}

#[test]
fn adapter_launcher_uses_the_platform_entry_point() {
    let command = launcher(None);
    #[cfg(windows)]
    {
        assert_eq!(command.as_std().get_program(), "cmd.exe");
        assert_eq!(command.as_std().get_args().collect::<Vec<_>>(), [
            "/D",
            "/C",
            "claude-agent-acp.cmd"
        ]);
    }
    #[cfg(unix)]
    assert_eq!(command.as_std().get_program(), "claude-agent-acp");
}

/// `cmd.exe` starts whether or not the shim exists, so whether the adapter is
/// installed is decided by finding the shim on `PATH`.
#[cfg(windows)]
#[test]
fn the_shim_is_found_only_in_a_path_directory_that_holds_it() {
    let with_shim = camino_tempfile::tempdir().unwrap();
    std::fs::write(with_shim.path().join(SHIM), "").unwrap();
    let without_shim = camino_tempfile::tempdir().unwrap();

    let path = |directories: &[&Utf8Path]| env::join_paths(directories).unwrap();

    assert!(shim_on_path(Some(&path(&[
        without_shim.path(),
        with_shim.path()
    ]))));
    assert!(!shim_on_path(Some(&path(&[without_shim.path()]))));
    assert!(!shim_on_path(None));
}

#[test]
fn named_login_sets_both_configuration_and_credential_locations() {
    let first = launcher(Some(Utf8Path::new("/accounts/sub")));
    let second = launcher(Some(Utf8Path::new("/accounts/sub2")));
    assert_eq!(
        first
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == "CLAUDE_CONFIG_DIR"),
        Some((
            OsStr::new("CLAUDE_CONFIG_DIR"),
            Some(OsStr::new("/accounts/sub"))
        ))
    );
    assert_eq!(
        second
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == "CLAUDE_CONFIG_DIR"),
        Some((
            OsStr::new("CLAUDE_CONFIG_DIR"),
            Some(OsStr::new("/accounts/sub2"))
        ))
    );
    assert_eq!(
        second
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == "CLAUDE_SECURESTORAGE_CONFIG_DIR"),
        Some((
            OsStr::new("CLAUDE_SECURESTORAGE_CONFIG_DIR"),
            Some(OsStr::new("/accounts/sub2"))
        ))
    );
}

#[test]
fn unnamed_login_preserves_inherited_configuration_and_credential_locations() {
    let command = launcher(None);
    assert_eq!(
        command
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == "CLAUDE_CONFIG_DIR"),
        None
    );
    assert_eq!(
        command
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == "CLAUDE_SECURESTORAGE_CONFIG_DIR"),
        None
    );
    assert_eq!(login_environment(None), BTreeMap::new());
}

#[tokio::test]
async fn process_failure_retains_stderr() {
    #[cfg(unix)]
    let mut command = Command::new("sh");
    #[cfg(unix)]
    command.args(["-c", "read request; printf fixture-error >&2; exit 7"]);
    #[cfg(windows)]
    let mut command = Command::new("cmd.exe");
    #[cfg(windows)]
    command.args([
        "/D",
        "/C",
        "set /P request= & echo fixture-error >&2 & exit /B 7",
    ]);
    // The adapter exits without answering the request, so `run` reports the
    // non-zero exit status.
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        run(
            command,
            Tap::none(),
            Box::new(|_| Box::pin(async { Ok(Value::Null) })),
            |peer| async move { peer.request(Ping {}).await.map(drop) },
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    // Shell line endings differ by OS.
    let detail = error.data.unwrap();
    assert_eq!(detail["cause"]["exit_code"], 7);
    assert_eq!(detail["stderr"].as_str().unwrap().trim(), "fixture-error");
}

/// `cat >/dev/null` blocks until JP closes the adapter's stdin after
/// `foreground` completes, so the non-zero exit happens after the request has
/// already succeeded.
#[cfg(unix)]
#[tokio::test]
async fn an_exit_after_the_answered_sequence_is_not_a_failure() {
    let mut command = Command::new("sh");
    command.args([
        "-c",
        r#"read request; printf '{"jsonrpc":"2.0","id":1,"result":{}}\n'; cat >/dev/null; printf late-write-failed >&2; exit 1"#,
    ]);
    tokio::time::timeout(
        Duration::from_secs(5),
        run(
            command,
            Tap::none(),
            Box::new(|_| Box::pin(async { Ok(Value::Null) })),
            |peer| async move { peer.request(Ping {}).await.map(drop) },
        ),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn dropping_the_process_closes_its_open_output_pipe() {
    #[cfg(unix)]
    let mut command = Command::new("sh");
    #[cfg(unix)]
    command.args(["-c", "sh -c 'echo ready; exec sleep 60' & wait"]);
    #[cfg(windows)]
    let mut command = Command::new("cmd.exe");
    #[cfg(windows)]
    command.args(["/D", "/C", "echo ready & set /P pending="]);
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = spawn(command).unwrap();
    let stdin = child.stdin().take().unwrap();
    let mut stdout = BufReader::new(child.stdout().take().unwrap());
    let mut ready = String::new();
    tokio::time::timeout(Duration::from_secs(5), stdout.read_line(&mut ready))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ready.trim(), "ready");
    assert!(child.try_wait().unwrap().is_none());
    drop(child);
    let mut rest = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stdout.read_to_end(&mut rest))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rest, b"");
    // Retain stdin until after EOF so closing it cannot make the fixture exit.
    drop(stdin);
}

#[tokio::test]
async fn stderr_capture_drains_but_keeps_only_the_tail() {
    let input = vec![b'x'; 70000];
    let output = stderr_tail(input.as_slice()).await.unwrap();
    assert_eq!(output, vec![b'x'; 65536]);
}
