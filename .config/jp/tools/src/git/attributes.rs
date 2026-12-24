//! File attributes read from `.gitattributes`.

use std::collections::HashSet;

use camino::Utf8Path;
use jp_process::ProcessRunner;

use crate::Result;

/// Git attribute marking generated files (collapsed by GitHub in review and
/// folded by git tools).
const GENERATED: &str = "linguist-generated";

/// Return the subset of `paths` marked `linguist-generated` in
/// `.gitattributes`.
///
/// `paths` are relative to the repository root; empty paths are ignored.
/// Attributes are read from the working tree's `.gitattributes` files, so paths
/// from older commits are classified using the current rules.
///
/// Returns `Err` when invoking git fails, and `Ok(Err(message))` when `git
/// check-attr` exits non-zero.
pub(super) fn generated_paths<R: ProcessRunner>(
    root: &Utf8Path,
    paths: &[&str],
    runner: &R,
    env: &[(&str, &str)],
) -> Result<std::result::Result<HashSet<String>, String>> {
    let paths: Vec<&str> = paths
        .iter()
        .copied()
        .filter(|path| !path.is_empty())
        .collect();
    if paths.is_empty() {
        return Ok(Ok(HashSet::new()));
    }

    // NUL-terminated paths on stdin: no path can be parsed as an option, and
    // a name containing a newline stays one path.
    let stdin: String = paths.iter().flat_map(|path| [*path, "\0"]).collect();
    let output = runner.run_with_env_and_stdin(
        "git",
        &["check-attr", "--stdin", "-z", GENERATED],
        root,
        env,
        Some(&stdin),
    )?;

    if !output.status.is_success() {
        return Ok(Err(format!(
            "git check-attr failed: {}",
            output.stderr.trim()
        )));
    }

    Ok(Ok(parse_generated(&output.stdout)))
}

/// Parse `git check-attr -z` output, `<path>\0<attribute>\0<value>\0` per path,
/// into the paths whose value marks them generated.
fn parse_generated(stdout: &str) -> HashSet<String> {
    let mut fields = stdout.split('\0');
    let mut generated = HashSet::new();

    while let (Some(path), Some(_attribute), Some(value)) =
        (fields.next(), fields.next(), fields.next())
    {
        // `set` is the bare `linguist-generated`; GitHub also accepts
        // `linguist-generated=true`.
        if matches!(value, "set" | "true") {
            generated.insert(path.to_owned());
        }
    }

    generated
}

#[cfg(test)]
#[path = "attributes_tests.rs"]
mod tests;
