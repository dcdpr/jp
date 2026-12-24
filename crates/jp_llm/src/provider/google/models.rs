//! The Gemini model catalog.
//!
//! [`map_model`] builds [`ModelDetails`] from an API model entry, and
//! [`table_details`] builds [`ModelDetails`] for a model ID not returned by the
//! API.
//! Both merge static metadata from [`MODEL_OVERRIDES`] for fields the API
//! omits.

use std::sync::LazyLock;

use chrono::NaiveDate;
use gemini_client_rs::types;
use jp_config::model::id::ModelIdConfig;
use tracing::trace;

use super::PROVIDER;
use crate::model::{
    ModelDeprecation, ModelDetails, ReasoningDetails,
    catalog::{Catalog, Entry},
};

/// Map a Gemini model to a `ModelDetails`.
///
/// Limits and the display name come from the API.
/// The rest comes from [`MODEL_OVERRIDES`] when the model is listed there, and
/// is unknown otherwise.
pub(super) fn map_model(model: types::Model) -> ModelDetails {
    let name = model.base_model_id.as_str();
    let Ok(id) = ModelIdConfig::try_from((PROVIDER, name)) else {
        return ModelDetails::empty((PROVIDER, "unknown").try_into().unwrap());
    };

    let mut details = model_overrides(name).cloned().unwrap_or_else(|| {
        trace!(
            name,
            display_name = model.display_name,
            "Missing model details. Falling back to generic model details."
        );

        ModelDetails::empty(id.clone())
    });

    // Use the model ID returned by the API, which may be an alias.
    details.id = id;
    details.display_name = Some(model.display_name);
    details.context_window = Some(model.input_token_limit);
    details.max_output_tokens = Some(model.output_token_limit);

    // The API reports whether the model can think at all, but not its effort
    // levels, so any ladder still comes from the catalog.
    details.reasoning = apply_thinking_support(details.reasoning, model.thinking);

    details
}

/// Build [`ModelDetails`] for `id` from [`MODEL_OVERRIDES`] alone.
///
/// Returns [`ModelDetails::empty`] if `id` is not in the table.
pub(super) fn table_details(id: ModelIdConfig) -> ModelDetails {
    let mut details = model_overrides(&id.name)
        .cloned()
        .unwrap_or_else(|| ModelDetails::empty(id.clone()));

    // Preserve the requested ID when `id.name` matched an alias entry in
    // `MODEL_OVERRIDES`.
    details.id = id;
    details
}

/// Look up model details by canonical ID or alias.
///
/// Returns `None` if `id` is absent from [`MODEL_OVERRIDES`].
fn model_overrides(id: &str) -> Option<&'static ModelDetails> {
    MODEL_OVERRIDES.get(id)
}

/// The Gemini facts the API does not report: the reasoning ladder, knowledge
/// cutoff, deprecation, and structured output support.
///
/// Display names and token limits are left unset here; `map_model` takes them
/// from the API.
///
/// Note that `/v1beta/models` lists models that `generateContent` no longer
/// serves, so being listed is not evidence a model is callable.
/// A documented shutdown date is the *earliest* a model might be retired rather
/// than the date it was, so a date in the past does not mean the id is gone.
/// Ids confirmed to return 404 are removed; the rest keep their documented
/// date.
///
/// References:
///
/// - <https://ai.google.dev/gemini-api/docs/models>
/// - <https://ai.google.dev/gemini-api/docs/deprecations>
/// - <https://ai.google.dev/gemini-api/docs/thinking#levels-budgets>
pub(super) static MODEL_OVERRIDES: LazyLock<Catalog<ModelDetails>> = LazyLock::new(|| {
    let date = |year, month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap();
    let id = |name: &str| ModelIdConfig::try_from((PROVIDER, name)).unwrap();

    Catalog::new(vec![
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-4-carbon"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-4-argon"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-4-hydrogen"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, true, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-4-neon"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, true, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-helium"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(true, true, true, true, true, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[
                "gemini-3.1-pro-preview",
                "gemini-3.1-pro-preview-customtools",
            ],
            value: ModelDetails {
                id: id("gemini-pro-latest"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &["gemini-3-flash-preview"],
            value: ModelDetails {
                id: id("gemini-flash-latest"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(true, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-3.8-flash"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        // Closed to new users rather than retired: `generateContent` answers 404
        // "no longer available to new users" for a key that never had access,
        // while existing users are served until the announced shutdown. Note that
        // a bare 404 cannot distinguish this from a retired model; only the error
        // body can.
        //
        // The entry earns its place because this is a budget-era model. Without
        // it the catch-all infers a thinking *level*, which this generation does
        // not accept.
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-2.5-flash"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(ReasoningDetails::budgetted(0, Some(24576))),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::deprecated(
                    &"recommended replacement: gemini-3.6-flash",
                    Some(date(2026, 10, 16)),
                )),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &["gemini-2.5-flash-lite"],
            value: ModelDetails {
                id: id("gemini-flash-lite-latest"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(ReasoningDetails::budgetted(512, Some(24576))),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::deprecated(
                    &"recommended replacement: gemini-3.1-flash-lite",
                    Some(date(2026, 10, 16)),
                )),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-2.5-pro"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(ReasoningDetails::budgetted(512, Some(24576))),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::deprecated(
                    &"recommended replacement: gemini-3.1-pro-preview",
                    Some(date(2026, 10, 16)),
                )),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
    ])
});

/// Reconcile the catalog reasoning entry with the API's `thinking` flag.
///
/// When `thinks` is `false`, returns [`ReasoningDetails::unsupported`] so
/// requests do not send a thinking configuration to a non-thinking model.
/// When `thinks` is `true`, preserves `reasoning` as-is (including `None` when
/// the model is absent from the catalog, since the API does not report effort
/// levels).
pub(super) fn apply_thinking_support(
    reasoning: Option<ReasoningDetails>,
    thinks: bool,
) -> Option<ReasoningDetails> {
    if thinks {
        reasoning
    } else {
        Some(ReasoningDetails::unsupported())
    }
}
