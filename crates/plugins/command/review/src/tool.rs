//! Handlers for the `review_*` tools.
//!
//! Dispatched when the host's `init` message carries a [`ToolCall`] (`source =
//! "plugin.command.review.<name>"`).
//! `review_start` starts a review bound to the conversation the call comes
//! from.
//! `review_reply`, `review_apply`, `review_comment`, `review_move`, and
//! `review_rename` are accepted only from the conversation bound to the review
//! (or its currently running pass), and `review_propose` only from the
//! conversation of the delegated review running on it.
//! `review_apply` writes workspace files and `review_rename` reads the
//! destination file; both check paths against the call's access policy.
//! Each persists what it writes immediately under the review's lock, so partial
//! progress survives if the turn is stopped.
//! `review_show` and `review_diff` read a review, from its conversation or one
//! its delegated reviews run in.
//!
//! Tool calls run in the turn's checkout.
//! Every tool except `review_start` refuses a review belonging to another
//! checkout ([`ensure_same_checkout`]), because the files read and edited by
//! the turn do not match the review's checkout.
//!
//! When the review store is inside the workspace root, filesystem access checks
//! are enforced against [`ToolCall::access`]; stores in user-local data outside
//! the workspace root are accessed directly.
//! Files read by `review_start` are always checked against the access policy.

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use jp_plugin::message::{InitMessage, ToolAction, ToolCall};
use jp_review_api::Detail;
use jp_tool::{AccessPolicy, Action, Context as ToolContext, FsAccessError, Outcome};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::{
    anchor::{Anchor, Target},
    checkout::{Checkouts, LiveCheckout, NoHostRoots, StoreScope},
    cmd::{self, Context, Subject},
    comments,
    id::{CommentRef, ReviewId},
    model::{Content, NewComment, Reply, Review, Role, Status, Verdict},
    moves::Moved,
    options::Options,
    pass::PassRef,
    render,
    snapshot::Tree,
    store::{Blobs, Store, now},
    suggestion::Suggestion,
    text::{Range, Text},
    view,
};

mod renames;
mod suggestions;

/// The tools this plugin serves, by the name a `source` gives them.
pub(crate) const TOOLS: &[&str] = &[
    "apply", "comment", "diff", "move", "propose", "rename", "reply", "show", "start",
];

/// Answer one tool call.
///
/// Every failure becomes an error outcome, so the assistant reads what went
/// wrong and can correct the call.
pub(crate) fn run(init: &InitMessage, call: &ToolCall, options: &Options) -> Outcome {
    match answer(init, call, options) {
        Ok(content) => content.into(),
        Err(message) => Outcome::Error {
            message,
            trace: vec![],
            transient: true,
        },
    }
}

fn answer(init: &InitMessage, call: &ToolCall, options: &Options) -> Result<String, String> {
    if !TOOLS.contains(&call.name.as_str()) {
        return Err(format!(
            "`jp review` serves no tool named `{}`. It serves: {}.",
            call.name,
            TOOLS.join(", ")
        ));
    }
    if call.action == ToolAction::FormatArguments {
        return Err(format!(
            "`{}` has no preview of its own; style its parameters as `function_call` or `json` \
             rather than `tool`.",
            call.name
        ));
    }

    // A policy the plugin can't read refuses the call rather than reading as
    // unrestricted.
    let access = call
        .access
        .clone()
        .map(serde_json::from_value::<AccessPolicy>)
        .transpose()
        .map_err(|error| format!("The access policy for this call can't be read: {error}"))?;
    let policy = ToolContext {
        root: init.workspace.root.clone(),
        action: Action::Run,
        access,
        workspace_id: init.workspace.id.clone(),
        conversation_id: call.conversation.clone(),
    };

    let root = init.workspace.root.as_path();
    let dir = options.store_dir(root, init.paths.user_workspace.as_deref())?;
    check_access(&policy, call, root, &dir)?;
    // Tool calls have no host stdio channel for listing checkouts, and only
    // need to compare their own checkout key against the review's recorded key.
    let store = Store::new(dir);
    let scope = StoreScope::of(options.dir.as_deref(), root, &store);
    let checkouts = Checkouts::new(LiveCheckout::from_init(init), scope, Box::new(NoHostRoots));
    if call.name == "start" {
        let ctx = Context::at_root(init, options, store, &checkouts);
        return start(&ctx, call, &policy, &arguments(&call.arguments)?);
    }
    if call.name == "rename" {
        let ctx = Context::at_root(init, options, store, &checkouts);
        return renames::rename(&ctx, call, &policy, &arguments(&call.arguments)?);
    }

    let writer = Writer {
        root,
        store,
        options,
        conversation: &call.conversation,
        checkouts: &checkouts,
    };

    writer.answer(call, &policy)
}

/// Return an error if `review` belongs to a checkout other than
/// `checkouts.here()`.
///
/// Reviews without a recorded checkout are accepted.
fn ensure_same_checkout(
    checkouts: &Checkouts<'_>,
    review: &Review,
    id: ReviewId,
) -> Result<(), String> {
    let Some(other) = checkouts.other_checkout(review.checkout.as_ref()) else {
        return Ok(());
    };

    let here = &checkouts.here().checkout.name;
    let expected = &other.name;
    Err(format!(
        "{id} belongs to checkout `{expected}`, but this turn is running in checkout `{here}`. \
         Files in `{here}` are not under review; run passes for {id} from `{expected}`."
    ))
}

/// Refuse a call whose access policy doesn't let it write to the review store,
/// when the store is inside the workspace.
fn check_access(
    policy: &ToolContext,
    call: &ToolCall,
    root: &Utf8Path,
    dir: &Utf8Path,
) -> Result<(), String> {
    let Ok(store) = dir.strip_prefix(root) else {
        return Ok(());
    };

    let name = call.name.as_str();
    if matches!(name, "show" | "diff") {
        return policy
            .check_read(store)
            .map(drop)
            .map_err(|error| format!("`{name}` can't read the review store: {error}"));
    }
    let refused =
        |error: FsAccessError| format!("`{name}` can't write to the review store: {error}");
    policy.check_read(store).map_err(refused)?;
    policy.check_update(store).map_err(refused)?;
    // A comment, and a reply saying where its change is, can record a new
    // version, whose contents are new blobs; a review started is a new
    // directory. A proposal is anchored to a version already recorded.
    let records = match name {
        "reply" => call.arguments.contains_key("lines"),
        "propose" => false,
        _ => true,
    };
    if records {
        policy.check_create(store).map_err(refused)?;
    }

    Ok(())
}

/// Start a review of the files in `args`, bound to the calling conversation,
/// and return the confirmation message and review URL or server instructions.
///
/// File paths are resolved relative to the workspace root and must be readable
/// under the tool call's access policy.
/// The review is assigned to the checkout the turn runs in.
fn start(
    ctx: &Context<'_>,
    call: &ToolCall,
    policy: &ToolContext,
    args: &StartArguments,
) -> Result<String, String> {
    // Stored as the host wrote it: tool calls from the conversation are later
    // admitted by comparing against this text.
    if call.conversation.is_empty() {
        return Err(
            "`start` binds the review to the conversation it is called from, and this call comes \
             from none."
                .to_owned(),
        );
    }
    if args.files.is_empty() {
        return Err("`files` names no file to review.".to_owned());
    }

    let paths = cmd::resolve_files(ctx, &args.files)?;
    for path in &paths {
        policy
            .check_read(Utf8Path::new(path))
            .map_err(|error| format!("`start` can't read {path}: {error}"))?;
    }

    let subject = Subject::Files {
        paths: &paths,
        base: ctx.options.base.as_deref(),
    };
    let (id, review) = cmd::create(
        ctx,
        ctx.checkouts.here(),
        subject,
        args.title.as_deref(),
        Some(&call.conversation),
    )?;
    let latest = review.latest().map_or(0, |latest| latest.number);

    Ok(format!(
        "Started {id} of {}, at version {latest}; its passes run in this conversation.\n{}",
        review.latest_files().join(", "),
        where_to_read(&ctx.store, id)
    ))
}

/// Format instructions for opening review `id` at the running server's URL, or
/// for starting a server if none is running.
///
/// If querying the store's server state fails, falls back to the no-server
/// instructions because the review has already been persisted.
fn where_to_read(store: &Store, id: ReviewId) -> String {
    match store.server() {
        Ok(Some(base)) if !base.is_empty() => {
            format!("The reviewer reads it at {base}/reviews/{id}.")
        }
        Ok(Some(_)) => format!(
            "`jp review serve` is starting; the reviewer opens it with `jp review open {id}`."
        ),
        Ok(None) | Err(_) => format!(
            "No `jp review serve` runs for this workspace's reviews; the reviewer starts one with \
             `jp review serve`, then opens it with `jp review open {id}`."
        ),
    }
}

/// A call's arguments, read into what its tool takes.
fn arguments<T: DeserializeOwned>(arguments: &Map<String, Value>) -> Result<T, String> {
    serde_json::from_value(Value::Object(arguments.clone()))
        .map_err(|error| format!("The arguments don't fit the tool: {error}."))
}

/// What `review_reply` takes.
#[derive(Debug, Deserialize)]
struct ReplyArguments {
    comment: String,

    #[serde(default)]
    verdict: Option<Verdict>,

    body: String,

    /// Tracked file containing the change, referenced passage, or text to
    /// replace; defaults to the comment's file when omitted.
    #[serde(default)]
    path: Option<String>,

    #[serde(default)]
    lines: Option<String>,

    #[serde(default)]
    quote: Option<String>,

    /// Replacement text for the range identified by `lines` and `quote` (used
    /// with verdict `suggest`, or without a verdict on an assistant-opened
    /// comment).
    #[serde(default)]
    suggestion: Option<String>,
}

/// How a reply uses the file range specified by `lines` and `quote`.
enum Site {
    /// Range modified by the assistant.
    Change,

    /// Passage referenced without editing.
    Reference,

    /// Target range for the suggested replacement text.
    Suggestion(String),
}

impl Site {
    /// Classify a reply's target range from its `verdict`, `suggestion`, and
    /// whether `lines` was provided.
    ///
    /// A verdictless reply (to an assistant-opened comment) may record a file
    /// change or attach a `suggestion`; only an explicit non-mutating verdict
    /// records a reference.
    /// Returns an error for invalid combinations of `verdict`, `suggestion`,
    /// and `lines`.
    fn of(
        verdict: Option<Verdict>,
        suggestion: Option<String>,
        has_lines: bool,
    ) -> Result<Self, String> {
        match (verdict, suggestion) {
            (Some(Verdict::Suggest) | None, Some(replacement)) if has_lines => {
                Ok(Self::Suggestion(replacement))
            }
            (Some(Verdict::Suggest) | None, Some(_)) => Err("`suggestion` requires `lines` to \
                                                             identify the range to replace (and \
                                                             optionally `quote` to narrow it to \
                                                             columns)."
                .to_owned()),
            (Some(Verdict::Suggest), None) => Err("The verdict `suggest` requires `suggestion` \
                                                   and `lines`; to describe a change in words \
                                                   instead, reply with verdict `ask`."
                .to_owned()),
            (Some(_), Some(_)) => Err("`suggestion` can only be used with verdict `suggest` (or \
                                       without a verdict on a comment you opened). For other \
                                       verdicts, edit the file directly and point at the \
                                       modified range with `lines`."
                .to_owned()),
            (Some(verdict), None) if !verdict.changes() => Ok(Self::Reference),
            (_, None) => Ok(Self::Change),
        }
    }

    /// Return the phrase describing this anchor in the tool result message.
    fn label(&self) -> &'static str {
        match self {
            Self::Change => "the change is at",
            Self::Reference => "it refers to",
            Self::Suggestion(_) => "it suggests a change to",
        }
    }

    /// Store `anchor` on the matching field of `reply`.
    fn record(self, reply: &mut Reply, anchor: Option<Anchor>) {
        match self {
            Self::Change => reply.change = anchor,
            Self::Reference => reply.reference = anchor,
            Self::Suggestion(replacement) => {
                reply.suggestion = anchor.map(|anchor| Suggestion::new(anchor, replacement));
            }
        }
    }
}

/// Parse `lines`, `path`, and `quote` from `review_reply` into a [`Place`].
///
/// Leaves `path` unset when omitted so the caller can default it to the
/// comment's file after loading the review.
fn reply_place(
    lines: Option<&str>,
    path: Option<String>,
    quote: Option<String>,
) -> Result<Option<Place>, String> {
    match lines {
        Some(lines) => Ok(Some(Place {
            path,
            lines: Some(whole_lines(lines)?),
            quote,
        })),
        None if path.is_some() || quote.is_some() => Err("`path` and `quote` require `lines` to \
                                                          anchor the change or referenced \
                                                          passage."
            .to_owned()),
        None => Ok(None),
    }
}

/// What `review_start` takes.
#[derive(Debug, Deserialize)]
struct StartArguments {
    files: Vec<String>,

    #[serde(default)]
    title: Option<String>,
}

/// What `review_propose` takes.
#[derive(Debug, Deserialize)]
struct ProposeArguments {
    review: String,

    #[serde(default)]
    path: Option<String>,

    #[serde(default)]
    lines: Option<String>,

    #[serde(default)]
    quote: Option<String>,

    #[serde(default)]
    body: String,

    #[serde(default)]
    suggestion: Option<String>,

    /// The comment whose thread the proposal replies in, `R-1h4k2m9#2`.
    #[serde(default)]
    comment: Option<String>,
}

/// What `review_show` takes.
#[derive(Debug, Deserialize)]
struct ShowArguments {
    review: String,

    /// One comment, `R-1h4k2m9#2`, to show in full.
    #[serde(default)]
    comment: Option<String>,
}

/// What `review_diff` takes.
#[derive(Debug, Deserialize)]
struct DiffArguments {
    review: String,

    #[serde(default)]
    from: Option<u32>,

    #[serde(default)]
    to: Option<u32>,

    #[serde(default)]
    pass: Option<u32>,

    #[serde(default)]
    path: Option<String>,
}

/// Arguments for the `review_move` tool.
#[derive(Debug, Deserialize)]
struct MoveArguments {
    comment: String,

    /// Tracked file to move the comment to; defaults to the comment's current
    /// file.
    #[serde(default)]
    path: Option<String>,

    lines: String,

    #[serde(default)]
    quote: Option<String>,
}

/// What `review_comment` takes.
#[derive(Debug, Deserialize)]
struct CommentArguments {
    review: String,

    #[serde(default)]
    path: Option<String>,

    #[serde(default)]
    lines: Option<String>,

    #[serde(default)]
    quote: Option<String>,

    body: String,
}

/// What a call writes with: the review store, and who it writes as.
struct Writer<'a> {
    /// Root directory of the turn's checkout; review file paths are relative to
    /// it.
    root: &'a Utf8Path,

    store: Store,
    options: &'a Options,

    /// The conversation the call comes from, as JP prints it.
    conversation: &'a str,

    checkouts: &'a Checkouts<'a>,
}

impl Writer<'_> {
    /// Return a [`Tree`] handle for snapshotting working-tree files.
    fn tree(&self) -> Tree<'_> {
        Tree::new(self.root, self.options, self.store.dir())
    }

    /// Dispatch `call` to the matching review tool handler under `policy`.
    fn answer(&self, call: &ToolCall, policy: &ToolContext) -> Result<String, String> {
        match call.name.as_str() {
            "reply" => self.reply(arguments(&call.arguments)?),
            "apply" => self.apply(policy, &arguments(&call.arguments)?),
            "propose" => self.propose(arguments(&call.arguments)?),
            "show" => self.show(&arguments(&call.arguments)?),
            "diff" => self.diff(&arguments(&call.arguments)?),
            "move" => self.move_comment(arguments(&call.arguments)?),
            _ => self.comment(arguments(&call.arguments)?),
        }
    }

    /// Return an error if `review` belongs to a different checkout from the
    /// turn's checkout ([`ensure_same_checkout`]).
    fn ensure_same_checkout(&self, review: &Review, id: ReviewId) -> Result<(), String> {
        ensure_same_checkout(self.checkouts, review, id)
    }

    /// Record the assistant's reply to a comment.
    ///
    /// When `lines` is provided, snapshots the working tree as a new version if
    /// it differs from the latest version and anchors the reply to those lines
    /// as a change (for `accept`/`amend` or verdictless replies), as a
    /// reference (for verdicts that make no change), or as the range its
    /// suggestion replaces (for `suggest`).
    fn reply(&self, args: ReplyArguments) -> Result<String, String> {
        let comment: CommentRef = args.comment.parse()?;
        let body = bounded(&args.body, self.options.max_chars)?;
        let site = Site::of(args.verdict, args.suggestion, args.lines.is_some())?;
        let what = site.label();
        let place = reply_place(args.lines.as_deref(), args.path, args.quote)?;
        let at = now();

        let id = comment.review;
        let anchor = self.store.update(id, |review, blobs| {
            self.ensure_same_checkout(review, id)?;
            admit(review, id, self.conversation)?;
            let anchor = place
                .map(|place| self.place_at(review, blobs, comment, place, at))
                .transpose()?;
            let mut reply = Reply {
                role: Role::Assistant,
                author: self.options.assistant.clone(),
                created_at: at,
                body,
                verdict: args.verdict,
                pass: None,
                change: None,
                reference: None,
                proposed: None,
                suggestion: None,
            };
            site.record(&mut reply, anchor.clone());
            review
                .answer(comment.number, reply)
                .map_err(|refusal| refusal.message(id))?;

            Ok::<_, String>(anchor)
        })?;

        let verdict = args
            .verdict
            .map_or_else(String::new, |verdict| format!(", {verdict}"));
        let at = anchor.map_or_else(String::new, |anchor| {
            format!("; {what} {}", render::written(&anchor))
        });
        Ok(format!("Replied to {comment}{verdict}{at}."))
    }

    /// Snapshot the working tree (if modified) and resolve `place` to an
    /// [`Anchor`] for the passage referenced or changed by a reply to
    /// `comment`.
    ///
    /// Defaults `place.path` to `comment`'s file when omitted, following
    /// renames to the current version.
    fn place_at(
        &self,
        review: &mut Review,
        blobs: &Blobs,
        comment: CommentRef,
        mut place: Place,
        at: DateTime<Utc>,
    ) -> Result<Anchor, String> {
        let on = review
            .comment(comment.number)
            .map_err(|refusal| refusal.message(comment.review))?
            .content
            .anchor
            .clone();
        if place.path.is_none() && on.target == Target::Review {
            return Err(format!(
                "{comment} is on the review as a whole; name the file with `path`."
            ));
        }
        review
            .writable()
            .map_err(|refusal| refusal.message(comment.review))?;
        let version = self.tree().record(review, blobs, at)?;
        if let (None, Target::File(path) | Target::Range(path, _)) = (&place.path, &on.target) {
            let target_path = review.path_in(on.version, path, version);
            place.path = Some(target_path.unwrap_or_else(|| path.clone()));
        }

        Ok(Anchor {
            version,
            target: place.target(self.root, review, blobs, version)?,
        })
    }

    /// Move a sent comment to updated text on behalf of the assistant,
    /// recording the previous anchor in its thread.
    ///
    /// Line numbers refer to the current working tree, which is snapshotted as
    /// a new version first if it differs from the latest version.
    fn move_comment(&self, args: MoveArguments) -> Result<String, String> {
        let comment: CommentRef = args.comment.parse()?;
        let place = Place {
            path: args.path,
            lines: Some(whole_lines(&args.lines)?),
            quote: args.quote,
        };
        let at = now();

        let id = comment.review;
        let (moved, anchor) = self.store.update(id, |review, blobs| {
            self.ensure_same_checkout(review, id)?;
            admit(review, id, self.conversation)?;
            let anchor = self.place_at(review, blobs, comment, place, at)?;
            let moved = review
                .move_comment(
                    comment.number,
                    anchor.clone(),
                    (Role::Assistant, self.options.assistant.clone()),
                    at,
                )
                .map_err(|refusal| refusal.message(id))?;

            Ok::<_, String>((moved, anchor))
        })?;

        let on = render::written(&anchor);
        Ok(match moved {
            Moved::Unchanged => format!("{comment} is already on {on}."),
            Moved::Draft | Moved::Sent => format!("Moved {comment} to {on}."),
        })
    }

    /// Open a comment of the assistant's.
    ///
    /// Its lines count in the working tree, which is recorded as a new version
    /// first when it changed since the latest.
    fn comment(&self, args: CommentArguments) -> Result<String, String> {
        let id: ReviewId = args.review.parse().map_err(|error| format!("{error}"))?;
        let body = bounded(&args.body, self.options.max_chars)?;
        let place = Place::read(args.path, args.lines.as_deref(), args.quote)?;
        let at = now();

        let (number, anchor) = self.store.update(id, |review, blobs| {
            self.ensure_same_checkout(review, id)?;
            admit(review, id, self.conversation)?;
            review.writable().map_err(|refusal| refusal.message(id))?;
            let version = self.tree().record(review, blobs, at)?;
            let anchor = Anchor {
                version,
                target: place.target(self.root, review, blobs, version)?,
            };
            let number = review
                .add_comment(NewComment {
                    role: Role::Assistant,
                    author: self.options.assistant.clone(),
                    created_at: at,
                    content: Content {
                        anchor: anchor.clone(),
                        body,
                        suggestion: None,
                        question: false,
                    },
                })
                .map_err(|refusal| refusal.message(id))?;

            Ok::<_, String>((number, anchor))
        })?;

        Ok(format!(
            "Opened {} on {}.",
            CommentRef { review: id, number },
            render::written(&anchor)
        ))
    }

    /// Write a proposal for the delegated review running in the call's
    /// conversation, under its profile's label.
    ///
    /// Its lines count in the version the delegated review started with, the
    /// one its message showed, whatever the working tree holds now.
    fn propose(&self, args: ProposeArguments) -> Result<String, String> {
        if args.comment.is_some() {
            return self.propose_reply(&args);
        }
        let id: ReviewId = args.review.parse().map_err(|error| format!("{error}"))?;
        let body = match (&args.suggestion, args.body.trim().is_empty()) {
            (Some(_), true) => String::new(),
            _ => bounded(&args.body, self.options.delegate.max_chars)?,
        };
        let place = Place::read(args.path, args.lines.as_deref(), args.quote)?;
        let at = now();

        let (number, anchor) = self.store.update(id, |review, blobs| {
            self.ensure_same_checkout(review, id)?;
            let (delegation, version, profile) = review
                .delegations
                .proposing(self.conversation)
                .map(|found| (found.number, found.version, found.profile.clone()))
                .ok_or_else(|| {
                    format!(
                        "No delegated review of {id} runs in this conversation; `review_propose` \
                         writes only during one."
                    )
                })?;
            let anchor = Anchor {
                version,
                target: place.target(self.root, review, blobs, version)?,
            };
            let number = review
                .propose(delegation, NewComment {
                    role: Role::Reviewer,
                    author: self.options.label(&profile),
                    created_at: at,
                    content: Content {
                        anchor: anchor.clone(),
                        body,
                        suggestion: args.suggestion,
                        question: false,
                    },
                })
                .map_err(|refusal| refusal.message(id))?;

            Ok::<_, String>((number, anchor))
        })?;

        Ok(format!(
            "Proposed {} on {}.",
            CommentRef { review: id, number },
            render::written(&anchor)
        ))
    }

    /// Write a proposal replying in the thread `args.comment` names, for the
    /// delegated review running in the call's conversation, under its profile's
    /// label; a reply has no place or suggestion of its own.
    fn propose_reply(&self, args: &ProposeArguments) -> Result<String, String> {
        let id: ReviewId = args.review.parse().map_err(|error| format!("{error}"))?;
        let thread: CommentRef = args.comment.as_deref().unwrap_or_default().parse()?;
        if thread.review != id {
            return Err(format!("{thread} is not in {id}."));
        }
        if args.path.is_some()
            || args.lines.is_some()
            || args.quote.is_some()
            || args.suggestion.is_some()
        {
            return Err(
                "A reply in a thread inherits its comment's anchor; omit `path`, `lines`, \
                 `quote`, and `suggestion`."
                    .to_owned(),
            );
        }
        let body = bounded(&args.body, self.options.delegate.max_chars)?;
        let at = now();

        let number = self.store.update(id, |review, _| {
            self.ensure_same_checkout(review, id)?;
            let (delegation, profile) = review
                .delegations
                .proposing(self.conversation)
                .map(|found| (found.number, found.profile.clone()))
                .ok_or_else(|| {
                    format!(
                        "No delegated review of {id} runs in this conversation; `review_propose` \
                         writes only during one."
                    )
                })?;
            let anchor = review
                .comment(thread.number)
                .map_err(|refusal| refusal.message(id))?
                .content
                .anchor
                .clone();

            review
                .propose_reply(delegation, thread.number, NewComment {
                    role: Role::Reviewer,
                    author: self.options.label(&profile),
                    created_at: at,
                    content: Content {
                        anchor,
                        body,
                        suggestion: None,
                        question: false,
                    },
                })
                .map_err(|refusal| refusal.message(id))
        })?;

        Ok(format!("Proposed {} as a reply in {thread}.", CommentRef {
            review: id,
            number
        }))
    }

    /// The review as `jp review show` prints it, or one comment's thread.
    ///
    /// Called from the conversation the passes run in, it shows only what the
    /// review sent there ([`sent_only`]); a delegate's conversation reads it
    /// all.
    /// A conversation recorded as both reads as the passes' conversation.
    fn show(&self, args: &ShowArguments) -> Result<String, String> {
        let id: ReviewId = args.review.parse().map_err(|error| format!("{error}"))?;
        let review = self.readable(id)?;
        let shown = cmd::version(id, &review, None)?;
        let texts = cmd::load(&self.store.blobs(id), view::blobs_needed(&review, shown))?;
        let mut detail = view::detail(id, &review, shown, &texts);
        let author = review.passes.conversation.as_deref() == Some(self.conversation);
        if author || !review.delegations.delegates_in(self.conversation) {
            sent_only(&mut detail);
        }

        let Some(comment) = &args.comment else {
            return Ok(render::detail(&detail));
        };
        let comment: CommentRef = comment.parse()?;
        detail
            .comments
            .iter()
            .find(|found| found.id == comment.to_string())
            .map(|found| render::comment(found, shown))
            .ok_or_else(|| format!("{id} holds no comment {comment}."))
    }

    /// What changed in the review's files between two versions, or across a
    /// pass, as a unified diff.
    fn diff(&self, args: &DiffArguments) -> Result<String, String> {
        let id: ReviewId = args.review.parse().map_err(|error| format!("{error}"))?;
        let review = self.readable(id)?;
        let span = if let Some(pass) = args.pass {
            review
                .passes
                .span(PassRef::Number(pass))
                .map_err(|why| why.message(id))?
                .1
        } else {
            let to = cmd::version(id, &review, args.to)?;
            let before = cmd::previous_version(&review, to);
            let from = cmd::version(id, &review, Some(args.from.unwrap_or(before)))?;
            [from, to]
        };
        let only = match &args.path {
            None => None,
            Some(typed) => {
                let files: Vec<String> = span
                    .into_iter()
                    .flat_map(|version| comments::paths_in_version(&review, version))
                    .collect();
                let path = review
                    .resolve_tracked_path(self.root, self.root, &files, typed)
                    .ok_or_else(|| format!("`{typed}` is not a file in {id}."))?;
                Some(path)
            }
        };

        let changes = cmd::changes(&self.store.blobs(id), id, &review, only.as_deref(), span)?;
        if changes.files.is_empty() {
            return Ok(format!(
                "Nothing changed from version {} to version {}.",
                span[0], span[1]
            ));
        }

        Ok(render::diff(&changes))
    }

    /// The review `id`, when the call comes from its conversation or one its
    /// delegated reviews run in.
    ///
    /// Read without settling a run left without an outcome: a read writes
    /// nothing, and the next writer records it as interrupted.
    fn readable(&self, id: ReviewId) -> Result<Review, String> {
        let review = self.store.peek(id)?;
        self.ensure_same_checkout(&review, id)?;
        if review.passes.admits(self.conversation)
            || review.delegations.delegates_in(self.conversation)
        {
            return Ok(review);
        }

        Err(format!(
            "{id} is read from its own conversation, or one its delegated reviews run in, and \
             this call comes from neither."
        ))
    }
}

/// `detail` as the conversation the passes run in may read it: the comments and
/// replies passes sent, and the assistant's own.
///
/// Proposals waiting or dismissed without being shared, the reviewer's unsent
/// drafts and draft replies, and the delegated reviews with their closing
/// messages stay with the reviewer until a pass sends what they answered.
/// A sent comment keeps the record of the delegated review that proposed it.
fn sent_only(detail: &mut Detail) {
    detail.comments.retain(|comment| {
        !matches!(
            comment.status,
            Status::Proposed | Status::Draft | Status::Dismissed
        )
    });
    for comment in &mut detail.comments {
        comment.draft_reply = None;
    }
    detail.delegations.clear();
}

/// Refuse a call that doesn't come from the review's conversation, or from the
/// conversation of the pass it is running.
fn admit(review: &Review, id: ReviewId, conversation: &str) -> Result<(), String> {
    if review.passes.admits(conversation) {
        return Ok(());
    }

    let from = if conversation.is_empty() {
        "no conversation".to_owned()
    } else {
        conversation.to_owned()
    };

    Err(match &review.passes.conversation {
        Some(own) => format!("{id} runs its passes in {own}, and this call comes from {from}."),
        None => format!("{id} has no conversation yet; its first pass gives it one."),
    })
}

/// `body`, trimmed, refused when empty or longer than `max` characters.
fn bounded(body: &str, max: usize) -> Result<String, String> {
    let body = body.trim();
    let count = body.chars().count();
    if count == 0 {
        return Err("`body` is empty.".to_owned());
    }
    if count > max {
        return Err(format!(
            "`body` holds {count} characters, and a reply or comment holds at most {max}. Say it \
             in fewer words."
        ));
    }

    Ok(body.to_owned())
}

/// Where `review_comment` puts its comment, as its arguments name it.
struct Place {
    path: Option<String>,
    lines: Option<Range>,
    quote: Option<String>,
}

impl Place {
    /// Read the arguments naming the place: `lines` need a `path`, and a
    /// `quote` narrows `lines`.
    fn read(
        path: Option<String>,
        lines: Option<&str>,
        quote: Option<String>,
    ) -> Result<Self, String> {
        let lines = lines.map(whole_lines).transpose()?;
        match (&path, &lines, &quote) {
            (None, Some(_), _) => Err("`lines` needs `path`, the file they are in.".to_owned()),
            (_, None, Some(_)) => Err("`quote` narrows `lines`; give `lines` too.".to_owned()),
            _ => Ok(Self { path, lines, quote }),
        }
    }

    /// What the comment is on in `version` of `review`.
    fn target(
        self,
        root: &Utf8Path,
        review: &Review,
        blobs: &Blobs,
        version: u32,
    ) -> Result<Target, String> {
        let Some(typed) = self.path else {
            return Ok(Target::Review);
        };
        let files = comments::paths_in_version(review, version);
        let path = review
            .resolve_tracked_path(root, root, &files, &typed)
            .ok_or_else(|| {
                format!(
                    "`{typed}` is not a file in the review, which tracks {}.",
                    files.join(", ")
                )
            })?;

        match (
            comments::target(review, blobs, version, path, self.lines)?,
            self.quote,
        ) {
            (Target::Range(path, lines), Some(quote)) => {
                let name = review.blob(version, &path).unwrap_or_default();
                let range = Text::new(&blobs.get(name)?).narrow(lines, &quote)?;
                Ok(Target::Range(path, range))
            }
            (target, _) => Ok(target),
        }
    }
}

/// `lines`, a line or a range of whole lines: `42` or `42-45`.
fn whole_lines(lines: &str) -> Result<Range, String> {
    match lines.parse::<Range>()? {
        whole @ Range::Lines { .. } => Ok(whole),
        Range::Span { .. } => Err(format!(
            "`lines` takes a line, `42`, or lines, `42-45`, not `{lines}`; narrow them to the \
             text you mean with `quote`."
        )),
    }
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
