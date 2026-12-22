//! Shared role-aware rendering for both replay and live streaming.
//!
//! [`TurnView`] coordinates the chat and structured sub-renderers and tracks
//! turn-level state, most importantly whether the assistant role header has
//! been emitted yet.
//!
//! Both [`TurnRenderer`] (replay, e.g. `jp conversation print`) and
//! `TurnCoordinator` (live, the streaming-query pipeline) own a `TurnView` and
//! route their rendering through it.
//! This keeps role attribution, content-kind transitions, and structured-output
//! dispatch consistent across the two flows so changes to one don't silently
//! drift from the other.
//!
//! [`TurnRenderer`]: super::TurnRenderer

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use jp_config::style::StyleConfig;
use jp_conversation::event::{ChatRequest, ChatResponse};
use jp_printer::Printer;
use jp_term::{background::DefaultBackground, sanitize::SanitizeMode};

use super::{ChatRenderer, RenderFlow, StructuredRenderer};
use crate::{format::sanitize_mode, output::notice_line};

/// Fallback label used when no [`assistant.name`][an] is configured.
///
/// [an]: jp_config::assistant::AssistantConfig::name
pub(crate) const DEFAULT_ASSISTANT_LABEL: &str = "jp";

/// Fallback label used when a [`ChatRequest`] has no [`author`][a] stamped on
/// it (typically because no [`user.name`][un] was configured at event-creation
/// time).
///
/// [a]: ChatRequest::author
/// [un]: jp_config::user::UserConfig::name
pub(crate) const DEFAULT_USER_LABEL: &str = "user";

/// Coordinates role-aware rendering for a single conversation turn.
///
/// Owns the chat and structured sub-renderers and tracks whether the assistant
/// role header has been emitted for the current turn.
pub(crate) struct TurnView {
    chat: ChatRenderer,
    structured: StructuredRenderer,

    assistant_name: Option<String>,
    model_id: Option<String>,

    /// Whether the assistant role header has been emitted for the current turn.
    /// Reset by [`Self::begin_turn`] and [`Self::render_user_request`]; set by
    /// [`Self::ensure_assistant_header`] on first use.
    assistant_header_rendered: bool,

    /// Dimmed detail (e.g. `turn 2, 12 minutes ago`) to append to the first
    /// role header rendered in the current turn.
    /// Consumed by [`Self::emit_role_header`], which every header path routes
    /// through, so the first header in a turn takes it and later ones don't.
    /// Set per turn by replay via [`Self::set_turn_detail`]; left `None` by the
    /// live query path.
    pending_turn_detail: Option<String>,

    /// Which flow this view renders for, deciding where a turn's framing goes.
    flow: RenderFlow,

    /// Shared with the [`ToolRenderer`] (wired via
    /// [`Self::set_tool_separator`]): the flag a tool result or custom argument
    /// block raises to owe a blank-line separator before the next tool call.
    /// A provider notice raises it too.
    /// Visible assistant content clears it, since it supplies its own spacing.
    ///
    /// [`ToolRenderer`]: super::ToolRenderer
    tool_separator: Arc<AtomicBool>,

    /// Shared with the [`ToolRenderer`] (wired via [`Self::set_tool_drawn`]):
    /// the flag it raises when it draws, which decides whether the content
    /// after a tool-call region is spaced from it.
    /// Kept here so a reconfigured chat renderer is wired to it too.
    ///
    /// [`ToolRenderer`]: super::ToolRenderer
    tool_drawn: Option<Arc<AtomicBool>>,
}

impl TurnView {
    pub fn new(
        printer: Arc<Printer>,
        style: StyleConfig,
        assistant_name: Option<String>,
        model_id: Option<String>,
        flow: RenderFlow,
    ) -> Self {
        let sanitize = sanitize_mode(style.sanitize);
        Self {
            chat: ChatRenderer::new(printer.clone(), style, flow),
            structured: structured_renderer(printer, sanitize, flow),
            assistant_name,
            model_id,
            flow,
            assistant_header_rendered: false,
            pending_turn_detail: None,
            tool_separator: Arc::new(AtomicBool::new(false)),
            tool_drawn: None,
        }
    }

    /// Wire this view's tool-separator flag to a [`ToolRenderer`].
    ///
    /// [`ToolRenderer`]: super::ToolRenderer
    pub(crate) fn set_tool_separator(&mut self, flag: Arc<AtomicBool>) {
        self.tool_separator = flag;
    }

    /// Wire this view's drawn-chrome flag to a [`ToolRenderer`].
    ///
    /// [`ToolRenderer`]: super::ToolRenderer
    pub(crate) fn set_tool_drawn(&mut self, flag: Arc<AtomicBool>) {
        self.chat.set_tool_drawn(Arc::clone(&flag));
        self.tool_drawn = Some(flag);
    }

    /// Set the dimmed detail attached to the first role header of the upcoming
    /// turn (e.g. `turn 2, 12 minutes ago`).
    ///
    /// Consumed by whichever header (user or assistant) renders first; later
    /// headers in the same turn render without it.
    pub(crate) fn set_turn_detail(&mut self, detail: Option<String>) {
        self.pending_turn_detail = detail;
    }

    /// Mark the start of a new turn.
    /// The next assistant event will emit a fresh role header.
    /// Closes any open structured fence so a turn that ended on a
    /// `ChatResponse::Structured` doesn't bleed into the next turn's content.
    pub fn begin_turn(&mut self) {
        self.structured.flush();
        self.assistant_header_rendered = false;
    }

    /// Render a user request: a labeled role header followed by the request
    /// body.
    /// Resets assistant-header gating so the next assistant event emits a fresh
    /// header.
    pub fn render_user_request(&mut self, req: &ChatRequest) {
        // Close any open structured fence before the user header so the
        // boundary marker isn't rendered inside a `json` block.
        self.structured.flush();
        self.tool_separator.store(false, Ordering::Relaxed);
        let label = req.author.as_deref().unwrap_or(DEFAULT_USER_LABEL);
        self.emit_role_header(label, None);
        self.chat.render_request(&req.content);
        self.assistant_header_rendered = false;
    }

    /// Render a complete chat response, closing its response item.
    ///
    /// Use this when `resp` holds an entire response (replaying a stored
    /// event); use [`render_chat_response_chunk`] for a fragment of one still
    /// streaming in.
    ///
    /// [`render_chat_response_chunk`]: Self::render_chat_response_chunk
    pub fn render_chat_response(&mut self, resp: &ChatResponse) {
        self.render_chat_response_chunk(resp);
        self.end_chat_response();
    }

    /// Render a fragment of a chat response that is still streaming in,
    /// emitting the assistant role header first if it hasn't been emitted yet
    /// for this turn.
    ///
    /// Consecutive text-bearing responses of the same kind form one markdown
    /// region; the separation between them comes from separators in the
    /// content, not from the response boundary.
    /// Call [`end_chat_response`] when the provider closes the item, so that a
    /// structured response's `json` fence is terminated.
    ///
    /// Dispatches structured responses to the structured renderer and
    /// everything else (messages, reasoning) to the chat renderer.
    /// A non-structured response after structured content closes the open
    /// `json` fence first; a structured response after non-structured content
    /// flushes the chat buffer first.
    ///
    /// [`end_chat_response`]: Self::end_chat_response
    pub fn render_chat_response_chunk(&mut self, resp: &ChatResponse) {
        self.ensure_assistant_header();

        // Visible assistant content supplies its own spacing, so a preceding
        // tool block no longer owes a separator before the next tool call.
        // Reasoning that renders nothing must not clear that debt: the display
        // mode may swallow it, and a whitespace-only chunk puts nothing on
        // screen even in a rendering mode.
        let clears_debt = match resp {
            ChatResponse::Reasoning { reasoning } => {
                self.chat.reasoning_supplies_separation(reasoning)
            }
            _ => true,
        };
        if clears_debt {
            self.tool_separator.store(false, Ordering::Relaxed);
        }

        if resp.is_structured() {
            self.chat.flush();
            // The chat renderer draws none of this, so it has to be told the
            // region ended: a JSON answer on screen is not reasoning, and a
            // prompt taken over it carries no background.
            self.chat.leave_response_region();
            self.structured.render_chunk(resp);
        } else {
            self.structured.flush();
            self.chat.render_response(resp);
        }
    }

    /// Close the response item the provider just finished.
    ///
    /// A structured response is a discrete JSON value whose framing cannot be
    /// expressed inside the value itself, so its `json` fence is terminated
    /// here: two consecutive structured responses render as two fences rather
    /// than one fence holding both values.
    ///
    /// Text-bearing responses (messages, reasoning) are left open.
    /// Consecutive ones of the same kind form a single markdown region, and
    /// their segmentation travels in the content as blank lines, put there by
    /// the provider that knows where one segment ends.
    ///
    /// Only streaming callers need this: [`render_chat_response`] already ends
    /// the item of the complete response it renders.
    ///
    /// [`render_chat_response`]: Self::render_chat_response
    pub fn end_chat_response(&mut self) {
        self.structured.close();
    }

    /// Discard buffered structured output from a rejected response before it
    /// reaches the terminal.
    ///
    /// In [`RenderFlow::Live`], structured output is buffered until the
    /// response finishes.
    /// Text already printed is unaffected.
    pub fn discard_response(&mut self) {
        self.structured.discard();
    }

    /// Resolve the tool-call boundary, returning the background the tool's
    /// chrome should be filled with to keep a reasoning region continuous.
    ///
    /// `chrome_visible` is whether the tool's chrome will be rendered.
    /// Both the live and replay paths compute it the same way (`show && !json
    /// && !hidden`); the caller owns the config needed to evaluate it.
    /// Either way the assistant header is emitted if needed, the structured
    /// fence is closed, and the chat buffer is drained so blocks before the
    /// tool commit.
    ///
    /// When the chrome is visible, the chat renderer also resolves the
    /// reasoning-region separator and transitions into tool-call mode,
    /// returning the region background (or `None` when the tool call doesn't
    /// continue a shaded reasoning region).
    /// When the chrome is not visible, the reasoning separator is left for the
    /// next visible content and no transition occurs, so a reasoning region
    /// stays continuous across the invisible tool, and `None` is returned since
    /// there is no chrome to shade.
    pub(crate) fn enter_tool_call_region(
        &mut self,
        chrome_visible: bool,
    ) -> Option<DefaultBackground> {
        self.ensure_assistant_header();
        self.structured.flush();
        if chrome_visible {
            self.chat.enter_tool_call()
        } else {
            self.chat.skip_tool_call();
            None
        }
    }

    /// Render a provider notice as a line of chrome under the assistant header,
    /// surrounded by blank lines.
    ///
    /// Flushes any buffered response content before printing the notice.
    /// The trailing blank line is emitted by the next rendered element, or by
    /// [`finish_response`] when the notice ends the turn.
    ///
    /// [`finish_response`]: Self::finish_response
    pub(crate) fn render_notice(&mut self, notice: &str) {
        self.ensure_assistant_header();
        self.structured.flush();

        self.chat.render_notice(&notice_line(notice));

        // Request a blank line before the next tool header; assistant text or
        // reasoning clears this flag and emits its own spacing.
        self.tool_separator.store(true, Ordering::Relaxed);
    }

    /// Flush pending output at the end of a response with no pending tool
    /// calls, and emit the trailing blank line if the response ended with a
    /// notice.
    pub fn finish_response(&mut self) {
        self.flush();
        if self.chat.close_notice() {
            self.tool_separator.store(false, Ordering::Relaxed);
        }
    }

    /// Flush pending output across both chat and structured renderers.
    ///
    /// Closes any open `json` fence and drains any buffered chat content.
    /// Safe to call at any boundary; in particular, replay's final flush after
    /// the last turn relies on this to terminate a trailing structured
    /// response.
    pub fn flush(&mut self) {
        self.chat.flush();
        self.structured.flush();
    }

    /// Flush pending output at a streaming-cycle boundary the same response
    /// continues across.
    ///
    /// The chat renderer keeps its content region open, leaving a separator
    /// owed by reasoning pending: nothing persistent renders between the two
    /// cycles, so the continuation's first content decides the gap's shading.
    pub fn flush_for_continuation(&mut self) {
        self.chat.flush_for_continuation();
        self.structured.flush();
    }

    /// Signal to the printer that the current streaming cycle has ended.
    ///
    /// Forwards to the chat renderer, which switches the printer's
    /// bounded-latency controller into drain mode so its per-character delay
    /// holds its current pace as the queue empties (instead of slowing back
    /// toward the configured cap).
    pub fn signal_typewriter_drain(&self) {
        self.chat.signal_typewriter_drain();
    }

    /// Reset internal renderer state, discarding partial buffers.
    ///
    /// Used when a streaming cycle is interrupted and a continuation request
    /// begins.
    /// Preserves the existing `assistant_header_rendered` flag: if a header was
    /// already on the terminal before the interrupt, the continuation is part
    /// of the same assistant turn and must not re-emit it; if no header had
    /// been rendered yet (the user interrupted before the first chunk), the
    /// flag stays `false` and the next assistant event will emit one.
    pub fn reset_for_continuation(&mut self) {
        self.chat.reset();
        self.structured.reset();
    }

    /// Reset internal renderer state at a stream-retry boundary, keeping the
    /// chat renderer's content region open.
    ///
    /// A retry resends the request without rendering anything persistent in
    /// between, so the reasoning region and the separator it owes span the
    /// boundary and the continuation's first content resolves the gap.
    pub fn reset_for_stream_retry(&mut self) {
        self.chat.reset_preserving_region();
        self.structured.reset();
    }

    /// Replace the underlying renderers and identity.
    ///
    /// Used by replay's per-turn config rebuild when the conversation's
    /// historical config differs from the workspace's current config.
    /// Header gating state is preserved (the rebuild itself doesn't open a new
    /// turn).
    /// Flushes both sub-renderers before swapping them out so any open `json`
    /// fence or buffered chat output is committed before the new instances take
    /// over.
    pub fn reconfigure(
        &mut self,
        printer: Arc<Printer>,
        style: StyleConfig,
        assistant_name: Option<String>,
        model_id: Option<String>,
    ) {
        self.flush();
        let sanitize = sanitize_mode(style.sanitize);
        self.chat = ChatRenderer::new(printer.clone(), style, self.flow);
        if let Some(flag) = &self.tool_drawn {
            self.chat.set_tool_drawn(Arc::clone(flag));
        }
        self.structured = structured_renderer(printer, sanitize, self.flow);
        self.assistant_name = assistant_name;
        self.model_id = model_id;
    }

    /// Set the model identifier shown on subsequent assistant role headers.
    pub fn set_model_id(&mut self, model_id: Option<String>) {
        self.model_id = model_id;
    }

    /// Emit a role-boundary header, attaching the pending turn detail to it.
    ///
    /// The single place that consumes `pending_turn_detail`: the first header
    /// rendered in a turn takes the detail, every later header renders without
    /// it.
    /// Both the user and assistant header paths route through here so the
    /// "first header wins" rule lives in one spot instead of being
    /// re-implemented at each call site.
    fn emit_role_header(&mut self, label: &str, suffix: Option<&str>) {
        let detail = self.pending_turn_detail.take();
        self.chat
            .render_role_header(label, suffix, detail.as_deref());
    }

    fn ensure_assistant_header(&mut self) {
        if self.assistant_header_rendered {
            return;
        }
        // Cloned into owned locals so the `&mut self` call to `emit_role_header`
        // doesn't overlap with shared borrows of these fields.
        let label = self
            .assistant_name
            .clone()
            .unwrap_or_else(|| DEFAULT_ASSISTANT_LABEL.to_owned());
        let suffix = self.model_id.clone();
        self.emit_role_header(&label, suffix.as_deref());
        self.assistant_header_rendered = true;
    }
}

/// Build a [`StructuredRenderer`] for `flow`.
///
/// Live responses buffer structured output until the response finishes so a
/// rejected response can be discarded.
/// Replayed responses are already accepted and print immediately.
fn structured_renderer(
    printer: Arc<Printer>,
    sanitize: SanitizeMode,
    flow: RenderFlow,
) -> StructuredRenderer {
    let renderer = StructuredRenderer::new(printer, sanitize);
    match flow {
        RenderFlow::Live => renderer.buffered(),
        RenderFlow::Replay => renderer,
    }
}

#[cfg(test)]
#[path = "turn_view_tests.rs"]
mod tests;
