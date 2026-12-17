//! Every setting holding a duration in seconds or milliseconds accepts a
//! duration string, in a config file and in a `--cfg` assignment.

use crate::{
    PartialAppConfig,
    assignment::{AssignKeyValue as _, KvAssignment},
    providers::mcp::PartialMcpProviderConfig,
};

const DURATION_STRINGS: &str = r#"
[assistant.request]
base_backoff_ms = "2s"
max_backoff_secs = "2m"
stream_idle_timeout_secs = "1h"

[interrupt]
escalation_cooldown_secs = "3s"

[plugins.command.'*']
shutdown_timeout_secs = "1m"

[plugins.command.serve-chat]
shutdown_timeout_secs = "1m 30s"

[providers.llm.google]
silence_allowance_secs = "10m"

[providers.mcp.server]
type = "stdio"
command = "server"
startup_timeout_secs = "5m"

[providers.mcp.remote]
type = "http"
url = "https://example.com/mcp"
startup_timeout_secs = "2m"

[style.lock_wait]
delay_secs = "2s"
interval_ms = "1s"
timeout_secs = "1m"

[style.mcp_startup]
delay_secs = "5s"
interval_ms = "250ms"

[style.streaming.progress]
delay_secs = "4s"
interval_ms = "1s"

[style.tool_call.progress]
delay_secs = "6s"
interval_ms = "2s"

[style.tool_call.preparing]
delay_secs = "7s"
interval_ms = "3s"
"#;

#[test]
fn duration_settings_accept_duration_strings_in_a_config_file() {
    let partial: PartialAppConfig = toml::from_str(DURATION_STRINGS).unwrap();

    let request = &partial.assistant.request;
    assert_eq!(request.base_backoff_ms, Some(2_000));
    assert_eq!(request.max_backoff_secs, Some(120));
    assert_eq!(request.stream_idle_timeout_secs, Some(3_600));

    assert_eq!(partial.interrupt.escalation_cooldown_secs, Some(3));

    let command = &partial.plugins.command;
    assert_eq!(command.defaults.shutdown_timeout_secs, Some(60));
    assert_eq!(
        command.plugins["serve-chat"].shutdown_timeout_secs,
        Some(90)
    );

    assert_eq!(
        partial.providers.llm.google.silence_allowance_secs,
        Some(600)
    );

    let PartialMcpProviderConfig::Stdio(stdio) = &partial.providers.mcp["server"] else {
        panic!("server is a stdio server");
    };
    assert_eq!(stdio.startup_timeout_secs, Some(300));
    let PartialMcpProviderConfig::Http(http) = &partial.providers.mcp["remote"] else {
        panic!("remote is an http server");
    };
    assert_eq!(http.startup_timeout_secs, Some(120));

    let style = &partial.style;
    assert_eq!(style.lock_wait.delay_secs, Some(2));
    assert_eq!(style.lock_wait.interval_ms, Some(1_000));
    assert_eq!(style.lock_wait.timeout_secs, Some(60));
    assert_eq!(style.mcp_startup.delay_secs, Some(5));
    assert_eq!(style.mcp_startup.interval_ms, Some(250));
    assert_eq!(style.streaming.progress.delay_secs, Some(4));
    assert_eq!(style.streaming.progress.interval_ms, Some(1_000));
    assert_eq!(style.tool_call.progress.delay_secs, Some(6));
    assert_eq!(style.tool_call.progress.interval_ms, Some(2_000));
    assert_eq!(style.tool_call.preparing.delay_secs, Some(7));
    assert_eq!(style.tool_call.preparing.interval_ms, Some(3_000));
}

#[test]
fn duration_settings_still_accept_integers_in_a_config_file() {
    let partial: PartialAppConfig = toml::from_str(
        r"
        [assistant.request]
        base_backoff_ms = 500
        max_backoff_secs = 20
        ",
    )
    .unwrap();

    assert_eq!(partial.assistant.request.base_backoff_ms, Some(500));
    assert_eq!(partial.assistant.request.max_backoff_secs, Some(20));
}

#[test]
fn a_fractional_duration_is_rejected_in_a_config_file() {
    let error = toml::from_str::<PartialAppConfig>(
        r#"
        [style.lock_wait]
        delay_secs = "1500ms"
        "#,
    )
    .unwrap_err();

    assert_eq!(error.message(), "`1500ms` is not a whole number of seconds");
}

#[test]
fn duration_settings_accept_duration_strings_in_an_assignment() {
    let mut partial = PartialAppConfig::empty();
    partial.providers.mcp = toml::from_str(
        r#"
        [server]
        type = "stdio"
        command = "server"

        [remote]
        type = "http"
        url = "https://example.com/mcp"
        "#,
    )
    .unwrap();

    for (key, value) in [
        ("assistant.request.base_backoff_ms", "2s"),
        ("assistant.request.max_backoff_secs", "2m"),
        ("assistant.request.stream_idle_timeout_secs", "1h"),
        ("interrupt.escalation_cooldown_secs", "3s"),
        ("plugins.command.*.shutdown_timeout_secs", "1m"),
        ("plugins.command.serve-chat.shutdown_timeout_secs", "1m 30s"),
        ("providers.llm.google.silence_allowance_secs", "10m"),
        ("providers.mcp.server.startup_timeout_secs", "5m"),
        ("providers.mcp.remote.startup_timeout_secs", "2m"),
        ("style.lock_wait.delay_secs", "2s"),
        ("style.lock_wait.interval_ms", "1s"),
        ("style.lock_wait.timeout_secs", "1m"),
        ("style.mcp_startup.delay_secs", "5s"),
        ("style.mcp_startup.interval_ms", "250ms"),
        ("style.streaming.progress.delay_secs", "4s"),
        ("style.streaming.progress.interval_ms", "1s"),
        ("style.tool_call.progress.delay_secs", "6s"),
        ("style.tool_call.progress.interval_ms", "2s"),
        ("style.tool_call.preparing.delay_secs", "7s"),
        ("style.tool_call.preparing.interval_ms", "3s"),
    ] {
        let kv = KvAssignment::try_from_cli(key, value).unwrap();
        partial
            .assign_strict(kv)
            .unwrap_or_else(|error| panic!("{key}={value}: {error}"));
    }

    let from_file: PartialAppConfig = toml::from_str(DURATION_STRINGS).unwrap();
    assert_eq!(partial.assistant.request, from_file.assistant.request);
    assert_eq!(partial.interrupt, from_file.interrupt);
    assert_eq!(partial.plugins.command, from_file.plugins.command);
    assert_eq!(
        partial.providers.llm.google.silence_allowance_secs,
        from_file.providers.llm.google.silence_allowance_secs
    );
    assert_eq!(partial.providers.mcp, from_file.providers.mcp);
    assert_eq!(partial.style.lock_wait, from_file.style.lock_wait);
    assert_eq!(partial.style.mcp_startup, from_file.style.mcp_startup);
    assert_eq!(partial.style.streaming, from_file.style.streaming);
    assert_eq!(partial.style.tool_call, from_file.style.tool_call);
}

#[test]
fn a_bare_integer_assignment_keeps_the_setting_unit() {
    let mut partial = PartialAppConfig::empty();

    let kv = KvAssignment::try_from_cli("style.lock_wait.interval_ms", "250").unwrap();
    partial.assign_strict(kv).unwrap();
    let kv = KvAssignment::try_from_cli("style.lock_wait.timeout_secs:", "30").unwrap();
    partial.assign_strict(kv).unwrap();

    assert_eq!(partial.style.lock_wait.interval_ms, Some(250));
    assert_eq!(partial.style.lock_wait.timeout_secs, Some(30));
}

#[test]
fn a_fractional_duration_is_rejected_in_an_assignment() {
    let mut partial = PartialAppConfig::empty();

    let kv = KvAssignment::try_from_cli("style.lock_wait.delay_secs", "1500ms").unwrap();
    let error = partial.assign_strict(kv).unwrap_err();

    assert_eq!(error.to_string(), "style.lock_wait.delay_secs: parse error");
    assert_eq!(
        error
            .source()
            .and_then(|kind| kind.source())
            .map(ToString::to_string),
        Some("`1500ms` is not a whole number of seconds".to_owned())
    );
}
