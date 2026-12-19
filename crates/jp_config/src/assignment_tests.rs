use assert_matches::assert_matches;
use relative_path::RelativePathBuf;
use serde_json::json;

use super::*;
use crate::{
    AppConfig, PartialAppConfig,
    conversation::tool::PartialToolConfig,
    plugins::command::{PartialCommandPluginConfig, RunPolicy},
    types::{
        json_value::JsonValue,
        map::{MergedMap, MergedMapStrategy},
        vec::{MergedVec, MergedVecStrategy},
    },
};

/// Assign `key` with `value` as `--cfg` writes it, returning the path of each
/// key no field accepted.
fn assign_recording(
    target: &mut PartialAppConfig,
    key: &str,
    value: &str,
) -> Result<Vec<String>, BoxedError> {
    let mut unknown = UnknownKeys::default();
    target.assign(
        KvAssignment::try_from_cli(key, value).unwrap(),
        &mut unknown,
    )?;

    Ok(unknown.into_iter().map(|key| key.path.join(".")).collect())
}

/// Assign `key` with `value` as the variable `JP_CFG_<KEY>` writes it,
/// returning the keys no field accepted.
fn assign_recording_env(key: &str, value: &str) -> Vec<UnknownKey> {
    let mut unknown = UnknownKeys::default();
    PartialAppConfig::empty()
        .assign(
            KvAssignment::try_from_env(key, value).unwrap(),
            &mut unknown,
        )
        .unwrap();

    unknown.as_slice().to_vec()
}

fn unknown_key(path: &[&str], unsplit_tail: bool) -> UnknownKey {
    UnknownKey {
        path: path.iter().map(|segment| (*segment).to_owned()).collect(),
        unsplit_tail,
    }
}

#[test]
fn assign_records_an_assignment_whose_own_key_is_unknown() {
    let mut partial = PartialAppConfig::empty();

    let unknown = assign_recording(&mut partial, "assistant.nmae", "typo").unwrap();

    assert_eq!(unknown, ["assistant.nmae"]);
    assert_eq!(partial, PartialAppConfig::empty());
}

/// A key no field accepts sets nothing, so it leaves an absent block absent:
/// creating it would hand the build an empty block, and report what that block
/// is missing instead of the typo.
#[test]
fn an_unknown_key_leaves_an_absent_block_absent() {
    let mut partial = PartialAppConfig::empty();

    let unknown =
        assign_recording(&mut partial, "conversation.title.generate.model.nmae", "x").unwrap();

    assert_eq!(unknown, ["conversation.title.generate.model.nmae"]);
    assert_eq!(partial.conversation.title.generate.model, None);
}

/// A key a field does accept still creates the absent block holding it.
#[test]
fn a_known_key_creates_the_absent_block_holding_it() {
    let mut partial = PartialAppConfig::empty();

    let unknown = assign_recording(
        &mut partial,
        "conversation.title.generate.model.id",
        "anthropic/claude",
    )
    .unwrap();

    assert_eq!(unknown, Vec::<String>::new());
    assert!(partial.conversation.title.generate.model.is_some());
}

/// The first segment no field accepts is the unknown key: what follows it names
/// keys inside it, the way a table under an unknown key does in a file.
#[test]
fn assign_records_a_key_up_to_its_first_unknown_segment() {
    let mut partial = PartialAppConfig::empty();

    let unknown = assign_recording(&mut partial, "assistant.nmae.first.last", "typo").unwrap();

    assert_eq!(unknown, ["assistant.nmae"]);
}

#[test]
fn assign_records_nothing_for_a_known_key() {
    let mut partial = PartialAppConfig::empty();

    let unknown = assign_recording(&mut partial, "assistant.name", "kept").unwrap();

    assert_eq!(unknown, Vec::<String>::new());
    assert_eq!(partial.assistant.name.as_deref(), Some("kept"));
}

/// Every unknown key in an object is recorded, at whatever depth, and the keys
/// around them are assigned.
#[test]
fn assign_records_each_unknown_key_of_a_json_object() {
    let mut partial = PartialAppConfig::empty();

    let unknown = assign_recording(
        &mut partial,
        "assistant:",
        r#"{"nmae": "typo", "name": "kept", "model": {"bogus": 1}}"#,
    )
    .unwrap();

    assert_eq!(unknown, ["assistant.nmae", "assistant.model.bogus"]);
    assert_eq!(partial.assistant.name.as_deref(), Some("kept"));
}

/// A table deserialized whole never reaches a key-value arm, so its unknown key
/// is found by walking the table against the schema of its type.
#[test]
fn assign_records_an_unknown_key_of_a_table_deserialized_whole() {
    let mut partial = PartialAppConfig::empty();

    let unknown = assign_recording(
        &mut partial,
        "assistant.model.id:",
        r#"{"provider": "anthropic", "name": "claude", "bogus": 1}"#,
    )
    .unwrap();

    assert_eq!(unknown, ["assistant.model.id.bogus"]);
    assert_eq!(
        serde_json::to_value(&partial.assistant.model.id).unwrap(),
        json!({ "provider": "anthropic", "name": "claude" })
    );
}

/// A list item's index is a segment of the path, as it is for a key found in a
/// file.
#[test]
fn assign_records_an_unknown_key_of_a_list_item_with_its_index() {
    let mut partial = PartialAppConfig::empty();

    let whole = assign_recording(
        &mut partial,
        "conversation.compaction.rules:",
        r#"[{"keep_last": 1}, {"keep_last": 2, "bogus": true}]"#,
    )
    .unwrap();
    let indexed = assign_recording(
        &mut partial,
        "conversation.compaction.rules.0:",
        r#"{"bogus": true}"#,
    )
    .unwrap();
    let dotted = assign_recording(
        &mut partial,
        "conversation.compaction.rules.1.bogus",
        "true",
    )
    .unwrap();

    assert_eq!(whole, ["conversation.compaction.rules.1.bogus"]);
    assert_eq!(indexed, ["conversation.compaction.rules.0.bogus"]);
    assert_eq!(dotted, ["conversation.compaction.rules.1.bogus"]);
    assert_eq!(
        serde_json::to_value(&partial.conversation.compaction.rules).unwrap(),
        json!([{ "keep_last": "1" }, { "keep_last": "2" }])
    );
}

/// The keys beside an unknown one are assigned once.
#[test]
fn assign_applies_the_rest_of_a_merge_beside_an_unknown_key() {
    let mut partial = PartialAppConfig::empty();
    assign_recording(&mut partial, "editor.envs", "FIRST").unwrap();

    let unknown = assign_recording(
        &mut partial,
        "editor:+",
        r#"{"envs": ["SECOND"], "bogus": 1}"#,
    )
    .unwrap();

    assert_eq!(unknown, ["editor.bogus"]);
    assert_eq!(
        partial.editor.envs.as_deref().cloned(),
        Some(vec!["FIRST".to_owned(), "SECOND".to_owned()])
    );
}

/// A key no field accepts is skipped where it sits, so the table holding it
/// still comes to exist, exactly as it does when a file writes the same key.
#[test]
fn assign_creates_the_table_holding_an_unknown_key_as_a_file_does() {
    let mut assigned = PartialAppConfig::empty();
    let unknown = assign_recording(&mut assigned, "conversation.tools.bash.bogus", "1").unwrap();

    let loaded: PartialAppConfig =
        toml::from_str("[conversation.tools.bash]\nbogus = 1\n").unwrap();

    assert_eq!(unknown, ["conversation.tools.bash.bogus"]);
    assert_eq!(
        assigned.conversation.tools.tools.get("bash"),
        Some(&PartialToolConfig::default())
    );
    assert_eq!(
        assigned.conversation.tools.tools.get("bash"),
        loaded.conversation.tools.tools.get("bash")
    );
}

/// A tool's settings, its access rules, and a compaction policy table record an
/// unknown key like any other type: what becomes of it is the caller's to
/// decide.
#[test]
fn assign_records_an_unknown_key_in_tool_settings_and_policy_tables() {
    for (key, value, expected) in [
        (
            "conversation.tools.bash.rnu",
            "ask",
            "conversation.tools.bash.rnu",
        ),
        (
            "conversation.tools.*.rnu",
            "ask",
            "conversation.tools.*.rnu",
        ),
        (
            "conversation.tools.bash.enable:",
            r#"{"state": true, "alow_toggle": "never"}"#,
            "conversation.tools.bash.enable.alow_toggle",
        ),
        (
            "conversation.tools.bash.access.fs:",
            r#"[{"path": "src", "read": true}, {"path": ".", "raed": true}]"#,
            "conversation.tools.bash.access.fs.1.raed",
        ),
        (
            "conversation.compaction.rules:",
            r#"[{"tool_calls": {"policy": "strip-responses", "oer": "1MB"}}]"#,
            "conversation.compaction.rules.0.tool_calls.oer",
        ),
    ] {
        let mut partial = PartialAppConfig::empty();

        let unknown = assign_recording(&mut partial, key, value).unwrap();

        assert_eq!(unknown, [expected]);
    }
}

/// An access rule beside a misspelled one is still assigned, and so is the rest
/// of the misspelled rule.
#[test]
fn assign_keeps_the_known_keys_of_an_access_rule_with_an_unknown_one() {
    let mut partial = PartialAppConfig::empty();

    assign_recording(
        &mut partial,
        "conversation.tools.bash.access.fs:",
        r#"[{"path": "src", "read": true}, {"path": ".", "raed": true}]"#,
    )
    .unwrap();

    assert_eq!(
        serde_json::to_value(&partial.conversation.tools).unwrap(),
        json!({ "bash": { "access": { "fs": [
            { "path": "src", "read": true },
            { "path": "." },
        ] } } })
    );
}

#[test]
fn assign_fails_on_an_invalid_value() {
    let mut partial = PartialAppConfig::empty();

    let error = assign_recording(
        &mut partial,
        "assistant:",
        r#"{"name": "kept", "request": {"max_retries": "many"}}"#,
    )
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "assistant.request.max_retries: type error"
    );
}

/// An environment variable's key splits where a field name ends a segment.
/// Past the last one that does, the rest of the key is one segment, marked as
/// possibly spanning several.
#[test]
fn assign_records_the_unsplit_tail_of_an_environment_key() {
    assert_eq!(assign_recording_env("assistant_nmae", "typo"), [
        unknown_key(&["assistant", "nmae"], false)
    ]);
    assert_eq!(
        assign_recording_env("assistant_model_nmae_deeper", "typo"),
        [unknown_key(&["assistant", "model", "nmae_deeper"], true)]
    );
    assert_eq!(assign_recording_env("style_gone_deeper", "typo"), [
        unknown_key(&["style", "gone_deeper"], true)
    ]);
}

/// A map entry's name is a segment the assignment consumed, so a key inside the
/// entry is recorded below it.
#[test]
fn assign_records_an_environment_key_inside_a_map_entry() {
    assert_eq!(assign_recording_env("plugins_command_serve_rnu", "deny"), [
        unknown_key(&["plugins", "command", "serve", "rnu"], false)
    ]);
}

/// A key inside a JSON value is spelled out in full, so it is never an unsplit
/// tail.
#[test]
fn assign_records_an_unknown_key_of_an_environment_json_value() {
    assert_eq!(
        assign_recording_env("style_code", r#":{"color": false, "gone": 1}"#),
        [unknown_key(&["style", "code", "gone"], false)]
    );
}

#[test]
fn assign_strict_fails_naming_the_first_unknown_key() {
    let mut partial = PartialAppConfig::empty();

    let error = partial
        .assign_strict(
            KvAssignment::try_from_cli(
                "assistant:",
                r#"{"name": "kept", "nmae": "typo", "model": {"bogus": 1}}"#,
            )
            .unwrap(),
        )
        .unwrap_err();

    assert_eq!(error.to_string(), "assistant.nmae: unknown key");
    // The keys beside the unknown one were assigned before it was reported.
    assert_eq!(partial.assistant.name.as_deref(), Some("kept"));
}

/// Assign the first of a few generic values `--cfg` accepts for `path` to an
/// empty config, returning the value and the result.
fn assigned_from_cli(path: &str) -> Option<(&'static str, PartialAppConfig)> {
    [
        "1", "true", "x", "[]", "{}", "off", "source", "bold", "line", "1s",
    ]
    .into_iter()
    .find_map(|value| {
        let kv = KvAssignment::try_from_cli(path, value).ok()?;
        let mut partial = PartialAppConfig::empty();
        partial.assign_strict(kv).ok()?;
        Some((value, partial))
    })
}

/// Every key is assigned the same from its environment variable as from
/// `--cfg`.
///
/// An environment variable separates the segments of a key with `_`, which also
/// occurs inside segment names, so a section that matches a segment by prefix
/// can claim a key meant for a sibling whose name extends it: `heading` taking
/// `heading_marker_h2_text`.
/// Each key is given the first of a few generic values `--cfg` accepts for it,
/// in both spellings, and the two results must agree.
#[test]
fn every_key_is_assigned_the_same_from_the_environment_and_the_command_line() {
    let mut misrouted = Vec::new();
    let mut untried = Vec::new();

    for path in AppConfig::fields() {
        let Some((value, expected)) = assigned_from_cli(&path) else {
            untried.push(path);
            continue;
        };

        let mut actual = PartialAppConfig::empty();
        let assigned = KvAssignment::try_from_env(path.replace('.', "_"), value)
            .is_ok_and(|kv| actual.assign_strict(kv).is_ok());

        if !assigned || actual != expected {
            misrouted.push(path);
        }
    }

    assert!(
        misrouted.is_empty(),
        "these keys are assigned differently from the environment: {misrouted:#?}"
    );

    // Reported rather than asserted on: a key that takes none of the generic
    // values cannot be compared this way.
    eprintln!(
        "{} of {} keys took none of the generic values: {untried:#?}",
        untried.len(),
        AppConfig::fields().len(),
    );
}

#[test]
#[expect(clippy::too_many_lines)]
fn test_kv_assignment_from_str() {
    let cases = vec![
        ("foo=bar", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("bar".to_owned()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo+=bar", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("bar".to_owned()),
            strategy: Strategy::Merge,
            source: KeySource::Written,
        }),
        ("foo.bar=baz", KvAssignment {
            key: KvKey {
                path: "foo.bar".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo.bar".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("baz".to_owned()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo.bar+=baz", KvAssignment {
            key: KvKey {
                path: "foo.bar".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo.bar".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("baz".to_owned()),
            strategy: Strategy::Merge,
            source: KeySource::Written,
        }),
        ("foo.bar.1=qux", KvAssignment {
            key: KvKey {
                path: "foo.bar.1".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo.bar.1".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("qux".to_owned()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo.bar.1+=qux", KvAssignment {
            key: KvKey {
                path: "foo.bar.1".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo.bar.1".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("qux".to_owned()),
            strategy: Strategy::Merge,
            source: KeySource::Written,
        }),
        ("foo:=true", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::Json(true.into()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo:=42", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::Json(42.into()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        (r#"foo+:=["bar"]"#, KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::Json(vec!["bar".to_owned()].into()),
            strategy: Strategy::Merge,
            source: KeySource::Written,
        }),
    ];

    for (s, expected) in cases {
        let actual = KvAssignment::from_str(s).unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn test_kv_key_trim_prefix() {
    let mut key = KvKey {
        delim: KeyDelim::Dot,
        path: String::new(),
        full_path: String::new(),
        consumed: vec![],
    };

    key.delim = KeyDelim::Dot;
    key.path = "foobar.baz".to_owned();
    assert!(key.trim_prefix("foobar"));
    assert_eq!(key.path, "baz");

    key.path = "foobar.baz".to_owned();
    assert!(!key.trim_prefix("foo"));
    assert_eq!(key.path, "foobar.baz");

    key.path = "foobar".to_owned();
    assert!(key.trim_prefix("foobar"));
    assert_eq!(key.path, "");
    //
    key.path = "foobar".to_owned();
    assert!(!key.trim_prefix("foo"));
    assert_eq!(key.path, "foobar");
}

#[test]
fn test_kv_assignment_try_from_cli_env() {
    let cases = vec![
        ("foo", "", "bar", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("bar".to_owned()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo", "+", "bar", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("bar".to_owned()),
            strategy: Strategy::Merge,
            source: KeySource::Written,
        }),
        ("foo.bar", "", "baz", KvAssignment {
            key: KvKey {
                path: "foo.bar".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo.bar".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("baz".to_owned()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo.bar", "+", "baz", KvAssignment {
            key: KvKey {
                path: "foo.bar".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo.bar".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("baz".to_owned()),
            strategy: Strategy::Merge,
            source: KeySource::Written,
        }),
        ("foo.bar.1", "", "qux", KvAssignment {
            key: KvKey {
                path: "foo.bar.1".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo.bar.1".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("qux".to_owned()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo.bar.1", "+", "qux", KvAssignment {
            key: KvKey {
                path: "foo.bar.1".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo.bar.1".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("qux".to_owned()),
            strategy: Strategy::Merge,
            source: KeySource::Written,
        }),
        ("foo", ":", r#""quux""#, KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::Json("quux".into()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo", "+:", r#"["quux"]"#, KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Dot,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::Json(vec!["quux".to_owned()].into()),
            strategy: Strategy::Merge,
            source: KeySource::Written,
        }),
    ];

    for (k, mods, v, mut expected) in cases {
        for delim in [KeyDelim::Dot, KeyDelim::Underscore] {
            expected.key.delim = delim;
            let actual = match delim {
                KeyDelim::Dot => KvAssignment::try_from_cli(format!("{k}{mods}"), v),
                KeyDelim::Underscore => KvAssignment::try_from_env(k, &format!("{mods}{v}")),
            };

            assert_eq!(actual.unwrap(), expected);
        }
    }
}

#[test]
fn test_kv_assignment_try_from_cli_env_escaped_chars() {
    let cases = vec![
        ("foo=+bar", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Underscore,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("bar".to_owned()),
            strategy: Strategy::Merge,
            source: KeySource::Written,
        }),
        ("foo=\\+bar", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Underscore,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String("+bar".to_owned()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo=\\:bar", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Underscore,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::String(":bar".to_owned()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
        ("foo=:true", KvAssignment {
            key: KvKey {
                path: "foo".to_owned(),
                delim: KeyDelim::Underscore,
                full_path: "foo".to_owned(),
                consumed: vec![],
            },
            value: KvValue::Json(true.into()),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }),
    ];

    for (s, expected) in cases {
        let (k, v) = s.split_once('=').unwrap();
        let actual = KvAssignment::try_from_env(k, v).unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn test_kv_assignment_try_object() {
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Test {
        foo: String,
    }

    impl Schematic for Test {}

    let kv = KvAssignment::try_from_cli(":", r#"{"foo":"bar"}"#).unwrap();
    assert_eq!(
        kv.try_object::<Test>(&mut UnknownKeys::default()).unwrap(),
        Test { foo: "bar".into() }
    );

    let kv = KvAssignment::try_from_cli("foo", r#""bar""#).unwrap();
    assert_matches!(
        kv.try_object::<Test>(&mut UnknownKeys::default()).unwrap_err().error,
        KvAssignmentErrorKind::Type { need, .. } if need == ["object"]
    );
}

#[test]
fn test_kv_assignment_try_object_or_from_str() {
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Test {
        foo: String,
    }

    impl Schematic for Test {}

    impl FromStr for Test {
        type Err = BoxedError;

        fn from_str(s: &str) -> Result<Self, Self::Err> {
            Ok(Self { foo: s.to_owned() })
        }
    }

    let kv = KvAssignment::try_from_cli(":", r#"{"foo":"bar"}"#).unwrap();
    assert_eq!(
        kv.try_object_or_from_str::<Test, _>(&mut UnknownKeys::default())
            .unwrap(),
        Test { foo: "bar".into() }
    );

    let kv = KvAssignment::try_from_cli("foo:", r#""bar""#).unwrap();
    assert_eq!(
        kv.try_object_or_from_str::<Test, _>(&mut UnknownKeys::default())
            .unwrap(),
        Test { foo: "bar".into() }
    );

    let kv = KvAssignment::try_from_cli("foo", "bar").unwrap();
    assert_eq!(
        kv.try_object_or_from_str::<Test, _>(&mut UnknownKeys::default())
            .unwrap(),
        Test { foo: "bar".into() }
    );

    let kv = KvAssignment::try_from_cli("foo:", "42").unwrap();
    assert_matches!(
        kv.try_object_or_from_str::<Test, _>(&mut UnknownKeys::default()).unwrap_err().error,
        KvAssignmentErrorKind::Type { need, .. } if need == ["object", "string"]
    );
}

#[test]
fn test_kv_assignment_try_string() {
    let kv = KvAssignment::try_from_cli("", "bar").unwrap();
    assert_eq!(kv.try_string().unwrap(), "bar");

    let kv = KvAssignment::try_from_cli(":", r#""bar""#).unwrap();
    assert_eq!(kv.try_string().unwrap(), "bar");

    let kv = KvAssignment::try_from_cli(":", "null").unwrap();
    assert_matches!(
        kv.try_string().unwrap_err().error,
        KvAssignmentErrorKind::Type { need, .. } if need == ["string"]
    );
}

#[test]
fn test_kv_assignment_try_bool() {
    let kv = KvAssignment::try_from_cli("", "true").unwrap();
    assert!(kv.try_bool().unwrap());

    let kv = KvAssignment::try_from_cli(":", "true").unwrap();
    assert!(kv.try_bool().unwrap());

    let kv = KvAssignment::try_from_cli("", "false").unwrap();
    assert!(!kv.try_bool().unwrap());

    let kv = KvAssignment::try_from_cli(":", "false").unwrap();
    assert!(!kv.try_bool().unwrap());

    let kv = KvAssignment::try_from_cli("", "bar").unwrap();
    assert_matches!(
        kv.try_bool().unwrap_err().error,
        KvAssignmentErrorKind::ParseBool { .. }
    );

    let kv = KvAssignment::try_from_cli(":", r#"{"foo":"bar"}"#).unwrap();
    assert_matches!(
        kv.try_bool().unwrap_err().error,
        KvAssignmentErrorKind::Type { need, .. } if need == ["bool", "string"]
    );
}

#[test]
fn test_kv_assignment_try_bool_or_from_str() {
    // A type that accepts both bools and a string variant.
    #[derive(Debug, PartialEq)]
    enum Mode {
        Yes,
        No,
        Maybe,
    }

    impl From<bool> for Mode {
        fn from(v: bool) -> Self {
            if v { Self::Yes } else { Self::No }
        }
    }

    impl FromStr for Mode {
        type Err = String;

        fn from_str(s: &str) -> Result<Self, Self::Err> {
            match s {
                "true" | "yes" => Ok(Self::Yes),
                "false" | "no" => Ok(Self::No),
                "maybe" => Ok(Self::Maybe),
                _ => Err(format!("invalid: {s}")),
            }
        }
    }

    // JSON bool → From<bool>
    let kv = KvAssignment::try_from_cli(":", "true").unwrap();
    assert_eq!(kv.try_bool_or_from_str::<Mode, _>().unwrap(), Mode::Yes);

    let kv = KvAssignment::try_from_cli(":", "false").unwrap();
    assert_eq!(kv.try_bool_or_from_str::<Mode, _>().unwrap(), Mode::No);

    // CLI string → FromStr
    let kv = KvAssignment::try_from_cli("", "maybe").unwrap();
    assert_eq!(kv.try_bool_or_from_str::<Mode, _>().unwrap(), Mode::Maybe);

    let kv = KvAssignment::try_from_cli("", "true").unwrap();
    assert_eq!(kv.try_bool_or_from_str::<Mode, _>().unwrap(), Mode::Yes);

    // JSON string → FromStr
    let kv = KvAssignment::try_from_cli(":", r#""maybe""#).unwrap();
    assert_eq!(kv.try_bool_or_from_str::<Mode, _>().unwrap(), Mode::Maybe);

    // Invalid JSON type
    let kv = KvAssignment::try_from_cli(":", "42").unwrap();
    assert_matches!(
        kv.try_bool_or_from_str::<Mode, _>().unwrap_err().error,
        KvAssignmentErrorKind::Type { need, .. } if need == ["bool", "string"]
    );

    // Invalid string value
    let kv = KvAssignment::try_from_cli("", "nope").unwrap();
    assert_matches!(
        kv.try_bool_or_from_str::<Mode, _>().unwrap_err().error,
        KvAssignmentErrorKind::Parse { .. }
    );
}

#[test]
fn test_kv_assignment_try_u32() {
    let kv = KvAssignment::try_from_cli("foo", "42").unwrap();
    assert_eq!(kv.try_u32().unwrap(), 42);

    let kv = KvAssignment::try_from_cli("foo:", "42").unwrap();

    assert_eq!(kv.try_u32().unwrap(), 42);

    let kv = KvAssignment::try_from_cli(":", "true").unwrap();
    assert_matches!(
        kv.try_u32().unwrap_err().error,
        KvAssignmentErrorKind::Type { need, .. } if need == ["number", "string"]
    );

    let kv = KvAssignment::try_from_cli("", "bar").unwrap();
    assert_matches!(
        kv.try_u32().unwrap_err().error,
        KvAssignmentErrorKind::ParseInt { .. }
    );
}

#[test]
#[expect(clippy::too_many_lines)]
fn test_kv_assignment_try_vec_of_nested() {
    #[derive(Debug, schematic::Config)]
    #[expect(dead_code)]
    struct Test {
        one: String,
        two: String,
    }

    impl FromStr for PartialTest {
        type Err = BoxedError;

        fn from_str(s: &str) -> Result<Self, Self::Err> {
            if s == "whoops" {
                return Err(Box::<dyn std::error::Error + Send + Sync>::from("whoops"));
            }

            Ok(Self {
                one: Some(s.to_owned()),
                two: None,
            })
        }
    }

    impl AssignKeyValue for PartialTest {
        fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
            match kv.key_string().as_str() {
                "one" => self.one = Some(kv.try_string()?),
                "two" => self.two = Some(kv.try_string()?),
                _ => return missing_key(&kv, unknown),
            }

            Ok(())
        }
    }

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli("0.one", "bar").unwrap();
    kv.try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap();
    assert_eq!(v[0].one, Some("bar".into()));

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli(":", r#"[{ "one": "1" }, { "two": "2" }]"#).unwrap();
    kv.try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap();
    assert_eq!(v, vec![
        PartialTest {
            one: Some("1".into()),
            two: None
        },
        PartialTest {
            one: None,
            two: Some("2".into()),
        }
    ]);

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli("0:", r#"{ "one": "qux" }"#).unwrap();
    kv.try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap();
    assert_eq!(v[0].one, Some("qux".into()));

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli("0", "quux").unwrap();
    kv.try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap();
    assert_eq!(v[0].one, Some("quux".into()));

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli(":", "[]").unwrap();
    kv.try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap();
    assert_eq!(v, [] as [PartialTest; 0]);

    let mut v = vec![PartialTest {
        one: None,
        two: Some("foo".into()),
    }];
    let kv = KvAssignment::try_from_cli("+", "bar").unwrap();
    kv.try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap();
    assert_eq!(v, vec![
        PartialTest {
            one: None,
            two: Some("foo".into()),
        },
        PartialTest {
            one: Some("bar".into()),
            two: None
        }
    ]);

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli("one", "qux").unwrap();
    let error = kv
        .try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap_err();
    assert_eq!(error.to_string(), "one: type error");

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli("1.one", "qux").unwrap();
    let error = kv
        .try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap_err();
    assert_eq!(error.to_string(), "1.one: unknown index");

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli("0.three", "qux").unwrap();
    let mut unknown = UnknownKeys::default();
    kv.try_vec_of_nested(&mut v, &mut unknown).unwrap();
    assert_eq!(unknown.as_slice(), [unknown_key(&["0", "three"], false)]);
    assert_eq!(v, [PartialTest::default()]);

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli("0:", "true").unwrap();
    let error = kv
        .try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap_err();
    assert_eq!(error.to_string(), "0: type error");

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli("0.one:", "true").unwrap();
    let error = kv
        .try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap_err();
    assert_eq!(error.to_string(), "0.one: type error");

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli("0", "whoops").unwrap();
    let error = kv
        .try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap_err();
    assert_eq!(error.to_string(), "0: parse error");

    let mut v = vec![PartialTest::default()];
    let kv = KvAssignment::try_from_cli(":", "42").unwrap();
    let error = kv
        .try_vec_of_nested(&mut v, &mut UnknownKeys::default())
        .unwrap_err();
    assert_eq!(error.to_string(), ": type error");
}

#[test]
fn test_kv_assignment_try_vec_of_strings() {
    let mut v = vec!["foo".to_owned()];
    let kv = KvAssignment::try_from_cli("", "bar").unwrap();
    kv.try_vec_of_strings(&mut v).unwrap();
    assert_eq!(v, vec!["bar".to_owned()]);

    let mut v: Vec<String> = vec![];
    let kv = KvAssignment::try_from_cli("", "foo,bar").unwrap();
    kv.try_vec_of_strings(&mut v).unwrap();
    assert_eq!(v, vec!["foo".to_owned(), "bar".to_owned()]);

    let mut v = vec!["foo".to_owned()];
    let kv = KvAssignment::try_from_cli("0", "bar").unwrap();
    kv.try_vec_of_strings(&mut v).unwrap();
    assert_eq!(v, vec!["bar".to_owned()]);

    let mut v = vec!["foo".to_owned()];
    let kv = KvAssignment::try_from_cli("2", "bar").unwrap();
    let error = kv.try_vec_of_strings(&mut v).unwrap_err();
    assert_eq!(&error.to_string(), "2: unknown index");
}

/// The comma shorthand belongs to the bare form, where there is no other way to
/// name a list.
/// A JSON string already says what the value is, so it is one element.
#[test]
fn test_kv_assignment_try_vec_of_strings_json_string() {
    let mut v: Vec<String> = vec![];
    let kv = KvAssignment::try_from_cli(":", r#""foo,bar""#).unwrap();
    kv.try_vec_of_strings(&mut v).unwrap();
    assert_eq!(v, vec!["foo,bar".to_owned()]);

    // Nor is it trimmed, or dropped for being empty, the way a bare element is.
    let mut v: Vec<String> = vec![];
    let kv = KvAssignment::try_from_cli(":", r#"" ""#).unwrap();
    kv.try_vec_of_strings(&mut v).unwrap();
    assert_eq!(v, vec![" ".to_owned()]);

    let mut v: Vec<String> = vec![];
    let kv = KvAssignment::try_from_cli(":", r#""""#).unwrap();
    kv.try_vec_of_strings(&mut v).unwrap();
    assert_eq!(v, vec![String::new()]);

    let mut v: Vec<String> = vec![];
    let kv = KvAssignment::try_from_cli("", "").unwrap();
    kv.try_vec_of_strings(&mut v).unwrap();
    assert!(v.is_empty(), "the bare form drops an empty element");
}

#[test]
fn test_assign_to_entry_sets_value() {
    let mut map = IndexMap::<String, JsonValue>::new();
    let kv = KvAssignment::try_from_cli("port", "3000").unwrap();
    kv.assign_to_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();
    assert_eq!(map["port"], JsonValue(json!("3000")));
}

#[test]
fn test_assign_to_entry_nested_key() {
    let mut map = IndexMap::<String, JsonValue>::new();
    let kv = KvAssignment::try_from_cli("web.port", "3000").unwrap();
    kv.assign_to_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();
    assert_eq!(map["web"], JsonValue(json!({"port": "3000"})));
}

#[test]
fn test_assign_to_entry_preserves_existing() {
    let mut map = IndexMap::<String, JsonValue>::new();
    map.insert("host".to_owned(), JsonValue(json!("localhost")));

    let kv = KvAssignment::try_from_cli("port", "3000").unwrap();
    kv.assign_to_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();

    assert_eq!(map["host"], JsonValue(json!("localhost")));
    assert_eq!(map["port"], JsonValue(json!("3000")));
}

#[test]
fn test_assign_to_entry_merges_into_existing() {
    let mut map = IndexMap::<String, JsonValue>::new();
    map.insert("web".to_owned(), JsonValue(json!({"host": "localhost"})));

    let kv = KvAssignment::try_from_cli("web.port", "3000").unwrap();
    kv.assign_to_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();

    assert_eq!(
        map["web"],
        JsonValue(json!({"host": "localhost", "port": "3000"}))
    );
}

#[test]
fn test_assign_to_entry_object_replaces_map() {
    let mut map = IndexMap::<String, JsonValue>::new();
    map.insert("stale".to_owned(), JsonValue(json!("gone")));

    // `foo:={...}` (Set) replaces the whole map.
    let kv = KvAssignment::try_from_cli(":", r#"{"a": "1", "b": "2"}"#).unwrap();
    kv.assign_to_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();

    assert_eq!(map.len(), 2);
    assert_eq!(map["a"], JsonValue(json!("1")));
    assert_eq!(map["b"], JsonValue(json!("2")));
    assert!(!map.contains_key("stale"));
}

#[test]
fn test_assign_to_entry_object_merges_with_plus() {
    let mut map = IndexMap::<String, JsonValue>::new();
    map.insert("kept".to_owned(), JsonValue(json!("value")));

    // `foo:+={...}` (Merge) keeps existing entries.
    let kv = KvAssignment::try_from_cli(":+", r#"{"a": "1"}"#).unwrap();
    kv.assign_to_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();

    assert_eq!(map["kept"], JsonValue(json!("value")));
    assert_eq!(map["a"], JsonValue(json!("1")));
}

#[test]
fn test_assign_to_entry_object_with_nested_values() {
    let mut map = IndexMap::<String, JsonValue>::new();

    let kv = KvAssignment::try_from_cli(":", r#"{"web": {"port": "3000"}}"#).unwrap();
    kv.assign_to_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();

    assert_eq!(map["web"], JsonValue(json!({"port": "3000"})));
}

/// A wrapper naming a strategy states how the map merges, and with `:=` states
/// the map itself.
#[test]
fn mergeable_entry_set_replaces_the_whole_map() {
    let mut map = MergeableMap::<JsonValue>::default();
    map.insert("stale".to_owned(), JsonValue(json!("gone")));

    let kv =
        KvAssignment::try_from_cli(":", r#"{"value":{"a":"1"},"strategy":"replace"}"#).unwrap();
    kv.assign_to_mergeable_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();

    assert_matches!(&map, MergeableMap::Merged(merged) if merged.strategy == Some(MergedMapStrategy::Replace));
    assert_eq!(map["a"], JsonValue(json!("1")));
    assert!(!map.contains_key("stale"), "`:=` states the map outright");
}

/// The same wrapper assigned with `:+=` combines with the entries already
/// there.
///
/// `--cfg` assigns onto the accumulated partial, which holds every entry the
/// config files declared, so replacing here deletes entries the user never
/// named — and the turn then records the deletion.
#[test]
fn mergeable_entry_merge_keeps_the_entries_already_there() {
    let mut map = MergeableMap::<JsonValue>::default();
    map.insert("bookworm".to_owned(), JsonValue(json!("serve")));

    let kv = KvAssignment::try_from_cli(
        ":+",
        r#"{"value":{"kagi":"search"},"strategy":"deep_merge"}"#,
    )
    .unwrap();
    kv.assign_to_mergeable_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();

    assert_eq!(map["bookworm"], JsonValue(json!("serve")));
    assert_eq!(map["kagi"], JsonValue(json!("search")));
}

/// A merge-assigned wrapper combines under the strategy it names.
///
/// `keep` is the one that can be told from every other by its result alone: it
/// is the only strategy under which an entry both maps hold keeps the value it
/// already had.
#[test]
fn mergeable_entry_merge_applies_the_strategy_the_wrapper_names() {
    let mut map = MergeableMap::<JsonValue>::default();
    map.insert("bookworm".to_owned(), JsonValue(json!("serve")));

    let kv = KvAssignment::try_from_cli(
        ":+",
        r#"{"value":{"bookworm":"other","kagi":"search"},"strategy":"keep"}"#,
    )
    .unwrap();
    kv.assign_to_mergeable_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();

    assert_eq!(map["bookworm"], JsonValue(json!("serve")));
    assert_eq!(map["kagi"], JsonValue(json!("search")));
}

/// An entry named `value` needs the sibling `strategy` before the object reads
/// as the wrapper.
#[test]
fn mergeable_entry_value_alone_names_an_entry() {
    let mut map = MergeableMap::<JsonValue>::default();

    let kv = KvAssignment::try_from_cli(":", r#"{"value":"1"}"#).unwrap();
    kv.assign_to_mergeable_entry(&mut map, &mut UnknownKeys::default())
        .unwrap();

    assert_matches!(&map, MergeableMap::Map(_));
    assert_eq!(map["value"], JsonValue(json!("1")));
}

#[test]
fn test_assign_to_entry_scalar_with_empty_key_errors() {
    let mut map = IndexMap::<String, JsonValue>::new();

    // A bare value with no map key and no object is a type error.
    let kv = KvAssignment::try_from_cli(":", r#""scalar""#).unwrap();
    let err = kv
        .assign_to_entry(&mut map, &mut UnknownKeys::default())
        .unwrap_err();
    assert!(err.to_string().contains("type error"), "got: {err}");
}

fn plugins_allowed_by_files() -> PartialAppConfig {
    let mut config = PartialAppConfig::empty();
    for key in ["plugins.command.ticket.run", "plugins.command.wiki.run"] {
        config
            .assign_strict(KvAssignment::try_from_cli(key, "allow").unwrap())
            .unwrap();
    }

    config
}

fn allowed() -> PartialCommandPluginConfig {
    PartialCommandPluginConfig {
        run: Some(RunPolicy::Allow),
        ..Default::default()
    }
}

fn allowed_with_assistant() -> PartialCommandPluginConfig {
    PartialCommandPluginConfig {
        run: Some(RunPolicy::Allow),
        options: MergeableMap::Map(IndexMap::from([(
            "assistant".to_owned(),
            JsonValue(json!("Ada via jp")),
        )])),
        ..Default::default()
    }
}

#[test]
fn a_root_object_naming_one_map_entry_keeps_the_others() {
    let mut config = plugins_allowed_by_files();

    config
        .assign_strict(KvAssignment::root_json(json!({
            "plugins": { "command": { "ticket": { "options": { "assistant": "Ada via jp" } } } }
        })))
        .unwrap();

    assert_eq!(
        config.plugins.command.plugins,
        MergeableMap::Map(IndexMap::from([
            ("ticket".to_owned(), allowed_with_assistant()),
            ("wiki".to_owned(), allowed()),
        ]))
    );
}

#[test]
fn an_object_assigned_to_a_block_keeps_the_entries_of_maps_inside_it() {
    let mut config = plugins_allowed_by_files();

    config
        .assign_strict(
            KvAssignment::try_from_cli(
                "plugins:",
                r#"{"command": {"ticket": {"options": {"assistant": "Ada via jp"}}}}"#,
            )
            .unwrap(),
        )
        .unwrap();

    assert_eq!(
        config.plugins.command.plugins,
        MergeableMap::Map(IndexMap::from([
            ("ticket".to_owned(), allowed_with_assistant()),
            ("wiki".to_owned(), allowed()),
        ]))
    );
}

#[test]
fn an_object_assigned_to_a_map_replaces_it() {
    let mut config = plugins_allowed_by_files();

    config
        .assign_strict(
            KvAssignment::try_from_cli(
                "plugins.command.ticket.options:",
                r#"{"dir": "docs/ticket"}"#,
            )
            .unwrap(),
        )
        .unwrap();
    config
        .assign_strict(
            KvAssignment::try_from_cli(
                "plugins.command.ticket.options:",
                r#"{"assistant": "Ada via jp"}"#,
            )
            .unwrap(),
        )
        .unwrap();

    assert_eq!(
        config.plugins.command.plugins,
        MergeableMap::Map(IndexMap::from([
            ("ticket".to_owned(), allowed_with_assistant()),
            ("wiki".to_owned(), allowed()),
        ]))
    );
}

#[test]
fn an_object_assigned_to_the_command_plugins_block_keeps_the_plugins_it_does_not_name() {
    let mut config = plugins_allowed_by_files();

    config
        .assign_strict(
            KvAssignment::try_from_cli(
                "plugins.command:",
                r#"{"ticket": {"options": {"assistant": "Ada via jp"}}}"#,
            )
            .unwrap(),
        )
        .unwrap();

    assert_eq!(
        config.plugins.command.plugins,
        MergeableMap::Map(IndexMap::from([
            ("ticket".to_owned(), allowed_with_assistant()),
            ("wiki".to_owned(), allowed()),
        ]))
    );
}

#[test]
fn a_replace_strategy_assigned_to_the_command_plugins_block_drops_the_other_plugins() {
    let mut config = plugins_allowed_by_files();

    config
        .assign_strict(
            KvAssignment::try_from_cli(
                "plugins.command:",
                r#"{"value": {"ticket": {"run": "allow"}}, "strategy": "replace"}"#,
            )
            .unwrap(),
        )
        .unwrap();

    assert_eq!(
        config.plugins.command.plugins,
        MergeableMap::Merged(MergedMap {
            value: IndexMap::from([("ticket".to_owned(), allowed())]),
            strategy: Some(MergedMapStrategy::Replace),
            discard_when_merged: false,
        })
    );
}

#[test]
fn a_map_strategy_in_a_root_object_combines_with_the_entries_already_there() {
    let mut config = plugins_allowed_by_files();

    config
        .assign_strict(KvAssignment::root_json(json!({
            "plugins": { "command": {
                "value": { "ticket": { "options": { "assistant": "Ada via jp" } } },
                "strategy": "deep_merge",
            } }
        })))
        .unwrap();

    assert_eq!(
        config.plugins.command.plugins,
        MergeableMap::Merged(MergedMap {
            value: IndexMap::from([
                ("ticket".to_owned(), allowed_with_assistant()),
                ("wiki".to_owned(), allowed()),
            ]),
            strategy: Some(MergedMapStrategy::DeepMerge),
            discard_when_merged: false,
        })
    );
}

#[test]
fn a_list_strategy_in_a_root_object_combines_with_the_items_already_there() {
    let mut config = PartialAppConfig::empty();
    config.config_load_paths = Some(vec![RelativePathBuf::from("a")].into());

    config
        .assign_strict(KvAssignment::root_json(json!({
            "config_load_paths": { "value": ["b"], "strategy": "append" }
        })))
        .unwrap();

    assert_eq!(
        config.config_load_paths,
        Some(MergeableVec::Merged(MergedVec {
            value: vec![RelativePathBuf::from("a"), RelativePathBuf::from("b")],
            strategy: Some(MergedVecStrategy::Append),
            dedup: None,
            discard_when_merged: false,
        }))
    );
}

#[test]
fn a_list_in_a_root_object_replaces_the_list() {
    let mut config = PartialAppConfig::empty();
    config.config_load_paths = Some(vec![RelativePathBuf::from("a")].into());

    config
        .assign_strict(KvAssignment::root_json(
            json!({ "config_load_paths": ["b"] }),
        ))
        .unwrap();

    assert_eq!(
        config.config_load_paths,
        Some(MergeableVec::Vec(vec![RelativePathBuf::from("b")]))
    );
}

#[test]
fn null_in_a_root_object_clears_the_map() {
    let mut config = plugins_allowed_by_files();

    config
        .assign_strict(KvAssignment::root_json(
            json!({ "plugins": { "command": null } }),
        ))
        .unwrap();

    assert_eq!(config.plugins.command.plugins, MergeableMap::default());
}
