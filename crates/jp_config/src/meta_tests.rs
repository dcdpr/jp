use pretty_assertions::assert_eq;
use schematic::PartialConfig as _;
use serde_json::json;
use test_log::test;

use super::*;
use crate::{PartialAppConfig, util::build};

fn overrides(entries: &[(&str, UnknownFieldAction)]) -> UnknownFieldOverrides {
    entries.iter().copied().collect()
}

/// Assign `assignment` as `--cfg` writes it.
fn assign(partial: &mut PartialAppConfig, assignment: &str) {
    partial.assign_strict(assignment.parse().unwrap()).unwrap();
}

#[test]
fn an_unknown_key_is_notified_about_by_default_and_nothing_overrides_that() {
    let config = build(PartialAppConfig::new_test()).unwrap();

    assert_eq!(
        config.config.unknown_fields.default,
        UnknownFieldAction::Notify
    );
    assert_eq!(config.config.unknown_fields.overrides, overrides(&[]));
}

#[test]
fn the_section_deserializes_both_settings() {
    let partial: PartialMetaConfig = toml::from_str(indoc::indoc! {r#"
        [unknown_fields]
        default = "error"

        [unknown_fields.overrides]
        "providers.llm" = "ignore"
        "conversation.tools.*.sandbox" = "notify"
    "#})
    .unwrap();

    assert_eq!(
        partial.unknown_fields.default,
        Some(UnknownFieldAction::Reject)
    );
    assert_eq!(
        partial.unknown_fields.overrides,
        Some(overrides(&[
            ("providers.llm", UnknownFieldAction::Ignore),
            ("conversation.tools.*.sandbox", UnknownFieldAction::Notify),
        ]))
    );
}

/// TOML reads an unquoted `providers.llm` as a table inside a table, which
/// names the same path as the quoted key.
#[test]
fn an_override_path_written_as_nested_tables_reads_as_one_path() {
    let partial: PartialMetaConfig = toml::from_str(indoc::indoc! {r#"
        [unknown_fields.overrides]
        providers.llm = "ignore"
        providers.mcp."*".checksum = "notify"
        "style.code".gone = "error"
    "#})
    .unwrap();

    assert_eq!(
        partial.unknown_fields.overrides,
        Some(overrides(&[
            ("providers.llm", UnknownFieldAction::Ignore),
            ("providers.mcp.*.checksum", UnknownFieldAction::Notify),
            ("style.code.gone", UnknownFieldAction::Reject),
        ]))
    );
}

#[test]
fn the_section_rejects_a_value_it_cannot_read() {
    for (value, expected) in [
        (
            json!({ "unknown_fields": { "default": "deny" } }),
            "Unknown enum variant deny.",
        ),
        (
            json!({ "unknown_fields": { "overrides": { "providers.llm": "deny" } } }),
            "`providers.llm`: unknown action `deny`, expected `error`, `notify`, or `ignore`",
        ),
        (
            json!({ "unknown_fields": { "overrides": { "providers..llm": "error" } } }),
            "`providers..llm`: a path cannot have an empty part",
        ),
        (
            json!({ "unknown_fields": { "overrides": { "providers": true } } }),
            "`providers`: expected `error`, `notify`, `ignore`, or a table of paths, got true",
        ),
        (
            json!({ "unknown_fields": { "overrides": "error" } }),
            "expected a table of paths",
        ),
    ] {
        let error = serde_json::from_value::<PartialMetaConfig>(value).unwrap_err();

        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn both_settings_are_assignable_by_key() {
    let mut partial = PartialAppConfig::empty();

    assign(&mut partial, "config.unknown_fields.default=error");
    assign(
        &mut partial,
        "config.unknown_fields.overrides.providers.llm=ignore",
    );
    assign(
        &mut partial,
        "config.unknown_fields.overrides.style.*.gone=notify",
    );

    assert_eq!(
        partial.config.unknown_fields.default,
        Some(UnknownFieldAction::Reject)
    );
    assert_eq!(
        partial.config.unknown_fields.overrides,
        Some(overrides(&[
            ("providers.llm", UnknownFieldAction::Ignore),
            ("style.*.gone", UnknownFieldAction::Notify),
        ]))
    );
}

/// `:=` written on the table replaces it, `:+=` adds to it, and `null` removes
/// one entry or all of them.
#[test]
fn the_overrides_table_is_assignable_whole() {
    let mut partial = PartialAppConfig::empty();

    assign(
        &mut partial,
        r#"config.unknown_fields.overrides:={"a.b": "ignore", "c": {"d": "error"}}"#,
    );
    assign(
        &mut partial,
        r#"config.unknown_fields.overrides:+={"e": "notify"}"#,
    );
    assign(&mut partial, "config.unknown_fields.overrides.a.b:=null");

    assert_eq!(
        partial.config.unknown_fields.overrides,
        Some(overrides(&[
            ("c.d", UnknownFieldAction::Reject),
            ("e", UnknownFieldAction::Notify),
        ]))
    );

    assign(
        &mut partial,
        r#"config.unknown_fields.overrides:={"f": "ignore"}"#,
    );

    assert_eq!(
        partial.config.unknown_fields.overrides,
        Some(overrides(&[("f", UnknownFieldAction::Ignore)]))
    );

    assign(&mut partial, "config.unknown_fields.overrides:=null");

    assert_eq!(partial.config.unknown_fields.overrides, None);
}

/// An environment key separates its parts with `_`, so `config` is also how
/// `config_load_paths` starts, and the section must not take that key: it is
/// refused as a key only a file can set.
#[test]
fn the_settings_are_assignable_from_an_environment_key() {
    let mut partial = PartialAppConfig::empty();

    for (key, value) in [
        ("config_unknown_fields_default", "ignore"),
        (
            "config_unknown_fields_overrides",
            r#":{"providers.llm": "error"}"#,
        ),
    ] {
        partial
            .assign_strict(KvAssignment::try_from_env(key, value).unwrap())
            .unwrap();
    }

    assert_eq!(
        partial.config.unknown_fields.default,
        Some(UnknownFieldAction::Ignore)
    );
    assert_eq!(
        partial.config.unknown_fields.overrides,
        Some(overrides(&[("providers.llm", UnknownFieldAction::Reject)]))
    );

    let error = partial
        .assign_strict(KvAssignment::try_from_env("config_load_paths", ".jp/agents").unwrap())
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "config_load_paths: can only be set in a config file"
    );
}

/// A `_` in a variable's name is a separator or part of a segment, so a path
/// spelled there would be stored as an entry that covers nothing.
#[test]
fn an_environment_key_cannot_name_an_override_path() {
    let mut partial = PartialAppConfig::empty();

    let error = partial
        .assign_strict(
            KvAssignment::try_from_env("config_unknown_fields_overrides_providers_llm", "error")
                .unwrap(),
        )
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "`providers_llm`: an environment variable cannot name an override's path in its own name; \
         set the whole table instead, as in \
         `JP_CFG_CONFIG_UNKNOWN_FIELDS_OVERRIDES=:{\"providers.llm\":\"error\"}`"
    );
    assert_eq!(
        partial.config.unknown_fields.overrides,
        Some(overrides(&[]))
    );
}

/// A later layer adds its entries to an earlier one's, and replaces the entry
/// for a path both name.
#[test]
fn a_later_layer_merges_its_overrides_by_path() {
    let mut base = PartialAppConfig::empty();
    base.config.unknown_fields.overrides = Some(overrides(&[
        ("providers.llm", UnknownFieldAction::Ignore),
        ("style", UnknownFieldAction::Reject),
    ]));

    let mut layer = PartialAppConfig::empty();
    layer.config.unknown_fields.overrides = Some(overrides(&[
        ("style", UnknownFieldAction::Notify),
        ("editor", UnknownFieldAction::Ignore),
    ]));

    base.merge(&(), layer).unwrap();

    assert_eq!(
        base.config.unknown_fields.overrides,
        Some(overrides(&[
            ("providers.llm", UnknownFieldAction::Ignore),
            ("style", UnknownFieldAction::Notify),
            ("editor", UnknownFieldAction::Ignore),
        ]))
    );
}

/// A plugin reads the section out of the configuration the host serializes for
/// it, so the spelling on the wire is what `doc::unknown` has to read.
#[test]
fn the_section_serializes_the_way_a_plugin_reads_it() {
    let mut partial = PartialAppConfig::new_test();
    partial.config.unknown_fields.default = Some(UnknownFieldAction::Reject);
    partial.config.unknown_fields.overrides =
        Some(overrides(&[("providers.llm", UnknownFieldAction::Ignore)]));

    let config = build(partial).unwrap();

    assert_eq!(
        serde_json::to_value(config.to_partial().config).unwrap(),
        json!({
            "unknown_fields": {
                "default": "error",
                "overrides": { "providers.llm": "ignore" }
            }
        })
    );
}

/// The section decides how one load treats its unknown keys, so a config delta
/// stored in a conversation never carries it.
#[test]
fn an_app_config_delta_drops_the_section() {
    let prev = PartialAppConfig::empty();
    let mut next = PartialAppConfig::empty();
    next.config.unknown_fields.default = Some(UnknownFieldAction::Reject);

    let delta = prev.delta(next);

    assert_eq!(delta.config, PartialMetaConfig::default());
}
