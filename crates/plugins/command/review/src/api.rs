//! Transport-independent handlers for the `jp review serve` JSON HTTP API.
//!
//! Each endpoint function takes a parsed request and returns a [`Reply`] or an
//! [`ApiError`] with an HTTP status code and `{"error": "..."}` body.
//! Requests and answers are `jp_review_api`'s types, which a browser client
//! shares.
//! Where an endpoint corresponds to a CLI command, the response matches the
//! JSON emitted by `jp -F json review`.
//! All handlers perform synchronous store I/O and are run on blocking threads
//! by `server`.
//!
//! For browser clients, [`AnchorRequest`] accepts UTF-8 byte offsets (`bytes`)
//! in addition to line/column ranges, and projected anchors include byte
//! offsets alongside line/column ranges.
//!
//! [`progress`] implements endpoints for recording approvals and read progress,
//! and [`renames`] implements the endpoint for recording tracked-file renames.
//!
//! The server handles reviews across all checkouts of the workspace.
//! Endpoints that read or write review files operate on the review's own
//! checkout ([`Context::checkout_root`]), and expose checkouts by directory
//! name rather than filesystem path ([`checkouts`]).

pub(crate) mod checkouts;
pub(crate) mod progress;
pub(crate) mod renames;

use std::sync::Arc;

use axum::http::StatusCode;
use camino::Utf8Path;
use chrono::{DateTime, Utc};
use doc::{author, heading::headings};
use jp_plugin::message::OutputFormat;
use jp_review_api::{
    AnchorRequest, AnswerRequest, DelegationRequest, DetailQuery, DetailReply, DiffQuery,
    EditRequest, ErrorBody, FileQuery, FileReply, Format, Heading, Listing, NewCommentRequest,
    NewReview, PassRequest, Recorded, ReplyRequest, Resolved, RunKind, Running, SettleRequest,
    Settled, StopRequest, Unreadable, WithdrawQuery, Withdrawal,
};
use serde::Serialize;
use serde_json::Value;

use crate::{
    anchor::{Anchor, Target},
    checkout::{self, Checkouts},
    cmd::{self, Context, Subject, load, to_json},
    comments, delegate,
    delegation::Answer,
    id::{CommentRef, Conversation, ReviewId},
    model::{self, Content, Edit, Failure, NewComment, Refusal, Review, Role, Why},
    options::Options,
    pass::{PassRef, Unspanned},
    renames::RenameRefusal,
    snapshot::{self, Tree},
    store::{Blobs, Store, now},
    submit::{self, Request, Run},
    suggested,
    text::{Range, Text},
    view::{self, Texts},
};

/// Shared workspace state for HTTP API handlers.
pub(crate) struct Workspace {
    pub config: Value,
    pub options: Options,
    pub store: Store,

    /// Workspace checkouts viewed from the server's checkout; shared across
    /// server config reloads so cached checkout lookups persist across
    /// requests.
    pub checkouts: Arc<Checkouts<'static>>,
}

impl Workspace {
    /// Root directory of the checkout the server runs in.
    pub(crate) fn root(&self) -> &Utf8Path {
        &self.checkouts.here().root
    }

    /// Directory name of the checkout the server runs in.
    pub(crate) fn name(&self) -> &str {
        &self.checkouts.here().checkout.name
    }

    /// Build a command [`Context`] rooted at the server's checkout, with JSON
    /// output.
    pub(crate) fn context(&self) -> Context<'_> {
        Context {
            root: self.root().to_owned(),
            cwd: self.root().to_owned(),
            config: &self.config,
            options: &self.options,
            store: self.store.clone(),
            checkouts: &self.checkouts,
            format: OutputFormat::Json,
        }
    }
}

/// Successful HTTP API response: status code and serialized JSON body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reply {
    pub status: StatusCode,
    pub json: String,
}

impl Reply {
    /// Serialize `value` as a JSON response with `status`.
    // Do not add an `ok` constructor: rustqual matches `.ok()` calls with
    // uninferred receiver types (such as `env::var(..).ok()`) against any
    // inherent method named `ok` in the workspace, reclassifying those callers
    // as `Integration` and flagging their `unsafe` blocks as `CX-006`.
    pub(crate) fn new(status: StatusCode, value: &impl Serialize) -> Result<Self, ApiError> {
        Ok(Self {
            status,
            json: to_json(value)?,
        })
    }
}

/// HTTP API error response: status code and error message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub(crate) fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }

    /// Map a domain [`Refusal`] on review `id` to an [`ApiError`] with the
    /// appropriate HTTP status code.
    pub(crate) fn refused(id: ReviewId, refusal: &Refusal) -> Self {
        let status = match refusal {
            Refusal::Comment(_, Why::Missing | Why::Withdrawn)
            | Refusal::Approval(_)
            | Refusal::Rename(RenameRefusal::Untracked(..)) => StatusCode::NOT_FOUND,
            Refusal::EmptyBody
            | Refusal::SuggestionWithoutRange
            | Refusal::QuestionWithSuggestion
            | Refusal::ApprovalWithoutRange
            | Refusal::MoveWithoutRange
            | Refusal::NothingToChange
            | Refusal::Comment(_, Why::VerdictRequired | Why::VerdictRefused) => {
                StatusCode::BAD_REQUEST
            }
            Refusal::Closed
            | Refusal::Comment(..)
            | Refusal::NothingToSend
            | Refusal::Bound(_)
            | Refusal::Delegate(_)
            | Refusal::PassRunning(_)
            | Refusal::DelegationRunning(_)
            | Refusal::NotDelegating(_)
            | Refusal::Proposals(_)
            | Refusal::Suggestion(..)
            | Refusal::Rename(_) => StatusCode::CONFLICT,
        };

        Self::new(status, refusal.message(id))
    }

    /// Serialize the error as `{"error": "..."}`.
    pub(crate) fn body(&self) -> String {
        // A struct of one string always serializes.
        serde_json::to_string(&ErrorBody {
            error: self.message.clone(),
        })
        .unwrap_or_default()
    }
}

impl From<String> for ApiError {
    fn from(message: String) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl From<Failure> for ApiError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Refused(id, refusal) => Self::refused(id, &refusal),
            Failure::Invalid(message) => Self::invalid(message),
            Failure::Other(message) => message.into(),
        }
    }
}

/// The pass `request` asks for on the review `id`.
///
/// A pass submitted over HTTP runs under the configured
/// `plugins.command.review.options.cfg` alone: a request naming configurations
/// would run whatever any caller reaching the port asked for.
pub(crate) fn pass_request(id: ReviewId, request: PassRequest) -> Result<Request, ApiError> {
    let conversation = request
        .conversation
        .map(|conversation| conversation.parse::<Conversation>())
        .transpose()
        .map_err(ApiError::invalid)?;

    Ok(Request::new(
        id,
        request.only,
        request.message,
        conversation,
        vec![],
    ))
}

/// The delegated review `request` asks for.
pub(crate) fn delegation_request(request: DelegationRequest) -> delegate::Request {
    delegate::Request::new(request.profile, request.message)
}

/// The run `request` names to stop: a pass or a delegated review, or whichever
/// runs when it names neither.
pub(crate) fn stop_target(request: &StopRequest) -> Result<Option<Run>, ApiError> {
    match (request.pass, request.delegation) {
        (Some(_), Some(_)) => Err(ApiError::invalid(
            "Name a pass or a delegated review to stop, not both.",
        )),
        (Some(pass), None) => Ok(Some(Run::Pass(pass))),
        (None, Some(delegation)) => Ok(Some(Run::Delegation(delegation))),
        (None, None) => Ok(None),
    }
}

/// What kind of turn `run` is, as the API says it.
pub(crate) fn kind(run: Run) -> (RunKind, u32) {
    match run {
        Run::Pass(number) => (RunKind::Pass, number),
        Run::Delegation(number) => (RunKind::Delegation, number),
    }
}

/// The review a request path names: `R-1h4k2m9`, `R1h4k2m9`, or the bare body.
pub(crate) fn review_id(text: &str) -> Result<ReviewId, ApiError> {
    text.parse()
        .map_err(|_| ApiError::not_found(format!("No review {text}.")))
}

/// The comment of the review `id` a request path names by its number.
pub(crate) fn comment_ref(id: ReviewId, number: &str) -> Result<CommentRef, ApiError> {
    number
        .parse()
        .ok()
        .filter(|number| *number > 0)
        .map(|number| CommentRef { review: id, number })
        .ok_or_else(|| ApiError::not_found(format!("No comment {id}#{number}.")))
}

/// The approval of the review `id` a request path names by its number.
pub(crate) fn approval_number(id: ReviewId, number: &str) -> Result<u32, ApiError> {
    number
        .parse()
        .map_err(|_| ApiError::not_found(format!("{id} has no approval {number}.")))
}

/// A version a request path names by its number.
pub(crate) fn version_number(id: ReviewId, number: &str) -> Result<u32, ApiError> {
    number
        .parse()
        .map_err(|_| ApiError::not_found(format!("{id} has no version {number}.")))
}

/// Refuse with a 404 unless the store holds the review `id`.
///
/// A review is never deleted, so one that exists now still does when the
/// operation reads it.
pub(crate) fn exists(store: &Store, id: ReviewId) -> Result<(), ApiError> {
    if store.exists(id) {
        return Ok(());
    }

    Err(ApiError::not_found(format!("No review {id}.")))
}

/// The review `id`, with any pass left by a process that is gone recorded as
/// interrupted.
fn read(store: &Store, id: ReviewId) -> Result<Review, ApiError> {
    exists(store, id)?;

    Ok(store.read(id)?)
}

/// The version `asked` names, or the latest; a 404 when the review has none.
fn version(id: ReviewId, review: &Review, asked: Option<u32>) -> Result<u32, ApiError> {
    cmd::version(id, review, asked).map_err(ApiError::not_found)
}

/// Resolve `path` to a tracked file in `review`: a named file by its current or
/// a former path, or the exact path of a file listed in any version.
/// Returns `404` if not found.
fn tracked<'a>(id: ReviewId, review: &'a Review, path: &str) -> Result<&'a str, ApiError> {
    let listed = || {
        review
            .known_files()
            .into_iter()
            .find(|tracked| *tracked == path)
    };

    review.resolve_path(path).or_else(listed).ok_or_else(|| {
        ApiError::not_found(format!(
            "`{path}` is not a file in {id}, which tracks {}.",
            review.latest_files().join(", ")
        ))
    })
}

/// `GET /api/reviews`: every review, oldest first, and every one that can't be
/// read with the reason.
pub(crate) fn list(workspace: &Workspace) -> Result<Reply, ApiError> {
    let mut reviews = vec![];
    let mut unreadable = vec![];
    for entry in workspace.store.list()? {
        match entry.review {
            Ok(review) => reviews.push(view::summary(entry.id, &review)),
            Err(error) => unreadable.push(Unreadable {
                id: entry.id.to_string(),
                error,
            }),
        }
    }

    Reply::new(StatusCode::OK, &Listing {
        workspace: workspace.name().to_owned(),
        reviews,
        unreadable,
    })
}

/// `POST /api/reviews`: start a review of the files in `request`, in the
/// requested checkout or in the server's checkout when omitted.
///
/// File paths are resolved relative to the target checkout root.
pub(crate) fn create(ctx: &Context<'_>, request: &NewReview) -> Result<Reply, ApiError> {
    if request.files.is_empty() {
        return Err(ApiError::invalid("A review needs at least one file."));
    }
    let target = checkouts::target(ctx.checkouts, request.checkout.as_deref())?;
    let paths = cmd::resolve_files_in(&target.root, &target.root, &request.files)
        .map_err(ApiError::invalid)?;
    // The base command is the configured one: a request naming a command to
    // run would run whatever any caller reaching the port asked for.
    let subject = Subject::Files {
        paths: &paths,
        base: ctx.options.base.as_deref(),
    };
    let (id, review) = cmd::create(ctx, &target, subject, request.title.as_deref(), None)?;

    Reply::new(StatusCode::CREATED, &view::summary(id, &review))
}

/// `GET /api/reviews/{id}`: return the active run, whether the review
/// checkout's working tree changed since the latest version, missing tracked
/// files, available delegated review profiles, the review's checkout status,
/// and (unless `query.revision` is current) the review with comments projected
/// into `query.version`.
///
/// `here` is the run owned by this server for `id`, if any.
pub(crate) fn detail(
    workspace: &Workspace,
    id: ReviewId,
    query: &DetailQuery,
    here: Option<Run>,
) -> Result<Reply, ApiError> {
    let store = &workspace.store;
    let review = read(store, id)?;
    let shown = version(id, &review, query.version)?;
    let changed = query.revision.is_none_or(|seen| review.revision > seen);
    let texts = if changed {
        load(&store.blobs(id), view::blobs_needed(&review, shown))?
    } else {
        Texts::default()
    };
    let running = running(&review, here);
    let owner = workspace.checkouts.owner(review.checkout.as_ref())?;
    // A running pass records files when it finishes, and an unreadable file
    // counts as changed. A removed checkout has no files to record, and none to
    // report missing.
    let root = workspace.checkouts.root_of(&owner).ok();
    // The options of this server are those of its own checkout, which may
    // define the comparison of a review of another checkout differently.
    let tree = root
        .filter(|_| checkout::comparison_configured_elsewhere(&review, &owner).is_none())
        .map(|root| Tree::new(root, &workspace.options, store.dir()));
    let working_tree_changed =
        running.is_none() && tree.is_some_and(|tree| tree.changed(&review).unwrap_or(true));
    // Suppress missing-file warnings during an active pass, which may be
    // mid-rename.
    let missing = match root {
        Some(root) if running.is_none() => snapshot::missing(root, &review.paths),
        _ => vec![],
    };

    Reply::new(StatusCode::OK, &DetailReply {
        workspace: workspace.name().to_owned(),
        revision: review.revision,
        running,
        working_tree_changed,
        missing,
        profiles: workspace.options.profiles(),
        checkout: checkouts::view(&workspace.checkouts, owner),
        review: changed.then(|| view::detail(id, &review, shown, &texts)),
    })
}

/// The pass or delegated review running on `review`, stoppable when it is
/// `here`, the one this server runs.
fn running(review: &Review, here: Option<Run>) -> Option<Running> {
    let pass = review
        .passes
        .running()
        .map(|pass| (Run::Pass(pass.number), pass.conversation.clone()));
    let delegation = review.delegations.running().map(|delegation| {
        (
            Run::Delegation(delegation.number),
            delegation.conversation.clone(),
        )
    });

    pass.or(delegation).map(|(run, conversation)| {
        let (kind, number) = kind(run);
        Running {
            kind,
            number,
            conversation,
            stoppable: here == Some(run),
        }
    })
}

/// `GET /api/reviews/{id}/versions/{n}/file`: the file `query.path` as version
/// `number` holds it.
pub(crate) fn file(
    store: &Store,
    id: ReviewId,
    number: u32,
    query: &FileQuery,
) -> Result<Reply, ApiError> {
    let review = read(store, id)?;
    let number = version(id, &review, Some(number))?;
    let path = tracked(id, &review, &query.path)?;
    let entry = review
        .entry(number, path)
        .filter(|entry| entry.exists())
        .ok_or_else(|| ApiError::not_found(format!("{path} is absent from version {number}.")))?;
    let name = entry.blob().ok_or_else(|| {
        ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            format!(
                "{path} is binary (not UTF-8 text) in version {number}; only its hash is recorded."
            ),
        )
    })?;
    let source = store.blobs(id).get(name)?;
    let (html, headings) = match query.format {
        Format::Html => {
            let (html, headings) = rendered(path, &source);
            (Some(html), headings)
        }
        Format::Text => (None, vec![]),
    };

    Reply::new(StatusCode::OK, &FileReply {
        review: id.to_string(),
        version: number,
        path: path.to_owned(),
        html,
        headings,
        source,
    })
}

/// `source`, the file at `path`, as HTML, and its headings: Markdown when its
/// extension says it is, and preformatted text, which has no headings,
/// otherwise.
///
/// A Markdown heading carries the anchor the site gives it as its `id`, so a
/// `#fragment` link written for the site lands on the same heading here.
fn rendered(path: &str, source: &str) -> (String, Vec<Heading>) {
    let markdown = Utf8Path::new(path).extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
    });
    if !markdown {
        return (md_html::render_text(source).html, vec![]);
    }

    let found = headings(source);
    let anchors = found
        .iter()
        .map(|heading| (heading.line, heading.slug.clone()))
        .collect();
    let listed = found
        .into_iter()
        .map(|heading| Heading {
            level: heading.level,
            text: heading.text,
            anchor: heading.slug,
        })
        .collect();

    (md_html::render_with_anchors(source, &anchors).html, listed)
}

/// `GET /api/reviews/{id}/diff`: what changed from one version to another, in
/// every file or the one `query.path` names.
pub(crate) fn diff(store: &Store, id: ReviewId, query: &DiffQuery) -> Result<Reply, ApiError> {
    let review = read(store, id)?;
    let [from, to] = span(id, &review, query)?;
    let only = query
        .path
        .as_deref()
        .map(|path| tracked(id, &review, path))
        .transpose()?;

    Reply::new(
        StatusCode::OK,
        &cmd::changes(&store.blobs(id), id, &review, only, [from, to])?,
    )
}

/// The two versions the diff `query` compares: those of the pass it names, or
/// `from` and `to`, which default to the one before the latest and the latest.
fn span(id: ReviewId, review: &Review, query: &DiffQuery) -> Result<[u32; 2], ApiError> {
    let Some(pass) = query.pass else {
        let to = version(id, review, query.to)?;
        let from = version(
            id,
            review,
            Some(
                query
                    .from
                    .unwrap_or_else(|| cmd::previous_version(review, to)),
            ),
        )?;
        return Ok([from, to]);
    };

    if query.from.is_some() || query.to.is_some() {
        return Err(ApiError::invalid(
            "Name either `pass`, or `from` and `to`, not both.",
        ));
    }
    match review.passes.span(PassRef::Number(pass)) {
        Ok((_, span)) => Ok(span),
        Err(why @ (Unspanned::NoPasses | Unspanned::Missing(_))) => {
            Err(ApiError::not_found(why.message(id)))
        }
        Err(why) => Err(ApiError::conflict(why.message(id))),
    }
}

/// `POST /api/reviews/{id}/comments`: add a draft comment, a suggestion, or a
/// question.
pub(crate) fn comment(
    ctx: &Context<'_>,
    id: ReviewId,
    request: NewCommentRequest,
) -> Result<Reply, ApiError> {
    exists(&ctx.store, id)?;
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    let number = ctx.store.update(id, |review, blobs| {
        review
            .writable()
            .map_err(|refusal| ApiError::refused(id, &refusal))?;
        let anchor = anchor(id, review, blobs, request.anchor.unwrap_or_default())?;
        review
            .add_comment(NewComment {
                role: Role::Reviewer,
                author,
                created_at: at,
                content: Content {
                    anchor,
                    body: request.body.trim().to_owned(),
                    suggestion: request.suggestion,
                    question: request.question,
                },
            })
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Ok(Reply {
        status: StatusCode::CREATED,
        json: comments::record(&ctx.store, CommentRef { review: id, number })?,
    })
}

/// `PATCH /api/reviews/{id}/comments/{n}`: change a draft comment, or the body
/// of the draft reply on a sent one.
pub(crate) fn edit(
    ctx: &Context<'_>,
    comment: CommentRef,
    request: EditRequest,
) -> Result<Reply, ApiError> {
    let id = comment.review;
    exists(&ctx.store, id)?;

    ctx.store.update(id, |review, blobs| {
        review
            .writable()
            .map_err(|refusal| ApiError::refused(id, &refusal))?;
        let anchor = request
            .anchor
            .map(|anchor| self::anchor(id, review, blobs, anchor))
            .transpose()?;
        let edit = Edit {
            anchor,
            suggestion: request.suggestion,
            body: request.body.map(|body| body.trim().to_owned()),
            question: request.question,
            expects: request.draft,
        };
        review
            .edit(comment.number, edit)
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Ok(Reply {
        status: StatusCode::OK,
        json: comments::record(&ctx.store, comment)?,
    })
}

/// `POST /api/reviews/{id}/comments/{n}/move`: move a range-anchored comment to
/// the range in `request`.
pub(crate) fn move_comment(
    ctx: &Context<'_>,
    comment: CommentRef,
    request: AnchorRequest,
) -> Result<Reply, ApiError> {
    let id = comment.review;
    exists(&ctx.store, id)?;
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    ctx.store.update(id, |review, blobs| {
        review
            .writable()
            .map_err(|refusal| ApiError::refused(id, &refusal))?;
        let to = anchor(id, review, blobs, request)?;
        review
            .move_comment(comment.number, to, (Role::Reviewer, author), at)
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Ok(Reply {
        status: StatusCode::OK,
        json: comments::record(&ctx.store, comment)?,
    })
}

/// `DELETE /api/reviews/{id}/comments/{n}`: withdraw a draft comment or the
/// draft reply on a submitted comment, optionally constrained by `query.draft`.
pub(crate) fn withdraw(
    store: &Store,
    comment: CommentRef,
    query: &WithdrawQuery,
) -> Result<Reply, ApiError> {
    let id = comment.review;
    exists(store, id)?;
    let withdrawn = store.update(id, |review, _| {
        review
            .withdraw(comment.number, query.draft)
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Reply::new(StatusCode::OK, &Withdrawal {
        id: comment.to_string(),
        withdrawn,
    })
}

/// `POST /api/reviews/{id}/comments/{n}/replies`: write the reviewer's draft
/// reply on an open comment, replacing any it holds.
pub(crate) fn reply(
    ctx: &Context<'_>,
    comment: CommentRef,
    request: &ReplyRequest,
) -> Result<Reply, ApiError> {
    let id = comment.review;
    exists(&ctx.store, id)?;
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    ctx.store.update(id, |review, _| {
        review
            .reply(comment.number, author, at, request.body.trim().to_owned())
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Ok(Reply {
        status: StatusCode::OK,
        json: comments::record(&ctx.store, comment)?,
    })
}

/// `POST /api/reviews/{id}/comments/{n}/resolve`: mark an open comment
/// resolved.
pub(crate) fn resolve(store: &Store, comment: CommentRef) -> Result<Reply, ApiError> {
    let id = comment.review;
    exists(store, id)?;
    let at = now();
    let outcome = store.update(id, |review, _| {
        review
            .resolve(comment.number, at)
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Reply::new(StatusCode::OK, &Resolved {
        id: comment.to_string(),
        outcome,
    })
}

/// `POST /api/reviews/{id}/comments/{n}/apply`: apply the comment's pending
/// suggestion to its file in the review's checkout and resolve the comment.
pub(crate) fn apply_suggestion(ctx: &Context<'_>, comment: CommentRef) -> Result<Reply, ApiError> {
    exists(&ctx.store, comment.review)?;
    let root = ctx.checkout_root(comment.review)?;
    suggested::apply(&ctx.store, &ctx.tree_in(&root), comment)?;

    Ok(Reply {
        status: StatusCode::OK,
        json: comments::record(&ctx.store, comment)?,
    })
}

/// `POST /api/reviews/{id}/comments/{n}/reject`: reject the comment's pending
/// suggestion and resolve the comment.
pub(crate) fn reject_suggestion(store: &Store, comment: CommentRef) -> Result<Reply, ApiError> {
    exists(store, comment.review)?;
    suggested::reject(store, comment)?;

    Ok(Reply {
        status: StatusCode::OK,
        json: comments::record(store, comment)?,
    })
}

/// `POST /api/reviews/{id}/comments/{n}/reopen`: open a resolved comment again.
pub(crate) fn reopen_comment(store: &Store, comment: CommentRef) -> Result<Reply, ApiError> {
    let id = comment.review;
    exists(store, id)?;
    store.update(id, |review, _| {
        comments::reopen_in(review, comment.number)
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Ok(Reply {
        status: StatusCode::OK,
        json: comments::record(store, comment)?,
    })
}

/// `POST /api/reviews/{id}/versions`: snapshot the review checkout's working
/// tree as a new version when tracked files differ from the latest version.
///
/// Refused while a pass runs, in this process or another: the version recorded
/// when the pass ends is the one holding the files.
/// A pass left without an outcome by a process that is gone is recorded as
/// interrupted first.
pub(crate) fn record(ctx: &Context<'_>, id: ReviewId) -> Result<Reply, ApiError> {
    exists(&ctx.store, id)?;
    let _pass = ctx
        .store
        .lock_pass(id)?
        .ok_or_else(|| ApiError::conflict(submit::held(id)))?;
    let checkout_root = ctx.checkout_root(id)?;
    let at = now();

    let (version, recorded) = ctx.store.update(id, |review, blobs| {
        review
            .writable()
            .map_err(|refusal| ApiError::refused(id, &refusal))?;
        // Holding `.pass` keeps `update` from settling such a pass itself.
        review.passes.interrupt(at);
        review.delegations.interrupt(at);
        let latest = review.latest().map(|latest| latest.number);
        let tree = ctx.tree_in(&checkout_root);
        let version = tree.record(review, blobs, at).map_err(|error| {
            ApiError::conflict(format!("The working tree can't be recorded: {error}"))
        })?;

        Ok::<_, ApiError>((version, latest != Some(version)))
    })?;

    let status = if recorded {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Reply::new(status, &Recorded {
        review: id.to_string(),
        version,
        recorded,
    })
}

/// Why `POST /api/reviews/{id}/stop` stops nothing, when the server runs no
/// pass or delegated review of the review `id`: another process runs one, or
/// none runs.
pub(crate) fn unstoppable(store: &Store, id: ReviewId) -> Result<Reply, ApiError> {
    let review = read(store, id)?;
    let run = review
        .passes
        .running()
        .map(|pass| Run::Pass(pass.number))
        .or_else(|| {
            review
                .delegations
                .running()
                .map(|delegation| Run::Delegation(delegation.number))
        });

    Err(ApiError::conflict(match run {
        Some(run) => format!(
            "{} of {id} runs in another process; stop it where it runs.",
            run.name()
        ),
        None => format!("No pass or delegated review of {id} is running."),
    }))
}

/// `POST /api/reviews/{id}/comments/{n}/endorse`, `/refer`, and `/dismiss`:
/// answer a proposal with `answer` and the optional note in `request`.
///
/// For dismissals, `request.share` sends the proposal to the assistant on the
/// next pass.
pub(crate) fn answer(
    ctx: &Context<'_>,
    comment: CommentRef,
    answer: Answer,
    request: &AnswerRequest,
) -> Result<Reply, ApiError> {
    let id = comment.review;
    exists(&ctx.store, id)?;
    let at = now();
    let note = note(ctx, at, request.note.as_deref())?;
    let answer = with_share(answer, request.share);

    ctx.store.update(id, |review, _| {
        review
            .answer_proposal(comment.number, answer, at, note)
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Ok(Reply {
        status: StatusCode::OK,
        json: comments::record(&ctx.store, comment)?,
    })
}

/// `POST /api/reviews/{id}/proposals/endorse`, `/refer`, and `/dismiss`: answer
/// the proposals listed in `request`, or all pending proposals when none are
/// listed, attaching `request.note` to each.
///
/// Rejects the entire batch without modifying any proposal if any target cannot
/// be answered.
pub(crate) fn settle(
    ctx: &Context<'_>,
    id: ReviewId,
    request: &SettleRequest,
    answer: Answer,
) -> Result<Reply, ApiError> {
    exists(&ctx.store, id)?;
    let named = (!request.comments.is_empty()).then_some(request.comments.as_slice());
    let at = now();
    let note = note(ctx, at, request.note.as_deref())?;
    let answer = with_share(answer, request.share);
    let numbers = ctx.store.update(id, |review, _| {
        delegate::answer_all(review, named, answer, at, note.as_ref())
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;
    let mut settled = Settled {
        review: id.to_string(),
        endorsed: vec![],
        referred: vec![],
        dismissed: vec![],
    };
    match answer {
        Answer::Endorse => settled.endorsed = numbers,
        Answer::Refer => settled.referred = numbers,
        Answer::Dismiss { .. } => settled.dismissed = numbers,
    }

    Reply::new(StatusCode::OK, &settled)
}

/// Apply `share` to dismissals and ignore it for other answers.
fn with_share(answer: Answer, share: bool) -> Answer {
    match answer {
        Answer::Dismiss { .. } => Answer::Dismiss { share },
        Answer::Endorse | Answer::Refer => answer,
    }
}

/// The reviewer's note a request gives at `at`, written as the reviewer; `None`
/// for a note holding only whitespace.
fn note(
    ctx: &Context<'_>,
    at: DateTime<Utc>,
    note: Option<&str>,
) -> Result<Option<model::Reply>, ApiError> {
    let Some(body) = note.map(str::trim).filter(|body| !body.is_empty()) else {
        return Ok(None);
    };

    Ok(Some(delegate::note_of(
        author::resolve(&ctx.root, ctx.config)?,
        at,
        body,
    )))
}

/// `POST /api/reviews/{id}/close`: close a review with no pass running.
pub(crate) fn close(store: &Store, id: ReviewId) -> Result<Reply, ApiError> {
    exists(store, id)?;
    let at = now();
    store.update(id, |review, _| {
        review
            .close(at)
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Reply::new(StatusCode::OK, &view::summary(id, &store.read(id)?))
}

/// `POST /api/reviews/{id}/reopen`: open a closed review again.
pub(crate) fn reopen(store: &Store, id: ReviewId) -> Result<Reply, ApiError> {
    exists(store, id)?;
    store.update(id, |review, _| Ok::<_, ApiError>(review.reopen()))?;

    Reply::new(StatusCode::OK, &view::summary(id, &store.read(id)?))
}

/// What `request` anchors a comment to in `review`.
///
/// A range is read in the version the request names, which is the one the
/// caller read it in; the working tree plays no part.
fn anchor(
    id: ReviewId,
    review: &Review,
    blobs: &Blobs,
    request: AnchorRequest,
) -> Result<Anchor, ApiError> {
    let ranged = request.range.is_some() || request.bytes.is_some();
    if ranged && request.path.is_none() {
        return Err(ApiError::invalid(
            "A range needs `path`, the file it is in.",
        ));
    }
    if ranged && request.version.is_none() {
        return Err(ApiError::invalid(
            "A range needs `version`, the version of the file it was read in.",
        ));
    }

    let version = version(id, review, request.version)?;
    let Some(path) = request.path else {
        return Ok(Anchor {
            version,
            target: Target::Review,
        });
    };
    let path = tracked(id, review, &path)?.to_owned();
    let entry = review
        .entry(version, &path)
        .filter(|entry| entry.exists())
        .ok_or_else(|| ApiError::invalid(format!("{path} is absent from version {version}.")))?;
    if !ranged {
        return Ok(Anchor {
            version,
            target: Target::File(path),
        });
    }
    let name = entry.blob().ok_or_else(|| {
        ApiError::invalid(format!(
            "{path} is binary (not UTF-8 text) in version {version}; comment on the file as a \
             whole."
        ))
    })?;

    let contents = blobs.get(name)?;
    let place = format!("{path} as version {version} holds it");
    let range = range_in(
        &Text::new(&contents),
        request.range.as_deref(),
        request.bytes,
        &place,
    )?;

    Ok(Anchor {
        version,
        target: Target::Range(path, range),
    })
}

/// The range `range` or `bytes` names in `text`, which is `place`: the file as
/// one version holds it.
fn range_in(
    text: &Text<'_>,
    range: Option<&str>,
    bytes: Option<[usize; 2]>,
    place: &str,
) -> Result<Range, ApiError> {
    match (range, bytes) {
        (Some(range), None) => {
            let parsed: Range = range.parse().map_err(ApiError::invalid)?;
            text.bytes(parsed)
                .map(|_| parsed)
                .ok_or_else(|| ApiError::invalid(format!("{range} lies outside {place}.")))
        }
        (None, Some([start, end])) => text.span_of(start..end).ok_or_else(|| {
            ApiError::invalid(format!(
                "Bytes {start} to {end} lie outside {place}, inside a character, or end before \
                 they start."
            ))
        }),
        (Some(_), Some(_)) => Err(ApiError::invalid(
            "Give the range as `range` or as `bytes`, not both.",
        )),
        (None, None) => Err(ApiError::invalid("No range is given.")),
    }
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
