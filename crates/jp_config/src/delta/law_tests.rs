//! The delta law, checked per collection strategy.
//!
//! A delta earns its name by reproducing `next` when folded onto `prev`:
//!
//! ```text
//! fold(prev, delta(prev, next)) == next
//! ```
//!
//! A collection carries its own merge strategy, so it can always satisfy the
//! law: where appending cannot reach `next`, the delta says `replace` and
//! carries the whole value.
//! These tests hold each collection to that, across every way one resolved
//! snapshot can differ from another.

use std::time::Duration;

use indexmap::IndexMap;
use indoc::indoc;
use schematic::PartialConfig as _;
use test_log::test;

use crate::{
    PartialAppConfig,
    assignment::{AssignKeyValue as _, KvAssignment},
    conversation::tool::access::{PartialAccessConfig, PartialEnvRuleConfig},
    delta::PartialConfigDelta as _,
    plugins::command::RunPolicy,
    types::{
        json_value::JsonValue,
        map::MergeableMap,
        vec::{MergeableVec, MergedVec, MergedVecStrategy},
    },
};

/// One environment-variable rule, named and granting read.
fn rule(name: &str) -> PartialEnvRuleConfig {
    PartialEnvRuleConfig {
        name: Some(name.to_owned()),
        read: Some(true),
    }
}

/// An access block whose `env` rules are a resolved snapshot.
///
/// `ToPartial` stamps `replace` onto a resolved list, so this is the shape both
/// sides of a delta actually arrive in.
fn snapshot(names: &[&str]) -> PartialAccessConfig {
    PartialAccessConfig {
        fs: MergeableVec::default(),
        env: MergeableVec::Merged(MergedVec {
            value: names.iter().map(|name| rule(name)).collect(),
            strategy: Some(MergedVecStrategy::Replace),
            dedup: None,
            discard_when_merged: false,
        }),
    }
}

/// The rule names of an access block, in order.
fn names(access: &PartialAccessConfig) -> Vec<String> {
    access
        .env
        .iter()
        .filter_map(|rule| rule.name.clone())
        .collect()
}

/// Assert that the delta between two snapshots folds back to `next`.
///
/// Order is part of the assertion: rules of equal specificity break toward the
/// one declared last, so a delta that reproduces the set but not the sequence
/// silently inverts precedence.
fn assert_law(before: &[&str], after: &[&str]) {
    let prev = snapshot(before);
    let next = snapshot(after);

    let delta = prev.delta(next.clone());

    let mut folded = prev;
    folded
        .merge(&(), delta)
        .expect("folding a delta cannot fail");

    assert_eq!(
        names(&folded),
        names(&next),
        "{before:?} -> {after:?} did not fold back to the new value"
    );
}

/// Set `path` to whichever of a few generic values it accepts.
///
/// A field has to hold something before clearing it proves anything, and there
/// is no generic way to ask a field for a value it would accept.
/// Trying a handful and keeping the first that parses reaches scalars and
/// collections alike; a path that accepts none of them stays as the fixture
/// left it.
fn populate(partial: &PartialAppConfig, path: &str) -> Option<PartialAppConfig> {
    for value in ["1", "true", "x", "[]", "{}", "off"] {
        let Ok(kv) = KvAssignment::try_from_cli(path, value) else {
            continue;
        };

        let mut candidate = partial.clone();
        if candidate.assign_strict(kv).is_ok() {
            return Some(candidate);
        }
    }

    None
}

/// A config with as many fields set as the sweep can arrange.
///
/// A population that leaves the config unresolvable is dropped rather than
/// carried, so the fixture the sweep starts from is always valid.
/// The result is round-tripped through a resolved config, since that is the
/// shape both sides of a real delta arrive in.
fn populated_fixture() -> PartialAppConfig {
    let mut partial = crate::AppConfig::new_test().to_partial();

    for path in crate::AppConfig::fields() {
        let Some(candidate) = populate(&partial, &path) else {
            continue;
        };

        if crate::util::build(candidate.clone()).is_ok() {
            partial = candidate;
        }
    }

    crate::util::build(partial)
        .expect("the populated fixture resolves")
        .to_partial()
}

/// A field that went away reports its path, since merging cannot say it.
#[test]
fn a_cleared_scalar_reports_its_path() {
    let mut prev = PartialAppConfig::empty();
    prev.assistant.name = Some("Bot".to_owned());

    let mut unsets = Vec::new();
    let delta = prev.delta_with_unsets(PartialAppConfig::empty(), "", &mut unsets);

    assert_eq!(unsets, ["assistant.name"]);
    assert_eq!(
        delta.assistant.name, None,
        "the value is not carried; the clear is the whole change"
    );
}

/// Every field, asked whether clearing it survives a fold.
///
/// Shaped like the producer: a `--cfg foo=null` clears the field from the
/// partial, the invocation resolves it, and the delta is taken between two
/// resolved configs.
/// A field with a `#[setting(default)]` therefore comes back holding that
/// default rather than arriving cleared, and only a field whose resolved type
/// is `Option<T>` reaches the delta as an absence.
///
/// The law is checked on the resolved configs, since that is what a later turn
/// runs with.
///
/// Paths the fixture leaves unset cannot change when cleared, so they prove
/// nothing; the count is reported so the test says how much it actually
/// covered.
#[test]
fn clearing_any_field_survives_a_fold() {
    let prev = populated_fixture();

    let mut vacuous = Vec::new();
    let mut lost = Vec::new();

    for path in crate::AppConfig::fields() {
        let mut next = prev.clone();
        if next.unset(&path).is_err() {
            continue;
        }

        // A load-time field is never carried by a delta at all, so clearing it
        // has nothing to survive.
        if crate::delta::LOAD_TIME_ONLY
            .iter()
            .any(|field| path == *field || path.starts_with(&format!("{field}.")))
        {
            continue;
        }

        if next == prev {
            vacuous.push(path);
            continue;
        }

        // A clear that leaves the config invalid is not a case the producer has
        // to reproduce; the invocation that typed it fails instead.
        let Ok(expected) = crate::util::build(next) else {
            continue;
        };

        // The producer diffs two *resolved* configs, so `next` arrives through
        // this round trip. A field with a default comes back holding it, which
        // is why only a field whose resolved type is optional can arrive
        // cleared.
        let next = expected.to_partial();

        let mut unsets = Vec::new();
        let delta = prev.delta_with_unsets(next, "", &mut unsets);

        let mut folded = prev.clone();
        for cleared in &unsets {
            folded.unset(cleared).expect("a reported path is a field");
        }
        folded.merge(&(), delta).expect("folding cannot fail");

        if crate::util::build(folded).ok().as_ref() != Some(&expected) {
            lost.push(path);
        }
    }

    assert!(
        lost.is_empty(),
        "clearing these fields does not survive a fold: {lost:#?}"
    );

    // Reported rather than asserted on: the fixture is what it is, and a path it
    // leaves unset cannot change when cleared. Shrinking this list is how the
    // sweep's reach grows.
    eprintln!(
        "{} of {} paths were already unset in the fixture and proved nothing",
        vacuous.len(),
        crate::AppConfig::fields().len(),
    );
}

/// Fold a delta the way a conversation stream does: clear what it reports, then
/// merge.
fn fold_with_unsets(prev: &PartialAppConfig, next: PartialAppConfig) -> PartialAppConfig {
    let mut unsets = Vec::new();
    let delta = prev.delta_with_unsets(next, "", &mut unsets);

    let mut folded = prev.clone();
    for cleared in &unsets {
        folded.unset(cleared).expect("a reported path is a field");
    }
    folded.merge(&(), delta).expect("folding cannot fail");
    folded
}

/// A conversation's stored config, in which `serve-chat` sets its own `run` and
/// `shutdown_timeout_secs` over different `plugins.command.'*'` defaults.
fn plugin_overrides() -> PartialAppConfig {
    let mut partial = crate::AppConfig::new_test().to_partial();
    for assignment in [
        "plugins.command.*.run=deny",
        "plugins.command.*.shutdown_timeout_secs=20",
        "plugins.command.serve-chat.run=allow",
        "plugins.command.serve-chat.shutdown_timeout_secs=90",
    ] {
        partial
            .assign_strict(assignment.parse::<KvAssignment>().unwrap())
            .unwrap();
    }

    crate::util::build(partial).unwrap().to_partial()
}

/// Clear a key of `prev` with a `--cfg` `assignment`, then fold the delta onto
/// `prev` the way the next invocation reads the conversation.
///
/// Returns the config the clearing invocation ran with, and the one the fold
/// reaches.
fn clear_and_fold(
    prev: &PartialAppConfig,
    assignment: &str,
) -> (crate::AppConfig, crate::AppConfig) {
    let mut next = prev.clone();
    next.assign_strict(assignment.parse::<KvAssignment>().unwrap())
        .unwrap();
    let cleared = crate::util::build(next).unwrap();

    let folded = crate::util::build(fold_with_unsets(prev, cleared.to_partial())).unwrap();

    (cleared, folded)
}

/// A plugin's own timeout cleared with `--cfg` falls back to the `'*'` default
/// on later turns too.
///
/// `AppConfig::fields()` names `plugins.command` as one map, so
/// `clearing_any_field_survives_a_fold` never clears a plugin's own keys.
#[test]
fn clearing_a_plugins_own_shutdown_timeout_survives_a_fold() {
    let (cleared, folded) = clear_and_fold(
        &plugin_overrides(),
        "plugins.command.serve-chat.shutdown_timeout_secs:=null",
    );

    assert_eq!(
        cleared.plugins.command.shutdown_timeout("serve-chat"),
        Duration::from_secs(20),
        "the clearing invocation falls back to the default"
    );
    assert_eq!(
        folded.plugins.command.shutdown_timeout("serve-chat"),
        Duration::from_secs(20),
        "the stored 90 seconds stays cleared"
    );
    assert_eq!(folded, cleared);
}

/// A plugin's own `allow` cleared with `--cfg` stays cleared, so the plugin
/// falls back to the `'*'` policy of `deny` on later turns too.
#[test]
fn clearing_a_plugins_own_run_policy_survives_a_fold() {
    let (cleared, folded) =
        clear_and_fold(&plugin_overrides(), "plugins.command.serve-chat.run:=null");

    let run = |config: &crate::AppConfig| {
        config
            .plugins
            .command
            .get("serve-chat")
            .and_then(|plugin| plugin.run)
    };

    assert_eq!(
        run(&cleared),
        None,
        "the clearing invocation has no own policy"
    );
    assert_eq!(run(&folded), None, "the stored `allow` stays cleared");
    assert_eq!(folded.plugins.command.defaults.run, RunPolicy::Deny);
    assert_eq!(folded, cleared);
}

/// Fold a delta that carries no unsets, so its values alone must say it.
fn fold(prev: &PartialAppConfig, next: PartialAppConfig) -> PartialAppConfig {
    let delta = prev.delta(next);

    let mut folded = prev.clone();
    folded.merge(&(), delta).expect("folding cannot fail");
    folded
}

/// The entries of a JSON map, without the strategy wrapper a delta may add.
fn entries(map: &MergeableMap<JsonValue>) -> IndexMap<String, JsonValue> {
    map.clone().into_map()
}

fn parse(toml: &str) -> PartialAppConfig {
    toml::from_str(toml).unwrap()
}

/// A JSON option deep-merges, so a nested key the new value drops comes back
/// unless the delta clears the entry first.
#[test]
fn law_holds_for_a_nested_key_dropped_from_plugin_options() {
    let prev = parse(indoc! {r#"
        [plugins.command.serve.options.web]
        port = 2000
        host = "0.0.0.0"
    "#});
    let next = parse(indoc! {"
        [plugins.command.serve.options.web]
        port = 3000
    "});

    for (how, folded) in [
        ("with unsets", fold_with_unsets(&prev, next.clone())),
        ("without unsets", fold(&prev, next.clone())),
    ] {
        assert_eq!(
            entries(&folded.plugins.command.plugins["serve"].options),
            entries(&next.plugins.command.plugins["serve"].options),
            "{how}"
        );
    }
}

#[test]
fn law_holds_for_a_nested_key_dropped_from_template_values() {
    let prev = parse(indoc! {r#"
        [template.values.web]
        port = 2000
        host = "0.0.0.0"
    "#});
    let next = parse(indoc! {"
        [template.values.web]
        port = 3000
    "});

    for (how, folded) in [
        ("with unsets", fold_with_unsets(&prev, next.clone())),
        ("without unsets", fold(&prev, next.clone())),
    ] {
        assert_eq!(
            entries(&folded.template.values),
            entries(&next.template.values),
            "{how}"
        );
    }
}

/// A changed value that merging does reach stays a plain entry, so a later
/// workspace option still joins the conversation's.
#[test]
fn a_nested_key_added_to_plugin_options_is_not_a_replacement() {
    let prev = parse(indoc! {"
        [plugins.command.serve.options.web]
        port = 2000
    "});
    let next = parse(indoc! {r#"
        [plugins.command.serve.options.web]
        port = 2000
        host = "0.0.0.0"
    "#});

    let mut unsets = Vec::new();
    let delta = prev.delta_with_unsets(next.clone(), "", &mut unsets);

    assert!(unsets.is_empty(), "{unsets:?}");
    for (how, options) in [
        (
            "with unsets",
            &delta.plugins.command.plugins["serve"].options,
        ),
        (
            "without unsets",
            &prev.delta(next).plugins.command.plugins["serve"].options,
        ),
    ] {
        assert!(
            matches!(options, MergeableMap::Map(_)),
            "{how}: {options:?}"
        );
    }
}

#[test]
fn law_holds_for_an_unchanged_list() {
    assert_law(&["A"], &["A"]);
}

#[test]
fn law_holds_for_an_appended_rule() {
    assert_law(&["A"], &["A", "B"]);
}

#[test]
fn law_holds_for_a_prepended_rule() {
    assert_law(&["A"], &["B", "A"]);
}

#[test]
fn law_holds_for_a_rule_inserted_in_the_middle() {
    assert_law(&["A", "C"], &["A", "B", "C"]);
}

#[test]
fn law_holds_for_a_removed_rule() {
    assert_law(&["A", "B"], &["A"]);
}

#[test]
fn law_holds_for_a_reordered_list() {
    assert_law(&["A", "B"], &["B", "A"]);
}

#[test]
fn law_holds_for_a_repeated_rule() {
    assert_law(&["A", "B"], &["A", "B", "A"]);
}

#[test]
fn law_holds_for_an_unchanged_list_that_repeats() {
    assert_law(&["A", "B", "A"], &["A", "B", "A"]);
}

/// `assert_law` passes even if the delta uses `replace`; verify that the delta
/// is actually empty.
#[test]
fn an_unchanged_list_that_repeats_has_an_empty_delta() {
    let prev = snapshot(&["A", "B", "A"]);
    let next = snapshot(&["A", "B", "A"]);

    let delta = prev.delta(next);

    assert!(delta.env.is_empty(), "{:?}", delta.env);
}

#[test]
fn law_holds_for_an_append_onto_a_list_that_already_repeats() {
    assert_law(&["A", "B", "A"], &["A", "B", "A", "C"]);
}

#[test]
fn law_holds_for_a_wholly_replaced_list() {
    assert_law(&["A"], &["B"]);
}

#[test]
fn law_holds_for_a_cleared_list() {
    assert_law(&["A"], &[]);
}

#[test]
fn law_holds_for_a_first_rule() {
    assert_law(&[], &["A"]);
}
