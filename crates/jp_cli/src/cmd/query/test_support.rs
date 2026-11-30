//! Fixtures shared by the `jp query` tests.

use jp_config::PartialAppConfig;

use crate::{
    Cli,
    cli::flag::{ArgPrompts, Parsed},
    cmd::{Commands, query::Query},
};

/// Read `jp query <args>` through the real command line, leaving undecided what
/// needs the configuration.
pub(crate) fn parsed_query(args: &[&str]) -> Result<Query<Parsed>, clap::Error> {
    let argv = ["jp", "query"].into_iter().chain(args.iter().copied());
    let Commands::Query(query) = Cli::try_parse_from(argv)?.command else {
        panic!("`jp query` parses as a query");
    };

    Ok(query)
}

/// Read `jp query <args>` and settle it with no tools configured and nobody to
/// ask, which only `-t` naming an unknown tool before the query could refuse.
pub(crate) fn query_from(args: &[&str]) -> Result<Query, clap::Error> {
    Ok(parsed_query(args)?
        .settle(&PartialAppConfig::default(), &ArgPrompts::default())
        .expect("settles without asking"))
}

/// [`query_from`], always with `--no-edit` so no editor opens.
pub(crate) fn parse_query(args: &[&str]) -> Result<Query, clap::Error> {
    let argv: Vec<&str> = ["--no-edit"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    query_from(&argv)
}
