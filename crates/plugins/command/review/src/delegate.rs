//! `jp review delegate`, `endorse`, `refer`, and `dismiss`: run a delegated
//! review, whose model proposes comments, and answer what it proposed.
//!
//! A delegated review holds the review's `.pass` lock ([`Store::lock_pass`])
//! from before it is recorded until its outcome is, as a pass does:
//!
//! 1. Record the working tree as a new version when it changed, then the
//!    delegated review against the latest version.
//! 2. Send a `query` to the host with its message ([`crate::prompt`]), in its
//!    profile's conversation, or a new one for the profile's first run.
//! 3. Print each proposal as the delegate's `review_propose` calls store it.
//! 4. Record the outcome.
//!    The delegate edits no files, so nothing is recorded of the working tree
//!    after the turn.
//!
//! [`Store::lock_pass`]: crate::store::Store::lock_pass

use std::io::{BufRead, Write};

use chrono::{DateTime, Utc};
use doc::author;
use jp_plugin::message::QueryRequest;
use serde::Serialize;

use crate::{
    Output,
    automation::RoundRef,
    cmd::{Context, json, load},
    delegation::{Answer, Delegation, NewDelegation},
    id::{CommentRef, ReviewId},
    model::{Failure, Refusal, Reply, Review, Role},
    options::Profile,
    pass::Ended,
    prompt::{self, DelegationPrompt},
    render,
    store::{Actor, now},
    submit::{self, Ending, Out, Run, Turn},
};

/// The correlation id a delegated review's `query` goes out with.
pub(crate) const QUERY_ID: &str = "delegation";

/// What starting a delegated review asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Request {
    /// The profile to run under; the default one when `None`.
    pub profile: Option<String>,

    /// A message to the delegate; a message holding only whitespace is none.
    pub message: Option<String>,

    /// Automated review round that started this delegated review, or `None`
    /// when started by the reviewer.
    pub round: Option<RoundRef>,
}

impl Request {
    pub(crate) fn new(profile: Option<String>, message: Option<String>) -> Self {
        Self {
            profile,
            message: message
                .map(|message| message.trim().to_owned())
                .filter(|message| !message.is_empty()),
            round: None,
        }
    }

    /// Build a delegated review request for an automated review round.
    pub(crate) fn in_round(profile: String, message: Option<String>, round: RoundRef) -> Self {
        Self {
            round: Some(round),
            ..Self::new(Some(profile), message)
        }
    }
}

/// Run a delegated review of the review `id`, printing its proposals as they
/// are stored, and say how it went.
///
/// The host's messages arrive on `stdin`, and this plugin's go out on `stdout`.
pub(crate) fn delegate(
    ctx: &Context<'_>,
    id: ReviewId,
    request: &Request,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<Output, String> {
    let (name, profile) = ctx.options.profile(request.profile.as_deref())?;
    let _pass = ctx.store.lock_pass(id)?.ok_or_else(|| submit::held(id))?;
    let (number, review) = start(ctx, id, &name, request.message.clone(), request.round)?;

    let out = Out::new(stdout);
    let ending = match turn(ctx, id, &review, number, profile) {
        Ok((turn, query)) => turn.converse(&query, stdin, &out),
        Err(error) => Ending::failed(error),
    };
    let review = finish(ctx, id, number, ending)?;

    report(ctx, id, &review, number)
}

/// Build the [`Turn`] and [`QueryRequest`] for delegated review `number`.
///
/// # Errors
///
/// Returns an error if the delegated review prompt cannot be built.
pub(crate) fn turn<'a>(
    ctx: &'a Context<'_>,
    id: ReviewId,
    review: &Review,
    number: u32,
    profile: &Profile,
) -> Result<(Turn<'a>, QueryRequest), String> {
    let content = message(ctx, id, review, number)?;
    let query = query(
        ctx,
        id,
        review,
        number,
        profile,
        QUERY_ID.to_owned(),
        content,
    );

    Ok((
        Turn::announced(ctx, id, Run::Delegation(number), &query),
        query,
    ))
}

/// Record the working tree as a new version when it changed since the latest
/// one, then record a delegated review under the profile `name`, returning its
/// number and the review.
///
/// The caller holds the review's `.pass` lock, so a pass or delegated review an
/// earlier process left without an outcome is recorded as interrupted first.
/// `round` identifies the automated review round that started this run, if any.
pub(crate) fn start(
    ctx: &Context<'_>,
    id: ReviewId,
    name: &str,
    message: Option<String>,
    round: Option<RoundRef>,
) -> Result<(u32, Review), Failure> {
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    ctx.store
        .update(id, submit::started_by(round), |review, blobs| {
            review
                .writable()
                .map_err(|refusal| Failure::Refused(id, refusal))?;
            review.passes.interrupt(at);
            review.delegations.interrupt(at);
            let version = ctx.tree().record(review, blobs, at)?;
            let number = review
                .delegate(NewDelegation {
                    profile: name.to_owned(),
                    author,
                    created_at: at,
                    version,
                    message,
                    round,
                })
                .map_err(|refusal| Failure::Refused(id, refusal))?;

            Ok((number, review.clone()))
        })
}

/// The message of delegated review `number` of `review`.
pub(crate) fn message(
    ctx: &Context<'_>,
    id: ReviewId,
    review: &Review,
    number: u32,
) -> Result<String, String> {
    let delegation = review
        .delegations
        .get(number)
        .ok_or_else(|| format!("{id} has no delegated review {number}."))?;
    let previous = review.delegations.previous(number);
    let texts = load(
        &ctx.store.blobs(id),
        prompt::delegation_blobs(review, delegation, previous),
    )?;

    Ok(prompt::delegation_message(&DelegationPrompt {
        id,
        review,
        delegation,
        previous,
        texts: &texts,
    }))
}

/// The request, carrying the correlation id `query`, that runs delegated review
/// `number`'s turn on `content` under `profile`: in its profile's conversation,
/// or a new one named after the review and the profile.
pub(crate) fn query(
    ctx: &Context<'_>,
    id: ReviewId,
    review: &Review,
    number: u32,
    profile: &Profile,
    query: String,
    content: String,
) -> QueryRequest {
    let delegation = review.delegations.get(number);
    let conversation = delegation.and_then(|found| found.conversation.clone());
    let name = delegation.map_or_default(|found| found.profile.as_str());

    QueryRequest {
        id: Some(query),
        root_key: ctx.root_key.clone(),
        new: conversation.is_none(),
        title: conversation
            .is_none()
            .then(|| format!("Review {id}: {} ({name})", review.title)),
        conversation: conversation.unwrap_or_default(),
        content,
        cfg: ctx.options.delegate_cfg(profile),
        schema: None,
        expires_in: None,
    }
}

/// Record how delegated review `number` ended, returning the updated review.
///
/// The delegate edits no files, so the version it ended with is the latest.
pub(crate) fn finish(
    ctx: &Context<'_>,
    id: ReviewId,
    number: u32,
    ending: Ending,
) -> Result<Review, String> {
    let at = now();

    ctx.store.update(id, Actor::Run, |review, _| {
        let version = review.latest().map(|latest| latest.number);
        review.delegations.end(number, Ended {
            outcome: ending.outcome,
            at,
            version,
            error: ending.error,
            answer: ending.answer,
        });

        Ok::<_, String>(review.clone())
    })
}

/// How a delegated review went, as `jp -F json review delegate` prints it.
#[derive(Debug, Serialize)]
struct Report<'a> {
    review: ReviewId,

    #[serde(flatten)]
    delegation: &'a Delegation,

    /// The comments it proposed.
    proposals: Vec<CommentRef>,
}

/// What the command prints once the delegated review has ended, and an error
/// when its turn didn't run.
fn report(ctx: &Context<'_>, id: ReviewId, review: &Review, number: u32) -> Result<Output, String> {
    let delegation = review
        .delegations
        .get(number)
        .ok_or_else(|| format!("{id} has no delegated review {number}."))?;
    let proposals: Vec<CommentRef> = review
        .comments
        .iter()
        .filter(|comment| {
            comment
                .proposal
                .as_ref()
                .is_some_and(|proposal| proposal.delegation == number)
        })
        .map(|comment| CommentRef {
            review: id,
            number: comment.number,
        })
        .collect();
    let ended = delegation.ended.as_ref();

    let mut output = if ctx.format.is_json() {
        json(&Report {
            review: id,
            delegation,
            proposals: proposals.clone(),
        })?
    } else {
        let outcome = ended.map_or_else(|| "ended".to_owned(), |ended| ended.outcome.to_string());
        let mut text = format!(
            "Delegated review {number} {outcome}: {}.\n",
            render::counted(proposals.len(), "proposal", "proposals")
        );
        if !proposals.is_empty() {
            text.push_str(&format!(
                "Endorse, refer, or dismiss them before the next pass: `jp review endorse --all \
                 {id}`, `jp review refer --all {id}`, or `jp review dismiss --all {id}`.\n"
            ));
        }
        Output::from(text)
    };
    if let Some(ended) = ended
        && !ended.ran()
    {
        let error = ended.error.as_deref().unwrap_or("no reason was given");
        output.failure = Some(format!(
            "Delegated review {number} {}: {error}",
            ended.outcome
        ));
    }

    Ok(output)
}

/// Answer the `named` proposals, or, with `all`, every proposal waiting in that
/// review, as `answer` says, with `note` as the reviewer's reply on each; each
/// review's are all answered, or none of them are.
pub(crate) fn answer(
    ctx: &Context<'_>,
    named: &[CommentRef],
    all: Option<ReviewId>,
    answer: Answer,
    note: Option<&str>,
) -> Result<Output, String> {
    let at = now();
    let note = match note.map(str::trim).filter(|note| !note.is_empty()) {
        Some(body) => Some(note_of(author::resolve(&ctx.root, ctx.config)?, at, body)),
        None => None,
    };
    let mut groups: Vec<(ReviewId, Option<Vec<u32>>)> = vec![];
    if let Some(id) = all {
        groups.push((id, None));
    }
    for comment in named {
        match groups.iter_mut().find(|(id, _)| *id == comment.review) {
            Some((_, Some(numbers))) => numbers.push(comment.number),
            Some((_, None)) => {}
            None => groups.push((comment.review, Some(vec![comment.number]))),
        }
    }

    let mut settled = vec![];
    for (id, numbers) in groups {
        let done = ctx.store.update(id, Actor::Reviewer, |review, _| {
            answer_all(review, numbers.as_deref(), answer, at, note.as_ref())
                .map_err(|refusal| refusal.message(id))
        })?;
        settled.extend(
            done.into_iter()
                .map(|number| CommentRef { review: id, number }),
        );
    }

    if ctx.format.is_json() {
        return json(&settled);
    }

    let done = match answer {
        Answer::Endorse => "Endorsed",
        Answer::Refer { edit: false } => "Referred",
        Answer::Refer { edit: true } => "Referred, with edits allowed,",
        Answer::Dismiss { share: false } => "Dismissed",
        Answer::Dismiss { share: true } => "Dismissed, and shared with the assistant,",
    };
    let mut text = String::new();
    for comment in &settled {
        text.push_str(&format!("{done} {comment}.\n"));
    }
    let mut output = Output::from(text);
    if settled.is_empty() {
        output.notes.push("No pending proposals.".to_owned());
    }

    Ok(output)
}

/// Answer the proposals of `review` that `numbers` names, or every one waiting
/// when `None`, at `at`, with `note` on each, returning their numbers; none of
/// them when one can't be.
pub(crate) fn answer_all(
    review: &mut Review,
    numbers: Option<&[u32]>,
    answer: Answer,
    at: DateTime<Utc>,
    note: Option<&Reply>,
) -> Result<Vec<u32>, Refusal> {
    let numbers = numbers.map_or_else(|| review.proposals(), <[u32]>::to_vec);
    let mut trial = review.clone();
    for number in &numbers {
        trial.answer_proposal(*number, answer, at, note.cloned())?;
    }
    *review = trial;

    Ok(numbers)
}

/// The reviewer's note on a proposal they answer: their reply in its thread,
/// sent with it when a pass sends it.
pub(crate) fn note_of(author: String, at: DateTime<Utc>, body: &str) -> Reply {
    Reply {
        role: Role::Reviewer,
        author,
        created_at: at,
        body: body.trim().to_owned(),
        verdict: None,
        pass: None,
        change: None,
        reference: None,
        proposed: None,
        suggestion: None,
    }
}

#[cfg(test)]
#[path = "delegate_tests.rs"]
mod tests;
