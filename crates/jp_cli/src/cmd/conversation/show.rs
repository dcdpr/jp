use clap::{ArgMatches, Command};
use jp_conversation::{ConversationId, Error as ConversationError};
use jp_storage::backend::StoragePresence;
use jp_workspace::ConversationHandle;

use crate::{
    cli::CommandArgs,
    cmd::{
        ConversationLoadRequest, Error, Output, attachment::attachment_url,
        conversation_id::PositionalIds,
    },
    ctx::Ctx,
    format::{
        attachment_detail_item, compaction_detail_item, conversation::DetailsFmt,
        label_detail_items,
    },
    output::{print_details, print_json},
};

/// `jp conversation show`.
#[derive(Debug)]
pub(crate) struct Show {
    target: PositionalIds<true, true>,
}

impl CommandArgs for Show {
    fn augment(cmd: Command) -> Command {
        PositionalIds::<true, true>::augment(cmd)
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        Ok(Self {
            target: PositionalIds::from_matches(matches)?,
        })
    }
}

impl Show {
    #[expect(clippy::unused_self)]
    pub(crate) fn run(self, ctx: &mut Ctx, handles: Vec<ConversationHandle>) -> Output {
        let active_id = ctx
            .session
            .as_ref()
            .and_then(|s| ctx.workspace.session_active_conversation(s));

        for handle in handles {
            let details = details(ctx, &handle, active_id)?;

            // The two views carry different things: the payload is a stable
            // snake_case contract, the rows are Title Case prose.
            if ctx.printer.format().is_json() {
                print_json(&ctx.printer, &details.json());
            } else {
                print_details(&ctx.printer, details.heading(), details.rows());
            }
        }
        Ok(())
    }

    pub(crate) fn conversation_load_request(&self) -> ConversationLoadRequest {
        ConversationLoadRequest::explicit_or_session(&self.target)
    }
}

/// Collect the details of the conversation behind `handle`.
///
/// Model, attachments, and tools come from the conversation's stored config.
/// `active_id` is the session's active conversation, if any.
fn details(
    ctx: &Ctx,
    handle: &ConversationHandle,
    active_id: Option<ConversationId>,
) -> Result<DetailsFmt, Error> {
    let id = handle.id();
    let local = ctx.workspace.conversation_presence(&id) == Some(StoragePresence::UserLocalOnly);
    let conversation = ctx.workspace.metadata(handle)?;
    let events = ctx.workspace.events(handle)?;

    let config = events.config().map_err(ConversationError::from)?;

    let mut attachments = vec![];
    for attachment in &config.conversation.attachments {
        attachments.push(attachment_detail_item(&attachment_url(attachment)?));
    }

    let labels = label_detail_items(&conversation.labels);

    let mut tools: Vec<String> = config
        .conversation
        .tools
        .iter()
        .filter(|(_, tool)| tool.is_enabled())
        .map(|(name, _)| name.to_owned())
        .collect();
    tools.sort();

    let compactions = events.compactions().map(compaction_detail_item).collect();

    Ok(DetailsFmt::new(id)
        .with_last_message_at(events.last_turn_event().map(|event| event.timestamp))
        .with_event_count(events.len())
        .with_turn_count(events.turn_count())
        .with_title(conversation.title.as_ref())
        .with_model(
            config
                .assistant
                .model
                .id
                .resolved()
                .ok()
                .map(ToString::to_string),
        )
        .with_last_activated_at(Some(conversation.last_activated_at))
        .with_pinned_flag(conversation.is_pinned())
        .with_local_flag(local)
        .with_active_conversation(active_id)
        .with_expires_at(conversation.expires_at)
        .with_labels(labels)
        .with_attachments(attachments)
        .with_tools(tools)
        .with_compactions(compactions)
        .with_locations(ctx.workspace.conversation_locations(handle))
        .with_pretty_printing(ctx.printer.pretty_printing_enabled()))
}

#[cfg(test)]
#[path = "show_tests.rs"]
mod tests;
