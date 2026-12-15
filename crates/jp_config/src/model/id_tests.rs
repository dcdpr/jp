use serde_json::{Value, json};

use super::*;
use crate::assignment::KvAssignment;

/// Half an id replaces an alias, as a table written over it in a later file
/// does, so the other half can come from the next `--cfg`.
#[test]
fn an_id_assigned_half_at_a_time_replaces_an_alias() {
    let mut p = PartialModelIdOrAliasConfig::Alias("fast".to_owned());

    p.assign_strict(KvAssignment::try_from_cli("provider", "openai").unwrap())
        .unwrap();
    p.assign_strict(KvAssignment::try_from_cli("name", "gpt-5").unwrap())
        .unwrap();

    assert_eq!(
        p,
        PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
            provider: Some(ProviderId::Openai),
            name: Some("gpt-5".parse().unwrap()),
        })
    );
}

/// Half an id that nothing completes fails when the configuration is built, as
/// the same half written in a file does, naming the half that was set and the
/// one to add.
#[test]
fn half_an_id_fails_when_the_configuration_is_built() {
    let mut partial = crate::PartialAppConfig::new_test();
    for (key, value) in [
        ("assistant.model.id", "fast"),
        ("assistant.model.id.provider", "openai"),
    ] {
        partial
            .assign_strict(KvAssignment::try_from_cli(key, value).unwrap())
            .unwrap();
    }

    let error = crate::util::build(partial).unwrap_err();

    assert_eq!(
        error.to_string(),
        "assistant.model.id.provider: cannot set `provider` without `name`, use `{ provider, name \
         }`"
    );
}

/// With neither half set, the id is reported as missing.
#[test]
fn an_unset_id_fails_naming_its_first_field() {
    let mut partial = crate::PartialAppConfig::new_test();
    partial
        .assign_strict(KvAssignment::try_from_cli("assistant.model.id:", "null").unwrap())
        .unwrap();

    let error = crate::util::build(partial).unwrap_err();

    assert_eq!(
        error.to_string(),
        "Missing required value for field assistant.model.id.provider."
    );
}

/// A model id reads the same whether it is written as a string or a table.
///
/// The two spellings reach the provider through different code, so only
/// checking them side by side keeps one from accepting a value the other
/// rejects.
#[test]
fn both_spellings_of_a_model_id_accept_the_same_providers() {
    for provider in ["anthropic", "openai", "test"] {
        let string: PartialModelIdConfig =
            serde_json::from_value(json!(format!("{provider}/some-model"))).unwrap();

        let table: PartialModelIdConfig =
            serde_json::from_value(json!({ "provider": provider, "name": "some-model" })).unwrap();

        assert_eq!(string, table, "the two spellings disagree about {provider}");
    }
}

/// A hidden provider is reachable but never offered.
///
/// `jp init` builds its picker from `variants()`, and `test` is backed by a
/// mock rather than a real API, so it has no business being on that list.
#[test]
fn the_variant_list_leaves_out_the_test_provider() {
    use schematic::ConfigEnum as _;

    let names: Vec<_> = ProviderId::variants()
        .iter()
        .map(ToString::to_string)
        .collect();

    assert_eq!(names, [
        "anthropic",
        "cerebras",
        "deepseek",
        "google",
        "llamacpp",
        "ollama",
        "openai",
        "openrouter",
        "vllm",
        "xai"
    ]);
}

#[test]
fn test_model_id_config_deserialize() {
    struct TestCase {
        data: Value,
        expected: PartialModelIdConfig,
    }

    let cases = vec![
        TestCase {
            data: json!({
                "provider": "ollama",
                "name": "bar",
            }),
            expected: PartialModelIdConfig {
                provider: Some(ProviderId::Ollama),
                name: "bar".parse().ok(),
            },
        },
        TestCase {
            data: json!("llamacpp/bar"),
            expected: PartialModelIdConfig {
                provider: Some(ProviderId::Llamacpp),
                name: "bar".parse().ok(),
            },
        },
    ];

    for TestCase { data, expected } in cases {
        let result = serde_json::from_value::<PartialModelIdConfig>(data);
        assert_eq!(result.unwrap(), expected);
    }
}

#[test]
fn resolve_partial_alias_from_map() {
    let aliases = IndexMap::from([(
        "haiku".to_owned(),
        ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Anthropic,
            name: "claude-haiku-4-5".parse().unwrap(),
        }),
    )]);

    let partial = PartialModelIdOrAliasConfig::Alias("haiku".into());
    let resolved = partial.resolve(&aliases).unwrap();
    assert_eq!(resolved.provider, ProviderId::Anthropic);
    assert_eq!(resolved.name.to_string(), "claude-haiku-4-5");
}

#[test]
fn resolve_partial_alias_falls_back_to_parse() {
    let aliases = IndexMap::new();

    let partial = PartialModelIdOrAliasConfig::Alias("anthropic/claude-haiku-4-5".into());
    let resolved = partial.resolve(&aliases).unwrap();
    assert_eq!(resolved.provider, ProviderId::Anthropic);
    assert_eq!(resolved.name.to_string(), "claude-haiku-4-5");
}

#[test]
fn resolve_partial_direct_id() {
    let aliases = IndexMap::new();

    let partial = PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
        provider: Some(ProviderId::Google),
        name: "gemini-pro".parse().ok(),
    });
    let resolved = partial.resolve(&aliases).unwrap();
    assert_eq!(resolved.provider, ProviderId::Google);
    assert_eq!(resolved.name.to_string(), "gemini-pro");
}

#[test]
fn resolve_partial_direct_id_missing_provider() {
    let aliases = IndexMap::new();

    let partial = PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
        provider: None,
        name: "some-model".parse().ok(),
    });
    assert!(partial.resolve(&aliases).is_err());
}

#[test]
fn resolve_partial_direct_id_missing_name() {
    let aliases = IndexMap::new();

    let partial = PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
        provider: Some(ProviderId::Anthropic),
        name: None,
    });
    assert!(partial.resolve(&aliases).is_err());
}

#[test]
fn resolved_returns_id() {
    let config = ModelIdOrAliasConfig::Id(ModelIdConfig {
        provider: ProviderId::Anthropic,
        name: "claude-haiku-4-5".parse().unwrap(),
    });
    let id = config.resolved();
    assert_eq!(id.provider, ProviderId::Anthropic);
    assert_eq!(id.name.to_string(), "claude-haiku-4-5");
}

#[test]
#[should_panic(expected = "unresolved model alias 'haiku'")]
fn resolved_panics_on_alias() {
    let config = ModelIdOrAliasConfig::Alias("haiku".into());
    let _id = config.resolved();
}

#[test]
fn resolve_in_place_converts_alias() {
    let aliases = IndexMap::from([(
        "haiku".to_owned(),
        ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Anthropic,
            name: "claude-haiku-4-5".parse().unwrap(),
        }),
    )]);

    let mut config = ModelIdOrAliasConfig::Alias("haiku".into());
    config.resolve_in_place(&aliases).unwrap();

    let id = config.resolved();
    assert_eq!(id.provider, ProviderId::Anthropic);
    assert_eq!(id.name.to_string(), "claude-haiku-4-5");
}

#[test]
fn resolve_in_place_noop_on_id() {
    let aliases = IndexMap::new();
    let original = ModelIdConfig {
        provider: ProviderId::Google,
        name: "gemini-pro".parse().unwrap(),
    };

    let mut config = ModelIdOrAliasConfig::Id(original.clone());
    config.resolve_in_place(&aliases).unwrap();
    assert_eq!(config.resolved(), &original);
}

#[test]
fn resolve_in_place_error_on_unknown_alias() {
    let aliases = IndexMap::new();
    let mut config = ModelIdOrAliasConfig::Alias("nonexistent".into());
    assert!(config.resolve_in_place(&aliases).is_err());
}

#[test]
fn partial_resolve_in_place_converts_alias() {
    let aliases = IndexMap::from([(
        "haiku".to_owned(),
        ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Anthropic,
            name: "claude-haiku-4-5".parse().unwrap(),
        }),
    )]);

    let mut partial = PartialModelIdOrAliasConfig::Alias("haiku".into());
    partial.resolve_in_place(&aliases);

    match partial {
        PartialModelIdOrAliasConfig::Id(id) => {
            assert_eq!(id.provider, Some(ProviderId::Anthropic));
            assert_eq!(id.name.as_ref().unwrap().to_string(), "claude-haiku-4-5");
        }
        PartialModelIdOrAliasConfig::Alias(_) => panic!("expected Id variant"),
    }
}

#[test]
fn partial_resolve_in_place_noop_on_id() {
    let aliases = IndexMap::new();
    let mut partial = PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
        provider: Some(ProviderId::Google),
        name: "gemini-pro".parse().ok(),
    });

    partial.resolve_in_place(&aliases);

    match partial {
        PartialModelIdOrAliasConfig::Id(id) => {
            assert_eq!(id.provider, Some(ProviderId::Google));
        }
        PartialModelIdOrAliasConfig::Alias(_) => panic!("expected Id variant"),
    }
}

#[test]
fn partial_resolve_in_place_unknown_alias_left_as_is() {
    let aliases = IndexMap::new();
    let mut partial = PartialModelIdOrAliasConfig::Alias("nonexistent".into());
    partial.resolve_in_place(&aliases);

    // Unresolvable alias is left unchanged.
    assert!(matches!(partial, PartialModelIdOrAliasConfig::Alias(a) if a == "nonexistent"));
}

#[test]
fn resolve_alias_chain_follows_multiple_hops() {
    let aliases = IndexMap::from([
        (
            "opus".to_owned(),
            ModelIdOrAliasConfig::Id(ModelIdConfig {
                provider: ProviderId::Anthropic,
                name: "claude-opus-4".parse().unwrap(),
            }),
        ),
        (
            "coder".to_owned(),
            ModelIdOrAliasConfig::Alias("opus".into()),
        ),
        (
            "default".to_owned(),
            ModelIdOrAliasConfig::Alias("coder".into()),
        ),
    ]);

    let resolved = resolve_alias_chain("default", &aliases).unwrap();
    assert_eq!(resolved.provider, ProviderId::Anthropic);
    assert_eq!(resolved.name.as_ref(), "claude-opus-4");
}

#[test]
fn resolve_alias_chain_detects_cycle() {
    let aliases = IndexMap::from([
        ("a".to_owned(), ModelIdOrAliasConfig::Alias("b".into())),
        ("b".to_owned(), ModelIdOrAliasConfig::Alias("a".into())),
    ]);

    let err = resolve_alias_chain("a", &aliases).unwrap_err();
    assert!(
        matches!(err, ModelIdConfigError::AliasCycle { .. }),
        "expected cycle error, got: {err}"
    );
}

#[test]
fn resolve_alias_chain_unknown_name_parses_as_literal_id() {
    let aliases = IndexMap::new();
    let resolved = resolve_alias_chain("anthropic/claude-opus-4", &aliases).unwrap();
    assert_eq!(resolved.provider, ProviderId::Anthropic);
    assert_eq!(resolved.name.as_ref(), "claude-opus-4");
}

#[test]
fn resolve_alias_chain_unknown_non_id_errors() {
    let aliases = IndexMap::new();
    assert!(resolve_alias_chain("nonexistent", &aliases).is_err());
}

#[test]
fn name_charset() {
    let valid = [
        "a",
        "glm-5.2",
        "z-ai/glm-5.2",
        "model_1:free",
        // Openrouter prefixes its latest-alias catalog entries with `~`.
        "~anthropic/claude-fable-latest",
    ];
    for id in valid {
        assert!(id.parse::<Name>().is_ok(), "expected valid name: {id}");
    }

    // `\u{0663}` is ARABIC-INDIC DIGIT THREE: `char::is_numeric` accepts it, but
    // the documented charset only allows ASCII digits.
    let invalid = [
        "",
        "has space",
        "back\\slash",
        "star*",
        "emoji-\u{1F980}",
        "model-\u{0663}",
    ];
    for id in invalid {
        let err = id.parse::<Name>().unwrap_err();
        assert!(
            err.to_string().contains("Model ID must be"),
            "expected invalid name: {id}"
        );
    }
}
