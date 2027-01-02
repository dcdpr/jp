//! Background pass and delegated review execution for `jp review serve`.
//!
//! [`Passes::start`] acquires the review's `.pass` lock, snapshots the working
//! tree and records the pass, sends the `query` request to the host, and spawns
//! a background task to await `query_complete` and record the post-turn
//! snapshot and outcome while holding the `.pass` lock.
//! [`Passes::delegate`] does the same for a delegated review, which records no
//! snapshot after its turn.
//!
//! [`Passes::stop`] sends a `stop` interrupt for a running pass or delegated
//! review, when it is the one the request named, and ends the automated review
//! this server drives for the review ([`automated`]).
//! On server shutdown, [`Passes::stop_all`] stops all active passes and rejects
//! new submissions, and [`Passes::wait`] awaits completion of all in-flight
//! pass tasks.

use std::{
    collections::HashMap,
    fs::File,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use axum::http::StatusCode;
use jp_plugin::{
    client::{self, Answer, Client},
    log::{Level, Log, fields},
    message::{HostToPlugin, InterruptRequest, PluginToHost, QueryRequest},
};
use jp_review_api::{DelegationStarted, Started};
use tokio::{
    sync::{Notify, oneshot},
    task::{self, JoinSet},
    time,
};

use self::automated::AutomationHandle;
use crate::{
    api::{self, ApiError, Reply, Workspace},
    automation::Reason,
    delegate,
    id::ReviewId,
    store::Actor,
    submit::{self, Ending, Request, Run},
    view,
};

mod automated;

/// How long starting a pass waits for the host to create the conversation a
/// review's first pass runs in.
///
/// The host creates it before anything that can take long, so this only runs
/// out on a host that has stopped answering; the pass goes on regardless.
const CREATED: Duration = Duration::from_secs(30);

/// Why a pass is refused once the server is shutting down.
const SHUTTING_DOWN: &str =
    "The server is shutting down, and starts no more passes or delegated reviews.";

/// The passes this server runs, by review.
pub(crate) struct Passes {
    client: Client,
    flights: Mutex<Flights>,
    tasks: Mutex<JoinSet<()>>,

    /// Notified whenever a run finishes or this server stops driving an
    /// automated review.
    landings: Notify,
}

/// Active runs, driven automated reviews, and server shutdown state.
#[derive(Default)]
struct Flights {
    running: HashMap<ReviewId, Flight>,

    /// Automated reviews currently driven by this server.
    driving: HashMap<ReviewId, AutomationHandle>,

    /// Set when the server shuts down: a pass is refused from then on, and one
    /// whose conversation the host names after that is stopped at once.
    stopping: bool,
}

/// A pass or delegated review this server runs.
#[derive(Debug, Clone)]
struct Flight {
    run: Run,

    /// The conversation its turn runs in, once the host has named it.
    conversation: Option<String>,

    /// Whether its turn is to be stopped, as soon as its conversation is known.
    stop: bool,

    /// Automated review number that started this run, if any.
    automation: Option<u32>,
}

/// A run recorded, the review's `.pass` lock held, and its query built.
struct Opened {
    run: Run,
    conversation: Option<String>,
    query: QueryRequest,
    lock: File,

    /// Automated review number that started this run, if any.
    automation: Option<u32>,
}

/// A run whose turn the host was asked for, which a task waits on.
struct Asked {
    workspace: Arc<Workspace>,
    id: ReviewId,
    run: Run,

    /// The correlation id of the pass's `query`.
    query: String,

    /// The conversation the host creates, when the pass starts one.
    created: Option<Answer>,
    ended: Answer,

    /// The review's `.pass` lock, held until the pass's outcome is recorded.
    lock: File,
}

/// Target named by a stop request: a pass, delegated review, or automated
/// review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Run(Run),
    Automation(u32),
}

impl Target {
    /// Capitalized display name for this target (e.g. `Pass 2` or `Automated
    /// review 1`).
    pub(crate) fn name(self) -> String {
        match self {
            Self::Run(run) => run.name(),
            Self::Automation(number) => format!("Automated review {number}"),
        }
    }
}

/// Outcome of matching a stop request against the server's active work for a
/// review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    /// Interrupt this active run and end any driven automated review once it
    /// finishes.
    Stopping(Run),

    /// End this waiting automated review immediately.
    Ending(u32),

    /// `running` is active while the request named `asked`, so nothing was
    /// stopped.
    Other { running: Target, asked: Target },

    /// This server runs no pass, delegated review, or automated review for the
    /// review.
    None,
}

/// Match stop target `asked` (or whichever work is active when `None`) against
/// the server's active run `flying` and driven automated review `driving`.
///
/// Stopping an automated review interrupts the active run only if that
/// automated review started it.
fn resolve_stop(
    flying: Option<(Run, Option<u32>)>,
    driving: Option<u32>,
    asked: Option<Target>,
) -> Stop {
    let run = flying.map(|(run, _)| run);
    let running = run.map(Target::Run).or(driving.map(Target::Automation));
    let Some(running) = running else {
        return Stop::None;
    };

    match (asked, run) {
        (None, Some(run)) => Stop::Stopping(run),
        (Some(Target::Run(asked)), Some(run)) if asked == run => Stop::Stopping(run),
        (Some(Target::Automation(asked)), _) if driving == Some(asked) => flying
            .filter(|(_, started)| *started == Some(asked))
            .map_or(Stop::Ending(asked), |(run, _)| Stop::Stopping(run)),
        (None, None) => driving.map_or(Stop::None, Stop::Ending),
        (Some(asked), _) => Stop::Other { running, asked },
    }
}

impl Passes {
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            flights: Mutex::default(),
            tasks: Mutex::default(),
            landings: Notify::new(),
        }
    }

    /// The pass or delegated review this server runs for the review `id`, if it
    /// runs one.
    pub(crate) fn running(&self, id: ReviewId) -> Option<Run> {
        lock(&self.flights)
            .running
            .get(&id)
            .map(|flight| flight.run)
    }

    /// Run the pass `request` asks for under `workspace`'s configuration:
    /// record it, ask the host for its turn, and leave a task waiting for the
    /// turn to end.
    ///
    /// Returns once the turn has started: once the host has created the
    /// conversation for a pass that starts one, and once the host has the
    /// request otherwise.
    /// Refused once the server is shutting down.
    pub(crate) async fn start(
        self: &Arc<Self>,
        workspace: Arc<Workspace>,
        request: Request,
    ) -> Result<Reply, ApiError> {
        let id = request.id;
        let opening = move |workspace: &Workspace, query| open(workspace, &request, query);

        self.launch(workspace, id, opening).await
    }

    /// Run the delegated review `request` asks for on the review `id`, the way
    /// [`Passes::start`] runs a pass.
    pub(crate) async fn delegate(
        self: &Arc<Self>,
        workspace: Arc<Workspace>,
        id: ReviewId,
        request: delegate::Request,
    ) -> Result<Reply, ApiError> {
        let opening =
            move |workspace: &Workspace, query| open_delegation(workspace, id, &request, query);

        self.launch(workspace, id, opening).await
    }

    /// Record a run with `opening`, ask the host for its turn, and leave a task
    /// waiting for the turn to end; returns once the turn has started.
    async fn launch(
        self: &Arc<Self>,
        workspace: Arc<Workspace>,
        id: ReviewId,
        opening: impl FnOnce(&Workspace, String) -> Result<Opened, ApiError> + Send + 'static,
    ) -> Result<Reply, ApiError> {
        if lock(&self.flights).stopping {
            return Err(shutting_down());
        }

        let query = self.client.next_id();
        let recording = Arc::clone(&workspace);
        let opened = blocking(move || opening(&recording, query)).await?;
        let run = opened.run;
        if let Err(refused) = self.register(id, &opened) {
            // The run is recorded, and its query is never sent.
            let ending = Ending::failed(refused.message.clone());
            self.land(&workspace, id, run, ending, opened.lock).await;
            return Err(refused);
        }

        let asked = match self.ask(&opened.query) {
            Ok((created, ended)) => Asked {
                workspace: Arc::clone(&workspace),
                id,
                run,
                query: opened.query.id.clone().unwrap_or_default(),
                created,
                ended,
                lock: opened.lock,
            },
            Err(error) => {
                let ending = Ending::lost(error.to_string());
                self.land(&workspace, id, run, ending, opened.lock).await;
                return Err(ApiError::from(format!(
                    "{} of {id} failed: {error}",
                    run.name()
                )));
            }
        };

        let starting = self.spawn(asked);
        if let Ok(Ok(Err(error))) = time::timeout(CREATED, starting).await {
            return Err(ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("{} of {id} failed: {error}", run.name()),
            ));
        }

        started(&workspace, id, run).await
    }

    /// Stop the active run or automated review for `id` matching `asked`, or
    /// whichever is active when `asked` is `None` ([`resolve_stop`]).
    ///
    /// A run whose conversation is not yet known is interrupted as soon as the
    /// host reports it.
    /// An automated review asked to end is recorded as `cancelled` once any
    /// in-flight run finishes.
    pub(crate) fn stop(&self, id: ReviewId, asked: Option<Target>) -> Result<Stop, ApiError> {
        let mut flights = lock(&self.flights);
        let flying = flights
            .running
            .get(&id)
            .map(|flight| (flight.run, flight.automation));
        let driving = flights.driving.get(&id).map(AutomationHandle::number);
        let found = resolve_stop(flying, driving, asked);

        if matches!(found, Stop::Stopping(_) | Stop::Ending(_))
            && let Some(driven) = flights.driving.get(&id)
        {
            driven.cancel(Reason::Cancelled);
        }
        if matches!(found, Stop::Stopping(_))
            && let Some(flight) = flights.running.get_mut(&id)
        {
            self.halt(flight)
                .map_err(|error| ApiError::from(error.to_string()))?;
        }

        Ok(found)
    }

    /// Interrupt `flight` immediately if its conversation is known, or mark it
    /// to be interrupted once the host reports the conversation.
    fn halt(&self, flight: &mut Flight) -> Result<(), client::Error> {
        flight.stop = true;
        match &flight.conversation {
            Some(conversation) => self.interrupt(conversation),
            None => Ok(()),
        }
    }

    /// Stop all active runs, mark all driven automated reviews as
    /// `interrupted`, and reject new starts.
    pub(crate) fn stop_all(&self) {
        let conversations: Vec<String> = {
            let mut flights = lock(&self.flights);
            flights.stopping = true;
            for driven in flights.driving.values() {
                driven.cancel(Reason::Interrupted);
            }
            flights
                .running
                .values_mut()
                .filter_map(|flight| {
                    flight.stop = true;
                    flight.conversation.clone()
                })
                .collect()
        };
        if !conversations.is_empty() {
            self.client
                .log(Level::INFO, "Stopping the passes this server runs.");
        }

        for conversation in conversations {
            self.stop_turn(&conversation);
        }
    }

    /// Wait for all active runs and driven automated reviews to finish and
    /// record their final state.
    pub(crate) async fn wait(&self) {
        // An automated review task may spawn a run task while earlier tasks are
        // draining, so loop until the task set is empty.
        loop {
            let mut tasks = std::mem::take(&mut *lock(&self.tasks));
            if tasks.is_empty() {
                return;
            }
            while tasks.join_next().await.is_some() {}
        }
    }

    /// Wait until this server has no active pass or delegated review for `id`.
    async fn wait_for_run_end(&self, id: ReviewId) {
        self.wait_until(|flights| !flights.running.contains_key(&id))
            .await;
    }

    /// Wait until `predicate` holds on `Flights`, rechecking whenever a run
    /// finishes or an automated review ends.
    async fn wait_until(&self, predicate: impl Fn(&Flights) -> bool) {
        loop {
            let landing = self.landings.notified();
            tokio::pin!(landing);
            // Register before checking so a notification between check and
            // await is not missed.
            landing.as_mut().enable();
            if predicate(&lock(&self.flights)) {
                return;
            }
            landing.await;
        }
    }

    /// Register `opened` as active.
    ///
    /// Refused while the server is shutting down, and when the automated review
    /// that started the run was asked to stop while the run was being recorded.
    /// [`Passes::stop`] takes the same lock, so a stop request either finds the
    /// flight registered here and interrupts it, or is found here before the
    /// query of the run is sent.
    ///
    /// If an automated review is driven for `id` and did not start this run,
    /// wakes its driving task, which finds the automated review ended.
    fn register(&self, id: ReviewId, opened: &Opened) -> Result<(), ApiError> {
        let mut flights = lock(&self.flights);
        if flights.stopping {
            return Err(shutting_down());
        }
        if let Some(driven) = flights.driving.get(&id) {
            if opened.automation != Some(driven.number()) {
                driven.cancel(Reason::TakenOver);
            } else if driven.cancelled() {
                return Err(ApiError::conflict(format!(
                    "Automated review {} of {id} was stopped before {} started.",
                    driven.number(),
                    opened.run.name().to_lowercase()
                )));
            }
        }

        flights.running.insert(id, Flight {
            run: opened.run,
            conversation: opened.conversation.clone(),
            stop: false,
            automation: opened.automation,
        });

        Ok(())
    }

    /// Send the pass's query, waiting for its answers: the conversation the
    /// host creates, when the pass starts one, and the end of the turn.
    fn ask(&self, query: &QueryRequest) -> Result<(Option<Answer>, Answer), client::Error> {
        let message = PluginToHost::Query(query.clone());
        if query.new {
            let [created, ended] = self.client.send_expecting(&message)?;
            return Ok((Some(created), ended));
        }

        let [ended] = self.client.send_expecting(&message)?;
        Ok((None, ended))
    }

    /// Leave a task waiting for the turn of `asked` to end, returning what it
    /// says once the turn has started, or why it didn't.
    fn spawn(self: &Arc<Self>, asked: Asked) -> oneshot::Receiver<Result<(), String>> {
        let (started, starting) = oneshot::channel();
        let passes = Arc::clone(self);
        let mut tasks = lock(&self.tasks);
        // Reaped as new ones start, so a server that runs for days doesn't keep
        // what every pass's task returned.
        while tasks.try_join_next().is_some() {}
        tasks.spawn(async move { passes.fly(asked, started).await });

        starting
    }

    /// Wait for the turn of `asked` to end, recording the conversation the host
    /// creates for it on the way, and record how it ended.
    async fn fly(&self, asked: Asked, started: oneshot::Sender<Result<(), String>>) {
        let Asked {
            workspace,
            id,
            run,
            query,
            created,
            ended,
            lock,
        } = asked;

        let ending = match self.created(&workspace, id, run, &query, created).await {
            Ok(()) => {
                drop(started.send(Ok(())));
                ending(ended.wait(None).await)
            }
            Err(ending) => {
                drop(started.send(Err(ending.error.clone().unwrap_or_default())));
                ending
            }
        };

        self.land(&workspace, id, run, ending, lock).await;
    }

    /// Wait for the conversation the host creates for a run that starts one,
    /// and record it; the turn's ending when the host refused the run instead.
    async fn created(
        &self,
        workspace: &Arc<Workspace>,
        id: ReviewId,
        run: Run,
        query: &str,
        created: Option<Answer>,
    ) -> Result<(), Ending> {
        let Some(created) = created else {
            return Ok(());
        };
        let conversation = match created.wait(None).await {
            Ok(HostToPlugin::Created(created)) => created.conversation,
            answer => {
                // A host that refused the query answers once, so the turn's end
                // won't come.
                self.client.forget(query);
                return Err(ending(answer));
            }
        };

        let recording = Arc::clone(workspace);
        let named = conversation.clone();
        let recorded = blocking(move || {
            Ok(recording.store.update(id, Actor::Run, |review, _| {
                run.created(review, &named);
                Ok::<_, String>(())
            })?)
        })
        .await;
        if let Err(error) = recorded {
            self.client.log_with(
                Level::WARN,
                "Failed to record the conversation of a run; the tool calls from it are refused.",
                fields([
                    ("review", id.to_string().into()),
                    ("run", run.name().into()),
                    ("error", error.message.into()),
                ]),
            );
        }
        self.named(id, run, &conversation);

        Ok(())
    }

    /// Note the conversation the turn of `run` runs in, and stop the turn when
    /// that was asked for before it was known.
    fn named(&self, id: ReviewId, run: Run, conversation: &str) {
        let stop = {
            let mut flights = lock(&self.flights);
            let stopping = flights.stopping;
            let Some(flight) = flights
                .running
                .get_mut(&id)
                .filter(|flight| flight.run == run)
            else {
                return;
            };
            flight.conversation = Some(conversation.to_owned());
            flight.stop || stopping
        };

        if stop {
            self.stop_turn(conversation);
        }
    }

    /// Ask the host to stop the turn running in `conversation`, logging a
    /// request that can't be sent.
    fn stop_turn(&self, conversation: &str) {
        if let Err(error) = self.interrupt(conversation) {
            self.client.log_with(
                Level::WARN,
                "Failed to stop a pass.",
                fields([
                    ("conversation", conversation.into()),
                    ("error", error.to_string().into()),
                ]),
            );
        }
    }

    /// Record the outcome of `run`, after snapshotting the working tree for a
    /// pass, and release the review's `.pass` lock.
    async fn land(
        &self,
        workspace: &Arc<Workspace>,
        id: ReviewId,
        run: Run,
        ending: Ending,
        held: File,
    ) {
        let outcome = ending.outcome;
        let recording = Arc::clone(workspace);
        let recorded = blocking(move || {
            let ctx = recording.context();
            Ok(match run {
                Run::Pass(number) => submit::finish(&ctx, id, number, ending),
                Run::Delegation(number) => delegate::finish(&ctx, id, number, ending),
            }?)
        })
        .await;

        // Release the `.pass` lock only after persisting the outcome so a
        // subsequent run cannot start before this one's outcome is recorded.
        lock(&self.flights).running.remove(&id);
        drop(held);
        self.landings.notify_waiters();

        let mut logged = fields([
            ("review", id.to_string().into()),
            ("run", run.name().into()),
        ]);
        match recorded {
            Ok(_) => {
                logged.insert("outcome".to_owned(), outcome.to_string().into());
                self.client.log_with(Level::INFO, "A run ended.", logged);
            }
            Err(error) => {
                logged.insert("error".to_owned(), error.message.into());
                self.client
                    .log_with(Level::WARN, "Failed to record how a run ended.", logged);
            }
        }
    }

    fn interrupt(&self, conversation: &str) -> Result<(), client::Error> {
        self.client
            .send(&PluginToHost::Interrupt(InterruptRequest::stop(
                conversation.to_owned(),
            )))
    }
}

/// The refusal of a pass submitted while the server shuts down.
fn shutting_down() -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, SHUTTING_DOWN)
}

/// The run `run` of the review `id`, as recorded.
async fn started(workspace: &Arc<Workspace>, id: ReviewId, run: Run) -> Result<Reply, ApiError> {
    let reading = Arc::clone(workspace);
    blocking(move || {
        let review = reading.store.peek(id)?;
        let missing = || ApiError::from(format!("{id} has no {}.", run.name().to_lowercase()));
        match run {
            Run::Pass(number) => {
                let pass = review.passes.get(number).ok_or_else(missing)?;
                Reply::new(StatusCode::ACCEPTED, &Started {
                    review: id.to_string(),
                    pass: view::pass(pass),
                })
            }
            Run::Delegation(number) => {
                let delegation = review.delegations.get(number).ok_or_else(missing)?;
                Reply::new(StatusCode::ACCEPTED, &DelegationStarted {
                    review: id.to_string(),
                    delegation: view::delegation(delegation),
                })
            }
        }
    })
    .await
}

/// Take the review's `.pass` lock, record the pass `request` asks for, and
/// build the query, carrying the correlation id `query`, that asks the host for
/// its turn.
///
/// A pass recorded and refused a message records its failure and fails.
fn open(workspace: &Workspace, request: &Request, query: String) -> Result<Opened, ApiError> {
    let ctx = workspace.context();
    let id = request.id;
    api::exists(&ctx.store, id)?;
    let lock = ctx
        .store
        .lock_pass(id)?
        .ok_or_else(|| ApiError::conflict(submit::held(id)))?;
    let (number, review) = submit::start(&ctx, request)?;
    let conversation = review
        .passes
        .get(number)
        .and_then(|pass| pass.conversation.clone());

    let content = match submit::message(&ctx, id, &review, number) {
        Ok(content) => content,
        Err(error) => {
            submit::finish(&ctx, id, number, Ending::failed(error.clone()))?;
            return Err(error.into());
        }
    };

    Ok(Opened {
        run: Run::Pass(number),
        conversation: conversation.clone(),
        query: submit::query(
            &ctx,
            request,
            &review,
            conversation.as_deref(),
            query,
            content,
        ),
        lock,
        automation: request.round.map(|round| round.automation),
    })
}

/// Take the review's `.pass` lock, record the delegated review `request` asks
/// for on the review `id`, and build the query, carrying the correlation id
/// `query`, that asks the host for its turn.
///
/// The profile is the configured one `request` names: a request naming
/// configurations would run whatever any caller reaching the port asked for.
fn open_delegation(
    workspace: &Workspace,
    id: ReviewId,
    request: &delegate::Request,
    query: String,
) -> Result<Opened, ApiError> {
    let ctx = workspace.context();
    api::exists(&ctx.store, id)?;
    let (name, profile) = ctx
        .options
        .profile(request.profile.as_deref())
        .map_err(ApiError::invalid)?;
    let lock = ctx
        .store
        .lock_pass(id)?
        .ok_or_else(|| ApiError::conflict(submit::held(id)))?;
    let (number, review) =
        delegate::start(&ctx, id, &name, request.message.clone(), request.round)?;
    let content = match delegate::message(&ctx, id, &review, number) {
        Ok(content) => content,
        Err(error) => {
            delegate::finish(&ctx, id, number, Ending::failed(error.clone()))?;
            return Err(error.into());
        }
    };
    let query = delegate::query(&ctx, id, &review, number, profile, query, content);

    Ok(Opened {
        run: Run::Delegation(number),
        conversation: (!query.new).then(|| query.conversation.clone()),
        query,
        lock,
        automation: request.round.map(|round| round.automation),
    })
}

/// How the turn ended, by the host's last answer to its query.
fn ending(answer: Result<HostToPlugin, client::Error>) -> Ending {
    match answer {
        Ok(HostToPlugin::QueryComplete(done)) => Ending::of(done),
        Ok(HostToPlugin::Error(error)) => Ending::failed(error.message),
        Ok(other) => Ending::failed(format!("unexpected answer to a pass's query: {other:?}")),
        Err(error) => Ending::lost(error.to_string()),
    }
}

/// Run `operation`, which reads or writes the store, on a thread that may
/// block.
pub(crate) async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    task::spawn_blocking(operation)
        .await
        .map_err(|error| ApiError::from(format!("The request failed: {error}")))?
}

/// Lock `mutex`, recovering the inner value if a previous holder panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "running_tests.rs"]
mod tests;
