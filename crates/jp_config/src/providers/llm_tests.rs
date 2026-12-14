use test_log::test;

use super::*;
use crate::{
    assignment::KvAssignment,
    model::id::{PartialModelIdConfig, PartialModelIdOrAliasConfig, ProviderId},
    types::api_key_env::ApiKeyEnv,
};

#[test]
fn test_provider_config_anthropic() {
    let mut p = PartialLlmProviderConfig::default();

    let kv = KvAssignment::try_from_cli("anthropic.api_key_env", "MY_ANTHROPIC_KEY").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.anthropic.api_key_env,
        Some(ApiKeyEnv::One("MY_ANTHROPIC_KEY".to_owned()))
    );
}

#[test]
fn api_key_env_assigns_a_list_of_variables() {
    let mut p = PartialLlmProviderConfig::default();

    let kv =
        KvAssignment::try_from_cli("vllm.api_key_env:", r#"["WORK_KEY", "USER_KEY"]"#).unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.vllm.api_key_env,
        Some(ApiKeyEnv::FirstOf(vec![
            "WORK_KEY".to_owned(),
            "USER_KEY".to_owned()
        ]))
    );
}

#[test]
fn api_key_env_assigns_a_map_of_variables() {
    let mut p = PartialLlmProviderConfig::default();

    let kv = KvAssignment::try_from_cli("vllm.api_key_env:", r#"{"work": "WORK_KEY"}"#).unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.vllm.api_key_env,
        Some(ApiKeyEnv::Many(
            [("work".to_owned(), "WORK_KEY".into())].into()
        ))
    );
}

#[test]
fn test_provider_config_openai() {
    let mut p = PartialLlmProviderConfig::default();

    let kv = KvAssignment::try_from_cli("openai.base_url", "https://custom.openai.com").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.openai.base_url.as_deref(),
        Some("https://custom.openai.com")
    );
}

#[test]
fn assign_alias_full_id_string() {
    let mut p = PartialLlmProviderConfig::default();

    let kv = KvAssignment::try_from_cli("aliases.opus", "anthropic/claude-opus-4").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.aliases.get("opus"),
        Some(&PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
            provider: Some(ProviderId::Anthropic),
            name: "claude-opus-4".parse().ok(),
        }))
    );
}

#[test]
fn assign_alias_pointing_to_another_alias() {
    let mut p = PartialLlmProviderConfig::default();

    let kv = KvAssignment::try_from_cli("aliases.coder", "opus").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.aliases.get("coder"),
        Some(&PartialModelIdOrAliasConfig::Alias("opus".to_owned()))
    );
}

#[test]
fn assign_alias_nested_provider_and_name() {
    let mut p = PartialLlmProviderConfig::default();

    p.assign_strict(KvAssignment::try_from_cli("aliases.haiku.provider", "anthropic").unwrap())
        .unwrap();
    p.assign_strict(KvAssignment::try_from_cli("aliases.haiku.name", "claude-haiku-4-5").unwrap())
        .unwrap();
    assert_eq!(
        p.aliases.get("haiku"),
        Some(&PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
            provider: Some(ProviderId::Anthropic),
            name: "claude-haiku-4-5".parse().ok(),
        }))
    );
}

#[test]
fn assign_aliases_whole_object_replaces_map() {
    let mut p = PartialLlmProviderConfig::default();
    p.aliases.insert(
        "stale".to_owned(),
        PartialModelIdOrAliasConfig::Alias("x".into()),
    );

    // `providers.llm.aliases:={...}` reaches this assign with key "aliases".
    let kv = KvAssignment::try_from_cli(
        "aliases:",
        r#"{"opus": "anthropic/claude-opus-4", "coder": "opus"}"#,
    )
    .unwrap();
    p.assign_strict(kv).unwrap();

    assert!(!p.aliases.contains_key("stale"), "Set replaces the map");
    assert_eq!(
        p.aliases.get("opus"),
        Some(&PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
            provider: Some(ProviderId::Anthropic),
            name: "claude-opus-4".parse().ok(),
        }))
    );
    assert_eq!(
        p.aliases.get("coder"),
        Some(&PartialModelIdOrAliasConfig::Alias("opus".to_owned()))
    );
}

#[test]
fn test_provider_config_openrouter_referrer() {
    let mut p = PartialLlmProviderConfig::default();

    let kv = KvAssignment::try_from_cli("openrouter.app_referrer", "").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.openrouter.app_referrer, Some(String::new()));

    let kv = KvAssignment::try_from_cli("openrouter.app_referrer", "https://example.com").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.openrouter.app_referrer,
        Some("https://example.com".to_string())
    );
}
