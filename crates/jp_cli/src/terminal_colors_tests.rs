#[cfg(unix)]
use std::{env, time::Duration};

#[cfg(unix)]
use jp_pty::{CommandBuilder, Size, Terminal};

use super::*;

#[test]
fn a_terminal_announcing_24_bit_color_draws_it() {
    assert!(supports_true_color(Some("truecolor")));
    assert!(supports_true_color(Some("24bit")));
    assert!(supports_true_color(Some("TrueColor")));
}

/// Apple Terminal sets no `COLORTERM`, and misreads a 24-bit color escape.
#[test]
fn a_terminal_not_announcing_24_bit_color_gets_the_palette() {
    assert!(!supports_true_color(None));
    assert!(!supports_true_color(Some("")));
    assert!(!supports_true_color(Some("yes")));
}

/// Set to run [`a_probe_started_in_the_background`] as the child of
/// [`a_background_job_runs_without_asking_the_terminal`].
#[cfg(unix)]
const BACKGROUND_PROBE: &str = "JP_TEST_BACKGROUND_PROBE";

/// A job started with `&` in a shell with job control draws on the terminal but
/// does not own it.
/// Changing the terminal's mode from there stops the job with `SIGTTOU`, so the
/// probe must leave a background job's terminal alone.
///
/// Runs this test binary as a background job in a pty.
/// A job that stops never exits, and `wait` blocks until the pty's timeout
/// fails the test.
#[cfg(unix)]
#[test]
fn a_background_job_runs_without_asking_the_terminal() {
    let terminal = Terminal::pty(Size::new(10, 80))
        .expect("a pty")
        .with_timeout(Duration::from_secs(10));

    let test_binary = env::current_exe().expect("the path of this test binary");
    let mut command = CommandBuilder::new("sh");
    command.args([
        "-c",
        r#"set -m; "$0" --exact terminal_colors::tests::a_probe_started_in_the_background --nocapture & wait $!; echo "job exited: $?""#,
    ]);
    command.arg(&test_binary);
    command.env(BACKGROUND_PROBE, "1");
    // Without `TERM` the probe treats the terminal as unsupported and changes
    // nothing, which would pass this test whatever the probe does.
    command.env("TERM", "xterm-256color");
    let _shell = terminal.spawn(command).expect("the shell to start");

    terminal
        .wait_for("the background job to exit", |screen| {
            screen.contains("job exited: 0")
        })
        .expect("the background job to exit rather than stop");
}

/// Child-process entrypoint for
/// [`a_background_job_runs_without_asking_the_terminal`].
///
/// No-op unless [`BACKGROUND_PROBE`] is set.
#[cfg(unix)]
#[test]
fn a_probe_started_in_the_background() {
    if env::var_os(BACKGROUND_PROBE).is_none() {
        return;
    }

    drop(Probe::start(OutputFormat::TextPretty));
}
