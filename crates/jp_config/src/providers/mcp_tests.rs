use schematic::PartialConfig as _;
use test_log::test;

use super::*;
use crate::{
    PartialAppConfig,
    assignment::{KvAssignment, KvAssignmentError, KvAssignmentErrorKind},
    types::vec::{MergeableVec, MergedVec},
};

#[test]
fn stdio_optional_defaults_to_false() {
    let config = StdioConfig {
        command: "echo".into(),
        arguments: vec![],
        variables: vec![],
        checksum: None,
        optional: bool::default(),
        startup_timeout_secs: 60,
    };

    assert!(!config.optional);
}

#[test]
fn mcp_provider_optional_reports_stdio_flag() {
    let required = McpProviderConfig::Stdio(StdioConfig {
        command: "echo".into(),
        arguments: vec![],
        variables: vec![],
        checksum: None,
        optional: false,
        startup_timeout_secs: 60,
    });
    assert!(!required.optional());

    let optional = McpProviderConfig::Stdio(StdioConfig {
        command: "echo".into(),
        arguments: vec![],
        variables: vec![],
        checksum: None,
        optional: true,
        startup_timeout_secs: 60,
    });
    assert!(optional.optional());
}

#[test]
fn startup_timeout_defaults_to_60_seconds() {
    let p = PartialStdioConfig::default_values(&()).unwrap().unwrap();
    assert_eq!(p.startup_timeout_secs, Some(60));
}

#[test]
fn assign_startup_timeout_via_cli() {
    let mut p = PartialStdioConfig::default();
    assert_eq!(p.startup_timeout_secs, None);

    let kv = KvAssignment::try_from_cli("startup_timeout_secs", "300").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.startup_timeout_secs, Some(300));
}

#[test]
fn variables_append_across_layers() {
    // A later layer's variables append onto the earlier one's, and duplicates
    // are kept, so the merged value carries `dedup = false`.
    let mut base = PartialStdioConfig {
        variables: Some(vec!["HOME".to_owned()].into()),
        ..Default::default()
    };
    let overlay = PartialStdioConfig {
        variables: Some(vec!["PATH".to_owned()].into()),
        ..Default::default()
    };

    base.merge(&(), overlay).unwrap();

    assert_eq!(
        base.variables,
        Some(MergeableVec::Merged(MergedVec {
            value: vec!["HOME".to_owned(), "PATH".to_owned()],
            strategy: None,
            dedup: Some(false),
            discard_when_merged: false,
        }))
    );
}

/// Merge `overlay` onto `base`, both written as a stdio server's TOML.
fn merge_stdio(base: &str, overlay: &str) -> PartialStdioConfig {
    let mut merged: PartialStdioConfig = toml::from_str(base).unwrap();
    merged.merge(&(), toml::from_str(overlay).unwrap()).unwrap();
    merged
}

/// A layer that sets `arguments` replaces the earlier layer's arguments rather
/// than appending to them.
#[test]
fn a_later_layer_replaces_the_arguments() {
    let merged = merge_stdio(
        r#"
            command = "sh"
            arguments = ["-c", "exec bookworm mcp"]
        "#,
        r#"
            command = "bookworm"
            arguments = ["mcp"]
        "#,
    );

    assert_eq!(merged.command, Some("bookworm".into()));
    assert_eq!(merged.arguments.as_deref(), Some(&vec!["mcp".to_owned()]));
}

#[test]
fn an_empty_argument_list_clears_the_earlier_layer() {
    let merged = merge_stdio(r#"arguments = ["serve"]"#, "arguments = []");

    assert_eq!(merged.arguments.as_deref(), Some(&vec![]));
}

#[test]
fn a_layer_that_omits_the_arguments_keeps_the_earlier_ones() {
    let merged = merge_stdio(r#"arguments = ["serve"]"#, "optional = true");

    assert_eq!(merged.arguments.as_deref(), Some(&vec!["serve".to_owned()]));
}

#[test]
fn an_append_strategy_extends_the_earlier_arguments() {
    let merged = merge_stdio(
        r#"arguments = ["serve", "--flag", "x"]"#,
        r#"arguments = { value = ["--flag", "y"], strategy = "append" }"#,
    );

    // Command-line arguments can repeat flags, so the second `--flag` is
    // preserved.
    assert_eq!(
        merged.arguments.as_deref(),
        Some(&vec![
            "serve".to_owned(),
            "--flag".to_owned(),
            "x".to_owned(),
            "--flag".to_owned(),
            "y".to_owned(),
        ])
    );
}

#[test]
fn a_prepend_strategy_puts_arguments_before_the_earlier_ones() {
    let merged = merge_stdio(
        r#"arguments = ["serve"]"#,
        r#"arguments = { value = ["--verbose"], strategy = "prepend" }"#,
    );

    assert_eq!(
        merged.arguments.as_deref(),
        Some(&vec!["--verbose".to_owned(), "serve".to_owned()])
    );
}

/// Merging the last two layers first gives the same arguments as merging all
/// three in order.
#[test]
fn argument_merges_are_associative() {
    let parse = |toml: &str| -> PartialStdioConfig { toml::from_str(toml).unwrap() };
    let a = parse(r#"arguments = ["-c", "exec bookworm mcp"]"#);
    let b = parse(r#"arguments = ["mcp"]"#);
    let c = parse(r#"arguments = { value = ["--verbose"], strategy = "append" }"#);

    let mut in_order = a.clone();
    in_order.merge(&(), b.clone()).unwrap();
    in_order.merge(&(), c.clone()).unwrap();

    let mut combined = b;
    combined.merge(&(), c).unwrap();
    let mut grouped = a;
    grouped.merge(&(), combined).unwrap();

    let expected = vec!["mcp".to_owned(), "--verbose".to_owned()];
    assert_eq!(in_order.arguments.as_deref(), Some(&expected));
    assert_eq!(grouped.arguments.as_deref(), Some(&expected));
}

/// Folding the delta between two argument lists onto the first reproduces the
/// second.
fn assert_argument_delta_folds_back(before: &[&str], after: &[&str]) {
    let stdio = |arguments: &[&str]| PartialStdioConfig {
        command: Some("serve".into()),
        arguments: Some(
            arguments
                .iter()
                .map(|a| (*a).to_owned())
                .collect::<Vec<_>>()
                .into(),
        ),
        ..Default::default()
    };
    let prev = PartialMcpProviderConfig::Stdio(stdio(before));
    let next = PartialMcpProviderConfig::Stdio(stdio(after));

    let mut unsets = vec![];
    for delta in [
        prev.delta(next.clone()),
        prev.delta_with_unsets(next, "providers.mcp.x", &mut unsets),
    ] {
        let PartialMcpProviderConfig::Stdio(mut folded) = prev.clone() else {
            unreachable!()
        };
        let PartialMcpProviderConfig::Stdio(delta) = delta else {
            panic!("the transport did not change: {delta:?}");
        };
        folded.merge(&(), delta).unwrap();

        assert_eq!(
            folded.arguments.as_deref().cloned().unwrap_or_default(),
            after.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>(),
            "{before:?} -> {after:?}"
        );
    }
    assert_eq!(unsets, Vec::<String>::new());
}

#[test]
fn an_appended_argument_delta_folds_back() {
    assert_argument_delta_folds_back(&["--a"], &["--a", "--b"]);
}

#[test]
fn a_removed_argument_delta_folds_back() {
    assert_argument_delta_folds_back(&["--a", "--b"], &["--a"]);
}

#[test]
fn a_repeated_argument_delta_folds_back() {
    assert_argument_delta_folds_back(&["--flag", "x"], &["--flag", "x", "--flag", "y"]);
}

/// A recorded list keeps its repeated flags when folded onto a conversation
/// whose earlier config turned `dedup` on for the list.
#[test]
fn a_repeated_argument_delta_survives_an_earlier_dedup() {
    let stdio = |arguments: &[&str]| {
        PartialMcpProviderConfig::Stdio(PartialStdioConfig {
            command: Some("serve".into()),
            arguments: Some(
                arguments
                    .iter()
                    .map(|a| (*a).to_owned())
                    .collect::<Vec<_>>()
                    .into(),
            ),
            ..Default::default()
        })
    };
    let after = ["mcp", "--include", "a", "--include", "b"];
    let PartialMcpProviderConfig::Stdio(delta) = stdio(&["mcp"]).delta(stdio(&after)) else {
        unreachable!()
    };

    let mut folded: PartialStdioConfig = toml::from_str(indoc::indoc! {r#"
        command = "serve"
        arguments = { value = ["mcp"], dedup = true }
    "#})
    .unwrap();
    folded.merge(&(), delta).unwrap();

    assert_eq!(
        folded.arguments.as_deref().cloned(),
        Some(after.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
    );
}

#[test]
fn an_unchanged_argument_list_has_no_delta() {
    let stdio = PartialStdioConfig {
        command: Some("serve".into()),
        arguments: Some(vec!["--a".to_owned()].into()),
        ..Default::default()
    };
    let prev = PartialMcpProviderConfig::Stdio(stdio.clone());

    let delta = prev.delta(PartialMcpProviderConfig::Stdio(stdio));

    assert_eq!(
        delta,
        PartialMcpProviderConfig::Stdio(PartialStdioConfig::default())
    );
}

#[test]
fn http_server_parses_from_toml() {
    let partial: PartialMcpProviderConfig = toml::from_str(
        r#"
            type = "http"
            url = "https://moneybird.com/mcp/v1/read_only"
            bearer_token_env = "MONEYBIRD_MCP_TOKEN"
        "#,
    )
    .unwrap();

    assert_eq!(
        partial,
        PartialMcpProviderConfig::Http(PartialHttpConfig {
            url: Some("https://moneybird.com/mcp/v1/read_only".to_owned()),
            bearer_token_env: Some("MONEYBIRD_MCP_TOKEN".to_owned()),
            optional: None,
            startup_timeout_secs: None,
        })
    );
}

/// A stdio field on an HTTP server is an unknown key: reading the entry ignores
/// it, and the load refuses it, since an MCP server's unknown keys are an error
/// by default.
#[test]
fn http_server_rejects_stdio_fields() {
    let partial = toml::from_str::<PartialMcpProviderConfig>(
        r#"
            type = "http"
            url = "https://example.com/mcp"
            command = "npx"
        "#,
    )
    .unwrap();
    assert!(matches!(partial, PartialMcpProviderConfig::Http(_)));

    let written = serde_json::json!({
        "providers": { "mcp": { "moneybird": {
            "type": "http",
            "url": "https://example.com/mcp",
            "command": "npx"
        } } }
    });
    let fields = crate::unknown::unknown_fields(&written, &crate::unknown::Source::Cfg);
    let settings = crate::meta::PartialUnknownFieldsConfig::default();
    let error = crate::unknown::check(fields, &settings).unwrap_err();

    assert_eq!(
        error.to_string(),
        "unknown configuration fields:\n- `providers.mcp.moneybird.command` in a `--cfg` \
         argument\nFix or remove them. To load a configuration that needs them, give each one an \
         entry in `config.unknown_fields.overrides` set to `notify` or `ignore`."
    );
}

#[test]
fn mcp_provider_optional_reports_http_flag() {
    let server = |optional| {
        McpProviderConfig::Http(HttpConfig {
            url: "https://example.com/mcp".to_owned(),
            bearer_token_env: None,
            optional,
            startup_timeout_secs: 60,
        })
    };

    assert!(!server(false).optional());
    assert!(server(true).optional());
}

#[test]
fn http_round_trips_through_to_partial() {
    let config = McpProviderConfig::Http(HttpConfig {
        url: "https://example.com/mcp".to_owned(),
        bearer_token_env: Some("TOKEN".to_owned()),
        optional: true,
        startup_timeout_secs: 5,
    });

    let resolved = McpProviderConfig::from_partial(config.to_partial(), vec![]).unwrap();

    assert_eq!(resolved, config);
}

#[test]
fn switching_transport_records_the_whole_new_entry() {
    let prev = PartialMcpProviderConfig::Stdio(PartialStdioConfig {
        command: Some("npx".into()),
        ..Default::default()
    });
    let next = PartialMcpProviderConfig::Http(PartialHttpConfig {
        url: Some("https://example.com/mcp".to_owned()),
        ..Default::default()
    });

    let mut unsets = vec![];
    let delta = prev.delta_with_unsets(next.clone(), "providers.mcp.x", &mut unsets);

    assert_eq!(delta, next);
    assert_eq!(unsets, Vec::<String>::new());
    assert_eq!(prev.delta(next.clone()), next);
}

#[test]
fn dropping_the_bearer_token_env_is_recorded_as_an_unset() {
    let prev = PartialHttpConfig {
        url: Some("https://example.com/mcp".to_owned()),
        bearer_token_env: Some("TOKEN".to_owned()),
        ..Default::default()
    };
    let next = PartialHttpConfig {
        url: Some("https://example.com/mcp".to_owned()),
        ..Default::default()
    };

    let mut unsets = vec![];
    let delta = prev.delta_with_unsets(next, "providers.mcp.x", &mut unsets);

    assert_eq!(delta, PartialHttpConfig::default());
    assert_eq!(unsets, vec!["providers.mcp.x.bearer_token_env".to_owned()]);
}

#[test]
fn assign_http_fields_via_cli() {
    let mut p = PartialHttpConfig::default();

    p.assign_strict(KvAssignment::try_from_cli("url", "https://example.com/mcp").unwrap())
        .unwrap();
    p.assign_strict(KvAssignment::try_from_cli("bearer_token_env", "TOKEN").unwrap())
        .unwrap();

    assert_eq!(p.url.as_deref(), Some("https://example.com/mcp"));
    assert_eq!(p.bearer_token_env.as_deref(), Some("TOKEN"));
}

/// The `moneybird` entry of an empty config after assigning each `(key,
/// value)`.
fn assign_entry(assignments: &[(&str, &str)]) -> PartialMcpProviderConfig {
    let mut partial = PartialAppConfig::empty();
    for (key, value) in assignments {
        partial
            .assign_strict(KvAssignment::try_from_cli(key, value).unwrap())
            .unwrap();
    }

    partial.providers.mcp.get("moneybird").unwrap().clone()
}

#[test]
fn an_http_server_is_added_through_a_json_assignment() {
    let entry = assign_entry(&[(
        "providers.mcp.moneybird:",
        r#"{"type":"http","url":"https://example.com/mcp","bearer_token_env":"TOKEN"}"#,
    )]);

    assert_eq!(
        entry,
        PartialMcpProviderConfig::Http(PartialHttpConfig {
            url: Some("https://example.com/mcp".to_owned()),
            bearer_token_env: Some("TOKEN".to_owned()),
            ..Default::default()
        })
    );
}

#[test]
fn naming_the_same_type_keeps_the_entry_fields() {
    let entry = assign_entry(&[
        (
            "providers.mcp.moneybird:",
            r#"{"type":"http","url":"https://example.com/mcp"}"#,
        ),
        (
            "providers.mcp.moneybird:",
            r#"{"type":"http","optional":true}"#,
        ),
    ]);

    assert_eq!(
        entry,
        PartialMcpProviderConfig::Http(PartialHttpConfig {
            url: Some("https://example.com/mcp".to_owned()),
            optional: Some(true),
            ..Default::default()
        })
    );
}

#[test]
fn the_type_key_switches_the_transport() {
    let entry = assign_entry(&[
        ("providers.mcp.moneybird.command", "npx"),
        ("providers.mcp.moneybird.type", "http"),
        ("providers.mcp.moneybird.url", "https://example.com/mcp"),
    ]);

    assert_eq!(
        entry,
        PartialMcpProviderConfig::Http(PartialHttpConfig {
            url: Some("https://example.com/mcp".to_owned()),
            ..Default::default()
        })
    );
}

#[test]
fn an_unknown_type_is_rejected() {
    let mut partial = PartialAppConfig::empty();
    let error = partial
        .assign_strict(
            KvAssignment::try_from_cli("providers.mcp.moneybird:", r#"{"type":"sse"}"#).unwrap(),
        )
        .unwrap_err();

    let error = error.downcast::<KvAssignmentError>().unwrap();
    assert_eq!(error.key, "providers.mcp.moneybird");
    let KvAssignmentErrorKind::Parse { value, error } = error.error else {
        panic!("expected a parse error, got: {:?}", error.error);
    };
    assert_eq!(value, serde_json::json!("sse"));
    assert_eq!(
        error.to_string(),
        "unknown MCP server type `sse`, must be one of: stdio, http"
    );
}

#[test]
fn assign_optional_flag_via_cli() {
    let mut p = PartialStdioConfig::default();
    assert_eq!(p.optional, None);

    let kv = KvAssignment::try_from_cli("optional", "true").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.optional, Some(true));

    let kv = KvAssignment::try_from_cli("optional", "false").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.optional, Some(false));
}
