use camino::Utf8Path;
use jp_process::{ProcessOutput, ProcessRunner, SystemProcessRunner};

use super::{CHECKSUM_FRESHNESS_ENV, MAX_DIAGNOSTIC_BYTES};
use crate::util::{ToolResult, truncate};

pub(crate) async fn cargo_expand(
    root: &Utf8Path,
    rustflags: &str,
    profile: Option<&str>,
    item: String,
    package: Option<String>,
    checksum_freshness: bool,
) -> ToolResult {
    cargo_expand_impl(
        root,
        rustflags,
        profile,
        &item,
        package,
        checksum_freshness,
        &SystemProcessRunner,
    )
}

fn cargo_expand_impl<R: ProcessRunner>(
    root: &Utf8Path,
    rustflags: &str,
    profile: Option<&str>,
    item: &str,
    package: Option<String>,
    checksum_freshness: bool,
    runner: &R,
) -> ToolResult {
    let package = package.map(|v| format!("--package={v}"));
    let profile_arg = profile.map(|name| format!("--profile={name}"));
    let mut args = vec!["--quiet", "expand", "--color=never"];
    if let Some(package) = package.as_deref() {
        args.push(package);
    }
    if let Some(profile) = profile_arg.as_deref() {
        args.push(profile);
    }
    args.push(item);

    let mut env = vec![("RUST_BACKTRACE", "1"), ("RUSTFLAGS", rustflags)];
    if checksum_freshness {
        env.extend(CHECKSUM_FRESHNESS_ENV);
    }

    let ProcessOutput {
        stdout,
        stderr,
        status,
    } = runner.run_with_env("cargo", &args, root, &env)?;

    if !status.is_success() {
        return Err(format!(
            "Cargo command failed: {}",
            truncate(&stderr, MAX_DIAGNOSTIC_BYTES)
        )
        .into());
    }

    Ok(format!("```rust\n{}\n```\n", stdout.trim()).into())
}

#[cfg(test)]
#[path = "expand_tests.rs"]
mod tests;
