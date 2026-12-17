//! `signal-filter`: wraps `signal-cli` in JSON-RPC mode, forwarding only
//! configured chats.
//!
//! The parent program speaks `signal-cli-jsonrpc(5)` on this process's stdin
//! and stdout.
//! Each outbound request is validated by [`request::check`] and either
//! forwarded to the child or answered with a JSON-RPC error; each inbound line
//! from the child is classified by [`relay::from_signal`] and either forwarded
//! or dropped.
//! The child's stderr is inherited.

use std::{
    env,
    io::{self, Write as _},
    process::{ExitCode, ExitStatus, Stdio},
    time::Duration,
};

use camino::{Utf8Path, Utf8PathBuf};
use clap::Parser;
use signal_filter::{
    ServedChats, attachments,
    relay::{self, InboundAction, dropped_log_line},
    request,
};
use tokio::{
    fs,
    io::{AsyncBufRead, AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};

/// Grace period for the child process to exit after its stdin closes before
/// sending SIGKILL.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// Maximum time to drain remaining child stdout and flush pending output lines
/// after the child exits.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

/// Maximum number of outbound lines buffered for stdout before relays apply
/// backpressure.
///
/// Prevents a stalled reader from growing memory unboundedly.
const OUTPUT_CAPACITY: usize = 64;

/// Exit code offset added to a terminating signal number on Unix.
#[cfg(unix)]
const SIGNAL_EXIT_BASE: i32 = 128;

/// Run `signal-cli` in JSON-RPC mode, forwarding only configured chats.
///
/// Outbound requests on stdin are forwarded only when the method is `send`,
/// `sendTyping`, `sendPollCreate`, `sendPollVote`, or `sendPollTerminate`,
/// every parameter is allowed, and every target is a served chat; all other
/// requests receive a JSON-RPC error response.
/// Inbound responses and messages from served chats are forwarded to stdout;
/// every other line from the command is dropped.
#[derive(Debug, Parser)]
#[command(name = "signal-filter", version)]
struct Args {
    /// Serve the group chat with this group ID.
    /// Repeatable.
    #[arg(long = "group", value_name = "ID")]
    groups: Vec<String>,

    /// Serve the direct chat with this account (phone number or account UUID).
    /// Repeatable.
    #[arg(long = "direct", value_name = "ACCOUNT")]
    accounts: Vec<String>,

    /// Directory where the command saves attachments.
    ///
    /// Defaults to `$XDG_DATA_HOME/signal-cli/attachments` (or
    /// `$HOME/.local/share/signal-cli/attachments`).
    #[arg(long, value_name = "DIR")]
    attachments_dir: Option<String>,

    /// Command to run, such as `signal-cli -a +31600000000 jsonRpc`.
    #[arg(last = true, required = true, value_name = "COMMAND")]
    command: Vec<String>,
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(code) => code,
        Err((code, message)) => {
            log_stderr(&format!("signal-filter: {message}"));
            ExitCode::from(code)
        }
    }
}

/// Validates `args`, runs the child command, and returns its exit code or an
/// `(exit_code, error_message)` pair on startup or runtime failure.
fn run(args: Args) -> Result<ExitCode, (u8, String)> {
    let has_blank = |values: &[String]| values.iter().any(|value| value.trim().is_empty());
    if has_blank(&args.groups) || has_blank(&args.accounts) {
        return Err((
            2,
            "`--group` and `--direct` require non-empty values".to_owned(),
        ));
    }
    let served = ServedChats::new(args.groups, args.accounts);
    if served.count() == 0 {
        return Err((
            2,
            "specify at least one served chat with `--group` or `--direct`".to_owned(),
        ));
    }
    let attachments = args
        .attachments_dir
        .map(Utf8PathBuf::from)
        .or_else(|| attachments::default_dir(|name| env::var(name).ok()))
        .ok_or((
            2,
            "neither `XDG_DATA_HOME` nor `HOME` is set; specify the attachments directory with \
             `--attachments-dir`"
                .to_owned(),
        ))?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| (1, format!("failed to start the async runtime: {error}")))?;
    let code = runtime.block_on(relay(&args.command, served, attachments));

    // The task reading stdin may still be blocked in a read; don't wait for it.
    runtime.shutdown_background();
    code
}

/// Why the relay loop stopped.
enum StopReason {
    /// The child process exited.
    Exited(io::Result<ExitStatus>),

    /// Process stdin or child stdin closed, ending outbound forwarding.
    InputClosed,

    /// Received a termination signal (`SIGTERM` or `SIGINT`).
    Signalled,
}

/// Spawns `command`, relays JSON-RPC traffic until it exits, and returns its
/// exit code.
async fn relay(
    command: &[String],
    served: ServedChats,
    attachments: Utf8PathBuf,
) -> Result<ExitCode, (u8, String)> {
    let Some((program, args)) = command.split_first() else {
        return Err((2, "specify the command to run after `--`".to_owned()));
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| (1, format!("failed to start `{program}`: {error}")))?;

    // Both streams are configured as piped above.
    let missing = |pipe: &str| (1, format!("failed to capture {pipe} of `{program}`"));
    let to_child = child.stdin.take().ok_or_else(|| missing("stdin"))?;
    let from_child = child.stdout.take().ok_or_else(|| missing("stdout"))?;

    let (out, lines) = mpsc::channel(OUTPUT_CAPACITY);
    let mut writer = tokio::spawn(write_stdout(lines));
    let mut inbound = tokio::spawn(relay_from_signal(
        from_child,
        served.clone(),
        attachments,
        out.clone(),
    ));
    let mut outbound = tokio::spawn(relay_requests(to_child, served, out));

    let ended = tokio::select! {
        status = child.wait() => StopReason::Exited(status),
        _ = &mut outbound => StopReason::InputClosed,
        () = wait_for_signal() => StopReason::Signalled,
    };
    let status = match ended {
        StopReason::Exited(status) => {
            cancel(outbound).await;
            status
        }
        // The outbound task has ended, and dropped the child's stdin with it.
        StopReason::InputClosed => stop(&mut child).await,
        StopReason::Signalled => {
            cancel(outbound).await;
            stop(&mut child).await
        }
    };

    // Drain remaining output after the child exits. Timeout bounds prevent a
    // grandchild holding stdout open or a stalled reader from blocking exit
    // indefinitely.
    if timeout(DRAIN_TIMEOUT, &mut inbound).await.is_err() {
        inbound.abort();
    }
    if timeout(DRAIN_TIMEOUT, &mut writer).await.is_err() {
        writer.abort();
    }

    let status = status.map_err(|error| (1, format!("failed to wait for `{program}`: {error}")))?;
    Ok(exit_code(status))
}

/// Aborts `task` and waits for it to drop its owned resources (such as child
/// stdin).
async fn cancel(task: JoinHandle<()>) {
    task.abort();
    drop(task.await);
}

/// Waits for `child` to exit after its stdin closes, sending SIGKILL after
/// [`SHUTDOWN_GRACE`].
async fn stop(child: &mut Child) -> io::Result<ExitStatus> {
    if let Ok(status) = timeout(SHUTDOWN_GRACE, child.wait()).await {
        return status;
    }
    // Fails only if the child already exited, which `wait` below reports.
    drop(child.start_kill());
    child.wait().await
}

/// Resolves when this process receives `SIGTERM` or `SIGINT` (Ctrl-C on
/// non-Unix).
///
/// Stays pending if signal handlers cannot be registered.
async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let (Ok(mut term), Ok(mut interrupt)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = interrupt.recv() => {}
        }
    }

    #[cfg(not(unix))]
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Forwards valid requests from stdin to `to_child` and sends JSON-RPC error
/// responses for refused requests to `out`, until stdin or `to_child` closes.
///
/// Blank lines are skipped.
async fn relay_requests(mut to_child: ChildStdin, served: ServedChats, out: mpsc::Sender<String>) {
    let mut stdin = BufReader::new(tokio::io::stdin());
    loop {
        let line = match read_line(&mut stdin).await {
            Line::End => return,
            Line::Text(line) if line.trim().is_empty() => continue,
            Line::Text(line) => line,
            Line::NotText => String::new(),
        };

        match request::check(&line, &served) {
            Ok(()) => {
                let written = to_child.write_all(format!("{line}\n").as_bytes()).await;
                if written.is_err() || to_child.flush().await.is_err() {
                    return;
                }
            }
            Err(refusal) => {
                log_stderr(&refusal.log_line());
                if out.send(refusal.error_response()).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// Forwards allowed lines from `from_child` to `out` and deletes attachments
/// saved for dropped messages, until `from_child` closes.
///
/// The first time none of a dropped message's attachments is found in
/// `attachments`, logs a hint about `--attachments-dir`.
async fn relay_from_signal(
    from_child: ChildStdout,
    served: ServedChats,
    attachments: Utf8PathBuf,
    out: mpsc::Sender<String>,
) {
    let mut from_child = BufReader::new(from_child);
    let mut warned = false;
    loop {
        let line = match read_line(&mut from_child).await {
            Line::End => return,
            Line::NotText => continue,
            Line::Text(line) => line,
        };

        match relay::from_signal(&line, &served, &attachments) {
            InboundAction::Pass => {
                if out.send(line).await.is_err() {
                    return;
                }
            }
            InboundAction::Drop => {}
            InboundAction::Unserved { kind, files } => {
                let existing_count = remove_attachments(&files).await;
                log_stderr(&dropped_log_line(kind));
                if existing_count == 0 && !files.is_empty() && !warned {
                    warned = true;
                    log_stderr(&format!(
                        "signal-filter: none of the dropped message's attachments were found in \
                         {attachments}; if the command saves attachments elsewhere, pass \
                         `--attachments-dir`"
                    ));
                }
            }
        }
    }
}

/// Writes each line from `lines` to stdout until the channel or stdout closes.
async fn write_stdout(mut lines: mpsc::Receiver<String>) {
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.recv().await {
        let written = stdout.write_all(format!("{line}\n").as_bytes()).await;
        if written.is_err() || stdout.flush().await.is_err() {
            return;
        }
    }
}

/// Removes each file in `files` and its paired [`attachments::preview`],
/// returning how many files in `files` existed.
async fn remove_attachments(files: &[Utf8PathBuf]) -> usize {
    let mut existing_count = 0;
    for file in files {
        existing_count += usize::from(remove_file(file).await);
        remove_file(&attachments::preview(file)).await;
    }

    existing_count
}

/// Removes `path`, returning whether it existed.
///
/// Logs removal failures without the path so attachment filenames are not
/// exposed.
async fn remove_file(path: &Utf8Path) -> bool {
    match fs::remove_file(path).await {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            log_stderr(&format!(
                "signal-filter: failed to remove attachment for dropped message: {}",
                error.kind()
            ));
            true
        }
    }
}

/// One line read from a pipe.
enum Line {
    /// A line of UTF-8 text, without its line ending.
    Text(String),

    /// A line that is not UTF-8.
    NotText,

    /// The end of input, or a failed read.
    End,
}

async fn read_line(reader: &mut (impl AsyncBufRead + Unpin)) -> Line {
    let mut bytes = vec![];
    match reader.read_until(b'\n', &mut bytes).await {
        Ok(0) | Err(_) => return Line::End,
        Ok(_) => {}
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }

    String::from_utf8(bytes).map_or(Line::NotText, Line::Text)
}

/// Returns the child's exit code, or `128 + signal` when terminated by a Unix
/// signal.
fn exit_code(status: ExitStatus) -> ExitCode {
    if let Some(code) = status.code() {
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;

        if let Some(signal) = status.signal() {
            return ExitCode::from(u8::try_from(SIGNAL_EXIT_BASE + signal).unwrap_or(1));
        }
    }

    ExitCode::FAILURE
}

/// Writes `text` as a line on stderr.
fn log_stderr(text: &str) {
    drop(writeln!(io::stderr(), "{text}"));
}
