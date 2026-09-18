use clap::Parser as _;

use super::*;
use crate::Cli;

/// `jp config fmt` with no target flag formats every configuration file that
/// applies to the workspace.
///
/// This is the claim that makes a separate "format everything" flag redundant,
/// so it is asserted rather than assumed.
#[test]
fn a_bare_fmt_targets_every_configuration_file() {
    let fmt = Fmt {
        target: Target::default(),
        check: false,
    };

    assert_eq!(fmt.targets(), vec![
        Target::default(),
        Target {
            user_workspace: true,
            ..Default::default()
        },
        Target {
            user_global: true,
            ..Default::default()
        },
        Target {
            cwd: true,
            ..Default::default()
        },
    ]);
}

/// A named target narrows the run to that file alone.
#[test]
fn a_named_target_is_the_only_one_formatted() {
    let target = Target {
        user_global: true,
        ..Default::default()
    };
    let fmt = Fmt {
        target,
        check: false,
    };

    assert_eq!(fmt.targets(), vec![target]);
}

/// `--all` is refused rather than accepted and ignored.
///
/// A `clap` field is written by the generated parser whether or not the command
/// reads it, so an inert flag draws no `dead_code` warning.
/// Nothing but a test of the parsed surface can catch one.
#[test]
fn fmt_has_no_all_flag() {
    assert!(Cli::try_parse_from(["jp", "config", "fmt"]).is_ok());
    assert!(Cli::try_parse_from(["jp", "config", "fmt", "--check"]).is_ok());
    assert!(Cli::try_parse_from(["jp", "config", "fmt", "--all"]).is_err());
}
