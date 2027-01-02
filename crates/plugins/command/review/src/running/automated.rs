//! Background automated review driver for `jp review serve`.
//!
//! [`Passes::automate`] acquires the review `.automation` lock, records the
//! automated review, and spawns a task that loops over [`automation::step`],
//! starts runs via [`Passes::start`] and [`Passes::delegate`], waits between
//! runs, and records the end reason before releasing the `.automation` lock.
//!
//! [`Passes::stop`] cancels a driven automated review as `cancelled`, and
//! [`Passes::stop_all`] ends it as `interrupted` on server shutdown.
//! In both cases the driving task waits for any active run to record its
//! outcome before recording the end of the automated review.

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

/// Maximum time `POST /api/reviews/{id}/stop` waits for a cancelled automated
/// review to record its end before returning.
const END_WAIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Handle stored in `Flights` for an automated review driven by this server.
pub(super) struct AutomationHandle {
    number: u32,

    /// Signals the driving task to stop with a reason.
    cancel: watch::Sender<Option<Reason>>,
}

impl AutomationHandle {
    pub(super) fn number(&self) -> u32 {
        self.number
    }

    /// Return whether the driving task has been signalled to stop.
    pub(super) fn cancelled(&self) -> bool {
        self.cancel.borrow().is_some()
    }

    /// Signal the driving task to end with `reason`; keeps the first reason
    /// recorded if called more than once.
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

/// State owned by the background task driving an automated review.
struct AutomationTask {
    workspace: Arc<Workspace>,
    id: ReviewId,
    number: u32,

    /// Optional instructions for the delegate, consumed by round 1.
    message: Option<String>,

    /// Cancellation signal from [`AutomationHandle::cancel`].
    cancel: watch::Receiver<Option<Reason>>,

    /// Exclusive `.automation` lock held for the lifetime of the task.
    owner: File,
}

/// Next step and snapshot metadata read from the review store.
struct NextStep {
    step: Step,
    profile: String,
    runs: usize,
}

impl Passes {
    /// Return the automated review number driven by this server for `id`, if
    /// any.
    pub(crate) fn driving(&self, id: ReviewId) -> Option<u32> {
        lock(&self.flights)
            .driving
            .get(&id)
            .map(AutomationHandle::number)
    }

    /// Record and start driving an automated review for `id`.
    ///
    /// Returns `202 Accepted` once recorded; round 1's delegated review begins
    /// asynchronously.
    /// Refused while the server is shutting down.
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
        let (held, number) = blocking(move || begin_automation(&recording, id, &request)).await?;
        let (cancel, cancelled) = watch::channel(None);
        let driven = AutomationTask {
            workspace: Arc::clone(&workspace),
            id,
            number,
            message,
            cancel: cancelled,
            owner: held,
        };
        if !self.register_automation(id, AutomationHandle { number, cancel }) {
            // The server began shutting down while it was recorded.
            self.end_automation(&driven, Reason::Interrupted, vec![], None)
                .await;
            return Err(shutting_down());
        }

        let driver = Arc::clone(self);
        lock(&self.tasks).spawn(async move { driver.drive(driven).await });

        automation_reply(&workspace, id, number, StatusCode::ACCEPTED).await
    }

    /// Wait up to [`END_WAIT_TIMEOUT`] for this server to finish driving the
    /// automated review for `id`, then return the recorded [`AutomationReply`].
    pub(crate) async fn ended(
        &self,
        workspace: &Arc<Workspace>,
        id: ReviewId,
        number: u32,
    ) -> Result<Reply, ApiError> {
        let undriven = self.wait_until(|flights| !flights.driving.contains_key(&id));
        // If recording takes longer than the timeout, it still completes in the
        // background after this response returns.
        drop(time::timeout(END_WAIT_TIMEOUT, undriven).await);

        automation_reply(workspace, id, number, StatusCode::OK).await
    }

    /// Register `driving` as the driven automated review for `id`, returning
    /// `false` if the server is shutting down.
    fn register_automation(&self, id: ReviewId, driving: AutomationHandle) -> bool {
        let mut flights = lock(&self.flights);
        if flights.stopping {
            return false;
        }

        flights.driving.insert(id, driving);
        true
    }

    /// Drive `driven` until it ends, then unregister it and release the
    /// `.automation` lock.
    async fn drive(self: Arc<Self>, mut driven: AutomationTask) {
        while self.advance(&mut driven).await.is_continue() {}

        let AutomationTask {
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

    /// Execute one iteration of the automated review loop, returning `Break`
    /// once the automated review ends.
    ///
    /// On cancellation, interrupts any active run started by this automated
    /// review and waits for it to record its outcome before ending.
    async fn advance(self: &Arc<Self>, driven: &mut AutomationTask) -> ControlFlow<()> {
        let (id, number) = (driven.id, driven.number);
        let asked = *driven.cancel.borrow();
        if let Some(reason) = asked {
            if self.halt_run(id, number) {
                self.wait_for_run_end(id).await;
            }
            self.end_automation(driven, reason, vec![], None).await;
            return ControlFlow::Break(());
        }

        let NextStep {
            step,
            profile,
            runs,
        } = match self.next_step(driven).await {
            Ok(Some(next)) => next,
            Ok(None) => return ControlFlow::Break(()),
            Err(error) => {
                let why = Some(error.message);
                self.end_automation(driven, Reason::Interrupted, vec![], why)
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
                sleep_until_due(driven, next).await;
                ControlFlow::Continue(())
            }
            Step::Stop { reason, comments } => {
                self.end_automation(driven, reason, comments, None).await;
                ControlFlow::Break(())
            }
            // Wait for an active run started by this automated review to finish.
            Step::Nothing => {
                self.wait_for_run_end(id).await;
                ControlFlow::Continue(())
            }
        }
    }

    /// Launch a run of `kind` in `round` and wait for it to record its outcome
    /// ([`Self::await_run_completion`]).
    ///
    /// Delegated reviews run under `profile`; round 1 consumes
    /// `driven.message`.
    async fn start_run(
        self: &Arc<Self>,
        driven: &mut AutomationTask,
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

        self.await_run_completion(driven, launched, runs).await
    }

    /// Interrupt the active run for `id` if it was started by automated review
    /// `number`, returning whether such a run was active.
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

    /// Read the review and compute the next [`NextStep`], or `None` once the
    /// automated review has ended.
    ///
    /// Records [`Step::Wait`] in the store if it is not already scheduled.
    async fn next_step(&self, driven: &AutomationTask) -> Result<Option<NextStep>, ApiError> {
        let (workspace, id, number) = (Arc::clone(&driven.workspace), driven.id, driven.number);
        // Check whether a run is in flight before peeking so `Step::Nothing`
        // does not wait indefinitely when no run is active.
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

            Ok(Some(NextStep {
                step,
                profile: found.profile.clone(),
                runs: found.runs.len(),
            }))
        })
        .await
    }

    /// Wait for the launched run to finish and record its outcome.
    ///
    /// If the run failed before being recorded (leaving the run count at
    /// `before`) and no cancellation is pending, ends the automated review as
    /// [`Reason::RunFailed`].
    async fn await_run_completion(
        &self,
        driven: &AutomationTask,
        launched: Result<Reply, ApiError>,
        before: usize,
    ) -> ControlFlow<()> {
        self.wait_for_run_end(driven.id).await;
        let Err(error) = launched else {
            return ControlFlow::Continue(());
        };
        if driven.cancel.borrow().is_some() || self.run_count(driven).await > before {
            return ControlFlow::Continue(());
        }

        let why = Some(error.message);
        self.end_automation(driven, Reason::RunFailed, vec![], why)
            .await;
        ControlFlow::Break(())
    }

    /// Return the number of runs recorded for `driven`, or `0` if the review
    /// cannot be read.
    async fn run_count(&self, driven: &AutomationTask) -> usize {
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

    /// Refer pending proposals unread with edits allowed; ends the automated
    /// review as [`Reason::Interrupted`] if updating the store fails.
    async fn refer(&self, driven: &AutomationTask) -> ControlFlow<()> {
        let (workspace, id, number) = (Arc::clone(&driven.workspace), driven.id, driven.number);
        let referred =
            blocking(move || Ok(automate::refer(&workspace.context(), id, number)?)).await;
        let Err(error) = referred else {
            return ControlFlow::Continue(());
        };

        let why = Some(error.message);
        self.end_automation(driven, Reason::Interrupted, vec![], why)
            .await;
        ControlFlow::Break(())
    }

    /// Record the end of `driven` with `reason`, associated `comments`, and
    /// optional `error`.
    async fn end_automation(
        &self,
        driven: &AutomationTask,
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

/// Sleep up to [`automate::RECHECK_INTERVAL`] toward `next.at`, or until
/// `driven` receives a cancellation signal.
///
/// The caller re-reads the review after each wakeup to detect writes from other
/// processes that ended the automated review.
async fn sleep_until_due(driven: &mut AutomationTask, next: NextRun) {
    let left = (next.at - Utc::now())
        .to_std()
        .unwrap_or_default()
        .min(automate::RECHECK_INTERVAL);

    tokio::select! {
        () = time::sleep(left) => {}
        // A channel error means the sender was dropped, which the next
        // iteration handles.
        _ = driven.cancel.changed() => {}
    }
}

/// Acquire the review `.automation` lock and record the new automated review,
/// returning the lock file and automated review number.
///
/// Uses the configured profile named in `request` so HTTP callers cannot run
/// arbitrary config overlays.
fn begin_automation(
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

/// Read automated review `number` and serialize it as an [`AutomationReply`]
/// with `status`.
async fn automation_reply(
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
