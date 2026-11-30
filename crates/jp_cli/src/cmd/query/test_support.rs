//! Fixtures shared by the `jp query` tests.

use jp_config::PartialAppConfig;

use crate::{
    Cli,
    cli::flag::{ArgPrompts, Parsed},
    cmd::{Commands, query::Query},
};

/// Parse `jp query <args>` via [`Cli::try_parse_from`] without settling
/// config-dependent flags.
pub(crate) fn parsed_query(args: &[&str]) -> Result<Query<Parsed>, clap::Error> {
    let argv = ["jp", "query"].into_iter().chain(args.iter().copied());
    let Commands::Query(query) = Cli::try_parse_from(argv)?.command else {
        panic!("`jp query` parses as a query");
    };

    Ok(query)
}

/// Parse and settle `jp query <args>` against an empty config and no
/// interactive prompts.
///
/// # Panics
///
/// Panics if settling fails (for example, when `-t` names an unknown tool).
pub(crate) fn query_from(args: &[&str]) -> Result<Query, clap::Error> {
    Ok(parsed_query(args)?
        .settle(&PartialAppConfig::default(), &ArgPrompts::default())
        .expect("settles without asking"))
}

/// Parse and settle `jp query --no-edit <args>` so the editor is never opened.
pub(crate) fn parse_query(args: &[&str]) -> Result<Query, clap::Error> {
    let argv: Vec<&str> = ["--no-edit"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    query_from(&argv)
}
