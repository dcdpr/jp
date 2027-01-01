//! Automated reviews driven by `jp review serve`.
//!
//! [`Passes::automate`] takes the review's `.automation` lock, records the
//! automated review, and leaves a task driving it: the task asks
//! [`automation::step`] what to do next, runs each run the way
//! [`Passes::start`] and [`Passes::delegate`] run one, waits before each run
//! after the first, and records why the automated review ended.
//! It holds the `.automation` lock until then.
//!
//! [`Passes::stop`] asks the task to end the automated review as cancelled, and
//! [`Passes::stop_all`], on shutdown, as interrupted.
//! Either way the task records the end once the run in flight, if there is one,
//! has recorded how it ended.

use std::{fs::File, ops::ControlFlow, sync::Arc, time::Duration};

use axum::http::StatusCode;
use chrono::Utc;
use jp_plugin::log::{Level, Log, fields};
use jp_review_api::{AutomationReply, RunKind};
use tokio::{sync::watch, time};

use super::{Passes, blocking, lock, shutting_down};
use crate::{
    api::{self, ApiError, Reply, Workspace},
    automate,
    automation::{self, NextRun, Reason, RoundRef, Step},
    delegate,
    id::ReviewId,
    store::now,
    submit,
};

/// How long a request that ends a waiting automated review waits for the end to
/// be recorded before it answers.
const ENDING: Duration = Duration::from_secs(10);

/// An automated review this server drives.
pub(super) struct Driving {
    number: u32,

    /// Tells the driving task to end the automated review, and why.
    cancel: watch::Sender<Option<Reason>>,
}

impl Driving {
    pub(super) fn number(&self) -> u32 {
        self.number
    }

    /// Ask the driving task to end the automated review for `reason`; the first
    /// reason asked for stands.
    pub(super) fn cancel(&self, reason: Reason) {
        self.cancel.send_if_modified(|asked| {
            let first = asked.is_none();
            if first {
                *asked = Some(reason);
            }
            first
        });
    }
}

/// What the task driving an automated review holds.
struct Driven {
    workspace: Arc<Workspace>,
    id: ReviewId,

    /// The automated review's number.
    number: u32,

    /// The message to the delegate, until the delegated review of round 1 takes
    /// it.
    message: Option<String>,

    /// Says when the automated review is asked to end, and why.
    cancel: watch::Receiver<Option<Reason>>,

    /// The review's `.automation` lock, held until the task is done.
    owner: File,
}

/// What an automated review does next.
struct Next {
    step: Step,

    /// The profile its delegated reviews run under.
    profile: String,

    /// The number of runs it has started.
    runs: usize,
}

impl Passes {
    /// The number of the automated review this server drives for the review
    /// `id`, if it drives one.
    pub(crate) fn driving(&self, id: ReviewId) -> Option<u32> {
        lock(&self.flights).driving.get(&id).map(Driving::number)
    }

    /// Start the automated review `request` asks for on the review `id` under
    /// `workspace`'s configuration: record it, and leave a task driving it.
    ///
    /// Returns once it is recorded; the delegated review of its first round
    /// starts right after.
    /// Refused once the server is shutting down.
    pub(crate) async fn automate(
        self: &Arc<Self>,
        workspace: Arc<Workspace>,
        id: ReviewId,
        request: automate::Request,
    ) -> Result<Reply, ApiError> {
        if lock(&self.flights).stopping {
            return Err(shutting_down());
        }

        let recording = Arc::clone(&workspace);
        let message = request.message.clone();
        let (held, number) = blocking(move || open(&recording, id, &request)).await?;
        let (cancel, cancelled) = watch::channel(None);
        let driven = Driven {
            workspace: Arc::clone(&workspace),
            id,
            number,
            message,
            cancel: cancelled,
            owner: held,
        };
        if !self.enlist(id, Driving { number, cancel }) {
            // The server began shutting down while it was recorded.
            self.conclude(&driven, Reason::Interrupted, vec![], None)
                .await;
            return Err(shutting_down());
        }

        let driver = Arc::clone(self);
        lock(&self.tasks).spawn(async move { driver.drive(driven).await });

        recorded(&workspace, id, number, StatusCode::ACCEPTED).await
    }

    /// Wait until this server no longer drives an automated review of the
    /// review `id`, for [`ENDING`] at most, and answer with automated review
    /// `number` as recorded then.
    pub(crate) async fn ended(
        &self,
        workspace: &Arc<Workspace>,
        id: ReviewId,
        number: u32,
    ) -> Result<Reply, ApiError> {
        let undriven = self.settled(|flights| !flights.driving.contains_key(&id));
        // An end that takes longer is recorded all the same, after the answer.
        drop(time::timeout(ENDING, undriven).await);

        recorded(workspace, id, number, StatusCode::OK).await
    }

    /// Note `driving` as the automated review driven for the review `id`,
    /// unless the server is shutting down, returning whether it was.
    fn enlist(&self, id: ReviewId, driving: Driving) -> bool {
        let mut flights = lock(&self.flights);
        if flights.stopping {
            return false;
        }

        flights.driving.insert(id, driving);
        true
    }

    /// Drive the automated review `driven` holds until it has ended, then let
    /// go of it and of the review's `.automation` lock.
    async fn drive(self: Arc<Self>, mut driven: Driven) {
        while self.advance(&mut driven).await.is_continue() {}

        let Driven {
            id, number, owner, ..
        } = driven;
        lock(&self.flights).driving.remove(&id);
        drop(owner);
        self.landings.notify_waiters();
        self.client.log_with(
            Level::INFO,
            "An automated review ended.",
            fields([
                ("review", id.to_string().into()),
                ("automation", number.into()),
            ]),
        );
    }

    /// Do the next step of the automated review `driven` holds; `Break` once it
    /// has ended.
    ///
    /// One asked to end does so once the run of its own in flight, which is
    /// asked to stop, has recorded how it ended.
    async fn advance(self: &Arc<Self>, driven: &mut Driven) -> ControlFlow<()> {
        let (id, number) = (driven.id, driven.number);
        let asked = *driven.cancel.borrow();
        if let Some(reason) = asked {
            if self.halt_run(id, number) {
                self.landed(id).await;
            }
            self.conclude(driven, reason, vec![], None).await;
            return ControlFlow::Break(());
        }

        let Next {
            step,
            profile,
            runs,
        } = match self.next_step(driven).await {
            Ok(Some(next)) => next,
            Ok(None) => return ControlFlow::Break(()),
            Err(error) => {
                let why = Some(error.message);
                self.conclude(driven, Reason::Interrupted, vec![], why)
                    .await;
                return ControlFlow::Break(());
            }
        };
        match step {
            Step::Delegate { round } => {
                self.start_run(driven, RunKind::Delegation, round, profile, runs)
                    .await
            }
            Step::Pass { round } => {
                self.start_run(driven, RunKind::Pass, round, profile, runs)
                    .await
            }
            Step::Refer => self.refer(driven).await,
            Step::Wait(next) => {
                pause(driven, next).await;
                ControlFlow::Continue(())
            }
            Step::Stop { reason, comments } => {
                self.conclude(driven, reason, comments, None).await;
                ControlFlow::Break(())
            }
            // A run it started hasn't recorded how it ended.
            Step::Nothing => {
                self.landed(id).await;
                ControlFlow::Continue(())
            }
        }
    }

    /// Start the run of `kind` in `round` of the automated review `driven`
    /// holds, which has started `runs` runs, and wait for the run to record how
    /// it ended ([`Self::flown`]).
    ///
    /// A delegated review runs under `profile`, and the one of round 1 takes
    /// the message to the delegate.
    async fn start_run(
        self: &Arc<Self>,
        driven: &mut Driven,
        kind: RunKind,
        round: u32,
        profile: String,
        runs: usize,
    ) -> ControlFlow<()> {
        let (workspace, id) = (Arc::clone(&driven.workspace), driven.id);
        let started = RoundRef {
            automation: driven.number,
            round,
        };
        let launched = match kind {
            RunKind::Delegation => {
                let message = driven.message.take().filter(|_| round == 1);
                let request = delegate::Request::in_round(profile, message, started);
                self.delegate(workspace, id, request).await
            }
            RunKind::Pass => {
                let request = submit::Request::in_round(id, started);
                self.start(workspace, request).await
            }
        };

        self.flown(driven, launched, runs).await
    }

    /// Ask the host to stop the turn of the run automated review `number`
    /// started for the review `id`, when this server runs one, returning
    /// whether it does; a request that can't be sent is logged.
    fn halt_run(&self, id: ReviewId, number: u32) -> bool {
        let halted = match lock(&self.flights)
            .running
            .get_mut(&id)
            .filter(|flight| flight.automation == Some(number))
        {
            Some(flight) => self.halt(flight),
            None => return false,
        };
        if let Err(error) = halted {
            self.client.log_with(
                Level::WARN,
                "Failed to stop a run of an automated review.",
                fields([
                    ("review", id.to_string().into()),
                    ("error", error.to_string().into()),
                ]),
            );
        }

        true
    }

    /// What the automated review `driven` holds does next; `None` once it has
    /// ended.
    ///
    /// A wait the review doesn't hold yet is recorded as its next run.
    async fn next_step(&self, driven: &Driven) -> Result<Option<Next>, ApiError> {
        let (workspace, id, number) = (Arc::clone(&driven.workspace), driven.id, driven.number);
        // Whether a run of the review is in flight, which `Step::Nothing`
        // waits on; without one, it has nothing to wait for.
        let flying = self.running(id).is_some();

        blocking(move || {
            let ctx = workspace.context();
            let review = ctx.store.peek(id)?;
            let Some(found) = review
                .automations
                .get(number)
                .filter(|found| found.ended.is_none())
            else {
                return Ok(None);
            };
            let step = automation::step(&review, number, now(), automate::delay(&ctx));
            if let Step::Wait(next) = &step
                && found.next != Some(*next)
            {
                automate::schedule(&ctx, id, number, *next)?;
            }
            if step == Step::Nothing && !flying {
                return Err(ApiError::from(format!(
                    "A run of automated review {number} of {id} never recorded how it ended."
                )));
            }

            Ok(Some(Next {
                step,
                profile: found.profile.clone(),
                runs: found.runs.len(),
            }))
        })
        .await
    }

    /// Wait for the run `launched` started to record how it ended.
    ///
    /// A run that was recorded says how it ended itself, which the next step
    /// reads.
    /// One that couldn't be recorded, which leaves the automated review
    /// `driven` holds with the `before` runs it had, ends it as failed, unless
    /// it is asked to end, which the next step sees to.
    async fn flown(
        &self,
        driven: &Driven,
        launched: Result<Reply, ApiError>,
        before: usize,
    ) -> ControlFlow<()> {
        self.landed(driven.id).await;
        let Err(error) = launched else {
            return ControlFlow::Continue(());
        };
        if driven.cancel.borrow().is_some() || self.runs(driven).await > before {
            return ControlFlow::Continue(());
        }

        let why = Some(error.message);
        self.conclude(driven, Reason::RunFailed, vec![], why).await;
        ControlFlow::Break(())
    }

    /// The number of runs the automated review `driven` holds has started; none
    /// when the review can't be read.
    async fn runs(&self, driven: &Driven) -> usize {
        let (workspace, id, number) = (Arc::clone(&driven.workspace), driven.id, driven.number);
        let read = blocking(move || {
            let review = workspace.store.peek(id)?;

            Ok(review
                .automations
                .get(number)
                .map_or(0, |found| found.runs.len()))
        })
        .await;

        read.unwrap_or(0)
    }

    /// Refer the proposals that wait to the assistant, with edits allowed; a
    /// store that can't be written ends the automated review `driven` holds.
    async fn refer(&self, driven: &Driven) -> ControlFlow<()> {
        let (workspace, id, number) = (Arc::clone(&driven.workspace), driven.id, driven.number);
        let referred =
            blocking(move || Ok(automate::refer(&workspace.context(), id, number)?)).await;
        let Err(error) = referred else {
            return ControlFlow::Continue(());
        };

        let why = Some(error.message);
        self.conclude(driven, Reason::Interrupted, vec![], why)
            .await;
        ControlFlow::Break(())
    }

    /// Record that the automated review `driven` holds ended for `reason`,
    /// which is about `comments`, with `error` saying what went wrong.
    async fn conclude(
        &self,
        driven: &Driven,
        reason: Reason,
        comments: Vec<u32>,
        error: Option<String>,
    ) {
        let (workspace, id, number) = (Arc::clone(&driven.workspace), driven.id, driven.number);
        let recorded = blocking(move || {
            Ok(automate::end(
                &workspace.context(),
                id,
                number,
                reason,
                comments,
                error,
            )?)
        })
        .await;

        if let Err(error) = recorded {
            self.client.log_with(
                Level::WARN,
                "Failed to record how an automated review ended.",
                fields([
                    ("review", id.to_string().into()),
                    ("automation", number.into()),
                    ("error", error.message.into()),
                ]),
            );
        }
    }
}

/// Wait until `next` is due, or until the automated review `driven` holds is
/// asked to end.
async fn pause(driven: &mut Driven, next: NextRun) {
    let left = (next.at - Utc::now()).to_std().unwrap_or_default();

    tokio::select! {
        () = time::sleep(left) => {}
        // An error means nothing can ask any more, which the task finds out
        // when it is let go of.
        _ = driven.cancel.changed() => {}
    }
}

/// Take the review's `.automation` lock and record the automated review
/// `request` asks for on the review `id`, returning the lock and the automated
/// review's number.
///
/// The profile is the configured one `request` names: a request naming
/// configurations would run whatever any caller reaching the port asked for.
fn open(
    workspace: &Workspace,
    id: ReviewId,
    request: &automate::Request,
) -> Result<(File, u32), ApiError> {
    let ctx = workspace.context();
    api::exists(&ctx.store, id)?;
    let held = ctx
        .store
        .lock_automation(id)?
        .ok_or_else(|| ApiError::conflict(automate::held(id)))?;
    let (number, _) = automate::begin(&ctx, id, request)?;

    Ok((held, number))
}

/// Automated review `number` of the review `id`, as recorded, answered with
/// `status`.
async fn recorded(
    workspace: &Arc<Workspace>,
    id: ReviewId,
    number: u32,
    status: StatusCode,
) -> Result<Reply, ApiError> {
    let reading = Arc::clone(workspace);
    blocking(move || {
        let review = reading.store.peek(id)?;
        let automation = review
            .automations
            .get(number)
            .ok_or_else(|| ApiError::from(format!("{id} has no automated review {number}.")))?;

        Reply::new(status, &AutomationReply {
            review: id.to_string(),
            automation: automation.clone(),
        })
    })
    .await
}
