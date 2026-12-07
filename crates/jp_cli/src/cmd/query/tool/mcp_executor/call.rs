//! One logical tool call, from submission to the response the Host records.
//!
//! A [`CallSlot`] is what the router delivers a call's interactions to, and a
//! [`ToolExecutor`] is how the coordinator drives it: each step parks the call
//! on the next [`Phase`] the service is waiting on, and acknowledgement drains
//! it to its MCP response.

use std::{
    mem,
    sync::{
        Arc, Mutex as SyncMutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use indexmap::IndexMap;
use jp_config::conversation::tool::{RunMode, ToolConfigWithDefaults};
use jp_conversation::event::{InquirySource, ToolCallRequest, ToolCallResponse};
use jp_llm::query::ToolExecution;
use jp_mcp::{
    CallToolResult,
    server::{
        StderrSink,
        result::from_mcp,
        service::{
            Admission, HostReply, HostRequest, InputAnswer, Interaction, InvocationId, Recorded,
            Recording, ReleaseDecision, Service,
        },
    },
};
use jp_tool::{ContentBlock, InputRequest, Question, QuestionId, ToolResult};
use rmcp::{
    Peer, ServiceError as McpCallError,
    model::{CallToolRequestParams, Meta},
    service::RoleClient,
};
use serde_json::{Map, Value};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use super::{CORRELATION_KEY, HostCallKey, locked};
use crate::cmd::query::tool::executor::{
    Executor, ExecutorError, ExecutorResult, FanOutCall, PermissionInfo, Review, response,
};

/// How long an announced agent call may take to reach the endpoint.
///
/// The announcement and the MCP request travel on independent transports, so
/// either can arrive first; this bounds the wait for the one that is late.
const AGENT_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// How many interactions the router can hand a call before it takes them.
///
/// The service asks for one reply at a time, so the queue stays short; this
/// only keeps the router from waiting on a call that is busy.
const INTERACTION_BUFFER: usize = 8;

pub(super) type Reply<T> = oneshot::Sender<HostReply<T>>;

/// Everything the Host keeps for one logical tool call.
pub(super) struct CallSlot {
    /// The correlation key the service echoes back on every interaction.
    pub(super) key: HostCallKey,

    /// The call as the assistant requested it.
    /// Argument edits do not change it.
    ///
    /// For an operation of a fanned-out call this is the whole call, envelope
    /// included, which is what the service echoes back on every interaction.
    pub(super) request: ToolCallRequest,

    /// Which operation of a fanned-out call this slot runs, or `None` for an
    /// ordinary call and for the fanned-out call itself.
    pub(super) op: Option<usize>,

    /// For an operation, the slot of the call it belongs to, which owns the MCP
    /// request.
    parent: Option<Arc<CallSlot>>,

    /// For a fanned-out call, whether its MCP request has been submitted.
    ///
    /// Every operation's first `prepare` asks for it; only the first submits.
    submitted: AtomicBool,

    /// For a fanned-out call JP submitted, cancelled once its MCP request
    /// returns, so an operation still waiting for its first interaction stops
    /// waiting.
    done: CancellationToken,

    /// For an operation, how it ended, once it has.
    ///
    /// A settled operation is never prepared again: a restart re-prepares only
    /// the operations that were still running.
    settled: SyncMutex<Option<ToolCallResponse>>,

    /// Where the router forwards this call's interactions.
    pub(super) sender: mpsc::Sender<HostRequest>,

    /// The service's own name for this call, learned from its first
    /// interaction.
    ///
    /// Set once and kept for the life of the call, including across a restart:
    /// pausing and resuming an invocation needs the name the service already
    /// knows it by.
    pub(super) invocation: SyncMutex<Option<InvocationId>>,

    /// Whether this call is between a paused attempt and its replacement.
    ///
    /// Set by [`Executor::pause_for_restart`] and cleared by the `prepare` that
    /// follows, so that `prepare` reuses the invocation instead of rejecting a
    /// second submission, and the cancellation that ends the paused attempt
    /// does not tear the service-side call down.
    pub(super) restarting: AtomicBool,

    /// Whether this call's attempt was stopped so the Host can answer it with
    /// the response it records instead.
    ///
    /// Set by [`Executor::hold_for_response`] and cleared by the
    /// acknowledgement that delivers that response.
    /// While set, the cancellation that ends the attempt leaves the
    /// service-side call open.
    held: AtomicBool,

    /// Where to show this tool's stderr, for the length of one attempt.
    ///
    /// Set when an attempt starts and cleared when it ends, so a display that
    /// has moved on is never written to by whatever runs next under this
    /// invocation.
    /// `None` whenever no attempt is in flight, or when nothing is watching
    /// this one.
    pub(super) stderr: SyncMutex<Option<StderrSink>>,

    /// The call's protocol phase and the Host reply it is parked on.
    ///
    /// Held for the whole of every operation that advances the call, including
    /// across the await on the service, so two operations on one call are
    /// serialised rather than interleaved.
    /// Ordering is not left to that serialisation: [`Phase`] is what makes an
    /// operation arriving out of turn an [`ExecutorError::OutOfOrder`] instead
    /// of a silently wrong reply.
    ///
    /// The cost is that acknowledging a call while it is still executing waits
    /// for the execution attempt to finish.
    /// The coordinator never does that, because it acknowledges only after the
    /// conversation has the response.
    pub(super) state: Mutex<PendingCall>,
}

/// The Host's handle on a fanned-out call as a whole.
pub(super) struct FanOutHandle {
    pub(super) slot: Arc<CallSlot>,
}

impl FanOutCall for FanOutHandle {
    async fn recorded(&self) -> Result<ToolCallResponse, ExecutorError> {
        let mut state = self.slot.state.lock().await;
        match state.next().await? {
            Received::Interaction(interaction) => match *interaction {
                Interaction::Record { recording, reply } => {
                    state.phase = Phase::Record(reply);
                    Ok(response(&self.slot.request.id, &recording.result))
                }
                _ => Err(ExecutorError::UnexpectedInteraction { phase: "folding" }),
            },
            // Returned without asking to be recorded, which the service does
            // only for a call it could not start.
            Received::Finished(result) => Ok(response(&self.slot.request.id, &result)),
        }
    }
}

impl CallSlot {
    /// A slot for `request`, whose MCP request is submitted under `execution`.
    ///
    /// For one operation of a fanned-out call, `op` is its position and
    /// `parent` the slot of the call it belongs to; both are `None` otherwise.
    pub(super) fn new(
        request: ToolCallRequest,
        op: Option<usize>,
        parent: Option<Arc<CallSlot>>,
        execution: ToolExecution,
        service: Arc<Service>,
    ) -> Arc<Self> {
        let (sender, receiver) = mpsc::channel(INTERACTION_BUFFER);
        let parent_done = parent.as_ref().map(|parent| parent.done.clone());
        Arc::new(Self {
            key: HostCallKey::for_execution(execution, &request.id),
            request,
            op,
            parent,
            submitted: AtomicBool::new(false),
            done: CancellationToken::new(),
            settled: SyncMutex::new(None),
            sender,
            invocation: SyncMutex::new(None),
            restarting: AtomicBool::new(false),
            held: AtomicBool::new(false),
            stderr: SyncMutex::new(None),
            state: Mutex::new(PendingCall {
                receiver,
                task: None,
                phase: Phase::Idle,
                released: false,
                execution,
                service,
                invocation: None,
                parent_done,
            }),
        })
    }

    /// Submit the fanned-out call's MCP request, once for all its operations.
    ///
    /// Nothing to do when an agent submits its own calls.
    async fn submit(&self, peer: &Peer<RoleClient>) {
        if self.submitted.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut state = self.state.lock().await;
        if state.execution != ToolExecution::Caller {
            return;
        }
        let mut params = CallToolRequestParams::new(self.request.name.clone());
        params.arguments = Some(self.request.arguments.clone());
        params.meta = Some(Meta(Map::from_iter([(
            CORRELATION_KEY.into(),
            self.key.0.clone().into(),
        )])));
        let peer = peer.clone();
        let done = self.done.clone();
        state.task = Some(tokio::spawn(async move {
            let result = peer.call_tool(params).await;
            done.cancel();
            result
        }));
    }

    /// Take an operation's settlement: remember how it ended and let the
    /// service move on.
    fn take_settlement(
        &self,
        state: &mut PendingCall,
        settlement: &Recording,
        reply: Reply<()>,
    ) -> ToolCallResponse {
        let settled = response(&self.request.id, &settlement.result);
        *locked(&self.settled) = Some(settled.clone());
        state.phase = Phase::Finished;
        drop(reply.send(Ok(())));
        settled
    }

    /// Resolve an operation of a fanned-out call with what the Host settled on,
    /// without waiting for the call to be recorded.
    ///
    /// Its call is recorded once every operation is resolved, so an operation
    /// cannot wait for that the way an ordinary call waits for acknowledgement.
    async fn settle(&self, review: &Review) -> Result<(), ExecutorError> {
        let mut state = self.state.lock().await;
        if locked(&self.settled).is_some() {
            return Ok(());
        }
        let invocation = *locked(&self.invocation);
        if self.held.swap(false, Ordering::AcqRel)
            && let Some(id) = invocation
        {
            // The attempt already stopped; the Host's result stands in for it,
            // and no settlement follows.
            state.phase = Phase::Finished;
            *locked(&self.settled) = Some(review.response.clone());
            // `false` means the operation finished on its own first, which
            // its settlement then reports.
            let _ = state.service.complete_call(id, approved(None, review));
            return Ok(());
        }
        match mem::replace(&mut state.phase, Phase::Finished) {
            // Not named yet, even if an attempt already gave up waiting: the
            // service still starts this operation and waits on its first
            // barrier, which is answered below. The caller submitted its
            // call's MCP request first, so that barrier comes.
            Phase::Idle | Phase::Finished if state.invocation.is_none() => {}
            // Nothing outstanding: a failed attempt already ended the
            // operation.
            Phase::Idle | Phase::Finished | Phase::Record(_) => return Ok(()),
            Phase::Admission(reply) => drop(reply.send(Ok(Admission::Complete {
                result: approved(None, review),
            }))),
            Phase::Release(reply) => drop(reply.send(Ok(ReleaseDecision::Complete {
                result: approved(None, review),
            }))),
            Phase::Input { reply, .. } => drop(reply.send(Ok(InputAnswer::Complete {
                result: approved(None, review),
            }))),
            Phase::Review { offered, reply } => {
                drop(reply.send(Ok(approved(Some(offered), review))));
            }
        }
        // Whatever the operation asks next is answered with the Host's result,
        // until the service settles it.
        loop {
            match state.next().await? {
                Received::Interaction(interaction) => match *interaction {
                    Interaction::RenderArguments { reply } => drop(reply.send(Ok(false))),
                    Interaction::Prepare { reply, .. } => {
                        drop(reply.send(Ok(Admission::Complete {
                            result: approved(None, review),
                        })));
                    }
                    Interaction::Release { reply, .. } => {
                        drop(reply.send(Ok(ReleaseDecision::Complete {
                            result: approved(None, review),
                        })));
                    }
                    Interaction::Input { reply, .. } => {
                        drop(reply.send(Ok(InputAnswer::Complete {
                            result: approved(None, review),
                        })));
                    }
                    Interaction::Review { result, reply, .. } => {
                        drop(reply.send(Ok(approved(Some(result), review))));
                    }
                    Interaction::Settled { settlement, reply } => {
                        self.take_settlement(&mut state, &settlement, reply);
                        return Ok(());
                    }
                    Interaction::Record { .. } => {
                        return Err(ExecutorError::UnexpectedInteraction { phase: "settling" });
                    }
                },
                Received::Finished(_) => return Ok(()),
            }
        }
    }
}

/// The Host reply a call is currently parked on.
///
/// Exactly one is outstanding at a time: the service asks for the next thing
/// only once the previous reply reaches it.
pub(super) enum Phase {
    /// Created, but the MCP call has not been submitted.
    Idle,

    /// Submitted; the Host owes an admission decision.
    Admission(Reply<Admission>),

    /// Admitted; the Host owes execution release.
    Release(Reply<ReleaseDecision>),

    /// A tool asked for input; the Host owes an answer.
    Input {
        id: QuestionId,
        reply: Reply<InputAnswer>,
    },

    /// A result is waiting for the Host to approve or replace its content.
    ///
    /// `offered` is what the service produced.
    /// A Host that does not edit gets this value back, so resources,
    /// annotations, structured content, and error details survive a review that
    /// changed nothing.
    Review {
        offered: ToolResult,
        reply: Reply<ToolResult>,
    },

    /// Content is waiting for the Host to confirm it recorded it.
    Record(Reply<Recorded>),

    /// The MCP call returned; nothing is outstanding.
    Finished,
}

impl Phase {
    /// How this phase reads in a protocol diagnostic.
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Idle => "not yet submitted",
            Self::Admission(_) => "awaiting admission",
            Self::Release(_) => "awaiting release",
            Self::Input { .. } => "awaiting input",
            Self::Review { .. } => "awaiting result review",
            Self::Record(_) => "awaiting recording",
            Self::Finished => "finished",
        }
    }
}

pub(super) struct PendingCall {
    receiver: mpsc::Receiver<HostRequest>,

    /// The MCP request JP submitted, when JP is the one submitting.
    /// `None` for a call an agent submits: the request is already in flight
    /// somewhere JP cannot await.
    task: Option<JoinHandle<Result<CallToolResult, McpCallError>>>,

    pub(super) phase: Phase,

    /// Whether the service has been told to run the tool.
    ///
    /// A failure before that means nothing ran; after it, the tool may have.
    released: bool,

    /// Who submits this call's MCP request, fixed when the call was created.
    execution: ToolExecution,

    /// Reached to observe cancellation of an agent-submitted call, which has no
    /// task to select on.
    service: Arc<Service>,

    /// The service's name for this call, once an interaction has carried it.
    invocation: Option<InvocationId>,

    /// For an operation of a fanned-out call, cancelled once the call's MCP
    /// request returns.
    ///
    /// An operation holds no request of its own to wait on, so this is what
    /// ends a wait for an operation the service will never start.
    parent_done: Option<CancellationToken>,
}

impl PendingCall {
    /// Whether somebody other than JP holds this call's MCP request, and so
    /// receives its response.
    fn submitted_elsewhere(&self) -> bool {
        matches!(self.execution, ToolExecution::Agent { .. })
    }

    /// Whether this is an operation of a fanned-out call.
    fn is_operation(&self) -> bool {
        self.parent_done.is_some()
    }
}

enum Received {
    Interaction(Box<Interaction>),

    /// The MCP call returned its final result.
    Finished(ToolResult),
}

impl PendingCall {
    /// Wait for the next Host interaction the service still cares about, or for
    /// the MCP call to return.
    ///
    /// An interaction the service has abandoned is skipped rather than
    /// answered: after a restart its reply channel is already closed, and
    /// replying would report a protocol error for a barrier nobody is waiting
    /// on.
    async fn next(&mut self) -> Result<Received, ExecutorError> {
        loop {
            let received = self.receive().await?;
            if matches!(&received, Received::Interaction(interaction) if interaction.is_expired()) {
                continue;
            }
            return Ok(received);
        }
    }

    /// Take the next thing to happen to this call, whoever submitted it.
    async fn receive(&mut self) -> Result<Received, ExecutorError> {
        // An operation's MCP request belongs to its call, so an operation
        // waits the way a call an agent submitted does: on its interactions
        // alone.
        if self.is_operation() || matches!(self.execution, ToolExecution::Agent { .. }) {
            return self.receive_agent().await;
        }
        let task = self.task.as_mut().ok_or(ExecutorError::HostDisconnected)?;
        tokio::select! {
            request = self.receiver.recv() => {
                let request = request.ok_or(ExecutorError::HostDisconnected)?;
                self.invocation = Some(request.call.id);
                Ok(Received::Interaction(Box::new(request.interaction)))
            }
            result = task => {
                self.task = None;
                self.phase = Phase::Finished;
                let result = result?.map_err(ExecutorError::from_mcp_call)?;
                Ok(Received::Finished(
                    from_mcp(result).map_err(ExecutorError::MalformedResult)?,
                ))
            }
        }
    }

    /// Wait on an agent-submitted call, which JP holds no request future for.
    ///
    /// Before the first interaction the call has no service-side name, so the
    /// only thing bounding the wait is the clock: the agent may never submit
    /// what it announced.
    /// Afterwards the service's own cancellation token stands in for the task a
    /// Host-submitted call would have been selecting on.
    async fn receive_agent(&mut self) -> Result<Received, ExecutorError> {
        let request = match self.invocation {
            Some(id) => match self.service.call_cancellation(id) {
                Some(token) => tokio::select! {
                    biased;
                    () = token.cancelled() => Err(ExecutorError::Cancelled),
                    request = self.receiver.recv() => {
                        request.ok_or(ExecutorError::HostDisconnected)
                    }
                },
                // The invocation has left the active set, so nothing further
                // is coming for it.
                None => Err(ExecutorError::Cancelled),
            },
            None => self.first_request().await,
        };

        let request = match request {
            Ok(request) => request,
            Err(error) => {
                self.phase = Phase::Finished;
                return Err(error);
            }
        };
        self.invocation = Some(request.call.id);
        Ok(Received::Interaction(Box::new(request.interaction)))
    }

    /// Wait for the first interaction of a call JP holds no request future for.
    ///
    /// For an operation of a fanned-out call, the call's MCP request returning
    /// also ends the wait: the service will start no operation after that.
    async fn first_request(&mut self) -> Result<HostRequest, ExecutorError> {
        let parent_done = self.parent_done.clone().unwrap_or_default();
        tokio::select! {
            received = timeout(AGENT_CALL_TIMEOUT, self.receiver.recv()) => match received {
                Ok(request) => request.ok_or(ExecutorError::HostDisconnected),
                Err(_) => Err(ExecutorError::ExternalCallTimeout),
            },
            () = parent_done.cancelled(), if self.parent_done.is_some() => {
                Err(ExecutorError::HostDisconnected)
            }
        }
    }
}

/// The result the service should deliver, given what the Host recorded.
///
/// An unedited review returns the result the service offered, so resources,
/// annotations, structured content, and error details survive a review that
/// changed nothing.
/// Anything else is rebuilt from the recorded text, which is all the Host's
/// replacement content amounts to.
pub(super) fn approved(offered: Option<ToolResult>, review: &Review) -> ToolResult {
    match offered {
        Some(offered) if !review.edited => offered,
        _ => ToolResult::from(review.response.result.clone()),
    }
}

/// What the Host tells the service it recorded, given its review.
///
/// An edited review replaces what the service offered, so the caller receives
/// the recorded text rather than the result it would otherwise deliver.
pub(super) fn recorded(review: &Review) -> Recorded {
    if review.edited {
        return Recorded::Replaced(approved(None, review));
    }
    Recorded::Unchanged
}

impl CallSlot {
    /// Release whichever barrier the call is parked on with the Host's final
    /// content, then drain the call to its MCP response.
    pub(super) async fn acknowledge(&self, review: &Review) -> Result<(), ExecutorError> {
        let mut state = self.state.lock().await;
        if self.held.swap(false, Ordering::AcqRel) {
            return self.deliver_held(&mut state, review).await;
        }
        let parked_on_record = matches!(state.phase, Phase::Record(_));
        match mem::replace(&mut state.phase, Phase::Finished) {
            // Nothing is outstanding: the call already delivered its result, or
            // never started because preparation failed.
            Phase::Idle | Phase::Finished => return Ok(()),
            Phase::Admission(reply) => drop(reply.send(Ok(Admission::Complete {
                result: approved(None, review),
            }))),
            Phase::Release(reply) => drop(reply.send(Ok(ReleaseDecision::Complete {
                result: approved(None, review),
            }))),
            Phase::Input { reply, .. } => drop(reply.send(Ok(InputAnswer::Complete {
                result: approved(None, review),
            }))),
            Phase::Review { offered, reply } => {
                drop(reply.send(Ok(approved(Some(offered), review))));
            }
            Phase::Record(reply) => drop(reply.send(Ok(recorded(review)))),
        }
        if parked_on_record && state.submitted_elsewhere() {
            return Ok(());
        }
        self.drain(&mut state, review).await
    }

    /// Hand a held call the content the Host recorded for it.
    ///
    /// The attempt already stopped, so no barrier is outstanding: the service
    /// delivers this content as the call's MCP response.
    async fn deliver_held(
        &self,
        state: &mut PendingCall,
        review: &Review,
    ) -> Result<(), ExecutorError> {
        let Some(id) = *locked(&self.invocation) else {
            return self.deliver_unnamed(state, review).await;
        };
        state.phase = Phase::Finished;
        // `false` means the call finished on its own first; its caller already
        // has that result.
        if !state.service.complete_call(id, approved(None, review)) {
            return Ok(());
        }
        if state.submitted_elsewhere() {
            return Ok(());
        }
        self.drain(state, review).await
    }

    /// Hand a held call the service has not named yet the content the Host
    /// recorded for it.
    ///
    /// Its MCP request is still on its way, so it is answered at its first
    /// barrier, and neither the argument formatter nor the tool runs.
    /// The wait is bounded the way any wait for a call's first interaction is.
    async fn deliver_unnamed(
        &self,
        state: &mut PendingCall,
        review: &Review,
    ) -> Result<(), ExecutorError> {
        // Waiting for the request already failed, so nothing is coming.
        if matches!(state.phase, Phase::Finished) {
            return Ok(());
        }
        // A call JP submits that was settled before it was submitted has no
        // caller waiting on a response.
        if !state.submitted_elsewhere() && state.task.is_none() {
            state.phase = Phase::Finished;
            return Ok(());
        }
        loop {
            let interaction = match state.next().await? {
                Received::Interaction(interaction) => *interaction,
                Received::Finished(_) => return Ok(()),
            };
            match interaction {
                Interaction::RenderArguments { reply } => drop(reply.send(Ok(false))),
                Interaction::Prepare { reply, .. } => {
                    drop(reply.send(Ok(Admission::Complete {
                        result: approved(None, review),
                    })));
                    return self.drain(state, review).await;
                }
                Interaction::Record { reply, .. } => {
                    drop(reply.send(Ok(recorded(review))));
                    if state.submitted_elsewhere() {
                        state.phase = Phase::Finished;
                        return Ok(());
                    }
                    return self.drain(state, review).await;
                }
                _ => {
                    return Err(ExecutorError::UnexpectedInteraction { phase: "recording" });
                }
            }
        }
    }

    /// Answer the service's remaining barriers and check what it delivered.
    ///
    /// A call JP submitted ends at its MCP response, which is checked against
    /// what the Host recorded.
    /// A call an agent submitted has no response to wait for here — it goes to
    /// the agent — so recording is the last barrier and the drain ends there.
    async fn drain(&self, state: &mut PendingCall, review: &Review) -> Result<(), ExecutorError> {
        loop {
            match state.next().await? {
                Received::Interaction(interaction) => match *interaction {
                    // The Host settled this call at an earlier barrier, so the
                    // content it recorded is also what it approves here.
                    Interaction::Review { result, reply, .. } => {
                        drop(reply.send(Ok(approved(Some(result), review))));
                    }
                    Interaction::Record { reply, .. } => {
                        drop(reply.send(Ok(recorded(review))));
                        if state.submitted_elsewhere() {
                            state.phase = Phase::Finished;
                            return Ok(());
                        }
                    }
                    _ => {
                        return Err(ExecutorError::UnexpectedInteraction { phase: "recording" });
                    }
                },
                Received::Finished(delivered) => {
                    let delivered = response(&review.response.id, &delivered);
                    return if delivered.result == review.response.result {
                        Ok(())
                    } else {
                        Err(ExecutorError::DeliveryMismatch)
                    };
                }
            }
        }
    }
}

/// Represents one logical MCP call, including its pending Host interactions.
pub(crate) struct ToolExecutor {
    /// The arguments to execute with, which Host editing may replace.
    arguments: SyncMutex<Map<String, Value>>,
    config: ToolConfigWithDefaults,
    peer: Peer<RoleClient>,
    service: Arc<Service>,
    slot: Arc<CallSlot>,

    /// The argument formatter's description of the call, once the service has
    /// sent one.
    formatted: SyncMutex<Option<String>>,
}

impl ToolExecutor {
    /// An executor driving `slot`, starting from `arguments`.
    ///
    /// `peer` submits the call's MCP request when JP is the one submitting it.
    pub(super) fn new(
        arguments: Map<String, Value>,
        config: ToolConfigWithDefaults,
        peer: Peer<RoleClient>,
        service: Arc<Service>,
        slot: Arc<CallSlot>,
    ) -> Self {
        Self {
            arguments: SyncMutex::new(arguments),
            config,
            peer,
            service,
            slot,
            formatted: SyncMutex::new(None),
        }
    }

    /// Cancel the service-side invocation, if the service has named it yet.
    fn cancel_invocation(&self) {
        if let Some(id) = *locked(&self.slot.invocation) {
            self.service.cancel_call(id);
        }
    }

    /// Report an execution attempt that ended in `error`.
    ///
    /// `released` is whether the service had been told to run the tool when the
    /// attempt failed, which decides whether the tool may have run.
    fn settle_failure(
        &self,
        state: &mut PendingCall,
        error: ExecutorError,
        released: bool,
    ) -> ExecutorResult {
        // A paused call is meant to come back, and a held one waits for the
        // Host's response, so either way its invocation stays alive and the
        // cancellation that ended this attempt is reported without tearing the
        // service-side call down.
        if self.slot.restarting.load(Ordering::Acquire) || self.slot.held.load(Ordering::Acquire) {
            return ExecutorResult::Completed(ToolCallResponse {
                id: self.slot.request.id.clone(),
                result: Err(error.to_string()),
            });
        }
        // Anything else cannot continue, so stop the service-side work rather
        // than leaving it parked on a reply that never arrives.
        self.cancel_invocation();
        state.phase = Phase::Finished;
        if error.is_call_outcome() {
            return ExecutorResult::Completed(ToolCallResponse {
                id: self.slot.request.id.clone(),
                result: Err(error.to_string()),
            });
        }
        if released {
            return ExecutorResult::OutcomeUnknown(error);
        }
        ExecutorResult::Failed(error)
    }

    /// Wait for the next thing the call needs from the Host, and park it there.
    ///
    /// Runs until the service asks for something only the Host can give, or the
    /// MCP call returns.
    /// `render_arguments` answers the service's question whether the
    /// formatter's description is wanted, which it only asks before admission.
    async fn next_step(
        &self,
        state: &mut PendingCall,
        render_arguments: bool,
        cancellation: &CancellationToken,
    ) -> ExecutorResult {
        let id = &self.slot.request.id;
        let attempt = async {
            loop {
                let interaction = match state.next().await? {
                    Received::Interaction(interaction) => *interaction,
                    Received::Finished(result) => {
                        return Ok(ExecutorResult::Completed(response(id, &result)));
                    }
                };
                // Remember the service's name for this call while a reply is in
                // hand: a later restart has to resume this invocation rather
                // than start another.
                if let Some(invocation) = state.invocation {
                    *locked(&self.slot.invocation) = Some(invocation);
                }
                return Ok(match interaction {
                    Interaction::RenderArguments { reply } => {
                        drop(reply.send(Ok(render_arguments)));
                        continue;
                    }
                    Interaction::Prepare {
                        arguments,
                        formatted_arguments,
                        reply,
                        ..
                    } => {
                        *locked(&self.arguments) = arguments;
                        *locked(&self.formatted) = formatted_arguments;
                        state.phase = Phase::Admission(reply);
                        ExecutorResult::AwaitingAdmission
                    }
                    Interaction::Release {
                        arguments,
                        formatted_arguments,
                        reply,
                    } => {
                        *locked(&self.arguments) = arguments;
                        *locked(&self.formatted) = formatted_arguments;
                        state.phase = Phase::Release(reply);
                        ExecutorResult::AwaitingRelease
                    }
                    Interaction::Input {
                        request,
                        supporting,
                        answers,
                        reply,
                    } => {
                        let question = question(request, &supporting);
                        state.phase = Phase::Input {
                            id: question.id.clone(),
                            reply,
                        };
                        ExecutorResult::NeedsInput {
                            source: InquirySource::tool(&self.slot.request.name),
                            question,
                            accumulated_answers: answers,
                        }
                    }
                    Interaction::Review { result, reply, .. } => {
                        let offered = response(id, &result);
                        state.phase = Phase::Review {
                            offered: result,
                            reply,
                        };
                        ExecutorResult::Completed(offered)
                    }
                    Interaction::Record { recording, reply } => {
                        let response = response(id, &recording.result);
                        state.phase = Phase::Record(reply);
                        ExecutorResult::Completed(response)
                    }
                    // An operation of a fanned-out call ends here instead of
                    // being recorded: it ran, it was settled before running,
                    // or a `stop` policy ruled it out.
                    Interaction::Settled { settlement, reply } => ExecutorResult::Completed(
                        self.slot.take_settlement(state, &settlement, reply),
                    ),
                });
            }
        };
        let result = tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(ExecutorError::Cancelled),
            result = attempt => result,
        };
        let released = state.released;
        result.unwrap_or_else(|error| self.settle_failure(state, error, released))
    }
}

impl Executor for ToolExecutor {
    fn tool_id(&self) -> &str {
        &self.slot.request.id
    }

    fn tool_name(&self) -> &str {
        &self.slot.request.name
    }

    fn op_index(&self) -> Option<usize> {
        self.slot.op
    }

    fn arguments(&self) -> Map<String, Value> {
        locked(&self.arguments).clone()
    }

    fn formatted_arguments(&self) -> Option<String> {
        locked(&self.formatted).clone()
    }

    fn needs_permission(&self) -> bool {
        !matches!(self.config.run(), RunMode::Allow | RunMode::Skip)
    }

    fn permission_info(&self) -> Option<PermissionInfo> {
        let run_mode = self.config.run();
        if matches!(run_mode, RunMode::Allow | RunMode::Skip) {
            return None;
        }
        Some(PermissionInfo {
            tool_id: self.slot.request.id.clone(),
            state_key: Executor::state_key(self),
            tool_name: self.slot.request.name.clone(),
            tool_source: self.config.source().clone(),
            run_mode,
            arguments: Executor::arguments(self).into(),
        })
    }

    fn set_arguments(&self, args: Value) {
        if let Value::Object(arguments) = args {
            *locked(&self.arguments) = arguments;
        }
    }

    fn pause_for_restart(&self) -> bool {
        let Some(id) = *locked(&self.slot.invocation) else {
            // Nothing to pause: the service has not named this call yet, so a
            // restart has to submit it afresh.
            return false;
        };
        // Set before asking, so the cancellation that follows sees a paused
        // call rather than one to tear down.
        self.slot.restarting.store(true, Ordering::Release);
        if self.service.pause_call(id) {
            return true;
        }
        self.slot.restarting.store(false, Ordering::Release);
        false
    }

    fn hold_for_response(&self) -> bool {
        let invocation = *locked(&self.slot.invocation);
        // Set before pausing, so the cancellation that follows sees a held
        // call rather than one to tear down.
        self.slot.held.store(true, Ordering::Release);
        let Some(id) = invocation else {
            // Not named yet: its MCP request is still on its way, as when an
            // agent submits it after JP learned of the call. The
            // acknowledgement answers it at its first barrier.
            return true;
        };
        if self.service.pause_call(id) {
            return true;
        }
        self.slot.held.store(false, Ordering::Release);
        false
    }

    async fn prepare(
        &self,
        render_arguments: bool,
        cancellation: CancellationToken,
    ) -> ExecutorResult {
        let mut state = self.slot.state.lock().await;

        // An operation that settled before a restart keeps its result.
        if let Some(settled) = locked(&self.slot.settled).clone() {
            return ExecutorResult::Completed(settled);
        }

        let restarting = self.slot.restarting.swap(false, Ordering::AcqRel);

        if restarting {
            // The paused attempt left the call parked on a barrier the service
            // has since abandoned. Drop it and ask the service for a fresh
            // preparation cycle on the same invocation.
            state.phase = Phase::Idle;
            state.released = false;
            let Some(id) = state.invocation else {
                return ExecutorResult::Failed(ExecutorError::OutOfOrder {
                    operation: "be restarted",
                    phase: "not yet submitted",
                });
            };
            self.service.resume_call(id);
        } else if !matches!(state.phase, Phase::Idle) {
            return ExecutorResult::Failed(ExecutorError::OutOfOrder {
                operation: "be submitted",
                phase: state.phase.name(),
            });
        }

        // A restart reuses the request already in flight, and an agent submits
        // its own; only a first Host-submitted call issues one here. An
        // operation's request is its call's, submitted once for all of them.
        if !restarting && let Some(parent) = &self.slot.parent {
            parent.submit(&self.peer).await;
        } else if !restarting && state.execution == ToolExecution::Caller {
            let mut params = CallToolRequestParams::new(self.slot.request.name.clone());
            params.arguments = Some(Executor::arguments(self));
            params.meta = Some(Meta(Map::from_iter([(
                CORRELATION_KEY.into(),
                self.slot.key.0.clone().into(),
            )])));
            let peer = self.peer.clone();
            state.task = Some(tokio::spawn(async move { peer.call_tool(params).await }));
        }
        self.next_step(&mut state, render_arguments, &cancellation)
            .await
    }

    async fn approve(&self, cancellation: CancellationToken) -> ExecutorResult {
        let mut state = self.slot.state.lock().await;
        // Checked before the admission is sent: admitting the call can start
        // its argument formatter, which a later check could not stop in time.
        if cancellation.is_cancelled() {
            let released = state.released;
            return self.settle_failure(&mut state, ExecutorError::Cancelled, released);
        }
        let Phase::Admission(reply) = mem::replace(&mut state.phase, Phase::Finished) else {
            return ExecutorResult::Failed(ExecutorError::OutOfOrder {
                operation: "be approved",
                phase: "not awaiting admission",
            });
        };
        let admission = Admission::Run {
            arguments: Executor::arguments(self),
        };
        if reply.send(Ok(admission)).is_err() {
            return ExecutorResult::Failed(ExecutorError::ReplyExpired {
                operation: "approval",
            });
        }
        self.next_step(&mut state, false, &cancellation).await
    }

    async fn settle(&self, review: Review) -> Result<(), ExecutorError> {
        // An operation settled before any operation of its call was prepared
        // would wait for a barrier from a call nobody sent. Sending it lets
        // the service fold every operation and record the call as usual.
        if let Some(parent) = &self.slot.parent {
            parent.submit(&self.peer).await;
        }
        self.slot.settle(&review).await
    }

    async fn execute(
        &self,
        answers: &IndexMap<String, Value>,
        cancellation: CancellationToken,
        stderr: Option<StderrSink>,
    ) -> ExecutorResult {
        let mut state = self.slot.state.lock().await;
        // Checked before anything is sent: a release or an answer starts the
        // tool, which a later check could not stop in time.
        if cancellation.is_cancelled() {
            let released = state.released;
            return self.settle_failure(&mut state, ExecutorError::Cancelled, released);
        }
        *locked(&self.slot.stderr) = stderr;
        let replied = match mem::replace(&mut state.phase, Phase::Finished) {
            Phase::Release(reply) => reply
                .send(Ok(ReleaseDecision::Execute))
                .map(|()| {
                    // From here the tool may run, so a failure no longer
                    // means nothing ran.
                    state.released = true;
                })
                .map_err(|_| ExecutorError::ReplyExpired {
                    operation: "release",
                }),
            Phase::Input { id, reply } => match answers.get(id.as_str()) {
                Some(answer) => reply
                    .send(Ok(InputAnswer::Answer(answer.clone())))
                    .map_err(|_| ExecutorError::ReplyExpired {
                        operation: "inquiry",
                    }),
                None => Err(ExecutorError::MissingAnswer),
            },
            phase => {
                let name = phase.name();
                state.phase = phase;
                Err(ExecutorError::OutOfOrder {
                    operation: "execute",
                    phase: name,
                })
            }
        };
        let result = match replied {
            Ok(()) => self.next_step(&mut state, false, &cancellation).await,
            Err(error) => {
                let released = state.released;
                self.settle_failure(&mut state, error, released)
            }
        };
        // The service reports an outcome only once the attempt's process has
        // exited and its stderr has been drained, so the sink has nothing left
        // to receive. A question's next attempt brings its own.
        *locked(&self.slot.stderr) = None;
        result
    }
}

/// Render a shared input request as the question the terminal prompts with.
///
/// The supporting blocks are the content the tool emitted before its request;
/// the terminal shows them above the prompt.
fn question(request: InputRequest, supporting: &[ContentBlock]) -> Question {
    let preamble = supporting
        .iter()
        .filter_map(ContentBlock::as_text)
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut question = Question::new(request.id, request.label, request.answer_type);
    question.pre_amble = (!preamble.is_empty()).then_some(preamble);
    question.default = request.default;
    question
}
