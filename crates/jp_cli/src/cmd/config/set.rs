use std::{env, fs};

use camino::{Utf8Path, Utf8PathBuf};
use clap::{ArgMatches, Command};
use jp_config::{
    PartialAppConfig,
    fs::{ConfigFile, ConfigLoader, ConfigLoaderError, Format, user_global_config_dir},
};
use jp_conversation::stream::ApplyDelta;
use jp_printer::Printer;
use jp_workspace::ConversationHandle;

use super::Target;
use crate::{
    KeyValueOrPath,
    cli::CommandArgs,
    cmd::{
        ConversationLoadRequest, Error, Output,
        conversation_id::FlagIds,
        lock::{LockOutcome, LockRequest, acquire_lock},
    },
    config_pipeline,
    ctx::Ctx,
};

/// `jp config set`.
///
/// Writes to the conversations `--id` names, or else to one configuration file:
/// the workspace's, when no target flag is given.
#[derive(Debug)]
pub(crate) struct Set {
    file_target: Target,
    conversation: FlagIds<false, true>,
}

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

        FlagIds::<false, true>::augment(cmd)
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        Ok(Self {
            file_target: Target::from_matches(matches),
            conversation: FlagIds::from_matches(matches)?,
        })
    }
}

impl Set {
    pub(crate) async fn run(self, ctx: &mut Ctx, handles: Vec<ConversationHandle>) -> Output {
        let base = ctx.config().to_partial();
        let config_delta = config_pipeline::build_partial_from_cfg_args(
            &ctx.term.args.config,
            &base,
            Some(&ctx.workspace),
            ctx.fs_backend.as_deref(),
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

    /// Write `cfg_args` to the user-global configuration file, from outside
    /// every workspace.
    ///
    /// A bare `--cfg` path is searched for in the user-global config directory
    /// only.
    pub(crate) fn run_user_global(&self, printer: &Printer, cfg_args: &[KeyValueOrPath]) -> Output {
        debug_assert!(self.targets_user_global());

        let cwd = env::current_dir()?;
        let cwd = Utf8PathBuf::from_path_buf(cwd)
            .map_err(|path| format!("path is not UTF-8: {}", path.display()))?;
        let base = crate::load_base_partial(None, cwd)?;
        let config_delta =
            config_pipeline::build_partial_from_cfg_args(cfg_args, &base, None, None)?;

        let path = write_user_global(&user_global_directory()?, &config_delta)?;
        printer.println(format!("Set configuration in {path}"));
        Ok(())
    }

    pub(crate) fn conversation_load_request(&self) -> ConversationLoadRequest {
        ConversationLoadRequest::explicit_or_none(&self.conversation)
    }
}

/// The directory holding the user-global configuration file.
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

/// An empty `config.toml` in `directory`, not yet written to disk.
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
