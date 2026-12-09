//! Host-side compilation of `access` config rules into a
//! [`jp_tool::AccessPolicy`].
//!
//! Compilation canonicalizes each `fs` rule path, runs the approval lifecycle
//! for `external` rules, and bakes the approved canonical target into the
//! compiled [`FsRule`].
//! An approved target that contains the workspace gets a deny-all rule where
//! the workspace reappears inside it (see [`FsRule::workspace_exclusion`]).
//! `env` rules are validated for pattern syntax and carried through as-is.
//! The cooperative checker and the OS sandbox both consume the resulting
//! policy.

use camino::Utf8Path;
use jp_config::conversation::tool::access::{AccessConfig, EnvRuleConfig, FsRuleConfig};
use jp_tool::{
    AccessPolicy, EnvRule, FsRule, canonicalize_workspace_target, lexical_workspace_relative,
};

use crate::access::approvals::{ApprovalLookup, ApprovalStore};

/// The decision an approver returns for an external rule's candidate target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// The target binding is approved; bake it into the rule.
    Approved,
    /// The target binding is rejected; drop the rule from the policy.
    Rejected,
}

/// Failure reasons for compiling an `access.fs` rule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    /// A rule path is absolute or escapes the workspace.
    #[error("access rule path is not workspace-relative: {0}")]
    NotWorkspaceRelative(String),

    /// `external = true` on a rule whose path canonicalizes inside the
    /// workspace.
    #[error(
        "access rule '{0}' sets external = true but resolves inside the workspace; declare a rule \
         pointing at the external symlink instead"
    )]
    ExternalInsideWorkspace(String),

    /// An `env` rule name is empty, carries a `*` somewhere other than the
    /// final character, or contains a character no environment variable name
    /// can hold.
    #[error(
        "access.env rule name '{0}' is invalid; a name must be non-empty, may only use '*' as its \
         final character, and cannot contain '=' or a null byte"
    )]
    InvalidEnvName(String),
}

/// The outcome of compiling a set of `access.fs` rules.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CompiledFs {
    /// The compiled, approval-baked filesystem rules.
    pub rules: Vec<FsRule>,
    /// Non-fatal compilation warnings (broken symlinks, rejected approvals).
    pub warnings: Vec<String>,
}

/// Compile `access.fs` rules into [`FsRule`]s.
///
/// `root` is the workspace root.
/// `approve` is consulted for each `external` rule whose path resolves outside
/// the workspace, with the rule path and the resolved canonical target; it
/// returns whether the binding is approved.
///
/// # Errors
///
/// Returns [`CompileError`] for a rule path that is not workspace-relative, or
/// `external = true` on a rule that resolves inside the workspace.
pub fn compile_fs(
    config: &AccessConfig,
    root: &Utf8Path,
    mut approve: impl FnMut(&str, &Utf8Path) -> ApprovalDecision,
) -> Result<CompiledFs, CompileError> {
    let root_canonical = root.canonicalize_utf8().unwrap_or_else(|_| root.to_owned());

    let mut compiled = CompiledFs::default();

    for rule in &config.fs {
        let lexical = lexical_workspace_relative(Utf8Path::new(&rule.path))
            .ok_or_else(|| CompileError::NotWorkspaceRelative(rule.path.clone()))?;
        let lexical_str = lexical.as_str().to_owned();

        if !rule.is_external() {
            // Canonicalize ordinary rule paths to the same canonical
            // workspace-relative form tool-call targets are matched against, so
            // a rule written on an in-workspace symlink applies to the
            // symlink's target. Ordinary rules that resolve outside the
            // workspace are rejected (RFD 076).
            let canonical = canonicalize_workspace_target(&root_canonical, &lexical)
                .map_err(|_| CompileError::NotWorkspaceRelative(rule.path.clone()))?;
            let canonical_rel = canonical
                .strip_prefix(&root_canonical)
                .map(Utf8Path::to_owned)
                .map_err(|_| CompileError::NotWorkspaceRelative(rule.path.clone()))?;
            compiled.rules.push(build_rule(rule, canonical_rel, None));
            continue;
        }

        let joined = root.join(&rule.path);
        let canonical = match joined.canonicalize_utf8() {
            Ok(canonical) => canonical,
            Err(error) => {
                compiled.warnings.push(format!(
                    "dropping external rule '{lexical_str}': cannot resolve target ({error})"
                ));
                continue;
            }
        };

        if canonical.starts_with(&root_canonical) {
            return Err(CompileError::ExternalInsideWorkspace(rule.path.clone()));
        }

        match approve(&lexical_str, &canonical) {
            ApprovalDecision::Approved => {
                let compiled_rule = build_rule(rule, lexical, Some(canonical));
                let exclusion = compiled_rule.workspace_exclusion(&root_canonical);
                compiled.rules.push(compiled_rule);
                compiled.rules.extend(exclusion);
            }
            ApprovalDecision::Rejected => {
                compiled.warnings.push(format!(
                    "dropping external rule '{lexical_str}': target binding not approved"
                ));
            }
        }
    }

    Ok(compiled)
}

/// Compile each tool's `access` config into a runtime [`AccessPolicy`],
/// consulting the approval store for external targets (trust-on-first-use).
///
/// Returns one result per entry of `accesses`, in order, and any non-fatal
/// warnings produced during compilation.
/// Equal configs are compiled once and share their result and warnings: every
/// tool inheriting `conversation.tools.'*'.access` carries the same config.
///
/// An entry is `Ok(None)` when the tool declares no `access`: the tool keeps
/// unrestricted, workspace-confined access.
/// A config that fails to compile (a malformed rule path, or `external = true`
/// resolving inside the workspace) is an error: the caller must fail the tool
/// invocation rather than run it with an unenforced policy.
/// An empty policy would mean *unrestricted* workspace access, so degrading to
/// it would silently widen access, the opposite of what the invalid config
/// asked for.
pub(crate) fn compile_tool_policies<'a>(
    accesses: impl IntoIterator<Item = Option<&'a AccessConfig>>,
    root: &Utf8Path,
    approvals: &ApprovalStore,
) -> (Vec<Result<Option<AccessPolicy>, CompileError>>, Vec<String>) {
    let mut compiled: Vec<(&AccessConfig, Result<Option<AccessPolicy>, CompileError>)> = vec![];
    let mut policies = vec![];
    let mut warnings = vec![];

    for access in accesses {
        let Some(config) = access else {
            policies.push(Ok(None));
            continue;
        };

        if let Some((_, result)) = compiled.iter().find(|(seen, _)| *seen == config) {
            policies.push(result.clone());
            continue;
        }

        let result = compile_policy(config, root, |rule_path, candidate| {
            match approvals.lookup(rule_path, candidate) {
                ApprovalLookup::Approved => ApprovalDecision::Approved,
                ApprovalLookup::Retargeted { .. } | ApprovalLookup::Unknown => {
                    ApprovalDecision::Rejected
                }
            }
        })
        .map(|(policy, compile_warnings)| {
            warnings.extend(compile_warnings);
            Some(policy)
        });

        compiled.push((config, result.clone()));
        policies.push(result);
    }

    (policies, warnings)
}

/// Compile a full [`AccessConfig`] into an [`AccessPolicy`].
///
/// # Errors
///
/// Propagates [`CompileError`] from [`compile_fs`].
pub fn compile_policy(
    config: &AccessConfig,
    root: &Utf8Path,
    approve: impl FnMut(&str, &Utf8Path) -> ApprovalDecision,
) -> Result<(AccessPolicy, Vec<String>), CompileError> {
    let env = compile_env(&config.env)?;
    let compiled = compile_fs(config, root, approve)?;
    let mut rules = compiled.rules;

    // The config declared rules but every one compiled away (e.g. all external
    // rules were unapproved or broken). Keep the policy default-deny with an
    // explicit deny-all sentinel: an empty `fs` reads as "unrestricted
    // workspace access" at runtime, which would silently widen access the user
    // declared a restriction on.
    if rules.is_empty() && !config.fs.is_empty() {
        rules.push(FsRule::new(""));
    }

    let policy = AccessPolicy {
        fs: rules,
        env,
        ..AccessPolicy::default()
    };
    Ok((policy, compiled.warnings))
}

/// Validate and convert `access.env` rules into [`EnvRule`]s.
///
/// A name that cannot match any real variable is rejected rather than compiled
/// into a rule that silently never fires: a denying rule that never fires
/// leaves the variable to whatever broader rule matches instead.
/// `=` and the null byte are the two characters no environment variable name
/// can hold — the rest of the character set is left alone, because real names
/// range from POSIX `SHOUTY_SNAKE` to Windows' `ProgramFiles(x86)`.
///
/// # Errors
///
/// Returns [`CompileError::InvalidEnvName`] for an empty name, one carrying a
/// `*` anywhere but the final character, or one containing `=` or a null byte.
fn compile_env(config: &[EnvRuleConfig]) -> Result<Vec<EnvRule>, CompileError> {
    config
        .iter()
        .map(|rule| {
            let literal = rule.name.strip_suffix('*').unwrap_or(&rule.name);
            if rule.name.is_empty() || literal.contains('*') || rule.name.contains(['=', '\0']) {
                return Err(CompileError::InvalidEnvName(rule.name.clone()));
            }
            Ok(EnvRule {
                name: rule.name.clone(),
                read: rule.read(),
            })
        })
        .collect()
}

fn build_rule(
    config: &FsRuleConfig,
    lexical: camino::Utf8PathBuf,
    approved_target: Option<camino::Utf8PathBuf>,
) -> FsRule {
    let mut rule = FsRule::new(lexical)
        .with_external(config.is_external())
        .with_approved_target(approved_target);

    if let Some(read) = config.read {
        rule = rule.with_read(read);
    }
    if let Some(write) = config.write {
        rule = rule.with_write(write);
    }
    if let Some(create) = config.create {
        rule = rule.with_create(create);
    }
    if let Some(update) = config.update {
        rule = rule.with_update(update);
    }
    if let Some(delete) = config.delete {
        rule = rule.with_delete(delete);
    }
    if let Some(execute) = config.execute {
        rule = rule.with_execute(execute);
    }

    rule
}

#[cfg(test)]
#[path = "compile_tests.rs"]
mod tests;
