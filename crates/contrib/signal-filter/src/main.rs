//! `signal-filter`: run `signal-cli` in JSON-RPC mode for a program, passing it
//! only the chats it serves.
//!
//! The program speaks `signal-cli-jsonrpc(5)` on this process's stdin and
//! stdout.
//! Each request it writes is checked by [`request::check`] and either forwarded
//! to the child or answered with an error; each line the child writes is sorted
//! by [`relay::from_signal`] and either passed on or dropped.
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
    relay::{self, FromSignal, dropped_note},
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

/// How long the child gets to exit once its stdin is closed, before it is
/// killed.
const GRACE: Duration = Duration::from_secs(5);

/// How long the child's output is read, and what it read written to stdout,
/// after the child exits.
const DRAIN: Duration = Duration::from_secs(1);

/// How many lines can wait for stdout before the relays wait in turn.
///
/// A program that stops reading slows `signal-cli` down rather than growing
/// this process's memory.
const OUTPUT_CAPACITY: usize = 64;

/// What a shell adds to the number of the signal that ended a process to make
/// its exit code.
#[cfg(unix)]
const SIGNAL_EXIT_BASE: i32 = 128;

/// Run `signal-cli` in JSON-RPC mode, passing only the chats named here.
///
/// Requests on stdin reach the command only when their method is `send` or
/// `sendTyping`, every parameter is one signal-filter knows, and every target
/// is a served chat; others are answered with a JSON-RPC error.
/// Responses and messages from served chats reach stdout; every other line the
/// command writes is dropped.
#[derive(Debug, Parser)]
#[command(name = "signal-filter", version)]
struct Args {
    /// Serve the group chat with this group ID.
    /// Repeatable.
    #[arg(long = "group", value_name = "ID")]
    groups: Vec<String>,

    /// Serve the direct chat with this account: a phone number or an account
    /// UUID.
    /// Repeatable.
    #[arg(long = "direct", value_name = "ACCOUNT")]
    accounts: Vec<String>,

    /// Where the command saves attachments.
    /// Defaults to `signal-cli`'s: `$XDG_DATA_HOME/signal-cli/attachments`.
    #[arg(long, value_name = "PATH")]
    attachments_dir: Option<String>,

    /// The command to run, such as `signal-cli -a +31600000000 jsonRpc`.
    #[arg(last = true, required = true, value_name = "COMMAND")]
    command: Vec<String>,
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(code) => code,
        Err((code, message)) => {
            note(&format!("signal-filter: {message}"));
            ExitCode::from(code)
        }
    }
}

/// Run the command for `args`, returning its exit code, or the exit code and
/// message to fail with.
fn run(args: Args) -> Result<ExitCode, (u8, String)> {
    let blank = |values: &[String]| values.iter().any(|value| value.trim().is_empty());
    if blank(&args.groups) || blank(&args.accounts) {
        return Err((
            2,
            "`--group` and `--direct` take a non-empty value".to_owned(),
        ));
    }
    let served = ServedChats::new(args.groups, args.accounts);
    if served.count() == 0 {
        return Err((
            2,
            "name at least one served chat with `--group` or `--direct`".to_owned(),
        ));
    }
    let attachments = args
        .attachments_dir
        .map(Utf8PathBuf::from)
        .or_else(|| attachments::default_dir(|name| env::var(name).ok()))
        .ok_or((
            2,
            "neither `XDG_DATA_HOME` nor `HOME` is set; name where the command saves attachments \
             with `--attachments-dir`"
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

/// How the relay came to stop.
enum Ended {
    /// The child exited.
    Exited(io::Result<ExitStatus>),

    /// Stdin closed, or the child's stdin did, so no more requests reach it.
    InputClosed,

    /// This process was asked to stop.
    Signalled,
}

/// Run `command`, relay between it and this process until it exits, and return
/// its exit code.
async fn relay(
    command: &[String],
    served: ServedChats,
    attachments: Utf8PathBuf,
) -> Result<ExitCode, (u8, String)> {
    let Some((program, args)) = command.split_first() else {
        return Err((2, "name the command to run after `--`".to_owned()));
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| (1, format!("failed to start `{program}`: {error}")))?;

    // Piped above, so each is there; a `None` would be a bug in that setup.
    let missing = |pipe: &str| (1, format!("`{program}` started without its {pipe}"));
    let to_child = child.stdin.take().ok_or_else(|| missing("stdin"))?;
    let from_child = child.stdout.take().ok_or_else(|| missing("stdout"))?;

    let (out, lines) = mpsc::channel(OUTPUT_CAPACITY);
    let mut writer = tokio::spawn(write_stdout(lines));
    let mut inbound = tokio::spawn(from_signal(
        from_child,
        served.clone(),
        attachments,
        out.clone(),
    ));
    let mut outbound = tokio::spawn(to_signal(to_child, served, out));

    let ended = tokio::select! {
        status = child.wait() => Ended::Exited(status),
        _ = &mut outbound => Ended::InputClosed,
        () = terminated() => Ended::Signalled,
    };
    let status = match ended {
        Ended::Exited(status) => {
            cancel(outbound).await;
            status
        }
        // The outbound task has ended, and dropped the child's stdin with it.
        Ended::InputClosed => stop(&mut child).await,
        Ended::Signalled => {
            cancel(outbound).await;
            stop(&mut child).await
        }
    };

    // Pass on what the child wrote before it exited. A grandchild still holding
    // its stdout open would keep this going, and a program that stops reading
    // would keep the writer waiting, so each is cut off after `DRAIN`.
    if timeout(DRAIN, &mut inbound).await.is_err() {
        inbound.abort();
    }
    if timeout(DRAIN, &mut writer).await.is_err() {
        writer.abort();
    }

    let status = status.map_err(|error| (1, format!("failed to wait for `{program}`: {error}")))?;
    Ok(exit_code(status))
}

/// Abort `task` and wait until it is dropped, along with what it owns.
async fn cancel(task: JoinHandle<()>) {
    task.abort();
    drop(task.await);
}

/// Wait for `child`, whose stdin is closed, to exit, killing it after
/// [`GRACE`].
async fn stop(child: &mut Child) -> io::Result<ExitStatus> {
    if let Ok(status) = timeout(GRACE, child.wait()).await {
        return status;
    }
    // Fails only when the child has exited meanwhile, which `wait` reports.
    drop(child.start_kill());
    child.wait().await
}

/// Resolve when this process receives `SIGTERM` or `SIGINT` (Ctrl-C elsewhere).
///
/// Never resolves when the signals cannot be listened for.
async fn terminated() {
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

/// Forward the requests on stdin that [`request::check`] passes to `to_child`,
/// and answer the others on `out`, until stdin or `to_child` closes.
///
/// Blank lines are skipped.
async fn to_signal(mut to_child: ChildStdin, served: ServedChats, out: mpsc::Sender<String>) {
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
                note(&refusal.note());
                if out.send(refusal.reply()).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// Pass the lines `from_child` writes that [`relay::from_signal`] passes to
/// `out`, removing the files of dropped messages, until `from_child` closes.
///
/// The first time none of a dropped message's files is found, a note says the
/// command may save attachments elsewhere.
async fn from_signal(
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
            FromSignal::Pass => {
                if out.send(line).await.is_err() {
                    return;
                }
            }
            FromSignal::Drop => {}
            FromSignal::Unserved { kind, files } => {
                let found = remove(&files).await;
                note(&dropped_note(kind));
                if found == 0 && !files.is_empty() && !warned {
                    warned = true;
                    note(&format!(
                        "signal-filter: found none of a dropped message's files in {attachments}; \
                         if the command saves attachments elsewhere, pass `--attachments-dir`"
                    ));
                }
            }
        }
    }
}

/// Write each line from `lines` to stdout, until the channel or stdout closes.
async fn write_stdout(mut lines: mpsc::Receiver<String>) {
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.recv().await {
        let written = stdout.write_all(format!("{line}\n").as_bytes()).await;
        if written.is_err() || stdout.flush().await.is_err() {
            return;
        }
    }
}

/// Remove each of `files`, and the [`attachments::preview`] beside it,
/// returning how many of `files` existed.
async fn remove(files: &[Utf8PathBuf]) -> usize {
    let mut found = 0;
    for file in files {
        found += usize::from(remove_file(file).await);
        remove_file(&attachments::preview(file)).await;
    }

    found
}

/// Remove `path`, returning whether it existed.
///
/// A failed removal is noted without the path, which names the attachment.
async fn remove_file(path: &Utf8Path) -> bool {
    match fs::remove_file(path).await {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            note(&format!(
                "signal-filter: failed to remove an attachment of a dropped message: {}",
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

/// The exit code for a child that ended with `status`: its own code, or 128
/// plus the signal that ended it.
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

/// Write `text` as a line on stderr.
fn note(text: &str) {
    drop(writeln!(io::stderr(), "{text}"));
}
