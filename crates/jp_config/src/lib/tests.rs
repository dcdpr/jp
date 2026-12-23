use assert_matches::assert_matches;
use jp_test::env_var::EnvVarGuard;
use serial_test::serial;
use test_log::test;

use super::*;
use crate::{
    assignment::{KvAssignmentError, KvAssignmentErrorKind},
    assistant::instructions::PartialInstructionsConfig,
    model::id::{ModelIdOrAliasConfig, PartialModelIdOrAliasConfig},
    types::string::PartialMergeableString,
};

#[path = "duration_field_tests.rs"]
mod duration_field_tests;

#[path = "list_strategy_tests.rs"]
mod list_strategy_tests;

#[path = "schema_probe_tests.rs"]
mod schema_probe_tests;

#[path = "schema_shape_tests.rs"]
mod schema_shape_tests;

#[path = "test_support.rs"]
pub mod test_support;

#[path = "unset_tests.rs"]
mod unset_tests;

/// A variable that sets a whole table and one that sets a key inside it apply
/// in the order of their names, so the more specific one wins wherever the
/// environment happens to list it.
#[test]
#[serial(env_vars)]
fn an_env_var_for_a_key_wins_over_one_for_the_table_holding_it() {
    // Set the leaf first: an environment that keeps insertion order lists it
    // first, which is the order that let the table win.
    let _leaf = EnvVarGuard::set("JP_CFG_STYLE_MARKDOWN_THEME", "leaf");
    let _table = EnvVarGuard::set("JP_CFG_STYLE", r#":{"markdown":{"theme":"table"}}"#);

    let partial = PartialAppConfig::from_envs(&mut vec![]).unwrap();

    assert_eq!(partial.style.markdown.theme.as_deref(), Some("leaf"));
}

#[test]
fn test_partial_app_config_empty_serialize() {
    insta::assert_debug_snapshot!(PartialAppConfig::empty());
}

#[test]
fn test_partial_app_config_default_values() {
    insta::assert_debug_snapshot!(PartialAppConfig::default_values(&()));
}

#[test]
fn test_partial_app_config_default() {
    insta::assert_debug_snapshot!(PartialAppConfig::default());
}

#[test]
fn test_app_config_fields() {
    insta::assert_debug_snapshot!(AppConfig::fields());
}

/// The shape every config key accepts, as the schema describes it.
///
/// A schema consumer validating a user's config file sees exactly this, so a
/// diff here is a change to what JP tells the outside world it accepts.
/// Read it against the parser before accepting one.
#[test]
fn test_app_config_schema_shape() {
    insta::assert_snapshot!(test_support::render(&AppConfig::schema()));
}

#[test]
fn the_app_schema_keeps_instruction_elements_resolved_in_both_array_forms() {
    let schema = AppConfig::schema();
    let SchemaType::Struct(app) = &schema.ty else {
        panic!("expected the app struct");
    };
    let SchemaType::Struct(assistant) = &app.fields["assistant"].schema.ty else {
        panic!("expected the assistant struct");
    };
    let SchemaType::Union(instructions) = &assistant.fields["instructions"].schema.ty else {
        panic!("expected the merge wrapper union");
    };
    let SchemaType::Array(bare) = &instructions.variants_types[0].ty else {
        panic!("expected the bare array");
    };
    let SchemaType::Struct(wrapper) = &instructions.variants_types[1].ty else {
        panic!("expected the wrapper struct");
    };
    let SchemaType::Array(wrapped) = &wrapper.fields["value"].schema.ty else {
        panic!("expected the wrapped array");
    };

    for element in [&bare.items_type, &wrapped.items_type] {
        let SchemaType::Struct(instruction) = &element.ty else {
            panic!("expected the instruction struct");
        };
        let fields: Vec<_> = instruction
            .fields
            .iter()
            .map(|(name, field)| {
                (
                    name.as_str(),
                    field.optional,
                    field.nullable,
                    field.schema.nullable,
                )
            })
            .collect();
        assert_eq!(fields, [
            ("description", false, true, false),
            ("examples", false, false, false),
            ("items", false, false, false),
            ("position", true, false, false),
            ("title", false, true, false),
        ]);
        assert_eq!(element.name.as_deref(), Some("InstructionsConfig"));
        assert!(
            instruction.partial,
            "the nested marker must survive for the partial schema"
        );
    }
}

#[test]
fn the_partial_schema_keeps_instruction_elements_partial_in_both_array_forms() {
    for input in [
        r#"{"assistant":{"instructions":[{"title":"Review"}]}}"#,
        r#"{"assistant":{"instructions":{"value":[{"title":"Review"}]}}}"#,
    ] {
        let parsed: PartialAppConfig = serde_json::from_str(input).unwrap();
        assert_eq!(parsed.assistant.instructions.as_slice(), [
            PartialInstructionsConfig {
                title: Some("Review".to_owned()),
                description: None,
                position: None,
                items: None,
                examples: vec![],
            }
        ]);
    }

    let schema = PartialAppConfig::schema();
    let SchemaType::Struct(app) = &schema.ty else {
        panic!("expected the app struct");
    };
    let SchemaType::Union(assistant) = &app.fields["assistant"].schema.ty else {
        panic!("expected a nullable assistant");
    };
    let SchemaType::Struct(assistant) = &assistant.variants_types[0].ty else {
        panic!("expected the assistant struct");
    };
    let SchemaType::Union(nullable_instructions) = &assistant.fields["instructions"].schema.ty
    else {
        panic!("expected nullable instructions");
    };
    let SchemaType::Union(instructions) = &nullable_instructions.variants_types[0].ty else {
        panic!("expected the merge wrapper union");
    };
    let SchemaType::Array(bare) = &instructions.variants_types[0].ty else {
        panic!("expected the bare array");
    };
    let SchemaType::Struct(wrapper) = &instructions.variants_types[1].ty else {
        panic!("expected the wrapper struct");
    };
    let SchemaType::Union(value) = &wrapper.fields["value"].schema.ty else {
        panic!("expected a nullable wrapper value");
    };
    let SchemaType::Array(wrapped) = &value.variants_types[0].ty else {
        panic!("expected the wrapped array");
    };

    for element in [&bare.items_type, &wrapped.items_type] {
        let SchemaType::Struct(instruction) = &element.ty else {
            panic!("expected the instruction struct");
        };
        let fields: Vec<_> = instruction
            .fields
            .iter()
            .map(|(name, field)| {
                (
                    name.as_str(),
                    field.optional,
                    field.nullable,
                    field.schema.nullable,
                )
            })
            .collect();
        assert_eq!(fields, [
            ("description", true, true, true),
            ("examples", true, true, true),
            ("items", true, true, true),
            ("position", true, true, true),
            ("title", true, true, true),
        ]);
        assert_eq!(element.name.as_deref(), Some("PartialInstructionsConfig"));
    }
}

/// A reference has to name a type the partial schema still contains.
///
/// Partializing renames each named struct to `Partial*`.
/// A reference left pointing at the old name resolves to nothing, and a
/// consumer walking a recursive type stops there without saying why.
#[test]
fn the_partial_schema_keeps_its_references_resolvable() {
    /// Collect the name every reference in the tree points at.
    fn references(schema: &Schema, seen: &mut Vec<String>, out: &mut Vec<String>) {
        if let Some(name) = &schema.name {
            if seen.contains(name) {
                return;
            }
            seen.push(name.clone());
        }

        match &schema.ty {
            SchemaType::Reference(inner) => out.push(inner.name.clone()),
            SchemaType::Struct(inner) => {
                for field in inner.fields.values() {
                    references(&field.schema, seen, out);
                }
            }
            SchemaType::Object(inner) => references(&inner.value_type, seen, out),
            SchemaType::Array(inner) => references(&inner.items_type, seen, out),
            SchemaType::Union(inner) => {
                for variant in &inner.variants_types {
                    references(variant, seen, out);
                }
            }
            _ => {}
        }

        if schema.name.is_some() {
            seen.pop();
        }
    }

    let mut names = Vec::new();
    references(&PartialAppConfig::schema(), &mut Vec::new(), &mut names);

    // The tool parameter tree is the recursive type that reaches disk, so the
    // walk has something to check rather than passing over an empty list.
    assert!(!names.is_empty(), "the walk found no references at all");

    let dangling: Vec<_> = names
        .iter()
        .filter(|name| !name.starts_with("Partial"))
        .collect();

    assert!(
        dangling.is_empty(),
        "references left pointing at pre-partial names: {dangling:#?}"
    );
}

/// Setting one field in the inquiry request block leaves its siblings
/// inheriting from the top-level assistant, rather than resolving to `0`.
#[test]
fn inquiry_inherits_unset_request_fields_from_the_assistant() {
    use crate::assistant::request::{CachePolicy, MaxResponseBytes, PartialRequestConfig};

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.request.max_response_bytes = Some(MaxResponseBytes::Bytes(500_000));
    partial.assistant.request.max_retries = Some(7);

    // Only a sibling field is set in the inquiry block.
    partial.conversation.inquiry.assistant.request = PartialRequestConfig {
        cache: Some(CachePolicy::Off),
        ..PartialRequestConfig::default()
    };

    let config = AppConfig::from_partial_with_defaults(partial).expect("valid config");
    let request = config.conversation.inquiry.assistant.request;

    assert_eq!(request.cache, CachePolicy::Off, "the set field survives");
    assert_eq!(
        request.max_response_bytes,
        MaxResponseBytes::Bytes(500_000),
        "an unset sibling inherits the assistant value"
    );
    assert_eq!(
        request.max_retries, 7,
        "inheritance covers every field in the block"
    );

    // The parent keeps its own value; the fill is one-directional.
    assert_eq!(
        config.assistant.request.max_response_bytes,
        MaxResponseBytes::Bytes(500_000)
    );
}

/// The mergeable collections inherit their entries, not just their metadata.
///
/// `MergeableVec::fill_from` keeps its own items by design, so filling the
/// inquiry block from the assistant with it would leave the inquiry's lists
/// empty and let the schematic defaults claim them.
/// `build_sections` reads the inquiry config, so that silently drops a user's
/// instructions and sections from every inquiry.
#[test]
fn inquiry_inherits_assistant_collections() {
    use crate::assistant::{
        instructions::PartialInstructionsConfig, sections::PartialSectionConfig,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.instructions = vec![PartialInstructionsConfig {
        title: Some("House rules".to_owned()),
        items: Some(vec!["Be concise".to_owned()]),
        ..Default::default()
    }]
    .into();
    partial.assistant.system_prompt_sections = vec![PartialSectionConfig {
        content: Some("Context".to_owned()),
        ..Default::default()
    }]
    .into();

    let config = AppConfig::from_partial_with_defaults(partial).expect("valid config");
    let inquiry = &config.conversation.inquiry.assistant;

    assert_eq!(
        inquiry.instructions.len(),
        1,
        "the inquiry inherits the assistant's instructions rather than the type defaults"
    );
    assert_eq!(
        inquiry.instructions[0].title.as_deref(),
        Some("House rules"),
        "and inherits the user's entry, not a default one"
    );
    assert_eq!(
        inquiry.system_prompt_sections.len(),
        1,
        "the inquiry inherits the assistant's prompt sections"
    );
}

/// An inquiry that declares its own collections keeps them.
#[test]
fn an_explicit_inquiry_collection_wins_over_the_assistant() {
    use crate::assistant::instructions::PartialInstructionsConfig;

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.instructions = vec![PartialInstructionsConfig {
        title: Some("Assistant rules".to_owned()),
        ..Default::default()
    }]
    .into();
    partial.conversation.inquiry.assistant.instructions = vec![PartialInstructionsConfig {
        title: Some("Inquiry rules".to_owned()),
        ..Default::default()
    }]
    .into();

    let config = AppConfig::from_partial_with_defaults(partial).expect("valid config");
    let inquiry = &config.conversation.inquiry.assistant;

    assert_eq!(inquiry.instructions.len(), 1);
    assert_eq!(
        inquiry.instructions[0].title.as_deref(),
        Some("Inquiry rules"),
        "a declared list is not merged with the parent's"
    );
    assert_eq!(
        config.assistant.instructions[0].title.as_deref(),
        Some("Assistant rules"),
        "and the parent keeps its own"
    );
}

/// An inquiry value pinned to the same number as the assistant's does not
/// survive a round-trip, and follows a later assistant-only change.
///
/// This records a known limitation rather than desired behavior.
/// `to_partial` only has equality to work from, so it cannot tell a deliberate
/// same-as-parent value from an inherited one.
/// Dropping it is the lesser evil: recording every inherited value instead
/// would stop `assistant` changes from ever reaching the inquiry, which is the
/// far more common path (see
/// `inquiry_inheritance_survives_a_partial_round_trip`).
///
/// Fixing it needs per-field presence to survive resolution.
#[test]
fn a_same_valued_inquiry_pin_is_lost_on_a_round_trip() {
    use crate::assistant::request::MaxResponseBytes;

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.request.max_response_bytes = Some(MaxResponseBytes::Bytes(4096));
    partial
        .conversation
        .inquiry
        .assistant
        .request
        .max_response_bytes = Some(MaxResponseBytes::Bytes(4096));

    let config = AppConfig::from_partial_with_defaults(partial).expect("valid config");

    // Round-trip, then raise only the assistant's ceiling.
    let mut round_tripped = config.to_partial();
    round_tripped.assistant.request.max_response_bytes = Some(MaxResponseBytes::Bytes(999_999));

    let config = AppConfig::from_partial_with_defaults(round_tripped).expect("valid config");

    assert_eq!(
        config
            .conversation
            .inquiry
            .assistant
            .request
            .max_response_bytes,
        MaxResponseBytes::Bytes(999_999),
        "the pin is indistinguishable from inheritance and follows the assistant"
    );
}

/// An explicit inquiry value wins over the inherited assistant value.
#[test]
fn inquiry_request_override_wins_over_the_assistant() {
    use crate::assistant::request::MaxResponseBytes;

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.request.max_response_bytes = Some(MaxResponseBytes::Bytes(500_000));
    partial
        .conversation
        .inquiry
        .assistant
        .request
        .max_response_bytes = Some(MaxResponseBytes::Bytes(4096));

    let config = AppConfig::from_partial_with_defaults(partial).expect("valid config");

    assert_eq!(
        config
            .conversation
            .inquiry
            .assistant
            .request
            .max_response_bytes,
        MaxResponseBytes::Bytes(4096)
    );
    assert_eq!(
        config.assistant.request.max_response_bytes,
        MaxResponseBytes::Bytes(500_000)
    );
}

/// Disabling the ceiling for inquiries alone survives inheritance.
#[test]
fn inquiry_can_disable_a_ceiling_the_assistant_sets() {
    use crate::assistant::request::MaxResponseBytes;

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.request.max_response_bytes = Some(MaxResponseBytes::Bytes(500_000));
    partial
        .conversation
        .inquiry
        .assistant
        .request
        .max_response_bytes = Some(MaxResponseBytes::Disabled);

    let config = AppConfig::from_partial_with_defaults(partial).expect("valid config");

    assert_eq!(
        config
            .conversation
            .inquiry
            .assistant
            .request
            .max_response_bytes,
        MaxResponseBytes::Disabled,
        "an explicit disable must not be overwritten by the inherited value"
    );
}

/// A round-trip through `to_partial` must not freeze an inherited inquiry
/// value.
///
/// `to_partial` is how a resolved config becomes a layer again (a stored
/// conversation config, a `--cfg` baseline).
/// If it recorded the inherited inquiry values verbatim, a later layer that
/// changes `assistant` would no longer reach the inquiry, which is the
/// inheritance silently stopping.
#[test]
fn inquiry_inheritance_survives_a_partial_round_trip() {
    use crate::model::id::{ModelIdConfig, PartialModelIdOrAliasConfig, ProviderId};

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.model.id = ModelIdConfig {
        provider: ProviderId::Anthropic,
        name: "first-model".parse().unwrap(),
    }
    .to_partial()
    .into();

    let config = AppConfig::from_partial_with_defaults(partial).expect("valid config");
    assert_eq!(
        config
            .conversation
            .inquiry
            .assistant
            .model
            .id
            .resolved()
            .unwrap()
            .name
            .as_ref(),
        "first-model",
        "the inquiry inherits the assistant model"
    );

    // Round-trip, then change only the assistant on a later layer.
    let mut round_tripped = config.to_partial();
    round_tripped.assistant.model.id = PartialModelIdOrAliasConfig::Id(
        ModelIdConfig {
            provider: ProviderId::Anthropic,
            name: "second-model".parse().unwrap(),
        }
        .to_partial(),
    );

    let config = AppConfig::from_partial_with_defaults(round_tripped).expect("valid config");

    assert_eq!(
        config
            .conversation
            .inquiry
            .assistant
            .model
            .id
            .resolved()
            .unwrap()
            .name
            .as_ref(),
        "second-model",
        "the inquiry must follow the new assistant model, not the round-tripped copy"
    );
}

/// A changed inquiry model id is recorded whole, so a later layer naming the
/// assistant model by alias cannot strand it.
///
/// A resolved config becomes a layer again through `to_partial` (a stored
/// conversation config, a `--cfg` baseline), which records the inquiry model as
/// a diff against the assistant's.
/// A diff keeping only the differing field would leave the inquiry holding a
/// name and no provider, and an assistant named by alias carries no provider
/// field to fill it back in.
#[test]
fn inquiry_model_survives_an_aliased_assistant_layer() {
    use crate::{
        model::id::{ModelIdConfig, PartialModelIdOrAliasConfig, ProviderId},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.providers.llm.aliases.insert(
        "opus".to_owned(),
        PartialModelIdOrAliasConfig::from("anthropic/claude-opus-5"),
    );
    partial.assistant.model.id = ModelIdConfig {
        provider: ProviderId::Anthropic,
        name: "claude-opus-5".parse().unwrap(),
    }
    .to_partial()
    .into();

    // Same provider as the assistant, different model.
    partial.conversation.inquiry.assistant.model.id = ModelIdConfig {
        provider: ProviderId::Anthropic,
        name: "claude-haiku-4-5".parse().unwrap(),
    }
    .to_partial()
    .into();

    let mut round_tripped = build(partial).expect("valid config").to_partial();

    assert_eq!(
        round_tripped
            .conversation
            .inquiry
            .assistant
            .model
            .id
            .to_string(),
        "anthropic/claude-haiku-4-5",
        "the recorded diff carries the whole id, not just the changed name"
    );

    round_tripped.assistant.model.id = PartialModelIdOrAliasConfig::Alias("opus".to_owned());

    let config = build(round_tripped).expect("valid config");

    assert_eq!(
        config
            .conversation
            .inquiry
            .assistant
            .model
            .id
            .resolved()
            .unwrap()
            .to_string(),
        "anthropic/claude-haiku-4-5",
        "the inquiry keeps its own model, provider included"
    );
}

/// An inquiry model keeps its own provider when the assistant moves to another
/// one.
///
/// An id is one value across two fields: an inquiry left holding only
/// `claude-haiku-4-5` takes `openai` from the assistant below it and resolves
/// to a model that does not exist, which fails only once the request is sent.
#[test]
fn an_inquiry_model_keeps_its_provider_when_the_assistant_changes_provider() {
    use crate::{
        model::id::{ModelIdConfig, PartialModelIdOrAliasConfig, ProviderId},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.providers.llm.aliases.insert(
        "sol".to_owned(),
        PartialModelIdOrAliasConfig::from("openai/gpt-5.6-sol"),
    );
    partial.assistant.model.id = ModelIdConfig {
        provider: ProviderId::Anthropic,
        name: "claude-opus-5".parse().unwrap(),
    }
    .to_partial()
    .into();
    partial.conversation.inquiry.assistant.model.id = ModelIdConfig {
        provider: ProviderId::Anthropic,
        name: "claude-haiku-4-5".parse().unwrap(),
    }
    .to_partial()
    .into();

    // The assistant moves to another provider; the inquiry says nothing about
    // it.
    let mut round_tripped = build(partial).expect("valid config").to_partial();
    round_tripped.assistant.model.id = PartialModelIdOrAliasConfig::Alias("sol".to_owned());

    let config = build(round_tripped).expect("valid config");

    assert_eq!(
        config
            .conversation
            .inquiry
            .assistant
            .model
            .id
            .resolved()
            .unwrap()
            .to_string(),
        "anthropic/claude-haiku-4-5",
        "the inquiry keeps the provider its own model needs"
    );
    assert_eq!(
        config.assistant.model.id.resolved().unwrap().to_string(),
        "openai/gpt-5.6-sol",
        "and the assistant moves to the model its alias names"
    );
}

/// A half-written inquiry model id takes its missing half from an assistant
/// model named by alias.
///
/// `--cfg conversation.inquiry.assistant.model.id.name=<name>` sets one field
/// of the pair.
/// The other has to come from the assistant, which is reachable only once the
/// alias naming it has been resolved.
#[test]
fn a_half_written_inquiry_model_id_inherits_from_an_aliased_assistant() {
    use crate::{
        model::id::{PartialModelIdConfig, PartialModelIdOrAliasConfig},
        util::build,
    };

    let mut partial = PartialAppConfig::new_test();
    partial.providers.llm.aliases.insert(
        "opus".to_owned(),
        PartialModelIdOrAliasConfig::from("anthropic/claude-opus-5"),
    );
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Alias("opus".to_owned());
    partial.conversation.inquiry.assistant.model.id = PartialModelIdConfig {
        provider: None,
        name: Some("claude-haiku-4-5".parse().unwrap()),
    }
    .into();

    let config = build(partial).expect("valid config");

    assert_eq!(
        config
            .conversation
            .inquiry
            .assistant
            .model
            .id
            .resolved()
            .unwrap()
            .to_string(),
        "anthropic/claude-haiku-4-5",
        "the inquiry keeps its own name and inherits the assistant's provider"
    );
    assert_eq!(
        config.assistant.model.id.resolved().unwrap().to_string(),
        "anthropic/claude-opus-5",
        "and the assistant keeps the model its alias names"
    );
}

/// An alias the map cannot resolve is still reported as an unresolved alias,
/// not as a missing field.
#[test]
fn an_unknown_assistant_alias_reports_itself() {
    use crate::{model::id::PartialModelIdOrAliasConfig, util::build};

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Alias("nope".to_owned());

    let error = build(partial).unwrap_err().to_string();

    assert_eq!(
        error,
        "assistant.model.id: model ID does not match a known alias nor matches the full ID format \
         <provider>/<model>",
        "an unresolvable alias is reported as one, not as a missing field"
    );
}

/// An inquiry value the user genuinely set survives the same round-trip.
#[test]
fn an_explicit_inquiry_value_survives_a_partial_round_trip() {
    use crate::assistant::request::MaxResponseBytes;

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.request.max_response_bytes = Some(MaxResponseBytes::Bytes(500_000));
    partial
        .conversation
        .inquiry
        .assistant
        .request
        .max_response_bytes = Some(MaxResponseBytes::Bytes(4096));

    let config = AppConfig::from_partial_with_defaults(partial).expect("valid config");
    let config = AppConfig::from_partial_with_defaults(config.to_partial()).expect("valid config");

    assert_eq!(
        config
            .conversation
            .inquiry
            .assistant
            .request
            .max_response_bytes,
        MaxResponseBytes::Bytes(4096),
        "an explicitly-set inquiry value is not mistaken for an inherited one"
    );
}

/// A dropped MCP argument is recorded, rather than producing an event holding
/// nothing but the server's transport tag on every turn.
///
/// `arguments` carries its own merge strategy, so the delta says `replace` and
/// the fold reaches the shorter list.
/// Before it could, appending was unable to express the removal, the difference
/// went unrecorded, and the next turn computed the same non-delta again.
#[test]
fn a_dropped_mcp_argument_is_recorded() {
    use crate::providers::mcp::{McpProviderConfig, StdioConfig};

    let server = |arguments: &[&str]| {
        McpProviderConfig::Stdio(StdioConfig {
            command: "just".into(),
            arguments: arguments.iter().map(|a| (*a).to_owned()).collect(),
            variables: vec![],
            checksum: None,
            optional: false,
            startup_timeout_secs: 60,
        })
    };

    let mut prev = AppConfig::new_test();
    prev.providers
        .mcp
        .insert("bookworm".to_owned(), server(&["serve", "--verbose"]));

    let mut next = prev.clone();
    next.providers
        .mcp
        .insert("bookworm".to_owned(), server(&["serve"]));

    let delta = prev.to_partial().delta(next.to_partial());

    let entry = delta
        .providers
        .mcp
        .get("bookworm")
        .expect("the change is recorded");

    let crate::providers::mcp::PartialMcpProviderConfig::Stdio(stdio) = entry else {
        panic!("bookworm is a stdio server");
    };
    assert_eq!(
        stdio.arguments.as_deref(),
        Some(&vec!["serve".to_owned()]),
        "the delta carries the whole list, since appending cannot shorten one"
    );
}

/// A server the user removed is recorded twice over, so the conversation stops
/// starting it.
///
/// Entries merge by key, which is what lets a server the workspace config
/// gained reach a conversation created before it existed.
/// That same property means a deep merge would resurrect a removed one, so the
/// delta states `replace` and carries the map the user is left with.
///
/// The value settles the conversation's own fold.
/// The path settles the layer above it, where the conversation is filled from
/// the config files and a server it does not hold would otherwise read as one
/// it never mentioned.
#[test]
fn a_removed_mcp_server_is_recorded() {
    use crate::providers::mcp::{McpProviderConfig, StdioConfig};

    let mut prev = AppConfig::new_test();
    prev.providers.mcp.insert(
        "bookworm".to_owned(),
        McpProviderConfig::Stdio(StdioConfig {
            command: "just".into(),
            arguments: vec!["serve".to_owned()],
            variables: vec![],
            checksum: None,
            optional: false,
            startup_timeout_secs: 60,
        }),
    );

    let mut next = prev.clone();
    next.providers.mcp.shift_remove("bookworm");

    let mut unsets = Vec::new();
    let delta = prev
        .to_partial()
        .delta_with_unsets(next.to_partial(), "", &mut unsets);

    assert_eq!(
        unsets,
        ["providers.mcp.bookworm"],
        "the removed key reports its path, so filling cannot restore it"
    );
    assert!(
        delta.providers.mcp.discard_when_merged() || !delta.providers.mcp.is_empty(),
        "the delta carries the map the user is left with"
    );

    let mut folded = prev.to_partial();
    folded.merge(&(), delta).expect("folding cannot fail");

    assert!(
        !crate::util::build(folded)
            .expect("valid config")
            .providers
            .mcp
            .contains_key("bookworm"),
        "the server is gone after the fold"
    );
}

/// A field cleared inside a surviving parameter is gone after the fold.
///
/// No parameter key disappears, so the map merges key by key and the entry
/// carries its own delta — which has no way to say a field went away.
/// The path is what says it, and applying it is what removes the value, so the
/// path has to be one assignment can reach.
#[test]
fn a_cleared_parameter_field_is_gone_after_the_fold() {
    use indexmap::IndexMap;
    use serde_json::json;

    use crate::conversation::tool::{
        PartialOneOrManyTypes, PartialToolConfig, PartialToolParameterConfig, ToolSource,
    };

    let with_enum = |enumeration: Option<Vec<serde_json::Value>>| {
        let mut partial = PartialAppConfig::new_test();
        partial
            .conversation
            .tools
            .tools
            .insert("bash".to_owned(), PartialToolConfig {
                source: Some(ToolSource::Local { tool: None }),
                parameters: IndexMap::from_iter([("cmd".to_owned(), PartialToolParameterConfig {
                    kind: Some(PartialOneOrManyTypes::One("string".to_owned())),
                    enumeration,
                    ..PartialToolParameterConfig::default()
                })])
                .into(),
                ..PartialToolConfig::default()
            });

        partial
    };

    let prev = with_enum(Some(vec![json!("check")]));
    let next = with_enum(None);

    let mut unsets = Vec::new();
    let delta = prev.delta_with_unsets(next, "", &mut unsets);

    assert_eq!(unsets, ["conversation.tools.bash.parameters.cmd.enum"]);

    let mut folded = prev.clone();
    for path in &unsets {
        folded
            .unset(path)
            .expect("a reported path is one assignment can apply");
    }
    folded.merge(&(), delta).expect("folding cannot fail");

    let parameters = &folded.conversation.tools.tools["bash"].parameters;
    assert_eq!(
        parameters["cmd"].enumeration, None,
        "the values the user stopped accepting do not come back"
    );
    assert_eq!(
        parameters["cmd"].kind,
        Some(PartialOneOrManyTypes::One("string".to_owned())),
        "and the parameter keeps the fields it still states"
    );
}

/// A server only the workspace config declares reaches an existing
/// conversation.
///
/// The conversation layer is a resolved snapshot merged over the layer built
/// from the config files.
/// Stating `replace` on that snapshot would drop every server the files declare
/// and the conversation does not, so it merges per key instead.
#[test]
fn a_server_added_to_the_workspace_reaches_an_existing_conversation() {
    use schematic::PartialConfig as _;

    use crate::providers::mcp::{McpProviderConfig, StdioConfig};

    let server = |command: &str| {
        McpProviderConfig::Stdio(StdioConfig {
            command: command.into(),
            arguments: vec![],
            variables: vec![],
            checksum: None,
            optional: false,
            startup_timeout_secs: 60,
        })
    };

    // The conversation was created knowing only `bookworm`.
    let mut conversation = AppConfig::new_test();
    conversation
        .providers
        .mcp
        .insert("bookworm".to_owned(), server("just"));

    // The workspace config has since gained `kagi`.
    let mut files = PartialAppConfig::new_test();
    files
        .providers
        .mcp
        .insert("kagi".to_owned(), server("kagi").to_partial());

    files
        .merge(&(), conversation.to_partial())
        .expect("merging cannot fail");
    let resolved = crate::util::build(files).expect("valid config");

    assert!(
        resolved.providers.mcp.contains_key("kagi"),
        "a server only the files declare survives the conversation layer"
    );
    assert!(
        resolved.providers.mcp.contains_key("bookworm"),
        "the conversation's own server survives too"
    );
}

/// A label rule only the workspace config declares reaches an existing
/// conversation, the same way a server or a tool does.
#[test]
fn a_label_added_to_the_workspace_reaches_an_existing_conversation() {
    use schematic::PartialConfig as _;

    use crate::conversation::label::LabelConfig;

    // The conversation was created knowing only `topic`.
    let mut conversation = AppConfig::new_test();
    conversation
        .conversation
        .labels
        .insert("topic".to_owned(), LabelConfig::Static("rust".to_owned()));

    // The workspace config has since gained `area`.
    let mut files = PartialAppConfig::new_test();
    files.conversation.labels.insert(
        "area".to_owned(),
        LabelConfig::Static("config".to_owned()).to_partial(),
    );

    files
        .merge(&(), conversation.to_partial())
        .expect("merging cannot fail");
    let resolved = crate::util::build(files).expect("valid config");

    assert!(
        resolved.conversation.labels.contains_key("area"),
        "a label only the files declare survives the conversation layer"
    );
    assert!(
        resolved.conversation.labels.contains_key("topic"),
        "the conversation's own label survives too"
    );
}

/// A union that names an expanded form contributes both the shorthand path and
/// the expanded keys; a union of distinct values contributes only its path.
///
/// `enable` accepts `true` or `{ state, allow_toggle }`, and `editor.cmd`
/// accepts `"code --wait"` or `{ program, args }`.
/// Both spell one value two ways, so every spelling is writable.
/// `assistant.model.id` is either an id or an alias resolved through a lookup,
/// which are different values rather than spellings of one, so it contributes
/// only its own path.
#[test]
fn fields_follows_a_unions_expanded_form() {
    let fields = AppConfig::fields();
    let has = |key: &str| fields.contains(&key.to_owned());

    assert!(
        has("conversation.tools.*.enable"),
        "the shorthand `enable = true` stays writable"
    );
    assert!(
        has("conversation.tools.*.enable.state") && has("conversation.tools.*.enable.allow_toggle"),
        "the expanded form contributes its keys"
    );

    assert!(
        has("editor.cmd"),
        "the shorthand `cmd = \"code\"` stays writable"
    );
    assert!(
        has("editor.cmd.program") && has("editor.cmd.args") && has("editor.cmd.shell"),
        "the table form contributes its keys"
    );

    assert!(has("assistant.model.id"), "an id-or-alias is a leaf");
    assert!(
        !has("assistant.model.id.provider"),
        "an alias is not a spelling of an id, so its keys are not reported"
    );
}

/// Every assignable sub-field of an optional nested config appears in
/// `fields()`.
///
/// `Option<NestedConfig>` renders as a nullable union rather than a struct, so
/// a walk that only descends into structs stops at the block and reports it as
/// a leaf.
/// `assign` routes into those sub-keys regardless, and `envs()` is derived from
/// `fields()`, so the omission silently costs the env-var form of every key
/// inside such a block.
#[test]
fn fields_descends_into_optional_nested_configs() {
    let fields = AppConfig::fields();

    for key in [
        "conversation.title.generate.model.id",
        "style.reasoning.summary_model.id",
    ] {
        assert!(
            fields.contains(&key.to_owned()),
            "{key} is assignable but missing from fields()"
        );
    }

    // The block itself is no longer reported as a leaf: it has no value of its
    // own to set.
    assert!(
        !fields.contains(&"conversation.title.generate.model".to_owned()),
        "the containing block must not also appear as a leaf"
    );
}

#[test]
fn test_ensure_no_missing_assignments() {
    // File-only keys describe the file declaring them, so they cannot be
    // assigned via CLI.
    let skip_fields = ["extends", "inherit", "config_load_paths"];

    for field in AppConfig::fields() {
        if skip_fields.contains(&field.as_str()) {
            continue;
        }

        let mut p = PartialAppConfig::default();
        let kv = KvAssignment::try_from_cli(&field, "foo").unwrap();
        if let Err(error) = p.assign_strict(kv) {
            let Ok(error) = error.downcast::<KvAssignmentError>() else {
                continue;
            };

            match &error.error {
                KvAssignmentErrorKind::KvParse { .. }
                | KvAssignmentErrorKind::UnknownKey
                | KvAssignmentErrorKind::Moved { .. }
                | KvAssignmentErrorKind::FileOnly
                | KvAssignmentErrorKind::UnknownIndex { .. } => {}

                KvAssignmentErrorKind::Json(_)
                | KvAssignmentErrorKind::Parse { .. }
                | KvAssignmentErrorKind::Type { .. }
                | KvAssignmentErrorKind::ParseBool(_)
                | KvAssignmentErrorKind::ParseInt(_)
                | KvAssignmentErrorKind::ParseFloat(_) => continue,
            }

            panic!("unexpected error for field '{field}': {error:?}");
        }
    }
}

/// `extends`, `inherit`, and `config_load_paths` are file-only and fail
/// assignment outright rather than being recorded as unknown keys.
#[test]
fn assigning_a_key_only_a_file_can_set_is_an_error() {
    for (kv, expected) in [
        (
            KvAssignment::try_from_cli("inherit", "false").unwrap(),
            "inherit: can only be set in a config file",
        ),
        (
            KvAssignment::try_from_env("inherit", "false").unwrap(),
            "inherit: can only be set in a config file",
        ),
        (
            KvAssignment::try_from_cli("config_load_paths", "agents").unwrap(),
            "config_load_paths: can only be set in a config file",
        ),
        (
            KvAssignment::try_from_env("config_load_paths", "agents").unwrap(),
            "config_load_paths: can only be set in a config file",
        ),
        (
            KvAssignment::root_json(serde_json::json!({ "inherit": false })),
            "inherit: can only be set in a config file",
        ),
        (
            KvAssignment::try_from_cli("extends", "other.toml").unwrap(),
            "extends: can only be set in a config file",
        ),
        (
            KvAssignment::try_from_env("extends", "other.toml").unwrap(),
            "extends: can only be set in a config file",
        ),
        (
            KvAssignment::root_json(serde_json::json!({ "extends": ["other.toml"] })),
            "extends: can only be set in a config file",
        ),
    ] {
        let mut partial = PartialAppConfig::empty();
        let mut unknown = UnknownKeys::default();

        let error = partial.assign(kv, &mut unknown).unwrap_err();

        assert_eq!(error.to_string(), expected);
        assert_eq!(unknown, UnknownKeys::default(), "{expected}");
        assert_eq!(partial, PartialAppConfig::empty(), "{expected}");
    }
}

/// Writing to a config file, the keys only a file can set are assigned like any
/// other, from a key or from a root object.
#[test]
fn a_file_target_takes_the_keys_only_a_file_can_set() {
    let mut p = PartialAppConfig::empty();
    let mut unknown = vec![];

    for kv in [
        KvAssignment::try_from_cli("inherit", "false").unwrap(),
        KvAssignment::try_from_cli("config_load_paths", "foo,bar").unwrap(),
        KvAssignment::try_from_cli("extends", "base.toml").unwrap(),
        KvAssignment::try_from_cli(
            "extends+:",
            r#"[{"path": "late.toml", "strategy": "after"}]"#,
        )
        .unwrap(),
        KvAssignment::root_json(serde_json::json!({
            "assistant": { "name": "jp", "nmae": "typo" },
        })),
    ] {
        p.assign_to_file(kv, &Source::Cfg, &mut unknown).unwrap();
    }

    assert_eq!(p.inherit, Some(false));
    assert_eq!(
        p.config_load_paths,
        Some(vec![RelativePathBuf::from("foo"), "bar".into()].into())
    );
    assert_eq!(
        serde_json::to_value(&p.extends).unwrap(),
        serde_json::json!(["base.toml", { "path": "late.toml", "strategy": "after" }])
    );
    assert_eq!(p.assistant.name.as_deref(), Some("jp"));

    let paths: Vec<_> = unknown.iter().map(UnknownField::dotted_path).collect();
    assert_eq!(paths, ["assistant.nmae"]);
}

#[test]
fn test_partial_app_config_assign() {
    let mut p = PartialAppConfig::default();

    let kv = KvAssignment::try_from_cli("assistant.name", "foo").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.assistant.name.as_deref(), Some("foo"));

    let kv = KvAssignment::try_from_cli("assistant:", r#"{"name":"bar","system_prompt":"baz"}"#)
        .unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.assistant.name.as_deref(), Some("bar"));
    assert_eq!(p.assistant.system_prompt.as_deref(), Some("baz"));

    let kv = KvAssignment::try_from_cli("config_load_paths:", "[true]").unwrap();
    let error = p
        .assign_to_file(kv, &Source::Cfg, &mut vec![])
        .unwrap_err()
        .downcast::<KvAssignmentError>()
        .unwrap()
        .error;

    assert_matches!(
        error,
        KvAssignmentErrorKind::Type { need, .. } if need == ["string"]
    );
}

/// A model `id` written as an object is one value, whichever JSON form carries
/// it: the root object, a key's JSON value, or an object inside a listed item.
/// A dotted key edits one half of the id instead.
#[test]
fn an_id_object_replaces_the_id_in_every_json_form() {
    use crate::model::id::{PartialModelIdConfig, ProviderId};

    // The provider alone: the id these forms leave behind.
    let openai_only = PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
        provider: Some(ProviderId::Openai),
        name: None,
    });

    // A partial whose assistant and first compaction rule both name
    // `anthropic/claude-haiku-4-5`.
    let configured = || {
        let mut p = PartialAppConfig::empty();
        for (key, value) in [
            ("assistant.model.id", "anthropic/claude-haiku-4-5"),
            (
                "conversation.compaction.rules:",
                r#"[{"summary": {"model": {"id": "anthropic/claude-haiku-4-5"}}}]"#,
            ),
        ] {
            p.assign_strict(KvAssignment::try_from_cli(key, value).unwrap())
                .unwrap();
        }
        p
    };
    let rule_id = |p: &PartialAppConfig| {
        p.conversation.compaction.rules[0]
            .summary
            .as_ref()
            .and_then(|summary| summary.model.as_ref())
            .map(|model| model.id.clone())
    };

    let mut root = configured();
    root.assign_strict(KvAssignment::root_json(serde_json::json!({
        "assistant": { "model": { "id": { "provider": "openai" } } }
    })))
    .unwrap();
    assert_eq!(root.assistant.model.id, openai_only);

    let mut key = configured();
    key.assign_strict(
        KvAssignment::try_from_cli("assistant.model.id:", r#"{"provider": "openai"}"#).unwrap(),
    )
    .unwrap();
    assert_eq!(key.assistant.model.id, openai_only);

    let mut listed = configured();
    listed
        .assign_strict(
            KvAssignment::try_from_cli(
                "conversation.compaction.rules.0:",
                r#"{"summary": {"model": {"id": {"provider": "openai"}}}}"#,
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(rule_id(&listed), Some(openai_only));

    let mut dotted = configured();
    dotted
        .assign_strict(KvAssignment::try_from_cli("assistant.model.id.provider", "openai").unwrap())
        .unwrap();
    assert_eq!(
        dotted.assistant.model.id,
        PartialModelIdOrAliasConfig::from("openai/claude-haiku-4-5")
    );
}

/// Assigning a nested plugin option via a dotted key preserves the plugin's
/// other fields and sibling plugins configured in earlier layers.
#[test]
fn a_dotted_plugin_option_keeps_the_run_policy() {
    let configured = || {
        let mut p = PartialAppConfig::empty();
        for key in ["plugins.command.ticket.run", "plugins.command.wiki.run"] {
            p.assign_strict(KvAssignment::try_from_cli(key, "allow").unwrap())
                .unwrap();
        }
        p
    };
    let run = |p: &PartialAppConfig, plugin: &str| {
        p.plugins
            .command
            .plugins
            .clone()
            .into_map()
            .get(plugin)
            .and_then(|plugin| plugin.run)
    };

    let mut dotted = configured();
    dotted
        .assign_strict(
            KvAssignment::try_from_cli("plugins.command.ticket.options.assistant", "Ada via jp")
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        run(&dotted, "ticket"),
        Some(plugins::command::RunPolicy::Allow)
    );
    assert_eq!(
        run(&dotted, "wiki"),
        Some(plugins::command::RunPolicy::Allow)
    );
}

#[test]
fn config_load_paths_append_across_layers() {
    // Each layer adds its search directories to the accumulated list instead of
    // replacing it, and a directory named by two layers is kept once. Order
    // matters downstream: `--cfg <name>` resolution walks the list and takes
    // the first directory that holds a matching file.
    let mut base = PartialAppConfig::empty();
    base.config_load_paths =
        Some(vec![RelativePathBuf::from(".jp/global"), ".jp/shared".into()].into());

    let mut overlay = PartialAppConfig::empty();
    overlay.config_load_paths =
        Some(vec![RelativePathBuf::from(".jp/shared"), ".jp/workspace".into()].into());

    base.merge(&(), overlay).unwrap();

    let want: Vec<RelativePathBuf> = vec![
        ".jp/global".into(),
        ".jp/shared".into(),
        ".jp/workspace".into(),
    ];
    assert_eq!(base.config_load_paths, Some(want.into()));
}

#[test]
fn assign_routes_nested_system_prompt_keys() {
    use crate::types::string::{
        MergedStringStrategy, PartialMergeableString, PartialMergedString, StringDedup,
    };

    // `--cfg assistant.system_prompt.dedup=false` addresses the merge metadata,
    // so it has to reach `PartialMergedString` rather than stopping at
    // `PartialAssistantConfig` with an unknown key.
    let mut p = PartialAppConfig::default();

    let kv = KvAssignment::try_from_cli("assistant.system_prompt.dedup", "false").unwrap();
    p.assign_strict(kv).unwrap();

    let kv = KvAssignment::try_from_cli("assistant.system_prompt.strategy", "prepend").unwrap();
    p.assign_strict(kv).unwrap();

    assert_eq!(
        p.assistant.system_prompt,
        Some(PartialMergeableString::Merged(PartialMergedString {
            value: None,
            strategy: Some(MergedStringStrategy::Prepend),
            separator: None,
            discard_when_merged: None,
            dedup: Some(StringDedup::Off),
        }))
    );

    // `inherit` states no opinion, leaving the opt-out set above in force.
    let kv = KvAssignment::try_from_cli("assistant.system_prompt.dedup", "inherit").unwrap();
    p.assign_strict(kv).unwrap();

    assert_eq!(
        p.assistant.system_prompt,
        Some(PartialMergeableString::Merged(PartialMergedString {
            value: None,
            strategy: Some(MergedStringStrategy::Prepend),
            separator: None,
            discard_when_merged: None,
            dedup: Some(StringDedup::Off),
        }))
    );

    // `system_prompt_sections` shares the `system_prompt` prefix but is a
    // different field, and must not be captured by the nested route.
    let kv = KvAssignment::try_from_cli("assistant.system_prompt_sections:", r#"[{"tag":"foo"}]"#)
        .unwrap();
    p.assign_strict(kv).unwrap();

    assert_eq!(
        p.assistant.system_prompt_sections.first().unwrap().tag,
        Some("foo".to_owned())
    );
}

#[test]
fn metadata_only_system_prompt_keeps_the_default_prompt() {
    // A metadata-only override states no value, so the built-in default has to
    // survive gap-filling. Without it, `--cfg assistant.system_prompt.dedup=false`
    // resolves the prompt to an empty string.
    let mut p = PartialAppConfig::new_test();

    let kv = KvAssignment::try_from_cli("assistant.system_prompt.dedup", "false").unwrap();
    p.assign_strict(kv).unwrap();

    let config = AppConfig::from_partial_with_defaults(p).unwrap();

    assert_eq!(
        config.assistant.system_prompt.as_deref(),
        Some("You are a helpful assistant.")
    );
}

/// Unrecognized fields on `assistant.system_prompt` leave a plain string prompt
/// unchanged instead of promoting it to the merge-metadata form.
#[test]
fn an_unknown_system_prompt_field_leaves_a_plain_prompt_plain() {
    let mut p = PartialAppConfig::empty();
    p.assign_strict(KvAssignment::try_from_cli("assistant.system_prompt", "base").unwrap())
        .unwrap();

    let mut unknown = UnknownKeys::default();
    p.assign(
        KvAssignment::try_from_cli("assistant.system_prompt.dedpu", "false").unwrap(),
        &mut unknown,
    )
    .unwrap();

    assert_eq!(
        p.assistant.system_prompt,
        Some(PartialMergeableString::String("base".to_owned()))
    );
    assert_eq!(unknown.as_slice().len(), 1);
}

#[test]
fn scalar_system_prompt_accepts_nested_metadata() {
    use crate::types::string::{
        MergedStringStrategy, PartialMergeableString, PartialMergedString, StringDedup,
    };

    // A lower layer supplying the common scalar form must not block a dotted
    // override. The scalar is promoted to `Merged` with `replace` pinned, which
    // is what the plain form means.
    let mut p = PartialAppConfig::new_test();

    let kv = KvAssignment::try_from_cli("assistant.system_prompt", "base").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.assistant.system_prompt,
        Some(PartialMergeableString::String("base".to_owned()))
    );

    let kv = KvAssignment::try_from_cli("assistant.system_prompt.dedup", "false").unwrap();
    p.assign_strict(kv).unwrap();

    assert_eq!(
        p.assistant.system_prompt,
        Some(PartialMergeableString::Merged(PartialMergedString {
            value: Some("base".to_owned()),
            strategy: Some(MergedStringStrategy::Replace),
            separator: None,
            discard_when_merged: None,
            dedup: Some(StringDedup::Off),
        }))
    );

    // The promotion preserves the scalar's meaning end to end.
    let config = AppConfig::from_partial_with_defaults(p).unwrap();
    assert_eq!(config.assistant.system_prompt.as_deref(), Some("base"));
}

#[test]
fn resolve_model_aliases_resolves_assistant_model() {
    use crate::model::id::{
        ModelIdConfig, ModelIdOrAliasConfig, PartialModelIdOrAliasConfig, ProviderId,
    };

    let aliases = IndexMap::from([(
        "haiku".to_owned(),
        ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Anthropic,
            name: "claude-haiku-4-5".parse().unwrap(),
        }),
    )]);

    let mut partial = PartialAppConfig::empty();
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Alias("haiku".into());

    partial.resolve_model_aliases(&aliases);

    match &partial.assistant.model.id {
        PartialModelIdOrAliasConfig::Id(id) => {
            assert_eq!(id.provider, Some(ProviderId::Anthropic));
            assert_eq!(id.name.as_ref().unwrap().to_string(), "claude-haiku-4-5");
        }
        PartialModelIdOrAliasConfig::Alias(a) => panic!("expected Id, got Alias({a})"),
    }
}

/// Compaction rules are stored in a conversation's config like every other
/// field, so a summary model named by alias has to resolve before they are.
#[test]
fn resolve_model_aliases_resolves_compaction_summary_models() {
    let aliases = IndexMap::from([(
        "fast".to_owned(),
        "ollama/llama3.2:3b"
            .parse::<ModelIdOrAliasConfig>()
            .unwrap(),
    )]);

    let mut partial = PartialAppConfig::empty();
    partial
        .assign_strict(
            KvAssignment::try_from_cli(
                "conversation.compaction.rules:",
                r#"[{"summary": {"model": {"id": "fast"}}}, {"reasoning": "strip"}]"#,
            )
            .unwrap(),
        )
        .unwrap();

    partial.resolve_model_aliases(&aliases);

    let ids: Vec<_> = partial
        .conversation
        .compaction
        .rules
        .iter()
        .map(|rule| {
            rule.summary
                .as_ref()
                .and_then(|summary| summary.model.as_ref())
                .map(|model| model.id.clone())
        })
        .collect();

    assert_eq!(ids, [
        Some(PartialModelIdOrAliasConfig::from("ollama/llama3.2:3b")),
        None
    ]);
}

/// `style.reasoning.summary_model` names a model like the other model fields,
/// so an alias in it resolves before a partial is stored in a conversation.
#[test]
fn resolve_model_aliases_resolves_the_reasoning_summary_model() {
    let aliases = IndexMap::from([(
        "fast".to_owned(),
        "ollama/llama3.2:3b"
            .parse::<ModelIdOrAliasConfig>()
            .unwrap(),
    )]);

    let mut partial = PartialAppConfig::empty();
    partial
        .assign_strict(
            KvAssignment::try_from_cli("style.reasoning.summary_model.id", "fast").unwrap(),
        )
        .unwrap();

    partial.resolve_model_aliases(&aliases);

    assert_eq!(
        partial.style.reasoning.summary_model.map(|model| model.id),
        Some(PartialModelIdOrAliasConfig::from("ollama/llama3.2:3b"))
    );
}

/// The same alias resolves when the config is built, so none reaches the
/// resolved config.
#[test]
fn build_resolves_the_reasoning_summary_model_alias() {
    let mut partial = PartialAppConfig::new_test();
    partial.providers.llm.aliases.insert(
        "fast".to_owned(),
        PartialModelIdOrAliasConfig::from("ollama/llama3.2:3b"),
    );
    partial
        .assign_strict(
            KvAssignment::try_from_cli("style.reasoning.summary_model.id", "fast").unwrap(),
        )
        .unwrap();

    let config = util::build(partial).unwrap();

    assert_eq!(
        config.style.reasoning.summary_model.map(|model| model.id),
        Some(
            "ollama/llama3.2:3b"
                .parse::<ModelIdOrAliasConfig>()
                .unwrap()
                .into()
        )
    );
}

#[test]
fn resolve_model_aliases_leaves_direct_id_unchanged() {
    use crate::model::id::{PartialModelIdConfig, PartialModelIdOrAliasConfig, ProviderId};

    let aliases = IndexMap::new();
    let mut partial = PartialAppConfig::empty();
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
        provider: Some(ProviderId::Google),
        name: "gemini-pro".parse().ok(),
    });

    partial.resolve_model_aliases(&aliases);

    match &partial.assistant.model.id {
        PartialModelIdOrAliasConfig::Id(id) => {
            assert_eq!(id.provider, Some(ProviderId::Google));
        }
        PartialModelIdOrAliasConfig::Alias(a) => panic!("expected Id, got Alias({a})"),
    }
}

#[test]
fn build_resolves_aliases() {
    use crate::{
        conversation::tool::RunMode,
        model::id::{ModelIdConfig, ModelIdOrAliasConfig, PartialModelIdOrAliasConfig, ProviderId},
        util::build,
    };

    let mut partial = PartialAppConfig::default();
    partial.conversation.tools.defaults.run = Some(RunMode::Ask);
    partial.providers.llm.aliases.insert(
        "mymodel".to_owned(),
        ModelIdConfig {
            provider: ProviderId::Anthropic,
            name: "claude-haiku-4-5".parse().unwrap(),
        }
        .to_partial()
        .into(),
    );
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Alias("mymodel".into());

    let config = build(partial).expect("valid config");

    assert!(
        matches!(
            config.assistant.model.id.get(),
            Some(ModelIdOrAliasConfig::Id(_))
        ),
        "expected Id variant after build, got: {:?}",
        config.assistant.model.id
    );

    let resolved = config.assistant.model.id.resolved().unwrap();
    assert_eq!(resolved.provider, ProviderId::Anthropic);
    assert_eq!(resolved.name.to_string(), "claude-haiku-4-5");
}

/// Auxiliary model blocks must specify a model ID when configured.
#[test]
fn title_model_without_id_is_rejected() {
    let mut partial = PartialAppConfig::new_test();
    partial
        .assign_strict(
            KvAssignment::try_from_cli(
                "conversation.title.generate.model.parameters.max_tokens",
                "10",
            )
            .unwrap(),
        )
        .unwrap();

    let error = util::build(partial).unwrap_err().to_string();

    assert_eq!(
        error,
        "conversation.title.generate.model has no model configured: set \
         `conversation.title.generate.model.id`"
    );
}

#[test]
fn build_resolves_chained_aliases() {
    use crate::{
        conversation::tool::RunMode,
        model::id::{ModelIdConfig, PartialModelIdOrAliasConfig, ProviderId},
        util::build,
    };

    let mut partial = PartialAppConfig::default();
    partial.conversation.tools.defaults.run = Some(RunMode::Ask);
    partial.providers.llm.aliases.insert(
        "opus".to_owned(),
        ModelIdConfig {
            provider: ProviderId::Anthropic,
            name: "claude-opus-4".parse().unwrap(),
        }
        .to_partial()
        .into(),
    );
    partial.providers.llm.aliases.insert(
        "coder".to_owned(),
        PartialModelIdOrAliasConfig::Alias("opus".into()),
    );
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Alias("coder".into());

    let config = build(partial).expect("valid config");

    let resolved = config.assistant.model.id.resolved().unwrap();
    assert_eq!(resolved.provider, ProviderId::Anthropic);
    assert_eq!(resolved.name.to_string(), "claude-opus-4");
}

#[test]
fn compaction_rule_unset_bounds_resolve_to_field_defaults() {
    use crate::{
        conversation::{
            compaction::{PartialCompactionRuleConfig, RuleBound, ToolCallsMode},
            tool::RunMode,
        },
        model::id::{PartialModelIdConfig, PartialModelIdOrAliasConfig, ProviderId},
        types::vec::MergeableVec,
        util::build,
    };

    let mut partial = PartialAppConfig::default();
    partial.conversation.tools.defaults.run = Some(RunMode::Ask);
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
        provider: Some(ProviderId::Anthropic),
        name: "claude-opus-4".parse().ok(),
    });

    // A rule that sets only a tool-call policy, leaving keep_first/keep_last
    // unset — exactly what `jp c compact -t sreq` produces.
    partial.conversation.compaction.rules = MergeableVec::Vec(vec![PartialCompactionRuleConfig {
        tool_calls: Some(ToolCallsMode::StripRequests.into()),
        ..Default::default()
    }]);

    let config = build(partial).expect("valid config");

    let rule = &config.conversation.compaction.rules[0];
    assert_eq!(rule.keep_first, RuleBound::Turns(1));
    assert_eq!(rule.keep_last, RuleBound::Turns(1));
}

#[test]
fn empty_config_preserves_default_compaction_rule() {
    use crate::{
        conversation::{
            compaction::{ReasoningMode, RuleBound, ToolCallsMode},
            tool::RunMode,
        },
        model::id::{PartialModelIdConfig, PartialModelIdOrAliasConfig, ProviderId},
        util::build,
    };

    // A config that sets only the required fields and leaves compaction
    // untouched must still resolve to the built-in default rule, so bare
    // `jp conversation compact` / `jp query --compact` are not no-ops.
    let mut partial = PartialAppConfig::default();
    partial.conversation.tools.defaults.run = Some(RunMode::Ask);
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
        provider: Some(ProviderId::Anthropic),
        name: "claude-opus-4".parse().ok(),
    });

    let config = build(partial).expect("valid config");

    let rules = &config.conversation.compaction.rules;
    assert_eq!(rules.len(), 1, "default rule must survive an empty config");
    assert_eq!(rules[0].reasoning, Some(ReasoningMode::Strip.into()));
    assert_eq!(rules[0].tool_calls, Some(ToolCallsMode::Strip.into()));
    assert_eq!(rules[0].keep_first, RuleBound::Turns(1));
    assert_eq!(rules[0].keep_last, RuleBound::Turns(1));
}

#[test]
fn build_rejects_alias_cycle() {
    use crate::{
        conversation::tool::RunMode,
        model::id::{PartialModelIdConfig, PartialModelIdOrAliasConfig, ProviderId},
        util::build,
    };

    let mut partial = PartialAppConfig::default();
    partial.conversation.tools.defaults.run = Some(RunMode::Ask);
    // A valid assistant model so `from_partial` succeeds; the cycle lives in
    // aliases that no field references, exercising the up-front validation.
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
        provider: Some(ProviderId::Anthropic),
        name: "claude-opus-4".parse().ok(),
    });
    partial.providers.llm.aliases.insert(
        "a".to_owned(),
        PartialModelIdOrAliasConfig::Alias("b".into()),
    );
    partial.providers.llm.aliases.insert(
        "b".to_owned(),
        PartialModelIdOrAliasConfig::Alias("a".into()),
    );

    let err = build(partial).unwrap_err();
    assert!(err.to_string().contains("cycle"), "got: {err}");
}
