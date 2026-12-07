use serde_json::json;

use super::*;
use crate::PartialAppConfig;

fn parsed(value: &str) -> Result<Option<KeepAlive>, String> {
    toml::from_str::<PartialOllamaConfig>(&format!("keep_alive_secs = {value}"))
        .map(|config| config.keep_alive_secs)
        .map_err(|error| error.message().to_owned())
}

#[test]
fn keep_alive_reads_seconds_and_duration_strings() {
    assert_eq!(parsed("30"), Ok(Some(KeepAlive::Secs(30))));
    assert_eq!(parsed(r#""30""#), Ok(Some(KeepAlive::Secs(30))));
    assert_eq!(parsed(r#""24h""#), Ok(Some(KeepAlive::Secs(86_400))));
    assert_eq!(parsed(r#""1h 30m""#), Ok(Some(KeepAlive::Secs(5_400))));
}

#[test]
fn keep_alive_reads_forever_and_unload() {
    assert_eq!(parsed(r#""forever""#), Ok(Some(KeepAlive::Forever)));
    assert_eq!(parsed(r#""unload""#), Ok(Some(KeepAlive::Unload)));
    assert_eq!(parsed("0"), Ok(Some(KeepAlive::Unload)));
    assert_eq!(parsed(r#""0s""#), Ok(Some(KeepAlive::Unload)));
}

#[test]
fn keep_alive_rejects_negative_and_fractional_values() {
    assert_eq!(
        parsed("-1"),
        Err("`-1` is negative; use \"forever\" to keep the model loaded".to_owned())
    );
    assert_eq!(
        parsed(r#""-1""#),
        Err("`-1` is negative; use \"forever\" to keep the model loaded".to_owned())
    );
    assert_eq!(
        parsed(r#""1500ms""#),
        Err("`1500ms` is not a whole number of seconds".to_owned())
    );
}

#[test]
fn keep_alive_serializes_to_what_it_reads() {
    for (keep_alive, wire) in [
        (KeepAlive::Secs(86_400), json!(86_400)),
        (KeepAlive::Forever, json!("forever")),
        (KeepAlive::Unload, json!("unload")),
    ] {
        assert_eq!(serde_json::to_value(keep_alive).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<KeepAlive>(wire).unwrap(),
            keep_alive
        );
    }
}

/// `JP_CFG_*` splits its key on `_`, so the setting is matched by its whole
/// name rather than split inside it.
#[test]
fn keep_alive_is_assigned_from_the_environment_and_the_command_line() {
    let mut from_env = PartialAppConfig::empty();
    from_env
        .assign(KvAssignment::try_from_env("providers_llm_ollama_keep_alive_secs", "24h").unwrap())
        .unwrap();

    let mut from_cli = PartialAppConfig::empty();
    from_cli
        .assign(
            KvAssignment::try_from_cli("providers.llm.ollama.keep_alive_secs", "forever").unwrap(),
        )
        .unwrap();

    assert_eq!(
        from_env.providers.llm.ollama.keep_alive_secs,
        Some(KeepAlive::Secs(86_400))
    );
    assert_eq!(
        from_cli.providers.llm.ollama.keep_alive_secs,
        Some(KeepAlive::Forever)
    );
}

#[test]
fn validate_rejects_a_keep_alive_ollama_cannot_represent() {
    let config = |secs| OllamaConfig {
        base_url: String::new(),
        keep_alive_secs: Some(KeepAlive::Secs(secs)),
    };

    assert!(config(MAX_KEEP_ALIVE_SECS).validate().is_ok());
    assert_eq!(
        config(MAX_KEEP_ALIVE_SECS + 1)
            .validate()
            .unwrap_err()
            .to_string(),
        "providers.llm.ollama.keep_alive_secs is 9223372037 seconds, more than the 9223372036 \
         Ollama accepts; use \"forever\" to keep the model loaded"
    );
}
