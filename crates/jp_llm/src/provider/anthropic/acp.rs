//! Claude Code login lifecycle, compatibility checks, and ACP queries.
//!
//! Authentication is delegated to the bundled runtime with an explicit login
//! directory.
//! JP never reads Claude Code's credential files.

use std::{
    env, fmt, fs, io,
    process::{ExitStatus, Stdio},
    str::{self, Utf8Error},
    sync::{Arc, LazyLock},
    time::Duration,
};

use camino::{Utf8Path, Utf8PathBuf};
use futures::future::BoxFuture;
use jp_config::model::id::{ModelIdConfig, Name, ProviderId};
use serde::Deserialize;
use serde_json::from_slice;
use tokio::{io::AsyncReadExt as _, process::Command, time::timeout};
use tracing::{debug, warn};

use super::{
    BETWEEN_TOOLS_THINKING, MODEL_OVERRIDES, block_binding::PRESERVED_THINKING, model_overrides,
};
use crate::{
    credential::AccountIdentity,
    error::StreamError,
    model::{ModelDetails, ReasoningDetails},
    query::{ChatQuery, QueryContext},
    stream::EventStream,
};

mod cassette;
mod context;
mod options;
mod process;
mod protocol;
mod rpc;
mod schema;
mod transcript;
mod transport;
mod usage;
mod verified;

use rpc::RpcError;
use schema::{SessionConfigId, SessionConfigSelectOption};
use verified::VerifiedLogins;

/// The ACP runtime that handles subscription requests for a provider.
///
/// Defaults to spawning the `claude-agent-acp` adapter found on `PATH`.
#[derive(Debug, Clone)]
pub(super) struct Runtime(Arc<dyn transport::Connector>);

impl Default for Runtime {
    fn default() -> Self {
        Self(Arc::new(transport::Installed))
    }
}

impl Runtime {
    /// Send `query` through Claude Code under `login`.
    ///
    /// See [`transport::stream`].
    pub(super) fn stream(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
        context: QueryContext,
        login: Option<Utf8PathBuf>,
    ) -> crate::error::Result<EventStream> {
        transport::stream(model, query, context, login, self.0.clone())
    }
}

/// A failure in the Claude Code subscription flow.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The adapter did not confirm a requested session setting.
    #[error("Claude adapter did not apply session setting `{setting}`")]
    SettingNotApplied { setting: SessionConfigId },

    /// Initialization did not establish the required protocol and transports.
    #[error("Claude adapter lacks the required ACP v1/HTTP MCP capabilities")]
    InitializationCapabilities,
    /// Native history cannot be supplied to this adapter.
    #[error("Claude adapter does not support history loading")]
    HistoryLoadingUnsupported,
    /// A successful ACP response did not include the SDK's final outcome.
    #[error("Claude adapter ended without an SDK result")]
    MissingSdkResult,
    /// Tool-using agent requests need JP's execution endpoint.
    #[error("ACP tool execution requires the JP MCP Host")]
    ToolHostRequired,
    /// The native transcript directory cannot be determined safely.
    #[error(
        "Claude native history requires an absolute configuration directory and working directory"
    )]
    NativeDirectory,
    /// Derived transcript storage failed.
    #[error("Claude native transcript I/O failed")]
    NativeIo(#[source] io::Error),
    /// Derived transcript serialization failed.
    #[error("Claude native transcript serialization failed")]
    NativeJson(#[source] serde_json::Error),
    /// The ACP peer rejected a request or the protocol connection failed.
    #[error("Claude ACP protocol error: {0}")]
    Protocol(#[source] RpcError),
    /// A named ACP subscription has no configured login directory.
    #[error(
        "subscription `{name}` has no Claude Code login directory; run `jp provider llm auth \
         login anthropic --name {name}` to sign in"
    )]
    NamedSubscription { name: String },
    /// A manual mapping disagrees with the registered login directory.
    #[error(
        "subscription `{name}` has conflicting login directories; remove \
         providers.llm.anthropic.acp_config_dirs.{name} to use its registered login"
    )]
    ConflictingDirectory { name: String },
    /// A named login directory is not absolute.
    #[error(
        "providers.llm.anthropic.acp_config_dirs.{name} must be an absolute path, got \
         {directory:?}"
    )]
    InvalidConfigDirectory {
        name: String,
        directory: Utf8PathBuf,
    },
    /// The adapter executable is not on `PATH`.
    #[error("required binary `claude-agent-acp` not found on PATH\n\n{InstallHint}")]
    NotInstalled,
    /// The adapter could not be started or its output could not be read.
    #[error("Claude ACP {check} failed: {source}")]
    Io {
        check: Check,
        #[source]
        source: io::Error,
    },
    /// A prerequisite command did not complete within its deadline.
    #[error("Claude ACP {check} timed out")]
    Timeout { check: Check },
    /// A prerequisite command failed.
    #[error(
        "Claude ACP {check} exited with {status}; check `claude-agent-acp --cli auth status \
         --json`"
    )]
    CommandFailed { check: Check, status: ExitStatus },
    /// A command exceeded the bounded diagnostic output size.
    #[error("Claude ACP {check} returned more than 65536 bytes")]
    OutputLimit { check: Check },
    /// A version command returned invalid UTF-8.
    #[error("Claude ACP {check} returned invalid UTF-8")]
    Encoding {
        check: Check,
        #[source]
        source: Utf8Error,
    },
    /// Authentication output is not the expected JSON representation.
    #[error("Claude Code returned invalid authentication status")]
    AuthStatus(#[source] serde_json::Error),
    /// A login's status check showed it cannot serve subscription requests.
    #[error(
        "{login} cannot serve subscription requests: {reason}; {}",
        remedy(login, reason)
    )]
    LoginRejected { login: Login, reason: Rejection },
    /// Claude Code did not report a Pro, Max, or Ultra plan for a running
    /// session.
    #[error(
        "Claude Code did not confirm a Pro, Max, or Ultra plan for this session; check the login \
         with `jp provider llm auth list`"
    )]
    SubscriptionRequired,
    /// Claude Code could not select the requested model.
    #[error("Claude Code could not select model `{model}`: {source}")]
    ModelSelection {
        model: Name,
        #[source]
        source: RpcError,
    },
    /// The runtime reports an unavailable model.
    #[error("Claude Code cannot use model `{model}`: {detail}")]
    ModelUnavailable { model: Name, detail: String },
    /// The runtime rejects the request or its model parameters.
    #[error("Claude Code rejected the request for model `{model}`: {detail}")]
    RequestRejected { model: Name, detail: String },
    /// A classified failure received through an ACP notification.
    #[error(transparent)]
    Stream(Box<StreamError>),
    /// Changing request implementation requires a fresh Host context.
    #[error(
        "subscription flow changed to ACP during an HTTP request; retry using the current \
         conversation"
    )]
    FlowChanged,
}

impl Error {
    /// Return whether this error is a login rejection that signing in again can
    /// fix: signed out, not a Claude account, or no subscription plan.
    ///
    /// Returns `false` for rejections that require changing Claude Code's
    /// settings (an API key or a third-party provider) and for all other
    /// errors.
    pub(super) fn needs_relogin(&self) -> bool {
        matches!(self, Self::LoginRejected {
            reason: Rejection::SignedOut | Rejection::NotClaudeAccount | Rejection::NoPlan,
            ..
        })
    }
}

/// The Claude Code login a status check inspected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Login {
    /// A login directory selected by a named subscription.
    Named(Utf8PathBuf),
    /// The login Claude Code uses when JP selects none, with the inherited
    /// `CLAUDE_CONFIG_DIR` if one is set.
    Inherited(Option<Utf8PathBuf>),
}

impl fmt::Display for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Named(directory) => write!(f, "the Claude Code login at {directory}"),
            Self::Inherited(Some(directory)) => write!(
                f,
                "Claude Code's inherited login at {directory} (from CLAUDE_CONFIG_DIR)"
            ),
            Self::Inherited(None) => f.write_str("Claude Code's inherited login at ~/.claude"),
        }
    }
}

/// Why a login cannot serve subscription requests.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Rejection {
    /// No account is signed in.
    #[error("it is signed out")]
    SignedOut,
    /// An API key overrides the account, e.g. from `apiKeyHelper`.
    #[error("it authenticates with an API key from `{origin}`")]
    ApiKey { origin: String },
    /// The account is not a Claude.ai account.
    #[error("it is not signed in with a Claude account")]
    NotClaudeAccount,
    /// The account has no Pro, Max, or Ultra plan.
    #[error("its account has no Pro, Max, or Ultra plan")]
    NoPlan,
    /// Requests go to a cloud provider rather than Anthropic.
    #[error("it does not send requests to Anthropic directly")]
    ThirdParty,
}

fn remedy(login: &Login, reason: &Rejection) -> String {
    let fix = match (reason, login) {
        (Rejection::ApiKey { .. }, _) => {
            "remove that API key setting from Claude Code's settings".to_owned()
        }
        (Rejection::ThirdParty, _) => {
            "remove the provider setting from Claude Code's settings".to_owned()
        }
        // The directory may come from an `acp_config_dirs` mapping that no
        // registration names; without `--config-dir`, login would register a
        // different directory and the next query would report a conflict.
        (_, Login::Named(directory)) => format!(
            "sign in again with `jp provider llm auth login anthropic --name <name> --config-dir \
             {directory}`"
        ),
        (_, Login::Inherited(_)) => {
            "sign in with `claude-agent-acp --cli auth login --claudeai`".to_owned()
        }
    };
    match login {
        Login::Named(_) => fix,
        // The inherited login is what an unnamed `subscription` entry selects,
        // which is easy to reach by accident with `--auth sub`.
        Login::Inherited(_) => format!(
            "the `auth` chain named no subscription, so pass `--auth sub:<name>` to use a \
             registered login (`jp provider llm auth list` shows them), or {fix}"
        ),
    }
}

/// A non-inference operation provided by the installed runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// Read the ACP adapter version.
    AdapterVersion,
    /// Read the bundled Claude Code version.
    ClaudeVersion,
    /// Read effective authentication without extracting credentials.
    Authentication,
    /// Sign in through the runtime's interactive authentication command.
    Login,
    /// Clear the selected runtime login.
    Logout,
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AdapterVersion => "adapter-version check",
            Self::ClaudeVersion => "Claude Code-version check",
            Self::Authentication => "authentication check",
            Self::Login => "login",
            Self::Logout => "logout",
        })
    }
}

impl Check {
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::AdapterVersion => &["--version"],
            Self::ClaudeVersion => &["--cli", "--version"],
            Self::Authentication => &["--cli", "auth", "status", "--json"],
            Self::Login => &["--cli", "auth", "login", "--claudeai"],
            Self::Logout => &["--cli", "auth", "logout"],
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatus {
    logged_in: bool,
    auth_method: Option<AuthMethod>,
    api_provider: Option<ApiProvider>,
    subscription_type: Option<Plan>,
    api_key_source: Option<String>,
    email: Option<String>,
}

#[derive(Deserialize)]
enum AuthMethod {
    #[serde(rename = "claude.ai")]
    ClaudeAccount,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
enum ApiProvider {
    #[serde(rename = "firstParty")]
    FirstParty,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
enum Plan {
    #[serde(rename = "pro", alias = "Claude Pro")]
    Pro,
    #[serde(rename = "max", alias = "Claude Max")]
    Max,
    #[serde(rename = "ultra", alias = "Claude Ultra")]
    Ultra,
    #[serde(other)]
    Other,
}

/// A check that the login in a directory can serve subscription requests.
///
/// Returns the notices to show the user about a login that can, such as a
/// runtime version JP is not qualified against.
pub(super) type CheckLogin =
    fn(Option<Utf8PathBuf>) -> BoxFuture<'static, Result<Vec<String>, Error>>;

/// Process-wide cache of verified logins shared across provider instances.
static VERIFIED_LOGINS: LazyLock<VerifiedLogins<Vec<String>>> =
    LazyLock::new(|| VerifiedLogins::new(verified::VERIFIED_FOR));

/// Run [`inspect`] for `directory` unless it passed within
/// [`verified::VERIFIED_FOR`].
pub(super) fn inspect_login(
    directory: Option<Utf8PathBuf>,
) -> BoxFuture<'static, Result<Vec<String>, Error>> {
    Box::pin(async move {
        VERIFIED_LOGINS
            .verify(directory, async |directory| {
                inspect(directory.as_deref()).await
            })
            .await
    })
}

/// Verify the installed runtime and its active subscription login.
///
/// Returns a notice for each runtime version that differs from the one JP is
/// qualified against; see [`version_notices`].
pub(super) async fn inspect(directory: Option<&Utf8Path>) -> Result<Vec<String>, Error> {
    let notices = inspect_versions(directory).await?;
    let login = match directory {
        Some(directory) => Login::Named(directory.to_owned()),
        None => Login::Inherited(env::var("CLAUDE_CONFIG_DIR").ok().map(Utf8PathBuf::from)),
    };
    validate_auth(&run(Check::Authentication, directory).await?, login)?;
    Ok(notices)
}

async fn inspect_versions(directory: Option<&Utf8Path>) -> Result<Vec<String>, Error> {
    let adapter = run(Check::AdapterVersion, directory).await?;
    let claude = run(Check::ClaudeVersion, directory).await?;
    version_notices(&adapter, &claude)
}

pub(super) async fn login(directory: &Utf8Path) -> Result<AccountIdentity, Error> {
    if !directory.is_absolute() {
        return Err(Error::NativeDirectory);
    }
    for notice in inspect_versions(Some(directory)).await? {
        warn!("{notice}");
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(directory).map_err(Error::NativeIo)?;
    let mut command = process::command(Some(directory))?;
    command
        .args(Check::Login.args())
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    // Interactive login must stay in the terminal's foreground process group.
    let status = command
        .status()
        .await
        .map_err(|source| classify_io_error(Check::Login, source))?;
    if !status.success() {
        return Err(Error::CommandFailed {
            check: Check::Login,
            status,
        });
    }
    let output = run(Check::Authentication, Some(directory)).await?;
    validate_auth(&output, Login::Named(directory.to_owned()))
}

pub(super) async fn login_status(directory: &Utf8Path) -> Result<Option<AccountIdentity>, Error> {
    if !directory.is_absolute() {
        return Err(Error::NativeDirectory);
    }
    subscription_identity(&run(Check::Authentication, Some(directory)).await?)
}

pub(super) async fn logout(directory: &Utf8Path) -> Result<(), Error> {
    if !directory.is_absolute() {
        return Err(Error::NativeDirectory);
    }
    run(Check::Logout, Some(directory)).await?;
    Ok(())
}

/// The `claude-agent-acp` release the ACP flow is qualified against.
///
/// Other releases still run, with a notice; see [`version_notices`].
pub(super) const ADAPTER_VERSION: &str = "0.119.0";

/// The Claude Code release the ACP flow is qualified against.
///
/// Upstream's [`ADAPTER_VERSION`] bundles 2.1.353; 2.1.354 is the first release
/// that serves Claude Opus 5.6.
pub(super) const CLAUDE_VERSION: &str = "2.1.354";

/// Documentation URL for installing the ACP adapter.
const SETUP_GUIDE_URL: &str = "https://jp.computer/help/claude-agent-acp";

/// Formats [`SETUP_GUIDE_URL`] and the install command for [`ADAPTER_VERSION`]
/// on two indented lines.
struct InstallHint;

impl fmt::Display for InstallHint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "  % {SETUP_GUIDE_URL}\n  $ npm install --global \
             @agentclientprotocol/claude-agent-acp@{ADAPTER_VERSION}"
        )
    }
}

/// Classify a failure to start or read from the adapter.
///
/// `NotFound` from spawning means the executable is missing from `PATH`.
fn classify_io_error(check: Check, source: io::Error) -> Error {
    if source.kind() == io::ErrorKind::NotFound {
        return Error::NotInstalled;
    }
    Error::Io { check, source }
}

/// Compare the `--version` output of the adapter and of its Claude Code with
/// the releases JP is qualified against.
///
/// Returns a notice for each that differs, such as `using unsupported
/// claude-agent-acp version 0.110.0, see <SETUP_GUIDE_URL>`, and none when both
/// match.
/// A different release is not refused: it may well work, and the notice says JP
/// has not verified that it does.
fn version_notices(adapter: &[u8], claude: &[u8]) -> Result<Vec<String>, Error> {
    let mut notices = vec![];
    for (check, name, output, expected) in [
        (
            Check::AdapterVersion,
            "claude-agent-acp",
            adapter,
            ADAPTER_VERSION,
        ),
        (Check::ClaudeVersion, "Claude Code", claude, CLAUDE_VERSION),
    ] {
        let actual = str::from_utf8(output)
            .map_err(|source| Error::Encoding { check, source })?
            .trim();
        let version = actual.strip_suffix(" (Claude Code)").unwrap_or(actual);
        if version != expected {
            notices.push(format!(
                "using unsupported {name} version {version}, see {SETUP_GUIDE_URL}"
            ));
        }
    }
    Ok(notices)
}

fn validate_auth(output: &[u8], login: Login) -> Result<AccountIdentity, Error> {
    let status: AuthStatus = serde_json::from_slice(output).map_err(Error::AuthStatus)?;
    status
        .identity()
        .map_err(|reason| Error::LoginRejected { login, reason })
}

fn subscription_identity(output: &[u8]) -> Result<Option<AccountIdentity>, Error> {
    let status: AuthStatus = serde_json::from_slice(output).map_err(Error::AuthStatus)?;
    Ok(status.identity().ok())
}

impl AuthStatus {
    /// The subscription account this status describes, or the first reason it
    /// does not describe one.
    fn identity(self) -> Result<AccountIdentity, Rejection> {
        if !self.logged_in {
            return Err(Rejection::SignedOut);
        }
        if let Some(origin) = self.api_key_source {
            return Err(Rejection::ApiKey { origin });
        }
        if !matches!(self.auth_method, Some(AuthMethod::ClaudeAccount)) {
            return Err(Rejection::NotClaudeAccount);
        }
        if !matches!(
            self.subscription_type,
            Some(Plan::Pro | Plan::Max | Plan::Ultra)
        ) {
            return Err(Rejection::NoPlan);
        }
        if !matches!(self.api_provider, Some(ApiProvider::FirstParty)) {
            return Err(Rejection::ThirdParty);
        }
        Ok(AccountIdentity {
            // The runtime reports an organization ID, not an account UUID.
            account_id: None,
            email: self.email.filter(|email| !email.is_empty()),
        })
    }
}

/// Describe the selected model without an API-key-authenticated lookup.
/// Availability is determined by Claude Code when it receives the request.
///
/// Claude Code reports no model capabilities, so reasoning support stays
/// unknown unless the override table marks the model as always thinking.
/// Such a model rejects `thinking: disabled`, which is what an unknown model is
/// sent when reasoning is off.
pub(super) fn model_details(name: &Name) -> ModelDetails {
    let mut model = ModelDetails::empty(ModelIdConfig {
        provider: ProviderId::Anthropic,
        name: name.clone(),
    });
    model.subscription = Some(true);
    model.prefill = Some(false);
    model.structured_output = Some(true);

    if let Some(overrides) = model_overrides(name) {
        // An always-on model thinks adaptively, the only mode it has. The
        // effort ladder is not reported, so both upper levels are assumed, as
        // for a model whose support is unknown.
        if overrides.always_on {
            model.reasoning = Some(ReasoningDetails::adaptive(true, true).always_on());
        }
        if overrides.between_tools {
            model.features.push(BETWEEN_TOOLS_THINKING);
        }
        // The ACP route does not send `block_binding`, but a mid-turn
        // credential switch sends the rest of the turn over HTTP using these
        // `ModelDetails`.
        if overrides.preserved_thinking {
            model.features.push(PRESERVED_THINKING);
        }
    }

    model
}

/// Model families served by Claude Code, matched by substring against the model
/// name.
const FAMILIES: &[&str] = &["opus", "fable", "sonnet", "haiku"];

fn family_of(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    FAMILIES
        .iter()
        .find(|family| name.contains(*family))
        .copied()
}

/// Parse the version components following `family` in `text`.
///
/// For example, `claude-fable-5-2`, `claude-fable-5.2`, and `Fable 5.2` all
/// parse as `[5, 2]`.
/// Ignores date suffixes (`claude-haiku-4-5-20251001`) and context-window
/// suffixes (`opus[1m]`).
/// Returns an empty vector for bare aliases (`opus`).
fn version(text: &str, family: &str) -> Vec<u32> {
    let text = text.to_ascii_lowercase();
    let Some((_, rest)) = text.split_once(family) else {
        return vec![];
    };
    let rest = rest.split_once('[').map_or(rest, |(rest, _)| rest);

    rest.split(['-', '.', ' '])
        .filter(|part| !part.is_empty())
        .map_while(|part| (part.len() < 6).then(|| part.parse().ok()).flatten())
        .collect()
}

/// Extract the model version for a select `option`, parsing `option.value`
/// first and falling back to its display label `option.name` (e.g. `opus`
/// labeled `Opus 5.5`).
fn offered_version(option: &SessionConfigSelectOption, family: &str) -> Vec<u32> {
    let from_value = version(&option.value.0, family);
    if !from_value.is_empty() {
        return from_value;
    }

    option
        .name
        .as_deref()
        .map_or_default(|name| version(name, family))
}

/// Pick the preferred model value from `values`: prefers `[1m]` context
/// variants first, then shorter names (bare aliases like `opus` over pinned
/// versions), then lexicographical order.
fn preferred(mut values: Vec<&str>) -> Option<&str> {
    values.sort_by_key(|value| (!value.ends_with("[1m]"), value.len(), *value));
    values.first().copied()
}

/// Resolve an Anthropic API model `name` to the `model` option value sent to
/// Claude Code, chosen from `offers`.
///
/// Conversations and config always store API model IDs; only the ACP transport
/// uses Claude Code's model option values.
///
/// - If `offers` contains an option in the same family whose version matches
///   `name` (e.g. `claude-fable-5-2` matches `fable` labeled `Fable 5.2`, and
///   `claude-opus-5` matches `claude-opus-5`), returns the [`preferred`] match.
/// - If `name` has a version and no offered option in its family matches it,
///   returns [`Error::ModelUnavailable`] naming the options that family offers.
/// - If `name` has no version, returns the [`preferred`] option in its family.
/// - If `offers` is empty, `name` belongs to no known family, or `offers` has
///   no option in that family, returns `name` unchanged.
fn subscription_model(name: &str, offers: &[SessionConfigSelectOption]) -> Result<String, Error> {
    let Some(family) = family_of(name) else {
        return Ok(name.to_owned());
    };
    if offers.is_empty() {
        return Ok(name.to_owned());
    }

    let in_family: Vec<&SessionConfigSelectOption> = offers
        .iter()
        .filter(|option| option.value.0.to_ascii_lowercase().contains(family))
        .collect();

    if in_family.is_empty() {
        warn!(
            model = name,
            family, "Claude Code offers no model in this family."
        );
        return Ok(name.to_owned());
    }

    let wanted = version(name, family);
    let candidates = in_family
        .iter()
        .filter(|option| wanted.is_empty() || offered_version(option, family) == wanted)
        .map(|option| option.value.0.as_str())
        .collect();
    if let Some(value) = preferred(candidates) {
        return Ok(value.to_owned());
    }

    let offered = in_family
        .iter()
        .map(|option| match &option.name {
            Some(label) => format!("{} ({label})", option.value.0),
            None => option.value.0.clone(),
        })
        .collect::<Vec<_>>();
    let offered = match offered.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => offered.join(""),
    };
    Err(Error::ModelUnavailable {
        model: Name(name.to_owned()),
        detail: format!("this Claude Code release does not offer it; it offers {offered}"),
    })
}

/// Map a Claude Code model option (`value` and optional `display_name`) to a JP
/// API model ID.
///
/// Resolves in order:
///
/// 1. An exact match in `MODEL_OVERRIDES` after stripping any `[...]` suffix
///    (e.g. `claude-haiku-4-5-20251001`).
/// 2. `claude-<family>-<version>` when `value` or `display_name` carries a
///    version (e.g. `fable` with display name `Fable 5.2` becomes
///    `claude-fable-5-2`), whether or not that version is in `MODEL_OVERRIDES`.
/// 3. The first entry in `MODEL_OVERRIDES` matching the family.
///
/// Returns `None` if `value` does not belong to a known family in [`FAMILIES`]
/// (such as `default`).
fn api_name(value: &str, display_name: Option<&str>) -> Option<String> {
    let family = family_of(value)?;
    let base = value.split_once('[').map_or(value, |(base, _)| base);
    if let Some(model) = MODEL_OVERRIDES.get(base) {
        return Some(model.id.to_owned());
    }

    let option = SessionConfigSelectOption {
        value: value.into(),
        name: display_name.map(ToOwned::to_owned),
    };
    let version = offered_version(&option, family);
    if !version.is_empty() {
        let version = version
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join("-");
        return Some(format!("claude-{family}-{version}"));
    }

    MODEL_OVERRIDES
        .values()
        .find(|model| model.id.contains(family))
        .map(|model| model.id.to_owned())
}

/// List the models Claude Code offers for the login at `directory`, mapped to
/// API model IDs.
///
/// Reads the options from the adapter's `model` session config setting.
pub(super) async fn models(directory: Option<&Utf8Path>) -> Result<Vec<ModelDetails>, Error> {
    let options = transport::list_models(directory).await?;
    Ok(served_models(&options))
}

/// Convert Claude Code `model` select options into deduplicated
/// [`ModelDetails`] entries keyed by API model ID.
///
/// Options outside [`FAMILIES`] are omitted so picking a model never records a
/// name that only the ACP transport understands.
/// This also skips `default`, which aliases a model that appears separately
/// under its own family name.
fn served_models(options: &[SessionConfigSelectOption]) -> Vec<ModelDetails> {
    let mut models: Vec<ModelDetails> = vec![];
    for option in options {
        let Some(api) = api_name(&option.value.0, option.name.as_deref()) else {
            debug!(value = %option.value, "Skipping a Claude Code model with no API name.");
            continue;
        };
        if models.iter().any(|model| model.id.name.as_ref() == api) {
            continue;
        }
        let mut model = model_details(&Name(api));
        model.display_name.clone_from(&option.name);
        models.push(model);
    }
    models
}

fn removes_variable(name: &str) -> bool {
    let normalized = name.to_ascii_uppercase();
    let name = normalized.as_str();
    name.starts_with("ANTHROPIC_")
        || name.starts_with("CLAUDE_CODE_USE_")
        || name.starts_with("DISABLE_PROMPT_CACHING")
        || name == "CLAUDE_CODE_PROMPT_CACHE_TTL"
        || matches!(
            name,
            "CLAUDE_CODE_OAUTH_TOKEN"
                | "CLAUDE_CODE_API_KEY"
                | "CLAUDECODE"
                | "FORCE_PROMPT_CACHING_5M"
                | "ENABLE_PROMPT_CACHING_1H"
        )
}

async fn run(check: Check, directory: Option<&Utf8Path>) -> Result<Vec<u8>, Error> {
    let mut command = process::command(directory)?;
    command.args(check.args());
    read_output(command, check).await
}

async fn read_output(mut command: Command, check: Check) -> Result<Vec<u8>, Error> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = process::spawn(command).map_err(|source| classify_io_error(check, source))?;
    let result = timeout(Duration::from_secs(15), async {
        let mut bytes = Vec::new();
        child
            .stdout()
            .take()
            .expect("stdout is piped")
            .take(65_537)
            .read_to_end(&mut bytes)
            .await
            .map_err(|source| Error::Io { check, source })?;
        if bytes.len() > 65_536 {
            return Err(Error::OutputLimit { check });
        }
        let status = child
            .wait()
            .await
            .map_err(|source| Error::Io { check, source })?;
        // A signed-out runtime returns JSON status with exit code 1.
        let signed_out = matches!(check, Check::Authentication)
            && status.code() == Some(1)
            && from_slice::<AuthStatus>(&bytes).is_ok_and(|status| !status.logged_in);
        if !(status.success() || signed_out) {
            return Err(Error::CommandFailed { check, status });
        }
        Ok(bytes)
    })
    .await;
    let result = result.unwrap_or(Err(Error::Timeout { check }));
    if result.is_err()
        && child.id().is_some()
        && let Err(error) = Box::into_pin(child.kill()).await
    {
        warn!(%error, %check, "Failed to stop Claude ACP inspection process.");
    }
    result
}

#[cfg(test)]
pub(super) mod tests;
