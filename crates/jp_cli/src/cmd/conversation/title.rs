//! LLM-driven conversation title generation.

use clap::{Arg, ArgAction, ArgMatches, Command};
use jp_config::{AppConfig, PartialAppConfig};
use jp_conversation::ConversationStream;
use jp_llm::{
    event::NoticeSink,
    provider,
    title::{self, TitleRequest},
};
use jp_term::sanitize::strip_controls;
use jp_workspace::{ConversationHandle, Workspace};

use crate::{
    cli::{CommandArgs, required},
    cmd::{
        ConversationLoadRequest, Output,
        conversation_id::PositionalIds,
        lock::{LockOutcome, LockRequest, acquire_lock},
        query::apply_model,
    },
    ctx::{Ctx, IntoPartialAppConfig},
    error::{Error, Result},
    output::notice_sink,
};

/// How many candidates are generated when the count isn't given.
pub(super) const DEFAULT_COUNT: usize = 3;

/// Picker entry that discards the current candidates and generates new ones.
const MORE: &str = "More...";

/// Picker entry that takes a hand-written title instead of a generated one.
const MANUAL: &str = "Manually enter a title";

/// `jp conversation title`.
#[derive(Debug)]
pub(crate) struct Title {
    target: PositionalIds<true, true>,

    /// How many candidate titles to generate.
    count: usize,

    /// The model to generate the title with.
    model: Option<String>,

    /// Print the candidate titles without applying one.
    dry_run: bool,
}

impl CommandArgs for Title {
    fn augment(cmd: Command) -> Command {
        PositionalIds::<true, true>::augment(cmd)
            .arg(
                Arg::new("count")
                    .short('n')
                    .long("count")
                    .value_name("COUNT")
                    .value_parser(parse_count)
                    // clap takes the default as text; `title_tests` pins it to
                    // `DEFAULT_COUNT`.
                    .default_value("3")
                    .help("How many candidate titles to generate")
                    .long_help(
                        "How many candidate titles to generate.\n\nThe candidates are offered as \
                         a picker, which can also generate a fresh batch or take a hand-written \
                         title. Without a terminal to pick with, the first candidate is applied.",
                    ),
            )
            .arg(
                Arg::new("model")
                    .short('m')
                    .long("model")
                    .value_name("MODEL")
                    .help("The model to generate the title with")
                    .long_help(
                        "The model to generate the title with.\n\nAccepts a model alias or a full \
                         `provider/name` ID, the same values as `jp query --model`. Overrides \
                         `conversation.title.generate.model` for this invocation.",
                    ),
            )
            .arg(
                Arg::new("dry_run")
                    .long("dry-run")
                    .action(ArgAction::SetTrue)
                    .help("Print the candidate titles without applying one"),
            )
    }

    fn from_matches(matches: &ArgMatches) -> std::result::Result<Self, clap::Error> {
        Ok(Self {
            target: PositionalIds::from_matches(matches)?,
            count: required(matches, "count")?,
            model: matches.get_one("model").cloned(),
            dry_run: matches.get_flag("dry_run"),
        })
    }
}

fn parse_count(s: &str) -> std::result::Result<usize, String> {
    match s.parse::<usize>() {
        Ok(0) => Err("at least one title must be generated".to_owned()),
        Ok(count) => Ok(count),
        Err(error) => Err(error.to_string()),
    }
}

impl Title {
    pub(crate) fn conversation_load_request(&self) -> ConversationLoadRequest {
        ConversationLoadRequest::explicit_or_session(&self.target)
    }

    pub(crate) async fn run(self, ctx: &mut Ctx, handles: Vec<ConversationHandle>) -> Output {
        for handle in handles {
            self.title_one(ctx, handle).await?;
        }

        Ok(())
    }

    async fn title_one(&self, ctx: &mut Ctx, handle: ConversationHandle) -> Output {
        let lock = match acquire_lock(LockRequest::from_ctx(handle, ctx)).await? {
            LockOutcome::Acquired(lock) => lock,
            LockOutcome::NewConversation | LockOutcome::ForkConversation(_) => {
                unreachable!("title does not allow new/fork on contention")
            }
        };

        let cfg = ctx.config();
        let conv = lock.into_mut();
        let events = conv.events().clone();

        if self.dry_run {
            let notices = notice_sink(&ctx.printer);
            let candidates = generate(
                &cfg,
                &notices,
                events,
                self.count,
                self.model.is_some(),
                vec![],
            )
            .await?;
            for candidate in candidates {
                ctx.printer.println(candidate);
            }
            return Ok(());
        }

        let title = select(ctx, &cfg, events, self.count, self.model.is_some()).await?;
        ctx.printer.println(title.clone());
        conv.update_metadata(|m| m.title = Some(title));

        Ok(())
    }
}

impl IntoPartialAppConfig for Title {
    fn apply_cli_config(
        &self,
        _: Option<&Workspace>,
        mut partial: PartialAppConfig,
        merged_config: Option<&PartialAppConfig>,
    ) -> std::result::Result<PartialAppConfig, Box<dyn std::error::Error + Send + Sync>> {
        apply_model(&mut partial, self.model.as_deref(), merged_config);

        Ok(partial)
    }
}

/// Generate candidate titles and let the user pick one.
///
/// The picker offers a fresh batch (carrying the discarded candidates forward
/// so the model avoids repeating them) and a hand-written title.
/// Without a terminal there is nothing to pick with, so the first candidate is
/// returned as-is.
///
/// `override_model` reads the model from `assistant.model` instead of
/// `conversation.title.generate.model`; see [`generate`].
pub(super) async fn select(
    ctx: &Ctx,
    cfg: &AppConfig,
    events: ConversationStream,
    count: usize,
    override_model: bool,
) -> Result<String> {
    let mut rejected: Vec<String> = vec![];
    let notices = notice_sink(&ctx.printer);

    loop {
        let candidates = generate(
            cfg,
            &notices,
            events.clone(),
            count,
            override_model,
            rejected.clone(),
        )
        .await?;

        if !ctx.term.interactive {
            return Ok(candidates
                .into_iter()
                .next()
                .expect("`generate` rejects an empty batch"));
        }

        // Discarded candidates stay selectable: a user who asked for more may
        // still prefer one of the earlier suggestions.
        let mut titles = candidates.clone();
        titles.extend(rejected.iter().cloned());

        let mut writer = ctx.printer.prompt_writer();
        #[expect(
            clippy::disallowed_types,
            reason = "T-21aem2e: not yet opened through jp_inquire"
        )]
        let index = inquire::Select::new("Conversation Title", picker_rows(&titles))
            .raw_prompt_with_writer(&mut writer)?
            .index;

        // The rows are the titles in order, then the two actions, so the index
        // names the title as the model wrote it.
        match index.checked_sub(titles.len()) {
            None => return Ok(titles.swap_remove(index)),
            Some(0) => rejected.extend(candidates),
            Some(_) => {
                #[expect(
                    clippy::disallowed_types,
                    reason = "T-21aem2e: not yet opened through jp_inquire"
                )]
                let title = inquire::Text::new("Title").prompt_with_writer(&mut writer)?;
                return Ok(title.trim().to_owned());
            }
        }
    }
}

/// The title picker's rows: each title as one line of plain text, then the
/// action that generates more and the one that takes a hand-written title.
///
/// A picker row is redrawn in place as the cursor moves, so a title keeps no
/// control character there, whatever `style.sanitize` says.
fn picker_rows(titles: &[String]) -> Vec<String> {
    titles
        .iter()
        .map(|title| strip_controls(title, &[]))
        .chain([MORE.to_owned(), MANUAL.to_owned()])
        .collect()
}

/// Generate `count` candidate titles for a conversation.
///
/// The model comes from `conversation.title.generate.model`, falling back to
/// the assistant model.
/// With `override_model` it comes from `assistant.model` unconditionally, which
/// is where the config pipeline puts a `--model` flag.
///
/// `rejected` names titles the model must avoid.
///
/// # Errors
///
/// Returns [`Error::TitleGeneration`] if the model produces no titles, and the
/// underlying LLM error if the request itself fails.
async fn generate(
    cfg: &AppConfig,
    notices: &NoticeSink,
    events: ConversationStream,
    count: usize,
    override_model: bool,
    rejected: Vec<String>,
) -> Result<Vec<String>> {
    let override_id = override_model.then(|| cfg.assistant.model.id.clone());
    let model = title::resolve_model(cfg, override_id.as_ref());
    let model_id = model.id.resolved()?.clone();

    let provider = provider::get_provider(model_id.provider, &cfg.providers.llm)?;
    let details = provider.model_details(&model_id.name).await?;

    let titles = title::generate(provider.as_ref(), &details, TitleRequest {
        events,
        model,
        count,
        rejected,
        max_response_bytes: cfg.assistant.request.max_response_bytes.bytes(),
        notices: notices.clone(),
    })
    .await?;

    if titles.is_empty() {
        return Err(Error::TitleGeneration {
            model: model_id.to_string(),
            reason: "the model returned no titles".to_owned(),
        });
    }

    Ok(titles)
}

#[cfg(test)]
#[path = "title_tests.rs"]
mod tests;
