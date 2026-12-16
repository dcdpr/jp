use std::{env, fs, io, str::FromStr as _};

use camino::{FromPathBufError, Utf8Path, Utf8PathBuf};
use clap::{Arg, ArgMatches, Command, value_parser};
use clean_path::Clean as _;
use crossterm::style::Stylize as _;
use duct::cmd;
use inquire::{Select, Text};
use jp_config::{
    PartialAppConfig,
    conversation::tool::RunMode,
    fs::{ConfigLoader, Format, user_global_config_dir},
    model::id::{ModelIdConfig, Name, ProviderId},
};
use jp_printer::Printer;
use jp_storage::backend::FsStorageBackend;
use jp_workspace::{DEFAULT_STORAGE_DIR, Workspace};
use schematic::ConfigEnum as _;

use crate::{cli::CommandArgs, cmd::Output, ctx::IntoPartialAppConfig};

/// `jp init`.
#[derive(Debug)]
pub(crate) struct Init {
    /// Path to initialize the workspace at, or the current directory.
    path: Option<Utf8PathBuf>,
}

impl CommandArgs for Init {
    fn augment(cmd: Command) -> Command {
        cmd.arg(
            Arg::new("path")
                .value_name("PATH")
                .value_parser(value_parser!(Utf8PathBuf))
                .help("Path to initialize the workspace at. Defaults to the current directory"),
        )
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        Ok(Self {
            path: matches.get_one("path").cloned(),
        })
    }
}

impl Init {
    /// Create the workspace at `path` and configure it through the wizard.
    ///
    /// Errors under `--no-interactive`: every value the wizard needs comes from
    /// a prompt, and no flag supplies them.
    /// Nothing reaches disk until every answer is in hand, so a run that stops
    /// early leaves no half-initialized workspace behind.
    pub(crate) fn run(&self, printer: &Printer, no_interactive: bool) -> Output {
        if no_interactive {
            return Err(
                "`jp init` asks which model to use and whether to confirm tool calls, and nobody \
                 is available to answer; run it without --no-interactive"
                    .into(),
            );
        }

        let cwd: Utf8PathBuf = std::env::current_dir()?
            .try_into()
            .map_err(FromPathBufError::into_io_error)?;

        let mut root: Utf8PathBuf = self
            .path
            .clone()
            .unwrap_or_else(|| Utf8PathBuf::from("."))
            .into_std_path_buf()
            .clean()
            .try_into()
            .map_err(FromPathBufError::into_io_error)?;

        if !root.has_root() {
            root = cwd.join(root);
        }

        // Interactive configuration
        let run_mode = Self::ask_run_mode(&mut printer.prompt_writer(), true)?;
        let (provider, name) = Self::ask_model(&mut printer.prompt_writer())?;

        // Ask for the user's display name (skipped if already configured
        // in user-global config). Writes to the user-global config so the
        // setting is shared across all workspaces.
        Self::maybe_ask_and_persist_user_name(&mut printer.prompt_writer())?;

        Self::create_workspace(&root, run_mode, provider, &name)?;

        let loc = if root == cwd {
            "current directory".to_owned()
        } else {
            root.to_string().bold().to_string()
        };

        printer.println(format!("Initialized workspace at {loc}"));
        Ok(())
    }

    /// Write the workspace: its storage directory, its ID, and the config the
    /// wizard collected.
    ///
    /// Takes the wizard's answers as arguments so it cannot run before they
    /// exist.
    /// The ID file alone is enough to make a directory look like a workspace to
    /// every later command, and one carrying no config fails all of them.
    fn create_workspace(
        root: &Utf8Path,
        run_mode: RunMode,
        provider: ProviderId,
        name: &Name,
    ) -> Output {
        fs::create_dir_all(root)?;

        let storage = root.join(DEFAULT_STORAGE_DIR);
        let id = jp_workspace::Id::new();

        // Constructing the backend is what creates the storage directory.
        let _backend = FsStorageBackend::new(&storage)?;
        id.store(&storage)?;

        fs::write(
            storage.join("config.toml"),
            indoc::formatdoc!(
                r#"
                [assistant.model.id]
                provider = "{provider}"
                name = "{name}"

                [conversation.tools.'*']
                run = "{run_mode}"
            "#
            ),
        )?;

        Ok(())
    }

    /// Ask for and persist `user.name` to user-global config, unless it is
    /// already set there.
    ///
    /// Skipped silently when no user-global config directory can be determined
    /// (e.g. `$HOME` is unset).
    /// Empty input also skips, leaving transcripts to fall back to the generic
    /// `user` label.
    fn maybe_ask_and_persist_user_name(
        writer: &mut dyn io::Write,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let home = env::home_dir().and_then(|p| Utf8PathBuf::try_from(p).ok());
        let Some(global_dir) = user_global_config_dir(home.as_deref()) else {
            return Ok(());
        };

        let loader = ConfigLoader {
            file_stem: "config".into(),
            create_if_missing: Some(Format::Toml),
            ..Default::default()
        };
        let mut config_file = loader.load(&global_dir)?;

        // If the user has already set their name in user-global config,
        // don't pester them again.
        if let Ok(existing) = toml::from_str::<PartialAppConfig>(&config_file.content)
            && existing.user.name.as_deref().is_some_and(|s| !s.is_empty())
        {
            return Ok(());
        }

        let Some(name) = Self::ask_user_name(writer)? else {
            return Ok(());
        };

        let mut partial = PartialAppConfig::empty();
        partial.user.name = Some(name);
        config_file.merge_delta(&partial)?;

        if let Some(parent) = config_file.path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&config_file.path, &config_file.content)?;

        Ok(())
    }

    /// Prompt the user for their display name, pre-filled with the best
    /// available default (see [`detect_default_user_name`]).
    /// Returns `None` when the user submits an empty value.
    ///
    /// The default is set as an *initial value* (editable), not as an `inquire`
    /// default (substituted on empty submission), so the user can clear the
    /// field and submit empty to skip attribution.
    fn ask_user_name(
        writer: &mut dyn io::Write,
    ) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        #[expect(
            clippy::disallowed_types,
            reason = "T-21aem2e: not yet opened through jp_inquire"
        )]
        let prompt = Text::new("Your name for conversations:").with_help_message(
            "Stamped onto each message you send. Press Enter to accept the pre-filled value, or \
             clear the field for the generic 'user' label.",
        );

        let initial = detect_default_user_name();
        let answer = match initial.as_deref() {
            Some(v) => prompt.with_initial_value(v).prompt_with_writer(writer)?,
            None => prompt.prompt_with_writer(writer)?,
        };

        let trimmed = answer.trim();
        Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
    }

    fn ask_run_mode(
        writer: &mut dyn io::Write,
        help: bool,
    ) -> Result<RunMode, Box<dyn std::error::Error + Send + Sync>> {
        let mut options = vec![
            format!("Yes {}", "(safest option)".green()),
            format!("No  {}", "(potentially dangerous)".red()),
        ];

        if help {
            options.push("Help…".to_owned());
        }

        #[expect(
            clippy::disallowed_types,
            reason = "T-21aem2e: not yet opened through jp_inquire"
        )]
        let answer = Select::new("Confirm before running tools?", options)
            .with_help_message(
                "You can always configure individual tools you deem safe to run without \
                 confirmation.",
            )
            .with_starting_cursor(0)
            .prompt_with_writer(writer)?;

        if answer == "Help…" {
            let _err = indoc::writedoc!(
                writer,
                r"

                    # Recommended Configuration

                    Yes (confirm before running tools)

                    # Summary

                    The assistant runs tools on your local machine, these
                    can perform destructive actions and should therefore
                    be run with a human-in-the-loop confirmation.

                    # Details

                    When using JP, the assistant needs to run tools on
                    your local machine to perform certain tasks such as
                    modifying files, running CLI tools, etc.

                    Most of these tools are safe to run, but some can
                    be potentially dangerous, depending on the
                    arguments provided to them.

                    While all of JP's built-in tools are confined to the
                    workspace root, externally supplied tools cannot be
                    restricted in the same way, and can potentially run
                    any command on your system.

                    For example, a potentially external tool `rm` could
                    take an argument `file`, which could be an absolute
                    path to a file outside of your workspace root,
                    deleting files from your system that you don't want
                    to delete.

                    To avoid this, you should configure the assistant to
                    run these tools with a human-in-the-loop confirmation.
                    This will ensure that the assistant only runs tools
                    that you explicitly allow it to run.

                    You can also configure the assistant to run tools
                    automatically, which means it will run tools without
                    asking you first.

                    The answer to this question will be used as the default
                    for all tools that are run by the assistant, but each
                    tool can also be configured to run with a different
                    mode, by editing your config file after the workspace
                    is initialized.

                "
            );
            writer.flush()?;

            return Self::ask_run_mode(writer, false);
        }

        Ok(Self::run_mode_for_answer(&answer))
    }

    fn run_mode_for_answer(answer: &str) -> RunMode {
        if answer.starts_with("Yes") {
            RunMode::Ask
        } else {
            RunMode::Allow
        }
    }

    fn ask_model(
        writer: &mut dyn io::Write,
    ) -> Result<(ProviderId, Name), Box<dyn std::error::Error + Send + Sync>> {
        let models = Self::detect_models();

        let mut options: Vec<String> = models.iter().map(ToString::to_string).collect();
        options.push("Other (enter manually)".to_string());

        #[expect(
            clippy::disallowed_types,
            reason = "T-21aem2e: not yet opened through jp_inquire"
        )]
        let ans = Select::new("Select an AI model to use:", options.clone())
            .with_help_message("We detected these models based on your environment.")
            .prompt_with_writer(writer)?;

        if ans == "Other (enter manually)" {
            let providers = ProviderId::variants();
            let provider_strs: Vec<String> = providers.iter().map(ToString::to_string).collect();

            #[expect(
                clippy::disallowed_types,
                reason = "T-21aem2e: not yet opened through jp_inquire"
            )]
            let provider_str =
                Select::new("Select a provider:", provider_strs).prompt_with_writer(writer)?;

            let provider =
                ProviderId::from_str(&provider_str).map_err(|e| io::Error::other(e.to_string()))?;

            #[expect(
                clippy::disallowed_types,
                reason = "T-21aem2e: not yet opened through jp_inquire"
            )]
            let name = Text::new("Enter the model name:")
                .with_placeholder("e.g. gpt-4o")
                .prompt_with_writer(writer)?;

            Ok((provider, Name(name)))
        } else {
            let m = models.iter().find(|m| m.to_string() == ans).unwrap();
            Ok((m.provider, m.name.clone()))
        }
    }

    fn detect_models() -> Vec<ModelIdConfig> {
        let mut models = Vec::new();

        if has_anthropic()
            && let Some(m) = default_model_id_for(ProviderId::Anthropic)
        {
            models.push(m);
        }
        if has_openai()
            && let Some(m) = default_model_id_for(ProviderId::Openai)
        {
            models.push(m);
        }
        if has_google()
            && let Some(m) = default_model_id_for(ProviderId::Google)
        {
            models.push(m);
        }

        if let Ok(output) = cmd!("ollama", "list").read() {
            for line in output.lines().skip(1) {
                let Some(name) = line.split_whitespace().next() else {
                    continue;
                };

                if name.is_empty() {
                    continue;
                }

                let name = name.split(':').next().unwrap_or(name);
                models.push(ModelIdConfig {
                    provider: ProviderId::Ollama,
                    name: Name(name.to_owned()),
                });
            }
        }

        models.sort();
        models.dedup();
        models
    }
}

/// Best-effort detection of a sensible default display name.
///
/// Cascades through:
///
/// 1. `git config --global --get user.name` — the user's stable global
///    identity.
///    The picked-up value is persisted to user-global JP config and inherited
///    by every future workspace, so we deliberately avoid the unscoped `git
///    config --get user.name`: it would resolve against whichever repo happens
///    to be in cwd (or in the init root), leaking a repo-local identity the
///    user explicitly chose not to make global into every future JP workspace.
/// 2. `$USER` (Unix) or `$USERNAME` (Windows) — the system login name,
///    last-resort fallback.
///
/// Returns `None` when nothing is available so the prompt renders without a
/// pre-filled value.
fn detect_default_user_name() -> Option<String> {
    if let Ok(out) = cmd!("git", "config", "--global", "--get", "user.name")
        .stderr_null()
        .read()
    {
        let trimmed = out.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }

    // System login name ($USER on Unix, $USERNAME on Windows).
    env::var("USER")
        .or_else(|_| env::var("USERNAME"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn has_anthropic() -> bool {
    env::var("ANTHROPIC_API_KEY").is_ok()
}

fn has_openai() -> bool {
    env::var("OPENAI_API_KEY").is_ok()
}

fn has_google() -> bool {
    env::var("GOOGLE_API_KEY").is_ok()
}

fn default_model_id_for(provider: ProviderId) -> Option<ModelIdConfig> {
    let name = match provider {
        ProviderId::Anthropic => Name("claude-sonnet-5-5".into()),
        ProviderId::Google => Name("gemini-3.8-flash".into()),
        ProviderId::Openai => Name("gpt-6-luna".into()),
        _ => return None,
    };

    Some(ModelIdConfig { provider, name })
}

impl IntoPartialAppConfig for Init {
    fn apply_cli_config(
        &self,
        _workspace: Option<&Workspace>,
        partial: PartialAppConfig,
        _: Option<&PartialAppConfig>,
    ) -> std::result::Result<PartialAppConfig, Box<dyn std::error::Error + Send + Sync>> {
        Ok(partial)
    }
}

#[cfg(test)]
#[path = "init_tests.rs"]
mod tests;
