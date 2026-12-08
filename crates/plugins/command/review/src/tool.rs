//! Handlers for the `review_reply`, `review_comment`, and `review_start` tools.
//!
//! Dispatched when the host's `init` message carries a [`ToolCall`] (`source =
//! "plugin.command.review.<name>"`).
//! `review_start` starts a review bound to the conversation the call comes
//! from.
//! The other two are accepted only from the conversation bound to the review
//! (or its currently running pass), and persist each reply or comment
//! immediately under the review's lock so partial progress survives if the turn
//! is stopped.
//!
//! When the review store is inside the workspace root, filesystem access checks
//! are enforced against [`ToolCall::access`]; stores in user-local data outside
//! the workspace root are accessed directly.
//! Files read by `review_start` are always checked against the access policy.

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use jp_plugin::message::{InitMessage, ToolAction, ToolCall};
use jp_tool::{AccessPolicy, Action, Context as ToolContext, FsAccessError, Outcome};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::{
    anchor::{Anchor, Target},
    cmd::{self, Context},
    comments,
    id::{CommentRef, ReviewId},
    model::{Content, NewComment, Reply, Review, Role, Verdict},
    options::Options,
    paths, render, snapshot,
    store::{Blobs, Store, now},
    text::{Range, Text},
};

/// The tools this plugin serves, by the name a `source` gives them.
pub(crate) const TOOLS: &[&str] = &["comment", "reply", "start"];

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
    if call.name == "start" {
        return start(init, call, options, &policy, &arguments(&call.arguments)?);
    }

    let writer = Writer {
        root,
        store: Store::new(dir),
        options,
        conversation: &call.conversation,
    };
    match call.name.as_str() {
        "reply" => writer.reply(arguments(&call.arguments)?),
        _ => writer.comment(arguments(&call.arguments)?),
    }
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

    let refused =
        |error: FsAccessError| format!("`{}` can't write to the review store: {error}", call.name);
    policy.check_read(store).map_err(refused)?;
    policy.check_update(store).map_err(refused)?;
    // A comment, and a reply saying where its change is, can record a new
    // version, whose contents are new blobs; a review started is a new
    // directory.
    let records = call.name != "reply" || call.arguments.contains_key("lines");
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
fn start(
    init: &InitMessage,
    call: &ToolCall,
    options: &Options,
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

    let ctx = Context::at_root(init, options)?;
    let paths = cmd::resolve_files(&ctx, &args.files)?;
    for path in &paths {
        policy
            .check_read(Utf8Path::new(path))
            .map_err(|error| format!("`start` can't read {path}: {error}"))?;
    }

    let (id, review) = cmd::create(
        &ctx,
        paths,
        args.title.as_deref(),
        options.base.as_deref(),
        Some(&call.conversation),
    )?;
    let latest = review.latest().map_or(0, |latest| latest.number);

    Ok(format!(
        "Started {id} of {}, at version {latest}; its passes run in this conversation.\n{}",
        review.paths.join(", "),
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

    /// Tracked file containing the change; defaults to the comment's file when
    /// omitted.
    #[serde(default)]
    path: Option<String>,

    #[serde(default)]
    lines: Option<String>,

    #[serde(default)]
    quote: Option<String>,
}

/// What `review_start` takes.
#[derive(Debug, Deserialize)]
struct StartArguments {
    files: Vec<String>,

    #[serde(default)]
    title: Option<String>,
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
    /// The workspace root, which a review's file paths are relative to.
    root: &'a Utf8Path,

    store: Store,
    options: &'a Options,

    /// The conversation the call comes from, as JP prints it.
    conversation: &'a str,
}

impl Writer<'_> {
    /// Record the assistant's reply to a comment.
    ///
    /// When `lines` is provided, snapshots the working tree as a new version if
    /// it differs from the latest version and anchors the reply's change to
    /// those lines.
    fn reply(&self, args: ReplyArguments) -> Result<String, String> {
        let comment: CommentRef = args.comment.parse()?;
        let body = bounded(&args.body, self.options.max_chars)?;
        // The path defaults to the comment's file, which the review names, so
        // the place is read once the review is.
        let place = match args.lines.as_deref() {
            Some(lines) => Some(Place {
                path: args.path,
                lines: Some(whole_lines(lines)?),
                quote: args.quote,
            }),
            None if args.path.is_some() || args.quote.is_some() => {
                return Err(
                    "`path` and `quote` say where the change is along with `lines`; give `lines` \
                     too."
                        .to_owned(),
                );
            }
            None => None,
        };
        let at = now();

        let id = comment.review;
        let change = self.store.update(id, |review, blobs| {
            admit(review, id, self.conversation)?;
            let change = place
                .map(|place| self.change_at(review, blobs, comment, place, at))
                .transpose()?;
            let reply = Reply {
                role: Role::Assistant,
                author: self.options.assistant.clone(),
                created_at: at,
                body,
                verdict: args.verdict,
                pass: None,
                change: change.clone(),
            };
            review
                .answer(comment.number, reply)
                .map_err(|refusal| refusal.message(id))?;

            Ok::<_, String>(change)
        })?;

        let verdict = args
            .verdict
            .map_or_else(String::new, |verdict| format!(", {verdict}"));
        let change = change.map_or_else(String::new, |anchor| {
            format!("; the change is at {}", render::written(&anchor))
        });
        Ok(format!("Replied to {comment}{verdict}{change}."))
    }

    /// Snapshot the working tree (if modified) and resolve `place` to an
    /// [`Anchor`] for the change made by a reply to `comment`.
    ///
    /// Defaults `place.path` to `comment`'s file when omitted.
    fn change_at(
        &self,
        review: &mut Review,
        blobs: &Blobs,
        comment: CommentRef,
        mut place: Place,
        at: DateTime<Utc>,
    ) -> Result<Anchor, String> {
        if place.path.is_none() {
            let on = review
                .comment(comment.number)
                .map_err(|refusal| refusal.message(comment.review))?;
            place.path = match &on.content.anchor.target {
                Target::File(path) | Target::Range(path, _) => Some(path.clone()),
                Target::Review => {
                    return Err(format!(
                        "{comment} is on the review as a whole; name the file the change is in \
                         with `path`."
                    ));
                }
            };
        }
        review
            .writable()
            .map_err(|refusal| refusal.message(comment.review))?;
        let version = snapshot::record(self.root, review, blobs, at)?;

        Ok(Anchor {
            version,
            target: place.target(self.root, review, blobs, version)?,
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
            admit(review, id, self.conversation)?;
            review.writable().map_err(|refusal| refusal.message(id))?;
            let version = snapshot::record(self.root, review, blobs, at)?;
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
        let path = paths::tracked(root, root, &review.paths, &typed).ok_or_else(|| {
            format!(
                "`{typed}` is not a file in the review, which tracks {}.",
                review.paths.join(", ")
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
