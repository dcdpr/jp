use assert_matches::assert_matches;
use schematic::{SchemaBuilder, SchemaType, schema::LiteralValue};
use serde_json::json;

use super::*;
use crate::{
    PartialAppConfig,
    conversation::tool::{size_threshold::SizeThreshold, style::InlineResults},
    types::{byte_size::ByteSize, json_value::JsonValue},
    util::build,
};

/// Build a config from `assignments`, each written as `--cfg` takes it.
fn build_assigned(assignments: &[&str]) -> Result<crate::AppConfig, String> {
    use crate::assignment::{AssignKeyValue as _, KvAssignment};

    let mut partial = PartialAppConfig::new_test();
    for assignment in assignments {
        partial
            .assign_strict(assignment.parse::<KvAssignment>().unwrap())
            .unwrap();
    }
    build(partial).map_err(|error| error.to_string())
}

/// A tool that runs as a subprocess can be asked to format its own arguments.
#[test]
fn parameters_tool_is_accepted_on_local_and_command_tools() {
    let config = build_assigned(&[
        "conversation.tools.ticket_create.source=plugin.command.ticket.create",
        "conversation.tools.ticket_create.style.parameters=tool",
        "conversation.tools.word_count.source=local",
        "conversation.tools.word_count.command=wc",
        "conversation.tools.word_count.style.parameters=tool",
    ])
    .unwrap();

    for name in ["ticket_create", "word_count"] {
        assert_eq!(
            config
                .conversation
                .tools
                .get(name)
                .unwrap()
                .style()
                .parameters,
            style::ParametersStyle::Tool
        );
    }
}

/// A builtin or MCP tool has nothing JP can ask to format its arguments, and a
/// call announced by an empty formatter would show no arguments at all.
#[test]
fn parameters_tool_is_rejected_on_an_mcp_tool() {
    let error = build_assigned(&[
        "conversation.tools.notes.source=mcp.grizzly",
        "conversation.tools.notes.style.parameters=tool",
    ])
    .unwrap_err();

    assert!(
        error.contains(
            "conversation.tools.notes: `style.parameters = \"tool\"` is only supported on local \
             and command plugin tools, but 'notes' is a mcp tool"
        ),
        "unexpected error: {error}"
    );
}

/// The `'*'` block reaches every tool without a style of its own, so setting
/// `tool` there is rejected when a builtin or MCP tool would inherit it.
#[test]
fn parameters_tool_in_the_defaults_is_rejected_when_an_mcp_tool_inherits_it() {
    let error = build_assigned(&[
        "conversation.tools.*.style.parameters=tool",
        "conversation.tools.notes.source=mcp.grizzly",
    ])
    .unwrap_err();

    assert!(
        error.contains(
            "conversation.tools.'*'.style.parameters: `tool` is only supported on local and \
             command plugin tools, but 'notes' is a mcp tool that inherits it; set it on each \
             tool instead"
        ),
        "unexpected error: {error}"
    );
}

#[test]
fn parameters_tool_in_the_defaults_is_accepted_when_only_subprocess_tools_inherit_it() {
    let config = build_assigned(&[
        "conversation.tools.*.style.parameters=tool",
        "conversation.tools.ticket_create.source=plugin.command.ticket.create",
    ]);

    assert!(config.is_ok(), "{config:?}");
}

/// A tool opting out of the progress window keeps that answer through the whole
/// loader, not just when the style is built in memory.
///
/// The per-tool style is filled field-by-field from the `'*'` block at
/// partial-merge time, so a tool that sets one style key takes the rest from
/// the defaults — and the key it did set has to survive that fill.
#[test]
fn a_tool_keeps_its_own_print_stderr_through_the_loader() {
    let loaded: PartialAppConfig = toml::from_str(
        r#"
[conversation.tools.'*']
run = "allow"

[conversation.tools.'*'.style]
inline_results = "off"

[conversation.tools.loud]
source = "local"
run = "allow"

[conversation.tools.quiet]
source = "local"
run = "allow"

[conversation.tools.quiet.style]
print_stderr = false
"#,
    )
    .expect("the fixture parses");

    // Only the tool tree comes from TOML; the rest is whatever a test config
    // needs to resolve at all.
    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools = loaded.conversation.tools;

    let config = build(partial).expect("the fixture resolves");
    let tools = &config.conversation.tools;

    assert!(
        !tools
            .get("quiet")
            .expect("quiet is configured")
            .style()
            .print_stderr,
        "a tool setting print_stderr = false must keep it"
    );
    assert!(
        tools
            .get("loud")
            .expect("loud is configured")
            .style()
            .print_stderr,
        "a tool setting nothing takes the default"
    );

    // The `'*'` fill still reaches the opted-out tool's other fields, which is
    // the interaction that could silently drop the key it did set.
    assert_eq!(
        tools
            .get("quiet")
            .expect("quiet is configured")
            .style()
            .inline_results,
        InlineResults::Off,
        "the '*' block still fills the fields the tool left out"
    );
}

/// A tool opting out of the reasoning region keeps that answer through the
/// whole loader, and a tool that says nothing joins.
///
/// The fixture is the shape the repository's own tool files use: a `style`
/// block naming `joins_reasoning` alongside other keys, which has to
/// deserialize and then survive the field-by-field fill from `'*'`.
#[test]
fn a_tool_keeps_its_own_joins_reasoning_through_the_loader() {
    let loaded: PartialAppConfig = toml::from_str(
        r#"
[conversation.tools.'*']
run = "allow"

[conversation.tools.'*'.style]
inline_results = "off"

[conversation.tools.reader]
source = "local"

[conversation.tools.differ]
source = "local"

[conversation.tools.differ.style]
results_file_link = "off"
joins_reasoning = false
"#,
    )
    .expect("the fixture parses");

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools = loaded.conversation.tools;

    let config = build(partial).expect("the fixture resolves");
    let tools = &config.conversation.tools;

    assert!(
        !tools
            .get("differ")
            .expect("differ is configured")
            .style()
            .joins_reasoning,
        "a tool setting joins_reasoning = false must keep it"
    );
    assert!(
        tools
            .get("reader")
            .expect("reader is configured")
            .style()
            .joins_reasoning,
        "a tool setting nothing joins the region"
    );
    assert_eq!(
        tools
            .get("differ")
            .expect("differ is configured")
            .style()
            .inline_results,
        InlineResults::Off,
        "the '*' block still fills the fields the tool left out"
    );
}

// `--tool` and `--no-tool` read a comma as the separator between tool names, so
// a tool named `read,write` could never be enabled or disabled from the CLI.
#[test]
fn comma_in_tool_name_is_rejected_by_validation() {
    let mut partial = PartialAppConfig::new_test();
    partial
        .conversation
        .tools
        .tools
        .insert("read,write".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            ..Default::default()
        });

    let err = build(partial).unwrap_err().to_string();
    assert!(
        err.contains("conversation.tools.read,write: a tool name cannot contain a comma"),
        "unexpected error: {err}"
    );
}

#[test]
fn size_threshold_defaults_to_256_kb() {
    let config = build_assigned(&["conversation.tools.word_count.source=local"]).unwrap();

    assert_eq!(
        config
            .conversation
            .tools
            .get("word_count")
            .unwrap()
            .size_threshold(),
        SizeThreshold::Bytes(ByteSize::from_bytes(262_144))
    );
}

// Keep the `#[setting(default = ...)]` literal in sync with
// `SizeThreshold::DEFAULT`.
#[test]
fn configured_default_matches_size_threshold_default() {
    let config = build_assigned(&[]).unwrap();

    assert_eq!(
        config.conversation.tools.defaults.size_threshold,
        SizeThreshold::DEFAULT
    );
}

#[test]
fn size_threshold_on_a_tool_overrides_the_defaults() {
    let config = build_assigned(&[
        "conversation.tools.*.size_threshold=1MB",
        "conversation.tools.word_count.source=local",
        "conversation.tools.expand.source=local",
        "conversation.tools.expand.size_threshold=unlimited",
    ])
    .unwrap();
    let tools = &config.conversation.tools;

    assert_eq!(
        tools.get("word_count").unwrap().size_threshold(),
        SizeThreshold::Bytes(ByteSize::from_bytes(1_048_576))
    );
    assert_eq!(
        tools.get("expand").unwrap().size_threshold(),
        SizeThreshold::Unlimited
    );
}

#[test]
fn size_threshold_accepts_a_json_byte_count() {
    let config = build_assigned(&[
        "conversation.tools.word_count.source=local",
        "conversation.tools.word_count.size_threshold:=4096",
    ])
    .unwrap();

    assert_eq!(
        config
            .conversation
            .tools
            .get("word_count")
            .unwrap()
            .size_threshold(),
        SizeThreshold::Bytes(ByteSize::from_bytes(4096))
    );
}

// `0` means "disabled" elsewhere in configuration, but as a threshold it would
// reduce every response to a bare truncation marker.
#[test]
fn size_threshold_of_zero_is_rejected_with_a_hint() {
    let error = build_assigned(&["conversation.tools.*.size_threshold=0"]).unwrap_err();

    assert!(
        error.contains(
            "conversation.tools.'*'.size_threshold: `0` is below the minimum of `1KB`; set it to \
             `\"unlimited\"` to disable truncation, or set `result = \"skip\"` to omit responses"
        ),
        "unexpected error: {error}"
    );
}

#[test]
fn size_threshold_below_one_kb_on_a_tool_is_rejected() {
    let error = build_assigned(&[
        "conversation.tools.word_count.source=local",
        "conversation.tools.word_count.size_threshold=1023",
    ])
    .unwrap_err();

    assert!(
        error.contains(
            "conversation.tools.word_count.size_threshold: `1023` is below the minimum of `1KB`"
        ),
        "unexpected error: {error}"
    );
}

#[test]
fn size_threshold_of_exactly_one_kb_is_accepted() {
    build_assigned(&["conversation.tools.*.size_threshold=1KB"]).unwrap();
}

#[test]
fn access_on_mcp_tool_is_rejected_by_validation() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{PartialAccessConfig, PartialFsRuleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial
        .conversation
        .tools
        .tools
        .insert("my_mcp".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Mcp {
                server: "server".to_owned(),
                tool: None,
            }),
            access: Some(PartialAccessConfig {
                fs: vec![PartialFsRuleConfig {
                    path: Some(".".to_owned()),
                    read: Some(true),
                    ..Default::default()
                }]
                .into(),
                ..Default::default()
            }),
            ..Default::default()
        });

    let err = build(partial).unwrap_err().to_string();
    assert!(
        err.contains(
            "conversation.tools.my_mcp: `access` is only supported on local and command plugin \
             tools, but 'my_mcp' is a mcp tool"
        ),
        "unexpected error: {err}"
    );
}

/// A command plugin tool is a subprocess like a local tool, so it takes the
/// same grants.
#[test]
fn access_on_command_tool_is_accepted_by_validation() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{PartialAccessConfig, PartialFsRuleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial
        .conversation
        .tools
        .tools
        .insert("ticket_create".to_owned(), PartialToolConfig {
            source: Some(ToolSource::CommandPlugin {
                plugin: "ticket".to_owned(),
                tool: Some("create".to_owned()),
            }),
            access: Some(PartialAccessConfig {
                fs: vec![PartialFsRuleConfig {
                    path: Some(".".to_owned()),
                    read: Some(true),
                    ..Default::default()
                }]
                .into(),
                ..Default::default()
            }),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let access = config
        .conversation
        .tools
        .get("ticket_create")
        .unwrap()
        .access()
        .expect("the tool's own grants")
        .clone();

    assert_eq!(access.fs.len(), 1);
    assert_eq!(access.fs[0].path, ".");
}

/// A `'*'` block restricts every subprocess-backed tool, command plugin tools
/// included: one left out would run unrestricted under a policy the user
/// believes covers it.
#[test]
fn defaults_access_applies_to_a_command_tool_without_its_own() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{PartialAccessConfig, PartialFsRuleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.access = Some(PartialAccessConfig {
        fs: vec![PartialFsRuleConfig {
            path: Some("src".to_owned()),
            read: Some(true),
            ..Default::default()
        }]
        .into(),
        ..Default::default()
    });
    partial
        .conversation
        .tools
        .tools
        .insert("ticket_create".to_owned(), PartialToolConfig {
            source: Some(ToolSource::CommandPlugin {
                plugin: "ticket".to_owned(),
                tool: Some("create".to_owned()),
            }),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let access = config
        .conversation
        .tools
        .get("ticket_create")
        .unwrap()
        .access()
        .expect("inherited from the '*' block")
        .clone();

    assert_eq!(access.fs.len(), 1);
    assert_eq!(access.fs[0].path, "src");
    assert_eq!(access.fs[0].read, Some(true));
}

#[test]
fn access_on_local_tool_is_accepted_by_validation() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{PartialAccessConfig, PartialFsRuleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial
        .conversation
        .tools
        .tools
        .insert("my_local".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            access: Some(PartialAccessConfig {
                fs: vec![PartialFsRuleConfig {
                    path: Some(".".to_owned()),
                    read: Some(true),
                    ..Default::default()
                }]
                .into(),
                ..Default::default()
            }),
            ..Default::default()
        });

    assert!(build(partial).is_ok());
}

/// A `'*'` block is the policy for a local tool that declares none of its own.
#[test]
fn defaults_access_applies_to_a_local_tool_without_its_own() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{PartialAccessConfig, PartialFsRuleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.access = Some(PartialAccessConfig {
        fs: vec![PartialFsRuleConfig {
            path: Some("src".to_owned()),
            read: Some(true),
            ..Default::default()
        }]
        .into(),
        ..Default::default()
    });
    partial
        .conversation
        .tools
        .tools
        .insert("my_local".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let access = config
        .conversation
        .tools
        .get("my_local")
        .unwrap()
        .access()
        .expect("inherited from the '*' block")
        .clone();

    assert_eq!(access.fs.len(), 1);
    assert_eq!(access.fs[0].path, "src");
    assert_eq!(access.fs[0].read, Some(true));
}

/// A tool's own rules are the whole policy: the `'*'` rules are not appended,
/// so a tool can narrow what the defaults grant.
#[test]
fn tool_access_replaces_the_defaults_instead_of_appending() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{PartialAccessConfig, PartialFsRuleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.access = Some(PartialAccessConfig {
        fs: vec![PartialFsRuleConfig {
            path: Some(".".to_owned()),
            read: Some(true),
            write: Some(true),
            ..Default::default()
        }]
        .into(),
        ..Default::default()
    });
    partial
        .conversation
        .tools
        .tools
        .insert("my_local".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            access: Some(PartialAccessConfig {
                fs: vec![PartialFsRuleConfig {
                    path: Some("src".to_owned()),
                    read: Some(true),
                    ..Default::default()
                }]
                .into(),
                ..Default::default()
            }),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let access = config
        .conversation
        .tools
        .get("my_local")
        .unwrap()
        .access()
        .expect("declared on the tool")
        .clone();

    assert_eq!(access.fs.len(), 1, "the '*' rule must not be appended");
    assert_eq!(access.fs[0].path, "src");
    assert_eq!(access.fs[0].write, None);
}

/// A block declaring no rules is not a policy — it would read as unrestricted
/// downstream, silently widening past the defaults — so the `'*'` block still
/// applies.
#[test]
fn an_empty_tool_access_block_still_inherits_the_defaults() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{PartialAccessConfig, PartialFsRuleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.access = Some(PartialAccessConfig {
        fs: vec![PartialFsRuleConfig {
            path: Some("src".to_owned()),
            read: Some(true),
            ..Default::default()
        }]
        .into(),
        ..Default::default()
    });
    partial
        .conversation
        .tools
        .tools
        .insert("my_local".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            access: Some(PartialAccessConfig::default()),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let access = config
        .conversation
        .tools
        .get("my_local")
        .unwrap()
        .access()
        .expect("inherited from the '*' block")
        .clone();

    assert_eq!(access.fs.len(), 1);
    assert_eq!(access.fs[0].path, "src");
}

/// Replacement is per block, not per resource type: a tool declaring only `fs`
/// rules drops the `'*'` block's `env` rules along with its `fs` rules, and
/// reverts to unrestricted environment access.
#[test]
fn tool_access_drops_the_defaults_env_rules_it_does_not_restate() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{
            PartialAccessConfig, PartialEnvRuleConfig, PartialFsRuleConfig,
        },
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.access = Some(PartialAccessConfig {
        env: vec![PartialEnvRuleConfig {
            name: Some("AWS_*".to_owned()),
            read: Some(true),
        }]
        .into(),
        ..Default::default()
    });
    partial
        .conversation
        .tools
        .tools
        .insert("my_local".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            access: Some(PartialAccessConfig {
                fs: vec![PartialFsRuleConfig {
                    path: Some("src".to_owned()),
                    read: Some(true),
                    ..Default::default()
                }]
                .into(),
                ..Default::default()
            }),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let access = config
        .conversation
        .tools
        .get("my_local")
        .unwrap()
        .access()
        .expect("declared on the tool")
        .clone();

    assert_eq!(access.fs.len(), 1);
    assert!(
        access.env.is_empty(),
        "the '*' env rules must not survive alongside the tool's own fs rules"
    );
}

/// A block holding only `env` rules is a policy like any other, so a local tool
/// declaring nothing inherits it.
#[test]
fn defaults_access_with_only_env_rules_applies_to_a_local_tool() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{PartialAccessConfig, PartialEnvRuleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.access = Some(PartialAccessConfig {
        env: vec![PartialEnvRuleConfig {
            name: Some("AWS_*".to_owned()),
            read: Some(true),
        }]
        .into(),
        ..Default::default()
    });
    partial
        .conversation
        .tools
        .tools
        .insert("my_local".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let access = config
        .conversation
        .tools
        .get("my_local")
        .unwrap()
        .access()
        .expect("inherited from the '*' block")
        .clone();

    assert_eq!(access.env.len(), 1);
    assert_eq!(access.env[0].name, "AWS_*");
    assert!(access.fs.is_empty(), "the '*' block restricts no path");
}

/// The `'*'` block names no tool, so it passes over the sources that cannot
/// consume grants rather than failing the config the way a tool-level
/// declaration does.
#[test]
fn defaults_access_passes_over_builtin_and_mcp_tools() {
    use crate::{
        PartialAppConfig,
        conversation::tool::access::{PartialAccessConfig, PartialFsRuleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.access = Some(PartialAccessConfig {
        fs: vec![PartialFsRuleConfig {
            path: Some("src".to_owned()),
            read: Some(true),
            ..Default::default()
        }]
        .into(),
        ..Default::default()
    });
    partial
        .conversation
        .tools
        .tools
        .insert("my_mcp".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Mcp {
                server: "server".to_owned(),
                tool: None,
            }),
            ..Default::default()
        });
    partial
        .conversation
        .tools
        .tools
        .insert("my_builtin".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            ..Default::default()
        });

    let config = build(partial).expect("a '*' block must not fail a config with mcp tools");
    let tools = &config.conversation.tools;

    assert!(tools.get("my_mcp").unwrap().access().is_none());
    assert!(tools.get("my_builtin").unwrap().access().is_none());
}

#[test]
fn tool_style_fills_unset_fields_from_the_global_defaults() {
    use crate::{
        PartialAppConfig,
        conversation::tool::style::{InlineResults, PartialDisplayStyleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.style.hidden = Some(true);
    partial
        .conversation
        .tools
        .tools
        .insert("my_tool".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            style: Some(PartialDisplayStyleConfig {
                inline_results: Some(InlineResults::Full),
                ..Default::default()
            }),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let tool = config.conversation.tools.get("my_tool").unwrap();

    assert!(tool.style().hidden);
    assert_eq!(tool.style().inline_results, InlineResults::Full);
}

#[test]
fn tool_style_overrides_the_global_default_per_field() {
    use crate::{
        PartialAppConfig,
        conversation::tool::style::{InlineResults, PartialDisplayStyleConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.style.hidden = Some(true);
    partial.conversation.tools.defaults.style.inline_results = Some(InlineResults::Off);
    partial
        .conversation
        .tools
        .tools
        .insert("my_tool".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            style: Some(PartialDisplayStyleConfig {
                hidden: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let tool = config.conversation.tools.get("my_tool").unwrap();

    assert!(!tool.style().hidden);
    assert_eq!(tool.style().inline_results, InlineResults::Off);
}

#[test]
fn resolved_tool_style_omits_fields_taken_from_the_global_defaults() {
    use crate::{PartialAppConfig, conversation::tool::style::InlineResults, util::build};

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.style.hidden = Some(true);
    partial
        .conversation
        .tools
        .tools
        .insert("my_tool".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            style: Some(PartialDisplayStyleConfig {
                inline_results: Some(InlineResults::Full),
                ..Default::default()
            }),
            ..Default::default()
        });

    let round_tripped = build(partial).unwrap().conversation.tools.to_partial();

    assert_eq!(round_tripped.defaults.style.hidden, Some(true));
    assert_eq!(
        round_tripped.tools.get("my_tool").unwrap().style,
        Some(PartialDisplayStyleConfig {
            inline_results: Some(InlineResults::Full),
            ..Default::default()
        }),
        "only the field the tool asked for survives the round-trip"
    );
}

#[test]
fn a_global_style_change_reaches_a_tool_through_a_resolved_config() {
    use crate::{PartialAppConfig, conversation::tool::style::InlineResults, util::build};

    // A conversation's config layer is a resolved config put back through
    // `to_partial` (`ConversationStream::config`). A `*` change layered on top
    // of it has to reach a tool that never set `hidden` itself.
    let mut partial = PartialAppConfig::new_test();
    partial
        .conversation
        .tools
        .tools
        .insert("my_tool".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            style: Some(PartialDisplayStyleConfig {
                inline_results: Some(InlineResults::Full),
                ..Default::default()
            }),
            ..Default::default()
        });

    let mut layered = build(partial).unwrap().to_partial();
    layered.conversation.tools.defaults.style.hidden = Some(true);

    let config = build(layered).unwrap();
    let tool = config.conversation.tools.get("my_tool").unwrap();

    assert!(tool.style().hidden);
    assert_eq!(tool.style().inline_results, InlineResults::Full);
}

#[test]
fn a_global_style_change_is_not_recorded_as_a_per_tool_override() {
    use crate::{PartialAppConfig, conversation::tool::style::InlineResults, util::build};

    // The conversation stream records the diff between its own config and the
    // invocation's (`get_config_delta_from_cli`). A `*`-only change must not
    // enter that diff as a key of the tool's own, or a later `*` change can
    // never override it again.
    let mut before = PartialAppConfig::new_test();
    before
        .conversation
        .tools
        .tools
        .insert("my_tool".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            style: Some(PartialDisplayStyleConfig {
                inline_results: Some(InlineResults::Full),
                ..Default::default()
            }),
            ..Default::default()
        });

    let mut after = before.clone();
    after.conversation.tools.defaults.style.hidden = Some(true);

    let before = build(before).unwrap().to_partial();
    let after = build(after).unwrap().to_partial();
    let delta = before.delta(after);

    assert_eq!(delta.conversation.tools.defaults.style.hidden, Some(true));
    assert!(
        delta.conversation.tools.tools.is_empty(),
        "the tool inherited the change, it did not make one: {:?}",
        delta.conversation.tools.tools
    );
}

#[test]
fn test_enable_config_from_bool() {
    assert_eq!(PartialEnableConfig::from(true), PartialEnableConfig::ON);
    assert_eq!(PartialEnableConfig::from(false), PartialEnableConfig::OFF);
}

#[test]
fn test_enable_config_from_str() {
    assert_eq!(
        "true".parse::<PartialEnableConfig>(),
        Ok(PartialEnableConfig::ON)
    );
    assert_eq!(
        "on".parse::<PartialEnableConfig>(),
        Ok(PartialEnableConfig::ON)
    );
    assert_eq!(
        "false".parse::<PartialEnableConfig>(),
        Ok(PartialEnableConfig::OFF)
    );
    assert_eq!(
        "off".parse::<PartialEnableConfig>(),
        Ok(PartialEnableConfig::OFF)
    );
    // Legacy `always` is locked-on; legacy `explicit` is off-unless-named.
    assert_eq!(
        "always".parse::<PartialEnableConfig>(),
        Ok(PartialEnableConfig::LOCKED_ON)
    );
    assert_eq!(
        "explicit".parse::<PartialEnableConfig>(),
        Ok(PartialEnableConfig {
            state: Some(false),
            allow_toggle: Some(AllowToggle::IfNamed),
        })
    );
    assert!("invalid".parse::<PartialEnableConfig>().is_err());
}

#[test]
fn test_enable_config_serialize() {
    // Output is always the table form (auto-derived), carrying only the fields
    // that are set. The bool / legacy-string forms are input-only.
    assert_eq!(
        serde_json::to_value(PartialEnableConfig::ON).unwrap(),
        json!({ "state": true, "allow_toggle": "any" })
    );
    assert_eq!(
        serde_json::to_value(PartialEnableConfig::OFF).unwrap(),
        json!({ "state": false, "allow_toggle": "any" })
    );
    assert_eq!(
        serde_json::to_value(PartialEnableConfig::LOCKED_ON).unwrap(),
        json!({ "state": true, "allow_toggle": "never" })
    );
    assert_eq!(
        serde_json::to_value(PartialEnableConfig::LOCKED_OFF).unwrap(),
        json!({ "state": false, "allow_toggle": "never" })
    );

    // Unset fields are omitted, preserving inheritance from lower layers.
    assert_eq!(
        serde_json::to_value(PartialEnableConfig {
            state: Some(true),
            allow_toggle: None,
        })
        .unwrap(),
        json!({ "state": true })
    );
    assert_eq!(
        serde_json::to_value(PartialEnableConfig {
            state: None,
            allow_toggle: Some(AllowToggle::IfNamed),
        })
        .unwrap(),
        json!({ "allow_toggle": "if_named" })
    );
    assert_eq!(
        serde_json::to_value(PartialEnableConfig::default()).unwrap(),
        json!({})
    );
}

#[test]
fn test_enable_config_deserialize() {
    // Bool fills both fields.
    assert_eq!(
        serde_json::from_value::<PartialEnableConfig>(json!(true)).unwrap(),
        PartialEnableConfig::ON
    );
    assert_eq!(
        serde_json::from_value::<PartialEnableConfig>(json!(false)).unwrap(),
        PartialEnableConfig::OFF
    );

    // Legacy strings fill both fields.
    assert_eq!(
        serde_json::from_value::<PartialEnableConfig>(json!("on")).unwrap(),
        PartialEnableConfig::ON
    );
    assert_eq!(
        serde_json::from_value::<PartialEnableConfig>(json!("always")).unwrap(),
        PartialEnableConfig::LOCKED_ON
    );
    assert_eq!(
        serde_json::from_value::<PartialEnableConfig>(json!("explicit")).unwrap(),
        PartialEnableConfig {
            state: Some(false),
            allow_toggle: Some(AllowToggle::IfNamed),
        }
    );

    // The table form preserves omitted fields as `None`.
    assert_eq!(
        serde_json::from_value::<PartialEnableConfig>(json!({ "state": true })).unwrap(),
        PartialEnableConfig {
            state: Some(true),
            allow_toggle: None,
        }
    );
    assert_eq!(
        serde_json::from_value::<PartialEnableConfig>(
            json!({ "allow_toggle": "if_named_or_group" })
        )
        .unwrap(),
        PartialEnableConfig {
            state: None,
            allow_toggle: Some(AllowToggle::IfNamedOrGroup),
        }
    );
    assert_eq!(
        serde_json::from_value::<PartialEnableConfig>(
            json!({ "state": false, "allow_toggle": "never" })
        )
        .unwrap(),
        PartialEnableConfig::LOCKED_OFF
    );

    // `any` is the freely-toggleable spelling; legacy `always` is NOT accepted
    // for `allow_toggle` (as a top-level value it means locked-on instead).
    assert_eq!(
        serde_json::from_value::<PartialEnableConfig>(json!({ "allow_toggle": "any" })).unwrap(),
        PartialEnableConfig {
            state: None,
            allow_toggle: Some(AllowToggle::Always),
        }
    );
    assert!(
        serde_json::from_value::<PartialEnableConfig>(json!({ "allow_toggle": "always" })).is_err()
    );
}

#[test]
fn test_format_mode_survives_merge_with_persona_override() {
    use schematic::PartialConfig as _;

    // Simulate the real-world layering: MCP tool TOML sets `format =
    // "allow"`; persona later sets only `enable = true`. The
    // resulting merged config must still have `format = Allow`.
    let mcp_toml = r#"
source = "local"
enable = false
format = "allow"
command = "just"
"#;
    let persona_toml = r"
enable = true
";

    let mut base: PartialToolConfig = toml::from_str(mcp_toml).unwrap();
    let next: PartialToolConfig = toml::from_str(persona_toml).unwrap();

    base.merge(&(), next).unwrap();

    assert_eq!(base.format, Some(FormatMode::Allow));
    assert_eq!(base.enable, Some(PartialEnableConfig::ON));
}

#[test]
fn test_format_mode_deserializes_from_toml() {
    let toml = r#"
source = "local"
enable = false
format = "allow"
run = "ask"
"#;
    let partial: PartialToolConfig = toml::from_str(toml).unwrap();
    assert_eq!(partial.format, Some(FormatMode::Allow));
    assert_eq!(partial.run, Some(RunMode::Ask));
}

/// `unattended` is the retired spelling of `allow`, and config files written
/// before the rename keep working.
#[test]
fn unattended_reads_as_allow_and_writes_as_allow() {
    let toml = r#"
source = "local"
run = "unattended"
format = "unattended"
result = "unattended"
"#;
    let partial: PartialToolConfig = toml::from_str(toml).unwrap();
    assert_eq!(partial.run, Some(RunMode::Allow));
    assert_eq!(partial.format, Some(FormatMode::Allow));
    assert_eq!(partial.result, Some(ResultMode::Allow));

    let written = serde_json::to_value(&partial).unwrap();
    assert_eq!(written["run"], "allow");
    assert_eq!(written["format"], "allow");
    assert_eq!(written["result"], "allow");
}

#[test]
fn unattended_is_accepted_from_the_command_line() {
    let mut p = PartialToolsConfig::default_values(&()).unwrap().unwrap();

    let kv = KvAssignment::try_from_cli("my_tool.run", "unattended").unwrap();
    p.assign_strict(kv).unwrap();

    assert_eq!(p.tools.get("my_tool").unwrap().run, Some(RunMode::Allow));
}

#[test]
fn test_enable_assign_kv() {
    let mut p = PartialToolConfig::default_values(&()).unwrap().unwrap();

    // Assign via string "true" (bool shorthand fills both fields).
    let kv = KvAssignment::try_from_cli("enable", "true").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.enable, Some(PartialEnableConfig::ON));

    // Assign via legacy string "explicit".
    let kv = KvAssignment::try_from_cli("enable", "explicit").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.enable,
        Some(PartialEnableConfig {
            state: Some(false),
            allow_toggle: Some(AllowToggle::IfNamed),
        })
    );

    // Assign via JSON bool.
    let kv = KvAssignment::try_from_cli("enable:", "false").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.enable, Some(PartialEnableConfig::OFF));

    // Nested assignment of a single subfield preserves the other field.
    let kv = KvAssignment::try_from_cli("enable.allow_toggle", "if_named").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.enable,
        Some(PartialEnableConfig {
            state: Some(false),
            allow_toggle: Some(AllowToggle::IfNamed),
        })
    );

    let kv = KvAssignment::try_from_cli("enable.state", "true").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.enable,
        Some(PartialEnableConfig {
            state: Some(true),
            allow_toggle: Some(AllowToggle::IfNamed),
        })
    );
}

#[test]
fn test_tools_config() {
    assert_matches!(PartialToolsConfig::default_values(&()), Ok(Some(_)));
    assert_matches!(PartialToolConfig::default_values(&()), Ok(Some(_)));

    let mut p = PartialToolsConfig::default_values(&()).unwrap().unwrap();

    p.tools.insert("cargo_check".to_owned(), PartialToolConfig {
        enable: Some(PartialEnableConfig::OFF),
        source: Some(ToolSource::Local { tool: None }),
        ..Default::default()
    });

    let kv = KvAssignment::try_from_cli("cargo_check.enable", "true").unwrap();
    p.assign_strict(kv).unwrap();

    assert_eq!(
        p.tools,
        MergeableMap::from(IndexMap::<_, _>::from_iter(vec![(
            "cargo_check".to_owned(),
            PartialToolConfig {
                enable: Some(PartialEnableConfig::ON),
                source: Some(ToolSource::Local { tool: None }),
                ..Default::default()
            }
        )]))
    );

    let kv = KvAssignment::try_from_cli("foo:", r#"{"source":"builtin"}"#).unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.tools,
        MergeableMap::from(IndexMap::<_, _>::from_iter(vec![
            ("cargo_check".to_owned(), PartialToolConfig {
                enable: Some(PartialEnableConfig::ON),
                source: Some(ToolSource::Local { tool: None }),
                ..Default::default()
            }),
            ("foo".to_owned(), PartialToolConfig {
                source: Some(ToolSource::Builtin { tool: None }),
                ..Default::default()
            })
        ]))
    );
}

/// The tools map takes a strategy, even though its entries are flattened to sit
/// directly under `conversation.tools`, and takes it the same way through TOML
/// and through `--cfg`.
///
/// Flattened, the wrapper's own keys arrive where tool names arrive, so the
/// whole-map assignment has to recognise them as the wrapper's before
/// dispatching them as tool names.
#[test]
fn tools_map_accepts_a_replace_strategy() {
    use crate::types::map::MergedMapStrategy;

    let from_toml: PartialToolsConfig = toml::from_str(
        r#"
        strategy = "replace"

        [value.my_tool]
        source = "builtin"
        "#,
    )
    .expect("a strategy-carrying tools map parses");

    let mut from_cli = PartialToolsConfig::default();
    let kv = KvAssignment::try_from_cli(
        ":",
        r#"{"value":{"my_tool":{"source":"builtin"}},"strategy":"replace"}"#,
    )
    .unwrap();
    from_cli.assign_strict(kv).unwrap();

    for (source, config) in [("toml", &from_toml), ("cfg", &from_cli)] {
        assert!(
            matches!(&config.tools, MergeableMap::Merged(merged)
                if merged.strategy == Some(MergedMapStrategy::Replace)),
            "{source}: expected the declared strategy to survive the flatten: {:?}",
            config.tools
        );
        assert!(
            config.tools.contains_key("my_tool"),
            "{source}: the tool the user declared is the one that lands: {:?}",
            config.tools
        );
        assert!(
            !config.tools.contains_key("value"),
            "{source}: the wrapper's keys are not tool names: {:?}",
            config.tools
        );
    }
}

/// The strategy a config file states is the strategy `--cfg` states.
///
/// The two spellings reach different code — one the map's deserializer, the
/// other the key-value dispatch — and the doc comments advertise the wrapper
/// without saying which of them it is for.
#[test]
fn a_map_strategy_means_the_same_through_cfg_as_through_toml() {
    use crate::types::map::MergedMapStrategy;

    let from_toml: PartialToolsConfig = toml::from_str(
        r#"
        [cargo_check.options]
        value = { profile = "release" }
        strategy = "replace"
        "#,
    )
    .expect("a strategy-carrying options map parses from TOML");

    let mut from_cli = PartialToolsConfig::default();
    let kv = KvAssignment::try_from_cli(
        "cargo_check.options:",
        r#"{"value":{"profile":"release"},"strategy":"replace"}"#,
    )
    .unwrap();
    from_cli.assign_strict(kv).unwrap();

    for (source, config) in [("toml", &from_toml), ("cfg", &from_cli)] {
        let options = &config.tools["cargo_check"].options;

        assert!(
            matches!(options, MergeableMap::Merged(merged)
                if merged.strategy == Some(MergedMapStrategy::Replace)),
            "{source}: the declared strategy is the map's, not an entry: {options:?}"
        );
        assert!(
            options.contains_key("profile"),
            "{source}: the option the user set is the one the tool receives: {options:?}"
        );
        assert!(
            !options.contains_key("strategy"),
            "{source}: the metadata is not an option: {options:?}"
        );
    }
}

/// A conversation delta that drops a nested option key keeps it dropped.
///
/// Options deep-merge, so carrying the new value as a plain entry would put the
/// dropped key back on the fold.
#[test]
fn a_delta_dropping_a_nested_tool_option_folds_back_without_it() {
    let prev: PartialToolsConfig = toml::from_str(
        r#"
        [cargo_check.options.web]
        port = 2000
        host = "0.0.0.0"
        "#,
    )
    .unwrap();
    let next: PartialToolsConfig = toml::from_str(
        r"
        [cargo_check.options.web]
        port = 3000
        ",
    )
    .unwrap();
    let expected = next.tools["cargo_check"].options.clone().into_map();

    let mut unsets = Vec::new();
    let delta = prev.delta_with_unsets(next.clone(), "", &mut unsets);
    let mut with_unsets = prev.clone();
    for path in &unsets {
        with_unsets
            .assign_strict(KvAssignment::unset(path))
            .expect("a reported path is a field");
    }
    with_unsets.merge(&(), delta).unwrap();

    let mut without_unsets = prev.clone();
    without_unsets.merge(&(), prev.delta(next)).unwrap();

    for (how, folded) in [
        ("with unsets", with_unsets),
        ("without unsets", without_unsets),
    ] {
        assert_eq!(
            folded.tools["cargo_check"].options.clone().into_map(),
            expected,
            "{how}"
        );
    }
}

/// Every field of a parameter is reachable by its own path.
///
/// A delta reports a field cleared inside a surviving parameter by path, and
/// clearing runs through assignment, so a field assignment cannot reach is a
/// clear that cannot be replayed.
#[test]
fn a_parameter_field_is_assignable_by_path() {
    let mut config = PartialToolsConfig::default();

    let mut assign = |key: &str, value: &str| {
        let kv = KvAssignment::try_from_cli(key, value).unwrap();
        config.assign_strict(kv).unwrap();
    };

    assign("cargo_check.parameters.cmd.type", "string");
    assign("cargo_check.parameters.cmd.required", "true");
    assign("cargo_check.parameters.cmd.summary", "what to run");
    assign("cargo_check.parameters.cmd.enum:", r#"["check","clippy"]"#);
    assign("cargo_check.parameters.cmd.items.type", "string");
    assign(
        "cargo_check.parameters.opts.properties.quiet.type",
        "boolean",
    );

    let string = Some(PartialOneOrManyTypes::One("string".to_owned()));
    let parameters = &config.tools["cargo_check"].parameters;

    assert_eq!(parameters["cmd"].kind, string);
    assert_eq!(parameters["cmd"].required, Some(true));
    assert_eq!(parameters["cmd"].summary.as_deref(), Some("what to run"));
    assert_eq!(
        parameters["cmd"].enumeration,
        Some(vec![json!("check"), json!("clippy")])
    );
    assert_eq!(
        parameters["cmd"].items.as_ref().map(|items| &items.kind),
        Some(&string)
    );
    assert_eq!(
        parameters["opts"].properties["quiet"].kind,
        Some(PartialOneOrManyTypes::One("boolean".to_owned()))
    );

    // A clear takes the field it names, leaving the parameter holding it.
    config
        .assign_strict(KvAssignment::unset("cargo_check.parameters.cmd.enum"))
        .unwrap();

    let parameters = &config.tools["cargo_check"].parameters;
    assert_eq!(parameters["cmd"].enumeration, None);
    assert_eq!(parameters["cmd"].kind, string);
}

/// A plain tools map keeps merging per key, and a tool may be named `value`.
#[test]
fn tools_map_without_a_strategy_merges_per_key() {
    let config: PartialToolsConfig = toml::from_str(
        r#"
        [value]
        source = "builtin"
        "#,
    )
    .expect("a plain tools map parses");

    assert!(
        matches!(&config.tools, MergeableMap::Map(_)),
        "expected a plain map: {:?}",
        config.tools
    );
    assert!(
        config.tools.contains_key("value"),
        "`value` alone names a tool, since a strategy needs both keys"
    );
}

#[test]
fn mcp_parameter_override_preserves_unset_shape_fields() {
    let partial: PartialToolConfig = toml::from_str(
        r#"
source = "mcp.grizzly"

[parameters.tags.items]
enum = ["projects/jp", "task", "idea"]
"#,
    )
    .unwrap();

    let config = ToolConfig::from_partial(partial, vec![]).unwrap();
    let tags = config.parameters.get("tags").unwrap();
    let items = tags.items.as_deref().unwrap();

    assert_eq!(tags.kind, None);
    assert_eq!(items.kind, None);
    assert_eq!(
        items.enumeration,
        Some(vec![json!("projects/jp"), json!("task"), json!("idea")])
    );
}

#[test]
fn test_tool_config_command() {
    let mut p = PartialToolConfig::default_values(&()).unwrap().unwrap();
    assert!(p.command.is_none());

    let kv = KvAssignment::try_from_cli("command", "cargo check").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.command,
        Some(PartialCommandConfigOrString::String(
            "cargo check".to_owned()
        ))
    );

    let cfg = CommandConfigOrString::from_partial(p.command.clone().unwrap(), vec![]).unwrap();
    assert_eq!(cfg.command(), CommandConfig {
        program: "cargo".to_owned(),
        args: vec!["check".to_owned()],
        shell: false,
    });

    let kv = KvAssignment::try_from_cli(
        "command:",
        r#"{"program":"cargo","args":["check", "--verbose"],"shell":true}"#,
    )
    .unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.command,
        Some(PartialCommandConfigOrString::Config(PartialCommandConfig {
            program: Some("cargo".to_owned()),
            args: Some(vec!["check".to_owned(), "--verbose".to_owned()]),
            shell: Some(true),
        }))
    );

    let cfg = CommandConfigOrString::from_partial(p.command.unwrap(), vec![]).unwrap();
    assert_eq!(cfg.command(), CommandConfig {
        program: "cargo".to_owned(),
        args: vec!["check".to_owned(), "--verbose".to_owned()],
        shell: true,
    });
}

/// `EnableConfig`'s schema describes every shape its `Deserialize` accepts: a
/// bool, one of the legacy strings, or the `{ state, allow_toggle }` table.
///
/// The hand-written `Deserialize` accepts more than the derived struct schema
/// can infer, so the extra shapes are declared via `schema_union_with`.
/// Without them a schema consumer would reject `enable = true`, which is the
/// form most configs use.
#[test]
fn test_enable_schema() {
    let schema = SchemaBuilder::build_root::<EnableConfig>();
    let SchemaType::Union(union) = schema.ty else {
        panic!("expected a union, got {:?}", schema.ty)
    };

    let mut has_bool = false;
    let mut legacy_strings = None;
    let mut table_fields = None;

    for variant in union.variants_types {
        match variant.ty {
            SchemaType::Boolean(_) => has_bool = true,
            SchemaType::Enum(e) => legacy_strings = Some(e.values),
            SchemaType::Struct(s) => table_fields = Some(s.fields),
            ty => panic!("unexpected variant: {ty:?}"),
        }
    }

    assert!(has_bool, "`enable = true` must be described");

    let legacy = legacy_strings.expect("the legacy string forms are described");
    assert_eq!(legacy, [
        LiteralValue::String("on".into()),
        LiteralValue::String("off".into()),
        LiteralValue::String("always".into()),
        LiteralValue::String("explicit".into()),
    ]);

    // The table form keeps the derived field schema, so field names and their
    // doc comments still reach the schema.
    let fields = table_fields.expect("the table form is described");
    assert!(fields.contains_key("state"), "missing `state` field");
    assert!(
        fields.contains_key("allow_toggle"),
        "missing `allow_toggle` field"
    );
    assert!(
        fields["state"].comment.is_some(),
        "field doc comments survive the union"
    );
}

#[test]
fn test_tool_config_json_merge_preserves_existing_fields() {
    let mut p = PartialToolsConfig::default_values(&()).unwrap().unwrap();

    // Pre-populate a tool with source and command.
    p.tools.insert("my_tool".to_owned(), PartialToolConfig {
        source: Some(ToolSource::Local { tool: None }),
        command: Some(PartialCommandConfigOrString::String(
            "my-command".to_owned(),
        )),
        enable: Some(PartialEnableConfig::OFF),
        ..Default::default()
    });

    // Override only enable and run via a JSON object.
    let kv = KvAssignment::try_from_cli("my_tool:", r#"{"enable":true,"run":"allow"}"#).unwrap();
    p.assign_strict(kv).unwrap();

    let tool = p.tools.get("my_tool").unwrap();
    assert_eq!(tool.enable, Some(PartialEnableConfig::ON));
    assert_eq!(tool.run, Some(RunMode::Allow));
    // These must survive the merge.
    assert_eq!(tool.source, Some(ToolSource::Local { tool: None }));
    assert_eq!(
        tool.command,
        Some(PartialCommandConfigOrString::String(
            "my-command".to_owned()
        ))
    );
}

#[test]
fn test_tool_config_json_merge_null_clears_field() {
    let mut p = PartialToolsConfig::default_values(&()).unwrap().unwrap();

    p.tools.insert("t".to_owned(), PartialToolConfig {
        source: Some(ToolSource::Local { tool: None }),
        enable: Some(PartialEnableConfig::ON),
        run: Some(RunMode::Edit),
        summary: Some("keep me".to_owned()),
        ..Default::default()
    });

    // null clears enable and run; source and summary survive.
    let kv = KvAssignment::try_from_cli("t:", r#"{"enable":null,"run":null}"#).unwrap();
    p.assign_strict(kv).unwrap();

    let tool = p.tools.get("t").unwrap();
    assert_eq!(tool.enable, None);
    assert_eq!(tool.run, None);
    assert_eq!(tool.source, Some(ToolSource::Local { tool: None }));
    assert_eq!(tool.summary, Some("keep me".to_owned()));
}

#[test]
fn test_tool_config_json_merge_nested_object() {
    let mut p = PartialToolsConfig::default_values(&()).unwrap().unwrap();

    p.tools.insert("t".to_owned(), PartialToolConfig {
        source: Some(ToolSource::Local { tool: None }),
        enable: Some(PartialEnableConfig::OFF),
        ..Default::default()
    });

    // Nested object for style is forwarded to DisplayStyleConfig::assign.
    let kv =
        KvAssignment::try_from_cli("t:", r#"{"enable":true,"style":{"hidden":true}}"#).unwrap();
    p.assign_strict(kv).unwrap();

    let tool = p.tools.get("t").unwrap();
    assert_eq!(tool.enable, Some(PartialEnableConfig::ON));
    assert_eq!(tool.source, Some(ToolSource::Local { tool: None }));

    let style = tool.style.as_ref().unwrap();
    assert_eq!(style.hidden, Some(true));
}

#[test]
fn test_tool_config_json_merge_unknown_key_errors() {
    let mut p = PartialToolsConfig::default_values(&()).unwrap().unwrap();
    p.tools.insert("t".to_owned(), PartialToolConfig::default());

    let kv = KvAssignment::try_from_cli("t:", r#"{"bogus":"val"}"#).unwrap();
    let err = p.assign_strict(kv).unwrap_err().to_string();
    assert!(err.contains("bogus"), "expected 'bogus' in error: {err}");
}

/// The pattern the schema publishes has to accept exactly what `FromStr`
/// accepts.
///
/// The two are written separately, so only comparing them over real inputs
/// keeps a change to the parser from leaving the schema behind.
#[test]
fn the_tool_source_pattern_agrees_with_the_parser() {
    let schema = SchemaBuilder::build_root::<ToolSource>();
    assert_eq!(schema.name, Some("tool_source".to_owned()));

    let SchemaType::String(string) = &schema.ty else {
        panic!("expected a string, got {:?}", schema.ty);
    };
    let pattern = string.pattern.as_ref().expect("a pattern");
    let pattern = regex::Regex::new(pattern).expect("a valid pattern");

    for input in [
        "builtin",
        "builtin.read_file",
        "builtin.a.b",
        "local",
        "local.fmt",
        "mcp.bookworm",
        "mcp.bookworm.crate_readme",
        "mcp.bookworm.a.b",
        "plugin.command.ticket",
        "plugin.command.ticket.create",
        // Rejected by the parser: no server or plugin named, an empty one,
        // a plugin kind JP does not have, or a prefix that is not a source at
        // all.
        "mcp",
        "mcp.",
        "mcp..tool",
        "plugin",
        "plugin.",
        "plugin.command",
        "plugin.command.",
        "plugin.command..create",
        "plugin.wasm.ticket",
        "command.ticket",
        "nonsense",
        "",
        "builtinx",
    ] {
        assert_eq!(
            pattern.is_match(input),
            input.parse::<ToolSource>().is_ok(),
            "the schema and the parser disagree about {input:?}"
        );
    }
}

#[test]
fn test_tool_source_mcp_parses_server_only() {
    let parsed: ToolSource = "mcp.bookworm".parse().unwrap();
    assert_eq!(parsed, ToolSource::Mcp {
        server: "bookworm".to_owned(),
        tool: None,
    });
}

#[test]
fn test_tool_source_mcp_parses_server_and_tool() {
    let parsed: ToolSource = "mcp.bookworm.crate_readme".parse().unwrap();
    assert_eq!(parsed, ToolSource::Mcp {
        server: "bookworm".to_owned(),
        tool: Some("crate_readme".to_owned()),
    });
}

#[test]
fn test_tool_source_mcp_rejects_legacy_no_server() {
    let err = "mcp".parse::<ToolSource>().unwrap_err();
    assert!(err.contains("must name a server"), "got: {err}");
}

#[test]
fn test_tool_source_mcp_rejects_legacy_empty_server() {
    let err = "mcp..read_file".parse::<ToolSource>().unwrap_err();
    assert!(err.contains("must name a server"), "got: {err}");
}

#[test]
fn test_tool_source_mcp_roundtrip_with_tool() {
    let original = ToolSource::Mcp {
        server: "bookworm".to_owned(),
        tool: Some("crate_readme".to_owned()),
    };
    let serialized = serde_json::to_string(&original).unwrap();
    assert_eq!(serialized, r#""mcp.bookworm.crate_readme""#);

    let parsed: ToolSource = serde_json::from_str(&serialized).unwrap();
    assert_eq!(parsed, original);
}

#[test]
fn test_tool_source_mcp_roundtrip_without_tool() {
    let original = ToolSource::Mcp {
        server: "bookworm".to_owned(),
        tool: None,
    };
    let serialized = serde_json::to_string(&original).unwrap();
    assert_eq!(serialized, r#""mcp.bookworm""#);

    let parsed: ToolSource = serde_json::from_str(&serialized).unwrap();
    assert_eq!(parsed, original);
}

#[test]
fn test_tool_source_command_plugin_parses_plugin_only() {
    let parsed: ToolSource = "plugin.command.ticket".parse().unwrap();
    assert_eq!(parsed, ToolSource::CommandPlugin {
        plugin: "ticket".to_owned(),
        tool: None,
    });
}

#[test]
fn test_tool_source_command_plugin_parses_plugin_and_tool() {
    let parsed: ToolSource = "plugin.command.ticket.create".parse().unwrap();
    assert_eq!(parsed, ToolSource::CommandPlugin {
        plugin: "ticket".to_owned(),
        tool: Some("create".to_owned()),
    });
}

#[test]
fn test_tool_source_command_plugin_rejects_missing_plugin() {
    for input in [
        "plugin",
        "plugin.",
        "plugin.command",
        "plugin.command.",
        "plugin.command..create",
    ] {
        let err = input.parse::<ToolSource>().unwrap_err();
        assert_eq!(
            err,
            "A plugin tool source must name the plugin: use `plugin.command.<plugin>` or \
             `plugin.command.<plugin>.<tool>`.",
            "for {input:?}"
        );
    }
}

/// Only command plugins serve tools; another kind is named as unknown rather
/// than read as a plugin called `wasm`.
#[test]
fn test_tool_source_rejects_an_unknown_plugin_kind() {
    let err = "plugin.wasm.ticket".parse::<ToolSource>().unwrap_err();
    assert_eq!(err, "Unknown plugin kind: wasm, must be: command");
}

#[test]
fn test_tool_source_command_plugin_roundtrip() {
    for (original, serialized) in [
        (
            ToolSource::CommandPlugin {
                plugin: "ticket".to_owned(),
                tool: Some("create".to_owned()),
            },
            r#""plugin.command.ticket.create""#,
        ),
        (
            ToolSource::CommandPlugin {
                plugin: "ticket".to_owned(),
                tool: None,
            },
            r#""plugin.command.ticket""#,
        ),
    ] {
        assert_eq!(serde_json::to_string(&original).unwrap(), serialized);
        let parsed: ToolSource = serde_json::from_str(serialized).unwrap();
        assert_eq!(parsed, original);
    }
}

#[test]
fn test_tool_options_assign_flat() {
    let mut p = PartialToolConfig::default();
    let kv = KvAssignment::try_from_cli("options.verbose", "true").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.options["verbose"], JsonValue(json!("true")));
}

#[test]
fn test_tool_options_assign_nested() {
    let mut p = PartialToolConfig::default();
    let kv = KvAssignment::try_from_cli("options.web.port", "3000").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.options["web"], JsonValue(json!({"port": "3000"})));
}

#[test]
fn test_tool_options_assign_preserves_siblings() {
    let mut p = PartialToolConfig::default();
    p.options.insert("debug".to_owned(), JsonValue(json!(true)));

    let kv = KvAssignment::try_from_cli("options.verbose", "true").unwrap();
    p.assign_strict(kv).unwrap();

    assert_eq!(p.options["debug"], JsonValue(json!(true)));
    assert_eq!(p.options["verbose"], JsonValue(json!("true")));
}

#[test]
fn test_enable_effective_fills_from_defaults_then_fallback() {
    // Nothing set anywhere: enabled, freely toggleable.
    assert_eq!(
        PartialEnableConfig::default().effective(&PartialEnableConfig::default()),
        Enable {
            state: true,
            allow_toggle: AllowToggle::Always,
        }
    );

    // Per-tool overrides only `state`; `allow_toggle` comes from defaults.
    let tool = PartialEnableConfig {
        state: Some(true),
        allow_toggle: None,
    };
    let defaults = PartialEnableConfig {
        state: Some(false),
        allow_toggle: Some(AllowToggle::IfNamed),
    };
    assert_eq!(tool.effective(&defaults), Enable {
        state: true,
        allow_toggle: AllowToggle::IfNamed,
    });
}

#[test]
fn test_enable_accepts_by_scope() {
    let locked = Enable {
        state: true,
        allow_toggle: AllowToggle::Never,
    };
    assert!(locked.is_locked());
    assert!(!locked.accepts(ToggleScope::Bulk));
    assert!(!locked.accepts(ToggleScope::Named));

    let any = Enable {
        state: false,
        allow_toggle: AllowToggle::Always,
    };
    assert!(any.accepts(ToggleScope::Bulk));
    assert!(any.accepts(ToggleScope::Named));

    let if_named = Enable {
        state: false,
        allow_toggle: AllowToggle::IfNamed,
    };
    assert!(!if_named.accepts(ToggleScope::Bulk));
    assert!(if_named.accepts(ToggleScope::Named));
    assert!(!if_named.accepts(ToggleScope::NamedGroup));

    let group = Enable {
        state: false,
        allow_toggle: AllowToggle::IfNamedOrGroup,
    };
    assert!(!group.accepts(ToggleScope::Bulk));
    assert!(group.accepts(ToggleScope::Named));
    assert!(group.accepts(ToggleScope::NamedGroup));
}

#[test]
fn test_enable_cross_layer_merge_preserves_other_field() {
    use schematic::PartialConfig as _;

    // Lower layer sets only `state`; higher layer sets only `allow_toggle`.
    // Per-field merge keeps both.
    let mut base: PartialToolConfig = toml::from_str("enable = { state = true }").unwrap();
    let next: PartialToolConfig = toml::from_str(r#"enable = { allow_toggle = "never" }"#).unwrap();
    base.merge(&(), next).unwrap();
    assert_eq!(
        base.enable,
        Some(PartialEnableConfig {
            state: Some(true),
            allow_toggle: Some(AllowToggle::Never),
        })
    );

    // A bool in a higher layer fully specifies both fields, overriding any
    // inherited `allow_toggle`.
    let mut base: PartialToolConfig =
        toml::from_str(r#"enable = { allow_toggle = "if_named" }"#).unwrap();
    let next: PartialToolConfig = toml::from_str("enable = true").unwrap();
    base.merge(&(), next).unwrap();
    assert_eq!(base.enable, Some(PartialEnableConfig::ON));
}

#[test]
fn test_enable_cross_key_defaults_inheritance() {
    use crate::{PartialAppConfig, util::build};

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools.defaults.enable = Some(PartialEnableConfig {
        state: Some(false),
        allow_toggle: Some(AllowToggle::IfNamed),
    });
    partial
        .conversation
        .tools
        .tools
        .insert("foo".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            enable: Some(PartialEnableConfig {
                state: Some(true),
                allow_toggle: None,
            }),
            ..Default::default()
        });
    partial
        .conversation
        .tools
        .tools
        .insert("bar".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            ..Default::default()
        });

    let config = build(partial).unwrap();
    let tools = &config.conversation.tools;

    // `foo` overrides only `state`; `allow_toggle` inherits from `*`.
    assert_eq!(tools.get("foo").unwrap().effective_enable(), Enable {
        state: true,
        allow_toggle: AllowToggle::IfNamed,
    });

    // `bar` sets no `enable`; both fields inherit from `*`.
    assert_eq!(tools.get("bar").unwrap().effective_enable(), Enable {
        state: false,
        allow_toggle: AllowToggle::IfNamed,
    });
}

#[test]
fn test_locked_off_tool_choice_is_rejected() {
    use crate::{PartialAppConfig, assistant::tool_choice::ToolChoice, util::build};

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.tool_choice = Some(ToolChoice::Function("net".to_owned()));
    partial
        .conversation
        .tools
        .tools
        .insert("net".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            enable: Some(PartialEnableConfig::LOCKED_OFF),
            ..Default::default()
        });

    let err = build(partial).unwrap_err().to_string();
    assert!(
        err.contains("locked off") && err.contains("assistant.tool_choice"),
        "unexpected error: {err}"
    );
}

#[test]
fn test_forced_tool_choice_on_toggleable_tool_is_accepted() {
    use crate::{PartialAppConfig, assistant::tool_choice::ToolChoice, util::build};

    // A forced tool that is merely disabled (not locked-off) is allowed.
    let mut partial = PartialAppConfig::new_test();
    partial.assistant.tool_choice = Some(ToolChoice::Function("net".to_owned()));
    partial
        .conversation
        .tools
        .tools
        .insert("net".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            enable: Some(PartialEnableConfig::OFF),
            ..Default::default()
        });

    assert!(build(partial).is_ok());
}

#[test]
fn test_delta_enable_records_only_changed_subfield() {
    use crate::delta::PartialConfigDelta as _;

    let prev = PartialToolConfig {
        enable: Some(PartialEnableConfig {
            state: Some(true),
            allow_toggle: Some(AllowToggle::IfNamed),
        }),
        ..Default::default()
    };
    let next = PartialToolConfig {
        enable: Some(PartialEnableConfig {
            state: Some(false),
            allow_toggle: Some(AllowToggle::IfNamed),
        }),
        ..Default::default()
    };

    // Only `state` changed, so the delta carries just `state`.
    assert_eq!(
        prev.delta(next).enable,
        Some(PartialEnableConfig {
            state: Some(false),
            allow_toggle: None,
        })
    );
}

#[test]
fn fan_out_bool_shorthand_means_enabled_and_unbounded() {
    let partial: PartialFanOutConfig = serde_json::from_value(json!(true)).expect("parses");

    assert_eq!(partial, PartialFanOutConfig::ON);
    assert_eq!(
        partial.effective(),
        Some(FanOut {
            concurrency: None,
            on_error: FanOutOnError::Continue,
        })
    );
}

#[test]
fn fan_out_false_resolves_to_no_fan_out() {
    let partial: PartialFanOutConfig = serde_json::from_value(json!(false)).expect("parses");

    assert_eq!(partial.effective(), None);
}

#[test]
fn fan_out_table_form_is_enabled_without_naming_enabled() {
    let partial: PartialFanOutConfig =
        serde_json::from_value(json!({ "concurrency": 1, "on_error": "stop" })).expect("parses");

    let resolved = partial.effective().expect("the table form enables fan-out");
    assert_eq!(resolved, FanOut {
        concurrency: Some(1),
        on_error: FanOutOnError::Stop,
    });
    assert!(resolved.is_sequential());
    assert!(resolved.stops_on_error());
}

/// A tool that accepts operations and then runs none of them is not a state any
/// configuration should reach by accident, so `0` reads as unbounded.
#[test]
fn fan_out_concurrency_of_zero_reads_as_unbounded() {
    let partial: PartialFanOutConfig =
        serde_json::from_value(json!({ "concurrency": 0 })).expect("parses");

    assert_eq!(
        partial.effective(),
        Some(FanOut {
            concurrency: None,
            on_error: FanOutOnError::Continue,
        })
    );
}

/// A key the table has no field for is ignored when it is deserialized, and
/// found by the schema walk a loader runs over the same value.
#[test]
fn fan_out_ignores_an_unknown_field_and_the_schema_walk_reports_it() {
    let partial: PartialFanOutConfig =
        serde_json::from_value(json!({ "concurrency": 2, "mode": "sequential" })).expect("parses");

    assert_eq!(partial, PartialFanOutConfig {
        enabled: None,
        concurrency: Some(2),
        on_error: None,
    });

    let unknown = crate::unknown::unknown_keys(&json!({
        "conversation": {
            "tools": { "bash": { "fan_out": { "concurrency": 2, "mode": "sequential" } } }
        }
    }));
    let paths: Vec<_> = unknown.iter().map(|key| key.join(".")).collect();

    assert_eq!(paths, ["conversation.tools.bash.fan_out.mode"]);
}

#[test]
fn enable_ignores_an_unknown_field_and_the_schema_walk_reports_it() {
    let partial: PartialEnableConfig =
        serde_json::from_value(json!({ "state": true, "alow_toggle": "never" })).expect("parses");

    assert_eq!(partial, PartialEnableConfig {
        state: Some(true),
        allow_toggle: None,
    });

    let unknown = crate::unknown::unknown_keys(&json!({
        "conversation": {
            "tools": { "bash": { "enable": { "state": true, "alow_toggle": "never" } } }
        }
    }));
    let paths: Vec<_> = unknown.iter().map(|key| key.join(".")).collect();

    assert_eq!(paths, ["conversation.tools.bash.enable.alow_toggle"]);
}

#[test]
fn fan_out_resolves_from_toml_through_the_loader() {
    let loaded: PartialAppConfig = toml::from_str(
        r#"
[conversation.tools.'*']
run = "allow"

[conversation.tools.reader]
source = "local"
fan_out = true

[conversation.tools.writer]
source = "local"
fan_out = { concurrency = 1, on_error = "stop" }

[conversation.tools.plain]
source = "local"
"#,
    )
    .expect("the fixture parses");

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools = loaded.conversation.tools;

    let config = build(partial).expect("the fixture resolves");
    let tools = &config.conversation.tools;

    assert_eq!(
        tools.get("reader").expect("reader is configured").fan_out(),
        Some(FanOut {
            concurrency: None,
            on_error: FanOutOnError::Continue,
        })
    );
    assert_eq!(
        tools.get("writer").expect("writer is configured").fan_out(),
        Some(FanOut {
            concurrency: Some(1),
            on_error: FanOutOnError::Stop,
        })
    );
    assert_eq!(
        tools.get("plain").expect("plain is configured").fan_out(),
        None,
        "a tool that says nothing takes one operation per call"
    );
}

/// Fan-out rewrites a tool's argument shape, so a `'*'` block must not reach a
/// tool that never asked for it.
#[test]
fn fan_out_is_not_inherited_from_the_defaults_block() {
    let loaded: PartialAppConfig = toml::from_str(
        r#"
[conversation.tools.'*']
run = "allow"

[conversation.tools.plain]
source = "local"
"#,
    )
    .expect("the fixture parses");

    let mut partial = PartialAppConfig::new_test();
    partial.conversation.tools = loaded.conversation.tools;

    let config = build(partial).expect("the fixture resolves");

    assert_eq!(
        config
            .conversation
            .tools
            .get("plain")
            .expect("plain is configured")
            .fan_out(),
        None
    );
}

#[test]
fn fan_out_assign_kv_accepts_the_shorthand_and_the_subfields() {
    use crate::assignment::KvAssignment;

    let mut tool = PartialToolConfig::default();

    tool.assign_strict(KvAssignment::try_from_cli("fan_out", "true").expect("parses"))
        .expect("assigns");
    assert_eq!(tool.fan_out, Some(PartialFanOutConfig::ON));

    tool.assign_strict(KvAssignment::try_from_cli("fan_out.concurrency", "4").expect("parses"))
        .expect("assigns");
    tool.assign_strict(KvAssignment::try_from_cli("fan_out.on_error", "stop").expect("parses"))
        .expect("assigns");

    assert_eq!(
        tool.fan_out
            .as_ref()
            .and_then(PartialFanOutConfig::effective),
        Some(FanOut {
            concurrency: Some(4),
            on_error: FanOutOnError::Stop,
        })
    );
}

#[test]
fn fan_out_delta_records_only_the_changed_subfield() {
    use crate::delta::PartialConfigDelta as _;

    let prev = PartialToolConfig {
        fan_out: Some(PartialFanOutConfig {
            enabled: Some(true),
            concurrency: Some(4),
            on_error: Some(FanOutOnError::Continue),
        }),
        ..Default::default()
    };
    let next = PartialToolConfig {
        fan_out: Some(PartialFanOutConfig {
            enabled: Some(true),
            concurrency: Some(1),
            on_error: Some(FanOutOnError::Continue),
        }),
        ..Default::default()
    };

    assert_eq!(
        prev.delta(next).fan_out,
        Some(PartialFanOutConfig {
            enabled: None,
            concurrency: Some(1),
            on_error: None,
        })
    );
}
