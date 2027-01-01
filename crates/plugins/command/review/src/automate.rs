//! `jp review automate`: start an automated review and drive it until a stop
//! rule ends it.
//!
//! The rules are [`automation::step`]'s; this module does what each step says:
//!
//! 1. Take the review's `.automation` lock ([`Store::lock_automation`]), held
//!    for as long as the command drives, and record the automated review
//!    ([`begin`]).
//! 2. Run the delegated review of a round the way `jp review delegate` does,
//!    and its pass the way `jp review submit` does, each under the review's
//!    `.pass` lock.
//! 3. Refer what a delegated review proposed, with edits allowed ([`refer`]).
//! 4. Before each run after the first, record the run as the next one
//!    ([`schedule`]) and wait until it is due.
//! 5. Record why the automated review ended ([`end`]).
//!
//! Ctrl-C reaches the command as the host's `shutdown`: during a wait it ends
//! the automated review at once, and during a run it stops the run's turn
//! first.
//! Either way the automated review ends as `cancelled`.
//!
//! [`begin`], [`refer`], [`schedule`], and [`end`] are shared with `jp review
//! serve` ([`crate::running`]), which drives an automated review the same way
//! on a task of its own.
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
    options, render, snapshot,
    store::now,
    submit::{self, Ending, Incoming, Out},
};

/// What starting an automated review asks for.
///
/// It names settings, never configurations: a profile, numbers, and booleans.
/// What is `None` takes its default from
/// `plugins.command.review.options.automate`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Request {
    /// The profile the delegated reviews run under; the default one when
    /// `None`.
    pub profile: Option<String>,

    /// The number of rounds to run at most.
    pub max_rounds: Option<u32>,

    /// Whether the assistant may reply `escalate`.
    pub escalate: Option<bool>,

    /// A message to the delegate, sent with the delegated review of round 1; a
    /// message holding only whitespace is none.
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

/// Why an automated review of the review `id` can't be driven from here:
/// another process drives one.
pub(crate) fn held(id: ReviewId) -> String {
    format!("An automated review of {id} is running; stop it where it runs.")
}

/// How long an automated review waits before each run after the first, as the
/// options of `ctx` say.
pub(crate) fn delay(ctx: &Context<'_>) -> Duration {
    Duration::seconds(i64::from(ctx.options.automate.delay_secs))
}

/// Record the working tree as a new version when it changed since the latest
/// one, then record the automated review `request` asks for, returning its
/// number and the review.
///
/// The caller holds the review's `.automation` lock, so an automated review an
/// earlier process left without an end is recorded as interrupted first: that
/// process is gone.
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
    let max_rounds = options::max_rounds(request.max_rounds.unwrap_or(defaults.max_rounds))
        .map_err(|problem| Failure::Invalid(format!("The number of rounds {problem}.")))?;
    let escalate = request.escalate.unwrap_or(defaults.escalate);
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    ctx.store.update(id, |review, blobs| {
        let refused = |refusal| Failure::Refused(id, refusal);
        review.writable().map_err(refused)?;
        let latest = review.latest().map(|latest| latest.number);
        review.automations.interrupt(at, latest);
        review.idle().map_err(refused)?;
        let version = snapshot::record(&ctx.root, review, blobs, at)?;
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

/// Refer the proposals waiting in the review `id` to the assistant, with edits
/// allowed, on behalf of automated review `number`.
///
/// Does nothing when that automated review ended meanwhile, which the next step
/// finds.
pub(crate) fn refer(ctx: &Context<'_>, id: ReviewId, number: u32) -> Result<(), String> {
    let at = now();

    ctx.store
        .update(id, |review, _| match review.refer_unread(number, at) {
            Ok(_) | Err(Refusal::Automation(AutomationRefusal::NotRunning(_))) => Ok(()),
            Err(refusal) => Err(refusal.message(id)),
        })
}

/// Record `next` as the run automated review `number` of the review `id` waits
/// to start.
///
/// Does nothing when that automated review ended meanwhile, which the next step
/// finds.
pub(crate) fn schedule(
    ctx: &Context<'_>,
    id: ReviewId,
    number: u32,
    next: NextRun,
) -> Result<(), String> {
    ctx.store
        .update(id, |review, _| match review.schedule(number, next) {
            Ok(()) | Err(Refusal::Automation(AutomationRefusal::NotRunning(_))) => Ok(()),
            Err(refusal) => Err(refusal.message(id)),
        })
}

/// End automated review `number` of the review `id` for `reason`, which is
/// about `comments`, with `error` saying why a run couldn't start, returning
/// the updated review.
///
/// One that ended already keeps the reason it ended for.
pub(crate) fn end(
    ctx: &Context<'_>,
    id: ReviewId,
    number: u32,
    reason: Reason,
    comments: Vec<u32>,
    error: Option<String>,
) -> Result<Review, String> {
    let at = now();

    ctx.store.update(id, |review, _| {
        review.end_automation(number, reason, at, comments, error);
        Ok::<_, String>(review.clone())
    })
}

/// Start an automated review of the review `id`, run its rounds until a stop
/// rule ends it, and say how it went.
///
/// The host's messages arrive on `stdin`, and this plugin's go out on `stdout`.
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
            // Whatever kept a step from being done may keep this from being
            // recorded too; the next reader then records it as interrupted.
            let why = Some(error.clone());
            drop(end(ctx, id, number, Reason::Interrupted, vec![], why));
            return Err(error);
        }
    };

    report(ctx, id, &review, number)
}

/// The command driving one automated review.
struct Driver<'a, 'o, W> {
    ctx: &'a Context<'a>,
    id: ReviewId,

    /// The automated review's number.
    number: u32,

    inbox: Inbox,
    out: &'a Out<'o, W>,

    /// The message to the delegate, until the delegated review of round 1 takes
    /// it.
    message: Option<String>,

    /// The run the command said it waits for, which it doesn't name again when
    /// the run starts.
    announced: Option<(u32, RunKind)>,

    /// Whether the command prints text, rather than one JSON record at the end.
    text: bool,
}

impl<W: Write + Send> Driver<'_, '_, W> {
    /// Do what each step says until the automated review has ended, returning
    /// the review as it stands then.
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
                Step::Nothing => return self.settled(review),
            }
        }
    }

    /// The review once no step is left: the automated review ended.
    ///
    /// A run it started that never recorded how it ended would leave it without
    /// a step and without an end, so it is ended as interrupted.
    fn settled(&self, review: Review) -> Result<Review, String> {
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

    /// Run the run of `kind` in `round`, naming it first unless the wait for it
    /// did.
    ///
    /// A run the host's `shutdown` stopped ends the automated review as
    /// cancelled, and one that couldn't start, or record how it ended, as
    /// failed.
    fn run(&mut self, review: &Review, round: u32, kind: RunKind) -> Result<(), String> {
        if self.text && self.announced != Some((round, kind)) {
            let name = run_name(kind, review.upcoming(kind));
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

    /// Run the delegated review `started` starts, under the automated review's
    /// profile, holding the review's `.pass` lock.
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

    /// Run the pass `started` starts, which sends every comment waiting on the
    /// assistant, holding the review's `.pass` lock.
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

    /// Wait until `next` is due, recording it and saying so first when the
    /// review doesn't hold it yet.
    ///
    /// The host's `shutdown` ends the automated review as cancelled, and a host
    /// that went away as interrupted.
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
                run_name(next.kind, review.upcoming(next.kind)),
                delay(self.ctx).num_seconds()
            ));
        }

        match self.inbox.wait_until(next.at) {
            Waited::Due => {}
            Waited::Stopped => drop(self.end(Reason::Cancelled, None)?),
            Waited::Gone(error) => drop(self.end(Reason::Interrupted, Some(error))?),
        }

        Ok(())
    }
}

/// How a wait for a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Waited {
    /// The run is due.
    Due,

    /// The host asked the plugin to stop.
    Stopped,

    /// The host went away, as this says.
    Gone(String),
}

/// The host's messages, read on a thread of their own, so a wait for a run ends
/// when the host asks the plugin to stop.
///
/// A message is read only once it is asked for: what the host sends is answered
/// in the order the command gets to it.
struct Inbox {
    /// Asks the reading thread for the next message.
    wanted: Sender<()>,

    messages: Receiver<Result<HostToPlugin, String>>,

    /// Whether a message was asked for that hasn't arrived.
    asked: bool,

    /// Whether the host asked the plugin to stop.
    stopped: bool,
}

impl Inbox {
    /// Read the host's messages from `stdin`, each when it is asked for.
    fn new(stdin: impl BufRead + Send + 'static) -> Self {
        let (wanted, wants) = mpsc::channel::<()>();
        let (deliver, messages) = mpsc::channel();
        thread::spawn(move || {
            let mut stdin = stdin;
            while wants.recv().is_ok() {
                let message = stdio::read(&mut stdin, BINARY);
                let gone = message.is_err();
                // A receiver that is gone has no use for what is read next,
                // and a host that is gone sends nothing more.
                if deliver.send(message).is_err() || gone {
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

    /// The host's next message, waiting at most `timeout` for it, or for as
    /// long as it takes when `None`; `None` when none arrived in time.
    fn next_within(&mut self, timeout: Option<Timeout>) -> Option<Result<HostToPlugin, String>> {
        let gone = || Some(Err("the host closed the connection".to_owned()));
        if !self.asked && self.wanted.send(()).is_err() {
            return gone();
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
            Err(RecvTimeoutError::Disconnected) => gone(),
        }
    }

    /// Wait until `due`, or until the host asks the plugin to stop or goes
    /// away.
    ///
    /// Anything else the host sends meanwhile answers nothing the command
    /// asked, and is dropped.
    fn wait_until(&mut self, due: DateTime<Utc>) -> Waited {
        loop {
            let Ok(left) = (due - Utc::now()).to_std() else {
                return Waited::Due;
            };
            match self.next_within(Some(left)) {
                None => return Waited::Due,
                Some(Ok(HostToPlugin::Shutdown)) => return Waited::Stopped,
                Some(Err(error)) => return Waited::Gone(error),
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

/// What the command prints once the automated review has ended: how it went and
/// what it changed, or a record under `jp -F json`, and an error when a run
/// failed or the host went away.
fn report(ctx: &Context<'_>, id: ReviewId, review: &Review, number: u32) -> Result<Output, String> {
    let automation = review
        .automations
        .get(number)
        .ok_or_else(|| format!("{id} has no automated review {number}."))?;
    let failed = failure(review, number);

    let mut output = if ctx.format.is_json() {
        json(&AutomationReply {
            review: id.to_string(),
            automation: automation.clone(),
        })?
    } else if failed.is_some() {
        // The failure says how it ended.
        Output::default()
    } else {
        Output::from(render::automation_end(&id.to_string(), automation))
    };
    output.failure = failed;

    Ok(output)
}

/// The error automated review `number` of `review` ends the command with: how
/// it ended, when a run failed or the process driving it lost its host, with
/// what the run that failed says went wrong.
fn failure(review: &Review, number: u32) -> Option<String> {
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
