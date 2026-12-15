use std::iter;

use pretty_assertions::assert_eq;
use schematic::PartialConfig as _;
use serde_json::json;
use test_log::test;

use super::*;
use crate::{
    PartialAppConfig, assignment::AssignKeyValue as _, meta::UnknownFieldAction as Action,
};

fn paths(keys: &[Vec<String>]) -> Vec<String> {
    keys.iter().map(|key| key.join(".")).collect()
}

fn file(path: &str) -> UnknownField {
    UnknownField {
        path: path.split('.').map(str::to_owned).collect(),
        unsplit_tail: false,
        source: Source::File(PathBuf::from("config.toml")),
    }
}

/// A key from `JP_CFG_UNKNOWN`: `path` split on `.`, its last segment being the
/// part of the variable's name that no field name split.
fn env(path: &str) -> UnknownField {
    UnknownField {
        path: path.split('.').map(str::to_owned).collect(),
        unsplit_tail: true,
        source: Source::Env("JP_CFG_UNKNOWN".to_owned()),
    }
}

fn settings(
    default: UnknownFieldAction,
    overrides: &[(&str, UnknownFieldAction)],
) -> PartialUnknownFieldsConfig {
    PartialUnknownFieldsConfig {
        default: Some(default),
        overrides: Some(overrides.iter().copied().collect()),
    }
}

#[test]
fn unknown_keys_reports_the_full_path_of_each_key() {
    let value = json!({
        "gone_top": true,
        "style": {
            "code": { "color": true, "gone_leaf": 99 }
        },
        "conversation": {
            "compaction": { "rules": [{ "keep_last": 1 }, { "gone_in_list": 1 }] }
        }
    });

    assert_eq!(paths(&unknown_keys(&value)), [
        "gone_top",
        "style.code.gone_leaf",
        "conversation.compaction.rules.1.gone_in_list",
    ]);
}

/// A key in a tool, in its access rules, in the wrapper stating how a rule list
/// merges, and in a compaction policy table is reported like any other: the
/// types holding them read leniently.
#[test]
fn unknown_keys_reports_keys_in_tool_settings_and_policy_tables() {
    let value = json!({
        "conversation": {
            "tools": {
                "*": { "rnu": "ask" },
                "bash": {
                    "rnu": "ask",
                    "enable": { "state": true, "alow_toggle": "never" },
                    "access": {
                        "fs": { "value": [{ "path": ".", "raed": true }], "dedpu": true }
                    }
                }
            },
            "compaction": {
                "rules": [{ "tool_calls": { "policy": "strip-responses", "oer": "1MB" } }]
            }
        }
    });

    assert_eq!(paths(&unknown_keys(&value)), [
        "conversation.tools.*.rnu",
        "conversation.tools.bash.rnu",
        "conversation.tools.bash.enable.alow_toggle",
        "conversation.tools.bash.access.fs.dedpu",
        "conversation.tools.bash.access.fs.0.raed",
        "conversation.compaction.rules.0.tool_calls.oer",
    ]);
}

/// The types marked as rejecting unknown keys, by where they sit.
///
/// Pinned in full: marking another type changes which keys fail a load by
/// default.
#[test]
fn the_rejecting_paths_are_plugin_and_mcp_server_settings() {
    assert_eq!(paths(&rejecting_paths(&AppConfig::schema())), [
        "plugins.command.*",
        "providers.mcp.*",
    ]);
}

#[test]
fn check_notifies_about_every_field_by_default() {
    let fields = vec![file("assistant.nmae"), file("conversation.tools.bash.rnu")];

    let unset = check(fields.clone(), &PartialUnknownFieldsConfig::default()).unwrap();
    let notify = check(fields.clone(), &settings(Action::Notify, &[])).unwrap();

    assert_eq!(unset, fields);
    assert_eq!(notify, fields);
}

#[test]
fn check_with_default_ignore_notifies_about_nothing() {
    let fields = vec![file("assistant.nmae"), file("style.gone")];

    assert_eq!(check(fields, &settings(Action::Ignore, &[])).unwrap(), []);
}

#[test]
fn check_with_default_error_rejects_every_field() {
    let fields = vec![file("assistant.nmae"), env("style.gone")];

    let error = check(fields, &settings(Action::Reject, &[])).unwrap_err();

    assert_eq!(
        error.to_string(),
        "unknown configuration fields:\n- `assistant.nmae` in config.toml\n- `style.gone` in \
         `JP_CFG_UNKNOWN`\nFix or remove them. To load a configuration that needs them, give each \
         one an entry in `config.unknown_fields.overrides` set to `notify` or `ignore`."
    );
}

#[test]
fn check_with_default_error_accepts_a_load_without_unknown_fields() {
    assert_eq!(check(vec![], &settings(Action::Reject, &[])).unwrap(), []);
}

/// A rejected load reports only the rejected fields: the ones it would have
/// notified about are beside the point once the run stops.
#[test]
fn check_reports_only_the_rejected_fields_of_a_rejected_load() {
    let fields = vec![file("assistant.nmae"), file("style.gone")];

    let error = check(
        fields,
        &settings(Action::Notify, &[("style", Action::Reject)]),
    )
    .unwrap_err();

    assert!(matches!(
        error,
        Error::UnknownFields(Rejected(rejected)) if rejected == [file("style.gone")]
    ));
}

#[test]
fn an_override_covers_the_key_it_names_and_every_key_below_it() {
    let overrides = [
        ("providers.llm.acme", Action::Ignore),
        ("style.*.gone", Action::Ignore),
    ];
    let covered = vec![
        file("providers.llm.acme"),
        file("providers.llm.acme.base_url"),
        file("style.code.gone"),
        file("style.code.gone.deeper"),
    ];
    let uncovered = vec![
        file("providers.llm.acme_two"),
        file("providers.llm"),
        file("style.gone"),
    ];

    assert_eq!(
        check(covered, &settings(Action::Reject, &overrides)).unwrap(),
        []
    );
    assert_eq!(
        check(uncovered.clone(), &settings(Action::Notify, &overrides)).unwrap(),
        uncovered
    );
}

#[test]
fn the_longest_override_covering_a_key_decides() {
    let overrides = [
        ("providers", Action::Reject),
        ("providers.llm", Action::Ignore),
        ("providers.llm.acme.base_url", Action::Notify),
    ];
    let settings = settings(Action::Notify, &overrides);

    assert_eq!(
        action_for(&file("providers.tts"), &settings),
        Action::Reject
    );
    assert_eq!(
        action_for(&file("providers.llm.acme.auth"), &settings),
        Action::Ignore
    );
    assert_eq!(
        action_for(&file("providers.llm.acme.base_url"), &settings),
        Action::Notify
    );
}

/// Order in the table does not decide between a named segment and a `*`.
#[test]
fn a_named_segment_outranks_a_wildcard_of_the_same_length() {
    let field = file("style.code.gone");

    for overrides in [
        [
            ("style.code.gone", Action::Ignore),
            ("style.*.gone", Action::Reject),
        ],
        [
            ("style.*.gone", Action::Reject),
            ("style.code.gone", Action::Ignore),
        ],
    ] {
        assert_eq!(
            action_for(&field, &settings(Action::Notify, &overrides)),
            Action::Ignore
        );
    }
}

/// Of two equally specific entries, the one set last decides, also when a later
/// layer sets an entry an earlier layer declared first.
#[test]
fn of_two_equally_specific_overrides_the_one_set_last_decides_across_layers() {
    let field = file("conversation.tools.bash.style");

    let mut layered = PartialAppConfig::empty();
    layered.config.unknown_fields.overrides = Some(
        [
            ("conversation.tools.*.style", Action::Ignore),
            ("conversation.tools.bash.*", Action::Ignore),
        ]
        .into_iter()
        .collect(),
    );

    let mut later = PartialAppConfig::empty();
    later.config.unknown_fields.overrides =
        Some(iter::once(("conversation.tools.*.style", Action::Reject)).collect());
    layered.merge(&(), later).unwrap();

    assert_eq!(
        action_for(&field, &layered.config.unknown_fields),
        Action::Reject
    );

    let mut assigned = PartialAppConfig::empty();
    for assignment in [
        "config.unknown_fields.overrides.conversation.tools.*.style=ignore",
        "config.unknown_fields.overrides.conversation.tools.bash.*=ignore",
        "config.unknown_fields.overrides.conversation.tools.*.style=error",
    ] {
        assigned.assign_strict(assignment.parse().unwrap()).unwrap();
    }

    assert_eq!(
        action_for(&field, &assigned.config.unknown_fields),
        Action::Reject
    );
}

/// An `error` entry exists to protect the keys below its path, so one whose
/// path names nothing this JP knows is almost always a typo.
/// `notify` and `ignore` entries name keys this JP does not know on purpose, so
/// they are left alone.
#[test]
fn unknown_overrides_names_error_entries_that_cover_no_field() {
    let overrides: UnknownFieldOverrides = [
        ("conversation.tols", Action::Reject),
        ("conversation.tools", Action::Reject),
        ("conversation.tools.*.sandbox", Action::Reject),
        ("conversation.tools.*.run", Action::Reject),
        ("conversation.tools.bash.options.anything", Action::Reject),
        (
            "conversation.tools.bash.parameters.cmd.items.items.type",
            Action::Reject,
        ),
        ("conversation.compaction.rules.0.keep_last", Action::Reject),
        ("plugins.command.*", Action::Reject),
        ("providers.mcp.kagi.checksum.value", Action::Reject),
        ("assistant.name.deeper", Action::Reject),
        ("providers.llm.acme", Action::Ignore),
        ("style.gone", Action::Notify),
    ]
    .into_iter()
    .collect();

    assert_eq!(unknown_overrides(&overrides), [
        "conversation.tols",
        "conversation.tools.*.sandbox",
        "assistant.name.deeper",
    ]);
}

/// A misspelled `run` or `checksum` on a plugin or an MCP server runs a binary
/// the configuration meant to refuse or verify, so those keys fail the load
/// unless an override names them.
#[test]
fn plugin_and_mcp_server_settings_are_rejected_by_default() {
    for path in [
        "plugins.command.serve-web.rnu",
        "plugins.command.*.rnu",
        "plugins.command.serve-web.checksum.vlaue",
        "providers.mcp.bookworm.cheksum",
    ] {
        for default in [Action::Notify, Action::Ignore] {
            assert_eq!(
                action_for(&file(path), &settings(default, &[])),
                Action::Reject,
                "{path}"
            );
        }
    }
}

/// The default for every other key, a tool's included, is `default`.
#[test]
fn tool_settings_take_the_default_action() {
    for path in [
        "conversation.tools.bash.rnu",
        "conversation.tools.bash.access.fs.0.raed",
        "conversation.compaction.rules.0.tool_calls.oer",
        "plugins.gone",
        "providers.gone",
    ] {
        assert_eq!(
            action_for(&file(path), &settings(Action::Notify, &[])),
            Action::Notify
        );
    }
}

#[test]
fn an_override_shorter_than_a_rejecting_path_does_not_relax_it() {
    let field = file("plugins.command.serve-web.rnu");

    for pattern in ["plugins", "plugins.command", "*"] {
        let settings = settings(Action::Ignore, &[(pattern, Action::Ignore)]);

        assert_eq!(action_for(&field, &settings), Action::Reject, "{pattern}");
    }
}

/// An override as long as the rejecting path wins the tie, so a user can lower
/// every plugin's unknown keys at once, or one key of one plugin.
#[test]
fn an_override_at_least_as_long_as_a_rejecting_path_relaxes_it() {
    let field = file("plugins.command.serve-web.rnu");

    for (pattern, action) in [
        ("plugins.command.*", Action::Notify),
        ("plugins.command.serve-web", Action::Ignore),
        ("plugins.command.*.rnu", Action::Ignore),
        ("plugins.command.serve-web.rnu", Action::Notify),
    ] {
        let settings = settings(Action::Reject, &[(pattern, action)]);

        assert_eq!(action_for(&field, &settings), action, "{pattern}");
    }
}

/// An environment variable's unknown tail is covered when any way of splitting
/// it on `_` is.
#[test]
fn an_override_covers_an_unsplit_tail_under_some_split_of_it() {
    let field = env("style.gone_deeper");

    for (pattern, covered) in [
        ("style", true),
        ("style.gone", true),
        ("style.gone_deeper", true),
        ("style.gone.deeper", true),
        ("style.*", true),
        ("style.*.deeper", true),
        ("style.gone.*", true),
        ("style.goner", false),
        ("style.deeper", false),
        ("style.gone.deeper.more", false),
        ("style.*.*.*", false),
        ("code.gone", false),
    ] {
        let action = action_for(
            &field,
            &settings(Action::Notify, &[(pattern, Action::Ignore)]),
        );

        assert_eq!(action == Action::Ignore, covered, "{pattern}");
    }
}

/// The segments an assignment recognized match one to one, so a rejecting path
/// applies to an environment variable as it does to a file.
#[test]
fn a_rejecting_path_covers_a_key_from_an_environment_variable() {
    let field = env("plugins.command.serve-web.rnu");

    assert_eq!(
        action_for(&field, &settings(Action::Notify, &[])),
        Action::Reject
    );
    assert_eq!(
        action_for(
            &field,
            &settings(Action::Notify, &[("plugins.command.*.rnu", Action::Ignore)])
        ),
        Action::Ignore
    );
}
