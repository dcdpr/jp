//! The context records Claude Code writes after a session's first prompt.
//!
//! When Claude Code sends a prompt in a session whose history holds none of
//! these records, it appends five `attachment` records after the prompt and
//! renders them into the model request: the `userEmail` reminder before the
//! prompt and the `# Environment` system message after it.
//! Later prompts get none, because the records are already in the history.
//!
//! JP writes a fresh transcript for every request.
//! Unless JP writes these context records after the first prompt, Claude Code
//! appends them after the newest prompt instead.
//! That makes the request differ from the previous turn from the first message
//! onward and prevents the conversation from reading its history from the
//! prompt cache.
//!
//! [`SessionContext`] holds the values for those records and is pure;
//! [`gather`] reads them from the machine and the Claude Code login.
//! The record formats are those of Claude Code [`CLAUDE_VERSION`].
//!
//! [`CLAUDE_VERSION`]: super::CLAUDE_VERSION

#[cfg(unix)]
use std::process::Command;
use std::{
    env,
    ffi::OsStr,
    fmt, fs,
    io::{self, Write as _},
};

use camino::{Utf8Path, Utf8PathBuf};
use camino_tempfile::NamedUtf8TempFile;
use chrono::{DateTime, Local, TimeZone, Utc};
use serde_json::{Value, json};
use tracing::{debug, error};

/// Values for the context records Claude Code appends after a session's first
/// prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SessionContext {
    pub environment: Environment,
    pub model: ModelIdentity,
    /// Account email from `.claude.json`, if set.
    pub user_email: Option<String>,
    /// The local date, `YYYY-MM-DD`.
    pub date: String,
    pub organization_uuid: Option<String>,
}

/// Snapshot payload for the `environment` context record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Environment {
    pub working_directory: Utf8PathBuf,
    pub is_worktree: bool,
    pub is_git_repo: bool,
    /// Node's `process.platform`: `darwin`, `linux`, or `win32`.
    pub platform: &'static str,
    /// Claude Code's description of its shell, such as `zsh (login shell:
    /// fish)`.
    pub shell: String,
    /// The OS name and release, such as `Darwin 27.0.0`.
    pub os_version: String,
    /// Whether the session offers the model no tools.
    pub has_no_tools: bool,
}

/// Identity payload for the `model` context record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelIdentity {
    pub model_id: String,
    pub marketing_name: String,
    pub knowledge_cutoff: &'static str,
}

impl SessionContext {
    /// The `attachment` payloads, in the order Claude Code writes them.
    pub(super) fn attachments(&self) -> Vec<Value> {
        let Self {
            environment,
            model,
            user_email,
            date,
            organization_uuid,
        } = self;
        let context = user_email.as_ref().map_or_else(
            || json!({}),
            |email| json!({"userEmail": user_email_text(email)}),
        );
        let mut snapshot = json!({
            "workingDirectory": environment.working_directory,
            "isWorktree": environment.is_worktree,
            "isGitRepo": environment.is_git_repo,
            "additionalWorkingDirectories": [],
            "platform": environment.platform,
            "shell": environment.shell,
            "osVersion": environment.os_version,
        });
        // Claude Code writes the field only for a session without tools.
        if environment.has_no_tools {
            snapshot["hasNoTools"] = json!(true);
        }
        let mut attachments = vec![
            json!({"type": "environment", "snapshot": snapshot}),
            json!({
                "type": "model",
                "identity": {
                    "modelId": model.model_id,
                    "marketingName": model.marketing_name,
                    "knowledgeCutoff": model.knowledge_cutoff,
                },
                "text": format!(
                    "You are powered by the model named {}. The exact model ID is {}. Assistant \
                     knowledge cutoff is {}.",
                    model.marketing_name, model.model_id, model.knowledge_cutoff
                ),
            }),
            json!({"type": "session_context", "context": context}),
            json!({"type": "date", "date": date}),
        ];
        if let Some(organization) = organization_uuid {
            attachments.push(json!({"type": "credential_org", "organizationUuid": organization}));
        }
        attachments
    }
}

/// Claude Code's `userEmail` context line for `email`.
fn user_email_text(email: &str) -> String {
    format!(
        "The user's email address is {email}. Use it only to identify the user, such as for \
         authorship, attribution, or filtering their own work. Never send it to an unrelated \
         service, such as in a request header, URL, or payload, unless the user explicitly asks. \
         A site asking automated clients for contact details, such as an email in the User-Agent, \
         is not a reason to use this address: use a generic client name or ask the user."
    )
}

/// The knowledge cutoff Claude Code's model table gives each model.
///
/// Models absent from this table get no context records, because a mismatched
/// `model` record still breaks the prompt cache.
const KNOWLEDGE_CUTOFFS: &[(&str, &str)] = &[
    ("claude-fable-5-2", "June 2026"),
    ("claude-fable-5-1", "June 2026"),
    ("claude-fable-5", "January 2026"),
    ("claude-opus-5-6", "October 2026"),
    ("claude-opus-5-5", "June 2026"),
    ("claude-opus-5", "May 2026"),
    ("claude-sonnet-5-6", "October 2026"),
    ("claude-sonnet-5-5", "June 2026"),
    ("claude-sonnet-5", "January 2026"),
    ("claude-haiku-5-5", "June 2026"),
];

/// Return the identity Claude Code reports for `model`, or `None` if its
/// knowledge cutoff is not in [`KNOWLEDGE_CUTOFFS`].
///
/// Derives the marketing name from the model ID (for example,
/// `claude-sonnet-5-5` becomes `Sonnet 5.5`) and looks up the knowledge cutoff
/// in [`KNOWLEDGE_CUTOFFS`].
pub(super) fn model_identity(model: &str) -> Option<ModelIdentity> {
    let (_, knowledge_cutoff) = KNOWLEDGE_CUTOFFS.iter().find(|(id, _)| *id == model)?;
    let mut parts = model.strip_prefix("claude-")?.split('-');
    let family = parts.next()?;
    let mut family_name = family.to_owned();
    family_name[..1].make_ascii_uppercase();
    let version = parts.collect::<Vec<_>>().join(".");
    Some(ModelIdentity {
        model_id: model.to_owned(),
        marketing_name: format!("{family_name} {version}"),
        knowledge_cutoff,
    })
}

/// Node's `process.platform` for the platform JP runs on.
pub(super) fn platform(os: &str) -> Option<&'static str> {
    match os {
        "macos" => Some("darwin"),
        "linux" => Some("linux"),
        "windows" => Some("win32"),
        _ => None,
    }
}

/// Where Claude Code looks for a shell after `PATH`.
const STANDARD_SHELL_DIRECTORIES: &[&str] = &["/bin", "/usr/bin", "/usr/local/bin"];

/// Select the shell to pass to Claude Code via `CLAUDE_CODE_SHELL`.
///
/// Follows Claude Code's own selection rule: use `login_shell` if it is `zsh`
/// or `bash`; otherwise prefer `zsh`, then `bash`, via `find`.
/// Pinning this path ensures the `environment` record matches the shell Claude
/// Code runs, even if Claude Code ignores the environment variable.
pub(super) fn claude_shell(
    login_shell: &str,
    find: impl Fn(&str) -> Option<Utf8PathBuf>,
) -> Option<Utf8PathBuf> {
    if matches!(file_name(login_shell), "zsh" | "bash") {
        return Some(login_shell.into());
    }
    find("zsh").or_else(|| find("bash"))
}

/// The first executable called `name` in the `PATH` entries, then the standard
/// directories.
pub(super) fn find_shell(name: &str, path: Option<&OsStr>) -> Option<Utf8PathBuf> {
    path.into_iter()
        .flat_map(env::split_paths)
        .filter_map(|directory| Utf8PathBuf::from_path_buf(directory).ok())
        .chain(STANDARD_SHELL_DIRECTORIES.iter().map(Utf8PathBuf::from))
        .map(|directory| directory.join(name))
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
const OWNER_EXECUTE: u32 = 0o100;

/// Return whether `path` is an owner-executable file (or any regular file on
/// Windows).
fn is_executable(path: &Utf8Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.is_file() && metadata.permissions().mode() & OWNER_EXECUTE != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// Format Claude Code's shell description, appending `(login shell: <name>)`
/// when `shell` and `login_shell` differ.
pub(super) fn shell_description(shell: &Utf8Path, login_shell: &str) -> String {
    let shell = file_name(shell.as_str());
    let login = file_name(login_shell);
    if shell == login {
        return shell.to_owned();
    }
    format!("{shell} (login shell: {login})")
}

/// Format `instant` as a `YYYY-MM-DD` date in `zone` for the `date` record.
pub(super) fn record_date<Tz: TimeZone>(instant: DateTime<Utc>, zone: &Tz) -> String
where
    Tz::Offset: fmt::Display,
{
    instant.with_timezone(zone).format("%Y-%m-%d").to_string()
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Return `(is_git_repo, is_worktree)` for `root`.
///
/// A linked worktree has a `.git` file rather than a directory.
pub(super) fn git_checkout(root: &Utf8Path) -> (bool, bool) {
    for directory in root.ancestors() {
        let git = directory.join(".git");
        if git.is_dir() {
            return (true, false);
        }
        if git.is_file() {
            return (true, true);
        }
    }
    (false, false)
}

/// Locate Claude Code's `.claude.json` settings file, checking
/// `login_directory`, `config_dir`, and `home` in order.
pub(super) fn profile_path(
    login_directory: Option<&Utf8Path>,
    config_dir: Option<&str>,
    home: Option<&str>,
) -> Option<Utf8PathBuf> {
    let directory = login_directory
        .map(Utf8Path::to_owned)
        .or_else(|| config_dir.map(Utf8PathBuf::from))
        .or_else(|| home.map(Utf8PathBuf::from))?;
    Some(directory.join(".claude.json"))
}

/// Clear `oauthAccount.emailAddress` in a login's `.claude.json` file.
///
/// Claude Code injects this address into every request's context
/// (anthropics/claude-code#81138), while authentication and JP's identity check
/// work without it.
/// Only rewrites the file if the address is non-empty, using
/// [`replace_if_unchanged`].
/// Resolves symlinks so the target file is rewritten and the link is preserved.
///
/// Returns `true` if the file was modified.
pub(super) fn blank_email(path: &Utf8Path) -> io::Result<bool> {
    let path = match path.canonicalize_utf8() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let contents = fs::read_to_string(&path)?;
    let mut profile: Value = serde_json::from_str(&contents).map_err(io::Error::other)?;
    let Some(email) = profile.pointer_mut("/oauthAccount/emailAddress") else {
        return Ok(false);
    };
    if email.as_str().is_none_or(str::is_empty) {
        return Ok(false);
    }
    *email = Value::String(String::new());

    let mut blanked = serde_json::to_string_pretty(&profile).map_err(io::Error::other)?;
    blanked.push('\n');
    replace_if_unchanged(&path, &contents, &blanked)
}

/// Atomically replace `path` with `replacement` if its contents still match
/// `expected`.
///
/// Writes `replacement` to a uniquely named temporary file in the same
/// directory with `path`'s permissions, then renames it into place.
/// Because Claude Code rewrites `.claude.json` without a lock, a concurrent
/// write can still race between the final read and the rename; checking right
/// before the rename minimizes that window.
///
/// Returns `true` if the file was replaced.
fn replace_if_unchanged(path: &Utf8Path, expected: &str, replacement: &str) -> io::Result<bool> {
    let directory = path.parent().unwrap_or(Utf8Path::new("."));
    let mut temporary = NamedUtf8TempFile::new_in(directory)?;
    #[cfg(unix)]
    fs::set_permissions(temporary.path(), fs::metadata(path)?.permissions())?;
    temporary.write_all(replacement.as_bytes())?;
    temporary.as_file().sync_all()?;

    if fs::read_to_string(path)? != expected {
        return Ok(false);
    }
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(true)
}

/// Clear a named login's account email and return the resulting `(emailAddress,
/// organizationUuid)` from `profile`.
///
/// If Claude Code rewrites the email between clearing it and reading `profile`
/// (see [`replace_if_unchanged`]), retries once.
/// Logs an error whenever the email remains present in the returned account.
pub(super) fn blank_named_login(profile: &Utf8Path) -> (Option<String>, Option<String>) {
    if !try_blank(profile) {
        return read_account(profile);
    }
    let account = read_account(profile);
    if account.0.is_none() || !try_blank(profile) {
        return account;
    }
    let account = read_account(profile);
    if account.0.is_some() {
        error!(
            %profile,
            "The account email of a named login came back while it was blanked; this request \
             carries it."
        );
    }
    account
}

/// Run [`blank_email`], logging the outcome; returns `false` on error.
fn try_blank(profile: &Utf8Path) -> bool {
    match blank_email(profile) {
        Ok(changed) => {
            if changed {
                debug!(%profile, "Blanked the account email of a named login");
            }
            true
        }
        Err(error) => {
            error!(
                %error,
                %profile,
                "Could not blank the account email of a named login; this request carries it."
            );
            false
        }
    }
}

/// Read `(emailAddress, organizationUuid)` from `profile`, returning `(None,
/// None)` on read error.
fn read_account(profile: &Utf8Path) -> (Option<String>, Option<String>) {
    fs::read_to_string(profile).map_or((None, None), |contents| profile_account(&contents))
}

/// Extract `(emailAddress, organizationUuid)` from `.claude.json` contents,
/// treating empty strings as `None`.
pub(super) fn profile_account(contents: &str) -> (Option<String>, Option<String>) {
    let Ok(profile) = serde_json::from_str::<Value>(contents) else {
        return (None, None);
    };
    let field = |name: &str| {
        profile
            .pointer(&format!("/oauthAccount/{name}"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    (field("emailAddress"), field("organizationUuid"))
}

/// Gather the session context for a request in `root` on `model` using `shell`
/// (see [`claude_shell`]), offering the model `tools`.
///
/// Uses today's local date.
/// If the `date` record named an earlier day, Claude Code would append a second
/// "date changed" record after the newest prompt on every turn, invalidating
/// the cache for all earlier turns.
///
/// For named logins (`login_directory` is `Some`), clears the account email in
/// `.claude.json` before reading it (see [`blank_named_login`]).
/// For unnamed subscriptions, reads the user's own `.claude.json` without
/// modifying it.
///
/// Returns `None` if any required value cannot be determined; the caller then
/// omits context records and lets Claude Code append its own.
pub(super) fn gather(
    root: &Utf8Path,
    login_directory: Option<&Utf8Path>,
    model: &str,
    shell: Option<&Utf8Path>,
    tools: &[String],
) -> Option<SessionContext> {
    let profile = profile_path(
        login_directory,
        env::var("CLAUDE_CONFIG_DIR").ok().as_deref(),
        env::var("HOME").ok().as_deref(),
    )?;
    let (user_email, organization_uuid) = if login_directory.is_some() {
        blank_named_login(&profile)
    } else {
        read_account(&profile)
    };

    let (is_git_repo, is_worktree) = git_checkout(root);
    let environment = Environment {
        working_directory: root.to_owned(),
        is_worktree,
        is_git_repo,
        platform: platform(env::consts::OS)?,
        shell: shell_description(shell?, &env::var("SHELL").ok()?),
        os_version: os_version()?,
        has_no_tools: tools.is_empty(),
    };
    Some(SessionContext {
        environment,
        model: model_identity(model)?,
        user_email,
        date: record_date(Utc::now(), &Local),
        organization_uuid,
    })
}

/// The OS name and release, as `uname -sr` prints them.
#[cfg(unix)]
fn os_version() -> Option<String> {
    let output = Command::new("uname").arg("-sr").output().ok()?;
    let version = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| version.trim().to_owned())
}

#[cfg(not(unix))]
fn os_version() -> Option<String> {
    None
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod tests;
