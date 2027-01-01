//! Host stdio connection shared across a single CLI command invocation.
//!
//! Commands that execute a turn lock the connection for the duration of the
//! turn ([`Wire::lock`]).
//! Before a turn starts, the same connection serves [`Roots`] queries when a
//! command operates on a review belonging to another checkout.

use std::{
    io::{BufRead, Write},
    sync::{Mutex, MutexGuard, PoisonError, TryLockError},
};

use jp_plugin::{
    message::{HostToPlugin, OptionalId, PluginToHost},
    stdio,
};

use crate::{
    BINARY,
    checkout::{LiveCheckout, Roots},
};

/// Correlation ID sent with `list_roots` requests.
const ROOTS_ID: &str = "checkouts";

/// Borrowed stdin/stdout streams connected to the host process.
pub(crate) struct HostIo<'a> {
    pub stdin: &'a mut (dyn BufRead + Send),
    pub stdout: &'a mut (dyn Write + Send),
}

/// Mutex-guarded host connection ensuring only one reader/writer uses stdio at
/// a time.
pub(crate) struct Wire<'a>(Mutex<HostIo<'a>>);

impl<'a> Wire<'a> {
    pub(crate) fn new(
        stdin: &'a mut (dyn BufRead + Send),
        stdout: &'a mut (dyn Write + Send),
    ) -> Self {
        Self(Mutex::new(HostIo { stdin, stdout }))
    }

    /// Acquire exclusive access to the host connection until the returned guard
    /// is dropped.
    ///
    /// Blocks until another thread releases the lock.
    pub(crate) fn lock(&self) -> MutexGuard<'_, HostIo<'a>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Roots for Wire<'_> {
    /// Query the host for the workspace's checkouts via `list_roots`.
    ///
    /// Returns an error while a turn holds the connection lock, preventing
    /// interleaved reads on the shared stdio stream.
    fn list(&self) -> Result<Vec<LiveCheckout>, String> {
        let mut io = match self.0.try_lock() {
            Ok(io) => io,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                return Err(
                    "Workspace checkouts cannot be listed while a turn is running.".to_owned(),
                );
            }
        };
        let HostIo { stdin, stdout } = &mut *io;

        stdio::send(
            stdout,
            &PluginToHost::ListRoots(OptionalId {
                id: Some(ROOTS_ID.to_owned()),
            }),
        )?;
        loop {
            match stdio::read(stdin, BINARY)? {
                HostToPlugin::Roots(roots) => {
                    return Ok(roots.data.into_iter().map(LiveCheckout::from).collect());
                }
                HostToPlugin::Error(error) => return Err(error.message),
                HostToPlugin::Shutdown => {
                    return Err("The host is shutting down.".to_owned());
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
