use std::fs;

use assert_matches::assert_matches;
use camino_tempfile::tempdir;
use jp_test::env_var::EnvVarGuard;
use serde_json::{Value, json};
use serial_test::serial;
use test_log::test;

use super::*;
use crate::{
    assistant::instructions::PartialInstructionsConfig,
    conversation::tool::RunMode,
    model::id::{MissingModelError, PartialModelIdConfig, ProviderId},
    types::vec::{MergedVec, MergedVecStrategy},
};

// Helper to write config content to a file, creating parent dirs
fn write_config(path: &Utf8Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

/// The unknown key at the dot-delimited `path`, written in `source`.
fn unknown_field(path: &str, source: Source) -> UnknownField {
    UnknownField {
        path: path.split('.').map(str::to_owned).collect(),
        unsplit_tail: false,
        source,
    }
}

#[test]
fn test_load_partials_with_inheritance() {
    struct TestCase {
        partials: Vec<PartialAppConfig>,
        want: (&'static str, Option<Value>),
    }

    let cases = vec![
        ("disabled inheritance", TestCase {
            partials: vec![
                {
                    let mut partial = PartialAppConfig::empty();
                    partial.providers.llm.openrouter.api_key_env = Some("FOO".into());
                    partial
                },
                {
                    let mut partial = PartialAppConfig::empty();
                    partial.providers.llm.openrouter.api_key_env = Some("BAR".into());
                    partial.inherit = Some(false);
                    partial
                },
                {
                    let mut partial = PartialAppConfig::empty();
                    partial.providers.llm.openrouter.api_key_env = Some("BAZ".into());
                    partial
                },
            ],
            want: ("/providers/llm/openrouter/api_key_env", Some("BAR".into())),
        }),
        ("inheritance", TestCase {
            partials: vec![
                {
                    let mut partial = PartialAppConfig::empty();
                    partial.providers.llm.openrouter.api_key_env = Some("FOO".into());
                    partial
                },
                {
                    let mut partial = PartialAppConfig::empty();
                    partial.providers.llm.openrouter.api_key_env = Some("BAR".into());
                    partial.inherit = Some(true);
                    partial
                },
                {
                    let mut partial = PartialAppConfig::empty();
                    partial.providers.llm.openrouter.api_key_env = Some("BAZ".into());
                    partial
                },
            ],
            want: ("/providers/llm/openrouter/api_key_env", Some("BAZ".into())),
        }),
    ];

    for (name, case) in cases {
        let partial = load_partials_with_inheritance(case.partials).unwrap();
        let json = serde_json::to_value(&partial).unwrap();
        let val = json.pointer(case.want.0);

        assert_eq!(val, case.want.1.as_ref(), "failed case: {name}");
    }
}

#[test]
#[serial(env_vars)]
fn test_load_envs() {
    let _env = EnvVarGuard::set("JP_CFG_PROVIDERS_LLM_OPENROUTER_API_KEY_ENV", "ENV1");

    let partial = load_envs(PartialAppConfig::empty(), &mut vec![]).unwrap();
    assert_eq!(
        partial.providers.llm.openrouter.api_key_env,
        Some("ENV1".into())
    );
}

#[test]
#[serial(env_vars)]
fn test_load_envs_overrides_file_config() {
    let _env = EnvVarGuard::set("JP_CFG_PROVIDERS_LLM_OPENROUTER_API_KEY_ENV", "FROM_ENV");

    let mut file_config = PartialAppConfig::empty();
    file_config.providers.llm.openrouter.api_key_env = Some("FROM_FILE".into());

    let merged = load_envs(file_config, &mut vec![]).unwrap();
    assert_eq!(
        merged.providers.llm.openrouter.api_key_env,
        Some("FROM_ENV".into()),
        "environment variables should override file config"
    );
}

#[test]
fn test_build() {
    let mut partial = PartialAppConfig::default_values(&()).unwrap().unwrap();
    partial.assistant.model.id = PartialModelIdConfig {
        provider: Some(ProviderId::Openrouter),
        name: Some("foo".parse().unwrap()),
    }
    .into();

    partial.conversation.tools.defaults.run = Some(RunMode::Allow);

    let config = build(partial).unwrap();
    assert_eq!(
        config.providers.llm.openrouter.api_key_env,
        "OPENROUTER_API_KEY".into()
    );
}

#[test]
fn test_build_without_required_fields() {
    use schematic::ConfigError::MissingSibling;

    let mut partial = PartialAppConfig::default_values(&()).unwrap().unwrap();

    // Program defaults alone build: tools ask before running, and the model is
    // asked for where a query needs one.
    let config = build(partial.clone()).unwrap();
    assert_eq!(config.conversation.tools.defaults.run, RunMode::Ask);
    assert_eq!(config.assistant.model.id.resolved(), Err(MissingModelError));

    // Half a model id is still an error, naming the half to add.
    partial.assistant.model.id = PartialModelIdConfig {
        provider: Some(ProviderId::Openrouter),
        name: None,
    }
    .into();
    let error = build(partial).unwrap_err();
    assert_matches!(
        error,
        Error::Schematic(MissingSibling { fields, message })
            if fields == vec!["assistant", "model", "id", "name"]
                && message
                    == "assistant.model.id.provider: cannot set `provider` without `name`, use \
                        `{ provider, name }`"
    );
}

#[test]
fn test_build_sorted_instructions() {
    let mut partial = PartialAppConfig::empty();
    partial.conversation.tools.defaults.run = Some(RunMode::Allow);
    partial.assistant.model.id = PartialModelIdConfig {
        provider: Some(ProviderId::Openrouter),
        name: Some("foo".parse().unwrap()),
    }
    .into();
    partial.assistant.instructions = MergedVec {
        value: vec![
            PartialInstructionsConfig {
                title: None,
                description: None,
                position: Some(100),
                items: Some(vec![]),
                examples: vec![],
            },
            PartialInstructionsConfig {
                title: None,
                description: None,
                position: Some(-1),
                items: Some(vec![]),
                examples: vec![],
            },
            PartialInstructionsConfig {
                title: None,
                description: None,
                position: Some(0),
                items: Some(vec![]),
                examples: vec![],
            },
        ],
        strategy: Some(MergedVecStrategy::Replace),
        dedup: None,
        discard_when_merged: false,
    }
    .into();

    let config = build(partial).unwrap();

    assert_eq!(config.assistant.instructions[0].position, -1);
    assert_eq!(config.assistant.instructions[1].position, 0);
    assert_eq!(config.assistant.instructions[2].position, 100);
}

#[test]
fn test_load_partial_at_path() {
    struct TestCase {
        file: &'static str,
        data: &'static str,
        arg: &'static str,
        want: Result<Option<&'static str>, &'static str>,
    }

    let cases = vec![
        ("exact match toml", TestCase {
            file: "config.toml",
            data: "providers.llm.openrouter.api_key_env = 'FOO'",
            arg: "config.toml",
            want: Ok(Some("FOO")),
        }),
        ("exact match json", TestCase {
            file: "config.json",
            data: r#"{"providers":{"llm":{"openrouter":{"api_key_env":"FOO"}}}}"#,
            arg: "config.json",
            want: Ok(Some("FOO")),
        }),
        ("exact match yaml", TestCase {
            file: "config.yaml",
            data: "providers:\n  llm:\n    openrouter:\n      api_key_env: FOO",
            arg: "config.yaml",
            want: Ok(Some("FOO")),
        }),
        ("toml mismatch", TestCase {
            file: "config.toml",
            data: "providers.llm.openrouter.api_key_env = 'FOO'",
            arg: "config.json",
            want: Ok(Some("FOO")),
        }),
        ("json mismatch", TestCase {
            file: "config.json",
            data: r#"{"providers":{"llm":{"openrouter":{"api_key_env":"FOO"}}}}"#,
            arg: "config.yaml",
            want: Ok(Some("FOO")),
        }),
        ("yaml mismatch", TestCase {
            file: "config.yaml",
            data: "providers:\n  llm:\n    openrouter:\n      api_key_env: FOO",
            arg: "config.toml",
            want: Ok(Some("FOO")),
        }),
        ("no extension", TestCase {
            file: "config.toml",
            data: "providers.llm.openrouter.api_key_env = 'FOO'",
            arg: "config",
            want: Ok(Some("FOO")),
        }),
        ("no match", TestCase {
            file: "config.ini",
            data: "",
            arg: "config.toml",
            want: Ok(None),
        }),
        ("found invalid file", TestCase {
            file: "config.ini",
            data: "",
            arg: "config.ini",
            want: Err("no matching source format for extension ini"),
        }),
    ];

    for (name, case) in cases {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write_config(&root.join(case.file), case.data);

        let partial = load_partial_at_path(root.join(case.arg), &mut vec![]);
        if let Err(err) = &case.want {
            assert!(partial.is_err(), "failed case: {name}");
            let actual = partial.unwrap_err().to_string();
            assert!(
                actual.contains(err),
                "failed case: {name}, expected error '{actual}' to contain '{err}'"
            );
            continue;
        }

        assert_eq!(
            partial
                .map(|r| r.and_then(|p| p.providers.llm.openrouter.api_key_env))
                .map_err(|e| e.to_string()),
            case.want.map(|v| v.map(Into::into)).map_err(str::to_owned),
            "failed case: {name}",
        );
    }
}

#[test]
fn test_load_partial_at_path_recursive() {
    struct TestCase {
        files: Vec<(&'static str, &'static str)>,
        path: &'static str,
        root: Option<&'static str>,
        want: Result<Option<(&'static str, Option<Value>)>, &'static str>,
    }

    let cases = vec![
        ("override from longest path", TestCase {
            files: vec![
                (
                    "foo/config.toml",
                    "providers.llm.openrouter.api_key_env = 'FOO'",
                ),
                (
                    "config.json",
                    r#"{"providers":{"llm":{"openrouter":{"api_key_env":"BAR"}}}}"#,
                ),
            ],
            path: "foo/config.toml",
            root: None,
            want: Ok(Some((
                "/providers/llm/openrouter/api_key_env",
                Some("FOO".into()),
            ))),
        }),
        ("merge different paths", TestCase {
            files: vec![
                (
                    "foo/config.toml",
                    "providers.llm.openrouter.api_key_env = 'FOO'",
                ),
                (
                    "config.json",
                    r#"{"providers":{"llm":{"openrouter":{"app_referrer":"BAR"}}}}"#,
                ),
            ],
            path: "foo/config.toml",
            root: None,
            want: Ok(Some((
                "/providers/llm/openrouter",
                Some(json!({"api_key_env": "FOO", "app_referrer": "BAR"})),
            ))),
        }),
        ("find upstream", TestCase {
            files: vec![
                (
                    "foo/config.toml",
                    "providers.llm.openrouter.api_key_env = 'FOO'",
                ),
                (
                    "config.json",
                    r#"{"providers":{"llm":{"openrouter":{"app_referrer":"BAR"}}}}"#,
                ),
            ],
            path: "foo/bar/baz/config.yaml",
            root: None,
            want: Ok(Some((
                "/providers/llm/openrouter",
                Some(json!({"api_key_env": "FOO", "app_referrer": "BAR"})),
            ))),
        }),
        ("merge until root", TestCase {
            files: vec![
                (
                    "foo/config.toml",
                    "providers.llm.openrouter.api_key_env = 'FOO'",
                ),
                (
                    "config.json",
                    r#"{"providers":{"llm":{"openrouter":{"app_referrer":"BAR"}}}}"#,
                ),
            ],
            path: "foo/bar/config.yaml",
            root: Some("foo"),
            want: Ok(Some((
                "/providers/llm/openrouter",
                Some(json!({"api_key_env": "FOO"})),
            ))),
        }),
        ("load dir instead of file", TestCase {
            files: vec![
                (
                    "foo/config.toml",
                    "providers.llm.openrouter.api_key_env = 'FOO'",
                ),
                (
                    "config.json",
                    r#"{"providers":{"llm":{"openrouter":{"app_referrer":"BAR"}}}}"#,
                ),
            ],
            path: "foo",
            root: Some(""),
            want: Ok(None),
        }),
        ("regular extends with string replace", TestCase {
            files: vec![
                (
                    // loaded first, merged last
                    "config.toml",
                    indoc::indoc!(
                        r#"
                            extends = ["one.toml", "two.toml"]
                            assistant.system_prompt = "foo"
                        "#
                    ),
                ),
                (
                    // loaded second, merged first
                    "one.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = "bar"
                        "#
                    ),
                ),
                (
                    // loaded third, merged second
                    "two.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = "baz"
                        "#
                    ),
                ),
            ],
            path: "config.toml",
            root: None,
            want: Ok(Some(("/assistant/system_prompt", Some("foo".into())))),
        }),
        ("regular extends with merged string", TestCase {
            files: vec![
                (
                    // loaded first, merged last
                    "config.toml",
                    indoc::indoc!(
                        r#"
                            extends = ["one.toml", "two.toml"]
                            assistant.system_prompt = { value = "foo", strategy = "prepend" }
                        "#
                    ),
                ),
                (
                    // loaded second, merged first
                    "one.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = "baz"
                        "#
                    ),
                ),
                (
                    // loaded third, merged second
                    "two.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = { value = "bar", strategy = "prepend" }
                        "#
                    ),
                ),
            ],
            path: "config.toml",
            root: None,
            want: Ok(Some((
                "/assistant/system_prompt",
                Some(json!({ "value": "foo\n\nbar\n\nbaz", "strategy": "prepend" })),
            ))),
        }),
        ("nested extends with merged string", TestCase {
            files: vec![
                (
                    // loaded first, merged last
                    "config.toml",
                    indoc::indoc!(
                        r#"
                            extends = ["one.toml", "three.toml"]
                            assistant.system_prompt = { value = "foo", strategy = "prepend" }
                        "#
                    ),
                ),
                (
                    // loaded second, merged second
                    "one.toml",
                    indoc::indoc!(
                        r#"
                            extends = [{ path = "two.toml", strategy = "after" }]
                            assistant.system_prompt = "baz"
                        "#
                    ),
                ),
                (
                    // loaded third, merged first
                    "two.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = { value = "qux", strategy = "append" }
                        "#
                    ),
                ),
                (
                    // loaded fourth, merged third
                    "three.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = { value = "bar", strategy = "prepend" }
                        "#
                    ),
                ),
            ],
            path: "config.toml",
            root: None,
            want: Ok(Some((
                "/assistant/system_prompt",
                Some(json!({ "value": "foo\n\nbar\n\nbaz\n\nqux", "strategy": "prepend" })),
            ))),
        }),
        ("complex extends", TestCase {
            files: vec![
                (
                    // loaded first, merged fourth
                    "config.toml",
                    indoc::indoc!(
                        r#"
                            extends = [
                                "one.toml",
                                { path = "two.toml", strategy = "before" },
                                { path = "three.toml", strategy = "after" },
                            ]

                            assistant.system_prompt = { value = "foo", strategy = "prepend" }
                        "#
                    ),
                ),
                (
                    // loaded second, merged second
                    "one.toml",
                    indoc::indoc!(
                        r#"
                            extends = [{ path = "four.toml", strategy = "before" }]

                            assistant.system_prompt = { value = "bar", strategy = "append" }
                        "#
                    ),
                ),
                (
                    // loaded fourth, merged third
                    "two.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = { value = "baz", strategy = "append" }
                        "#
                    ),
                ),
                (
                    // loaded fifth, merged last
                    "three.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = { value = "qux", strategy = "append" }
                        "#
                    ),
                ),
                (
                    // loaded third, merged first
                    "four.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = { value = "quux", strategy = "replace" }
                        "#
                    ),
                ),
                (
                    // ignored
                    "five.toml",
                    indoc::indoc!(
                        r#"
                            assistant.system_prompt = { value = "ignored", strategy = "replace" }
                        "#
                    ),
                ),
            ],
            path: "config.toml",
            root: None,
            want: Ok(Some((
                "/assistant/system_prompt",
                Some(json!({"value": "foo\n\nquux\n\nbar\n\nbaz\n\nqux", "strategy": "append"})),
            ))),
        }),
    ];

    for (name, case) in cases {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        for (file, data) in case.files {
            write_config(&root.join(file), data);
        }
        let root_arg = case.root.map(|r| root.join(r));

        let got =
            load_partial_at_path_recursive(root.join(case.path), root_arg.as_deref(), &mut vec![]);

        match (got, case.want) {
            (Err(got), Err(want)) => assert_eq!(got.to_string(), want.to_owned()),
            (Ok(None), Ok(None)) => {}
            (Ok(Some(got)), Ok(Some((path, want)))) => {
                let json = serde_json::to_value(&got).unwrap();
                let val = json.pointer(path);
                assert_eq!(val, want.as_ref(), "failed case: {name}");
            }
            (got, want) => {
                panic!("failed case: {name}\n\ngot:  {got:?}\nwant: {want:?}")
            }
        }
    }
}

/// The inverse of `find_file_in_load_path`: every segment it could resolve.
///
/// Nested directories are part of the segment, since that is what selects the
/// file, and non-config files are not selectable at all.
#[test]
fn test_list_configs_in_load_path() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(&root.join("default.toml"), "");
    write_config(&root.join("skill/rfd.toml"), "");
    write_config(&root.join("skill/web.yaml"), "");
    write_config(&root.join("persona/deep/nested.json"), "");

    // Neither is a configuration file, so neither is selectable.
    fs::write(root.join("README.md"), "").unwrap();
    fs::write(root.join("skill/notes.txt"), "").unwrap();

    assert_eq!(list_configs_in_load_path(&root), vec![
        "default".to_owned(),
        "persona/deep/nested".to_owned(),
        "skill/rfd".to_owned(),
        "skill/web".to_owned(),
    ]);
}

/// A load path that isn't there holds nothing, which is not an error: a
/// workspace need not have every directory the load path names.
#[test]
fn test_list_configs_in_missing_load_path() {
    let tmp = tempdir().unwrap();

    assert_eq!(list_configs_in_load_path(&tmp.path().join("absent")), []
        as [String; 0]);
}

/// Each listed segment resolves back to its own file, which is the contract
/// that makes a listed segment usable as `--cfg`.
///
/// A dotted stem is the case a substituting lookup gets wrong: `review.v2` has
/// to find `review.v2.toml` rather than the `review.toml` next to it, and
/// `model/gpt-4.1` has to resolve at all.
#[test]
fn test_listed_segments_resolve_back_to_their_files() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(&root.join("default.toml"), "");
    write_config(&root.join("skill/rfd.toml"), "");
    write_config(&root.join("review.toml"), "");
    write_config(&root.join("review.v2.toml"), "");
    write_config(&root.join("model/gpt-4.1.toml"), "");

    let want = [
        ("default", "default.toml"),
        ("model/gpt-4.1", "model/gpt-4.1.toml"),
        ("review", "review.toml"),
        ("review.v2", "review.v2.toml"),
        ("skill/rfd", "skill/rfd.toml"),
    ];

    assert_eq!(
        list_configs_in_load_path(&root),
        want.iter()
            .map(|(s, _)| (*s).to_owned())
            .collect::<Vec<_>>()
    );

    for (segment, file) in want {
        assert_eq!(
            find_file_in_load_path(&segment, &root),
            Some(root.join(file).into_std_path_buf()),
            "`{segment}` did not resolve to `{file}`"
        );
    }
}

/// A name carrying an extension that matches no file still finds a same-named
/// configuration, which is how `--cfg persona/dev.yaml` has always found
/// `persona/dev.toml`.
#[test]
fn test_find_file_in_load_path_substitutes_an_unmatched_extension() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(&root.join("persona/dev.toml"), "");

    assert_eq!(
        find_file_in_load_path(&"persona/dev.yaml", &root),
        Some(root.join("persona/dev.toml").into_std_path_buf())
    );
}

#[test]
fn test_expand_braces_keeps_the_written_order() {
    assert_eq!(expand_braces(".foo/{run,copy}.toml"), vec![
        ".foo/run.toml",
        ".foo/copy.toml"
    ]);
}

#[test]
fn test_expand_braces_nested_and_repeated_groups() {
    assert_eq!(expand_braces("{a,b{c,d}}e"), vec!["ae", "bce", "bde"]);
    assert_eq!(expand_braces("{a,b}{1,2}"), vec!["a1", "a2", "b1", "b2"]);
}

#[test]
fn test_expand_braces_empty_alternative() {
    assert_eq!(expand_braces("cfg{,.local}"), vec!["cfg", "cfg.local"]);
}

#[test]
fn test_expand_braces_leaves_glob_patterns_alone() {
    assert_eq!(expand_braces("{a,b}/*.toml"), vec!["a/*.toml", "b/*.toml"]);
}

/// Braces without a comma, unbalanced braces, and braces inside a glob
/// character class are literal text, as in a shell.
#[test]
fn test_expand_braces_literal_braces() {
    assert_eq!(expand_braces("{a}"), vec!["{a}"]);
    assert_eq!(expand_braces("{a,b"), vec!["{a,b"]);
    assert_eq!(expand_braces("a,b}"), vec!["a,b}"]);
    assert_eq!(expand_braces("[{]a,b}"), vec!["[{]a,b}"]);
    assert_eq!(expand_braces("{{a,b}}"), vec!["{a}", "{b}"]);
}

#[test]
fn test_load_partial_at_path_extends_brace_alternatives_in_written_order() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(&root.join("run.toml"), indoc::indoc! {r#"
        assistant.name = "run"
        conversation.start_local = true
    "#});
    write_config(&root.join("copy.toml"), "assistant.name = \"copy\"");
    write_config(&root.join("config.toml"), "extends = [\"{run,copy}.toml\"]");

    let partial = load_partial_at_path(root.join("config.toml"), &mut vec![])
        .unwrap()
        .unwrap();

    assert_eq!(partial.assistant.name.as_deref(), Some("copy"));
    assert_eq!(partial.conversation.start_local, Some(true));
}

#[test]
fn test_glob_files_returns_files_in_alphabetical_order() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(&root.join("run.toml"), "");
    write_config(&root.join("copy.toml"), "");
    fs::create_dir(root.join("dir.toml")).unwrap();

    assert_eq!(glob_files(root.join("*.toml").as_str()).unwrap(), vec![
        root.join("copy.toml").into_std_path_buf(),
        root.join("run.toml").into_std_path_buf(),
    ]);
}

/// `glob` yields a directory's matches before descending into subdirectories,
/// so without sorting a recursive pattern would return `profiles/z.toml` before
/// `profiles/team/profiles/a.toml`.
#[test]
fn test_glob_files_sorts_recursive_matches() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(&root.join("profiles/z.toml"), "");
    write_config(&root.join("profiles/team/profiles/a.toml"), "");

    assert_eq!(
        glob_files(root.join("**/profiles/*.toml").as_str()).unwrap(),
        vec![
            root.join("profiles/team/profiles/a.toml")
                .into_std_path_buf(),
            root.join("profiles/z.toml").into_std_path_buf(),
        ]
    );
}

#[test]
fn test_glob_files_matching_nothing_is_empty() {
    let tmp = tempdir().unwrap();

    assert_eq!(
        glob_files(tmp.path().join("*.toml").as_str()).unwrap(),
        Vec::<PathBuf>::new()
    );
}

#[test]
fn test_find_files_in_load_path_expands_a_glob() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(&root.join("ssh/run.toml"), "");
    write_config(&root.join("ssh/copy.toml"), "");
    fs::write(root.join("ssh/notes.md"), "").unwrap();

    assert_eq!(
        find_files_in_load_path(&"ssh/*.toml", &root).unwrap(),
        vec![
            root.join("ssh/copy.toml").into_std_path_buf(),
            root.join("ssh/run.toml").into_std_path_buf(),
        ]
    );
}

/// A segment without a glob pattern still infers the extension.
#[test]
fn test_find_files_in_load_path_resolves_a_plain_segment() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(&root.join("ssh/run.toml"), "");

    assert_eq!(find_files_in_load_path(&"ssh/run", &root).unwrap(), vec![
        root.join("ssh/run.toml").into_std_path_buf()
    ]);
}

#[test]
fn test_find_files_in_load_path_matches_the_load_path_literally() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("[cfg]");

    write_config(&root.join("ssh/run.toml"), "");

    assert_eq!(
        find_files_in_load_path(&"ssh/*.toml", &root).unwrap(),
        vec![root.join("ssh/run.toml").into_std_path_buf()]
    );
}

#[test]
fn test_find_files_in_load_path_ignores_a_rooted_glob() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(&root.join("ssh/run.toml"), "");

    assert_eq!(
        find_files_in_load_path(&root.join("ssh/*.toml"), &root).unwrap(),
        Vec::<PathBuf>::new()
    );
}

/// YAML merge keys (`<<: *anchor`) copy the anchored mapping's entries into the
/// merging mapping, with the merging mapping's own keys taking precedence.
#[test]
fn test_load_partial_at_path_yaml_merge_key() {
    let yaml = indoc::indoc! {"
        providers:
          llm:
            deepseek: &shared
              api_key_env: SHARED_KEY
              base_url: https://shared.example.com
            google:
              <<: *shared
              base_url: https://google.example.com
    "};

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(&root.join("config.yaml"), yaml);

    let partial = load_partial_at_path(root.join("config.yaml"), &mut vec![])
        .unwrap()
        .unwrap();
    let json = serde_json::to_value(&partial).unwrap();

    assert_eq!(
        json.pointer("/providers/llm/deepseek"),
        Some(&json!({
            "api_key_env": "SHARED_KEY",
            "base_url": "https://shared.example.com",
        }))
    );
    assert_eq!(
        json.pointer("/providers/llm/google"),
        Some(&json!({
            "api_key_env": "SHARED_KEY",
            "base_url": "https://google.example.com",
        }))
    );
}

/// An empty YAML file is an empty configuration, as it is for TOML and JSON.
#[test]
fn test_load_partial_at_path_empty_yaml() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(&root.join("config.yaml"), "");

    let partial = load_partial_at_path(root.join("config.yaml"), &mut vec![])
        .unwrap()
        .unwrap();

    assert_eq!(partial, PartialAppConfig::empty());
}

/// A type error in a YAML file names the file and the offending key.
#[test]
fn test_load_partial_at_path_yaml_type_error() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("config.yaml"),
        indoc::indoc!(
            "
                providers:
                  llm:
                    google:
                      base_url: [1, 2]
            "
        ),
    );

    let error = load_partial_at_path(root.join("config.yaml"), &mut vec![]).unwrap_err();
    let Error::Schematic(schematic::ConfigError::Parser { location, error }) = error else {
        panic!("expected a parser error, got {error:?}");
    };

    assert_eq!(location, root.join("config.yaml").as_str());
    assert_eq!(error.message, "expected string scalar at line 4, column 17");
    assert_eq!(error.path, "providers.llm.google.base_url");
}

#[test]
fn test_load_partial_at_path_self_extending_cycle() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("config.toml"),
        indoc::indoc!(
            r#"
                extends = ["config.toml"]
            "#
        ),
    );

    let err = load_partial_at_path(root.join("config.toml"), &mut vec![]).unwrap_err();
    assert_matches!(err, Error::ExtendsCycle { chain } if chain.len() == 2);
}

#[test]
fn test_load_partial_at_path_two_node_cycle() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("a.toml"),
        indoc::indoc!(
            r#"
                extends = ["b.toml"]
            "#
        ),
    );
    write_config(
        &root.join("b.toml"),
        indoc::indoc!(
            r#"
                extends = ["a.toml"]
            "#
        ),
    );

    let err = load_partial_at_path(root.join("a.toml"), &mut vec![]).unwrap_err();
    assert_matches!(err, Error::ExtendsCycle { chain } if chain.len() == 3);
}

#[test]
fn test_load_partial_at_path_depth_cap() {
    // Four-file linear chain a -> b -> c -> d. With max_depth = 3, pushing the
    // 4th file (d) exceeds the cap and must return `ExtendsDepthExceeded`.
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("a.toml"),
        indoc::indoc!(
            r#"
                extends = ["b.toml"]
            "#
        ),
    );
    write_config(
        &root.join("b.toml"),
        indoc::indoc!(
            r#"
                extends = ["c.toml"]
            "#
        ),
    );
    write_config(
        &root.join("c.toml"),
        indoc::indoc!(
            r#"
                extends = ["d.toml"]
            "#
        ),
    );
    write_config(&root.join("d.toml"), "");

    let err = load_partial_at_path_with_max_depth(root.join("a.toml"), 3, &mut vec![]).unwrap_err();
    assert_matches!(
        err,
        Error::ExtendsDepthExceeded { limit: 3, chain } if chain.len() == 4
    );

    // With the cap raised to 4, the same chain loads cleanly.
    load_partial_at_path_with_max_depth(root.join("a.toml"), 4, &mut vec![]).unwrap();
}

#[test]
fn test_load_partial_at_path_diamond_is_not_a_cycle() {
    // a -> b -> d
    // a -> c -> d
    //
    // `d` appears twice in the overall load graph but never re-enters the
    // ancestor chain, so this must succeed.
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("a.toml"),
        indoc::indoc!(
            r#"
                extends = ["b.toml", "c.toml"]
            "#
        ),
    );
    write_config(
        &root.join("b.toml"),
        indoc::indoc!(
            r#"
                extends = ["d.toml"]
            "#
        ),
    );
    write_config(
        &root.join("c.toml"),
        indoc::indoc!(
            r#"
                extends = ["d.toml"]
            "#
        ),
    );
    write_config(&root.join("d.toml"), "assistant.system_prompt = \"d\"");

    let partial = load_partial_at_path(root.join("a.toml"), &mut vec![])
        .unwrap()
        .unwrap();
    assert_eq!(partial.assistant.system_prompt.as_deref(), Some("d"));
}

#[test]
fn test_load_loader_directives_reads_own_section() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("entry.toml"),
        indoc::indoc!(
            r#"
                [loader]
                reset = "none"
            "#
        ),
    );

    let loader = load_loader_directives(root.join("entry.toml")).unwrap();
    assert_eq!(loader.reset, Some(crate::loader::LoaderReset::None));

    write_config(&root.join("plain.toml"), "assistant.system_prompt = \"p\"");
    let loader = load_loader_directives(root.join("plain.toml")).unwrap();
    assert_eq!(loader.reset, None);
}

#[test]
fn test_load_loader_directives_ignores_extends() {
    // The read is shallow: `[loader]` in a file reached through `extends`
    // must not affect the declaring entry ([RFD 038]).
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("entry.toml"),
        indoc::indoc!(
            r#"
                extends = ["fragment.toml"]
            "#
        ),
    );
    write_config(
        &root.join("fragment.toml"),
        indoc::indoc!(
            r#"
                [loader]
                reset = "none"
            "#
        ),
    );

    let loader = load_loader_directives(root.join("entry.toml")).unwrap();
    assert_eq!(loader.reset, None);

    // The full load, by contrast, merges the fragment's section into the
    // resolved partial; the pipeline strips it after reading directives.
    let partial = load_partial_at_path(root.join("entry.toml"), &mut vec![])
        .unwrap()
        .unwrap();
    assert_eq!(partial.loader.reset, Some(crate::loader::LoaderReset::None));
}

#[test]
fn test_load_partial_at_path_diamond_applies_shared_file_once() {
    // a -> b -> d
    // a -> c -> d
    //
    // `d` appends to the system prompt. Reaching it through both branches must
    // apply the append once: a shared dependency is a diamond, not two
    // separate contributions.
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(&root.join("a.toml"), r#"extends = ["b.toml", "c.toml"]"#);
    write_config(&root.join("b.toml"), r#"extends = ["d.toml"]"#);
    write_config(&root.join("c.toml"), r#"extends = ["d.toml"]"#);
    write_config(
        &root.join("d.toml"),
        indoc::indoc!(
            r#"
                [assistant.system_prompt]
                strategy = "append"
                separator = "space"
                value = "d"
            "#
        ),
    );

    let partial = load_partial_at_path(root.join("a.toml"), &mut vec![])
        .unwrap()
        .unwrap();
    assert_eq!(partial.assistant.system_prompt.as_deref(), Some("d"));
}

/// An `extends` tree preserves the replace semantics of MCP `arguments`: a base
/// file's plain list replaces lower layers even after an extending file appends
/// to it.
#[test]
fn an_extends_tree_keeps_its_replacing_arguments_when_layered() {
    use crate::providers::mcp::{PartialMcpProviderConfig, PartialStdioConfig};

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("bookworm.toml"),
        indoc::indoc!(
            r#"
                [providers.mcp.bookworm]
                type = "stdio"
                command = "bookworm"
                arguments = ["mcp"]
            "#
        ),
    );
    write_config(
        &root.join("verbose.toml"),
        indoc::indoc!(
            r#"
                extends = ["bookworm.toml"]

                [providers.mcp.bookworm]
                type = "stdio"
                arguments = { value = ["--verbose"], strategy = "append" }
            "#
        ),
    );

    let tree = load_partial_at_path(root.join("verbose.toml"), &mut vec![])
        .unwrap()
        .unwrap();
    let mut workspace: PartialAppConfig = toml::from_str(indoc::indoc!(
        r#"
            [providers.mcp.bookworm]
            type = "stdio"
            command = "sh"
            arguments = ["-c", "exec bookworm mcp"]
        "#
    ))
    .unwrap();
    workspace.merge(&(), tree).unwrap();

    let PartialMcpProviderConfig::Stdio(PartialStdioConfig { arguments, .. }) =
        &workspace.providers.mcp["bookworm"]
    else {
        panic!("bookworm is a stdio server");
    };
    assert_eq!(
        arguments.as_deref(),
        Some(&vec!["mcp".to_owned(), "--verbose".to_owned()])
    );
}

#[test]
fn test_load_partial_at_path_diamond_keeps_shared_file_last() {
    // a -> b -> d
    // a -> c -> d
    //
    // `b` and `d` both set the same replace-merged field. Collapsing `d`'s two
    // visits to the last one keeps `d` after `b`, so `d` wins — which is the
    // same winner the uncollapsed graph produced (`[d, b, d, c, a]`), because
    // the repeat visit already clobbered `b`.
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(&root.join("a.toml"), r#"extends = ["b.toml", "c.toml"]"#);
    write_config(
        &root.join("b.toml"),
        indoc::indoc!(
            r#"
                extends = ["d.toml"]
                assistant.name = "b"
            "#
        ),
    );
    write_config(&root.join("c.toml"), r#"extends = ["d.toml"]"#);
    write_config(&root.join("d.toml"), r#"assistant.name = "d""#);

    let partial = load_partial_at_path(root.join("a.toml"), &mut vec![])
        .unwrap()
        .unwrap();
    assert_eq!(partial.assistant.name.as_deref(), Some("d"));
}

#[test]
fn test_load_partial_at_path_repeat_visit_keeps_last_position() {
    // a -> b -> d
    // a -> d
    //
    // `a` declares `extends = ["b.toml", "d.toml"]`, so `d` overrides `b`.
    // Collapsing the repeat visit must not move `d` ahead of `b` and flip that
    // precedence.
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(&root.join("a.toml"), r#"extends = ["b.toml", "d.toml"]"#);
    write_config(
        &root.join("b.toml"),
        indoc::indoc!(
            r#"
                extends = ["d.toml"]
                assistant.name = "b"
            "#
        ),
    );
    write_config(&root.join("d.toml"), r#"assistant.name = "d""#);

    let partial = load_partial_at_path(root.join("a.toml"), &mut vec![])
        .unwrap()
        .unwrap();
    assert_eq!(partial.assistant.name.as_deref(), Some("d"));
}

/// The `config_load_paths` entries of a loaded partial, as strings.
fn load_paths(partial: &PartialAppConfig) -> Vec<&str> {
    partial
        .config_load_paths
        .iter()
        .flat_map(|paths| paths.iter())
        .map(|p| p.as_str())
        .collect()
}

#[test]
fn test_load_partial_at_path_dedups_load_paths_across_files() {
    // Two files naming the same search directory contribute it once. This is
    // the path the merge strategy actually runs on: `merge_setting` only
    // invokes it when both layers supply a value.
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("a.toml"),
        indoc::indoc!(
            r#"
                extends = ["b.toml"]
                config_load_paths = ["shared", "a-only"]
            "#
        ),
    );
    write_config(
        &root.join("b.toml"),
        r#"config_load_paths = ["shared", "b-only"]"#,
    );

    let partial = load_partial_at_path(root.join("a.toml"), &mut vec![])
        .unwrap()
        .unwrap();

    assert_eq!(load_paths(&partial), ["shared", "b-only", "a-only"]);
}

#[test]
fn test_shared_extends_file_across_config_layers_applies_once() {
    // The workspace config and a `--cfg <name>` argument are separate `extends`
    // graphs, each reduced to one entry per file on its own. A knowledge file
    // both graphs extend is loaded once per graph, so nothing but the
    // value-level dedup keeps its contribution from landing twice.
    //
    // `web.toml` is reached from the workspace config through
    // `personas/default.toml`, and again from `personas/dev.toml` as if by
    // `--cfg dev`.
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    write_config(
        &root.join("skill/web.toml"),
        indoc::indoc!(
            r#"
                [[assistant.system_prompt_sections]]
                tag = "web_skill"
                content = "Use the web tools."

                [[assistant.instructions]]
                title = "Tool Usage"
                items = ["Use the web tools."]

                [assistant.system_prompt]
                strategy = "append"
                separator = "paragraph"
                value = "You can browse the web."
            "#
        ),
    );
    write_config(
        &root.join("skill/coding.toml"),
        indoc::indoc!(
            r#"
                [assistant.system_prompt]
                strategy = "append"
                separator = "line"
                value = "You can write code."
            "#
        ),
    );
    write_config(
        &root.join("personas/default.toml"),
        r#"extends = ["../skill/web.toml", "../skill/coding.toml"]"#,
    );
    write_config(
        &root.join("personas/dev.toml"),
        r#"extends = ["../skill/web.toml"]"#,
    );
    write_config(
        &root.join("config.toml"),
        indoc::indoc!(
            r#"
                extends = ["personas/default.toml"]
                assistant.model.id = "anthropic/claude-sonnet-4"
            "#
        ),
    );

    let base = load_partial_at_path(root.join("config.toml"), &mut vec![])
        .unwrap()
        .unwrap();
    let dev = load_partial_at_path(root.join("personas/dev.toml"), &mut vec![])
        .unwrap()
        .unwrap();
    let merged = crate::fs::load_partial(base, dev).unwrap();

    let sections: Vec<_> = merged
        .assistant
        .system_prompt_sections
        .iter()
        .map(|s| s.tag.as_deref())
        .collect();
    assert_eq!(sections, [Some("web_skill")]);

    let instructions: Vec<_> = merged
        .assistant
        .instructions
        .iter()
        .map(|i| i.title.as_deref())
        .collect();
    assert_eq!(instructions, [Some("Tool Usage")]);

    // `web.toml`'s block is followed by `coding.toml`'s, joined with the `line`
    // separator that file appends with rather than the `paragraph` one
    // `web.toml` carries. Anchoring the match on the line break rather than on
    // either separator is what recognizes the repeat and skips it.
    assert_eq!(
        merged.assistant.system_prompt.as_deref(),
        Some("You can browse the web.\nYou can write code.")
    );
}

/// A key no field accepts does not fail the load: it is ignored, and reported
/// with the file that wrote it, whether that is the file asked for or one it
/// extends.
#[test]
fn test_load_partial_at_path_reports_unknown_keys_with_their_file() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("config.toml"),
        indoc::indoc!(
            r#"
            extends = ["extra.toml"]

            [assistant]
            name = "kept"
            nmae = "typo"
        "#
        ),
    );
    write_config(
        &root.join("extra.toml"),
        indoc::indoc!(
            r"
            [style.code]
            color = false
            gone = 1
        "
        ),
    );

    let mut unknown = vec![];
    let partial = load_partial_at_path(root.join("config.toml"), &mut unknown)
        .unwrap()
        .unwrap();

    assert_eq!(partial.assistant.name.as_deref(), Some("kept"));
    assert_eq!(partial.style.code.color, Some(false));
    assert_eq!(unknown, [
        unknown_field(
            "style.code.gone",
            Source::File(root.join("extra.toml").into())
        ),
        unknown_field(
            "assistant.nmae",
            Source::File(root.join("config.toml").into())
        ),
    ]);
}

#[test]
fn test_load_partial_at_path_reports_unknown_keys_in_yaml_and_json() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("config.yaml"),
        "assistant:\n  name: kept\n  nmae: typo\n",
    );
    write_config(
        &root.join("other.json"),
        r#"{ "assistant": { "name": "kept", "nmae": "typo" } }"#,
    );

    for file in ["config.yaml", "other.json"] {
        let mut unknown = vec![];
        let partial = load_partial_at_path(root.join(file), &mut unknown)
            .unwrap()
            .unwrap();

        assert_eq!(partial.assistant.name.as_deref(), Some("kept"), "{file}");
        assert_eq!(unknown, [unknown_field(
            "assistant.nmae",
            Source::File(root.join(file).into())
        )]);
    }
}

#[test]
fn test_load_partial_at_path_reports_no_unknown_keys_for_a_known_config() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("config.toml"),
        indoc::indoc!(
            r#"
            [assistant.model.parameters]
            provider_specific = 1

            [conversation.tools.bash]
            run = "ask"
            options = { anything = [1, 2] }

            [[conversation.tools.bash.access.fs]]
            path = "."
            read = true
        "#
        ),
    );

    let mut unknown = vec![];
    load_partial_at_path(root.join("config.toml"), &mut unknown)
        .unwrap()
        .unwrap();

    assert_eq!(unknown, []);
}

/// A tool's access rules, and the wrapper stating how a rule list merges, read
/// a key they do not know like any other type: the load succeeds, and the key
/// is reported.
#[test]
fn test_load_partial_at_path_reports_unknown_keys_in_access_rules() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("config.toml"),
        indoc::indoc!(
            r#"
            [[conversation.tools.bash.access.fs]]
            path = "."
            raed = true

            [conversation.tools.cargo.access.fs]
            value = []
            strategy = "replace"
            dedpu = true
        "#
        ),
    );

    let mut unknown = vec![];
    let partial = load_partial_at_path(root.join("config.toml"), &mut unknown)
        .unwrap()
        .unwrap();

    let source = || Source::File(root.join("config.toml").into());
    assert_eq!(unknown, [
        unknown_field("conversation.tools.bash.access.fs.0.raed", source()),
        unknown_field("conversation.tools.cargo.access.fs.dedpu", source()),
    ]);
    assert_eq!(
        serde_json::to_value(&partial.conversation.tools)
            .unwrap()
            .pointer("/bash/access/fs"),
        Some(&json!([{ "path": "." }]))
    );
}

#[test]
#[serial(env_vars)]
fn test_load_envs_reports_a_variable_naming_an_unknown_key() {
    let _known = EnvVarGuard::set("JP_CFG_ASSISTANT_NAME", "kept");
    let _unknown = EnvVarGuard::set("JP_CFG_ASSISTANT_NMAE", "typo");
    let _nested = EnvVarGuard::set("JP_CFG_STYLE_CODE", r#":{"color":false,"gone":1}"#);

    let mut unknown = vec![];
    let partial = load_envs(PartialAppConfig::empty(), &mut unknown).unwrap();

    assert_eq!(partial.assistant.name.as_deref(), Some("kept"));
    assert_eq!(partial.style.code.color, Some(false));
    assert_eq!(unknown, [
        unknown_field(
            "assistant.nmae",
            Source::Env("JP_CFG_ASSISTANT_NMAE".to_owned())
        ),
        unknown_field(
            "style.code.gone",
            Source::Env("JP_CFG_STYLE_CODE".to_owned())
        ),
    ]);
}

#[test]
fn test_load_partial_at_path_keeps_repeats_from_a_single_file() {
    // One file, so nothing is combined and the list is stored as written.
    // Repeats inside a single source are the author's own data, the same rule
    // `replace` follows on `MergeableVec`; the resolved list is searched in
    // order and stops at the first match, so a repeat changes no outcome.
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_config(
        &root.join("a.toml"),
        r#"config_load_paths = ["dupe", "dupe"]"#,
    );

    let partial = load_partial_at_path(root.join("a.toml"), &mut vec![])
        .unwrap()
        .unwrap();

    assert_eq!(load_paths(&partial), ["dupe", "dupe"]);
}
