//! Parsing one command's arguments in isolation, for other modules' tests.

use std::ffi::OsString;

use clap::{ArgMatches, Command};

use crate::cli::{CommandArgs, match_argv};

/// Two sets of arguments declared on the same command.
impl<A: CommandArgs, B: CommandArgs> CommandArgs for (A, B) {
    fn augment(cmd: Command) -> Command {
        B::augment(A::augment(cmd))
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        Ok((A::from_matches(matches)?, B::from_matches(matches)?))
    }
}

/// Parse `args` into `T`, on a command named `test` declaring nothing else.
///
/// # Errors
///
/// Returns clap's error for arguments that do not match, or the error `T`
/// reports reading them back.
pub(crate) fn parse_args<T: CommandArgs>(args: &[&str]) -> Result<T, clap::Error> {
    let argv = ["test"].iter().chain(args).map(OsString::from).collect();
    let mut cmd = T::augment(Command::new("test"));
    let (matches, spelling) = match_argv(&mut cmd, argv)?;

    T::from_spelled_matches(&matches, &spelling).map_err(|error| error.format(&mut cmd))
}
