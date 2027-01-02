use std::fmt::Debug;

use pretty_assertions::assert_eq;
use serde::{Serialize, de::DeserializeOwned};

use super::*;

/// Assert that `value` is written as `json` exactly, and read back from it.
fn pinned<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: &T, json: &str) {
    assert_eq!(serde_json::to_string(value).unwrap(), json);
    assert_eq!(&serde_json::from_str::<T>(json).unwrap(), value);
}

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text).unwrap().to_utc()
}

fn head() -> Head {
    Head {
        id: "R-1h4k2m9".to_owned(),
        title: "Notes".to_owned(),
        status: State::Open,
        author: "Jane Doe <jane@example.com>".to_owned(),
        created_at: at("2026-11-17T10:00:00Z"),
        closed_at: None,
        files: vec!["docs/notes.md".to_owned()],
        comparison: None,
    }
}

#[test]
fn a_listing_names_its_workspace_and_its_reviews() {
    pinned(
        &Listing {
            workspace: "jp".to_owned(),
            reviews: vec![Summary {
                head: head(),
                latest: 3,
                base: Some(1),
                comments: Counts {
                    proposed: 0,
                    draft: 1,
                    open: 2,
                    resolved: 0,
                    dismissed: 0,
                },
                running: Some(2),
                checkout: Some("feature-x".to_owned()),
            }],
            unreadable: vec![Unreadable {
                id: "R-0000000".to_owned(),
                error: "review.json: EOF".to_owned(),
            }],
        },
        concat!(
            r#"{"workspace":"jp","reviews":[{"id":"R-1h4k2m9","title":"Notes","status":"open","#,
            r#""author":"Jane Doe <jane@example.com>","created_at":"2026-11-17T10:00:00Z","#,
            r#""files":["docs/notes.md"],"latest":3,"base":1,"#,
            r#""comments":{"draft":1,"open":2,"resolved":0},"running":2,"#,
            r#""checkout":"feature-x"}],"#,
            r#""unreadable":[{"id":"R-0000000","error":"review.json: EOF"}]}"#,
        ),
    );
}

/// Polling with the current revision omits the review body while still
/// reporting any active run, working-tree changes, configured profiles, and
/// checkout status.
#[test]
fn a_detail_reply_leaves_out_a_review_the_caller_holds() {
    pinned(
        &DetailReply {
            workspace: "jp".to_owned(),
            revision: 4,
            running: Some(Running {
                kind: RunKind::Pass,
                number: 2,
                conversation: Some("jp-c17629384710".to_owned()),
                stoppable: true,
            }),
            working_tree_changed: false,
            missing: vec![],
            profiles: vec![Profile {
                name: "rfd".to_owned(),
                label: "RFD review".to_owned(),
                default: true,
            }],
            checkout: Some(Checkout {
                name: "feature-x".to_owned(),
                here: true,
                removed: false,
            }),
            review: None,
        },
        concat!(
            r#"{"workspace":"jp","revision":4,"#,
            r#""running":{"kind":"pass","number":2,"conversation":"jp-c17629384710","#,
            r#""stoppable":true},"#,
            r#""working_tree_changed":false,"#,
            r#""profiles":[{"name":"rfd","label":"RFD review","default":true}],"#,
            r#""checkout":{"name":"feature-x","here":true}}"#,
        ),
    );
    pinned(
        &DetailReply {
            workspace: "jp".to_owned(),
            revision: 4,
            running: None,
            working_tree_changed: true,
            missing: vec!["docs/gone.md".to_owned()],
            profiles: vec![],
            checkout: None,
            review: None,
        },
        concat!(
            r#"{"workspace":"jp","revision":4,"running":null,"working_tree_changed":true,"#,
            r#""missing":["docs/gone.md"]}"#,
        ),
    );
    pinned(
        &DetailReply {
            workspace: "jp".to_owned(),
            revision: 4,
            running: None,
            working_tree_changed: false,
            missing: vec![],
            profiles: vec![],
            checkout: Some(Checkout {
                name: "old-branch".to_owned(),
                here: false,
                removed: true,
            }),
            review: None,
        },
        concat!(
            r#"{"workspace":"jp","revision":4,"running":null,"working_tree_changed":false,"#,
            r#""checkout":{"name":"old-branch","here":false,"removed":true}}"#,
        ),
    );
}

#[test]
fn the_checkouts_are_listed_by_key_and_name() {
    pinned(
        &CheckoutListing {
            checkouts: vec![
                ListedCheckout {
                    key: "3fa9c1d27b604e18".to_owned(),
                    name: "main".to_owned(),
                    here: true,
                },
                ListedCheckout {
                    key: "b81e07c45a92df36".to_owned(),
                    name: "feature-x".to_owned(),
                    here: false,
                },
            ],
        },
        concat!(
            r#"{"checkouts":[{"key":"3fa9c1d27b604e18","name":"main","here":true},"#,
            r#"{"key":"b81e07c45a92df36","name":"feature-x"}]}"#,
        ),
    );
}

fn draft_thanks() -> Reply {
    Reply {
        role: Role::Reviewer,
        author: "Jane".to_owned(),
        created_at: at("2026-11-17T10:05:00Z"),
        body: "Thanks.".to_owned(),
        body_html: "<p>Thanks.</p>\n".to_owned(),
        verdict: None,
        pass: None,
        change: None,
        suggestion: None,
        reference: None,
        proposal: None,
    }
}

/// A reply a delegated review proposed says where it came from.
#[test]
fn a_delegates_reply_says_where_it_came_from() {
    let proposal = Proposal {
        delegation: 2,
        profile: "rfd".to_owned(),
        endorsed_at: Some(at("2026-12-08T10:05:00Z")),
        referred_at: None,
        dismissed_at: None,
        shared: false,
    };

    pinned(
        &Reply {
            role: Role::Reviewer,
            author: "RFD review".to_owned(),
            created_at: at("2026-12-08T10:00:00Z"),
            body: "Still wrong.".to_owned(),
            body_html: "<p>Still wrong.</p>\n".to_owned(),
            verdict: None,
            pass: Some(2),
            change: None,
            suggestion: None,
            reference: None,
            proposal: Some(proposal),
        },
        concat!(
            r#"{"role":"reviewer","author":"RFD review","created_at":"2026-12-08T10:00:00Z","#,
            r#""body":"Still wrong.","body_html":"<p>Still wrong.</p>\n","pass":2,"#,
            r#""proposal":{"delegation":2,"profile":"rfd","endorsed_at":"2026-12-08T10:05:00Z"}}"#,
        ),
    );
}

#[test]
fn a_reply_carries_the_change_it_suggests() {
    let suggestion = Suggestion {
        anchor: AnchorView {
            version: 2,
            path: Some("docs/a.md".to_owned()),
            range: Some("3:21-3:36".to_owned()),
            outdated: false,
            projected: None,
            resolved: None,
            replaced: None,
        },
        excerpt: Some("every interface".to_owned()),
        replacement: "loopback".to_owned(),
        applied_at: None,
        rejected_at: None,
        pending: true,
    };

    pinned(
        &Reply {
            role: Role::Assistant,
            author: "jp".to_owned(),
            created_at: at("2026-12-08T10:00:00Z"),
            body: "It holds.".to_owned(),
            body_html: "<p>It holds.</p>\n".to_owned(),
            verdict: Some(Verdict::Suggest),
            pass: Some(2),
            change: None,
            reference: None,
            proposal: None,
            suggestion: Some(suggestion.clone()),
        },
        concat!(
            r#"{"role":"assistant","author":"jp","created_at":"2026-12-08T10:00:00Z","#,
            r#""body":"It holds.","body_html":"<p>It holds.</p>\n","verdict":"suggest","pass":2,"#,
            r#""suggestion":{"anchor":{"version":2,"path":"docs/a.md","range":"3:21-3:36","#,
            r#""outdated":false},"excerpt":"every interface","replacement":"loopback","#,
            r#""pending":true}}"#,
        ),
    );
    pinned(
        &Suggestion {
            excerpt: None,
            applied_at: Some(at("2026-12-08T10:05:00Z")),
            pending: false,
            ..suggestion
        },
        concat!(
            r#"{"anchor":{"version":2,"path":"docs/a.md","range":"3:21-3:36","outdated":false},"#,
            r#""replacement":"loopback","applied_at":"2026-12-08T10:05:00Z"}"#,
        ),
    );
}

#[test]
fn a_reply_carries_the_passage_it_refers_to() {
    pinned(
        &Reply {
            role: Role::Assistant,
            author: "jp".to_owned(),
            created_at: at("2026-11-17T10:04:00Z"),
            body: "It binds there.".to_owned(),
            body_html: "<p>It binds there.</p>\n".to_owned(),
            verdict: Some(Verdict::Answered),
            pass: Some(1),
            change: None,
            suggestion: None,
            reference: Some(ReplySite {
                anchor: AnchorView {
                    version: 3,
                    path: Some("docs/notes.md".to_owned()),
                    range: Some("7".to_owned()),
                    projected: Some(Placed {
                        version: 3,
                        path: None,
                        range: Some("7".to_owned()),
                        bytes: Some([80, 120]),
                    }),
                    outdated: false,
                    resolved: None,
                    replaced: None,
                },
                excerpt: Some("bind = \"127.0.0.1\"".to_owned()),
            }),
            proposal: None,
        },
        concat!(
            r#"{"role":"assistant","author":"jp","created_at":"2026-11-17T10:04:00Z","#,
            r#""body":"It binds there.","body_html":"<p>It binds there.</p>\n","#,
            r#""verdict":"answered","pass":1,"#,
            r#""reference":{"anchor":{"version":3,"path":"docs/notes.md","range":"7","#,
            r#""projected":{"version":3,"range":"7","bytes":[80,120]},"outdated":false},"#,
            r#""excerpt":"bind = \"127.0.0.1\""}}"#,
        ),
    );
}

#[test]
fn a_reply_carries_where_it_says_the_change_was_made() {
    pinned(
        &Reply {
            role: Role::Assistant,
            author: "jp".to_owned(),
            created_at: at("2026-11-17T10:04:00Z"),
            body: "Done.".to_owned(),
            body_html: "<p>Done.</p>\n".to_owned(),
            verdict: Some(Verdict::Accept),
            pass: Some(1),
            change: Some(ReplySite {
                anchor: AnchorView {
                    version: 3,
                    path: Some("docs/notes.md".to_owned()),
                    range: Some("7:12-7:27".to_owned()),
                    projected: Some(Placed {
                        version: 3,
                        path: None,
                        range: Some("7:12-7:27".to_owned()),
                        bytes: Some([90, 105]),
                    }),
                    outdated: false,
                    resolved: None,
                    replaced: None,
                },
                excerpt: Some("every interface".to_owned()),
            }),
            suggestion: None,
            reference: None,
            proposal: None,
        },
        concat!(
            r#"{"role":"assistant","author":"jp","created_at":"2026-11-17T10:04:00Z","#,
            r#""body":"Done.","body_html":"<p>Done.</p>\n","verdict":"accept","pass":1,"#,
            r#""change":{"anchor":{"version":3,"path":"docs/notes.md","range":"7:12-7:27","#,
            r#""projected":{"version":3,"range":"7:12-7:27","bytes":[90,105]},"outdated":false},"#,
            r#""excerpt":"every interface"}}"#,
        ),
    );
}

fn completed_pass() -> Pass {
    Pass {
        number: 1,
        author: "Jane".to_owned(),
        created_at: at("2026-11-17T10:01:00Z"),
        version: 2,
        comments: vec![1],
        message: Some("First half.".to_owned()),
        conversation: Some("jp-c17629384710".to_owned()),
        ended: Some(Ended {
            outcome: Outcome::Completed,
            at: at("2026-11-17T10:04:00Z"),
            version: Some(3),
            error: None,
            answer: Some("Fixed both.".to_owned()),
        }),
    }
}

#[test]
fn detail_includes_recorded_renames() {
    pinned(
        &Detail {
            head: head(),
            revision: 2,
            version: 2,
            versions: vec![],
            renames: vec![Rename {
                from: "docs/draft.md".to_owned(),
                to: "docs/notes.md".to_owned(),
                version: 2,
                role: Role::Assistant,
                author: "jp".to_owned(),
                created_at: at("2026-11-17T10:04:00Z"),
            }],
            conversation: None,
            passes: vec![],
            delegations: vec![],
            comments: vec![],
            approvals: vec![],
            read_until: vec![],
        },
        concat!(
            r#"{"id":"R-1h4k2m9","title":"Notes","status":"open","#,
            r#""author":"Jane Doe <jane@example.com>","created_at":"2026-11-17T10:00:00Z","#,
            r#""files":["docs/notes.md"],"revision":2,"version":2,"versions":[],"#,
            r#""renames":[{"from":"docs/draft.md","to":"docs/notes.md","version":2,"#,
            r#""role":"assistant","author":"jp","created_at":"2026-11-17T10:04:00Z"}],"#,
            r#""comments":[]}"#,
        ),
    );
}

fn third_version() -> Version {
    Version {
        number: 3,
        label: None,
        created_at: at("2026-11-17T10:04:00Z"),
        base: None,
        files: BTreeMap::from([
            ("docs/notes.md".to_owned(), Some("ab12".to_owned()).into()),
            ("docs/gone.md".to_owned(), None.into()),
        ]),
    }
}

#[test]
fn a_detail_carries_versions_passes_and_placed_comments() {
    pinned(
        &Detail {
            head: head(),
            revision: 9,
            version: 3,
            versions: vec![third_version()],
            renames: vec![],
            conversation: Some("jp-c17629384710".to_owned()),
            passes: vec![completed_pass()],
            delegations: vec![],
            comments: vec![Comment {
                id: "R-1h4k2m9#1".to_owned(),
                status: Status::Open,
                role: Role::Reviewer,
                author: "Jane".to_owned(),
                created_at: at("2026-11-17T10:00:30Z"),
                anchor: AnchorView {
                    version: 2,
                    path: Some("docs/notes.md".to_owned()),
                    range: Some("3:1-3:6".to_owned()),
                    projected: None,
                    outdated: true,
                    resolved: Some(Placed {
                        version: 2,
                        path: None,
                        range: Some("3:1-3:6".to_owned()),
                        bytes: Some([9, 14]),
                    }),
                    replaced: None,
                },
                excerpt: Some("First".to_owned()),
                body: "Name it.".to_owned(),
                body_html: "<p>Name it.</p>\n".to_owned(),
                suggestion: Some("Opening".to_owned()),
                question: false,
                replies: vec![Reply {
                    role: Role::Assistant,
                    author: "jp".to_owned(),
                    created_at: at("2026-11-17T10:04:00Z"),
                    body: "Done.".to_owned(),
                    body_html: "<p>Done.</p>\n".to_owned(),
                    verdict: Some(Verdict::Accept),
                    pass: Some(1),
                    change: None,
                    suggestion: None,
                    reference: None,
                    proposal: None,
                }],
                moves: vec![Move {
                    path: "docs/notes.md".to_owned(),
                    range: "2".to_owned(),
                    version: 1,
                    role: Role::Reviewer,
                    author: "Jane".to_owned(),
                    created_at: at("2026-11-17T10:04:30Z"),
                    after: 1,
                }],
                draft_reply: Some(draft_thanks()),
                resolved_at: None,
                proposal: None,
                reply_to: None,
            }],
            approvals: vec![],
            read_until: vec![],
        },
        concat!(
            r#"{"id":"R-1h4k2m9","title":"Notes","status":"open","#,
            r#""author":"Jane Doe <jane@example.com>","created_at":"2026-11-17T10:00:00Z","#,
            r#""files":["docs/notes.md"],"revision":9,"version":3,"#,
            r#""versions":[{"number":3,"created_at":"2026-11-17T10:04:00Z","#,
            r#""files":{"docs/gone.md":null,"docs/notes.md":"ab12"}}],"#,
            r#""conversation":"jp-c17629384710","#,
            r#""passes":[{"number":1,"author":"Jane","created_at":"2026-11-17T10:01:00Z","#,
            r#""version":2,"comments":[1],"message":"First half.","#,
            r#""conversation":"jp-c17629384710","#,
            r#""ended":{"outcome":"completed","at":"2026-11-17T10:04:00Z","version":3,"#,
            r#""answer":"Fixed both."}}],"#,
            r#""comments":[{"id":"R-1h4k2m9#1","status":"open","role":"reviewer","#,
            r#""author":"Jane","created_at":"2026-11-17T10:00:30Z","#,
            r#""anchor":{"version":2,"path":"docs/notes.md","range":"3:1-3:6","outdated":true,"#,
            r#""resolved":{"version":2,"range":"3:1-3:6","bytes":[9,14]}},"#,
            r#""excerpt":"First","body":"Name it.","body_html":"<p>Name it.</p>\n","#,
            r#""suggestion":"Opening","#,
            r#""replies":[{"role":"assistant","author":"jp","created_at":"2026-11-17T10:04:00Z","#,
            r#""body":"Done.","body_html":"<p>Done.</p>\n","verdict":"accept","pass":1}],"#,
            r#""moves":[{"path":"docs/notes.md","range":"2","version":1,"role":"reviewer","#,
            r#""author":"Jane","#,
            r#""created_at":"2026-11-17T10:04:30Z","after":1}],"#,
            r#""draft_reply":{"role":"reviewer","author":"Jane","created_at":"2026-11-17T10:05:00Z","#,
            r#""body":"Thanks.","body_html":"<p>Thanks.</p>\n"}}]}"#,
        ),
    );
}

#[test]
fn an_outdated_anchor_carries_what_took_its_texts_place() {
    let anchor = |replaced| AnchorView {
        version: 2,
        path: Some("docs/notes.md".to_owned()),
        range: Some("3:1-3:6".to_owned()),
        projected: None,
        outdated: true,
        resolved: None,
        replaced: Some(replaced),
    };

    pinned(
        &anchor(Replaced {
            version: 3,
            pass: Some(1),
            range: Some("3-4".to_owned()),
            bytes: [9, 30],
            text: Some("Opening line\nAnd more.".to_owned()),
            was: Some("First line".to_owned()),
        }),
        concat!(
            r#"{"version":2,"path":"docs/notes.md","range":"3:1-3:6","outdated":true,"#,
            r#""replaced":{"version":3,"pass":1,"range":"3-4","bytes":[9,30],"#,
            r#""text":"Opening line\nAnd more.","was":"First line"}}"#,
        ),
    );
    pinned(
        &anchor(Replaced {
            version: 3,
            pass: None,
            range: None,
            bytes: [9, 9],
            text: None,
            was: None,
        }),
        concat!(
            r#"{"version":2,"path":"docs/notes.md","range":"3:1-3:6","outdated":true,"#,
            r#""replaced":{"version":3,"bytes":[9,9]}}"#,
        ),
    );
}

#[test]
fn an_approval_carries_its_passage_and_where_it_falls() {
    pinned(
        &Approval {
            number: 2,
            author: "Jane".to_owned(),
            created_at: at("2026-11-17T10:06:00Z"),
            anchor: AnchorView {
                version: 2,
                path: Some("docs/notes.md".to_owned()),
                range: Some("3-4".to_owned()),
                projected: Some(Placed {
                    version: 3,
                    path: None,
                    range: Some("5-6".to_owned()),
                    bytes: Some([20, 41]),
                }),
                outdated: false,
                resolved: None,
                replaced: None,
            },
            excerpt: Some("First\nSecond".to_owned()),
        },
        concat!(
            r#"{"number":2,"author":"Jane","created_at":"2026-11-17T10:06:00Z","#,
            r#""anchor":{"version":2,"path":"docs/notes.md","range":"3-4","#,
            r#""projected":{"version":3,"range":"5-6","bytes":[20,41]},"outdated":false},"#,
            r#""excerpt":"First\nSecond"}"#,
        ),
    );
}

#[test]
fn how_far_a_file_was_read_carries_the_line_and_where_it_falls() {
    pinned(
        &ReadUntil {
            path: "docs/notes.md".to_owned(),
            author: "Jane".to_owned(),
            created_at: at("2026-11-17T10:07:00Z"),
            version: 2,
            line: 40,
            projected: Some(Placed {
                version: 3,
                path: None,
                range: Some("42".to_owned()),
                bytes: Some([900, 931]),
            }),
        },
        concat!(
            r#"{"path":"docs/notes.md","author":"Jane","created_at":"2026-11-17T10:07:00Z","#,
            r#""version":2,"line":40,"#,
            r#""projected":{"version":3,"range":"42","bytes":[900,931]}}"#,
        ),
    );
}

#[test]
fn taking_back_an_approval_or_a_read_line_names_what_was_taken_back() {
    pinned(
        &Unapproved {
            review: "R-1h4k2m9".to_owned(),
            approval: 2,
        },
        r#"{"review":"R-1h4k2m9","approval":2}"#,
    );
    pinned(
        &Unread {
            review: "R-1h4k2m9".to_owned(),
            path: "docs/notes.md".to_owned(),
            cleared: true,
        },
        r#"{"review":"R-1h4k2m9","path":"docs/notes.md","cleared":true}"#,
    );
}

/// A comment on the review as a whole names neither a file nor a range.
#[test]
fn an_anchor_on_the_review_carries_only_versions() {
    pinned(
        &AnchorView {
            version: 1,
            path: None,
            range: None,
            projected: Some(Placed {
                version: 1,
                path: None,
                range: None,
                bytes: None,
            }),
            outdated: false,
            resolved: None,
            replaced: None,
        },
        r#"{"version":1,"projected":{"version":1},"outdated":false}"#,
    );
}

#[test]
fn a_file_carries_its_source_and_maybe_its_html() {
    pinned(
        &FileReply {
            review: "R-1h4k2m9".to_owned(),
            version: 1,
            path: "docs/b.txt".to_owned(),
            source: "plain\n".to_owned(),
            html: Some("<pre><span data-s=\"0\" data-e=\"5\">plain</span>\n</pre>\n".to_owned()),
            headings: vec![],
        },
        concat!(
            r#"{"review":"R-1h4k2m9","version":1,"path":"docs/b.txt","source":"plain\n","#,
            r#""html":"<pre><span data-s=\"0\" data-e=\"5\">plain</span>\n</pre>\n"}"#,
        ),
    );
}

#[test]
fn a_markdown_file_carries_its_headings() {
    pinned(
        &FileReply {
            review: "R-1h4k2m9".to_owned(),
            version: 2,
            path: "docs/a.md".to_owned(),
            source: "A & B\n-----\n".to_owned(),
            html: Some(
                "<h2 id=\"a-b\"><span data-s=\"0\" data-e=\"5\">A &amp; B</span></h2>\n".to_owned(),
            ),
            headings: vec![Heading {
                level: 2,
                text: "A & B".to_owned(),
                anchor: "a-b".to_owned(),
            }],
        },
        concat!(
            r#"{"review":"R-1h4k2m9","version":2,"path":"docs/a.md","source":"A & B\n-----\n","#,
            r#""html":"<h2 id=\"a-b\"><span data-s=\"0\" data-e=\"5\">A &amp; B</span></h2>\n","#,
            r#""headings":[{"level":2,"text":"A & B","anchor":"a-b"}]}"#,
        ),
    );
}

#[test]
fn a_diff_places_its_changes_in_the_later_version() {
    pinned(
        &DiffView {
            review: "R-1h4k2m9".to_owned(),
            from: 2,
            to: 3,
            files: vec![FileDiff {
                path: "docs/notes.md".to_owned(),
                from: None,
                change: Change::Modified,
                binary: false,
                diff: "@@ -40,3 +40,3 @@\n".to_owned(),
                added: vec![[4113, 4148]],
                removed: vec![3980],
            }],
        },
        concat!(
            r#"{"review":"R-1h4k2m9","from":2,"to":3,"files":[{"path":"docs/notes.md","#,
            r#""change":"modified","diff":"@@ -40,3 +40,3 @@\n","added":[[4113,4148]],"#,
            r#""removed":[3980]}]}"#,
        ),
    );
}

#[test]
fn the_comment_actions_answer_what_they_did() {
    pinned(
        &Withdrawal {
            id: "R-1h4k2m9#1".to_owned(),
            withdrawn: Draft::Reply,
        },
        r#"{"id":"R-1h4k2m9#1","withdrawn":"reply"}"#,
    );
    pinned(
        &Resolved {
            id: "R-1h4k2m9#1".to_owned(),
            outcome: Resolution::AlreadyResolved,
        },
        r#"{"id":"R-1h4k2m9#1","outcome":"already_resolved"}"#,
    );
}

#[test]
fn the_pass_actions_answer_what_they_did() {
    pinned(
        &Started {
            review: "R-1h4k2m9".to_owned(),
            pass: Pass {
                number: 2,
                author: "Jane".to_owned(),
                created_at: at("2026-11-17T10:01:00Z"),
                version: 3,
                comments: vec![],
                message: None,
                conversation: None,
                ended: None,
            },
        },
        r#"{"review":"R-1h4k2m9","number":2,"author":"Jane","created_at":"2026-11-17T10:01:00Z","version":3}"#,
    );
    pinned(
        &Stopping {
            review: "R-1h4k2m9".to_owned(),
            kind: RunKind::Delegation,
            number: 2,
            stopping: true,
        },
        r#"{"review":"R-1h4k2m9","kind":"delegation","number":2,"stopping":true}"#,
    );
    pinned(
        &Settled {
            review: "R-1h4k2m9".to_owned(),
            endorsed: vec![4],
            referred: vec![5],
            dismissed: vec![],
        },
        r#"{"review":"R-1h4k2m9","endorsed":[4],"referred":[5],"dismissed":[]}"#,
    );
    pinned(
        &Recorded {
            review: "R-1h4k2m9".to_owned(),
            version: 4,
            recorded: true,
        },
        r#"{"review":"R-1h4k2m9","version":4,"recorded":true}"#,
    );
}

#[test]
fn an_error_is_its_message() {
    pinned(
        &ErrorBody {
            error: "No review R-1h4k2m9.".to_owned(),
        },
        r#"{"error":"No review R-1h4k2m9."}"#,
    );
}

/// A delegated review, and a comment it proposed, as a detail carries them, and
/// a profile a server offers.
#[test]
fn a_detail_carries_delegated_reviews_profiles_and_proposals() {
    pinned(
        &Delegation {
            number: 1,
            profile: "rfd".to_owned(),
            author: "Jane".to_owned(),
            created_at: at("2026-12-08T10:00:00Z"),
            version: 3,
            message: Some("Security.".to_owned()),
            conversation: Some("jp-c17650000000".to_owned()),
            ended: None,
        },
        concat!(
            r#"{"number":1,"profile":"rfd","author":"Jane","created_at":"2026-12-08T10:00:00Z","#,
            r#""version":3,"message":"Security.","conversation":"jp-c17650000000"}"#,
        ),
    );
    pinned(
        &Profile {
            name: "rfd".to_owned(),
            label: "RFD review".to_owned(),
            default: true,
        },
        r#"{"name":"rfd","label":"RFD review","default":true}"#,
    );
    pinned(
        &Proposal {
            delegation: 1,
            profile: "rfd".to_owned(),
            endorsed_at: None,
            referred_at: None,
            dismissed_at: None,
            shared: false,
        },
        r#"{"delegation":1,"profile":"rfd"}"#,
    );
    pinned(
        &Proposal {
            delegation: 1,
            profile: "rfd".to_owned(),
            endorsed_at: None,
            referred_at: Some(at("2026-12-08T10:05:00Z")),
            dismissed_at: None,
            shared: false,
        },
        r#"{"delegation":1,"profile":"rfd","referred_at":"2026-12-08T10:05:00Z"}"#,
    );
    pinned(
        &Proposal {
            delegation: 1,
            profile: "rfd".to_owned(),
            endorsed_at: None,
            referred_at: None,
            dismissed_at: Some(at("2026-12-08T10:05:00Z")),
            shared: true,
        },
        concat!(
            r#"{"delegation":1,"profile":"rfd","dismissed_at":"2026-12-08T10:05:00Z","#,
            r#""shared":true}"#,
        ),
    );
    pinned(
        &Counts {
            proposed: 2,
            draft: 0,
            open: 0,
            resolved: 0,
            dismissed: 1,
        },
        r#"{"proposed":2,"draft":0,"open":0,"resolved":0,"dismissed":1}"#,
    );
}

/// Plain blob-hash and null file entries round-trip without wrapping in an
/// object.
#[test]
fn file_entry_serializes_as_plain_value_unless_extra_fields_are_set() {
    pinned(
        &FileEntry::new(FileContent::Text("ab12".to_owned())),
        r#""ab12""#,
    );
    pinned(&FileEntry::new(FileContent::Absent), "null");
    pinned(
        &FileEntry::new(FileContent::Binary("cd34".to_owned())),
        r#"{"binary":"cd34"}"#,
    );
    pinned(
        &FileEntry {
            content: FileContent::Text("ab12".to_owned()),
            from: Some("src/old.rs".to_owned()),
            generated: true,
        },
        r#"{"blob":"ab12","from":"src/old.rs","generated":true}"#,
    );
    pinned(
        &FileEntry {
            content: FileContent::Absent,
            from: None,
            generated: true,
        },
        r#"{"generated":true}"#,
    );
}

#[test]
fn comparison_review_serializes_comparison_and_version_base() {
    pinned(
        &Head {
            comparison: Some(ComparisonRef {
                name: "branch".to_owned(),
                args: BTreeMap::from([("base".to_owned(), "main".to_owned())]),
            }),
            ..head()
        },
        concat!(
            r#"{"id":"R-1h4k2m9","title":"Notes","status":"open","#,
            r#""author":"Jane Doe <jane@example.com>","created_at":"2026-11-17T10:00:00Z","#,
            r#""files":["docs/notes.md"],"comparison":{"name":"branch","args":{"base":"main"}}}"#,
        ),
    );
    pinned(
        &Version {
            number: 2,
            label: None,
            created_at: at("2026-11-17T10:04:00Z"),
            base: Some(1),
            files: BTreeMap::new(),
        },
        r#"{"number":2,"created_at":"2026-11-17T10:04:00Z","base":1,"files":{}}"#,
    );
}

#[test]
fn file_diff_and_placed_serialize_rename_and_binary_fields() {
    pinned(
        &FileDiff {
            path: "src/new.rs".to_owned(),
            from: Some("src/old.rs".to_owned()),
            change: Change::Renamed,
            binary: false,
            diff: String::new(),
            added: vec![],
            removed: vec![],
        },
        concat!(
            r#"{"path":"src/new.rs","from":"src/old.rs","change":"renamed","diff":"","#,
            r#""added":[],"removed":[]}"#,
        ),
    );
    pinned(
        &FileDiff {
            path: "logo.png".to_owned(),
            from: None,
            change: Change::Modified,
            binary: true,
            diff: String::new(),
            added: vec![],
            removed: vec![],
        },
        r#"{"path":"logo.png","change":"modified","binary":true,"diff":"","added":[],"removed":[]}"#,
    );
    pinned(
        &Placed {
            version: 4,
            path: Some("src/new.rs".to_owned()),
            range: Some("3".to_owned()),
            bytes: Some([10, 20]),
        },
        r#"{"version":4,"path":"src/new.rs","range":"3","bytes":[10,20]}"#,
    );
}

/// A client reads what a newer server adds without failing.
#[test]
fn an_answer_with_a_field_this_crate_doesnt_know_still_reads() {
    let running: Running =
        serde_json::from_str(r#"{"number":2,"stoppable":false,"since":"later"}"#).unwrap();

    assert_eq!(running, Running {
        kind: RunKind::Pass,
        number: 2,
        conversation: None,
        stoppable: false,
    });
}

#[test]
fn the_vocabulary_is_written_in_snake_case() {
    pinned(&State::Closed, r#""closed""#);
    pinned(&Status::Resolved, r#""resolved""#);
    pinned(&Status::Proposed, r#""proposed""#);
    pinned(&RunKind::Delegation, r#""delegation""#);
    pinned(&Role::Assistant, r#""assistant""#);
    pinned(&Verdict::Defer, r#""defer""#);
    pinned(&Verdict::Answered, r#""answered""#);
    pinned(&Verdict::Suggest, r#""suggest""#);
    pinned(&Outcome::Interrupted, r#""interrupted""#);
    pinned(&Change::Deleted, r#""deleted""#);
    pinned(&Change::Renamed, r#""renamed""#);
    pinned(&Draft::Comment, r#""comment""#);
    pinned(&Resolution::Resolved, r#""resolved""#);
}
