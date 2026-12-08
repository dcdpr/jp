//! Provider credential management: `jp provider llm auth login|list|logout`.
//!
//! The provider category sits between `provider` and `auth`, so a provider is
//! named plainly (`anthropic`) and a future category can offer different
//! commands.
//!
//! Credentials are user-global, so these commands bypass workspace discovery
//! entirely, the same startup exception `jp init` uses.
//! `list` and `logout` require no TTY; `login` reads its setup token from
//! stdin, never from process arguments.

use std::{
    collections::{BTreeMap, HashMap},
    env,
    error::Error as StdError,
    fmt,
    io::{self, BufRead as _, IsTerminal as _},
    net::Ipv4Addr,
    str::FromStr,
    time::{Duration, Instant},
};

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Utc};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use comfy_table::{Cell, Row};
use crossterm::style::{Color, Stylize as _};
use jp_config::{
    FillDefaults as _, PartialAppConfig, PartialConfig as _,
    fs::user_data_dir,
    model::id::ProviderId,
    providers::llm::{AuthEntry, PartialLlmProviderConfig},
    types::api_key_env::ApiKeyEnv,
};
use jp_credentials::{
    CATEGORY_LLM, CredentialSecret, CredentialStore, StoreError, StoredCredential,
};
use jp_inquire::prompt::{PromptBackend as _, TerminalPromptBackend};
use jp_llm::{
    credential::{AccountIdentity, DynProviderAuth, provider_auth},
    provider::openai::{auth as openai_auth, oauth as openai_oauth},
};
use jp_printer::Printer;
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
};

/// How long a login waits for the user to finish signing in.
const LOGIN_TIMEOUT: Duration = Duration::from_mins(5);

use crate::{
    cli::{CommandArgs, required, subcommand_of, unread_subcommand},
    cmd::{Error, Output},
    error::error_chain,
    output::print_table,
    runtime::build_runtime,
};

/// `jp provider` subcommand group.
#[derive(Debug)]
pub(crate) struct Provider {
    command: ProviderCmd,
}

impl CommandArgs for Provider {
    fn augment(cmd: Command) -> Command {
        cmd.subcommand_required(true)
            .arg_required_else_help(true)
            .subcommand(
                Llm::augment(Command::new("llm"))
                    .about("Model providers: the services that answer a query"),
            )
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        let command = match subcommand_of(matches)? {
            ("llm", sub) => ProviderCmd::Llm(Llm::from_matches(sub)?),
            (name, _) => return Err(unread_subcommand(name)),
        };

        Ok(Self { command })
    }
}

#[derive(Debug)]
enum ProviderCmd {
    Llm(Llm),
}

/// `jp provider llm` subcommand group.
#[derive(Debug)]
struct Llm {
    command: LlmCmd,
}

impl CommandArgs for Llm {
    fn augment(cmd: Command) -> Command {
        cmd.subcommand_required(true)
            .arg_required_else_help(true)
            .subcommand(
                Auth::augment(Command::new("auth"))
                    .about("Manage the credentials a model provider is reached with"),
            )
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        let command = match subcommand_of(matches)? {
            ("auth", sub) => LlmCmd::Auth(Auth::from_matches(sub)?),
            (name, _) => return Err(unread_subcommand(name)),
        };

        Ok(Self { command })
    }
}

#[derive(Debug)]
enum LlmCmd {
    Auth(Auth),
}

/// `jp provider llm auth` subcommand group.
#[derive(Debug)]
struct Auth {
    command: AuthCmd,
}

impl CommandArgs for Auth {
    fn augment(cmd: Command) -> Command {
        cmd.subcommand_required(true)
            .arg_required_else_help(true)
            .subcommand(
                Login::augment(Command::new("login"))
                    .about("Log in to a provider and register a named subscription")
                    .long_about(
                        "Log in to a provider and register a named subscription.\n\nAnthropic \
                         uses Claude Code's sign-in with an isolated configuration directory. JP \
                         registers the login without copying its tokens.",
                    ),
            )
            .subcommand(
                List::augment(Command::new("list"))
                    .about("List named subscriptions, API keys, and their state")
                    .visible_alias("ls"),
            )
            .subcommand(
                Logout::augment(Command::new("logout"))
                    .about("Log out of a named subscription and remove its registration"),
            )
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        let command = match subcommand_of(matches)? {
            ("login", sub) => AuthCmd::Login(Login::from_matches(sub)?),
            ("list", sub) => AuthCmd::List(List::from_matches(sub)?),
            ("logout", sub) => AuthCmd::Logout(Logout::from_matches(sub)?),
            (name, _) => return Err(unread_subcommand(name)),
        };

        Ok(Self { command })
    }
}

#[derive(Debug)]
enum AuthCmd {
    Login(Login),
    List(List),
    Logout(Logout),
}

/// `jp provider llm auth login`.
#[derive(Debug)]
struct Login {
    /// The provider to log in to.
    target: AuthTarget,

    /// The name to store the credential under.
    name: String,

    /// Sign in with a code entered on the provider's website.
    device_auth: bool,

    /// Copy the credential the Codex CLI already holds.
    import_codex: bool,

    /// Store a setup token read from the first line of stdin.
    setup_token: bool,

    /// Opt in to direct Anthropic subscription tokens.
    direct: bool,

    /// An existing runtime login directory to use.
    config_dir: Option<Utf8PathBuf>,
}

impl CommandArgs for Login {
    fn augment(cmd: Command) -> Command {
        cmd.arg(target_arg().help("The provider to log in to, e.g. `anthropic`"))
            .arg(
                Arg::new("name")
                    .long("name")
                    .value_name("NAME")
                    .default_value("default")
                    .help(
                        "The name to store the credential under, selected from an `auth` chain as \
                         `subscription:<name>`",
                    )
                    .long_help(
                        "The name to store the credential under, selected from an `auth` chain as \
                         `subscription:<name>`.\n\nThe kind keywords `api_key`, `api`, \
                         `subscription`, `sub`, and `profile` are reserved for new credentials.",
                    ),
            )
            .arg(
                Arg::new("device_auth")
                    .long("device-auth")
                    .action(ArgAction::SetTrue)
                    .conflicts_with_all(["setup_token", "import_codex"])
                    .help(
                        "Sign in by entering a code on the provider's website, instead of \
                         capturing a browser redirect on localhost",
                    )
                    .long_help(
                        "Sign in by entering a code on the provider's website, instead of \
                         capturing a browser redirect on localhost.\n\nUse this on a machine \
                         whose browser cannot reach back to it, or where the callback port is \
                         unavailable.",
                    ),
            )
            .arg(
                Arg::new("import_codex")
                    .long("import-codex")
                    .action(ArgAction::SetTrue)
                    .conflicts_with_all(["setup_token", "device_auth"])
                    .help("Copy the credential the Codex CLI already holds, instead of signing in")
                    .long_help(
                        "Copy the credential the Codex CLI already holds, instead of signing \
                         in.\n\nReads `$CODEX_HOME/auth.json` (`~/.codex/auth.json` by default). \
                         The credential is copied, not moved: refreshing it through JP rotates \
                         the refresh token, which ends the Codex CLI's own session.",
                    ),
            )
            .arg(
                Arg::new("setup_token")
                    .long("setup-token")
                    .action(ArgAction::SetTrue)
                    .help(
                        "Store a long-lived setup token read from the first line of stdin, \
                         instead of running the browser login",
                    )
                    .long_help(
                        "Store a long-lived setup token read from the first line of stdin, \
                         instead of running the browser login.\n\nRun the provider's token \
                         command, then paste the value it prints at JP's prompt; the prompt names \
                         the command and the token's shape. A token command that runs \
                         interactively cannot be the source of a pipe, since a pipeline's stages \
                         all start at once; piping from a non-interactive source (a clipboard \
                         tool, a file) works.",
                    ),
            )
            .arg(
                Arg::new("direct")
                    .long("direct")
                    .action(ArgAction::SetTrue)
                    .requires("setup_token")
                    .conflicts_with("config_dir")
                    .help(
                        "Opt in to direct Anthropic subscription tokens and their account-policy \
                         risk. Requires `--setup-token`. Queries also require \
                         `subscription_flow=direct`",
                    ),
            )
            .arg(
                Arg::new("config_dir")
                    .long("config-dir")
                    .value_name("CONFIG_DIR")
                    .value_parser(value_parser!(Utf8PathBuf))
                    .conflicts_with_all(["setup_token", "device_auth", "import_codex"])
                    .help(
                        "Use an existing runtime login directory instead of allocating one. Must \
                         be absolute. Existing registrations retain their original directory. For \
                         Anthropic, the default is `<JP user data dir>/data/claude/<name>`",
                    ),
            )
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        Ok(Self {
            target: required(matches, "target")?,
            name: required(matches, "name")?,
            device_auth: matches.get_flag("device_auth"),
            import_codex: matches.get_flag("import_codex"),
            setup_token: matches.get_flag("setup_token"),
            direct: matches.get_flag("direct"),
            config_dir: matches.get_one("config_dir").cloned(),
        })
    }
}

/// `jp provider llm auth list`.
#[derive(Debug)]
struct List {}

impl CommandArgs for List {
    fn augment(cmd: Command) -> Command {
        cmd
    }

    fn from_matches(_: &ArgMatches) -> Result<Self, clap::Error> {
        Ok(Self {})
    }
}

/// `jp provider llm auth logout`.
#[derive(Debug)]
struct Logout {
    /// The provider to log out of.
    target: AuthTarget,

    /// The name of the credential to remove, or the sole stored one.
    name: Option<String>,
}

impl CommandArgs for Logout {
    fn augment(cmd: Command) -> Command {
        cmd.arg(target_arg().help("The provider to log out of, e.g. `anthropic`"))
            .arg(
                Arg::new("name")
                    .long("name")
                    .value_name("NAME")
                    .help("The name of the credential to remove")
                    .long_help(
                        "The name of the credential to remove.\n\nWhen omitted, removes the sole \
                         stored credential.",
                    ),
            )
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        Ok(Self {
            target: required(matches, "target")?,
            name: matches.get_one("name").cloned(),
        })
    }
}

/// The required positional `TARGET`, naming a provider with stored credentials.
fn target_arg() -> Arg {
    Arg::new("target")
        .required(true)
        .value_name("TARGET")
        .value_parser(value_parser!(AuthTarget))
}

/// A model provider that supports stored credentials.
///
/// Parses only the providers [`jp_llm::provider_auth`] reports mechanics for;
/// an API-key-only provider is rejected.
#[derive(Debug, Clone, Copy)]
struct AuthTarget {
    provider: ProviderId,
}

impl AuthTarget {
    /// The provider's key in the credential store.
    fn store_key(self) -> String {
        self.provider.to_string()
    }
}

impl fmt::Display for AuthTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.provider.fmt(f)
    }
}

impl FromStr for AuthTarget {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let provider: ProviderId = s
            .parse()
            .map_err(|_| format!("unknown model provider {s:?}"))?;

        if jp_llm::provider_auth(provider).is_none() {
            return Err(format!(
                "`{s}` has no stored credentials: it authenticates with an API key, set through \
                 `providers.llm.{s}.api_key_env`"
            ));
        }

        Ok(Self { provider })
    }
}

impl Provider {
    /// Run the command against the user-global credential store.
    ///
    /// Runs before workspace discovery.
    /// Runtime-owned logins are inspected without exposing their credentials.
    pub(crate) fn run(&self, printer: &Printer, no_interactive: bool) -> Output {
        let ProviderCmd::Llm(llm) = &self.command;
        let LlmCmd::Auth(auth) = &llm.command;
        if no_interactive
            && matches!(&auth.command, AuthCmd::Login(args) if !args.setup_token && !args.import_codex)
        {
            return Err(Error::from(
                "login requires user interaction; remove --no-interactive to sign in",
            ));
        }
        let store = CredentialStore::file_default().map_err(|error| store_error(&error))?;
        let runtime = build_runtime(None, "jp-provider-auth").map_err(Error::from)?;
        runtime.block_on(async {
            match &auth.command {
                AuthCmd::Login(args) => args.run(&store, printer).await,
                AuthCmd::List(args) => {
                    args.run(&store, &configured_api_keys(printer), printer)
                        .await
                }
                AuthCmd::Logout(args) => args.run(&store, printer).await,
            }
        })
    }
}

/// The credential a login produced.
enum Acquired {
    /// A static bearer token with no refresh flow.
    Token(String),

    /// A verified login owned by the provider's runtime.
    External {
        directory: Utf8PathBuf,
        identity: AccountIdentity,
    },

    /// A refreshable token pair.
    Oauth {
        access_token: String,
        refresh_token: String,
        expires_at: DateTime<Utc>,
        identity: AccountIdentity,
    },
}

impl Login {
    async fn run(&self, store: &CredentialStore, printer: &Printer) -> Output {
        let auth = provider_auth(self.target.provider)
            .expect("AuthTarget parsing guarantees stored-credential support");
        self.run_with_auth(store, printer, auth.as_ref(), user_data_dir().as_deref())
            .await?;

        // An unreadable configuration cannot show the chain already selects
        // this login, so the guidance is printed regardless.
        let llm = read_llm_config().ok();
        if let Some(hint) = selection_hint(self.target, &self.name, llm.as_ref()) {
            printer.println(hint);
        }

        Ok(())
    }

    async fn run_with_auth(
        &self,
        store: &CredentialStore,
        printer: &Printer,
        auth: &dyn DynProviderAuth,
        data_root: Option<&Utf8Path>,
    ) -> Output {
        let _guard = store.try_lock_auth().map_err(|error| store_error(&error))?;
        if self.name.is_empty() || self.name.chars().any(char::is_whitespace) {
            return Err(Error::from(format!(
                "invalid credential name {:?}: must be non-empty and contain no whitespace",
                self.name
            )));
        }
        // A registration made before these names were reserved is still
        // selectable as `<kind>:<name>`, so signing in to it again is allowed.
        let registered = store
            .load()
            .map_err(|error| store_error(&error))?
            .profiles(CATEGORY_LLM, &self.target.store_key())
            .is_some_and(|profiles| profiles.contains_key(&self.name));
        if !registered
            && let Ok(entry) = self.name.parse::<AuthEntry>()
            && let Some(kind) = entry.kind()
        {
            return Err(Error::from(format!(
                "credential name {name:?} is reserved: `--auth {name}` selects any `{kind}` \
                 credential, not one named {name:?}; choose another name",
                name = self.name
            )));
        }

        let acquired = self
            .acquire_registration(store, printer, auth, data_root)
            .await?;

        // Best-effort identity recovery: a failure stores a token unverified.
        let (secret, identity) = Self::resolve_identity(auth, acquired).await;
        self.register(store, printer, &secret, identity)
    }

    async fn acquire_registration(
        &self,
        store: &CredentialStore,
        printer: &Printer,
        auth: &dyn DynProviderAuth,
        data_root: Option<&Utf8Path>,
    ) -> Result<Acquired, Error> {
        if let Some(external) = auth.external_auth().filter(|_| !self.direct) {
            if self.setup_token {
                return Err(Error::from(
                    "Anthropic login uses Claude Code; direct token login requires --direct \
                     --setup-token",
                ));
            }
            if self.import_codex || self.device_auth {
                return Err(Error::from(
                    "--device-auth and --import-codex are only supported for OpenAI",
                ));
            }
            let snapshot = store.load().map_err(|error| store_error(&error))?;
            let profiles = snapshot.profiles(CATEGORY_LLM, &self.target.store_key());
            let existing = profiles.and_then(|profiles| profiles.get(&self.name));
            let directory = external_directory(
                &self.name,
                data_root,
                external.directory_name(),
                self.config_dir.as_deref(),
                existing,
            )?;
            if let Some((other, _)) = profiles.into_iter().flatten().find(|(name, credential)| {
                **name != self.name
                    && matches!(&credential.secret, CredentialSecret::External { directory: existing } if existing == &directory)
            }) {
                return Err(Error::from(format!("login directory is already registered as {other:?}")));
            }
            let identity = external
                .login(&directory)
                .await
                .map_err(|error| Error::from(error.to_string()))?;
            return Ok(Acquired::External {
                directory,
                identity,
            });
        }
        if self.config_dir.is_some()
            || (self.direct && self.target.provider != ProviderId::Anthropic)
        {
            return Err(Error::from(
                "--config-dir and --direct are only supported for Anthropic",
            ));
        }
        let snapshot = store.load().map_err(|error| store_error(&error))?;
        if snapshot
            .profiles(CATEGORY_LLM, &self.target.store_key())
            .and_then(|profiles| profiles.get(&self.name))
            .is_some_and(|credential| {
                matches!(credential.secret, CredentialSecret::External { .. })
            })
        {
            return Err(Error::from(
                "log out of the existing subscription before replacing its authentication method",
            ));
        }
        self.acquire(auth, printer).await
    }

    async fn resolve_identity(
        auth: &dyn DynProviderAuth,
        acquired: Acquired,
    ) -> (
        CredentialSecret,
        Result<AccountIdentity, Box<dyn StdError + Send + Sync>>,
    ) {
        match acquired {
            Acquired::External {
                directory,
                identity,
            } => (CredentialSecret::External { directory }, Ok(identity)),
            Acquired::Token(token) => {
                let identity = auth.recover_identity(&token).await;
                (CredentialSecret::Token { token }, identity)
            }
            Acquired::Oauth {
                access_token,
                refresh_token,
                expires_at,
                identity,
            } => (
                CredentialSecret::Oauth {
                    access_token,
                    refresh_token,
                    expires_at,
                },
                Ok(identity),
            ),
        }
    }

    fn register(
        &self,
        store: &CredentialStore,
        printer: &Printer,
        secret: &CredentialSecret,
        identity: Result<AccountIdentity, Box<dyn StdError + Send + Sync>>,
    ) -> Output {
        let profile = self.name.clone();
        let target = self.target;
        let (account_id, email, recovery_error) = match identity {
            Ok(identity) => (identity.account_id, identity.email, None),
            Err(error) => (None, None, Some(error_chain(error.as_ref()))),
        };

        store
            .mutate(|document| {
                // Refuse to store the same account under two profiles,
                // keyed on the account UUID; without a UUID the check is
                // skipped and the duplicate check runs if the identity is
                // recovered later.
                if let Some(account_id) = &account_id
                    && let Some(profiles) = document.profiles(CATEGORY_LLM, &target.store_key())
                    && let Some((existing, _)) = profiles.iter().find(|(name, credential)| {
                        **name != profile && credential.account_id.as_deref() == Some(account_id)
                    })
                {
                    return Err(StoreError::Rejected(format!(
                        "account {account_id} is already stored as {existing:?}; run `jp provider \
                         llm auth logout {target} --name {existing}` first, or use that credential"
                    )));
                }

                document.insert_profile(
                    CATEGORY_LLM,
                    &target.store_key(),
                    &profile,
                    StoredCredential {
                        secret: secret.clone(),
                        account_id: account_id.clone(),
                        email: email.clone(),
                        cooldowns: BTreeMap::new(),
                        needs_relogin: false,
                        // Assigned by `insert_profile`, which raises it past
                        // whatever this login replaces.
                        generation: 0,
                    },
                );

                Ok(())
            })
            .map_err(|e| store_error(&e))?;

        if matches!(secret, CredentialSecret::External { .. }) {
            printer.println(format!(
                "Logged in to {target} as {:?} ({}).",
                self.name,
                email.as_deref().unwrap_or("identity unavailable")
            ));
            return Ok(());
        }
        match (&account_id, recovery_error) {
            (Some(account_id), _) => printer.println(format!(
                "Linked {target} credential {:?} to {} (account {account_id}).",
                self.name,
                email.as_deref().unwrap_or("<no email>"),
            )),
            // An unattributable credential is a normal outcome, not a
            // misconfiguration: a credential whose scopes don't permit an
            // identity lookup can still authenticate requests.
            (None, error) => printer.println(format!(
                "Stored {target} credential {:?}, unverified: JP could not determine which \
                 account it belongs to, so duplicate-account detection is skipped for it. The \
                 credential is usable. Details: {}",
                self.name,
                error.unwrap_or_else(|| "no account identity in the response".to_owned()),
            )),
        }

        Ok(())
    }
}

impl Login {
    /// Obtain a credential by whichever flow the flags selected.
    async fn acquire(
        &self,
        auth: &dyn DynProviderAuth,
        printer: &Printer,
    ) -> Result<Acquired, Error> {
        if self.setup_token && self.target.provider == ProviderId::Anthropic && !self.direct {
            return Err(Error::from(
                "direct token login requires --direct --setup-token",
            ));
        }
        if self.setup_token {
            return Ok(Acquired::Token(read_setup_token(
                printer,
                auth.setup_token_hint(),
            )?));
        }

        if self.import_codex {
            return self.import_codex();
        }

        if self.target.provider != ProviderId::Openai {
            return Err(Error::from(format!(
                "browser login is not implemented for {}; pass a setup token on stdin with \
                 `--setup-token`. {}",
                self.target,
                auth.setup_token_hint()
            )));
        }

        if self.device_auth {
            return self.device_login(printer).await;
        }

        self.browser_login(printer).await
    }

    /// Copy the credential the Codex CLI already holds.
    fn import_codex(&self) -> Result<Acquired, Error> {
        if self.target.provider != ProviderId::Openai {
            return Err(Error::from(format!(
                "--import-codex reads the Codex CLI's credential, which only applies to \
                 llm.openai, not {}",
                self.target
            )));
        }

        let path = openai_auth::codex_auth_path().ok_or_else(|| {
            Error::from(
                "could not determine the Codex CLI's home directory; set CODEX_HOME".to_owned(),
            )
        })?;

        let imported = openai_auth::import_codex_credential(&path)
            .map_err(|error| Error::from(error_chain(&error)))?;

        Ok(Acquired::Oauth {
            access_token: imported.access_token,
            refresh_token: imported.refresh_token,
            expires_at: imported.expires_at,
            identity: imported.identity,
        })
    }

    /// Sign in by having the user enter a code on the provider's site.
    ///
    /// Needs no reachable callback, which is what makes it work over SSH and in
    /// containers.
    async fn device_login(&self, printer: &Printer) -> Result<Acquired, Error> {
        let device = openai_oauth::start_device_auth()
            .await
            .map_err(|error| Error::from(error_chain(&error)))?;

        printer.eprintln(format!(
            "Open {} and enter the code: {}",
            openai_oauth::device_verification_url(),
            device.user_code
        ));

        let deadline = Instant::now() + LOGIN_TIMEOUT;

        loop {
            if Instant::now() >= deadline {
                return Err(Error::from(
                    "device authorization timed out; run the login again".to_owned(),
                ));
            }

            match openai_oauth::poll_device_auth(&device).await {
                Ok(openai_oauth::DevicePoll::Ready(tokens)) => return Ok(tokens.into()),
                Ok(openai_oauth::DevicePoll::Pending) => {
                    tokio::time::sleep(device.poll_interval()).await;
                }
                Err(error) => return Err(Error::from(error_chain(&error))),
            }
        }
    }

    /// Sign in through the browser, capturing the redirect on localhost.
    async fn browser_login(&self, printer: &Printer) -> Result<Acquired, Error> {
        let pkce = openai_oauth::Pkce::generate();
        let state = openai_oauth::random_token();
        let redirect_uri = openai_oauth::callback_redirect_uri();
        let url = openai_oauth::authorize_url(&pkce.challenge, &state, &redirect_uri);

        // Bound to the loopback interface: the redirect carries an
        // authorization code, and nothing off this machine should see it.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, openai_oauth::CALLBACK_PORT))
            .await
            .map_err(|error| {
                Error::from(format!(
                    "could not listen on localhost:{} for the login redirect: {error}. The \
                     provider only accepts that exact port, so free it or use `--device-auth`.",
                    openai_oauth::CALLBACK_PORT
                ))
            })?;

        printer.eprintln(format!("Open this URL to sign in:\n{url}"));

        let code = tokio::time::timeout(LOGIN_TIMEOUT, await_callback(&listener, &state))
            .await
            .map_err(|_| Error::from("login timed out waiting for the redirect".to_owned()))?
            .map_err(Error::from)?;

        let tokens = openai_oauth::exchange_code(&code, &pkce.verifier, &redirect_uri)
            .await
            .map_err(|error| Error::from(error_chain(&error)))?;

        Ok(tokens.into())
    }
}

impl From<openai_oauth::Tokens> for Acquired {
    fn from(tokens: openai_oauth::Tokens) -> Self {
        Self::Oauth {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at: tokens.expires_at,
            identity: tokens.identity,
        }
    }
}

/// Serve the OAuth redirect until it arrives, and return its `code`.
///
/// Connections that are not the redirect are answered and dropped: a browser
/// preflight or a stray request must not end the login.
async fn await_callback(listener: &TcpListener, state: &str) -> Result<String, String> {
    loop {
        let (mut socket, _) = listener
            .accept()
            .await
            .map_err(|error| format!("login redirect connection failed: {error}"))?;

        let mut buffer = [0u8; 2048];
        let read = socket.read(&mut buffer).await.unwrap_or(0);
        let request = String::from_utf8_lossy(&buffer[..read]).to_string();

        let Some(query) = request_query(&request) else {
            respond(&mut socket, "Not found").await;
            continue;
        };

        let params = parse_query(&query);

        if let Some(error) = params.get("error_description").or(params.get("error")) {
            respond(&mut socket, "Sign-in failed. Return to your terminal.").await;
            return Err(format!("the provider refused the sign-in: {error}"));
        }

        // The state ties the redirect to the request JP started; a mismatch
        // means this redirect belongs to someone else's login attempt.
        if params.get("state").map(String::as_str) != Some(state) {
            respond(&mut socket, "Sign-in failed. Return to your terminal.").await;
            return Err("the login redirect carried an unexpected state value".to_owned());
        }

        let Some(code) = params.get("code") else {
            respond(&mut socket, "Sign-in failed. Return to your terminal.").await;
            return Err("the login redirect carried no authorization code".to_owned());
        };

        respond(&mut socket, "Signed in. Return to your terminal.").await;

        return Ok(code.clone());
    }
}

/// The query string of a request for the OAuth callback path.
fn request_query(request: &str) -> Option<String> {
    let target = request.split_whitespace().nth(1)?;
    let (path, query) = target.split_once('?')?;

    (path == openai_oauth::CALLBACK_PATH).then(|| query.to_owned())
}

/// Decode a `key=value&…` query string.
fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (key.to_owned(), percent_decode(value)))
        .collect()
}

/// Decode percent-escapes and `+` in a query parameter value.
fn percent_decode(value: &str) -> String {
    let bytes = value.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or_default();
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte);
                    index += 3;
                } else {
                    out.push(bytes[index]);
                    index += 1;
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }

    String::from_utf8_lossy(&out).to_string()
}

/// Answer the browser so the user sees something other than a dead tab.
async fn respond(socket: &mut TcpStream, message: &str) {
    let body = format!("<!doctype html><html><body><p>{message}</p></body></html>");
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: \
         {}\r\n\r\n{body}",
        body.len()
    );

    drop(socket.write_all(response.as_bytes()).await);
    drop(socket.flush().await);
}

impl List {
    async fn run(
        &self,
        store: &CredentialStore,
        api_keys: &[(String, String, String)],
        printer: &Printer,
    ) -> Output {
        self.run_with_auth(store, api_keys, printer, provider_auth)
            .await
    }

    async fn run_with_auth(
        &self,
        store: &CredentialStore,
        api_keys: &[(String, String, String)],
        printer: &Printer,
        auth: impl Fn(ProviderId) -> Option<Box<dyn DynProviderAuth>>,
    ) -> Output {
        let document = store.load().map_err(|e| store_error(&e))?;
        let now = Utc::now();

        let mut header = Row::new();
        for label in ["Provider", "Name", "Kind", "State"] {
            header.add_cell(Cell::new(label));
        }

        let mut rows = Vec::new();
        let mut payload = Vec::new();

        // Keys before subscriptions, so the table reads in the order a default
        // `auth` chain resolves.
        for (target, name, variable) in api_keys {
            let state = KeyState::read(variable);
            let prose = state.to_prose(variable);

            let mut row = Row::new();
            row.add_cell(Cell::new(target));
            row.add_cell(Cell::new(name));
            row.add_cell(Cell::new("api_key"));
            row.add_cell(Cell::new(match state.fault() {
                Some(fault) => emphasize(&prose, fault),
                None => prose,
            }));
            rows.push(row);

            payload.push(serde_json::json!({
                "provider": target,
                "name": name,
                "kind": "api_key",
                "env": variable,
                "state": state.as_str(),
            }));
        }

        // The store is keyed by category and provider; the category is fixed by
        // the command path.
        for (_, provider, profile, credential) in document.iter() {
            let target = provider;
            let mut state = CredentialState::read(credential, now);
            if let CredentialSecret::External { directory } = &credential.secret {
                let provider_auth = provider.parse().ok().and_then(&auth);
                let external = provider_auth.as_ref().and_then(|auth| auth.external_auth());
                match external {
                    Some(external) => match external.status(directory).await {
                        Ok(Some(identity)) => {
                            state.lifecycle = Lifecycle::Valid;
                            state.verified =
                                identity.account_id.is_some() || identity.email.is_some();
                        }
                        Ok(None) => state.lifecycle = Lifecycle::NeedsRelogin,
                        Err(error) => {
                            state.lifecycle = Lifecycle::Unavailable;
                            printer.eprintln(format!(
                                "could not check {provider} subscription {profile:?}: {error}"
                            ));
                        }
                    },
                    None => state.lifecycle = Lifecycle::Unavailable,
                }
            }
            let prose = state.to_prose();

            let mut row = Row::new();
            row.add_cell(Cell::new(target));
            row.add_cell(Cell::new(profile));
            row.add_cell(Cell::new("subscription"));
            row.add_cell(Cell::new(highlight_faults(&prose)));
            rows.push(row);

            let mut entry = serde_json::json!({
                "provider": target,
                "name": profile,
                "kind": "subscription",
            });

            if let (Some(entry), Some(state)) = (entry.as_object_mut(), state.to_json().as_object())
            {
                entry.extend(state.clone());
            }

            payload.push(entry);
        }

        print_table(
            printer,
            header,
            rows,
            false,
            &serde_json::Value::Array(payload),
        );
        Ok(())
    }
}

/// Every API key the configuration names, as `(provider, name, variable)`.
///
/// An unreadable configuration yields nothing and reports why on stderr, so the
/// stored credentials still list.
fn configured_api_keys(printer: &Printer) -> Vec<(String, String, String)> {
    match read_api_keys() {
        Ok(keys) => keys,
        Err(error) => {
            printer.eprintln(format!(
                "could not read the configured API keys, so only stored credentials are listed: \
                 {error}"
            ));
            vec![]
        }
    }
}

/// Read `api_key_env` for every model provider that has one.
///
/// Reads the user-global config and the `.jp.toml` chain, but not a workspace's
/// own config: the command runs before workspace discovery, since credentials
/// are user-global.
///
/// Reads the partial rather than a built [`AppConfig`], so a validation error
/// anywhere else in the config does not erase every row.
///
/// [`AppConfig`]: jp_config::AppConfig
fn read_api_keys() -> Result<Vec<(String, String, String)>, crate::Error> {
    let config = read_llm_config()?;

    // `llamacpp` and `ollama` are absent: they are reached over a local socket
    // and have no key to name.
    let keys = [
        (ProviderId::Anthropic, config.anthropic.api_key_env),
        (ProviderId::Cerebras, config.cerebras.api_key_env),
        (ProviderId::Deepseek, config.deepseek.api_key_env),
        (ProviderId::Google, config.google.api_key_env),
        (ProviderId::Openai, config.openai.api_key_env),
        (ProviderId::Openrouter, config.openrouter.api_key_env),
        (ProviderId::Vllm, config.vllm.api_key_env),
    ];

    Ok(keys
        .into_iter()
        .filter_map(|(provider, env)| Some((provider, env?)))
        .flat_map(|(provider, env)| {
            let target = provider.to_string();

            match env {
                // Named for the chain entry that selects it.
                ApiKeyEnv::One(variable) => vec![(target, "api_key".to_owned(), variable)],

                // One key read from several places: a row per variable, in
                // the order they are tried, so the table shows which is set.
                ApiKeyEnv::FirstOf(variables) => variables
                    .into_iter()
                    .map(|variable| (target.clone(), "api_key".to_owned(), variable))
                    .collect(),
                ApiKeyEnv::Many(keys) => keys
                    .into_iter()
                    .flat_map(|(name, variables)| {
                        variables
                            .as_slice()
                            .iter()
                            .map(|variable| (target.clone(), name.clone(), variable.clone()))
                            .collect::<Vec<_>>()
                    })
                    .collect(),
            }
        })
        .collect())
}

/// Read the model provider configuration, with defaults filled in.
///
/// Reads the user-global config and the `.jp.toml` chain, but not a workspace's
/// own config: credential commands run before workspace discovery.
fn read_llm_config() -> Result<PartialLlmProviderConfig, crate::Error> {
    let cwd = env::current_dir().map_err(|error| {
        crate::Error::CliConfig(format!("cannot read the current directory: {error}"))
    })?;
    let cwd = Utf8PathBuf::from_path_buf(cwd).map_err(|path| {
        crate::Error::CliConfig(format!("path is not UTF-8: {}", path.display()))
    })?;

    let partial = crate::load_base_partial(None, cwd)?;
    let defaults = PartialAppConfig::default_values(&())
        .map_err(|error| crate::Error::CliConfig(error.to_string()))?
        .unwrap_or_default();

    Ok(partial.fill_from(defaults).providers.llm)
}

/// Where selecting a credential through the `auth` chain is described.
const AUTH_GUIDE: &str = "https://jp.computer/help/auth";

/// How to route requests through the subscription a login registered.
///
/// Returns `None` when `llm` shows the `auth` chain already names the
/// subscription.
/// Without a configuration to check, the guidance is always returned.
fn selection_hint(
    target: AuthTarget,
    name: &str,
    llm: Option<&PartialLlmProviderConfig>,
) -> Option<String> {
    let chain = match (target.provider, llm) {
        (ProviderId::Anthropic, Some(llm)) => llm.anthropic.auth.as_deref(),
        (ProviderId::Openai, Some(llm)) => llm.openai.auth.as_deref(),
        _ => None,
    };

    let named = chain.into_iter().flatten().any(|entry| match entry {
        AuthEntry::Subscription(Some(entry)) | AuthEntry::Named(entry) => entry == name,
        AuthEntry::ApiKey(_) | AuthEntry::Subscription(None) => false,
    });
    if named {
        return None;
    }

    Some(format!(
        "\nTo configure:\n1. see {AUTH_GUIDE}\n2. this conversation: `--auth=sub:{name}`\n3. \
         config:\n\n```toml\n[providers.llm.{target}]\nauth = [\"sub:{name}\"]\n```"
    ))
}

impl Logout {
    async fn run(&self, store: &CredentialStore, printer: &Printer) -> Output {
        self.run_with_auth(store, printer, provider_auth).await
    }

    async fn run_with_auth(
        &self,
        store: &CredentialStore,
        printer: &Printer,
        auth: impl Fn(ProviderId) -> Option<Box<dyn DynProviderAuth>>,
    ) -> Output {
        let _guard = store.try_lock_auth().map_err(|error| store_error(&error))?;
        let target = self.target;
        let document = store.load().map_err(|error| store_error(&error))?;
        let profiles = document.profiles(CATEGORY_LLM, &target.store_key());
        let names =
            profiles.map_or_default(|profiles| profiles.keys().cloned().collect::<Vec<_>>());
        let name = match &self.name {
            Some(name) => name.clone(),
            None if names.len() == 1 => names[0].clone(),
            None if names.is_empty() => {
                return Err(Error::from(format!("no stored profiles for {target}")));
            }
            None => {
                return Err(Error::from(format!(
                    "multiple credentials stored for {target} ({}); name one with --name <name>",
                    names.join(", ")
                )));
            }
        };
        let credential = profiles
            .and_then(|profiles| profiles.get(&name))
            .ok_or_else(|| {
                Error::from(format!(
                    "no stored credential {name:?} for {target}{}",
                    if names.is_empty() {
                        String::new()
                    } else {
                        format!(" (stored: {})", names.join(", "))
                    }
                ))
            })?;
        if let CredentialSecret::External { directory } = &credential.secret {
            let auth =
                auth(target.provider).ok_or("provider does not support subscription logout")?;
            let external = auth
                .external_auth()
                .ok_or("provider does not support runtime-owned subscription logout")?;
            external
                .logout(directory)
                .await
                .map_err(|error| Error::from(error.to_string()))?;
        }
        store
            .mutate(|document| {
                document.remove_profile(CATEGORY_LLM, &target.store_key(), &name);
                Ok(())
            })
            .map_err(|error| store_error(&error))?;
        printer.println(format!("Removed {target} profile {name:?}."));
        Ok(())
    }
}

fn external_directory(
    name: &str,
    data_root: Option<&Utf8Path>,
    runtime: &str,
    requested: Option<&Utf8Path>,
    existing: Option<&StoredCredential>,
) -> Result<Utf8PathBuf, Error> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(Error::from(
            "subscription names must contain only ASCII letters, digits, '-' or '_'",
        ));
    }
    let directory = match existing.map(|credential| &credential.secret) {
        Some(CredentialSecret::External { directory }) => {
            if requested.is_some_and(|requested| requested != directory) {
                return Err(Error::from(
                    "log out before changing a subscription's login directory",
                ));
            }
            directory.clone()
        }
        Some(_) => {
            return Err(Error::from(
                "log out of the existing subscription before replacing its authentication method",
            ));
        }
        None => match requested {
            Some(directory) => directory.to_owned(),
            None => data_root
                .ok_or("cannot locate JP's user data directory")?
                .join("data")
                .join(runtime)
                .join(name),
        },
    };
    if !directory.is_absolute() {
        return Err(Error::from(
            "subscription login directory must be an absolute path",
        ));
    }
    Ok(directory)
}

/// Read the setup token from the first line of stdin.
///
/// Tokens are never accepted as process arguments, which leak into shell
/// history and `ps` output.
/// On a terminal the input is not echoed, so a pasted token does not land in
/// scrollback or a screen recording.
fn read_setup_token(printer: &Printer, hint: &str) -> Result<String, Error> {
    let raw = if io::stdin().is_terminal() {
        printer.eprintln(hint.to_owned());
        TerminalPromptBackend
            .password("Setup token", &mut printer.prompt_writer())
            .map_err(|error| Error::from(format!("failed to read setup token: {error}")))?
    } else {
        let mut raw = String::new();
        io::stdin().lock().read_line(&mut raw).map_err(|error| {
            Error::from(format!("failed to read setup token from stdin: {error}"))
        })?;
        raw
    };

    sanitize_setup_token(&raw, hint).map_err(Error::from)
}

/// Turn a raw line of token input into a usable token.
///
/// The token is sent to the provider as a bearer credential in an HTTP header,
/// so it must survive that trip.
/// ANSI styling from a decorated command run is stripped; input that still
/// cannot be a bearer token is rejected here, naming what is wrong, rather than
/// deep inside the HTTP client where it surfaces as an opaque `builder error`.
///
/// The rejected shapes are the ones a mis-captured pipeline produces: a
/// progress line, a prompt, or a banner picked up instead of the token.
/// The input is never echoed back, since a valid token is a secret.
fn sanitize_setup_token(raw: &str, hint: &str) -> Result<String, String> {
    let hint = format!("JP reads the token from the first line of stdin. {hint}");

    // Interior carriage returns are checked before ANSI stripping, which
    // discards them: a progress line that overwrites itself would otherwise
    // have its segments spliced into one plausible-looking token.
    let line = raw.trim_end_matches(['\n', '\r']);
    if line.contains('\r') {
        return Err(format!(
            "the input is not a setup token: it contains a carriage return, so it looks like a \
             progress line rather than a credential. {hint}"
        ));
    }

    let token = strip_ansi_escapes::strip_str(line).trim().to_owned();

    if token.is_empty() {
        return Err("no setup token provided on stdin".to_owned());
    }

    // Bearer tokens are a single opaque string (RFC 6750): no whitespace, no
    // control characters, no non-ASCII.
    if token.chars().any(char::is_whitespace) {
        return Err(format!(
            "the input is not a setup token: it contains whitespace, so it looks like a prompt or \
             a message rather than a credential. {hint}"
        ));
    }

    if let Some(bad) = token.chars().find(|c| c.is_control() || !c.is_ascii()) {
        return Err(format!(
            "the input is not a setup token: it contains the character {bad:?}, which cannot be \
             sent in an HTTP header. {hint}"
        ));
    }

    Ok(token)
}

/// The words in a rendered [`CredentialState`] that mean it cannot serve a
/// request.
///
/// A cooldown is not among them: it clears on its own.
const FAULTS: &[&str] = &["needs re-login", "expired"];

/// Style every [`FAULTS`] word a rendered state contains.
fn highlight_faults(state: &str) -> String {
    FAULTS
        .iter()
        .fold(state.to_owned(), |state, fault| emphasize(&state, fault))
}

/// Style every occurrence of `needle` within `text` as a fault.
fn emphasize(text: &str, needle: &str) -> String {
    if !text.contains(needle) {
        return text.to_owned();
    }

    text.replace(
        needle,
        &needle.to_owned().bold().with(Color::Red).to_string(),
    )
}

/// A number of seconds, in words, rounded to whole units.
///
/// The sign is dropped: a caller supplies the direction.
fn humanize(seconds: i64) -> String {
    let seconds = u64::try_from(seconds.abs()).unwrap_or_default();

    // Whole units only: a trailing "3m 12s 400ms" reads as noise next to the
    // "6 days" it is attached to.
    let rounded = match seconds {
        0..60 => seconds,
        60..3600 => seconds / 60 * 60,
        _ => seconds / 3600 * 3600,
    };

    humantime::format_duration(Duration::from_secs(rounded)).to_string()
}

/// Whether an environment variable holds an API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyState {
    /// The variable holds a key.
    Ok,

    /// The variable is not in the environment.
    Unset,

    /// The variable is in the environment, holding nothing.
    Empty,
}

impl KeyState {
    /// Read the variable from the environment.
    ///
    /// A whitespace-only value counts as [`Self::Empty`].
    fn read(variable: &str) -> Self {
        match env::var(variable) {
            Ok(value) if value.trim().is_empty() => Self::Empty,
            Ok(_) => Self::Ok,
            Err(_) => Self::Unset,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Unset => "unset",
            Self::Empty => "empty",
        }
    }

    /// The word in [`Self::to_prose`] worth marking, if the state needs
    /// attention.
    const fn fault(self) -> Option<&'static str> {
        match self {
            Self::Ok => None,
            Self::Unset => Some("not set"),
            Self::Empty => Some("empty"),
        }
    }

    fn to_prose(self, variable: &str) -> String {
        match self {
            Self::Ok => format!("{variable} is set"),
            Self::Unset => format!("{variable} is not set"),
            Self::Empty => format!("{variable} is empty"),
        }
    }
}

/// The state of a stored credential, rendered by [`CredentialState::to_prose`]
/// for the table and [`CredentialState::to_json`] for the payload.
struct CredentialState {
    lifecycle: Lifecycle,

    /// Whether JP knows which account the credential belongs to.
    ///
    /// An unverified credential still authenticates; it takes no part in
    /// duplicate-account detection.
    verified: bool,

    /// Seconds until the access token expires, or `None` for a mechanism with
    /// no expiry JP can read.
    expires_in_secs: Option<i64>,

    /// Quota cooldowns still in effect, as `(scope, seconds remaining)`.
    cooldowns: Vec<(String, i64)>,
}

/// Whether a stored credential can serve a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    /// Usable, subject to any cooldowns.
    Valid,

    /// The access token's expiry has passed; a refresh is due.
    Expired,

    /// The provider refused the credential, or a refresh was rejected.
    NeedsRelogin,

    /// The runtime's current authentication could not be inspected.
    Unavailable,
}

impl Lifecycle {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Expired => "expired",
            Self::NeedsRelogin => "needs_relogin",
            Self::Unavailable => "unavailable",
        }
    }
}

impl CredentialState {
    /// Read the state of a stored credential.
    ///
    /// A `token` credential carries no expiry, so it never reads as expired.
    /// Cooldowns already elapsed are dropped.
    fn read(credential: &StoredCredential, now: DateTime<Utc>) -> Self {
        let expiry = match &credential.secret {
            CredentialSecret::Oauth { expires_at, .. } => Some(*expires_at),
            CredentialSecret::Token { .. } | CredentialSecret::External { .. } => None,
        };

        let lifecycle = if credential.needs_relogin {
            Lifecycle::NeedsRelogin
        } else if expiry.is_some_and(|expires_at| expires_at <= now) {
            Lifecycle::Expired
        } else {
            Lifecycle::Valid
        };

        Self {
            lifecycle,
            verified: credential.account_id.is_some()
                || (matches!(credential.secret, CredentialSecret::External { .. })
                    && credential.email.is_some()),
            expires_in_secs: expiry.map(|expires_at| (expires_at - now).num_seconds()),
            cooldowns: credential
                .cooldowns
                .iter()
                .filter(|(_, expires)| **expires > now)
                .map(|(scope, expires)| (scope.clone(), (*expires - now).num_seconds()))
                .collect(),
        }
    }

    fn to_prose(&self) -> String {
        let mut parts = vec![];

        match self.lifecycle {
            Lifecycle::Unavailable => return "status unavailable".into(),
            Lifecycle::NeedsRelogin => parts.push("needs re-login".to_owned()),
            Lifecycle::Expired => parts.push("expired".to_owned()),
            Lifecycle::Valid => {
                if let Some(secs) = self.expires_in_secs {
                    parts.push(format!("valid (expires in {})", humanize(secs)));
                }
            }
        }

        for (scope, secs) in &self.cooldowns {
            parts.push(format!("cooling down for {} ({scope})", humanize(*secs)));
        }

        if !self.verified {
            parts.push(match self.lifecycle {
                Lifecycle::NeedsRelogin => "unverified".to_owned(),
                _ => "unverified (usable)".to_owned(),
            });
        }

        if parts.is_empty() {
            return "valid".to_owned();
        }

        parts.join(", ")
    }

    fn to_json(&self) -> Value {
        serde_json::json!({
            "state": self.lifecycle.as_str(),
            "verified": self.verified,
            "expires_in_secs": self.expires_in_secs,
            "cooldowns": self
                .cooldowns
                .iter()
                .map(|(scope, secs)| serde_json::json!({
                    "scope": scope,
                    "expires_in_secs": secs,
                }))
                .collect::<Vec<_>>(),
        })
    }
}

fn store_error(error: &StoreError) -> Error {
    Error::from(error.to_string())
}

#[cfg(test)]
mod tests;
