use super::*;

fn fs_config(rules: Vec<FsRuleConfig>) -> AccessConfig {
    AccessConfig {
        fs: rules,
        env: vec![],
    }
}

fn env_config(rules: Vec<EnvRuleConfig>) -> AccessConfig {
    AccessConfig {
        fs: vec![],
        env: rules,
    }
}

fn env_rule(name: &str, read: bool) -> EnvRuleConfig {
    EnvRuleConfig {
        name: name.to_owned(),
        read: Some(read),
    }
}

fn rule(path: &str) -> FsRuleConfig {
    FsRuleConfig {
        path: path.to_owned(),
        external: None,
        read: Some(true),
        write: None,
        create: None,
        update: None,
        delete: None,
        execute: None,
    }
}

#[test]
fn env_rules_carry_through_to_the_policy() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = env_config(vec![
        env_rule("AWS_*", true),
        env_rule("AWS_SECRET_ACCESS_KEY", false),
    ]);

    let (policy, warnings) = compile_policy(&config, dir.path(), |_, _| {
        panic!("env rules must not consult the approver")
    })
    .unwrap();

    assert_eq!(warnings, [] as [String; 0]);
    assert_eq!(policy.env, vec![
        EnvRule {
            name: "AWS_*".to_owned(),
            read: true,
        },
        EnvRule {
            name: "AWS_SECRET_ACCESS_KEY".to_owned(),
            read: false,
        },
    ]);
}

/// An `env` rule with no `read` key denies, matching how `fs` capabilities
/// default.
#[test]
fn an_env_rule_without_read_denies() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = env_config(vec![EnvRuleConfig {
        name: "HOME".to_owned(),
        read: None,
    }]);

    let (policy, _) = compile_policy(&config, dir.path(), |_, _| unreachable!()).unwrap();

    assert_eq!(policy.env, vec![EnvRule {
        name: "HOME".to_owned(),
        read: false,
    }]);
}

/// Declaring only `env` rules leaves filesystem access unrestricted: the
/// deny-all sentinel is an `access.fs` construct and must not be synthesized
/// for a config that never mentioned `fs`.
#[test]
fn env_only_config_leaves_fs_unrestricted() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = env_config(vec![env_rule("GITHUB_TOKEN", true)]);

    let (policy, _) = compile_policy(&config, dir.path(), |_, _| unreachable!()).unwrap();

    assert_eq!(policy.fs, [] as [FsRule; 0]);
    assert!(!policy.is_restricted());
}

#[test]
fn an_interior_star_in_an_env_name_is_rejected() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = env_config(vec![env_rule("AWS_*_KEY", true)]);

    let error = compile_policy(&config, dir.path(), |_, _| unreachable!()).unwrap_err();

    assert_eq!(error, CompileError::InvalidEnvName("AWS_*_KEY".to_owned()));
}

/// `KEY=VALUE` is how environment variables are usually written down, so a rule
/// name carrying an `=` is a plausible mistake.
/// It can never match a real variable, and a denying rule that never matches
/// leaves the variable to whatever broader rule does.
#[test]
fn an_assignment_shaped_env_name_is_rejected() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = env_config(vec![env_rule("AWS_PROFILE=prod", false)]);

    let error = compile_policy(&config, dir.path(), |_, _| unreachable!()).unwrap_err();

    assert_eq!(
        error,
        CompileError::InvalidEnvName("AWS_PROFILE=prod".to_owned())
    );
}

#[test]
fn a_null_byte_in_an_env_name_is_rejected() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = env_config(vec![env_rule("AWS\0KEY", true)]);

    let error = compile_policy(&config, dir.path(), |_, _| unreachable!()).unwrap_err();

    assert_eq!(error, CompileError::InvalidEnvName("AWS\0KEY".to_owned()));
}

/// Windows ships names like `ProgramFiles(x86)`, so only the two characters a
/// name genuinely cannot hold are rejected.
#[test]
fn an_unusual_but_legal_env_name_is_accepted() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = env_config(vec![env_rule("ProgramFiles(x86)", true)]);

    let (policy, _) = compile_policy(&config, dir.path(), |_, _| unreachable!()).unwrap();

    assert_eq!(policy.env, vec![EnvRule {
        name: "ProgramFiles(x86)".to_owned(),
        read: true,
    }]);
}

#[test]
fn an_empty_env_name_is_rejected() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = env_config(vec![env_rule("", true)]);

    let error = compile_policy(&config, dir.path(), |_, _| unreachable!()).unwrap_err();

    assert_eq!(error, CompileError::InvalidEnvName(String::new()));
}

#[test]
fn ordinary_rules_compile_without_approval() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = fs_config(vec![rule("."), rule("src")]);

    let compiled = compile_fs(&config, dir.path(), |_, _| {
        panic!("ordinary rules must not consult the approver")
    })
    .unwrap();

    assert_eq!(compiled.rules.len(), 2);
    assert_eq!(compiled.warnings, [] as [String; 0]);
    assert_eq!(compiled.rules[1].lexical_path(), "src");
    assert!(!compiled.rules[1].external());
}

#[test]
fn dropped_external_rules_keep_policy_default_deny() {
    let workspace = camino_tempfile::tempdir().unwrap();
    let external = FsRuleConfig {
        external: Some(true),
        ..rule("fork")
    };
    let config = fs_config(vec![external]);

    // `fork` does not exist, so the only rule drops as a broken external target.
    // The resulting policy must stay default-deny, not collapse to an empty
    // (unrestricted) policy.
    let (policy, warnings) =
        compile_policy(&config, workspace.path(), |_, _| ApprovalDecision::Rejected).unwrap();

    assert!(!warnings.is_empty(), "expected a drop warning");
    assert!(
        policy.is_restricted(),
        "declared policy widened to unrestricted"
    );
    assert!(!policy.permits(jp_tool::Capability::Read, camino::Utf8Path::new("anything")));
}

#[test]
fn absolute_rule_path_is_rejected() {
    let dir = camino_tempfile::tempdir().unwrap();
    let config = fs_config(vec![rule("/etc")]);
    assert!(matches!(
        compile_fs(&config, dir.path(), |_, _| ApprovalDecision::Approved),
        Err(CompileError::NotWorkspaceRelative(_))
    ));
}

#[cfg(unix)]
#[test]
fn ordinary_rule_on_internal_symlink_canonicalizes_to_target() {
    use std::os::unix::fs::symlink;

    let workspace = camino_tempfile::tempdir().unwrap();
    let canonical = workspace.path().canonicalize_utf8().unwrap();
    std::fs::create_dir(canonical.join("real")).unwrap();
    // A rule written on an in-workspace symlink should bind to its target.
    symlink(canonical.join("real"), canonical.join("alias")).unwrap();

    let config = fs_config(vec![rule("alias")]);
    let compiled = compile_fs(&config, workspace.path(), |_, _| {
        panic!("ordinary rules must not consult the approver")
    })
    .unwrap();

    assert_eq!(compiled.rules.len(), 1);
    assert_eq!(compiled.rules[0].lexical_path(), "real");
}

#[cfg(unix)]
#[test]
fn ordinary_rule_resolving_outside_workspace_is_rejected() {
    use std::os::unix::fs::symlink;

    let workspace = camino_tempfile::tempdir().unwrap();
    let external = camino_tempfile::tempdir().unwrap();
    // An ordinary (non-external) rule on a symlink that escapes the workspace.
    symlink(external.path(), workspace.path().join("escape")).unwrap();

    let config = fs_config(vec![rule("escape")]);
    assert!(matches!(
        compile_fs(&config, workspace.path(), |_, _| ApprovalDecision::Approved),
        Err(CompileError::NotWorkspaceRelative(_))
    ));
}

#[cfg(unix)]
#[test]
fn external_rule_approved_bakes_target() {
    use std::os::unix::fs::symlink;

    let workspace = camino_tempfile::tempdir().unwrap();
    let external = camino_tempfile::tempdir().unwrap();
    let external_canonical = external.path().canonicalize_utf8().unwrap();
    symlink(external.path(), workspace.path().join("fork")).unwrap();

    let mut external_rule = rule("fork");
    external_rule.external = Some(true);
    external_rule.write = Some(true);
    let config = fs_config(vec![external_rule]);

    let compiled = compile_fs(&config, workspace.path(), |path, candidate| {
        assert_eq!(path, "fork");
        assert_eq!(candidate, external_canonical);
        ApprovalDecision::Approved
    })
    .unwrap();

    assert_eq!(compiled.rules.len(), 1);
    let compiled_rule = &compiled.rules[0];
    assert!(compiled_rule.external());
    assert_eq!(
        compiled_rule.approved_target(),
        Some(external_canonical.as_path())
    );
    assert!(compiled_rule.update());
}

/// `--mount w=../..` from `<tmp>/a/b`: the mount reaches everything under
/// `<tmp>` except the workspace.
#[cfg(unix)]
#[test]
fn external_rule_containing_the_workspace_excludes_it() {
    use std::os::unix::fs::symlink;

    let grand = camino_tempfile::tempdir().unwrap();
    let grand_canonical = grand.path().canonicalize_utf8().unwrap();
    let root = grand_canonical.join("a/b");
    std::fs::create_dir_all(&root).unwrap();
    symlink(&grand_canonical, root.join("w")).unwrap();

    let mut external_rule = rule("w");
    external_rule.external = Some(true);
    external_rule.write = Some(true);
    let config = fs_config(vec![rule("."), external_rule]);

    let compiled = compile_fs(&config, &root, |_, _| ApprovalDecision::Approved).unwrap();

    assert_eq!(compiled.rules, [
        FsRule::new("").with_read(true),
        FsRule::new("w")
            .with_external(true)
            .with_approved_target(Some(grand_canonical))
            .with_read(true)
            .with_write(true),
        FsRule::new("w/a/b"),
    ]);
    assert_eq!(compiled.warnings, [] as [String; 0]);
}

#[cfg(unix)]
#[test]
fn external_rule_rejected_is_dropped_with_warning() {
    use std::os::unix::fs::symlink;

    let workspace = camino_tempfile::tempdir().unwrap();
    let external = camino_tempfile::tempdir().unwrap();
    symlink(external.path(), workspace.path().join("fork")).unwrap();

    let mut external_rule = rule("fork");
    external_rule.external = Some(true);
    let config = fs_config(vec![external_rule]);

    let compiled =
        compile_fs(&config, workspace.path(), |_, _| ApprovalDecision::Rejected).unwrap();

    assert_eq!(compiled.rules, [] as [FsRule; 0]);
    assert_eq!(compiled.warnings.len(), 1);
}

#[cfg(unix)]
#[test]
fn external_rule_resolving_inside_workspace_is_rejected() {
    use std::os::unix::fs::symlink;

    let workspace = camino_tempfile::tempdir().unwrap();
    let canonical = workspace.path().canonicalize_utf8().unwrap();
    std::fs::create_dir(canonical.join("real")).unwrap();
    // `link` points back inside the workspace.
    symlink(canonical.join("real"), canonical.join("link")).unwrap();

    let mut external_rule = rule("link");
    external_rule.external = Some(true);
    let config = fs_config(vec![external_rule]);

    assert!(matches!(
        compile_fs(&config, workspace.path(), |_, _| ApprovalDecision::Approved),
        Err(CompileError::ExternalInsideWorkspace(_))
    ));
}

/// Every tool that inherits `conversation.tools.'*'.access` carries the same
/// config, so a broken rule in it is one problem, reported once.
#[test]
fn tools_sharing_an_access_config_report_its_warnings_once() {
    let workspace = camino_tempfile::tempdir().unwrap();
    let mut external_rule = rule("missing");
    external_rule.external = Some(true);
    let shared = fs_config(vec![external_rule]);
    let own = fs_config(vec![rule("src")]);

    let (policies, warnings) = compile_tool_policies(
        [Some(&shared), None, Some(&own), Some(&shared.clone())],
        workspace.path(),
        &ApprovalStore::default(),
    );

    let deny_all = AccessPolicy {
        fs: vec![FsRule::new("")],
        ..AccessPolicy::default()
    };
    let own_policy = AccessPolicy {
        fs: vec![FsRule::new("src").with_read(true)],
        ..AccessPolicy::default()
    };
    assert_eq!(policies, [
        Ok(Some(deny_all.clone())),
        Ok(None),
        Ok(Some(own_policy)),
        Ok(Some(deny_all)),
    ]);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    // The warning ends in the OS's own wording for the missing file, which
    // differs between platforms.
    assert!(
        warnings[0].starts_with("dropping external rule 'missing': cannot resolve target"),
        "{warnings:?}"
    );
}

#[test]
fn external_rule_with_broken_symlink_is_dropped() {
    // No symlink on disk: canonicalization fails → drop with a warning.
    let workspace = camino_tempfile::tempdir().unwrap();
    let mut external_rule = rule("missing");
    external_rule.external = Some(true);
    let config = fs_config(vec![external_rule]);

    let compiled =
        compile_fs(&config, workspace.path(), |_, _| ApprovalDecision::Approved).unwrap();
    assert_eq!(compiled.rules, [] as [FsRule; 0]);
    assert_eq!(compiled.warnings.len(), 1);
}
