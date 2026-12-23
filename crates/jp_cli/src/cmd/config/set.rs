use std::{env, fs};

use camino::{Utf8Path, Utf8PathBuf};
use clap::{Arg, ArgMatches, Command, error::ErrorKind};
use jp_config::{
    AppConfig, PartialAppConfig,
    fs::{ConfigFile, ConfigLoader, ConfigLoaderError, Format, user_global_config_dir},
    meta::PartialMetaConfig,
};
use jp_conversation::stream::ApplyDelta;
use jp_printer::Printer;
use jp_storage::backend::FsStorageBackend;
use jp_workspace::{ConversationHandle, Workspace};

use super::Target;
use crate::{
    KeyValueOrPath,
    cli::{
        CommandArgs, Spelling,
        flag::{Flag, FreeText as _, PositionalWords},
    },
    cmd::{
        ConversationLoadRequest, Error, Output,
        conversation_id::{FlagIds, Ids},
        lock::{LockOutcome, LockRequest, acquire_lock},
    },
    config_pipeline::{self, CfgTarget, global_fields_message},
    ctx::Ctx,
};

/// `jp config set`.
///
/// Writes `values` to the conversations specified by `--id`, or to a single
/// configuration file (defaulting to the workspace config file).
#[derive(Debug)]
pub(crate) struct Set {
    file_target: Target,
    conversation: FlagIds<false, true>,
    values: Vec<KeyValueOrPath>,
}

/// The clap id of the values to write.
const VALUES: &str = "values";

impl CommandArgs for Set {
    fn augment(cmd: Command) -> Command {
        let cmd = Target::augment(
            cmd,
            "FileTarget",
            [
                "Write to the workspace's user-specific configuration file",
                "Write to the global user-specific configuration file",
                "Write to the current-working-directory configuration file",
            ],
            Some("id"),
        );

        // Not marked `required` in clap: a token consumed by `--id` may turn
        // out to be the first value, which is only resolved in
        // `from_spelled_matches`.
        FlagIds::<false, true>::augment(cmd).arg(
            Arg::new(VALUES)
                .value_name("VALUE")
                .num_args(1..)
                .help("Configuration values to write")
                .long_help(
                    "Configuration values to write.\n\nAccepts the same formats as `--cfg`: a \
                     `KEY=VALUE` assignment, a JSON object, or a path to a config file. Values \
                     are applied left to right.",
                ),
        )
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        Self::from_spelled_matches(matches, &Spelling::default())
    }

    fn from_spelled_matches(
        matches: &ArgMatches,
        spelling: &Spelling,
    ) -> Result<Self, clap::Error> {
        let mut words = PositionalWords::read(matches, VALUES);
        let conversation =
            Flag::<Ids<false, true, false>>::decide_now(matches, spelling, &mut words)?;

        Ok(Self {
            file_target: Target::from_matches(matches),
            conversation,
            values: parse_values(&words.into_words())?,
        })
    }
}

/// Parse positional value arguments into configuration assignments or paths.
///
/// # Errors
///
/// Returns an error if `words` is empty, if any word fails to parse, or if a
/// word is a reset keyword (`NONE` or `WORKSPACE`), which cannot be persisted
/// to a file or config delta.
fn parse_values(words: &[String]) -> Result<Vec<KeyValueOrPath>, clap::Error> {
    if words.is_empty() {
        return Err(clap::Error::raw(
            ErrorKind::MissingRequiredArgument,
            "the following required arguments were not provided:\n  <VALUE>...\n",
        ));
    }

    words
        .iter()
        .map(|word| match word.parse::<KeyValueOrPath>() {
            Ok(KeyValueOrPath::Keyword(_)) => Err(format!(
                "`{word}` is a reset keyword and cannot be saved as a value; pass it to `--cfg` \
                 on a query instead"
            )),
            Ok(value) => Ok(value),
            Err(error) => Err(error.to_string()),
        })
        .collect::<Result<_, _>>()
        .map_err(|error| {
            clap::Error::raw(
                ErrorKind::ValueValidation,
                format!("invalid value for '<VALUE>...': {error}\n"),
            )
        })
}

impl Set {
    pub(crate) async fn run(self, ctx: &mut Ctx, handles: Vec<ConversationHandle>) -> Output {
        let config_delta = config_delta(
            &self.values,
            &ctx.config().to_partial(),
            Some(&ctx.workspace),
            ctx.fs_backend.as_deref(),
            !handles.is_empty(),
        )?;

        if handles.is_empty() {
            self.set_in_file(ctx, &config_delta)
        } else {
            Self::set_in_conversations(ctx, handles, config_delta).await
        }
    }

    async fn set_in_conversations(
        ctx: &mut Ctx,
        handles: Vec<ConversationHandle>,
        mut config_delta: PartialAppConfig,
    ) -> Output {
        config_delta.resolve_model_aliases(&ctx.config().providers.llm.aliases);

        for handle in handles {
            let lock = match acquire_lock(LockRequest::from_ctx(handle, ctx)).await? {
                LockOutcome::Acquired(lock) => lock,
                LockOutcome::NewConversation => unreachable!("new conversation not allowed"),
                LockOutcome::ForkConversation(_) => unreachable!("fork not allowed"),
            };

            let id = lock.id();
            let current = lock
                .events()
                .config_partial()
                .map_err(jp_conversation::Error::from)?;
            let record = config_pipeline::override_to_record(&current, config_delta.clone())?;

            if let Some((delta, unsets)) = record {
                let apply = ApplyDelta::with_unsets(ctx.now(), delta, unsets);
                lock.into_mut()
                    .update_events_and_flush(|events| events.add_config_delta(apply))?;
            }

            ctx.printer
                .println(format!("Set configuration in conversation {id}"));
        }
        Ok(())
    }

    fn set_in_file(self, ctx: &mut Ctx, config_delta: &PartialAppConfig) -> Output {
        let path = if self.targets_user_global() {
            write_user_global(&user_global_directory()?, config_delta)?
        } else {
            let Some(config) = self.file_target.config_file(ctx)? else {
                return Err("No configuration file found for the given target.".into());
            };

            write_delta(config, config_delta)?
        };

        ctx.printer.println(format!("Set configuration in {path}"));
        Ok(())
    }

    /// Whether this run writes the user-global configuration file.
    ///
    /// That file belongs to no workspace, so writing it works without one.
    pub(crate) fn targets_user_global(&self) -> bool {
        self.file_target.user_global
    }

    /// Write `self.values` to the user-global configuration file without a
    /// workspace.
    ///
    /// File paths in `self.values` are resolved against
    /// `config.config_load_paths`.
    pub(crate) fn run_user_global(&self, printer: &Printer, config: &AppConfig) -> Output {
        debug_assert!(self.targets_user_global());

        let config_delta = config_delta(&self.values, &config.to_partial(), None, None, false)?;

        let path = write_user_global(&user_global_directory()?, &config_delta)?;
        printer.println(format!("Set configuration in {path}"));
        Ok(())
    }

    pub(crate) fn conversation_load_request(&self) -> ConversationLoadRequest {
        ConversationLoadRequest::explicit_or_none(&self.conversation)
    }
}

/// Build the configuration delta from `values`, rejecting keys invalid for the
/// target.
///
/// File paths in `values` are resolved against `base.config_load_paths`.
/// When `to_conversations` is `true`, global `config.*` fields are rejected.
fn config_delta(
    values: &[KeyValueOrPath],
    base: &PartialAppConfig,
    workspace: Option<&Workspace>,
    fs: Option<&FsStorageBackend>,
    to_conversations: bool,
) -> Result<PartialAppConfig, Error> {
    let target = if to_conversations {
        CfgTarget::Config
    } else {
        CfgTarget::File
    };
    let mut unknown = Vec::new();
    let config_delta = config_pipeline::build_partial_from_cfg_args(
        values,
        base,
        workspace,
        fs,
        target,
        &mut unknown,
    )?;

    // `config.*` controls per-run loading behavior and is never read from a
    // conversation, so refuse to write it there.
    if to_conversations && config_delta.config != PartialMetaConfig::default() {
        return Err(global_fields_message(&config_delta.config).into());
    }

    // Unrecognized keys are dropped from the delta; refuse them regardless of
    // `config.unknown_fields` so `jp config set` never reports success for a
    // key it did not write.
    if !unknown.is_empty() {
        let fields: Vec<_> = unknown
            .iter()
            .map(|field| format!("`{}`", field.dotted_path()))
            .collect();

        return Err(format!("Unknown configuration fields: {}", fields.join(", ")).into());
    }

    Ok(config_delta)
}

/// Return the directory containing the user-global configuration file.
fn user_global_directory() -> Result<Utf8PathBuf, Error> {
    let home = env::home_dir().and_then(|home| Utf8PathBuf::from_path_buf(home).ok());

    Ok(user_global_config_dir(home.as_deref())
        .ok_or("cannot locate the user-global configuration directory")?)
}

/// Merge `delta` into the user-global configuration file in `directory`.
///
/// Creates `config.toml`, and `directory` with it, when no configuration file
/// exists there yet.
/// Returns the path written.
fn write_user_global(directory: &Utf8Path, delta: &PartialAppConfig) -> Result<Utf8PathBuf, Error> {
    let config = match ConfigLoader::default().load(directory) {
        Ok(config) => config,
        Err(ConfigLoaderError::NotFound { .. }) => new_toml_file(directory),
        Err(ConfigLoaderError::PathIsNotADirectory { .. }) if !directory.exists() => {
            new_toml_file(directory)
        }
        Err(error) => return Err(error.into()),
    };

    write_delta(config, delta)
}

/// Create an in-memory empty `config.toml` under `directory`.
fn new_toml_file(directory: &Utf8Path) -> ConfigFile {
    ConfigFile {
        path: directory.join("config.toml"),
        format: Format::Toml,
        content: String::new(),
    }
}

/// Merge `delta` into `config`, keeping its other content as written, and write
/// the result to disk.
///
/// Returns the path written.
fn write_delta(mut config: ConfigFile, delta: &PartialAppConfig) -> Result<Utf8PathBuf, Error> {
    config.merge_delta(delta)?;

    if let Some(parent) = config.path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&config.path, &config.content)?;

    Ok(config.path)
}

#[cfg(test)]
#[path = "set_tests.rs"]
mod tests;
