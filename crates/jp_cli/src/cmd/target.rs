//! Conversation targeting and resolution.
//!
//! Commands declare what conversations they need via
//! [`ConversationLoadRequest`].
//! The startup pipeline in `run_inner` resolves that request into concrete
//! [`ConversationHandle`]s and optionally loads per-conversation config.
//!
//! The resolution rules for the `targets` field:
//!
//! - `None`: command doesn't need any conversations.
//!   Zero handles returned.
//! - `Some([])`: need one, resolve from session mapping → picker → error.
//! - `Some([target])`: single target (keyword, ID, or picker).
//! - `Some([id1, id2, ...])`: multiple explicit IDs.
//!
//! See also [`super::conversation_id`] for the shared clap argument types that
//! produce [`ConversationTarget`] values.

use std::{
    collections::{HashMap, HashSet},
    io::{self, BufRead as _, IsTerminal as _},
};

use inquire::InquireError;
use jp_config::conversation::DefaultConversationId;
use jp_conversation::ConversationId;
use jp_term::sanitize::strip_controls;
use jp_workspace::{ConversationHandle, Workspace, session::Session};
use tracing::debug;

use crate::{
    cmd::conversation_id::ConversationIds,
    error::{Error, Result},
};

/// A command's declaration of what conversations it needs.
///
/// Returned by each command's `conversation_load_request()` method.
/// The startup pipeline resolves this into `Vec<ConversationHandle>`.
pub(crate) struct ConversationLoadRequest {
    /// Parsed conversation targets from CLI arguments.
    ///
    /// - `None`: no conversations needed (e.g. `jp c ls`, `jp query --new`)
    /// - `Some(vec![])`: need one, resolve from session/picker
    /// - `Some(vec![target])`: single target (keyword, ID, or picker)
    /// - `Some(vec![id1, id2])`: multiple explicit IDs
    ///
    /// When all targets are literal `Id` values, they are resolved in
    /// accumulation mode (all IDs collected).
    /// When any target is a keyword or `Picker`, the list is treated as a
    /// fallback chain (first success wins, errors skip to the next target).
    pub targets: Option<Vec<ConversationTarget>>,

    /// Whether the command accepts multiple conversations.
    ///
    /// When true, `?` opens a multi-select picker instead of a single-select.
    pub multi: bool,

    /// Whether the command supports session-based keywords.
    ///
    /// Used for help text display — controls whether session-related keywords
    /// and multi-target keywords are shown.
    pub session: bool,

    /// Which resolved handle (by index) should be used for config loading.
    ///
    /// `None` means no per-conversation config.
    /// `Some(0)` is the common case for commands that need config from their
    /// target conversation.
    pub config_conversation: Option<usize>,

    /// Whether a duplicate conversation ID yields one handle per occurrence.
    ///
    /// When `false`, duplicate IDs are dropped so the command processes each
    /// conversation at most once.
    pub keep_repeats: bool,
}

impl ConversationLoadRequest {
    /// No conversations needed.
    pub fn none() -> Self {
        Self {
            targets: None,
            multi: false,
            session: true,
            config_conversation: None,
            keep_repeats: false,
        }
    }

    /// Need one conversation resolved from session/picker, no config loading.
    pub fn from_session() -> Self {
        Self {
            targets: Some(vec![]),
            multi: false,
            session: true,
            config_conversation: None,
            keep_repeats: false,
        }
    }

    /// Need one conversation resolved from session/picker, with config loading.
    pub fn from_session_with_config() -> Self {
        Self {
            targets: Some(vec![]),
            multi: false,
            session: true,
            config_conversation: Some(0),
            keep_repeats: false,
        }
    }

    /// Explicit targets (single or list), no config loading.
    pub fn explicit(targets: Vec<ConversationTarget>) -> Self {
        Self {
            targets: Some(targets),
            multi: false,
            session: true,
            config_conversation: None,
            keep_repeats: false,
        }
    }

    /// Explicit targets with config loading from the first handle.
    pub fn explicit_with_config(targets: Vec<ConversationTarget>) -> Self {
        Self {
            targets: Some(targets),
            multi: false,
            session: true,
            config_conversation: Some(0),
            keep_repeats: false,
        }
    }

    /// Preserve duplicate conversation IDs so each occurrence yields its own
    /// handle.
    pub fn with_repeats(mut self) -> Self {
        self.keep_repeats = true;
        self
    }

    /// Use explicit targets if non-empty, otherwise resolve from
    /// session/picker.
    pub fn explicit_or_session(args: &dyn ConversationIds) -> Self {
        let mut req = if args.ids().is_empty() {
            Self::from_session()
        } else {
            Self::explicit(args.ids().to_vec())
        };

        req.multi = args.is_multi();
        req.session = args.supports_session();
        req
    }

    /// Use explicit targets if non-empty, otherwise resolve from session/picker
    /// with config loading.
    pub fn explicit_or_session_with_config(args: &dyn ConversationIds) -> Self {
        let mut req = if args.ids().is_empty() {
            Self::from_session_with_config()
        } else {
            Self::explicit_with_config(args.ids().to_vec())
        };

        req.multi = args.is_multi();
        req.session = args.supports_session();
        req
    }

    /// Use explicit targets if non-empty, otherwise no conversations needed.
    pub fn explicit_or_none(args: &dyn ConversationIds) -> Self {
        let mut req = if args.ids().is_empty() {
            Self::none()
        } else {
            Self::explicit(args.ids().to_vec())
        };

        req.multi = args.is_multi();
        req.session = args.supports_session();
        req
    }

    /// Use explicit targets if non-empty, otherwise try the session's previous
    /// conversation, falling back to the interactive picker.
    pub fn explicit_or_previous(args: &dyn ConversationIds) -> Self {
        let mut req = if args.ids().is_empty() {
            Self::explicit(vec![
                ConversationTarget::SessionPrevious,
                ConversationTarget::Picker(PickerFilter::default()),
            ])
        } else {
            Self::explicit(args.ids().to_vec())
        };

        req.multi = args.is_multi();
        req.session = args.supports_session();
        req
    }
}

/// What the command being resolved accepts as a target.
///
/// Carried down into the picker paths so that a resolution failure can print
/// keyword help for that command, rather than for the union of every command's
/// grammar.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TargetGrammar {
    /// Session-based keywords (`s`, `+s`, `?s`, `.`) are accepted.
    pub session: bool,

    /// Several conversations are accepted, and `?` opens a multi-select.
    pub multi: bool,

    /// The command can start a fresh conversation, so the picker may offer it
    /// and `--new` is worth suggesting when resolution fails.
    pub allow_new: bool,
}

impl TargetGrammar {
    /// Read the grammar off a command's target argument.
    ///
    /// `allow_new` is passed separately because the argument type can't know
    /// it: whether a fresh conversation can be created is a property of the
    /// command, not of what it accepts as a target.
    pub fn from_args(args: &dyn ConversationIds, allow_new: bool) -> Self {
        Self {
            session: args.supports_session(),
            multi: args.is_multi(),
            allow_new,
        }
    }
}

impl From<TargetGrammar> for Error {
    fn from(grammar: TargetGrammar) -> Self {
        Self::NoConversationTarget {
            session: grammar.session,
            multi: grammar.multi,
            allow_new: grammar.allow_new,
        }
    }
}

/// The outcome of resolving a [`ConversationLoadRequest`].
#[derive(Default)]
pub(crate) struct ResolveOutcome {
    /// The resolved conversation handles.
    pub handles: Vec<ConversationHandle>,

    /// The interactive picker's "start a new conversation" item was chosen.
    ///
    /// Only ever `true` for commands that opt in via `allow_picker_new`.
    /// The caller turns this into a fresh conversation (equivalent to `--new`).
    pub start_new: bool,
}

/// Resolve a [`ConversationLoadRequest`] into concrete handles.
///
/// This is the single resolution entry point called by `run_inner`.
///
/// Duplicate conversation IDs are deduplicated in first-seen order unless
/// [`ConversationLoadRequest::keep_repeats`] is `true`.
///
/// `default_id` is the configured fallback from `conversation.default_id`,
/// consulted when no session mapping exists and no explicit `--id` is given.
///
/// `allow_picker_new` lets the interactive picker offer a "start a new
/// conversation" item; when chosen, [`ResolveOutcome::start_new`] is set and no
/// handles are returned.
///
/// `interactive` is whether a user is available to answer a picker prompt.
/// Without one, a target that resolves to nothing fails with keyword help
/// instead.
pub(crate) fn resolve_request(
    request: &ConversationLoadRequest,
    workspace: &Workspace,
    session: Option<&Session>,
    default_id: DefaultConversationId,
    allow_picker_new: bool,
    interactive: bool,
) -> Result<ResolveOutcome> {
    let Some(targets) = &request.targets else {
        return Ok(ResolveOutcome::default());
    };

    let grammar = TargetGrammar {
        session: request.session,
        multi: request.multi,
        allow_new: allow_picker_new,
    };

    let (ids, start_new) = resolve_targets(
        targets,
        workspace,
        session,
        default_id,
        grammar,
        interactive,
    )?;

    // Deduplicate before acquiring handles so the command processes each
    // target conversation once.
    let ids = if request.keep_repeats {
        ids
    } else {
        dedup_ids(ids)
    };
    let handles = ids
        .iter()
        .map(|id| workspace.acquire_conversation(id).map_err(Into::into))
        .collect::<Result<Vec<_>>>()?;

    Ok(ResolveOutcome { handles, start_new })
}

/// A parsed conversation target from a CLI argument.
///
/// Represents the user's intent before resolution against the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConversationTarget {
    /// A specific conversation ID.
    Id(ConversationId),

    /// The session's active conversation.
    /// `active`, `.`
    SessionActive,

    /// The most recently activated conversation in the workspace.
    /// `recent`, `r`
    Recent,

    /// The most recently created conversation.
    /// `newest`, `n`
    Newest,

    /// The most recently pinned conversation.
    /// `pinned`, `p`
    RecentPinned,

    /// The session's previously active conversation.
    /// `session`, `s`
    SessionPrevious,

    /// Every live conversation in the workspace.
    /// `+live`, `+l`
    AllLive,

    /// All conversations in the current session's history.
    /// `+session`, `+s`
    AllSession,

    /// All pinned conversations.
    /// `+pinned`, `+p`
    AllPinned,

    /// The most recently archived conversation.
    /// `archived`, `a`
    Archived,

    /// All archived conversations.
    /// `+archived`, `+a`
    AllArchived,

    /// All conversation IDs read from standard input, one per line.
    /// `-`
    Stdin,

    /// Interactive picker, optionally filtered.
    /// `?`, `?p`, `?pinned`, `?s`, `?session`, `?a`, `?archived`
    Picker(PickerFilter),

    /// Print keyword help and exit.
    /// `help`
    Help,
}

/// Filters applied to the interactive conversation picker.
///
/// Each field restricts the picker to conversations matching that criterion.
/// All fields default to `false` / `None` (no filter = show everything).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PickerFilter {
    /// Show only pinned conversations.
    pub pinned: bool,

    /// Show only conversations from the current session.
    pub session: bool,

    /// Show only archived conversations.
    pub archived: bool,

    /// Pre-populate the picker's filter input with this text.
    pub query: Option<String>,

    /// Restrict the picker to this set of conversation IDs.
    ///
    /// Composed on top of the partition filters above.
    /// Used by callers that pre-compute a candidate set (e.g. `c use --grep`)
    /// and want the picker to draw only from that set.
    pub candidate_ids: Option<Vec<ConversationId>>,
}

impl PickerFilter {
    /// Test whether a conversation passes this filter.
    fn matches(
        &self,
        id: ConversationId,
        c: &jp_conversation::Conversation,
        is_session_conversation: bool,
    ) -> bool {
        if let Some(candidates) = &self.candidate_ids
            && !candidates.contains(&id)
        {
            return false;
        }
        if self.pinned && !c.is_pinned() {
            return false;
        }
        if self.session && !is_session_conversation {
            return false;
        }
        // Archived filter is handled at the data source level, not here.
        true
    }
}

impl ConversationTarget {
    /// Parse a raw string into a conversation target.
    ///
    /// Empty string triggers picker mode.
    /// Recognized keywords resolve to their respective variants.
    /// Anything else is parsed as a conversation ID.
    pub(crate) fn parse(s: &str) -> Self {
        match s {
            // Interactive pickers
            "?" | "" => Self::Picker(PickerFilter::default()),
            "?p" | "?pinned" => Self::Picker(PickerFilter {
                pinned: true,
                ..Default::default()
            }),
            "?s" | "?session" => Self::Picker(PickerFilter {
                session: true,
                ..Default::default()
            }),
            "?a" | "?archived" => Self::Picker(PickerFilter {
                archived: true,
                ..Default::default()
            }),

            // Conversation aliases (single target)
            "active" | "." => Self::SessionActive,
            "newest" | "n" => Self::Newest,
            "recent" | "r" => Self::Recent,
            "pinned" | "p" => Self::RecentPinned,
            "session" | "s" => Self::SessionPrevious,
            "archived" | "a" => Self::Archived,

            // Multi-target keywords
            "+live" | "+l" => Self::AllLive,
            "+session" | "+s" => Self::AllSession,
            "+pinned" | "+p" => Self::AllPinned,
            "+archived" | "+a" => Self::AllArchived,

            // Read targets from standard input, one per line.
            "-" => Self::Stdin,

            "help" => Self::Help,

            // Try as conversation ID, fall back to fuzzy picker.
            _ => s.parse::<ConversationId>().map_or_else(
                |_| {
                    Self::Picker(PickerFilter {
                        query: Some(s.to_owned()),
                        ..Default::default()
                    })
                },
                Self::Id,
            ),
        }
    }

    /// Whether this target requires session state to resolve.
    pub(crate) fn requires_session(&self) -> bool {
        matches!(
            self,
            Self::SessionActive
                | Self::SessionPrevious
                | Self::AllSession
                | Self::Picker(PickerFilter { session: true, .. })
        )
    }

    /// Whether this target resolves against the archive partition.
    pub(crate) fn is_archived(&self) -> bool {
        matches!(
            self,
            Self::Archived | Self::AllArchived | Self::Picker(PickerFilter { archived: true, .. })
        )
    }

    /// The keyword name for this target, if it is a keyword.
    pub(crate) fn keyword_name(&self) -> Option<&'static str> {
        match self {
            Self::Picker(f) if f.pinned => Some("pinned"),
            Self::Picker(f) if f.archived => Some("archived"),
            Self::Id(_) | Self::Picker(_) | Self::Help | Self::Stdin => None,
            Self::SessionActive => Some("active"),
            Self::Newest => Some("newest"),
            Self::Recent => Some("recent"),
            Self::RecentPinned => Some("pinned"),
            Self::SessionPrevious => Some("session"),
            Self::Archived => Some("archived"),
            Self::AllLive => Some("+live"),
            Self::AllSession => Some("+session"),
            Self::AllPinned => Some("+pinned"),
            Self::AllArchived => Some("+archived"),
        }
    }

    /// Resolve this target to concrete conversation IDs.
    ///
    /// Returns an empty vec for `Picker` — the caller must handle interactive
    /// selection separately.
    /// Returns multiple IDs for `AllSession`.
    pub(crate) fn resolve(
        &self,
        workspace: &Workspace,
        session: Option<&Session>,
    ) -> Result<Vec<ConversationId>> {
        match self {
            Self::Id(id) => Ok(vec![*id]),
            Self::SessionActive => {
                let id = session
                    .and_then(|s| workspace.session_active_conversation(s))
                    .ok_or_else(|| {
                        Error::NotFound(
                            "conversation",
                            "no active conversation in this session".into(),
                        )
                    })?;
                Ok(vec![id])
            }
            Self::Recent => {
                let id = workspace
                    .conversations()
                    .max_by_key(|(_, c)| c.last_activated_at)
                    .map(|(id, _)| *id)
                    .ok_or_else(|| {
                        Error::NotFound("conversation", "no conversations exist".into())
                    })?;
                Ok(vec![id])
            }
            Self::Newest => {
                let id = workspace
                    .conversations()
                    .max_by_key(|(id, _)| id.timestamp())
                    .map(|(id, _)| *id)
                    .ok_or_else(|| {
                        Error::NotFound("conversation", "no conversations exist".into())
                    })?;
                Ok(vec![id])
            }
            Self::RecentPinned => {
                let id = workspace
                    .conversations()
                    .filter(|(_, c)| c.is_pinned())
                    .max_by_key(|(_, c)| c.pinned_at)
                    .map(|(id, _)| *id)
                    .ok_or_else(|| {
                        Error::NotFound("conversation", "no pinned conversations".into())
                    })?;
                Ok(vec![id])
            }
            Self::SessionPrevious => {
                let id = session
                    .and_then(|s| workspace.session_previous_conversation(s))
                    .ok_or_else(|| {
                        Error::NotFound(
                            "conversation",
                            "no previous conversation in this session".into(),
                        )
                    })?;
                Ok(vec![id])
            }
            Self::AllLive => non_empty(
                workspace.conversations().map(|(id, _)| *id).collect(),
                "no live conversations",
            ),
            Self::AllSession => non_empty(
                session.map_or_default(|s| workspace.session_conversation_ids(s)),
                "no conversations in this session",
            ),
            Self::AllPinned => non_empty(
                workspace
                    .conversations()
                    .filter(|(_, c)| c.is_pinned())
                    .map(|(id, _)| *id)
                    .collect(),
                "no pinned conversations",
            ),
            Self::Archived => {
                let id = workspace
                    .archived_conversations()
                    .max_by_key(|(_, c, _)| c.archived_at)
                    .map(|(id, _, _)| id)
                    .ok_or_else(|| {
                        Error::NotFound("conversation", "no archived conversations".into())
                    })?;
                Ok(vec![id])
            }
            Self::AllArchived => non_empty(
                workspace
                    .archived_conversations()
                    .map(|(id, _, _)| id)
                    .collect(),
                "no archived conversations",
            ),
            Self::Stdin => read_stdin_ids(),
            Self::Picker(_) | Self::Help => Ok(vec![]),
        }
    }
}

/// Pass `ids` through, failing with `empty` when nothing matched.
///
/// A keyword that names a set the workspace doesn't have is an error rather
/// than an empty result, so a caller never silently operates on nothing.
fn non_empty(ids: Vec<ConversationId>, empty: &'static str) -> Result<Vec<ConversationId>> {
    if ids.is_empty() {
        return Err(Error::NotFound("conversation", empty.into()));
    }

    Ok(ids)
}

/// Deduplicate conversation IDs in first-seen order.
pub(crate) fn dedup_ids(mut ids: Vec<ConversationId>) -> Vec<ConversationId> {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.retain(|id| {
        let first = seen.insert(*id);
        if !first {
            debug!(%id, "Dropping repeated conversation target.");
        }
        first
    });
    ids
}

/// Read conversation IDs from standard input, one per line.
///
/// Blank lines are skipped.
/// Order and duplicates are preserved here so stdin targets behave identically
/// to command-line targets; [`resolve_request`] handles deduplication for both.
/// Errors when stdin is a terminal (nothing piped) or when no IDs are provided.
fn read_stdin_ids() -> Result<Vec<ConversationId>> {
    if io::stdin().is_terminal() {
        return Err(Error::NotFound(
            "conversation",
            "the '-' target reads IDs from stdin, but nothing is piped to it".into(),
        ));
    }

    let mut ids = Vec::new();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        ids.push(trimmed.parse()?);
    }

    if ids.is_empty() {
        return Err(Error::NotFound(
            "conversation",
            "no conversation IDs provided on stdin".into(),
        ));
    }

    Ok(ids)
}

/// Resolve parsed targets into concrete conversation IDs.
///
/// - 0 targets: session mapping → picker → error
/// - All `Id` targets: accumulate all (multi-target mode)
/// - Any keyword/Picker targets: fallback chain (first success wins)
fn resolve_targets(
    targets: &[ConversationTarget],
    workspace: &Workspace,
    session: Option<&Session>,
    default_id: DefaultConversationId,
    grammar: TargetGrammar,
    interactive: bool,
) -> Result<(Vec<ConversationId>, bool)> {
    if targets.is_empty() {
        return resolve_from_session_or_picker(
            workspace,
            session,
            default_id,
            grammar,
            interactive,
        );
    }

    let all_ids = targets
        .iter()
        .all(|t| matches!(t, ConversationTarget::Id(_)));
    let any_ids = targets
        .iter()
        .any(|t| matches!(t, ConversationTarget::Id(_)));

    // Mixing literal IDs with keywords/Picker is a logic error — user input
    // is validated by `validate_multi` in the clap types, so this can only
    // happen from a buggy programmatic construction.
    debug_assert!(
        all_ids || !any_ids,
        "cannot mix literal conversation IDs with keywords: {targets:?}"
    );

    // When all targets are literal IDs, resolve all of them.
    if all_ids {
        let ids = targets
            .iter()
            .flat_map(|t| t.resolve(workspace, session).into_iter().flatten())
            .collect::<Vec<_>>();
        return Ok((ids, false));
    }

    // Otherwise treat the list as a fallback chain: try each target in order,
    // return the first successful resolution.
    let mut last_err = None;
    for target in targets {
        if matches!(target, ConversationTarget::Help) {
            return Err(Error::TargetHelp {
                session: grammar.session,
                multi: grammar.multi,
            });
        }

        match target.resolve(workspace, session) {
            Ok(v) if v.is_empty() => {
                let filter = match target {
                    ConversationTarget::Picker(f) => f,
                    _ => &PickerFilter::default(),
                };

                // Archived picker draws from the archive partition.
                if filter.archived {
                    return if grammar.multi {
                        resolve_archived_multi_picker(workspace, filter, grammar, interactive)
                            .map(|ids| (ids, false))
                    } else {
                        resolve_archived_picker(workspace, filter, grammar, interactive)
                            .map(|id| (vec![id], false))
                    };
                }

                if grammar.multi {
                    return resolve_multi_picker(workspace, session, filter, grammar, interactive)
                        .map(|ids| (ids, false));
                }

                return resolve_single_picker(workspace, session, filter, grammar, interactive);
            }
            Ok(v) => return Ok((v, false)),
            Err(e) => last_err = Some(e),
        }
    }

    Err(last_err.expect("targets is non-empty"))
}

/// Try session mapping first, then configured default, then picker/error.
fn resolve_from_session_or_picker(
    workspace: &Workspace,
    session: Option<&Session>,
    default_id: DefaultConversationId,
    grammar: TargetGrammar,
    interactive: bool,
) -> Result<(Vec<ConversationId>, bool)> {
    if let Some(id) = session.and_then(|s| workspace.session_active_conversation(s)) {
        return Ok((vec![id], false));
    }

    // Try the configured default before falling through to the picker.
    if let Some(id) = resolve_default_id(default_id, workspace, session) {
        return Ok((vec![id], false));
    }

    resolve_single_picker(
        workspace,
        session,
        &PickerFilter::default(),
        grammar,
        interactive,
    )
}

/// Single-select picker dispatch, optionally offering "start a new
/// conversation".
///
/// Returns `(vec![], true)` when the user chooses to start fresh, and
/// `(vec![id], false)` for an existing conversation.
fn resolve_single_picker(
    workspace: &Workspace,
    session: Option<&Session>,
    filter: &PickerFilter,
    grammar: TargetGrammar,
    interactive: bool,
) -> Result<(Vec<ConversationId>, bool)> {
    if !grammar.allow_new {
        return resolve_picker(workspace, session, filter, grammar, interactive)
            .map(|id| (vec![id], false));
    }

    if !interactive {
        return Err(grammar.into());
    }

    match pick_conversation(workspace, session, filter, true)? {
        PickSelection::Existing(id) => Ok((vec![id], false)),
        PickSelection::New => Ok((vec![], true)),
    }
}

/// Resolve the `conversation.default_id` config value to a concrete ID.
///
/// Returns `None` for `Ask` or unset (fall through to picker), or if the target
/// cannot be resolved (e.g. `Previous` with no session history).
fn resolve_default_id(
    default_id: DefaultConversationId,
    workspace: &Workspace,
    session: Option<&Session>,
) -> Option<ConversationId> {
    let target = match default_id {
        DefaultConversationId::Ask => return None,
        DefaultConversationId::LastActivated => ConversationTarget::Recent,
        DefaultConversationId::LastCreated => ConversationTarget::Newest,
        DefaultConversationId::Previous => ConversationTarget::SessionPrevious,
        DefaultConversationId::Id(id) => id.parse::<_>().ok().map(ConversationTarget::Id)?,
    };

    // Swallow resolution errors (e.g. "no conversations exist", "no previous
    // conversation") — the caller falls through to the picker instead.
    target.resolve(workspace, session).ok()?.into_iter().next()
}

pub(crate) fn resolve_picker(
    workspace: &Workspace,
    session: Option<&Session>,
    filter: &PickerFilter,
    grammar: TargetGrammar,
    interactive: bool,
) -> Result<ConversationId> {
    if !interactive {
        return Err(grammar.into());
    }

    pick_conversation(workspace, session, filter, false)?
        .existing()
        .ok_or(Error::NoConversationSelected)
}

fn resolve_multi_picker(
    workspace: &Workspace,
    session: Option<&Session>,
    filter: &PickerFilter,
    grammar: TargetGrammar,
    interactive: bool,
) -> Result<Vec<ConversationId>> {
    if !interactive {
        return Err(grammar.into());
    }

    pick_conversations(workspace, session, filter)
}

/// Build the sorted, labeled conversation list for the picker.
///
/// Pinned conversations sort first (by `pinned_at` descending), then non-pinned
/// by `last_activated_at` descending.
/// The session's active conversation is forced to the top.
fn build_picker_items(
    workspace: &Workspace,
    session: Option<&Session>,
    filter: &PickerFilter,
) -> Vec<(ConversationId, String)> {
    let session_ids: Vec<_> = session.map_or_default(|s| workspace.session_conversation_ids(s));

    let mut rows: Vec<PickerRow> = workspace
        .conversations()
        .filter(|(id, c)| filter.matches(**id, c, session_ids.contains(id)))
        .map(|(id, c)| PickerRow {
            id: *id,
            time_str: format_relative(Some(c.last_activated_at)),
            title: c.title.clone(),
        })
        .collect();

    let time_width = rows.iter().map(|r| r.time_str.len()).max().unwrap_or(0);

    let mut items: Vec<(ConversationId, String)> = rows
        .drain(..)
        .map(|r| (r.id, format_picker_label(&r, time_width)))
        .collect();

    // Sort pinned conversations first (by pinned_at descending),
    // then non-pinned by last_activated_at descending.
    let meta: HashMap<_, _> = workspace
        .conversations()
        .map(|(id, c)| (*id, (c.last_activated_at, c.pinned_at)))
        .collect();

    items.sort_by(|a, b| {
        let (a_activated, a_pinned_at) = meta[&a.0];
        let (b_activated, b_pinned_at) = meta[&b.0];
        match (a_pinned_at, b_pinned_at) {
            (Some(a_pin), Some(b_pin)) => b_pin.cmp(&a_pin),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b_activated.cmp(&a_activated),
        }
    });

    // Pin the session's active conversation to the very top.
    if let Some(s) = session
        && let Some(active) = workspace.session_active_conversation(s)
        && let Some(pos) = items.iter().position(|(id, _)| *id == active)
    {
        let entry = items.remove(pos);
        items.insert(0, entry);
    }

    items
}

/// Intermediate row before label formatting.
/// Held just long enough to compute the time-column width across all rows.
struct PickerRow {
    id: ConversationId,
    time_str: String,
    title: Option<String>,
}

/// Format a conversation's reference timestamp as a relative duration.
///
/// Returns an empty string when `when` is `None` so callers can omit the column
/// for items with no recorded timestamp.
fn format_relative(when: Option<chrono::DateTime<chrono::Utc>>) -> String {
    use chrono::Utc;

    let Some(when) = when else {
        return String::new();
    };
    let Ok(dur) = (Utc::now() - when).to_std() else {
        // Timestamp is in the future. Treat as "now".
        return "now".to_string();
    };
    timeago::Formatter::new().convert(dur)
}

/// Render a picker row label.
///
/// Layout: `{id} {time_str:<time_width} {title}` when both time and title are
/// present; `{id} {time_str}` when only time is present; `{id}` alone
/// otherwise.
/// The time column is padded to `time_width` so titles align across rows.
///
/// A picker row is redrawn in place as the cursor moves, so a title keeps no
/// control character there, whatever `style.sanitize` says.
fn format_picker_label(row: &PickerRow, time_width: usize) -> String {
    let title = row.title.as_deref().map(|t| strip_controls(t, &[]));
    match (row.time_str.is_empty(), title) {
        (false, Some(title)) => format!(
            "{}  {:<width$}  {}",
            row.id,
            row.time_str,
            title,
            width = time_width,
        ),
        (false, None) => format!("{}  {}", row.id, row.time_str),
        (true, Some(title)) => format!("{}  {}", row.id, title),
        (true, None) => row.id.to_string(),
    }
}

/// Label for the synthetic "start a new conversation" picker item.
///
/// Chosen so it can never collide with a conversation row, whose label always
/// begins with the conversation ID (`jp-c…`).
const NEW_CONVERSATION_LABEL: &str = "+ Start a new conversation";

/// The result of an interactive single-select conversation picker.
#[derive(Debug)]
enum PickSelection {
    /// An existing conversation was chosen.
    Existing(ConversationId),

    /// The "start a new conversation" item was chosen.
    New,
}

impl PickSelection {
    /// The chosen conversation ID, or `None` for the "start new" item.
    fn existing(self) -> Option<ConversationId> {
        match self {
            Self::Existing(id) => Some(id),
            Self::New => None,
        }
    }
}

/// Single-select interactive conversation picker.
///
/// When `allow_new` is set, a "start a new conversation" item is offered as the
/// first entry, so pressing Enter immediately selects it.
///
/// Errors with [`Error::NotFound`] when the filter matches nothing — no prompt
/// is shown in that case, so there is nothing for the user to decline.
fn pick_conversation(
    workspace: &Workspace,
    session: Option<&Session>,
    filter: &PickerFilter,
    allow_new: bool,
) -> Result<PickSelection> {
    let items = build_picker_items(workspace, session, filter);
    if items.is_empty() && !allow_new {
        return Err(no_candidates(filter));
    }

    let mut labels: Vec<String> = items.iter().map(|(_, l)| l.clone()).collect();
    if allow_new {
        labels.insert(0, NEW_CONVERSATION_LABEL.to_owned());
    }

    let mut writer = io::stderr();
    #[expect(
        clippy::disallowed_types,
        reason = "T-21aem2e: not yet opened through jp_inquire"
    )]
    let mut prompt = inquire::Select::new("Select a conversation", labels);
    if let Some(query) = &filter.query {
        prompt = prompt.with_starting_filter_input(query);
    }
    let selected = prompt
        .prompt_with_writer(&mut writer)
        .map_err(declined_or_failed)?;

    if allow_new && selected == NEW_CONVERSATION_LABEL {
        return Ok(PickSelection::New);
    }

    items
        .iter()
        .find(|(_, l)| *l == selected)
        .map(|(id, _)| PickSelection::Existing(*id))
        .ok_or(Error::NoConversationSelected)
}

/// Build picker items from archived conversations.
///
/// Sorted by `archived_at` descending (most recently archived first).
fn build_archived_picker_items(
    workspace: &Workspace,
    filter: &PickerFilter,
) -> Vec<(ConversationId, String)> {
    use chrono::{DateTime, Utc};

    let mut rows: Vec<(PickerRow, Option<DateTime<Utc>>)> = workspace
        .archived_conversations()
        .filter(|(id, _, _)| filter.candidate_ids.as_ref().is_none_or(|s| s.contains(id)))
        .map(|(id, c, _)| {
            let row = PickerRow {
                id,
                time_str: format_relative(c.archived_at),
                title: c.title.clone(),
            };
            (row, c.archived_at)
        })
        .collect();

    let time_width = rows
        .iter()
        .map(|(r, _)| r.time_str.len())
        .max()
        .unwrap_or(0);

    let mut items: Vec<(ConversationId, String, Option<DateTime<Utc>>)> = rows
        .drain(..)
        .map(|(r, archived_at)| {
            let label = format_picker_label(&r, time_width);
            (r.id, label, archived_at)
        })
        .collect();

    items.sort_by(|a, b| match (b.2, a.2) {
        (Some(b_t), Some(a_t)) => b_t.cmp(&a_t),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b.0.cmp(&a.0),
    });

    items
        .into_iter()
        .map(|(id, label, _)| (id, label))
        .collect()
}

pub(crate) fn resolve_archived_picker(
    workspace: &Workspace,
    filter: &PickerFilter,
    grammar: TargetGrammar,
    interactive: bool,
) -> Result<ConversationId> {
    if !interactive {
        return Err(grammar.into());
    }

    let items = build_archived_picker_items(workspace, filter);
    if items.is_empty() {
        return Err(Error::NotFound(
            "conversation",
            "no archived conversations".into(),
        ));
    }

    let labels: Vec<String> = items.iter().map(|(_, l)| l.clone()).collect();
    let mut writer = io::stderr();
    #[expect(
        clippy::disallowed_types,
        reason = "T-21aem2e: not yet opened through jp_inquire"
    )]
    let mut prompt = inquire::Select::new("Select an archived conversation", labels);
    if let Some(query) = &filter.query {
        prompt = prompt.with_starting_filter_input(query);
    }
    let selected = prompt
        .prompt_with_writer(&mut writer)
        .map_err(declined_or_failed)?;

    items
        .iter()
        .find(|(_, l)| *l == selected)
        .map(|(id, _)| *id)
        .ok_or(Error::NoConversationSelected)
}

fn resolve_archived_multi_picker(
    workspace: &Workspace,
    filter: &PickerFilter,
    grammar: TargetGrammar,
    interactive: bool,
) -> Result<Vec<ConversationId>> {
    if !interactive {
        return Err(grammar.into());
    }

    let items = build_archived_picker_items(workspace, filter);
    if items.is_empty() {
        return Err(Error::NotFound(
            "conversation",
            "no archived conversations".into(),
        ));
    }

    let labels: Vec<String> = items.iter().map(|(_, l)| l.clone()).collect();
    let mut writer = io::stderr();
    #[expect(
        clippy::disallowed_types,
        reason = "T-21aem2e: not yet opened through jp_inquire"
    )]
    let mut prompt = inquire::MultiSelect::new("Select archived conversations", labels);
    if let Some(query) = &filter.query {
        prompt = prompt.with_starting_filter_input(query);
    }
    let selected = prompt
        .prompt_with_writer(&mut writer)
        .map_err(declined_or_failed)?;

    let ids: Vec<_> = items
        .iter()
        .filter(|(_, l)| selected.contains(l))
        .map(|(id, _)| *id)
        .collect();

    if ids.is_empty() {
        return Err(Error::NoConversationSelected);
    }
    Ok(ids)
}

/// Multi-select interactive conversation picker.
///
/// Errors with [`Error::NotFound`] when the filter matches nothing, and with
/// [`Error::NoConversationSelected`] when the user submits an empty selection.
fn pick_conversations(
    workspace: &Workspace,
    session: Option<&Session>,
    filter: &PickerFilter,
) -> Result<Vec<ConversationId>> {
    let items = build_picker_items(workspace, session, filter);
    if items.is_empty() {
        return Err(no_candidates(filter));
    }

    let labels: Vec<String> = items.iter().map(|(_, l)| l.clone()).collect();
    let mut writer = io::stderr();
    #[expect(
        clippy::disallowed_types,
        reason = "T-21aem2e: not yet opened through jp_inquire"
    )]
    let mut prompt = inquire::MultiSelect::new("Select conversations", labels);
    if let Some(query) = &filter.query {
        prompt = prompt.with_starting_filter_input(query);
    }
    let selected = prompt
        .prompt_with_writer(&mut writer)
        .map_err(declined_or_failed)?;

    let ids: Vec<_> = items
        .iter()
        .filter(|(_, l)| selected.contains(l))
        .map(|(id, _)| *id)
        .collect();

    if ids.is_empty() {
        return Err(Error::NoConversationSelected);
    }

    Ok(ids)
}

/// The error for a picker whose filter matched no conversations.
///
/// Names the set that came up empty, because a lookup that found nothing is a
/// different outcome from a prompt the user declined.
fn no_candidates(filter: &PickerFilter) -> Error {
    let missing = if filter.pinned {
        "no pinned conversations"
    } else if filter.session {
        "no conversations in this session"
    } else if filter.candidate_ids.is_some() {
        "no conversations match"
    } else {
        "no conversations exist"
    };

    Error::NotFound("conversation", missing.into())
}

/// Classify a prompt failure as the user declining or the prompt breaking.
///
/// `OperationCanceled` / `OperationInterrupted` are the user saying no (Esc,
/// Ctrl-C, or EOF).
/// Every other variant keeps its cause, so a broken terminal is reported as a
/// failure instead of a deliberate choice.
fn declined_or_failed(error: InquireError) -> Error {
    match error {
        InquireError::OperationCanceled | InquireError::OperationInterrupted => {
            Error::NoConversationSelected
        }
        error => Error::Inquire(error),
    }
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;
