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
    p.assign(kv).unwrap();
    assert_eq!(p.startup_timeout_secs, Some(300));
}

#[test]
fn arguments_and_variables_append_across_layers() {
    use schematic::PartialConfig as _;

    // Both fields append a later layer onto the earlier one, and keep
    // duplicates while doing it, so the merged value carries `dedup = false`.
    let mut base = PartialStdioConfig {
        arguments: Some(vec!["serve".to_owned()].into()),
        variables: Some(vec!["HOME".to_owned()].into()),
        ..Default::default()
    };
    let overlay = PartialStdioConfig {
        arguments: Some(vec!["--verbose".to_owned()].into()),
        variables: Some(vec!["PATH".to_owned()].into()),
        ..Default::default()
    };

    base.merge(&(), overlay).unwrap();

    let ordered = |values: &[&str]| {
        Some(MergeableVec::Merged(MergedVec {
            value: values.iter().map(|v| (*v).to_owned()).collect(),
            strategy: None,
            dedup: Some(false),
            discard_when_merged: false,
        }))
    };

    assert_eq!(base.arguments, ordered(&["serve", "--verbose"]));
    assert_eq!(base.variables, ordered(&["HOME", "PATH"]));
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

#[test]
fn http_server_rejects_stdio_fields() {
    let error = toml::from_str::<PartialMcpProviderConfig>(
        r#"
            type = "http"
            url = "https://example.com/mcp"
            command = "npx"
        "#,
    )
    .unwrap_err();

    assert!(
        error.to_string().contains("unknown field `command`"),
        "unexpected error: {error}"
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

    p.assign(KvAssignment::try_from_cli("url", "https://example.com/mcp").unwrap())
        .unwrap();
    p.assign(KvAssignment::try_from_cli("bearer_token_env", "TOKEN").unwrap())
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
            .assign(KvAssignment::try_from_cli(key, value).unwrap())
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
        .assign(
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
    p.assign(kv).unwrap();
    assert_eq!(p.optional, Some(true));

    let kv = KvAssignment::try_from_cli("optional", "false").unwrap();
    p.assign(kv).unwrap();
    assert_eq!(p.optional, Some(false));
}
