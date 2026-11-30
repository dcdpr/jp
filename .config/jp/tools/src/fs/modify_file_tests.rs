use std::fs;

use assert_matches::assert_matches;
use camino_tempfile::{Utf8TempDir, tempdir};
use indoc::indoc;
use jp_process::{Ended, ExitCode, Finished, ProcessOutput, ProcessSpec, Watch};
use jp_tool::Action;
use serde_json::{Map, Value};

use super::*;

impl PatternOutcome {
    /// An applied outcome that captured nothing, as a literal pattern always
    /// does.
    fn applied() -> Self {
        Self::Applied { matches: vec![] }
    }
}

fn ctx() -> (Utf8TempDir, Context) {
    let dir = tempdir().unwrap();
    let ctx = Context {
        root: dir.path().to_path_buf(),
        action: Action::Run,
        access: None,
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };
    (dir, ctx)
}

fn pat(old: &str, new: &str) -> Vec<Pattern> {
    vec![Pattern {
        old: old.to_owned(),
        new: new.to_owned(),
        paths: None,
        regex: None,
    }]
}

fn answers(key: impl Into<String>, value: impl Into<Value>) -> Map<String, Value> {
    Map::from_iter([(key.into(), value.into())])
}

/// Pre-approved answers for the `apply_changes` inquiry.
fn approved() -> Map<String, Value> {
    answers("apply_changes", true)
}

/// Configurable process runner for the `is_file_dirty` check.
/// `DirtyRunner(true)` reports files as dirty, `DirtyRunner(false)` as clean.
struct DirtyRunner(bool);

impl ProcessRunner for DirtyRunner {
    fn execute(&self, _spec: &ProcessSpec, _watch: &Watch) -> Result<Finished, std::io::Error> {
        let stdout = if self.0 { " M file\n" } else { "" };
        Ok(Finished {
            output: ProcessOutput {
                stdout: stdout.to_owned(),
                stderr: String::new(),
                status: ExitCode::success(),
            },
            ended: Ended::Exited,
        })
    }
}

/// Writes content to a temp file, applies patterns with pre-approved answers,
/// and returns the outcome and resulting file content.
fn run_modify(content: &str, patterns: &[Pattern], regex: bool) -> (Outcome, String) {
    let (result, after) = run_modify_with(content, patterns, regex, &approved());
    (result.unwrap(), after)
}

fn run_modify_with(
    content: &str,
    patterns: &[Pattern],
    regex: bool,
    answers: &Map<String, Value>,
) -> (ToolResult, String) {
    let (_dir, ctx) = ctx();
    let file_path = ctx.root.join("test.txt");
    fs::write(&file_path, content).unwrap();
    let result = fs_modify_file_impl(
        &ctx,
        answers,
        &Map::new(),
        Some("test.txt"),
        patterns,
        regex,
        true,
        true,
        &DirtyRunner(false),
    );
    let after = fs::read_to_string(&file_path).unwrap();
    (result, after)
}

#[test]
fn test_validate_patterns() {
    struct TestCase {
        patterns: Vec<Pattern>,
        expected: Result<(), &'static str>,
    }

    let cases = [
        ("empty", TestCase {
            patterns: vec![],
            expected: Err("No patterns provided."),
        }),
        ("identical_old_new", TestCase {
            patterns: pat("hello", "hello"),
            expected: Err("identical"),
        }),
        ("valid", TestCase {
            patterns: pat("hello", "world"),
            expected: Ok(()),
        }),
    ];

    for (name, tc) in cases {
        let result = validate_patterns(&tc.patterns);
        match (&result, &tc.expected) {
            (Ok(()), Ok(())) => {}
            (Err(msg), Err(substr)) => {
                assert!(msg.contains(substr), "{name}: '{substr}' not in: {msg}");
            }
            _ => panic!("{name}: expected {:?}, got {result:?}", tc.expected),
        }
    }
}

mod validate_paths {
    use super::*;

    #[test]
    fn test_relative_default_path() {
        assert!(validate_paths(Some("src/main.rs"), &pat("a", "b")).is_ok());
    }

    #[test]
    fn test_no_default_all_patterns_have_paths() {
        let patterns = vec![Pattern {
            old: "a".to_owned(),
            new: "b".to_owned(),
            paths: Some(OneOrMany::One("src/lib.rs".to_owned())),
            regex: None,
        }];
        assert!(validate_paths(None, &patterns).is_ok());
    }

    #[test]
    fn test_no_default_some_patterns_missing_paths() {
        let patterns = vec![
            Pattern {
                old: "a".to_owned(),
                new: "b".to_owned(),
                paths: Some(OneOrMany::One("src/lib.rs".to_owned())),
                regex: None,
            },
            Pattern {
                old: "c".to_owned(),
                new: "d".to_owned(),
                paths: None,
                regex: None,
            },
        ];
        let result = validate_paths(None, &patterns);
        assert!(result.is_err());
        let msg = result.unwrap_err();
        assert!(msg.contains("#2"), "msg: {msg}");
        assert!(msg.contains("no target files"), "msg: {msg}");
    }

    #[test]
    fn test_empty_per_pattern_paths() {
        let patterns = vec![Pattern {
            old: "a".to_owned(),
            new: "b".to_owned(),
            paths: Some(OneOrMany::Many(vec![])),
            regex: None,
        }];
        let result = validate_paths(None, &patterns);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("empty"));
    }
}

#[test]
fn test_pattern_preview() {
    let cases = [
        ("short", "hello", "hello"),
        ("multiline", "first line\nsecond line", "first line"),
    ];

    for (name, input, expected) in cases {
        assert_eq!(pattern_preview(input), expected, "test case: {name}");
    }

    let long = "a".repeat(100);
    let preview = pattern_preview(&long);
    assert!(preview.len() < 65);
    assert!(preview.ends_with("..."));
}

#[test]
fn test_is_broad_change() {
    struct TestCase {
        before: String,
        after: String,
        expected: bool,
    }

    let cases = [
        ("small_file_not_flagged", TestCase {
            before: "a\nb\nc\n".to_owned(),
            after: "x\ny\nz\n".to_owned(),
            expected: false,
        }),
        ("large_file_all_changed", TestCase {
            before: (0..20)
                .map(|i| format!("line {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
            after: (0..20)
                .map(|i| format!("changed {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
            expected: true,
        }),
        ("large_file_few_changed", {
            let mut lines: Vec<String> = (0..20).map(|i| format!("line {i}")).collect();
            let before = lines.join("\n");
            lines[0] = "changed 0".to_owned();
            lines[1] = "changed 1".to_owned();
            let after = lines.join("\n");
            TestCase {
                before,
                after,
                expected: false,
            }
        }),
    ];

    for (name, tc) in cases {
        assert_eq!(
            is_broad_change(&tc.before, &tc.after),
            tc.expected,
            "test case: {name}"
        );
    }
}

#[test]
fn test_find_broad_changes() {
    // Detects broad changes in large files
    let before = (0..20)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let after = (0..20)
        .map(|i| format!("changed {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let changes = vec![Change {
        path: "test.txt".into(),
        before,
        after,
    }];
    assert_eq!(find_broad_changes(&changes), Some(vec!["test.txt"]));

    // Ignores small files
    let changes = vec![Change {
        path: "test.txt".into(),
        before: "a\nb\nc\n".to_owned(),
        after: "x\ny\nz\n".to_owned(),
    }];
    assert_eq!(find_broad_changes(&changes), None);
}

mod apply_patterns_content {
    use pretty_assertions::assert_eq;

    use super::*;

    /// Helper to apply patterns to content directly via the Content API.
    fn apply(content: &str, patterns: &[Pattern], regex: bool) -> (String, Vec<PatternOutcome>) {
        let mut current = content.to_owned();
        let mut outcomes = Vec::new();

        for pattern in patterns {
            let c = Content(current.clone());
            let result = if regex {
                c.replace_regexp(&pattern.old, &pattern.new, true, true)
                    .map(|r| r.content)
            } else {
                c.replace_literal(&pattern.old, &pattern.new, true, true)
            };

            match result {
                Ok(after) => {
                    current = after;
                    outcomes.push(PatternOutcome::applied());
                }
                Err(ReplaceError::NotFound) => {
                    outcomes.push(PatternOutcome::NotFound);
                }
                Err(ReplaceError::Invalid(msg)) => {
                    outcomes.push(PatternOutcome::Invalid(msg));
                }
            }
        }

        (current, outcomes)
    }

    #[test]
    fn test_basic_replacements() {
        struct TestCase {
            content: &'static str,
            old: &'static str,
            new: &'static str,
            expected: &'static str,
            outcome: PatternOutcome,
        }

        let cases = [
            ("replace_first_line", TestCase {
                content: "hello world\n",
                old: "hello world",
                new: "hello universe",
                expected: "hello universe\n",
                outcome: PatternOutcome::applied(),
            }),
            ("delete_content", TestCase {
                content: "hello world\n",
                old: "hello world",
                new: "",
                expected: "\n",
                outcome: PatternOutcome::applied(),
            }),
            ("replace_with_multiple_lines", TestCase {
                content: "hello world\n",
                old: "hello world",
                new: "hello\nworld\n",
                expected: "hello\nworld\n\n",
                outcome: PatternOutcome::applied(),
            }),
            ("replace_without_trailing_newline", TestCase {
                content: "hello world\nhello universe",
                old: "hello world",
                new: "hello there",
                expected: "hello there\nhello universe",
                outcome: PatternOutcome::applied(),
            }),
            ("replace_subset_of_line", TestCase {
                content: "hello world how are you doing?",
                old: "world",
                new: "universe",
                expected: "hello universe how are you doing?",
                outcome: PatternOutcome::applied(),
            }),
            ("replace_across_multiple_lines", TestCase {
                content: "hello world\nhow are you doing?",
                old: "world\nhow",
                new: "universe\nwhat",
                expected: "hello universe\nwhat are you doing?",
                outcome: PatternOutcome::applied(),
            }),
            ("pattern_not_found", TestCase {
                content: "hello world how are you doing?",
                old: "universe",
                new: "galaxy",
                expected: "hello world how are you doing?",
                outcome: PatternOutcome::NotFound,
            }),
        ];

        for (name, tc) in cases {
            let (result, outcomes) = apply(tc.content, &pat(tc.old, tc.new), false);
            assert_eq!(result, tc.expected, "test case: {name}");
            assert_eq!(outcomes, vec![tc.outcome], "test case: {name}");
        }
    }

    #[test]
    fn test_sequential() {
        let patterns = vec![
            Pattern {
                old: "bbb".to_owned(),
                new: "xxx".to_owned(),
                paths: None,
                regex: None,
            },
            Pattern {
                old: "xxx ccc".to_owned(),
                new: "yyy".to_owned(),
                paths: None,
                regex: None,
            },
        ];

        let (result, outcomes) = apply("aaa bbb ccc", &patterns, false);
        assert_eq!(result, "aaa yyy");
        assert_eq!(outcomes, vec![
            PatternOutcome::applied(),
            PatternOutcome::applied(),
        ]);
    }

    #[test]
    fn test_not_found_skipped() {
        let patterns = vec![
            Pattern {
                old: "missing".to_owned(),
                new: "x".to_owned(),
                paths: None,
                regex: None,
            },
            Pattern {
                old: "world".to_owned(),
                new: "earth".to_owned(),
                paths: None,
                regex: None,
            },
        ];

        let (result, outcomes) = apply("hello world", &patterns, false);
        assert_eq!(result, "hello earth");
        assert_eq!(outcomes, vec![
            PatternOutcome::NotFound,
            PatternOutcome::applied(),
        ]);
    }

    /// Regression: multiline replacement where old and new have the same number
    /// of lines but different content.
    #[test]
    fn test_edge_case_changing_line_count() {
        let old = "/// A tool call response event - the result of executing a tool.\n///\n/// \
                   This event MUST be in response to a `ToolCallRequest` event, with a matching \
                   `id`.\n#[derive(Debug, Clone, PartialEq)]\npub struct ToolCallResponse {\n    \
                   /// ID matching the corresponding ToolCallRequest\n    pub id: String,";

        let new = "/// A tool call response event - the result of executing a tool.\n///\n/// \
                   This event MUST be in response to a `ToolCallRequest` event, with a matching \
                   `id`.\n#[derive(Debug, Clone, PartialEq)]\npub struct ToolCallResponse {\n    \
                   /// ID matching the corresponding `ToolCallRequest`\n    pub id: String,";

        let source = indoc!(
            "
            /// A tool call response event - the result of executing a tool.
            ///
            /// This event MUST be in response to a `ToolCallRequest` event, with a matching `id`.
            #[derive(Debug, Clone, PartialEq)]
            pub struct ToolCallResponse {
                /// ID matching the corresponding ToolCallRequest
                pub id: String,

                /// The result of executing the tool: Ok(content) on success, Err(error) on
                /// failure
                pub result: Result<String, String>,
            }"
        );

        let expected = indoc!(
            "
            /// A tool call response event - the result of executing a tool.
            ///
            /// This event MUST be in response to a `ToolCallRequest` event, with a matching `id`.
            #[derive(Debug, Clone, PartialEq)]
            pub struct ToolCallResponse {
                /// ID matching the corresponding `ToolCallRequest`
                pub id: String,

                /// The result of executing the tool: Ok(content) on success, Err(error) on
                /// failure
                pub result: Result<String, String>,
            }"
        );

        let (result, _) = apply(source, &pat(old, new), false);
        assert_eq!(result, expected);
    }

    /// Regression: pattern with trailing newline should match correctly.
    #[test]
    fn test_edge_case_trailing_newlines() {
        let old = "use crossterm::style::Stylize as _;\nuse inquire::Confirm;\nuse \
                   jp_conversation::{Conversation, ConversationId, ConversationStream};\nuse \
                   jp_format::conversation::DetailsFmt;\nuse jp_printer::Printable as _;\n\nuse \
                   crate::{Output, cmd::Success, ctx::Ctx};\n";

        let new = "use crossterm::style::Stylize as _;\nuse inquire::Confirm;\nuse \
                   jp_conversation::{Conversation, ConversationId, ConversationStream};\nuse \
                   jp_format::conversation::DetailsFmt;\n\nuse crate::{Output, cmd::Success, \
                   ctx::Ctx};\n";

        let source = indoc! {"
            use crossterm::style::Stylize as _;
            use inquire::Confirm;
            use jp_conversation::{Conversation, ConversationId, ConversationStream};
            use jp_format::conversation::DetailsFmt;
            use jp_printer::Printable as _;

            use crate::{Output, cmd::Success, ctx::Ctx};

            #[derive(Debug, clap::Args)]
            pub(crate) struct Rm {
                /// Conversation IDs to remove."};

        let expected = indoc! {"
            use crossterm::style::Stylize as _;
            use inquire::Confirm;
            use jp_conversation::{Conversation, ConversationId, ConversationStream};
            use jp_format::conversation::DetailsFmt;

            use crate::{Output, cmd::Success, ctx::Ctx};

            #[derive(Debug, clap::Args)]
            pub(crate) struct Rm {
                /// Conversation IDs to remove."};

        let (result, _) = apply(source, &pat(old, new), false);
        assert_eq!(result, expected);
    }
}

mod format_pattern_report {
    use super::*;

    #[test]
    fn test_regex_report_names_what_the_engine_bound() {
        // The bug this reporting exists to surface: a quantified class that
        // contains the delimiter following it runs past the intended boundary.
        // `[a-z-]+` before `-` swallows `user-line`, so a scope-then-text
        // pattern silently captures part of the text as the scope.
        //
        // The diff shows the wrong *result*; only this report shows the wrong
        // *binding*, which is what tells the author their pattern is at fault
        // rather than their replacement.
        let content = "{id}-1-user-before\n{id}-1-user-line-two\n";
        let patterns = vec![Pattern {
            old: r"\{id\}-(\d+)-([a-z-]+)-".to_owned(),
            new: "{id}:$1:$2:c:".to_owned(),
            paths: None,
            regex: Some(true),
        }];

        let matches = regex_matches(content, &patterns[0]);
        assert_eq!(
            matches,
            vec![
                MatchTally {
                    text: "{id}-1-user-".to_owned(),
                    count: 1,
                },
                MatchTally {
                    text: "{id}-1-user-line-".to_owned(),
                    count: 1,
                },
            ],
            "the over-captured binding must be listed, not just the intended one"
        );

        let report = format_pattern_report(&patterns, &[PatternOutcome::Applied { matches }]);
        assert!(
            report.contains(r#""{id}-1-user-line-""#),
            "report must name the over-capture: {report}"
        );
    }

    #[test]
    fn test_repeated_match_is_tallied_once_with_a_count() {
        let content = "a1 a2 a3";
        let pattern = Pattern {
            old: r"a\d".to_owned(),
            new: "b".to_owned(),
            paths: None,
            regex: Some(true),
        };

        // Three distinct bindings, so three entries rather than one ×3.
        assert_eq!(regex_matches(content, &pattern).len(), 3);

        // Identical bindings collapse into one entry carrying the count.
        let pattern = Pattern {
            old: "a".to_owned(),
            new: "b".to_owned(),
            paths: None,
            regex: Some(true),
        };
        assert_eq!(regex_matches(content, &pattern), vec![MatchTally {
            text: "a".to_owned(),
            count: 3,
        }]);
    }

    #[test]
    fn test_literal_patterns_report_no_matches() {
        // A literal pattern matches itself, so listing it would be noise.
        let content = "hello world";
        let replacement = Content(content.to_owned())
            .replace_literal("world", "there", true, true)
            .unwrap();
        assert_eq!(replacement, "hello there");

        let patterns = pat("world", "there");
        let report = format_pattern_report(&patterns, &[PatternOutcome::applied()]);
        assert_eq!(report, "", "a lone literal success stays silent");
    }

    #[test]
    fn test_multiline_matches_stay_distinguishable() {
        // A match crossing a newline is the case the report must not flatten:
        // both blocks start with `BEGIN`, and only what follows tells the author
        // which one the quantifier ran into.
        let content = "BEGIN\nsafe\nEND BEGIN\nunsafe\nEND";
        let patterns = vec![Pattern {
            old: r"BEGIN[\s\S]*?END".to_owned(),
            new: "X".to_owned(),
            paths: None,
            regex: Some(true),
        }];

        let matches = regex_matches(content, &patterns[0]);
        assert_eq!(matches, vec![
            MatchTally {
                text: "BEGIN\nsafe\nEND".to_owned(),
                count: 1,
            },
            MatchTally {
                text: "BEGIN\nunsafe\nEND".to_owned(),
                count: 1,
            },
        ]);

        let report = format_pattern_report(&patterns, &[PatternOutcome::Applied { matches }]);
        assert_eq!(
            report,
            concat!(
                r"Pattern #1 `BEGIN[\s\S]*?END` matched:",
                "\n  ",
                r#""BEGIN\nsafe\nEND""#,
                "\n  ",
                r#""BEGIN\nunsafe\nEND""#,
            )
        );
    }

    #[test]
    fn test_long_match_keeps_both_ends_and_its_size() {
        // An over-running quantifier shows its damage at the end of the match,
        // so the tail survives truncation and the size disambiguates matches
        // sharing a head.
        let content = "0123456789".repeat(7);
        let patterns = vec![Pattern {
            old: r"\d+".to_owned(),
            new: "X".to_owned(),
            paths: None,
            regex: Some(true),
        }];

        let matches = regex_matches(&content, &patterns[0]);
        let report = format_pattern_report(&patterns, &[PatternOutcome::Applied { matches }]);
        assert_eq!(
            report,
            "Pattern #1 `\\d+` matched:\n  \"0123456789012345678901234567890123456789\" … \
             \"4567890123456789\" (70 chars)"
        );
    }

    #[test]
    fn test_many_occurrences_of_one_binding_cost_one_entry() {
        // Occurrences are counted, not collected: ten thousand hits on a single
        // binding hold one entry rather than ten thousand strings.
        let replacement = Content("x".repeat(10_000))
            .replace_regexp("x", "y", true, true)
            .expect("pattern applies");

        assert_eq!(replacement.matched.len(), 1);
        assert_eq!(replacement.matched.get("x"), Some(&10_000));
    }

    /// The tallied bindings a regex pattern produces against `content`.
    fn regex_matches(content: &str, pattern: &Pattern) -> Vec<MatchTally> {
        let replacement = Content(content.to_owned())
            .replace_regexp(&pattern.old, &pattern.new, true, true)
            .expect("pattern applies");
        tally_matches(replacement.matched)
    }

    #[test]
    fn test_single_success_is_empty() {
        let outcomes = vec![PatternOutcome::applied()];
        assert_eq!(format_pattern_report(&pat("a", "b"), &outcomes), "");
    }

    #[test]
    fn test_multi_all_success() {
        let patterns = vec![
            Pattern {
                old: "a".to_owned(),
                new: "b".to_owned(),
                paths: None,
                regex: None,
            },
            Pattern {
                old: "c".to_owned(),
                new: "d".to_owned(),
                paths: None,
                regex: None,
            },
        ];
        let outcomes = vec![PatternOutcome::applied(), PatternOutcome::applied()];
        assert_eq!(
            format_pattern_report(&patterns, &outcomes),
            "2/2 patterns applied."
        );
    }

    #[test]
    fn test_partial_failure() {
        let patterns = vec![
            Pattern {
                old: "a".to_owned(),
                new: "b".to_owned(),
                paths: None,
                regex: None,
            },
            Pattern {
                old: "missing_pattern".to_owned(),
                new: "d".to_owned(),
                paths: None,
                regex: None,
            },
        ];
        let outcomes = vec![PatternOutcome::applied(), PatternOutcome::NotFound];
        let report = format_pattern_report(&patterns, &outcomes);
        assert!(report.contains("1/2 patterns applied."), "report: {report}");
        assert!(report.contains("#2:"), "report: {report}");
        assert!(report.contains("missing_pattern"), "report: {report}");
    }

    #[test]
    fn test_invalid_pattern() {
        let patterns = vec![
            Pattern {
                old: "fn stream(".to_owned(),
                new: "fn run(".to_owned(),
                paths: None,
                regex: None,
            },
            Pattern {
                old: "a".to_owned(),
                new: "b".to_owned(),
                paths: None,
                regex: None,
            },
        ];
        let outcomes = vec![
            PatternOutcome::Invalid("unclosed group".to_owned()),
            PatternOutcome::applied(),
        ];
        let report = format_pattern_report(&patterns, &outcomes);
        assert!(report.contains("1/2 patterns applied."), "report: {report}");
        assert!(
            report.contains("Invalid regex patterns:"),
            "report: {report}"
        );
        assert!(report.contains("#1:"), "report: {report}");
        assert!(report.contains("unclosed group"), "report: {report}");
        assert!(!report.contains("Patterns not found:"), "report: {report}");
    }
}

mod guard_broad_replacement {
    use super::*;

    #[test]
    fn test_approved() {
        let answers = answers("broad_replacement", true);
        assert!(guard_broad_replacement(&answers, "reject", "question".to_owned()).is_none());
    }

    #[test]
    fn test_rejected() {
        let answers = answers("broad_replacement", false);
        let result = guard_broad_replacement(&answers, "reject msg", "question".to_owned());
        assert_matches!(result.unwrap().unwrap(), Outcome::Error { transient, .. } => {
            assert!(!transient);
        });
    }

    #[test]
    fn test_no_answer() {
        let result = guard_broad_replacement(&Map::new(), "reject", "my question".to_owned());
        assert_matches!(result.unwrap().unwrap(), Outcome::NeedsInput { question } => {
            assert_eq!(question.id, "broad_replacement");
            assert_eq!(question.text, "my question");
            assert_eq!(question.default, Some(Value::Bool(false)));
        });
    }
}

mod find_blocked_regex_patterns {
    use super::*;

    #[test]
    fn test_detects_known_patterns() {
        for pattern in BLOCKED_REGEX_PATTERNS {
            let patterns = pat(pattern, "replacement");
            let blocked = find_blocked_regex_patterns(&patterns, true);
            assert_eq!(blocked, Some(vec![*pattern]), "expected blocked: {pattern}");
        }
    }

    #[test]
    fn test_allows_specific_regex() {
        assert_eq!(
            find_blocked_regex_patterns(&pat(r"fn\s+\w+", "replacement"), true),
            None
        );
    }

    #[test]
    fn test_trims_whitespace() {
        assert_eq!(
            find_blocked_regex_patterns(&pat("  .*  ", "replacement"), true),
            Some(vec![".*"])
        );
    }

    #[test]
    fn test_respects_per_pattern_flag() {
        // Literal call, pattern opts into regex: blocked.
        let mut patterns = pat(".*", "replacement");
        patterns[0].regex = Some(true);
        assert_eq!(
            find_blocked_regex_patterns(&patterns, false),
            Some(vec![".*"])
        );

        // Regex call, pattern opts out: `.*` is a literal, not blocked.
        let mut patterns = pat(".*", "replacement");
        patterns[0].regex = Some(false);
        assert_eq!(find_blocked_regex_patterns(&patterns, true), None);

        // Literal call, no per-pattern flag: not blocked.
        assert_eq!(
            find_blocked_regex_patterns(&pat(".*", "replacement"), false),
            None
        );
    }
}

mod content {
    use super::*;

    mod find {
        use super::*;

        #[test]
        fn test_exact_substring() {
            let c = Content("hello world".to_owned());
            assert_eq!(c.find_exact_substring("world"), Some((6, 11)));
        }

        #[test]
        fn test_trimmed_substring() {
            let c = Content("hello world".to_owned());
            assert_eq!(c.find_trimmed_substring("  world  "), Some((6, 11)));
        }

        #[test]
        fn test_fuzzy_substring() {
            let c = Content("hello    world".to_owned());
            assert!(c.find_fuzzy_substring("hello world").is_some());
        }

        #[test]
        fn test_fuzzy_substring_multiline() {
            let c = Content("hello\nworld".to_owned());
            assert!(c.find_fuzzy_substring("hello\nworld").is_some());
        }

        #[test]
        fn test_pattern_range_tries_all_strategies() {
            let c = Content("hello    world".to_owned());
            assert!(c.find_pattern_range("hello world").is_some());
        }

        #[test]
        fn test_pattern_range_skips_fuzzy_for_multiline() {
            let c = Content("hello   world".to_owned());
            assert_eq!(c.find_pattern_range("hello\nworld"), None);
        }
    }

    #[test]
    fn test_case_sensitivity() {
        struct TestCase {
            content: &'static str,
            old: &'static str,
            new: &'static str,
            case_sensitive: bool,
            use_regex: bool,
            expected: Result<&'static str, ReplaceError>,
        }

        let cases = [
            ("literal_case_sensitive", TestCase {
                content: "Hello World",
                old: "hello",
                new: "hi",
                case_sensitive: true,
                use_regex: false,
                expected: Err(ReplaceError::NotFound),
            }),
            ("literal_case_insensitive", TestCase {
                content: "Hello World",
                old: "hello",
                new: "hi",
                case_sensitive: false,
                use_regex: false,
                expected: Ok("hi World"),
            }),
            ("regexp_case_sensitive", TestCase {
                content: "Hello World",
                old: "hello",
                new: "hi",
                case_sensitive: true,
                use_regex: true,
                expected: Err(ReplaceError::NotFound),
            }),
            ("regexp_case_insensitive", TestCase {
                content: "Hello World",
                old: "hello",
                new: "hi",
                case_sensitive: false,
                use_regex: true,
                expected: Ok("hi World"),
            }),
        ];

        for (name, tc) in cases {
            let c = Content(tc.content.to_owned());
            let result = if tc.use_regex {
                c.replace_regexp(tc.old, tc.new, false, tc.case_sensitive)
                    .map(|r| r.content)
            } else {
                c.replace_literal(tc.old, tc.new, false, tc.case_sensitive)
            };

            match (&result, &tc.expected) {
                (Ok(actual), Ok(expected)) => {
                    assert_eq!(actual, expected, "test case: {name}");
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!(actual, expected, "test case: {name}");
                }
                _ => panic!("{name}: expected {:?}, got {result:?}", tc.expected),
            }
        }
    }

    #[test]
    fn test_replace_all_vs_first() {
        struct TestCase {
            content: &'static str,
            old: &'static str,
            new: &'static str,
            replace_all: bool,
            use_regex: bool,
            expected: &'static str,
        }

        let cases = [
            ("literal_all", TestCase {
                content: "foo bar foo baz",
                old: "foo",
                new: "qux",
                replace_all: true,
                use_regex: false,
                expected: "qux bar qux baz",
            }),
            ("literal_first_only", TestCase {
                content: "foo bar foo baz",
                old: "foo",
                new: "qux",
                replace_all: false,
                use_regex: false,
                expected: "qux bar foo baz",
            }),
            ("regexp_all", TestCase {
                content: "foo bar foo baz",
                old: r"\bfoo\b",
                new: "qux",
                replace_all: true,
                use_regex: true,
                expected: "qux bar qux baz",
            }),
            ("regexp_first_only", TestCase {
                content: "foo bar foo baz",
                old: r"\bfoo\b",
                new: "qux",
                replace_all: false,
                use_regex: true,
                expected: "qux bar foo baz",
            }),
        ];

        for (name, tc) in cases {
            let c = Content(tc.content.to_owned());
            let result = if tc.use_regex {
                c.replace_regexp(tc.old, tc.new, tc.replace_all, true)
                    .map(|r| r.content)
            } else {
                c.replace_literal(tc.old, tc.new, tc.replace_all, true)
            };
            assert_eq!(result.unwrap(), tc.expected, "test case: {name}");
        }
    }

    /// Regression: a regex that compiles but matches nothing must fail with
    /// `NotFound`, not silently return the input unchanged.
    #[test]
    fn test_regexp_no_match_is_not_found() {
        let c = Content("hello world".to_owned());
        assert_eq!(
            c.replace_regexp("goodbye", "x", true, true)
                .map(|r| r.content),
            Err(ReplaceError::NotFound)
        );
    }

    /// Parens in regex mode are capture groups, not literal characters: the
    /// pattern matches text without the parens, so it does not match source
    /// that contains them.
    #[test]
    fn test_regexp_parens_are_groups_not_literals() {
        let c = Content("stream(event_source).await".to_owned());
        assert_eq!(
            c.replace_regexp("stream(event_source).await", "x", true, true)
                .map(|r| r.content),
            Err(ReplaceError::NotFound)
        );
    }

    #[test]
    fn test_regexp_invalid_pattern_is_invalid() {
        let c = Content("hello world".to_owned());
        assert_matches!(
            c.replace_regexp("fn stream(", "x", true, true)
                .map(|r| r.content),
            Err(ReplaceError::Invalid(_))
        );
    }
}

mod fs_modify_file {
    use super::*;

    #[test]
    fn test_simple() {
        let (outcome, after) = run_modify("hello world\n", &pat("hello", "goodbye"), false);
        assert_eq!(after, "goodbye world\n");
        assert_matches!(outcome, Outcome::Success { .. });
    }

    #[test]
    fn test_regex_replacements() {
        struct TestCase {
            content: &'static str,
            old: &'static str,
            new: &'static str,
            expected_content: &'static str,
        }

        let cases = [
            ("capture_group", TestCase {
                content: "hello world\n",
                old: r"(\w+)\s\w+",
                new: "$1 universe",
                expected_content: "hello universe\n",
            }),
            ("delete_via_regex", TestCase {
                content: "hello world\n",
                old: "h(.+?)d\n",
                new: "$1",
                expected_content: "ello worl",
            }),
        ];

        for (name, tc) in cases {
            let (outcome, after) = run_modify(tc.content, &pat(tc.old, tc.new), true);
            assert_eq!(after, tc.expected_content, "test case: {name}");
            assert_matches!(outcome, Outcome::Success { content } => {
                assert!(content.contains("File modified successfully:"), "{name}: {content}");
            });
        }
    }

    /// Regression: a regex that compiles but matches nothing must be counted as
    /// not found, not as applied.
    #[test]
    fn test_regex_no_match_reported_as_not_found() {
        let patterns = vec![
            Pattern {
                old: "hello".to_owned(),
                new: "hi".to_owned(),
                paths: None,
                regex: None,
            },
            // Compiles fine, but matches nothing in the file.
            Pattern {
                old: r"missing(text)".to_owned(),
                new: "x$1".to_owned(),
                paths: None,
                regex: None,
            },
        ];

        let (outcome, after) = run_modify("hello world\n", &patterns, true);
        assert_eq!(after, "hi world\n");
        assert_matches!(outcome, Outcome::Success { content } => {
            assert!(content.contains("1/2 patterns applied."), "content: {content}");
            assert!(content.contains("Patterns not found:"), "content: {content}");
            assert!(content.contains("#2:"), "content: {content}");
        });
    }

    /// Invalid regexes are skipped and reported; valid patterns still apply.
    #[test]
    fn test_invalid_regex_reported_but_others_apply() {
        let patterns = vec![
            // Unbalanced paren: does not compile as a regex.
            Pattern {
                old: "fn stream(".to_owned(),
                new: "fn run(".to_owned(),
                paths: None,
                regex: None,
            },
            Pattern {
                old: "hello".to_owned(),
                new: "hi".to_owned(),
                paths: None,
                regex: None,
            },
        ];

        let (outcome, after) = run_modify("hello world\n", &patterns, true);
        assert_eq!(after, "hi world\n");
        assert_matches!(outcome, Outcome::Success { content } => {
            assert!(content.contains("1/2 patterns applied."), "content: {content}");
            assert!(content.contains("Invalid regex patterns:"), "content: {content}");
            assert!(content.contains("#1:"), "content: {content}");
            assert!(!content.contains("Patterns not found:"), "content: {content}");
        });
    }

    #[test]
    fn test_confirmation_flow() {
        let (_dir, ctx) = ctx();
        let file = "test.txt";
        fs::write(ctx.root.join(file), "Hello World").unwrap();

        // Without apply_changes answer -> NeedsInput
        let result = fs_modify_file_impl(
            &Context {
                root: ctx.root.clone(),
                action: Action::Run,
                access: None,
                workspace_id: "test".into(),
                conversation_id: "test".into(),
            },
            &Map::new(),
            &Map::new(),
            Some(file),
            &pat("World", "There"),
            true,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::NeedsInput { question } => {
            assert_eq!(question.id, "apply_changes");
            assert_eq!(question.default, Some(Value::Bool(true)));
        });

        // With apply_changes: true -> Success
        let result = fs_modify_file_impl(
            &ctx,
            &approved(),
            &Map::new(),
            Some(file),
            &pat("World", "There"),
            true,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Success { content } => {
            assert!(content.contains("File modified successfully:"));
        });
    }

    #[test]
    fn test_multiple_patterns() {
        struct TestCase {
            content: &'static str,
            patterns: Vec<(&'static str, &'static str)>,
            expected_content: &'static str,
            expected_fragments: Vec<&'static str>,
        }

        let cases = [
            ("all_match", TestCase {
                content: "hello world\ngoodbye moon\n",
                patterns: vec![("hello", "hi"), ("moon", "sun")],
                expected_content: "hi world\ngoodbye sun\n",
                expected_fragments: vec!["2/2 patterns applied."],
            }),
            ("partial_match", TestCase {
                content: "hello world\n",
                patterns: vec![("hello", "hi"), ("nonexistent", "replacement")],
                expected_content: "hi world\n",
                expected_fragments: vec!["1/2 patterns applied.", "#2:"],
            }),
            ("none_match", TestCase {
                content: "hello world\n",
                patterns: vec![("nonexistent", "a"), ("also_nonexistent", "b")],
                expected_content: "hello world\n",
                expected_fragments: vec!["0/2 patterns applied.", "#1:", "#2:"],
            }),
        ];

        for (name, tc) in cases {
            let patterns: Vec<Pattern> = tc
                .patterns
                .iter()
                .map(|(old, new)| Pattern {
                    old: old.to_string(),
                    new: new.to_string(),
                    paths: None,
                    regex: None,
                })
                .collect();

            let (outcome, after) = run_modify(tc.content, &patterns, false);
            assert_eq!(after, tc.expected_content, "test case: {name}");
            assert_matches!(outcome, Outcome::Success { content } => {
                for fragment in &tc.expected_fragments {
                    assert!(
                        content.contains(fragment),
                        "{name}: expected '{fragment}' in: {content}"
                    );
                }
            });
        }
    }

    #[test]
    fn test_validation_rejects_identical_patterns() {
        let (outcome, _) = run_modify("hello", &pat("hello", "hello"), false);
        assert_matches!(outcome, Outcome::Error { message, .. } => {
            assert!(message.contains("identical old and new"), "message: {message}");
        });
    }

    #[test]
    fn test_blocked_regex_flow() {
        let (_dir, ctx) = ctx();
        let file = "test.txt";
        fs::write(ctx.root.join(file), "hello\nworld\n").unwrap();

        // No answer -> NeedsInput for broad_replacement
        let result = fs_modify_file_impl(
            &Context {
                root: ctx.root.clone(),
                action: Action::Run,
                access: None,
                workspace_id: "test".into(),
                conversation_id: "test".into(),
            },
            &Map::new(),
            &Map::new(),
            Some(file),
            &pat(".*", "replaced"),
            true,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::NeedsInput { question } => {
            assert_eq!(question.id, "broad_replacement");
            assert_eq!(question.default, Some(Value::Bool(false)));
        });

        // Rejected -> Error
        let result = fs_modify_file_impl(
            &Context {
                root: ctx.root.clone(),
                action: Action::Run,
                access: None,
                workspace_id: "test".into(),
                conversation_id: "test".into(),
            },
            &answers("broad_replacement", false),
            &Map::new(),
            Some(file),
            &pat(".*", "replaced"),
            true,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Error { message, transient, .. } => {
            assert!(message.contains("overly broad"), "message: {message}");
            assert!(!transient);
        });

        // Accepted -> proceeds
        let mut both = answers("broad_replacement", true);
        both.insert("apply_changes".to_string(), Value::Bool(true));
        let result = fs_modify_file_impl(
            &ctx,
            &both,
            &Map::new(),
            Some(file),
            &pat(".*", "replaced"),
            true,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Success { .. });
    }

    #[test]
    fn test_specific_regex_no_confirmation() {
        let (outcome, _) = run_modify("hello world\n", &pat(r"(\w+)\s\w+", "$1 universe"), true);
        assert_matches!(outcome, Outcome::Success { .. });
    }

    #[test]
    fn test_broad_change_triggers_confirmation() {
        let content = (0..20)
            .map(|i| format!("line {i} content"))
            .collect::<Vec<_>>()
            .join("\n");

        let (outcome, _) = run_modify(&content, &pat("content", "stuff"), false);
        assert_matches!(outcome, Outcome::NeedsInput { question } => {
            assert_eq!(question.id, "broad_replacement");
            assert_eq!(question.default, Some(Value::Bool(false)));
        });
    }

    #[test]
    fn test_dirty_file_flow() {
        let (_dir, ctx) = ctx();
        let file = "test.txt";
        fs::write(ctx.root.join(file), "hello world").unwrap();

        // No answer + dirty file -> NeedsInput for modify_dirty_file
        let result = fs_modify_file_impl(
            &Context {
                root: ctx.root.clone(),
                action: Action::Run,
                access: None,
                workspace_id: "test".into(),
                conversation_id: "test".into(),
            },
            &approved(),
            &Map::new(),
            Some(file),
            &pat("hello", "goodbye"),
            false,
            true,
            true,
            &DirtyRunner(true),
        )
        .unwrap();

        assert_matches!(result, Outcome::NeedsInput { question } => {
            assert_eq!(question.id, "modify_dirty_file");
            assert_eq!(question.default, None);
        });

        // Rejected -> Err
        let mut rejected = approved();
        rejected.insert("modify_dirty_file".to_string(), Value::Bool(false));
        let result = fs_modify_file_impl(
            &Context {
                root: ctx.root.clone(),
                action: Action::Run,
                access: None,
                workspace_id: "test".into(),
                conversation_id: "test".into(),
            },
            &rejected,
            &Map::new(),
            Some(file),
            &pat("hello", "goodbye"),
            false,
            true,
            true,
            &DirtyRunner(true),
        );

        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("uncommitted changes")
        );

        // Accepted -> proceeds
        let mut accepted = approved();
        accepted.insert("modify_dirty_file".to_string(), Value::Bool(true));
        let result = fs_modify_file_impl(
            &Context {
                root: ctx.root.clone(),
                action: Action::Run,
                access: None,
                workspace_id: "test".into(),
                conversation_id: "test".into(),
            },
            &accepted,
            &Map::new(),
            Some(file),
            &pat("hello", "goodbye"),
            false,
            true,
            true,
            &DirtyRunner(true),
        )
        .unwrap();

        assert_matches!(result, Outcome::Success { .. });

        let after = fs::read_to_string(ctx.root.join(file)).unwrap();
        assert_eq!(after, "goodbye world");
    }

    #[test]
    fn test_broad_change_small_file_no_confirmation() {
        let content = (0..5)
            .map(|i| format!("line {i} content"))
            .collect::<Vec<_>>()
            .join("\n");

        let (outcome, _) = run_modify(&content, &pat("content", "stuff"), false);
        assert_matches!(outcome, Outcome::Success { .. });
    }

    #[test]
    fn test_no_path_anywhere_is_error() {
        let (_dir, ctx) = ctx();
        fs::write(ctx.root.join("test.txt"), "hello").unwrap();

        let result = fs_modify_file_impl(
            &ctx,
            &approved(),
            &Map::new(),
            None,
            &pat("hello", "goodbye"),
            false,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Error { message, .. } => {
            assert!(message.contains("no target files"), "message: {message}");
        });
    }
}

mod per_pattern_paths {
    use super::*;

    #[test]
    fn test_pattern_with_own_paths() {
        let (_dir, ctx) = ctx();
        fs::write(ctx.root.join("a.txt"), "hello world").unwrap();
        fs::write(ctx.root.join("b.txt"), "hello world").unwrap();

        let patterns = vec![Pattern {
            old: "hello".to_owned(),
            new: "goodbye".to_owned(),
            paths: Some(OneOrMany::Many(vec![
                "a.txt".to_owned(),
                "b.txt".to_owned(),
            ])),
            regex: None,
        }];

        let result = fs_modify_file_impl(
            &ctx,
            &approved(),
            &Map::new(),
            None,
            &patterns,
            false,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Success { content } => {
            assert!(content.contains("Files modified successfully:"), "content: {content}");
        });

        assert_eq!(
            fs::read_to_string(ctx.root.join("a.txt")).unwrap(),
            "goodbye world"
        );
        assert_eq!(
            fs::read_to_string(ctx.root.join("b.txt")).unwrap(),
            "goodbye world"
        );
    }

    #[test]
    fn test_mixed_default_and_per_pattern_paths() {
        let (_dir, ctx) = ctx();
        fs::write(ctx.root.join("default.txt"), "aaa bbb").unwrap();
        fs::write(ctx.root.join("other.txt"), "ccc ddd").unwrap();

        let patterns = vec![
            // Uses default path
            Pattern {
                old: "aaa".to_owned(),
                new: "xxx".to_owned(),
                paths: None,
                regex: None,
            },
            // Uses its own path
            Pattern {
                old: "ccc".to_owned(),
                new: "yyy".to_owned(),
                paths: Some(OneOrMany::One("other.txt".to_owned())),
                regex: None,
            },
        ];

        let result = fs_modify_file_impl(
            &ctx,
            &approved(),
            &Map::new(),
            Some("default.txt"),
            &patterns,
            false,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Success { .. });
        assert_eq!(
            fs::read_to_string(ctx.root.join("default.txt")).unwrap(),
            "xxx bbb"
        );
        assert_eq!(
            fs::read_to_string(ctx.root.join("other.txt")).unwrap(),
            "yyy ddd"
        );
    }

    #[test]
    fn test_sequential_patterns_same_file_via_paths() {
        let (_dir, ctx) = ctx();
        fs::write(ctx.root.join("f.txt"), "aaa bbb ccc").unwrap();

        let patterns = vec![
            Pattern {
                old: "bbb".to_owned(),
                new: "xxx".to_owned(),
                paths: Some(OneOrMany::One("f.txt".to_owned())),
                regex: None,
            },
            // This pattern depends on the first one having been applied.
            Pattern {
                old: "xxx ccc".to_owned(),
                new: "yyy".to_owned(),
                paths: Some(OneOrMany::One("f.txt".to_owned())),
                regex: None,
            },
        ];

        let result = fs_modify_file_impl(
            &ctx,
            &approved(),
            &Map::new(),
            None,
            &patterns,
            false,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Success { .. });
        assert_eq!(
            fs::read_to_string(ctx.root.join("f.txt")).unwrap(),
            "aaa yyy"
        );
    }

    #[test]
    fn test_pattern_not_found_in_any_target() {
        let (_dir, ctx) = ctx();
        fs::write(ctx.root.join("a.txt"), "hello").unwrap();
        fs::write(ctx.root.join("b.txt"), "world").unwrap();

        let patterns = vec![
            Pattern {
                old: "hello".to_owned(),
                new: "hi".to_owned(),
                paths: Some(OneOrMany::One("a.txt".to_owned())),
                regex: None,
            },
            // "nonexistent" is not in b.txt
            Pattern {
                old: "nonexistent".to_owned(),
                new: "x".to_owned(),
                paths: Some(OneOrMany::One("b.txt".to_owned())),
                regex: None,
            },
        ];

        let result = fs_modify_file_impl(
            &ctx,
            &approved(),
            &Map::new(),
            None,
            &patterns,
            false,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Success { content } => {
            assert!(content.contains("1/2 patterns applied."), "content: {content}");
        });

        assert_eq!(fs::read_to_string(ctx.root.join("a.txt")).unwrap(), "hi");
        // b.txt unchanged
        assert_eq!(fs::read_to_string(ctx.root.join("b.txt")).unwrap(), "world");
    }

    #[test]
    fn test_applied_if_found_in_at_least_one_file() {
        let (_dir, ctx) = ctx();
        fs::write(ctx.root.join("a.txt"), "hello").unwrap();
        fs::write(ctx.root.join("b.txt"), "world").unwrap();

        // "hello" exists in a.txt but not b.txt
        let patterns = vec![Pattern {
            old: "hello".to_owned(),
            new: "hi".to_owned(),
            paths: Some(OneOrMany::Many(vec![
                "a.txt".to_owned(),
                "b.txt".to_owned(),
            ])),
            regex: None,
        }];

        let result = fs_modify_file_impl(
            &ctx,
            &approved(),
            &Map::new(),
            None,
            &patterns,
            false,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        // Single pattern succeeded (found in at least one file), so no report.
        assert_matches!(result, Outcome::Success { .. });
        assert_eq!(fs::read_to_string(ctx.root.join("a.txt")).unwrap(), "hi");
        assert_eq!(fs::read_to_string(ctx.root.join("b.txt")).unwrap(), "world");
    }

    #[test]
    fn test_nonexistent_file_in_pattern_paths() {
        let (_dir, ctx) = ctx();

        let patterns = vec![Pattern {
            old: "hello".to_owned(),
            new: "goodbye".to_owned(),
            paths: Some(OneOrMany::One("nonexistent.txt".to_owned())),
            regex: None,
        }];

        let result = fs_modify_file_impl(
            &ctx,
            &approved(),
            &Map::new(),
            None,
            &patterns,
            false,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Error { message, .. } => {
            assert!(message.contains("does not exist"), "message: {message}");
        });
    }
}

mod per_pattern_regex {
    use super::*;

    /// A pattern can opt into regex mode while the call default is literal.
    #[test]
    fn test_regex_override_on_literal_call() {
        let patterns = vec![
            // Literal: parens match literally.
            Pattern {
                old: "stream()".to_owned(),
                new: "run()".to_owned(),
                paths: None,
                regex: None,
            },
            // Regex override: capture group.
            Pattern {
                old: r"(\w+) world".to_owned(),
                new: "$1 universe".to_owned(),
                paths: None,
                regex: Some(true),
            },
        ];

        let (outcome, after) = run_modify("stream()\nhello world\n", &patterns, false);
        assert_eq!(after, "run()\nhello universe\n");
        assert_matches!(outcome, Outcome::Success { content } => {
            assert!(content.contains("2/2 patterns applied."), "content: {content}");
        });
    }

    /// A pattern can opt out of regex mode while the call default is regex.
    #[test]
    fn test_literal_override_on_regex_call() {
        let patterns = vec![
            Pattern {
                old: r"(\w+) world".to_owned(),
                new: "$1 universe".to_owned(),
                paths: None,
                regex: None,
            },
            // Literal override: parens match literally.
            Pattern {
                old: "stream()".to_owned(),
                new: "run()".to_owned(),
                paths: None,
                regex: Some(false),
            },
        ];

        let (outcome, after) = run_modify("stream()\nhello world\n", &patterns, true);
        assert_eq!(after, "run()\nhello universe\n");
        assert_matches!(outcome, Outcome::Success { content } => {
            assert!(content.contains("2/2 patterns applied."), "content: {content}");
        });
    }
}

mod auto_approve {
    use super::*;

    fn heuristics_options() -> Map<String, Value> {
        Map::from_iter([(
            "apply_changes_trigger".to_owned(),
            Value::String("heuristics".to_owned()),
        )])
    }

    /// Small edit with heuristics enabled: auto-approved, no inquiry.
    #[test]
    fn test_small_edit_auto_approved() {
        let (_dir, ctx) = ctx();
        let file = "test.txt";
        fs::write(ctx.root.join(file), "hello world\n").unwrap();

        // No answers at all — if the inquiry fired, this would return NeedsInput.
        let result = fs_modify_file_impl(
            &ctx,
            &Map::new(),
            &heuristics_options(),
            Some(file),
            &pat("hello", "goodbye"),
            false,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::Success { content } => {
            assert!(content.contains("File modified successfully:"), "content: {content}");
        });

        let after = fs::read_to_string(ctx.root.join(file)).unwrap();
        assert_eq!(after, "goodbye world\n");
    }

    /// Without heuristics (default "always" trigger), the same small edit still
    /// triggers the inquiry.
    #[test]
    fn test_small_edit_without_heuristics_triggers_inquiry() {
        let (_dir, ctx) = ctx();
        let file = "test.txt";
        fs::write(ctx.root.join(file), "hello world\n").unwrap();

        let result = fs_modify_file_impl(
            &ctx,
            &Map::new(),
            &Map::new(),
            Some(file),
            &pat("hello", "goodbye"),
            false,
            true,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::NeedsInput { question } => {
            assert_eq!(question.id, "apply_changes");
        });
    }

    /// Large edit exceeding the changed-lines threshold still triggers inquiry
    /// even with heuristics on.
    #[test]
    fn test_large_edit_still_triggers_inquiry() {
        let (_dir, ctx) = ctx();
        let file = "test.txt";
        let content = (0..50)
            .map(|i| format!("line {i} content"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(ctx.root.join(file), &content).unwrap();

        // Replace every line — way over the 10-line default threshold.
        let result = fs_modify_file_impl(
            &ctx,
            &Map::new(),
            &heuristics_options(),
            Some(file),
            &pat("content", "stuff"),
            false,
            true,
            true,
            &DirtyRunner(false),
        );

        // This will hit the broad_replacement guard first (>50% lines changed),
        // which also returns NeedsInput.
        assert_matches!(result.unwrap(), Outcome::NeedsInput { .. });
    }

    /// Custom thresholds via options.
    #[test]
    fn test_custom_thresholds() {
        let (_dir, ctx) = ctx();
        let file = "test.txt";
        // 20-line file, change 5 lines (25% ratio, 10 changed lines).
        let content = (0..20)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(ctx.root.join(file), &content).unwrap();

        // Set max_changed_lines=2 — the 10 changed lines exceed it.
        let mut opts = heuristics_options();
        opts.insert(
            "auto_approve_max_changed_lines".to_owned(),
            Value::Number(2.into()),
        );

        let result = fs_modify_file_impl(
            &ctx,
            &Map::new(),
            &opts,
            Some(file),
            &pat("line 0", "changed 0"),
            false,
            false,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        // 2 changed lines (1 deletion + 1 insertion) = exactly at threshold,
        // so it should be auto-approved (threshold is <=).
        assert_matches!(result, Outcome::Success { .. });

        // Now set threshold to 1 — 2 changed lines exceed it.
        let mut opts = heuristics_options();
        opts.insert(
            "auto_approve_max_changed_lines".to_owned(),
            Value::Number(1.into()),
        );

        let result = fs_modify_file_impl(
            &ctx,
            &Map::new(),
            &opts,
            Some(file),
            &pat("changed 0", "line 0"),
            false,
            false,
            true,
            &DirtyRunner(false),
        )
        .unwrap();

        assert_matches!(result, Outcome::NeedsInput { question } => {
            assert_eq!(question.id, "apply_changes");
        });
    }
}
