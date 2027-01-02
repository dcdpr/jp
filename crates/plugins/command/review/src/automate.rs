//! `jp review automate`: CLI driver for automated reviews.
//!
//! Uses [`automation::step`] to determine each next action:
//!
//! 1. Acquire the review `.automation` lock ([`Store::lock_automation`]) for
//!    the lifetime of the automated review and record its start ([`begin`]).
//! 2. Run each round's delegated review (`jp review delegate`) and pass (`jp
//!    review submit`), each under the review `.pass` lock.
//! 3. Refer pending proposals unread with edits allowed ([`refer`]).
//! 4. Before each run after the first, record the scheduled run ([`schedule`])
//!    and wait until it is due.
//! 5. Record the end reason ([`end`]).
//!
//! Ctrl-C arrives as a host `shutdown` message: during a wait it ends the
//! automated review immediately; during a run it interrupts the active turn
//! first.
//! In both cases the automated review ends as `cancelled`.
//!
//! [`begin`], [`refer`], [`schedule`], and [`end`] are shared with `jp review
//! serve` ([`crate::running`]), which runs the same loop in a background task.
//!
//! [`Store::lock_automation`]: crate::store::Store::lock_automation

use std::{
    io::{BufRead, Write},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration as Timeout,
};

use chrono::{DateTime, Duration, Utc};
use doc::author;
use jp_plugin::{message::HostToPlugin, stdio};
use jp_review_api::{AutomationReply, RunKind, run_name};

use crate::{
    BINARY, Output,
    automation::{self, AutomationRefusal, NewAutomation, NextRun, Reason, RoundRef, Step},
    cmd::{Context, json},
    delegate,
    id::ReviewId,
    model::{Failure, Refusal, Review},
    options, render,
    store::{Actor, now},
    submit::{self, Ending, Incoming, Out},
};

/// Parameters for starting an automated review.
///
/// Specifies settings rather than raw config overlays.
/// Omitted fields default to `plugins.command.review.options.automate`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Request {
    /// Delegated review profile name; uses the default profile when `None`.
    pub profile: Option<String>,

    /// Maximum number of rounds.
    pub max_rounds: Option<u32>,

    /// Whether the assistant may reply `escalate`.
    pub escalate: Option<bool>,

    /// Optional instructions for the delegate, sent with round 1.
    /// Whitespace-only strings are normalized to `None`.
    pub message: Option<String>,
}

impl Request {
    pub(crate) fn new(
        profile: Option<String>,
        max_rounds: Option<u32>,
        escalate: Option<bool>,
        message: Option<String>,
    ) -> Self {
        Self {
            profile,
            max_rounds,
            escalate,
            message: message
                .map(|message| message.trim().to_owned())
                .filter(|message| !message.is_empty()),
        }
    }
}

/// Conflict message returned when another process holds the review
/// `.automation` lock.
pub(crate) fn held(id: ReviewId) -> String {
    format!("An automated review of {id} is running; stop it where it runs.")
}

/// Maximum time a driver sleeps during a countdown before re-reading the
/// review.
///
/// Another process may end the automated review in the store without being able
/// to wake the driver directly.
pub(crate) const RECHECK_INTERVAL: Timeout = Timeout::from_secs(1);

/// Configured delay before each run after the first.
pub(crate) fn delay(ctx: &Context<'_>) -> Duration {
    Duration::seconds(i64::from(ctx.options.automate.delay_secs))
}

/// Snapshot any working-tree changes as a new version and record a new
/// automated review, returning its number and updated review state.
///
/// The caller must hold the review `.automation` lock; any unfinished automated
/// review left by an exited process is marked `interrupted` first.
pub(crate) fn begin(
    ctx: &Context<'_>,
    id: ReviewId,
    request: &Request,
) -> Result<(u32, Review), Failure> {
    let (profile, _) = ctx
        .options
        .profile(request.profile.as_deref())
        .map_err(Failure::Invalid)?;
    let defaults = ctx.options.automate;
    let max_rounds =
        options::validate_max_rounds(request.max_rounds.unwrap_or(defaults.max_rounds))
            .map_err(|problem| Failure::Invalid(format!("Maximum rounds {problem}.")))?;
    let escalate = request.escalate.unwrap_or(defaults.escalate);
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    ctx.store.update(id, Actor::Run, |review, blobs| {
        let refused = |refusal| Failure::Refused(id, refusal);
        review.writable().map_err(refused)?;
        review.interrupt_automations(at);
        review.idle().map_err(refused)?;
        let version = ctx.tree().record(review, blobs, at)?;
        let number = review
            .automate(NewAutomation {
                author,
                created_at: at,
                profile,
                max_rounds,
                escalate,
                version,
            })
            .map_err(refused)?;

        Ok((number, review.clone()))
    })
}

/// Refer all pending proposals unread with edits allowed on behalf of automated
/// review `number`.
///
/// No-op if the automated review has already ended; the next
/// [`automation::step`] call observes the ended state.
pub(crate) fn refer(ctx: &Context<'_>, id: ReviewId, number: u32) -> Result<(), String> {
    let at = now();

    ctx.store.update(id, Actor::Run, |review, _| {
        match review.refer_unread(number, at) {
            Ok(_) | Err(Refusal::Automation(AutomationRefusal::NotRunning(_))) => Ok(()),
            Err(refusal) => Err(refusal.message(id)),
        }
    })
}

/// Record `next` as the scheduled next run for automated review `number`.
///
/// No-op if the automated review has already ended; the next
/// [`automation::step`] call observes the ended state.
pub(crate) fn schedule(
    ctx: &Context<'_>,
    id: ReviewId,
    number: u32,
    next: NextRun,
) -> Result<(), String> {
    ctx.store.update(id, Actor::Run, |review, _| {
        match review.schedule(number, next) {
            Ok(()) | Err(Refusal::Automation(AutomationRefusal::NotRunning(_))) => Ok(()),
            Err(refusal) => Err(refusal.message(id)),
        }
    })
}

/// Record the end of automated review `number` with `reason`, associated
/// `comments`, and optional startup `error`, returning the updated review.
///
/// Preserves the existing end record if the automated review already ended.
pub(crate) fn end(
    ctx: &Context<'_>,
    id: ReviewId,
    number: u32,
    reason: Reason,
    comments: Vec<u32>,
    error: Option<String>,
) -> Result<Review, String> {
    let at = now();

    ctx.store.update(id, Actor::Run, |review, _| {
        review.end_automation(number, reason, at, comments, error);
        Ok::<_, String>(review.clone())
    })
}

/// Run an automated review on `id` until a stop rule ends it and return the
/// command output.
///
/// Reads host messages from `stdin` and writes plugin messages to `stdout`.
pub(crate) fn automate(
    ctx: &Context<'_>,
    id: ReviewId,
    request: &Request,
    stdin: impl BufRead + Send + 'static,
    stdout: &mut (impl Write + Send),
) -> Result<Output, String> {
    let _owner = ctx.store.lock_automation(id)?.ok_or_else(|| held(id))?;
    let (number, review) = begin(ctx, id, request)?;
    let out = Out::new(stdout);
    let text = !ctx.format.is_json();
    if let (true, Some(started)) = (text, review.automations.get(number)) {
        out.say(&render::automation_start(started));
    }

    let mut driver = Driver {
        ctx,
        id,
        number,
        inbox: Inbox::new(stdin),
        out: &out,
        message: request.message.clone(),
        announced: None,
        text,
    };
    let review = match driver.drive() {
        Ok(review) => review,
        Err(error) => {
            // If writing the end record also fails, the next reader marks it
            // interrupted once the `.automation` lock is released.
            let why = Some(error.clone());
            drop(end(ctx, id, number, Reason::Interrupted, vec![], why));
            return Err(error);
        }
    };

    report(ctx, id, &review, number)
}

/// CLI loop driving a single automated review.
struct Driver<'a, 'o, W> {
    ctx: &'a Context<'a>,
    id: ReviewId,
    number: u32,
    inbox: Inbox,
    out: &'a Out<'o, W>,

    /// Instructions for the delegate, consumed by round 1.
    message: Option<String>,

    /// Run already announced by a countdown line, so `run()` does not repeat
    /// the header.
    announced: Option<(u32, RunKind)>,

    /// Whether to stream text progress rather than emit a single JSON object.
    text: bool,
}

impl<W: Write + Send> Driver<'_, '_, W> {
    /// Execute steps from [`automation::step`] until the automated review ends.
    fn drive(&mut self) -> Result<Review, String> {
        loop {
            let review = self.ctx.store.peek(self.id)?;
            match automation::step(&review, self.number, now(), delay(self.ctx)) {
                Step::Delegate { round } => self.run(&review, round, RunKind::Delegation)?,
                Step::Pass { round } => self.run(&review, round, RunKind::Pass)?,
                Step::Refer => refer(self.ctx, self.id, self.number)?,
                Step::Wait(next) => self.wait(&review, next)?,
                Step::Stop { reason, comments } => {
                    return end(self.ctx, self.id, self.number, reason, comments, None);
                }
                Step::Nothing => return self.ensure_ended(review),
            }
        }
    }

    /// Return `review` once no step remains, marking the automated review as
    /// `interrupted` if an unfinished run left it without an end record.
    fn ensure_ended(&self, review: Review) -> Result<Review, String> {
        let ended = review
            .automations
            .get(self.number)
            .is_none_or(|found| found.ended.is_some());
        if ended {
            return Ok(review);
        }

        self.end(Reason::Interrupted, None)
    }

    fn end(&self, reason: Reason, error: Option<String>) -> Result<Review, String> {
        end(self.ctx, self.id, self.number, reason, vec![], error)
    }

    /// Execute the run of `kind` in `round`, printing its header unless already
    /// announced by the preceding countdown.
    ///
    /// Ends the automated review as `cancelled` on host shutdown, or as
    /// `run_failed` if starting or finishing the run fails.
    fn run(&mut self, review: &Review, round: u32, kind: RunKind) -> Result<(), String> {
        if self.text && self.announced != Some((round, kind)) {
            let name = run_name(kind, review.next_run_number(kind));
            self.out.say(&format!("Round {round}: {name}.\n"));
        }
        let started = RoundRef {
            automation: self.number,
            round,
        };
        let ran = match kind {
            RunKind::Delegation => self.delegate(review, started),
            RunKind::Pass => self.pass(started),
        };

        if self.inbox.stopped {
            self.end(Reason::Cancelled, None)?;
        } else if let Err(error) = ran {
            self.end(Reason::RunFailed, Some(error))?;
        }

        Ok(())
    }

    /// Run a delegated review for `started` under the configured profile while
    /// holding the review `.pass` lock.
    fn delegate(&mut self, review: &Review, started: RoundRef) -> Result<(), String> {
        let (ctx, id) = (self.ctx, self.id);
        let named = review
            .automations
            .get(self.number)
            .map(|found| found.profile.clone());
        let (name, profile) = ctx.options.profile(named.as_deref())?;
        let _pass = ctx.store.lock_pass(id)?.ok_or_else(|| submit::held(id))?;
        let message = self.message.take().filter(|_| started.round == 1);
        let (number, review) = delegate::start(ctx, id, &name, message, Some(started))?;

        let ending = match delegate::turn(ctx, id, &review, number, profile) {
            Ok((turn, query)) => turn
                .unannounced()
                .converse(&query, &mut self.inbox, self.out),
            Err(error) => Ending::failed(error),
        };
        delegate::finish(ctx, id, number, ending)?;

        Ok(())
    }

    /// Run a pass for `started` sending all pending comments while holding the
    /// review `.pass` lock.
    fn pass(&mut self, started: RoundRef) -> Result<(), String> {
        let (ctx, id) = (self.ctx, self.id);
        let request = submit::Request::in_round(id, started);
        let _pass = ctx.store.lock_pass(id)?.ok_or_else(|| submit::held(id))?;
        let (number, review) = submit::start(ctx, &request)?;

        let ending = match submit::turn(ctx, &request, &review, number) {
            Ok((turn, query)) => turn
                .unannounced()
                .converse(&query, &mut self.inbox, self.out),
            Err(error) => Ending::failed(error),
        };
        submit::finish(ctx, id, number, ending)?;

        Ok(())
    }

    /// Schedule `next` if not already recorded and wait up to
    /// [`RECHECK_INTERVAL`] toward `next.at`.
    ///
    /// Ends the automated review as `cancelled` on host shutdown or as
    /// `interrupted` if the host disconnects.
    fn wait(&mut self, review: &Review, next: NextRun) -> Result<(), String> {
        let recorded = review
            .automations
            .get(self.number)
            .and_then(|found| found.next);
        let fresh = recorded != Some(next);
        if fresh {
            schedule(self.ctx, self.id, self.number, next)?;
            self.announced = Some((next.round, next.kind));
        }
        if fresh && self.text {
            self.out.say(&format!(
                "Round {}: {} starts in {}s. Ctrl-C stops the automated review.\n",
                next.round,
                run_name(next.kind, review.next_run_number(next.kind)),
                delay(self.ctx).num_seconds()
            ));
        }

        // Re-enter the step loop after each slice so external store writes end
        // the wait promptly.
        match self
            .inbox
            .wait_until(next.at.min(Utc::now() + RECHECK_INTERVAL))
        {
            WaitOutcome::Due => {}
            WaitOutcome::Stopped => drop(self.end(Reason::Cancelled, None)?),
            WaitOutcome::Disconnected(error) => {
                drop(self.end(Reason::Interrupted, Some(error))?);
            }
        }

        Ok(())
    }
}

/// Outcome of waiting for a scheduled run.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WaitOutcome {
    /// The scheduled start time was reached.
    Due,

    /// The host sent a `shutdown` message.
    Stopped,

    /// Reading from the host failed or hit EOF.
    Disconnected(String),
}

/// Background reader for host messages on `stdin`, enabling timed waits that
/// wake immediately on `shutdown`.
///
/// Reads on demand so unread messages remain buffered until requested.
struct Inbox {
    /// Signals the reader thread to read the next message from `stdin`.
    wanted: Sender<()>,

    messages: Receiver<Result<HostToPlugin, String>>,

    /// Whether a read request is currently in flight on the reader thread.
    asked: bool,

    /// Whether the host has sent a `shutdown` message.
    stopped: bool,
}

impl Inbox {
    /// Spawn a background reader for host messages on `stdin`.
    fn new(stdin: impl BufRead + Send + 'static) -> Self {
        let (wanted, wants) = mpsc::channel::<()>();
        let (deliver, messages) = mpsc::channel();
        thread::spawn(move || {
            let mut stdin = stdin;
            while wants.recv().is_ok() {
                let message = stdio::read(&mut stdin, BINARY);
                let disconnected = message.is_err();
                // Stop reading if the receiver dropped or the host disconnected.
                if deliver.send(message).is_err() || disconnected {
                    break;
                }
            }
        });

        Self {
            wanted,
            messages,
            asked: false,
            stopped: false,
        }
    }

    /// Read the next host message, waiting up to `timeout` (or indefinitely
    /// when `None`).
    /// Returns `None` on timeout.
    fn next_within(&mut self, timeout: Option<Timeout>) -> Option<Result<HostToPlugin, String>> {
        let disconnected = || Some(Err("the host closed the connection".to_owned()));
        if !self.asked && self.wanted.send(()).is_err() {
            return disconnected();
        }
        self.asked = true;

        let received = match timeout {
            Some(timeout) => self.messages.recv_timeout(timeout),
            None => self
                .messages
                .recv()
                .map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(message) => {
                self.asked = false;
                self.stopped |= matches!(message, Ok(HostToPlugin::Shutdown));
                Some(message)
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => disconnected(),
        }
    }

    /// Wait until `due`, or until the host sends `shutdown` or disconnects.
    ///
    /// Discards any unexpected host messages arriving during the wait.
    fn wait_until(&mut self, due: DateTime<Utc>) -> WaitOutcome {
        loop {
            let Ok(left) = (due - Utc::now()).to_std() else {
                return WaitOutcome::Due;
            };
            match self.next_within(Some(left)) {
                None => return WaitOutcome::Due,
                Some(Ok(HostToPlugin::Shutdown)) => return WaitOutcome::Stopped,
                Some(Err(error)) => return WaitOutcome::Disconnected(error),
                Some(Ok(_)) => {}
            }
        }
    }
}

impl Incoming for Inbox {
    fn receive(&mut self) -> Result<HostToPlugin, String> {
        self.next_within(None)
            .unwrap_or_else(|| Err("the host sent nothing".to_owned()))
    }
}

/// Format final command output for automated review `number`: text summary or
/// JSON record, with a non-zero failure message if a run failed or the host
/// disconnected.
fn report(ctx: &Context<'_>, id: ReviewId, review: &Review, number: u32) -> Result<Output, String> {
    let automation = review
        .automations
        .get(number)
        .ok_or_else(|| format!("{id} has no automated review {number}."))?;
    let failed = failure_message(review, number);

    let mut output = if ctx.format.is_json() {
        json(&AutomationReply {
            review: id.to_string(),
            automation: automation.clone(),
        })?
    } else if failed.is_some() {
        // The failure message already includes the end summary.
        Output::default()
    } else {
        Output::from(render::automation_end(&id.to_string(), automation))
    };
    output.failure = failed;

    Ok(output)
}

/// Return the command failure message if automated review `number` ended with
/// [`Reason::RunFailed`] or [`Reason::Interrupted`], appending the last run's
/// error when present.
fn failure_message(review: &Review, number: u32) -> Option<String> {
    let automation = review.automations.get(number)?;
    let ended = automation.ended.as_ref()?;
    if !matches!(ended.reason, Reason::RunFailed | Reason::Interrupted) {
        return None;
    }

    let summary = automation.summary()?;
    let error = automation.runs.last().and_then(|run| {
        let ended = match run.kind {
            RunKind::Pass => review.passes.get(run.number)?.ended.as_ref(),
            RunKind::Delegation => review.delegations.get(run.number)?.ended.as_ref(),
        };

        ended?.error.clone()
    });

    Some(match error.filter(|_| ended.error.is_none()) {
        Some(error) => format!("{summary} {error}"),
        None => summary,
    })
}

#[cfg(test)]
#[path = "automate_tests.rs"]
mod tests;
