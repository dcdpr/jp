//! Record a turn's attached resources on its [`ChatRequest`].
//!
//! [`attach_declared`] is the entry point.
//! It resolves entries in `conversation.attachments` that are not yet recorded
//! in the conversation (plus any attached explicitly in this invocation) and
//! records every resolved [`Resource`] on the turn's opening request.
//! Already-recorded entries keep their existing resources.

use std::collections::HashSet;

use camino::Utf8Path;
use futures::future::try_join_all;
use jp_attachment::Resource;
use jp_config::AppConfig;
use jp_conversation::{ConversationEvent, ConversationStream, event::ChatRequest};
use tracing::{debug, warn};
use url::Url;

use super::Query;
use crate::{
    cmd::attachment::{attachment_identity, attachment_url, register_narrowed_attachment},
    ctx::Ctx,
    error::{Error, Result},
};

impl Query {
    /// Attachment URLs passed to this invocation via `--attach`.
    ///
    /// A file path resolves against `root` as it does when `--attach` adds it
    /// to `conversation.attachments`, so each URL equals its entry there.
    ///
    /// # Errors
    ///
    /// Returns an error if a file path cannot be made relative to `root`.
    pub(super) fn attached_urls(&self, root: &Utf8Path) -> Result<Vec<Url>> {
        self.attachments
            .iter()
            .map(|attachment| attachment.parse_unchecked(Some(root)))
            .collect()
    }
}

/// An entry of `conversation.attachments` to resolve for a turn.
struct Declaration {
    /// Canonical URL ([`attachment_identity`]), recorded in each resolved
    /// resource's metadata.
    identity: Url,

    /// Original declared URL passed to the attachment handler.
    url: Url,
}

/// Resolve the declared attachments of a turn and record their resources on
/// `request`, the request that starts the turn.
///
/// `config.conversation.attachments` holds the declarations.
/// A declaration is resolved when no resource recorded in `stream` lists it, or
/// when it appears in `attached` (the URLs passed explicitly to this
/// invocation).
/// Declarations are compared by [`attachment_identity`].
/// A declaration that is not resolved is not read at all: the conversation
/// keeps the resources recorded for it.
///
/// `stream` must be the uncompacted conversation stream so resources in
/// summarized turns still count as recorded.
///
/// A request sent again (`--replay`, or `--no-edit` re-sending the trailing
/// request) arrives carrying the resources of the request it replaces.
/// Their declarations are re-resolved as if attached explicitly, and the
/// previous resources are replaced.
///
/// A `file` declaration with an `exclude` parameter adds no resource of its
/// own: it is applied to every other `file` declaration this function resolves,
/// so a pattern declared beside it leaves the excluded files out.
///
/// A `jp://` declaration whose conversation was archived or removed logs a
/// warning and resolves to an empty list.
///
/// # Errors
///
/// Returns an error if a declaration is not a valid attachment URL, or if
/// resolving one fails.
/// `request` is unchanged in both cases.
pub(crate) async fn attach_declared(
    ctx: &Ctx,
    config: &AppConfig,
    stream: &ConversationStream,
    attached: &[Url],
    request: &mut ChatRequest,
) -> Result<()> {
    let declared = config
        .conversation
        .attachments
        .iter()
        .map(attachment_url)
        .collect::<Result<Vec<_>>>()?;

    let recorded: HashSet<&str> = stream
        .iter()
        .filter_map(ConversationEvent::as_chat_request)
        .flat_map(ChatRequest::attached_declarations)
        .collect();

    let attached: HashSet<String> = attached
        .iter()
        .map(|url| attachment_identity(url).into())
        .chain(request.attached_declarations().map(str::to_owned))
        .collect();

    let excludes = file_excludes(&declared);
    let unresolved = select_unresolved(declared, &recorded, &attached);

    debug!(
        declarations = unresolved.len(),
        recorded = recorded.len(),
        "Resolving attachments."
    );

    // Each future handles its own skipped declaration, so `try_join_all` still
    // fails fast on a real error instead of waiting for slow HTTP or GitHub
    // handlers to finish.
    let resolved = try_join_all(
        unresolved
            .into_iter()
            .map(|declaration| resolve(ctx, declaration, &excludes)),
    )
    .await?;

    request.resources.clear();
    for (declaration, resources) in resolved {
        for resource in resources {
            request.attach(declaration.as_str(), resource);
        }
    }

    Ok(())
}

/// Select the declarations to resolve from `declared`, in declaration order.
///
/// Selects each declaration whose [`attachment_identity`] is either absent from
/// `recorded` or present in `attached`.
/// A declaration repeated in `declared`, under the same or an equivalent
/// spelling, is selected once, at its first position.
fn select_unresolved(
    declared: Vec<Url>,
    recorded: &HashSet<&str>,
    attached: &HashSet<String>,
) -> Vec<Declaration> {
    let mut seen = HashSet::new();

    declared
        .into_iter()
        .filter_map(|url| {
            let identity = attachment_identity(&url);
            if !seen.insert(identity.clone()) {
                debug!(uri = %url, "Skipping attachment: URL is attached more than once.");
                return None;
            }

            let resolves =
                attached.contains(identity.as_str()) || !recorded.contains(identity.as_str());
            resolves.then_some(Declaration { identity, url })
        })
        .collect()
}

/// The `file` declarations among `declared` that exclude files rather than add
/// them.
///
/// The file handler applies an exclude only to the patterns added to the same
/// handler, and each declaration is resolved with a handler of its own, so the
/// excludes are collected here and passed to each `file` declaration.
fn file_excludes(declared: &[Url]) -> Vec<Url> {
    declared
        .iter()
        .filter(|url| is_file_exclude(url))
        .cloned()
        .collect()
}

/// Whether `url` is a `file` declaration with an `exclude` parameter.
fn is_file_exclude(url: &Url) -> bool {
    url.scheme() == "file" && url.query_pairs().any(|(key, _)| key == "exclude")
}

/// Resolve `declaration` into its resources, returned with its identity.
///
/// A `file` declaration that is not itself an exclude is resolved with
/// `excludes` applied.
/// A `jp://` declaration whose conversation is missing from the workspace logs
/// a warning and resolves to an empty list.
/// All other errors are propagated.
async fn resolve(
    ctx: &Ctx,
    declaration: Declaration,
    excludes: &[Url],
) -> Result<(Url, Vec<Resource>)> {
    let Declaration { identity, url } = declaration;

    let narrowing = if url.scheme() == "file" && !is_file_exclude(&url) {
        excludes
    } else {
        &[]
    };

    match register_narrowed_attachment(ctx, url, narrowing).await {
        Ok(resources) => Ok((identity, resources)),
        Err(Error::AttachmentConversationMissing { id, uri }) => {
            warn!(
                %id,
                %uri,
                "Skipping attachment: referenced conversation is unavailable."
            );
            Ok((identity, vec![]))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
