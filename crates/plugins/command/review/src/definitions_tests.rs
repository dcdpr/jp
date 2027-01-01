use std::fs;

use camino_tempfile::Utf8TempDir;
use pretty_assertions::assert_eq;

use super::*;
use crate::{options::Options, tests::test_support::options_in, tool::TOOLS};

/// Every shipped definition, parsed.
fn shipped() -> Vec<toml::Value> {
    DEFINITIONS
        .files
        .iter()
        .map(|(name, source)| {
            toml::from_str(source).unwrap_or_else(|error| panic!("{name}: {error}"))
        })
        .collect()
}

/// The one tool a parsed definition defines, by its key.
fn defined(definition: &toml::Value) -> (&str, &toml::Value) {
    let tools = definition["conversation"]["tools"].as_table().unwrap();
    assert_eq!(tools.len(), 1, "{tools:?}");

    tools
        .iter()
        .next()
        .map(|(key, tool)| (key.as_str(), tool))
        .unwrap()
}

/// The host routes a call by its `source`, so each definition has to name a
/// tool this plugin serves.
#[test]
fn each_definition_is_served_by_this_plugin() {
    let mut served: Vec<&str> = vec![];
    let definitions = shipped();
    for definition in &definitions {
        let (key, tool) = defined(definition);
        let source = tool["source"].as_str().unwrap();
        let name = source.strip_prefix("plugin.command.review.").unwrap();

        assert_eq!(key, format!("review_{name}"));
        served.push(name);
    }
    served.sort_unstable();

    assert_eq!(served, TOOLS);
}

/// A tool only a pass can use is offered in no other conversation.
#[test]
fn the_definitions_leave_the_tools_off() {
    for definition in shipped() {
        let (key, tool) = defined(&definition);
        assert_eq!(tool["enable"].as_bool(), Some(false), "{key}");
    }
}

/// The tools `source`, a configuration, enables, sorted.
fn enabled(source: &str) -> Vec<String> {
    let config: toml::Value = toml::from_str(source).unwrap();
    let tools = config["conversation"]["tools"].as_table().unwrap();
    let mut keys: Vec<String> = tools
        .iter()
        .inspect(|(key, tool)| assert_eq!(tool["enable"].as_bool(), Some(true), "{key}"))
        .map(|(key, _)| key.clone())
        .collect();
    keys.sort_unstable();

    keys
}

/// The pass configuration enables every shipped tool but the delegate's, and
/// the delegated review configuration only the delegate's and the read tools;
/// together, every shipped tool.
#[test]
fn the_configurations_enable_the_shipped_tools_for_their_side() {
    let definitions = shipped();
    let mut keys: Vec<&str> = definitions
        .iter()
        .map(|definition| defined(definition).0)
        .collect();
    keys.sort_unstable();

    assert_eq!(enabled(CONFIG), [
        "review_apply",
        "review_comment",
        "review_diff",
        "review_move",
        "review_rename",
        "review_reply",
        "review_show",
        "review_start",
    ]);
    assert_eq!(enabled(DELEGATE), [
        "review_diff",
        "review_propose",
        "review_show"
    ]);
    let mut both = [enabled(CONFIG), enabled(DELEGATE)].concat();
    both.sort_unstable();
    both.dedup();
    assert_eq!(both, keys);
}

#[test]
fn tools_init_writes_one_file_per_tool() {
    let dir = Utf8TempDir::new().unwrap();
    let target = dir.path().join("tools/review");

    let output = tools_init(&target, false).unwrap();

    assert_eq!(
        output.text,
        format!(
            "Wrote {}\nWrote {}\nWrote {}\nWrote {}\nWrote {}\nWrote {}\nWrote {}\nWrote \
             {}\nWrote {}\nLoad the directory from the workspace configuration to offer the \
             tools.\n",
            target.join("apply.toml"),
            target.join("comment.toml"),
            target.join("diff.toml"),
            target.join("move.toml"),
            target.join("propose.toml"),
            target.join("rename.toml"),
            target.join("reply.toml"),
            target.join("show.toml"),
            target.join("start.toml")
        )
    );
    assert_eq!(
        fs::read_to_string(target.join("reply.toml")).unwrap(),
        include_str!("../tools/reply.toml")
    );
}

#[test]
fn init_writes_the_configuration_and_says_where_it_goes() {
    let dir = Utf8TempDir::new().unwrap();

    let output = init(dir.path(), false, None).unwrap();

    assert_eq!(
        output.text,
        format!(
            "Wrote {}\nWrote {}\nAdd `review.toml` to `plugins.command.review.options.cfg`, the \
             way `--cfg` takes it, for passes to run under it, and `delegate.toml` to the `cfg` \
             of each profile under `plugins.command.review.options.delegate.profiles`.\n",
            dir.path().join(CONFIG_FILE),
            dir.path().join(DELEGATE_FILE)
        )
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap(),
        CONFIG
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(DELEGATE_FILE)).unwrap(),
        DELEGATE
    );
    assert!(!dir.path().join(COMPARISONS_FILE).exists());
}

#[test]
fn init_with_a_version_control_system_writes_its_comparisons_too() {
    let dir = Utf8TempDir::new().unwrap();

    let output = init(dir.path(), false, Some(Vcs::Git)).unwrap();

    assert_eq!(
        output.text,
        format!(
            "Wrote {}\nWrote {}\nWrote {}\nAdd `review.toml` to \
             `plugins.command.review.options.cfg`, the way `--cfg` takes it, for passes to run \
             under it, and `delegate.toml` to the `cfg` of each profile under \
             `plugins.command.review.options.delegate.profiles`.\nExtend `comparisons.toml` from \
             the workspace configuration for `jp review start --compare` to review its \
             comparisons.\n",
            dir.path().join(CONFIG_FILE),
            dir.path().join(DELEGATE_FILE),
            dir.path().join(COMPARISONS_FILE)
        )
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(COMPARISONS_FILE)).unwrap(),
        GIT_COMPARISONS
    );
}

/// This repository's own configuration holds a copy of the comparisons `jp
/// review init --vcs git` writes, which has to follow them.
#[test]
fn this_repositorys_comparisons_are_the_shipped_ones() {
    let path = Utf8Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../.jp/config/plugins/review.toml");
    let own = Options::read(&options_in(&fs::read_to_string(path).unwrap())).unwrap();
    let shipped = Options::read(&options_in(GIT_COMPARISONS)).unwrap();

    assert_eq!(own.compare, shipped.compare);
    assert_eq!(own.comparisons, shipped.comparisons);
}

/// The patterns are the ones `.gitattributes` marks `linguist-generated`, read
/// as this plugin matches them.
#[test]
fn this_repositorys_generated_patterns_match_what_git_calls_generated() {
    let path = Utf8Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../.jp/config/plugins/review.toml");
    let own = Options::read(&options_in(&fs::read_to_string(path).unwrap())).unwrap();
    let generated = own.generated();

    assert!(generated.matches("Cargo.lock"));
    assert!(generated.matches("crates/jp_llm/fixtures/anthropic/turn.yml"));
    assert!(generated.matches("crates/jp_llm/fixtures/anthropic/turn.snap"));
    assert!(generated.matches("docs/.vitepress/jp-vite/theme/style.css"));
    assert!(generated.matches("crates/jp_cli/src/lib/snapshots/surface.snap"));
    assert!(!generated.matches("crates/jp_llm/src/fixtures.yml"));
    assert!(!generated.matches("docs/.vitepress/config.mts"));
    assert!(!generated.matches("Cargo.toml"));
}

/// The workspace owns the file once written, so an edit git can't restore is
/// left alone without `--force`.
#[test]
fn init_leaves_an_edited_configuration_unless_forced() {
    let dir = Utf8TempDir::new().unwrap();
    let path = dir.path().join(CONFIG_FILE);
    fs::write(&path, "# mine\n").unwrap();

    let refused = init(dir.path(), false, None).unwrap_err();
    assert_eq!(
        refused,
        format!(
            "Git couldn't restore these files, so `jp review init {}` leaves them:\n  {path} (not \
             in a git work tree)\nRun `jp review init {} --force` to overwrite them anyway.",
            dir.path(),
            dir.path()
        )
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "# mine\n");

    let forced = init(dir.path(), true, None).unwrap();
    assert!(
        forced.text.starts_with(&format!("Overwrote {path}\n")),
        "{}",
        forced.text
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), CONFIG);
}
