//! Mapping OpenRouter's model catalog onto [`ModelDetails`].

use chrono::NaiveDate;
use jp_openrouter::types::response;
use tracing::{debug, warn};

use super::PROVIDER;
use crate::{
    error::Result,
    model::{ModelDetails, ReasoningDetails},
};

/// Map catalog entries to [`ModelDetails`], skipping entries that cannot be
/// parsed.
///
/// The catalog only enriches an already-validated model id with details, and
/// `model_details` tolerates a model missing from the catalog entirely.
/// An unparseable *unrelated* entry (e.g. Openrouter's `~`-prefixed rerouted
/// listings, which violate the model id character set) must therefore not fail
/// the whole fetch.
pub(super) fn map_models(models: Vec<response::Model>) -> Vec<ModelDetails> {
    models
        .into_iter()
        .filter_map(|model| {
            let id = model.id.clone();
            map_model(model)
                .inspect_err(
                    |error| warn!(id, %error, "Skipping invalid model in Openrouter catalog."),
                )
                .ok()
        })
        .collect()
}

// TODO: Manually add a bunch of often-used models.
pub(super) fn map_model(model: response::Model) -> Result<ModelDetails> {
    // An empty parameter list means the catalog reported nothing, which is not
    // the same as the model supporting nothing.
    let structured_output = (!model.supported_parameters.is_empty()).then(|| {
        model
            .supported_parameters
            .iter()
            .any(|p| p == "structured_outputs")
    });
    let reasoning = derive_reasoning(&model);

    Ok(ModelDetails {
        id: (PROVIDER, model.id).try_into()?,
        display_name: Some(model.name),
        // The serving provider's window, which may be smaller than the model's
        // own, is what a request actually gets.
        context_window: model
            .top_provider
            .context_length
            .or(Some(model.context_length)),
        max_output_tokens: model.top_provider.max_completion_tokens,
        reasoning,
        // Not `created`, which is when the model was listed on OpenRouter rather
        // than a training cutoff.
        knowledge_cutoff: model
            .knowledge_cutoff
            .as_deref()
            .and_then(parse_knowledge_cutoff),
        deprecated: None,
        structured_output,
        prefill: None,
        subscription: None,
        features: vec![],
    })
}

/// Parse a catalog knowledge cutoff, reported as `YYYY-MM-DD`.
///
/// An unparseable value is treated as absent rather than failing the listing:
/// the catalog is shared across many upstream providers and one malformed date
/// must not drop the whole model.
fn parse_knowledge_cutoff(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .inspect_err(|error| debug!(%raw, %error, "Ignoring unparseable knowledge cutoff."))
        .ok()
}

/// Derive reasoning support from a model's advertised capabilities.
///
/// Returns `None` when the model claims a reasoning parameter without
/// describing it, leaving support unknown rather than guessing a ladder.
fn derive_reasoning(model: &response::Model) -> Option<ReasoningDetails> {
    let Some(reasoning) = &model.reasoning else {
        // An empty parameter list means the catalog reported nothing, so support
        // stays unknown. Without this guard `all` holds vacuously and an
        // unreported model reads as "known: does not reason".
        if model.supported_parameters.is_empty() {
            return None;
        }

        // No reasoning block. A model that also advertises no reasoning
        // parameter does not reason; anything else is unknown.
        return model
            .supported_parameters
            .iter()
            .all(|p| p != "reasoning" && p != "reasoning_effort")
            .then(ReasoningDetails::unsupported);
    };

    // A reasoning block naming no efforts describes nothing, so support stays
    // unknown rather than becoming a known ladder with no rungs. Building one
    // would let `custom_reasoning_config` fall through to `xlow` and send a
    // `minimal` effort the catalog never announced.
    if reasoning.supported_efforts.is_empty() {
        return None;
    }

    let supports = |effort: &str| reasoning.supported_efforts.iter().any(|e| e == effort);

    let details = ReasoningDetails::leveled(
        supports("minimal") || supports("xlow"),
        supports("low"),
        supports("medium"),
        supports("high"),
        supports("xhigh"),
        supports("max"),
    );

    // `mandatory` is the one capability field any provider reports that maps
    // directly onto reasoning being impossible to turn off.
    Some(if reasoning.mandatory {
        details.always_on()
    } else {
        details
    })
}
