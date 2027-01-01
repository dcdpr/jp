//! Review-level CLI commands: `start`, `ls`, `show`, `diff`, `close`, `reopen`,
//! and `open`.
//!
//! Comment and reply commands live in [`crate::comments`], and those recording
//! what the reviewer approved and read in [`crate::reading`].

use std::{collections::BTreeMap, env};

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Utc};
use doc::author;
use jp_plugin::message::{InitMessage, OutputFormat};
use jp_review_api::DiffView;
use serde::Serialize;
use serde_json::Value;

use crate::{
    Output,
    browser::Browser,
    checkout::{self, Checkout, Checkouts, LiveCheckout, RemovedPolicy},
    id::ReviewId,
    model::{BASE_LABEL, ComparisonRef, Review, Status},
    options::Options,
    pass::PassRef,
    paths, renaming,
    render::{self, counted},
    snapshot::{self, Tree},
    store::{Blobs, Store, now},
    view::{self, Texts},
};

/// Execution context for `jp review` CLI commands.
pub(crate) struct Context<'a> {
    /// Root directory of the checkout the command runs in; reviews started here
    /// store tracked file paths relative to this directory.
    pub root: Utf8PathBuf,

    /// Working directory where `jp` was invoked; user-supplied paths are
    /// resolved relative to `cwd` before `root`.
    pub cwd: Utf8PathBuf,

    pub config: &'a Value,
    pub options: &'a Options,
    pub store: Store,

    /// Workspace checkout registry used to resolve review file paths.
    pub checkouts: &'a Checkouts<'a>,
    pub format: OutputFormat,
}

impl<'a> Context<'a> {
    pub(crate) fn new(
        init: &'a InitMessage,
        options: &'a Options,
        store: Store,
        checkouts: &'a Checkouts<'a>,
    ) -> Self {
        let root = init.workspace.root.clone();
        let cwd = env::current_dir()
            .ok()
            .and_then(|cwd| Utf8PathBuf::from_path_buf(cwd).ok())
            .unwrap_or_else(|| root.clone());

        Self {
            root,
            cwd,
            config: &init.config,
            options,
            store,
            checkouts,
            format: init.output_format,
        }
    }

    /// Construct a [`Context`] that resolves all paths relative to the
    /// workspace root, matching tool call arguments.
    pub(crate) fn at_root(
        init: &'a InitMessage,
        options: &'a Options,
        store: Store,
        checkouts: &'a Checkouts<'a>,
    ) -> Self {
        let mut ctx = Self::new(init, options, store, checkouts);
        ctx.cwd = ctx.root.clone();

        ctx
    }

    /// Return `root` and `cwd` with symlinks resolved so relative paths between
    /// them can be computed reliably.
    pub(crate) fn bases(&self) -> (Utf8PathBuf, Utf8PathBuf) {
        (canonical(&self.root), canonical(&self.cwd))
    }

    /// Return the root directory for reading and writing files of review `id`
    /// ([`Checkouts::checkout_root`]).
    pub(crate) fn checkout_root(&self, id: ReviewId) -> Result<Utf8PathBuf, checkout::Error> {
        self.checkouts.checkout_root(&self.store, id)
    }

    /// Check that a pass or delegated review of review `id` can run in the
    /// current checkout, returning the checkout to record when the run adopts
    /// the review ([`Checkouts::claim`]).
    pub(crate) fn claim(
        &self,
        id: ReviewId,
        removed: RemovedPolicy,
    ) -> Result<Option<Checkout>, checkout::Error> {
        self.checkouts.claim(&self.store, id, removed)
    }

    /// Return a [`Tree`] for snapshotting the working tree of the checkout the
    /// command runs in.
    pub(crate) fn tree(&self) -> Tree<'_> {
        self.tree_in(&self.root)
    }

    /// Return a [`Tree`] for snapshotting the working tree under `root`, the
    /// root directory of the checkout a review belongs to
    /// ([`Context::checkout_root`]).
    pub(crate) fn tree_in<'t>(&'t self, root: &'t Utf8Path) -> Tree<'t> {
        Tree::new(root, self.options, self.store.dir())
    }
}

/// Source of files for a new review.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Subject<'a> {
    /// Explicit workspace-relative file paths.
    Files {
        paths: &'a [String],

        /// Optional command printing each file's base content, recorded as
        /// version 1.
        base: Option<&'a [String]>,
    },

    /// Files reported as changed by a configured comparison.
    Comparison {
        /// Comparison name, or `None` to use the configured default.
        name: Option<&'a str>,

        /// Caller-supplied overrides for comparison argument defaults.
        args: &'a BTreeMap<String, String>,
    },
}

/// Canonicalize `path`, falling back to `path` as-is if canonicalization fails.
fn canonical(path: &Utf8Path) -> Utf8PathBuf {
    path.canonicalize_utf8()
        .unwrap_or_else(|_| path.to_path_buf())
}

pub(crate) fn json(value: &impl Serialize) -> Result<Output, String> {
    Ok(Output {
        text: to_json(value)?,
        json: true,
        ..Output::default()
    })
}

pub(crate) fn to_json(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| format!("failed to serialize the output: {error}"))
}

/// Start a new review of `subject`, snapshotting the working tree, and return
/// its ID and rendered output.
///
/// When `conversation` is provided, binds the review to that conversation so
/// all passes run there.
pub(crate) fn start(
    ctx: &Context<'_>,
    subject: Subject<'_>,
    title: Option<&str>,
    conversation: Option<&str>,
) -> Result<(ReviewId, Output), String> {
    let here = ctx.checkouts.here();
    let (id, review) = create(ctx, here, subject, title, conversation)?;

    if ctx.format.is_json() {
        return Ok((id, json(&view::summary(id, &review))?));
    }

    let files = counted(review.latest_files().len(), "file", "files");
    let latest = review.latest().map_or(0, |latest| latest.number);
    let base = review
        .base()
        .map_or_else(String::new, |base| format!(" (version {base} is the base)"));
    let bound = review
        .passes
        .conversation
        .as_ref()
        .map_or_else(String::new, |conversation| {
            format!(", passes run in {conversation}")
        });
    Ok((
        id,
        format!("{id}: {files}, version {latest}{base}{bound}\n").into(),
    ))
}

/// Open the review list, or the review `id`, in `browser`, as the running `jp
/// review serve` serves it, returning the URL opened.
///
/// Refused when no server runs for the store, saying how to start one.
pub(crate) fn open(
    ctx: &Context<'_>,
    id: Option<ReviewId>,
    browser: &dyn Browser,
) -> Result<String, String> {
    if let Some(id) = id
        && !ctx.store.exists(id)
    {
        return Err(format!("No review {id}."));
    }
    let base = match ctx.store.server()? {
        None => {
            return Err(
                "No `jp review serve` runs for this workspace's reviews. Start one with `jp \
                 review serve --open`."
                    .to_owned(),
            );
        }
        Some(base) if base.is_empty() => {
            return Err(
                "`jp review serve` is starting, and hasn't said where it listens yet; try again."
                    .to_owned(),
            );
        }
        Some(base) => base,
    };
    let url = match id {
        Some(id) => format!("{base}/reviews/{id}"),
        None => format!("{base}/"),
    };

    browser.open(&url)?;
    Ok(url)
}

/// Create and persist a new review for `subject` in the checkout `target`,
/// recording its initial version(s).
///
/// For named files, records the working tree of `target` (and the `base`
/// command output as version 1 when configured).
/// For a comparison, records the comparison base as version 1 and the working
/// tree as version 2.
///
/// When `conversation` is `Some`, binds the review to that conversation at
/// creation so every pass runs there and tool calls from it are accepted before
/// the first pass.
/// When `None`, the first pass binds the conversation.
///
/// In a shared store, records `target` as the review's checkout.
pub(crate) fn create(
    ctx: &Context<'_>,
    target: &LiveCheckout,
    subject: Subject<'_>,
    title: Option<&str>,
    conversation: Option<&str>,
) -> Result<(ReviewId, Review), String> {
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    let tree = ctx.tree_in(&target.root);
    let (mut review, texts) = match subject {
        Subject::Files { paths, base } => {
            let title = title.map_or_else(|| default_title(paths), ToOwned::to_owned);
            let review = Review::new(title, author, at, paths.to_vec());
            init_file_review(tree, review, base, at)?
        }
        Subject::Comparison { name, args } => {
            init_comparison_review(tree, (name, args), title, author, at)?
        }
    };
    review.passes.conversation = conversation.map(ToOwned::to_owned);
    review.checkout = ctx.checkouts.stored_checkout(target);
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let id = ctx.store.create(&review, &texts)?;

    Ok((id, review))
}

/// Record the initial version(s) of a named-file review from `tree`, returning
/// the review and text blobs to persist.
fn init_file_review(
    tree: Tree<'_>,
    mut review: Review,
    base: Option<&[String]>,
    at: DateTime<Utc>,
) -> Result<(Review, Vec<String>), String> {
    let mut texts = vec![];
    // With `base` set, version 1 is always the base: a file the command
    // printed nothing for is absent from it, and reads as added.
    if let Some(command) = base {
        let contents = snapshot::base(tree.root, command, &review.paths)?;
        let (files, base_texts) = snapshot::manifest(contents, &tree.options.generated());
        review.record(files, Some(BASE_LABEL), at);
        texts.extend(base_texts);
    }
    texts.extend(tree.start(&mut review, at)?);

    Ok((review, texts))
}

/// Create a comparison review for `name` with `args`, recording its base and
/// initial working-tree versions from `tree` and returning the review and text
/// blobs to persist.
///
/// Returns an error if the comparison reports no changed files.
fn init_comparison_review(
    tree: Tree<'_>,
    (name, args): (Option<&str>, &BTreeMap<String, String>),
    title: Option<&str>,
    author: String,
    at: DateTime<Utc>,
) -> Result<(Review, Vec<String>), String> {
    let (name, comparison) = tree.options.comparison(name)?;
    let args = comparison
        .arguments(args)
        .map_err(|error| format!("Comparison `{name}` cannot start: {error}."))?;
    let label = || comparison.label.clone().unwrap_or_else(|| name.clone());
    let title = title.map_or_else(label, ToOwned::to_owned);

    let mut review = Review::new(title, author, at, vec![]);
    review.comparison = Some(ComparisonRef {
        name: name.clone(),
        args,
    });
    let texts = tree.start(&mut review, at)?;
    if review.latest_files().is_empty() {
        return Err(format!(
            "Comparison `{name}` found no changed files to review."
        ));
    }

    Ok((review, texts))
}

/// Resolve user-supplied `files` to deduplicated workspace-relative paths in
/// the order given.
pub(crate) fn resolve_files(ctx: &Context<'_>, files: &[String]) -> Result<Vec<String>, String> {
    let (root, cwd) = ctx.bases();

    resolve_files_in(&root, &cwd, files)
}

/// Resolve `files` (given relative to `cwd`) to deduplicated existing file
/// paths relative to `root`, preserving input order.
pub(crate) fn resolve_files_in(
    root: &Utf8Path,
    cwd: &Utf8Path,
    files: &[String],
) -> Result<Vec<String>, String> {
    let mut resolved: Vec<String> = vec![];
    for file in files {
        let path = paths::existing(root, cwd, file)?;
        if !resolved.contains(&path) {
            resolved.push(path);
        }
    }

    Ok(resolved)
}

/// Default review title when `--title` is omitted (`<first>` or `<first> and N
/// more file(s)`).
fn default_title(paths: &[String]) -> String {
    match paths {
        [] => String::new(),
        [only] => only.clone(),
        [first, rest @ ..] => format!(
            "{first} and {}",
            counted(rest.len(), "more file", "more files")
        ),
    }
}

/// List every review in the store, oldest first.
///
/// A review that can't be read is reported, and the rest are listed.
pub(crate) fn list(ctx: &Context<'_>) -> Result<Output, String> {
    let mut warnings = vec![];
    let mut reviews = vec![];
    for entry in ctx.store.list()? {
        match entry.review {
            Ok(review) => reviews.push((entry.id, review)),
            Err(error) => warnings.push(error),
        }
    }

    let summaries: Vec<_> = reviews
        .iter()
        .map(|(id, review)| view::summary(*id, review))
        .collect();
    let mut output = if ctx.format.is_json() {
        json(&summaries)?
    } else {
        Output::from(summaries.iter().map(render::row).collect::<String>())
    };
    if summaries.is_empty() && !ctx.format.is_json() {
        output.notes.push("No reviews.".to_owned());
    }
    output.warnings = warnings;

    Ok(output)
}

/// List configured delegated review profiles with their names, display labels,
/// and default indicator.
pub(crate) fn profiles(ctx: &Context<'_>) -> Result<Output, String> {
    let profiles = ctx.options.profiles();
    if ctx.format.is_json() {
        return json(&profiles);
    }

    let width = profiles
        .iter()
        .map(|profile| profile.name.chars().count())
        .max()
        .unwrap_or_default();
    let mut text = String::new();
    for profile in &profiles {
        let default = if profile.default { "  (default)" } else { "" };
        text.push_str(&format!(
            "{:<width$}  {}{default}\n",
            profile.name, profile.label
        ));
    }
    let mut output = Output::from(text);
    if profiles.is_empty() {
        output.notes.push(
            "No delegated review profile is configured; add one under \
             `plugins.command.review.options.delegate.profiles`."
                .to_owned(),
        );
    }

    Ok(output)
}

/// Show a review, with its comments placed in version `asked`, or the latest.
///
/// Warns about any tracked files missing from the working tree of the review's
/// checkout.
pub(crate) fn show(ctx: &Context<'_>, id: ReviewId, asked: Option<u32>) -> Result<Output, String> {
    let review = ctx.store.read(id)?;
    let shown = version(id, &review, asked)?;
    let texts = load(&ctx.store.blobs(id), view::blobs_needed(&review, shown))?;
    let detail = view::detail(id, &review, shown, &texts);

    let mut output = if ctx.format.is_json() {
        json(&detail)?
    } else {
        Output::from(render::detail(&detail))
    };
    let owner = ctx.checkouts.owner(review.checkout.as_ref())?;
    // A removed checkout has no files to report missing.
    if let Ok(root) = ctx.checkouts.root_of(&owner) {
        output.warnings = renaming::missing_file_warnings(root, id, &review);
    }

    Ok(output)
}

/// The version `asked` names, or the latest, refused when the review has no
/// such version.
pub(crate) fn version(id: ReviewId, review: &Review, asked: Option<u32>) -> Result<u32, String> {
    let latest = review
        .latest()
        .map(|latest| latest.number)
        .ok_or_else(|| format!("{id} has no versions."))?;
    let number = asked.unwrap_or(latest);
    if review.version(number).is_none() {
        return Err(format!(
            "{id} has no version {number}; its latest is {latest}."
        ));
    }

    Ok(number)
}

/// Read each of the blobs `names`.
pub(crate) fn load<'a>(
    blobs: &Blobs,
    names: impl IntoIterator<Item = &'a str>,
) -> Result<Texts, String> {
    names
        .into_iter()
        .map(|name| Ok((name.to_owned(), blobs.get(name)?)))
        .collect()
}

/// Show what changed in the review's files from version `from` to `to`.
///
/// `to` is the latest version when not given, and `from` the one before `to`.
pub(crate) fn diff(
    ctx: &Context<'_>,
    id: ReviewId,
    from: Option<u32>,
    to: Option<u32>,
) -> Result<Output, String> {
    let review = ctx.store.read(id)?;
    let to = version(id, &review, to)?;
    let from = version(
        id,
        &review,
        Some(from.unwrap_or_else(|| previous_version(&review, to))),
    )?;

    print_changes(ctx, id, &review, [from, to], None)
}

/// Show what pass `pass` changed in the review's files: from the version it was
/// sent against to the one recorded when it ended.
pub(crate) fn diff_pass(ctx: &Context<'_>, id: ReviewId, pass: PassRef) -> Result<Output, String> {
    let review = ctx.store.read(id)?;
    let (number, span) = review.passes.span(pass).map_err(|why| why.message(id))?;

    print_changes(ctx, id, &review, span, Some(number))
}

/// Format the diff of `review` between versions `from` and `to` (or for `pass`
/// when specified), adding a note on stderr when no files changed.
fn print_changes(
    ctx: &Context<'_>,
    id: ReviewId,
    review: &Review,
    [from, to]: [u32; 2],
    pass: Option<u32>,
) -> Result<Output, String> {
    let changes = changes(&ctx.store.blobs(id), id, review, None, [from, to])?;

    if ctx.format.is_json() {
        return json(&changes);
    }

    let mut output = Output::from(render::diff(&changes));
    if changes.files.is_empty() {
        output.notes.push(match pass {
            Some(pass) => format!("Pass {pass} changed nothing in the files."),
            None => format!("Nothing changed from version {from} to version {to}."),
        });
    }

    Ok(output)
}

/// Return the default `from` version when diffing up to version `to`: the most
/// recent earlier version on the same side (working-tree or base).
///
/// The first working-tree version of a comparison has no earlier working-tree
/// version, so it compares against its base version.
/// Any other version with no predecessor compares against itself.
pub(crate) fn previous_version(review: &Review, to: u32) -> u32 {
    let base = review.is_base(to);
    let earlier = review
        .versions
        .iter()
        .map(|version| version.number)
        .filter(|number| *number < to && review.is_base(*number) == base)
        .max();
    let own_base = || review.version(to).and_then(|version| version.base);

    earlier.or_else(own_base).unwrap_or(to)
}

/// Compute the [`DiffView`] for `review` between versions `from` and `to`,
/// optionally filtered to `only` (matching its path in either version).
pub(crate) fn changes(
    blobs: &Blobs,
    id: ReviewId,
    review: &Review,
    only: Option<&str>,
    span: [u32; 2],
) -> Result<DiffView, String> {
    let texts = load(blobs, view::change_blobs(review, span))?;

    Ok(view::changes(id, review, span, only, &texts))
}

/// Open the closed review `id` again.
pub(crate) fn reopen(ctx: &Context<'_>, id: ReviewId) -> Result<Output, String> {
    let reopened = ctx
        .store
        .update(id, |review, _| Ok::<_, String>(review.reopen()))?;

    if ctx.format.is_json() {
        return json(&view::summary(id, &ctx.store.read(id)?));
    }

    Ok(if reopened {
        format!("Reopened {id}.\n")
    } else {
        format!("{id} is open already.\n")
    }
    .into())
}

/// Close review `id`, warning if any comments remain open or in draft.
pub(crate) fn close(ctx: &Context<'_>, id: ReviewId) -> Result<Output, String> {
    let at = now();
    let closed = ctx.store.update(id, |review, _| {
        review.close(at).map_err(|refusal| refusal.message(id))
    })?;
    let review = ctx.store.read(id)?;

    let mut output = if ctx.format.is_json() {
        json(&view::summary(id, &review))?
    } else if closed {
        format!("Closed {id}.\n").into()
    } else {
        format!("{id} is closed already.\n").into()
    };
    if closed {
        output.warnings.extend(unsettled(&review));
    }

    Ok(output)
}

/// Format a warning listing any open or unsent draft comments when closing
/// `review`.
fn unsettled(review: &Review) -> Option<String> {
    let numbers = |status: Status| -> Vec<String> {
        review
            .comments
            .iter()
            .filter(|comment| comment.status() == status)
            .map(|comment| format!("#{}", comment.number))
            .collect()
    };
    let parts: Vec<String> = [
        (numbers(Status::Open), "still open"),
        (numbers(Status::Draft), "never sent"),
    ]
    .into_iter()
    .filter(|(numbers, _)| !numbers.is_empty())
    .map(|(numbers, state)| format!("{} {state}", numbers.join(", ")))
    .collect();

    (!parts.is_empty()).then(|| format!("Closed with comments {}.", parts.join(" and ")))
}
