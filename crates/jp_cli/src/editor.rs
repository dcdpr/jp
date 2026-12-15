mod parser;

use std::{
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::{self, Read as _, Write as _},
    sync::Arc,
};

use camino::{Utf8Path, Utf8PathBuf};
use camino_tempfile::NamedUtf8TempFile;
use chrono::{FixedOffset, Local};
use jp_config::{
    AppConfig, PartialAppConfig, ToPartial as _,
    editor::EditorConfig,
    meta::{PartialMetaConfig, UnknownFieldsConfig},
    model::parameters::PartialReasoningConfig,
    unknown::{self, Source, UnknownField},
};
use jp_conversation::{
    ConversationStream,
    event::{ChatResponse, EventKind},
    stream::ConversationEventWithConfigRef,
};
use jp_editor::{EditOutcome, EditRequest, EditorBackend, EditorError, TerminalEditorBackend};
use jp_printer::Printer;
pub(crate) use parser::draft_query_text;
use sha2::{Digest as _, Sha256};
use tracing::{info, warn};

use crate::{
    config_pipeline::global_fields_message,
    editor::parser::QueryDocument,
    error::{Error, Result},
};

/// The result type of the [`EditorBackend`] trait methods.
///
/// Named to keep the crate's own [`Result`] alias visible in this module.
type EditorResult<T> = std::result::Result<T, EditorError>;

/// Build a terminal editor backend from the resolved editor configuration.
///
/// Returns `None` when no editor command resolves: neither `editor.cmd` is set
/// nor does a configured editor environment variable point at an installed
/// binary.
///
/// Every edit run through the returned backend suspends the printer's status
/// region for its duration, so the editor owns the terminal alone.
pub(crate) fn build_editor_backend(
    config: &EditorConfig,
    printer: &Printer,
) -> Option<Arc<dyn EditorBackend>> {
    let command = config.resolve()?.to_string();

    config.command().map(|cmd| {
        Arc::new(SuspendingEditor {
            command,
            inner: Arc::new(TerminalEditorBackend::new(cmd)),
            printer: printer.clone(),
        }) as Arc<dyn EditorBackend>
    })
}

/// An editor backend that hands the terminal over for the length of an edit.
///
/// The editor is a child process painting the screen directly, outside every
/// stream the printer serializes.
/// Suspending erases any status region and blocks redraws until the child
/// exits, so the printer's worker never writes into the editor's display.
struct SuspendingEditor {
    /// The resolved editor command line (`code --wait`).
    ///
    /// Logged before each edit so a trace shows which program was handed the
    /// terminal.
    command: String,

    /// The backend that actually spawns the editor.
    inner: Arc<dyn EditorBackend>,

    /// The printer whose status region is suspended around each edit.
    printer: Printer,
}

impl EditorBackend for SuspendingEditor {
    fn edit_text(&self, content: &str) -> EditorResult<(EditOutcome, String)> {
        info!(editor = %self.command, "Opening configured editor.");
        let _pause = self.printer.suspend_status();
        self.inner.edit_text(content)
    }

    fn edit_file(&self, req: EditRequest<'_>) -> EditorResult<EditOutcome> {
        info!(editor = %self.command, "Opening configured editor.");
        let _pause = self.printer.suspend_status();
        self.inner.edit_file(req)
    }
}

/// Surface an editor failure that JP recovered from rather than aborting.
///
/// The full error goes to the diagnostics channel (`tracing`, visible with
/// `-vvv` or in the log file); a concise notice goes to the chrome channel
/// (stderr) so the user actually sees that their editor didn't open.
/// `recovery` names what JP did instead (e.g. "Continuing with the inline
/// editor.").
///
/// The notice carries the prompt session's origin, so it reaches the user while
/// the session that opened the editor still owns the terminal.
/// It explains a widget that is about to re-open, and held back it would land
/// after the user has already answered that widget.
///
/// Safe to call between inline-reply prompts: the `reedline` engine is dropped
/// when `InlineReply::prompt` returns, so the terminal is back in cooked mode
/// by the time this writes.
/// The leading newline starts the notice on a fresh line below the prompt.
pub(crate) fn report_editor_failure(printer: &Printer, error: &EditorError, recovery: &str) {
    warn!(%error, "editor failed during reply/edit");
    printer.prompt_eprintln(format!(
        "\n⚠ Couldn't open your editor: {error}. {recovery}"
    ));
}

/// The name of the file used to store the current query message.
pub(crate) const QUERY_FILENAME: &str = "QUERY_MESSAGE.md";

/// A stored query draft's fingerprint: a short hash of the file's content.
///
/// Content rather than modification time, so a rewrite with identical text is
/// not mistaken for someone else's edit.
pub(crate) fn draft_revision(content: &str) -> String {
    let digest = Sha256::digest(content.as_bytes());
    digest[..8].iter().fold(String::new(), |mut acc, byte| {
        let _ = write!(acc, "{byte:02x}");
        acc
    })
}

/// Replace the query draft at `path` with `content`, leaving the old draft in
/// place if the write fails.
///
/// Writes `content` to a temporary file in the same directory as `path` and
/// atomically renames it into place, so a partial write cannot truncate the
/// existing draft.
///
/// # Errors
///
/// Returns an error if the temporary file cannot be created, written, or
/// renamed over `path`.
pub(crate) fn write_draft_file(path: &Utf8Path, content: &str) -> io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Utf8Path::new("."));

    let mut tmp = NamedUtf8TempFile::new_in(dir)?;
    tmp.write_all(content.as_bytes())?;
    tmp.persist(path)?;

    Ok(())
}

/// Options for opening an editor.
#[derive(Debug)]
pub(crate) struct Options {
    /// The working directory to use.
    cwd: Option<Utf8PathBuf>,

    /// The initial content to use.
    content: Option<String>,

    /// Whether to force write the file, even if it already exists.
    force_write: bool,
}

impl Options {
    pub(crate) fn new() -> Self {
        Self {
            cwd: None,
            content: None,
            force_write: false,
        }
    }

    /// Add a working directory to the editor options.
    #[must_use]
    pub(crate) fn with_cwd(mut self, cwd: impl Into<Utf8PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Add content to the editor options.
    #[must_use]
    pub(crate) fn with_content(mut self, content: impl Into<String>) -> Self {
        self.content = Some(content.into());
        self
    }

    /// Force write the file, even if it already exists.
    #[must_use]
    pub(crate) fn with_force_write(mut self, force_write: bool) -> Self {
        self.force_write = force_write;
        self
    }
}

pub(crate) struct RevertFileGuard {
    path: Option<Utf8PathBuf>,
    orig: String,
    exists: bool,
}

impl RevertFileGuard {
    pub(crate) fn disarm(&mut self) {
        self.path.take();
    }
}

impl Drop for RevertFileGuard {
    fn drop(&mut self) {
        // No path, means this guard was disarmed.
        let Some(path) = &self.path else {
            return;
        };

        // File did not exist, so we remove it, and any empty parent
        // directories.
        if !self.exists {
            let _rm = fs::remove_file(path);
            let mut path = path.clone();
            while let Some(parent) = path.parent() {
                let Ok(mut dir) = fs::read_dir(parent) else {
                    break;
                };

                if dir.next().is_some() {
                    break;
                }

                let _rm = fs::remove_dir(parent);
                path = parent.to_owned();
            }

            return;
        }

        // File existed, so we restore the original content.
        let _write = fs::write(path, &self.orig);
    }
}

/// Open an editor for the given file with the given content.
///
/// If the file exists, it will be opened, but the content will not be modified
/// (in other words, `content` is ignored).
///
/// When the editor is closed, the interaction outcome and the file's contents
/// are returned.
/// On [`EditOutcome::Cancelled`] the contents reflect whatever the editor left
/// on disk; the caller decides how to treat a cancellation.
pub(crate) fn open(
    path: Utf8PathBuf,
    options: Options,
    editor: &dyn EditorBackend,
) -> Result<(EditOutcome, String, RevertFileGuard)> {
    let Options {
        cwd,
        content,
        force_write,
    } = options;

    let exists = path.exists();
    let guard = RevertFileGuard {
        path: Some(path.clone()),
        orig: fs::read_to_string(&path).unwrap_or_default(),
        exists,
    };

    let existing_content = fs::read_to_string(&path).unwrap_or_default();

    if !exists || existing_content.is_empty() || force_write {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;

        let mut current_content = String::new();
        file.read_to_string(&mut current_content)?;

        file.write_all(content.unwrap_or_default().as_bytes())?;
        file.write_all(current_content.as_bytes())?;
    }

    let outcome = editor
        .edit_file(EditRequest {
            paths: std::slice::from_ref(&path),
            cwd: cwd.as_deref(),
        })
        .map_err(|error| Error::Editor(error.to_string()))?;

    // Read the edited content
    let content = fs::read_to_string(path)?;

    Ok((outcome, content, guard))
}

/// What the user wrote in the query editor.
#[derive(Debug)]
pub(crate) struct EditedQuery {
    /// The query text.
    pub query: String,

    /// The configuration the draft's config block sets.
    pub config: PartialAppConfig,

    /// The keys of the config block that no field accepts, and that the user is
    /// to be notified about.
    pub unknown_fields: Vec<UnknownField>,
}

/// Open an editor for the user to input or edit text using a file in the
/// workspace
///
/// The editor reopens, showing the reason, when the draft's config block cannot
/// be read: it is not valid TOML, a value does not fit its field, or it holds a
/// key that `config.unknown_fields` rejects.
pub(crate) fn edit_query(
    config: &AppConfig,
    conversation_root: &Utf8Path,
    stream: &ConversationStream,
    query: &str,
    editor: &dyn EditorBackend,
    config_error: Option<&str>,
) -> Result<EditedQuery> {
    let query_file_path = conversation_root.join(QUERY_FILENAME);
    let existing_content = fs::read_to_string(&query_file_path).unwrap_or_default();
    let mut doc = QueryDocument::try_from(existing_content.as_str()).unwrap_or_default();

    if doc.query.is_empty() {
        doc.query = query;
    }

    // A draft kept from an earlier run carries the config that run pre-filled.
    // Show this run's config instead, keeping only what the user edited.
    let seed = config_seed(config);
    let seed_json = serde_json::to_string(&seed)
        .ok()
        .filter(|json| !json.contains("-->"));
    let block = match reconcile_config_block(doc.meta.config.value, doc.meta.config.seed, &seed) {
        ConfigBlock::Keep => None,
        ConfigBlock::Replace(block) => Some(block),
    };
    if let Some(block) = &block {
        doc.meta.config.value = block;
        doc.meta.config.seed = seed_json.as_deref();
    }

    if let Some(error) = config_error {
        doc.meta.config.error = Some(error);
    }

    let history_value = build_history_text(stream, *Local::now().offset());
    doc.meta.history.value = &history_value;

    let options = Options::new()
        .with_cwd(conversation_root)
        .with_content(doc)
        .with_force_write(true);

    let (outcome, content, mut guard) = open(query_file_path.clone(), options, editor)?;

    // A cancelled editor (non-zero exit) sends nothing: return an empty query so
    // the caller skips it, and let the guard revert `QUERY_MESSAGE.md`.
    if outcome == EditOutcome::Cancelled {
        return Ok(EditedQuery {
            query: String::new(),
            config: PartialAppConfig::empty(),
            unknown_fields: vec![],
        });
    }

    let doc = QueryDocument::try_from(content.as_str()).unwrap_or_default();
    let mut partial = PartialAppConfig::empty();
    let mut unknown_fields = vec![];
    if !doc.meta.config.value.is_empty() {
        match read_config_block(doc.meta.config.value, &config.config.unknown_fields) {
            // A block that did not parse when the editor opened was shown with
            // the seed it was written with. Now that it reads, the pre-filled
            // fields the user left alone take this run's values; for a block
            // that was refreshed on open this changes nothing.
            Ok((v, notify)) => {
                unknown_fields = notify;
                partial = match parse_seed(doc.meta.config.seed) {
                    Some(stored) => refresh_untouched(v, Some(&stored), &seed),
                    None => v,
                };
            }
            Err(error) => {
                return edit_query(config, conversation_root, stream, "", editor, Some(&error));
            }
        }
    }

    guard.disarm();
    Ok(EditedQuery {
        query: doc.query.to_owned(),
        config: partial,
        unknown_fields,
    })
}

/// Read the config block of a query draft.
///
/// Returns the configuration the block sets, and the keys in it that no field
/// accepts and that `settings` says to notify the user about.
///
/// # Errors
///
/// Returns the reason to show the user when the block is not valid TOML, holds
/// a value that does not fit its field, or holds a key that `settings` rejects.
fn read_config_block(
    block: &str,
    settings: &UnknownFieldsConfig,
) -> std::result::Result<(PartialAppConfig, Vec<UnknownField>), String> {
    let partial = toml::from_str::<PartialAppConfig>(block).map_err(|error| error.to_string())?;
    let notify = unknown::check(unknown_block_fields(block), &settings.to_partial())
        .map_err(|error| error.to_string())?;

    // The block configures this conversation, and `[config]` is global.
    if partial.config != PartialMetaConfig::default() {
        return Err(global_fields_message(&partial.config));
    }

    Ok((partial, notify))
}

/// The keys of a draft's config block that no field accepts.
///
/// The typed read of a block ignores such a key, so finding one takes the block
/// as it was written.
/// Empty for a block that is not valid TOML.
fn unknown_block_fields(block: &str) -> Vec<UnknownField> {
    toml::from_str(block)
        .map_or_default(|written| unknown::unknown_fields(&written, &Source::QueryDraft))
}

/// The config a draft's block is pre-filled with.
///
/// A field added here must also be refreshed by [`refresh_untouched`].
fn config_seed(config: &AppConfig) -> PartialAppConfig {
    let mut seed = PartialAppConfig::empty();
    seed.assistant.model.id = config.assistant.model.id.to_partial();
    seed.assistant.model.parameters.reasoning = config
        .assistant
        .model
        .parameters
        .reasoning
        .map(|v| v.to_partial())
        .or(Some(PartialReasoningConfig::Auto));

    seed
}

/// What to do with a draft's config block when the editor opens it.
#[derive(Debug, PartialEq)]
enum ConfigBlock {
    /// Show the block exactly as stored, with its stored seed.
    Keep,

    /// Show this TOML instead, with the current seed.
    Replace(String),
}

/// Bring a stored config block up to date with the config of this run.
///
/// The pre-filled fields the user left alone take `seed`'s values, and every
/// other field is kept as written; see [`refresh_untouched`].
///
/// A block that is not valid TOML is kept as it is, with its stored seed: its
/// fields cannot be read, and the parse error it produces reopens the editor on
/// it.
/// So is a block holding a key no field accepts: rendering it again from the
/// fields that were read would delete the key the user wrote.
/// [`edit_query`] refreshes either one when it reads the block back.
fn reconcile_config_block(
    block: &str,
    stored_seed: Option<&str>,
    seed: &PartialAppConfig,
) -> ConfigBlock {
    let render = |partial: &PartialAppConfig| {
        ConfigBlock::Replace(toml::to_string_pretty(partial).unwrap_or_default())
    };

    if block.is_empty() {
        return render(seed);
    }

    let Ok(stored) = toml::from_str::<PartialAppConfig>(block) else {
        return ConfigBlock::Keep;
    };
    if !unknown_block_fields(block).is_empty() {
        return ConfigBlock::Keep;
    }

    let stored_seed = parse_seed(stored_seed);
    let refreshed = refresh_untouched(stored.clone(), stored_seed.as_ref(), seed);
    if stored_seed.is_none() && refreshed != stored {
        warn!("Refreshing the pre-filled config of a query draft written without a seed.");
    }

    render(&refreshed)
}

/// Read a draft's stored config seed, if it has a readable one.
fn parse_seed(json: Option<&str>) -> Option<PartialAppConfig> {
    json.and_then(|json| serde_json::from_str(json).ok())
}

/// Give the pre-filled fields of `block` that the user left alone the values
/// `seed` has.
///
/// A pre-filled field counts as left alone while it still holds the value
/// `stored_seed` filled it with.
/// Without a `stored_seed` nothing tells an edit apart from a pre-filled value,
/// so every pre-filled field takes `seed`'s value.
///
/// Every field the block was not pre-filled with is the user's own addition and
/// is returned exactly as written, merge strategy included: diffing it against
/// a seed that never held it would read it as a change from nothing, and lose
/// the strategy that says how it merges.
///
/// Covers the same fields [`config_seed`] fills.
fn refresh_untouched(
    mut block: PartialAppConfig,
    stored_seed: Option<&PartialAppConfig>,
    seed: &PartialAppConfig,
) -> PartialAppConfig {
    let stored = stored_seed.map(|stored| &stored.assistant.model);
    let model = &mut block.assistant.model;

    if stored.is_none_or(|stored| stored.id == model.id) {
        model.id = seed.assistant.model.id.clone();
    }

    if stored.is_none_or(|stored| stored.parameters.reasoning == model.parameters.reasoning) {
        model.parameters.reasoning = seed.assistant.model.parameters.reasoning.clone();
    }

    block
}

fn build_history_text(history: &ConversationStream, local_offset: FixedOffset) -> String {
    let mut text = String::new();

    if !history.is_empty() {
        text.push_str("\n# Conversation History (last 10 entries)");
    }

    // Filter before `take(10)` so a tool-heavy turn does not crowd out
    // surrounding messages.
    let messages = history
        .iter_with_config()
        .rev()
        .filter_map(|event| history_entry(&event, local_offset))
        .take(10);

    text.extend(messages);
    text
}

const HISTORY_WRAP_WIDTH: usize = 80;

/// Render a `ChatRequest` or non-reasoning `ChatResponse` for the editor
/// history.
///
/// Reasoning, tool calls, inquiries, and turn boundaries return `None`.
fn history_entry(
    event: &ConversationEventWithConfigRef<'_>,
    local_offset: FixedOffset,
) -> Option<String> {
    let timestamp = event
        .event
        .timestamp
        .with_timezone(&local_offset)
        .format("%Y-%m-%d %H:%M:%S");

    // `experimental_minimize_commonmark` stays off: it re-parses and re-renders
    // the whole message once per escape, which takes seconds on a long reply
    // full of `_`, `*`, or `[` and delays opening the editor.
    let options = comrak::Options {
        render: comrak::options::Render {
            width: HISTORY_WRAP_WIDTH,
            r#unsafe: true,
            prefer_fenced: true,
            ..Default::default()
        },
        ..Default::default()
    };

    let model = &event.config.assistant.model.id;
    let mut buf = String::new();
    match &event.event.kind {
        EventKind::ChatRequest(request) => {
            buf.push_str(&format!("\n\n## You on {timestamp}\n\n"));
            buf.push_str(comrak::markdown_to_commonmark(&request.content, &options).trim());
        }
        EventKind::ChatResponse(ChatResponse::Message { message }) => {
            buf.push_str(&format!("\n\n## Assistant ({model}) on {timestamp}\n\n"));
            buf.push_str(comrak::markdown_to_commonmark(message, &options).trim());
        }
        EventKind::ChatResponse(ChatResponse::Structured { data }) => {
            buf.push_str(&format!(
                "\n\n## Assistant (structured) ({model}) on {timestamp}\n\n"
            ));
            buf.push_str("```json\n");
            if let Ok(pretty) = serde_json::to_string_pretty(data) {
                buf.push_str(&pretty);
            } else {
                buf.push_str(&data.to_string());
            }
            buf.push_str("\n```");
        }
        _ => return None,
    }

    buf.push_str("\n\n");
    Some(buf)
}

#[cfg(test)]
pub(crate) mod tests;
