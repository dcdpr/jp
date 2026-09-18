use std::{fmt::Write as _, fs, str::FromStr, time::Duration};

use camino::Utf8PathBuf;
use chrono::Utc;
use clap::ArgGroup;
use crossterm::style::Stylize as _;
use inquire::Confirm;
use jp_config::PartialAppConfig;
use jp_conversation::ConversationId;
use jp_editor::{EditOutcome, EditRequest};
use jp_storage::{
    LoadError,
    backend::{FsStorageBackend, LoadBackend, Projection},
};
use jp_workspace::ConversationHandle;

use super::{path::resolve_paths, title};
use crate::{
    cmd::{
        ConversationLoadRequest, Output,
        conversation_id::PositionalIds,
        lock::{LockOutcome, LockRequest, acquire_lock},
    },
    ctx::Ctx,
    editor::build_editor_backend,
    error::Error,
};

#[derive(Debug, clap::Args)]
// The file flags name which files to open, so several of them compose; an
// implicitly declared group would allow only one.
#[command(group(ArgGroup::new("file").multiple(true)))]
pub(crate) struct Edit {
    #[command(flatten)]
    target: PositionalIds<true, true>,

    /// Toggle whether the conversation is kept local to your machine.
    ///
    /// Every conversation is stored durably on your machine.
    /// A non-local conversation is additionally projected into the workspace's
    /// `.jp/conversations/` directory so it can be committed to version
    /// control; a local conversation is not, keeping it out of version control.
    /// Without a value, toggles the current state.
    #[arg(long, group = "property")]
    local: Option<Option<bool>>,

    /// Toggle pinning of the conversation.
    ///
    /// Pinned conversations are displayed prominently in listings and pickers.
    /// Without a value, toggles the current pin state.
    #[arg(long, group = "property")]
    pin: Option<Option<bool>>,

    /// Toggle or set the expiration time of the conversation.
    ///
    /// Without a value, toggles: removes expiration if set, or sets it to
    /// expire immediately (when no longer active) if unset.
    ///
    /// Accepts a duration (e.g. `1h`, `30m`) or `now` for immediate expiration.
    #[arg(long = "tmp", group = "property", conflicts_with = "no_expires_at")]
    expires_at: Option<Option<ExpirationDuration>>,

    /// Remove the expiration time of the conversation.
    #[arg(long = "no-tmp", group = "property")]
    no_expires_at: bool,

    /// Set the title of the conversation.
    ///
    /// Without a value, generates one with an LLM and offers the candidates as
    /// a picker — the same as `conversation title`, which additionally exposes
    /// the model and candidate count.
    #[arg(long, group = "property", conflicts_with = "no_title")]
    title: Option<Option<String>>,

    /// Remove the title of the conversation.
    #[arg(long, group = "property")]
    no_title: bool,

    /// Open `events.json` in `$EDITOR`.
    ///
    /// Each entry carries an `event_id` identifying it.
    /// Keep it when you edit an entry's content, and drop it when you add one:
    /// a missing, empty, or duplicated ID is replaced on the next load.
    #[arg(long, short = 'e', group = "file", conflicts_with = "property")]
    events: bool,

    /// Open `metadata.json` in `$EDITOR`.
    #[arg(long, short = 'm', group = "file", conflicts_with = "property")]
    metadata: bool,

    /// Open `base_config.json` in `$EDITOR`.
    #[arg(long, short = 'b', group = "file", conflicts_with = "property")]
    base_config: bool,
}

impl Edit {
    pub(crate) fn conversation_load_request(&self) -> ConversationLoadRequest {
        ConversationLoadRequest::explicit_or_session(&self.target)
    }

    pub(crate) async fn run(self, ctx: &mut Ctx, handles: Vec<ConversationHandle>) -> Output {
        if self.has_property_flags() {
            return self.run_property_edit(ctx, handles).await;
        }

        self.run_open_editor(ctx, &handles)
    }

    /// Whether any metadata mutation flag is set.
    fn has_property_flags(&self) -> bool {
        self.local.is_some()
            || self.pin.is_some()
            || self.expires_at.is_some()
            || self.no_expires_at
            || self.title.is_some()
            || self.no_title
    }

    /// Open the conversation directory or specific files in `$EDITOR`.
    ///
    /// After the editor exits, the edited files are validated by loading them
    /// back exactly as the next startup would.
    /// A malformed edit is never committed: the parse error is printed, and the
    /// user is asked whether to re-open the editor to fix it or discard the
    /// edit (restoring the original files).
    /// In non-interactive mode an invalid edit is discarded with an error
    /// rather than prompting.
    ///
    /// A non-interactive invocation never opens the editor at all: the editor
    /// is a child process that exits when a person saves and closes it, so with
    /// nobody there it blocks forever on a buffer no one will close.
    /// There is nothing else this command can do, so it fails instead.
    fn run_open_editor(self, ctx: &mut Ctx, handles: &[ConversationHandle]) -> Output {
        let config = ctx.config();
        let editor = match build_editor_backend(&config.editor, &ctx.printer) {
            Some(editor) if ctx.term.interactive => editor,
            None => return Err(Error::MissingEditor.into()),
            Some(_) => {
                return Err(Error::NonInteractiveEditor {
                    suggestion: "Run this from a terminal, or edit the files directly at the path \
                                 from `jp conversation path`.",
                }
                .into());
            }
        };

        let fs = ctx
            .fs_backend
            .clone()
            .ok_or("no filesystem storage configured")?;

        let (events, metadata, base_config) = self.edited_files();

        let ids: Vec<_> = handles.iter().map(ConversationHandle::id).collect();
        let mut paths = Vec::new();
        let mut edited = Vec::new();
        for id in &ids {
            paths.extend(resolve_paths(
                &fs,
                id,
                self.events,
                self.metadata,
                self.base_config,
            )?);
            edited.extend(resolve_paths(&fs, id, events, metadata, base_config)?);
        }

        // Snapshot the pre-edit content so an edit that fails to load can be
        // reverted, leaving the conversation untouched.
        let snapshots: Vec<(Utf8PathBuf, Option<String>)> = edited
            .iter()
            .map(|path| (path.clone(), fs::read_to_string(path).ok()))
            .collect();

        loop {
            let outcome = editor
                .edit_file(EditRequest {
                    paths: &paths,
                    cwd: None,
                })
                .map_err(|error| Error::Editor(error.to_string()))?;

            if outcome == EditOutcome::Cancelled {
                // The editor aborted (non-zero exit). Discard any partial edits
                // and leave the conversation unchanged.
                Self::restore_snapshots(&snapshots)?;
                return Err(Error::Editor(
                    "the editor was cancelled; the conversation is unchanged".to_owned(),
                )
                .into());
            }

            let Err(error) = self.validate_edits(&fs, &ids) else {
                break;
            };

            // The edit doesn't load back (e.g. malformed JSON). Show the error
            // and let the user fix or discard it — never commit a broken edit.
            let _ = writeln!(
                ctx.printer.prompt_writer(),
                "{}",
                format!("The edited file could not be loaded back:\n\n{error}\n").red()
            );

            if ctx.term.interactive
                && Confirm::new("Re-open the editor to fix it?")
                    .with_default(true)
                    .prompt()
                    .unwrap_or(false)
            {
                continue;
            }

            Self::restore_snapshots(&snapshots)?;
            return Err(Error::Editor(
                "the edit could not be loaded and was discarded; the conversation is unchanged"
                    .to_owned(),
            )
            .into());
        }

        // A managed editor command edits the workspace copy of a projected
        // conversation; re-sync the user-local copy so both roots stay
        // consistent immediately rather than awaiting lazy reconciliation.
        for id in &ids {
            fs.sync_projection(id)?;
        }

        Ok(())
    }

    /// Which of a conversation's files this invocation puts at risk, as
    /// `(events, metadata, base_config)`.
    ///
    /// Naming no file opens the conversation directory instead, from which any
    /// of the three can be changed, so all three are at risk.
    /// This is what to snapshot and what to validate; it is not what the editor
    /// opens, which for that form is the directory itself.
    const fn edited_files(&self) -> (bool, bool, bool) {
        match (self.events, self.metadata, self.base_config) {
            (false, false, false) => (true, true, true),
            flags => flags,
        }
    }

    /// Validate edited files by loading them back exactly as the next startup
    /// would, so a successful return means the edit will not be sanitized away.
    fn validate_edits(
        &self,
        fs: &FsStorageBackend,
        ids: &[ConversationId],
    ) -> Result<(), LoadError> {
        let (events, metadata, base_config) = self.edited_files();

        for id in ids {
            if events || base_config {
                // No fallback: a file the user just edited has to stand on its
                // own, rather than pass validation on values borrowed from the
                // workspace config.
                fs.load_conversation_stream(id, &PartialAppConfig::empty())?;
            }
            if metadata {
                fs.load_conversation_metadata(id)?;
            }
        }
        Ok(())
    }

    /// Restore files to their pre-edit content, removing ones that were absent.
    fn restore_snapshots(snapshots: &[(Utf8PathBuf, Option<String>)]) -> Output {
        for (path, content) in snapshots {
            match content {
                Some(content) => fs::write(path, content.as_bytes())?,
                None if path.exists() => fs::remove_file(path)?,
                None => {}
            }
        }
        Ok(())
    }

    /// Mutate conversation metadata properties.
    async fn run_property_edit(self, ctx: &mut Ctx, handles: Vec<ConversationHandle>) -> Output {
        for handle in handles {
            let lock = match acquire_lock(LockRequest::from_ctx(handle, ctx)).await? {
                LockOutcome::Acquired(lock) => lock,
                LockOutcome::NewConversation => unreachable!("new conversation not allowed"),
                LockOutcome::ForkConversation(_) => unreachable!("fork not allowed"),
            };

            let mut conv = lock.into_mut();
            if let Some(local) = self.local {
                let projection = match local {
                    Some(true) => Projection::LocalOnly,
                    Some(false) => Projection::Projected,
                    None => match conv.projection() {
                        Projection::LocalOnly => Projection::Projected,
                        Projection::Projected => Projection::LocalOnly,
                    },
                };
                conv.set_projection(projection);
            }

            if let Some(pinned) = self.pin {
                conv.update_metadata(|m| {
                    let pin = pinned.unwrap_or(!m.is_pinned());
                    m.pinned_at = if pin { Some(Utc::now()) } else { None };
                });
            }

            if let Some(ref new_title) = self.title {
                // A bare `--title` asks for a generated one; `conversation
                // title` owns that path and its flags.
                let title = if let Some(title) = new_title {
                    title.clone()
                } else {
                    let cfg = ctx.config();
                    let events = conv.events().clone();
                    title::select(ctx, &cfg, events, title::DEFAULT_COUNT, false).await?
                };

                conv.update_metadata(|m| m.title = Some(title));
            } else if self.no_title {
                conv.update_metadata(|m| m.title = None);
            }

            if let Some(ephemeral) = self.expires_at {
                conv.update_metadata(|m| match ephemeral {
                    Some(dur) => m.expires_at = Some(Utc::now() + dur.0),
                    None => {
                        // Toggle: remove if set, expire now if unset.
                        if m.expires_at.is_some() {
                            m.expires_at = None;
                        } else {
                            m.expires_at = Some(Utc::now());
                        }
                    }
                });
            } else if self.no_expires_at {
                conv.update_metadata(|m| m.expires_at = None);
            }

            // Write before reporting success, so a failed write is an error
            // rather than a confirmation the user cannot trust.
            conv.flush()?;
        }

        ctx.printer.println("Conversation(s) updated.");
        Ok(())
    }
}

/// Duration value for `--tmp`, supporting `now` as an alias for zero duration.
#[derive(Debug, Clone, Copy)]
struct ExpirationDuration(Duration);

impl FromStr for ExpirationDuration {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        if s.eq_ignore_ascii_case("now") {
            Ok(Self(Duration::ZERO))
        } else {
            humantime::parse_duration(s)
                .map(Self)
                .map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;
