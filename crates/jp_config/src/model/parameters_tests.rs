use serde_json::json;

use super::*;
use crate::types::json_value::JsonValue;

/// The paths of the keys `assignment` names that no field accepts, assigned to
/// `parameters`.
fn assign_recording(parameters: &mut PartialParametersConfig, assignment: &str) -> Vec<String> {
    let mut unknown = UnknownKeys::default();
    parameters
        .assign(assignment.parse().unwrap(), &mut unknown)
        .unwrap();

    unknown.into_iter().map(|key| key.path.join(".")).collect()
}

/// A key no field accepts sets nothing, so it leaves `off` and `auto` as they
/// were rather than switching to the custom form.
#[test]
fn an_unknown_reasoning_field_leaves_the_mode_as_it_was() {
    for mode in ["off", "auto"] {
        let mut p = PartialParametersConfig::default();
        p.assign_strict(format!("reasoning={mode}").parse().unwrap())
            .unwrap();
        let before = p.reasoning.clone();

        let unknown = assign_recording(&mut p, "reasoning.exlcude=true");

        assert_eq!(unknown, ["reasoning.exlcude"], "{mode}");
        assert_eq!(p.reasoning, before, "{mode}");
    }
}

#[test]
fn a_reasoning_field_switches_off_to_the_custom_form() {
    let mut p = PartialParametersConfig::default();
    p.assign_strict("reasoning=off".parse().unwrap()).unwrap();

    p.assign_strict("reasoning.exclude=true".parse().unwrap())
        .unwrap();

    assert_eq!(
        p.reasoning,
        Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: None,
                exclude: Some(true),
            }
        ))
    );
}

/// A field set on the custom form keeps the ones set before it.
#[test]
fn a_reasoning_field_keeps_the_other_custom_fields() {
    let mut p = PartialParametersConfig::default();

    p.assign_strict("reasoning.effort=low".parse().unwrap())
        .unwrap();
    p.assign_strict("reasoning.exclude=true".parse().unwrap())
        .unwrap();

    assert_eq!(
        p.reasoning,
        Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::Low),
                exclude: Some(true),
            }
        ))
    );
}

#[test]
fn assign_unknown_key_delegates_to_other() {
    let mut p = PartialParametersConfig::default();
    let kv = KvAssignment::try_from_cli("seed", "42").unwrap();
    p.assign_strict(kv).unwrap();

    let other = p.other.as_ref().unwrap();
    assert_eq!(other["seed"], JsonValue(json!("42")));
}

#[test]
fn assign_unknown_nested_key_delegates_to_other() {
    let mut p = PartialParametersConfig::default();
    let kv = KvAssignment::try_from_cli("custom.depth", "3").unwrap();
    p.assign_strict(kv).unwrap();

    let other = p.other.as_ref().unwrap();
    assert_eq!(other["custom"], JsonValue(json!({"depth": "3"})));
}

/// A provider parameter is cleared by its own name, with no wrapper in the
/// path.
#[test]
fn assign_clears_a_collected_parameter() {
    let mut p = PartialParametersConfig::default();
    p.assign_strict(KvAssignment::try_from_cli("seed", "42").unwrap())
        .unwrap();
    p.assign_strict(KvAssignment::unset("seed")).unwrap();

    assert!(
        p.other.as_ref().is_none_or(IndexMap::is_empty),
        "expected the parameter gone, got: {:?}",
        p.other
    );
}

/// The collector is flattened, so a provider parameter is written and read back
/// under its own name with no wrapper key in between.
#[test]
fn other_is_flattened_on_the_wire() {
    let mut p = PartialParametersConfig::default();
    p.assign_strict(KvAssignment::try_from_cli("seed", "42").unwrap())
        .unwrap();

    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(
        json.get("seed"),
        Some(&json!("42")),
        "the parameter sits in the block: {json}"
    );
    assert!(
        json.get("other").is_none(),
        "no wrapper key reaches the wire: {json}"
    );

    let back: PartialParametersConfig = serde_json::from_value(json).unwrap();
    assert_eq!(back.other.as_ref().map(IndexMap::len), Some(1));
}

/// A provider parameter set on the assistant reaches an inquiry request that
/// sets a typed parameter of its own.
///
/// The inquiry block inherits field by field from the assistant, and an unset
/// field is what inheritance looks for.
/// A collector holding no parameters has to read as unset for that to work,
/// since a block naming only typed parameters says nothing about the provider
/// ones.
#[test]
fn an_inquiry_inherits_the_assistant_s_provider_parameters() {
    use camino_tempfile::tempdir;
    use schematic::ConfigLoader;

    let tmp = tempdir().unwrap();
    let path = tmp.path().join("config.toml");

    std::fs::write(&path, indoc::indoc! {r#"
            [assistant.model]
            id = "anthropic/test"

            [conversation.tools.'*']
            run = "allow"

            [assistant.model.parameters]
            verbosity = "high"

            [conversation.inquiry.assistant.model.parameters]
            temperature = 0.2
        "#})
    .unwrap();

    let partial = ConfigLoader::<crate::AppConfig>::new()
        .file(&*path)
        .unwrap()
        .load_partial(&())
        .unwrap();

    let config = crate::util::build(partial).expect("valid config");
    let inquiry = &config.conversation.inquiry.assistant.model.parameters;

    assert_eq!(
        inquiry.temperature,
        Some(0.2),
        "the inquiry keeps the parameter it set"
    );
    assert_eq!(
        inquiry.other.get("verbosity"),
        Some(&JsonValue(json!("high"))),
        "and inherits the provider parameter it did not mention"
    );
}

/// Deserialize a `[parameters]` block through the production path: the
/// collector is wired up on `ModelConfig::parameters`, not on the parameter
/// config itself.
fn parameters_from_toml(block: &str) -> PartialParametersConfig {
    let toml = format!("[parameters]\n{block}");
    toml::from_str::<crate::model::PartialModelConfig>(&toml)
        .unwrap()
        .parameters
}

#[test]
fn deserialize_collects_unknown_keys_into_other() {
    // A provider parameter JP doesn't model, written directly in the parameter
    // block. Discarding it silently drops user intent.
    let p = parameters_from_toml(indoc::indoc!(
        r#"
            max_tokens = 100
            presence_penalty = 0.5
            logit_bias = { "50256" = -100 }
        "#
    ));

    assert_eq!(p.max_tokens, Some(100));

    let other = p.other.as_ref().unwrap();
    assert_eq!(other["presence_penalty"], JsonValue(json!(0.5)));
    assert_eq!(other["logit_bias"], JsonValue(json!({"50256": -100})));
    assert_eq!(other.len(), 2, "known keys must not leak into `other`");
}

/// A stored config or user file written before `other` was flattened nested its
/// parameters under it, and those still land as parameters.
#[test]
fn deserialize_hoists_a_legacy_other_table() {
    let p = parameters_from_toml(indoc::indoc!(
        r"
            temperature = 0.7

            [parameters.other]
            presence_penalty = 0.5
        "
    ));

    assert_eq!(p.temperature, Some(0.7));
    assert_eq!(
        p.other.as_ref().unwrap()["presence_penalty"],
        JsonValue(json!(0.5))
    );
}

/// A parameter written in the block wins over one of the same name nested in a
/// legacy table.
///
/// The nested form is migrated input, so a writer that only knows the current
/// spelling has to be able to override it.
/// Otherwise a `jp config set` writes its value and the stale nested one
/// shadows it on the next read.
#[test]
fn deserialize_prefers_the_current_spelling_on_collision() {
    let p = parameters_from_toml(indoc::indoc!(
        r"
            presence_penalty = 0.1

            [parameters.other]
            presence_penalty = 0.9
        "
    ));

    assert_eq!(
        p.other.as_ref().unwrap()["presence_penalty"],
        JsonValue(json!(0.1))
    );
}

/// A provider parameter named `other` survives a read when its value is not a
/// table.
///
/// Only a table can be the legacy collector, so anything else by that name is a
/// parameter and has to be left where it is.
#[test]
fn deserialize_keeps_a_scalar_parameter_named_other() {
    let p = parameters_from_toml("other = 5");

    assert_eq!(
        p.other.as_ref().and_then(|other| other.get("other")),
        Some(&JsonValue(json!(5))),
        "expected a parameter named `other`, got: {:?}",
        p.other
    );
}

#[test]
fn deserialize_collects_nothing_when_every_key_is_known() {
    let p = parameters_from_toml("top_k = 40");

    assert_eq!(p.top_k, Some(40));
    assert_eq!(
        p.other, None,
        "a block naming no provider parameter leaves the collector unset"
    );
}

#[test]
fn deserialize_preserves_the_untagged_reasoning_field() {
    // `reasoning` deserializes from a bare string or a table, and the collector
    // routes every known field through a `serde_json::Value` intermediate, so
    // the untagged forms have to survive that trip.
    let p = parameters_from_toml(r#"reasoning = "off""#);
    assert_eq!(p.reasoning, Some(PartialReasoningConfig::Off));

    let p = parameters_from_toml(indoc::indoc!(
        r#"
            [parameters.reasoning]
            effort = "low"
        "#
    ));
    assert_eq!(
        p.reasoning,
        Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::Low),
                exclude: None,
            }
        ))
    );
}

#[test]
fn deserialize_hoists_an_empty_legacy_other_table() {
    let p = parameters_from_toml("other = {}");

    assert_eq!(
        p.other, None,
        "an empty legacy table leaves no parameter behind"
    );
}

/// A provider parameter that is itself called `other` is written like any
/// other, now that the name is not a wrapper.
///
/// Carried through serialization and back, since the read side has a legacy
/// table to tell it apart from and the write side does not mark which it is.
#[test]
fn a_parameter_named_other_is_not_a_wrapper() {
    let mut p = PartialParametersConfig::default();
    p.assign_strict(KvAssignment::try_from_cli("other", "5").unwrap())
        .unwrap();

    assert_eq!(p.other.as_ref().unwrap()["other"], JsonValue(json!("5")));

    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json.get("other"), Some(&json!("5")));

    let toml = toml::to_string(&p).unwrap();
    let back = parameters_from_toml(&toml);
    assert_eq!(
        back.other.as_ref().and_then(|other| other.get("other")),
        Some(&JsonValue(json!("5"))),
        "the parameter survives the round trip, got: {:?}",
        back.other
    );
}

#[test]
fn stop_words_append_across_layers() {
    use schematic::PartialConfig as _;

    let mut base = PartialParametersConfig {
        stop_words: Some(vec!["STOP".to_owned()].into()),
        ..Default::default()
    };
    let overlay = PartialParametersConfig {
        stop_words: Some(vec!["HALT".to_owned()].into()),
        ..Default::default()
    };

    base.merge(&(), overlay).unwrap();

    assert_eq!(
        base.stop_words,
        Some(vec!["STOP".to_owned(), "HALT".to_owned()].into())
    );
}

/// A parameter cleared by a later file layer reads as unset, the same as one
/// cleared with `--cfg KEY:=null`.
#[test]
fn a_parameter_cleared_in_a_file_or_by_assignment_reads_as_unset() {
    use schematic::PartialConfig as _;

    let lower = || {
        let mut p = PartialParametersConfig::default();
        p.assign_strict(KvAssignment::try_from_cli("verbosity", "low").unwrap())
            .unwrap();
        p.assign_strict(KvAssignment::try_from_cli("seed", "42").unwrap())
            .unwrap();
        p
    };

    let mut from_file = lower();
    let overlay: PartialParametersConfig =
        serde_json::from_value(json!({ "verbosity": null })).unwrap();
    from_file.merge(&(), overlay).unwrap();

    let mut from_cfg = lower();
    from_cfg
        .assign_strict(KvAssignment::try_from_cli("verbosity:", "null").unwrap())
        .unwrap();

    for partial in [from_file, from_cfg] {
        let config = ParametersConfig {
            other: partial.other.unwrap_or_default(),
            ..ParametersConfig::default()
        };

        assert_eq!(config.parameter("verbosity"), None);
        assert_eq!(config.parameter("seed"), Some(&JsonValue(json!("42"))));
        assert_eq!(
            config
                .parameters()
                .map(|(name, _)| name)
                .collect::<Vec<_>>(),
            ["seed"]
        );
    }
}

#[test]
fn assign_known_keys_not_routed_to_other() {
    let mut p = PartialParametersConfig::default();

    let kv = KvAssignment::try_from_cli("temperature", "0.7").unwrap();
    p.assign_strict(kv).unwrap();
    assert!(p.other.is_none());

    let kv = KvAssignment::try_from_cli("max_tokens", "1024").unwrap();
    p.assign_strict(kv).unwrap();
    assert!(p.other.is_none());
}

#[test]
fn assign_service_tier_parses_every_rung() {
    let mut p = PartialParametersConfig::default();

    for (input, expected) in [
        ("off", ServiceTier::Off),
        ("flex", ServiceTier::Flex),
        ("standard", ServiceTier::Standard),
        ("priority", ServiceTier::Priority),
    ] {
        let kv = KvAssignment::try_from_cli("service_tier", input).unwrap();
        p.assign_strict(kv).unwrap();
        assert_eq!(p.service_tier, Some(expected));
    }

    // A key routed to `other` reaches the provider as a raw parameter instead
    // of going through the per-provider tier mapping.
    assert!(p.other.is_none());
}

#[test]
fn assign_rejects_an_unknown_service_tier() {
    let mut p = PartialParametersConfig::default();

    // `auto` and `scale` are rungs individual providers offer that JP does not
    // model; accepting either would hand an unmappable value to the rest.
    for input in ["auto", "scale"] {
        let kv = KvAssignment::try_from_cli("service_tier", input).unwrap();
        assert!(p.assign_strict(kv).is_err(), "`{input}` must not parse");
    }
}

#[test]
fn deserialize_reads_service_tier_from_the_parameter_block() {
    let p = parameters_from_toml(r#"service_tier = "flex""#);

    assert_eq!(p.service_tier, Some(ServiceTier::Flex));

    // Collected instead, it would reach the provider as a raw parameter rather
    // than through the per-provider tier mapping.
    assert_eq!(
        p.other, None,
        "a typed field must not land in the collector"
    );
}

/// `minimal` is OpenAI's and Google's name for the level JP calls `xlow`.
#[test]
fn reasoning_config_from_str_accepts_minimal_as_xlow() {
    assert_eq!(
        ReasoningConfig::from_str("minimal").unwrap(),
        ReasoningConfig::Custom(CustomReasoningConfig {
            effort: ReasoningEffort::Xlow,
            exclude: false,
        })
    );
}

#[test]
fn assign_reasoning_effort_accepts_minimal_as_xlow() {
    let mut p = PartialParametersConfig::default();

    let kv = KvAssignment::try_from_cli("reasoning.effort", "minimal").unwrap();
    p.assign_strict(kv).unwrap();

    assert_eq!(
        p.reasoning,
        Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::Xlow),
                exclude: None,
            }
        ))
    );
}

#[test]
fn deserialize_reads_minimal_reasoning_effort_as_xlow() {
    let p = parameters_from_toml(indoc::indoc!(
        r#"
            [parameters.reasoning]
            effort = "minimal"
        "#
    ));

    assert_eq!(
        p.reasoning,
        Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::Xlow),
                exclude: None,
            }
        ))
    );
}

/// The alias is accepted on input only, so stored configs keep the canonical
/// spelling.
#[test]
fn minimal_reasoning_effort_formats_and_serializes_as_xlow() {
    let effort = ReasoningEffort::from_str("minimal").unwrap();

    assert_eq!(effort.to_string(), "xlow");
    assert_eq!(serde_json::to_value(effort).unwrap(), json!("xlow"));
}
