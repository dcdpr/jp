//! ACP process lifecycle using Unix process groups or Windows job objects.

#[cfg(windows)]
use std::ffi::OsStr;
use std::{
    collections::{BTreeMap, VecDeque},
    env, io,
    ops::{Deref, DerefMut},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use camino::Utf8Path;
#[cfg(windows)]
use process_wrap::tokio::JobObject;
#[cfg(unix)]
use process_wrap::tokio::ProcessGroup;
use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use serde_json::json;
use tokio::{
    io::{AsyncRead, AsyncReadExt as _},
    process::Command,
};
use tracing::debug;

use super::{
    Error, removes_variable,
    rpc::{self, Handler, Peer, RpcError, Tap},
};

/// Environment overrides selecting a named Claude Code login.
///
/// An unnamed login produces no overrides, preserving the inherited location.
pub(super) fn login_environment(directory: Option<&Utf8Path>) -> BTreeMap<String, String> {
    let Some(directory) = directory else {
        return BTreeMap::new();
    };
    // A secure-storage override inherited from another account must not win.
    BTreeMap::from([
        ("CLAUDE_CONFIG_DIR".into(), directory.as_str().into()),
        (
            "CLAUDE_SECURESTORAGE_CONFIG_DIR".into(),
            directory.as_str().into(),
        ),
    ])
}

/// The `.cmd` shim npm installs for the adapter on Windows.
#[cfg(windows)]
const SHIM: &str = "claude-agent-acp.cmd";

/// Build the command that runs the adapter with the login in `directory`.
///
/// On Windows, the adapter is an npm `.cmd` shim invoked through `cmd.exe`,
/// which starts even when the shim is missing and exits with an ambiguous
/// status.
/// Checking `PATH` here reports a missing shim as [`Error::NotInstalled`].
/// On other platforms, a missing binary is reported when the command is
/// spawned.
#[cfg_attr(
    not(windows),
    expect(
        clippy::unnecessary_wraps,
        reason = "only the Windows launcher checks for the adapter up front"
    )
)]
pub(super) fn command(directory: Option<&Utf8Path>) -> Result<Command, Error> {
    #[cfg(windows)]
    if !shim_on_path(env::var_os("PATH").as_deref()) {
        return Err(Error::NotInstalled);
    }

    Ok(launcher(directory))
}

/// Return whether any directory in the `PATH`-style list `path` contains
/// [`SHIM`].
#[cfg(windows)]
fn shim_on_path(path: Option<&OsStr>) -> bool {
    path.into_iter()
        .flat_map(env::split_paths)
        .any(|directory| directory.join(SHIM).is_file())
}

/// Build the adapter command without checking whether the adapter is installed.
fn launcher(directory: Option<&Utf8Path>) -> Command {
    #[cfg(windows)]
    let mut command = {
        // No prompt or model data is interpolated here; those values travel
        // over the ACP connection.
        let mut command = Command::new("cmd.exe");
        command.args(["/D", "/C", SHIM]);
        command
    };
    #[cfg(not(windows))]
    let mut command = Command::new("claude-agent-acp");
    for (name, _) in env::vars_os() {
        if name.to_str().is_some_and(removes_variable) {
            command.env_remove(name);
        }
    }
    command.envs(login_environment(directory));
    command
}

pub(super) fn spawn(command: Command) -> io::Result<Child> {
    let mut command = CommandWrap::from(command);
    command.wrap(KillOnDrop);
    #[cfg(unix)]
    command.wrap(ProcessGroup::leader());
    #[cfg(windows)]
    command.wrap(JobObject);
    command.spawn().map(Child)
}

/// Drop uses the wrapper's termination method, not just Tokio's direct-child
/// kill-on-drop flag, so Unix descendants are terminated too.
pub(super) struct Child(Box<dyn ChildWrapper>);

impl Deref for Child {
    type Target = dyn ChildWrapper;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

impl DerefMut for Child {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut()
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if let Err(error) = self.start_kill() {
            debug!(%error, "ACP child cleanup");
        }
    }
}

/// Spawn the adapter and run one ACP connection against its stdio.
///
/// `foreground` drives the request sequence; `handler` answers everything the
/// adapter initiates.
/// The connection ends when `foreground` returns, when the adapter exits, or
/// when either side fails.
/// Once `foreground` returns `Ok(())`, the adapter's exit status is ignored;
/// closing its pipes can cause a late write in the adapter to fail.
///
/// A failure carries the tail of the adapter's stderr, which is usually the
/// only account of why a Node process died.
pub(super) async fn run<F, Fut>(
    command: Command,
    tap: Tap,
    handler: Handler,
    foreground: F,
) -> Result<(), RpcError>
where
    F: FnOnce(Peer) -> Fut,
    Fut: Future<Output = Result<(), RpcError>>,
{
    let mut command = command;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn(command).map_err(RpcError::into_internal_error)?;
    let stdin = child.stdin().take().expect("stdin is piped");
    let stdout = child.stdout().take().expect("stdout is piped");
    let stderr = child.stderr().take().expect("stderr is piped");
    let answered = Arc::new(AtomicBool::new(false));
    let foreground = {
        let answered = answered.clone();
        move |peer| async move {
            let result = foreground(peer).await;
            answered.store(result.is_ok(), Ordering::Relaxed);
            result
        }
    };
    let protocol = rpc::drive(stdin, stdout, tap, handler, foreground);
    tokio::pin!(protocol);
    let completion = async {
        let result = tokio::select! {
            result = &mut protocol => {
                // `rpc::drive` drops the stdio handles before returning, so any
                // subsequent write by the adapter fails with EPIPE and causes a
                // non-zero exit. Ignore the exit status once `foreground` has
                // succeeded.
                if answered.load(Ordering::Relaxed) {
                    result
                } else {
                    match tokio::time::timeout(Duration::from_secs(1), child.wait()).await {
                        Ok(Ok(status)) if result.is_ok() && !status.success() => Err(RpcError::internal_error().data(json!({"exit_code":status.code(),"status":status.to_string()}))),
                        _ => result,
                    }
                }
            },
            status = child.wait() => match status {
                Ok(status) if status.success() => tokio::time::timeout(Duration::from_secs(1), &mut protocol).await
                    .map_err(RpcError::into_internal_error).and_then(|result| result),
                Ok(status) => Err(RpcError::internal_error().data(json!({"exit_code":status.code(),"status":status.to_string()}))),
                Err(error) => Err(RpcError::into_internal_error(error)),
            }
        };
        if let Err(error) = child.start_kill() {
            debug!(%error, "ACP process cleanup");
        }
        drop(tokio::time::timeout(Duration::from_secs(1), child.wait()).await);
        result
    };
    let (result, stderr) = tokio::join!(completion, stderr_tail(stderr));
    let stderr = stderr.map_err(RpcError::into_internal_error)?;
    result.map_err(|mut error| {
        if stderr.is_empty() {
            return error;
        }
        let cause = error.data.take();
        error.data(json!({"cause":cause,"stderr":String::from_utf8_lossy(&stderr)}))
    })
}

async fn stderr_tail(mut stderr: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut tail = VecDeque::new();
    let mut buffer = [0; 8192];
    loop {
        let size = stderr.read(&mut buffer).await?;
        if size == 0 {
            return Ok(tail.into());
        }
        tail.extend(&buffer[..size]);
        let excess = tail.len().saturating_sub(65536);
        tail.drain(..excess);
    }
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
