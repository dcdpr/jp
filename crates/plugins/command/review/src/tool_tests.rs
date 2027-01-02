use std::fs::{self, File};

use camino::Utf8PathBuf;
use camino_tempfile::Utf8TempDir;
use jp_plugin::message::{OutputFormat, PathsInfo, WorkspaceInfo};
use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::{
    checkout::Checkout,
    delegation::{Answer, NewDelegation},
    model::{Comment, Refusal, Reply, Status},
    pass::NewPass,
    snapshot,
    store::Serving,
    suggestion::Suggestion,
    tests::test_support::{OTHER_KEY, ROOT_KEY},
};

/// What the file under review holds.
const SOURCE: &str = "# Title\n\nThe server binds to every interface.\nBy default.\n";

/// The conversation the review's first pass runs in.
const CONVERSATION: &str = "jp-c17629384710";

/// A workspace holding `docs/a.md`, and a review of it whose first pass is
/// running in [`CONVERSATION`], sending the reviewer's comment `R-...#1` on
/// line 3.
///
/// The pass runs as long as the returned [`File`], which holds its `.pass` lock
/// the way the process running a pass does, is kept.
fn reviewed() -> (Utf8TempDir, ReviewId, File) {
    let root = Utf8TempDir::new().unwrap();
    let store = Store::new(root.path().join(".user/review"));
    let (id, pass) = reviewed_in(root.path(), &store, None);

    (root, id, pass)
}

fn reviewed_in(root: &Utf8Path, store: &Store, checkout: Option<&Checkout>) -> (ReviewId, File) {
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/a.md"), SOURCE).unwrap();

    let at = now();
    let mut review = Review::new(
        "Review".to_owned(),
        "Jane Doe <jane@example.com>".to_owned(),
        at,
        vec!["docs/a.md".to_owned()],
    );
    let contents = snapshot::working_tree(root, &review.paths).unwrap();
    let (files, _) = snapshot::manifest(contents, &Options::default().generated());
    review.record(files, None, at);
    review.checkout = checkout.cloned();
    let id = store.create(&review, &[SOURCE]).unwrap();

    store
        .update(id, |review, _| {
            review
                .add_comment(NewComment {
                    role: Role::Reviewer,
                    author: "Jane Doe <jane@example.com>".to_owned(),
                    created_at: at,
                    content: Content {
                        anchor: Anchor {
                            version: 1,
                            target: Target::Range("docs/a.md".to_owned(), "3".parse().unwrap()),
                        },
                        body: "Loopback only.".to_owned(),
                        suggestion: None,
                        question: false,
                    },
                })
                .map_err(|refusal| refusal.message(id))?;
            review
                .submit(NewPass {
                    author: "Jane Doe <jane@example.com>".to_owned(),
                    created_at: at,
                    version: 1,
                    only: vec![],
                    message: None,
                    conversation: None,
                })
                .map_err(|refusal| refusal.message(id))?;
            review.passes.created(1, CONVERSATION);

            Ok::<_, String>(())
        })
        .unwrap();
    let pass = store.lock_pass(id).unwrap().unwrap();

    (id, pass)
}

fn init(root: &Utf8Path, options: Value) -> InitMessage {
    init_storing(root, &root.join(".user"), options)
}

fn init_storing(root: &Utf8Path, user: &Utf8Path, options: Value) -> InitMessage {
    let Value::Object(options) = options else {
        panic!("options are an object");
    };

    InitMessage {
        version: jp_plugin::PROTOCOL_VERSION,
        workspace: WorkspaceInfo {
            root: root.to_path_buf(),
            root_key: ROOT_KEY.to_owned(),
            storage: root.join(".jp"),
            id: "test".to_owned(),
        },
        paths: PathsInfo {
            user_workspace: Some(user.to_owned()),
            ..PathsInfo::default()
        },
        config: json!({}),
        options,
        args: vec![],
        log_level: 0,
        output_format: OutputFormat::Text,
        tool: None,
    }
}

fn call(name: &str, arguments: Value, conversation: &str) -> ToolCall {
    let Value::Object(arguments) = arguments else {
        panic!("arguments are an object");
    };

    ToolCall {
        action: ToolAction::Run,
        name: name.to_owned(),
        arguments,
        answers: Map::new(),
        options: Map::new(),
        access: None,
        conversation: conversation.to_owned(),
    }
}

/// Run a call from the review's conversation, with `options`.
fn run_with(root: &Utf8Path, options: Value, call: &ToolCall) -> Outcome {
    let init = init(root, options);
    let options = Options::read(&init.options).unwrap();

    run(&init, call, &options)
}

fn run_call(root: &Utf8Path, name: &str, arguments: Value) -> Outcome {
    run_with(root, json!({}), &call(name, arguments, CONVERSATION))
}

fn success(content: &str) -> Outcome {
    Outcome::Success {
        content: content.to_owned(),
    }
}

fn error(message: &str) -> Outcome {
    Outcome::Error {
        message: message.to_owned(),
        trace: vec![],
        transient: true,
    }
}

fn stored(root: &Utf8Path, id: ReviewId) -> Review {
    Store::new(root.join(".user/review")).peek(id).unwrap()
}

fn comment_of(review: &Review, number: u32) -> &Comment {
    review.comment(number).unwrap()
}

fn checkouts() -> (Utf8TempDir, Utf8PathBuf, Utf8PathBuf, Store) {
    let tmp = Utf8TempDir::new().unwrap();
    let main = tmp.path().join("main");
    let feature = tmp.path().join("feature");
    let store = Store::new(tmp.path().join("user/review"));

    (tmp, main, feature, store)
}

#[test]
fn every_tool_refuses_a_review_from_another_checkout() {
    let (tmp, main, feature, store) = checkouts();
    let recorded = Checkout {
        key: OTHER_KEY.to_owned(),
        name: "feature".to_owned(),
    };
    let (id, _pass) = reviewed_in(&feature, &store, Some(&recorded));
    fs::create_dir_all(main.join("docs")).unwrap();
    fs::write(main.join("docs/a.md"), "# Title\n\nAnother text.\n").unwrap();
    // `review_rename` checks that its destination exists before it reads the
    // review.
    fs::write(main.join("docs/b.md"), "# Title\n\nAnother text.\n").unwrap();
    let before = store.peek(id).unwrap();
    let init = init_storing(&main, &tmp.path().join("user"), json!({}));
    let from_main = |name: &str, arguments: Value| {
        run(
            &init,
            &call(name, arguments, CONVERSATION),
            &Options::default(),
        )
    };
    let refused = error(&format!(
        "{id} belongs to checkout `feature`, but this turn is running in checkout `main`. Files \
         in `main` are not under review; run passes for {id} from `feature`."
    ));
    let comment = format!("{id}#1");

    assert_eq!(
        from_main(
            "reply",
            json!({ "comment": comment, "verdict": "accept", "body": "Fixed.", "lines": "3" })
        ),
        refused
    );
    assert_eq!(
        from_main("apply", json!({ "comments": [comment] })),
        refused
    );
    assert_eq!(
        from_main(
            "comment",
            json!({ "review": id.to_string(), "path": "docs/a.md", "lines": "3", "body": "Note." })
        ),
        refused
    );
    assert_eq!(
        from_main("move", json!({ "comment": comment, "lines": "1" })),
        refused
    );
    assert_eq!(
        from_main(
            "rename",
            json!({ "review": id.to_string(), "from": "docs/a.md", "to": "docs/b.md" })
        ),
        refused
    );
    assert_eq!(
        from_main(
            "propose",
            json!({ "review": id.to_string(), "body": "A finding." })
        ),
        refused
    );
    assert_eq!(
        from_main(
            "propose",
            json!({ "review": id.to_string(), "comment": comment, "body": "A reply." })
        ),
        refused
    );
    assert_eq!(
        from_main("show", json!({ "review": id.to_string() })),
        refused
    );
    assert_eq!(
        from_main("diff", json!({ "review": id.to_string() })),
        refused
    );

    assert_eq!(store.peek(id).unwrap(), before);
    assert_eq!(
        fs::read_to_string(main.join("docs/a.md")).unwrap(),
        "# Title\n\nAnother text.\n"
    );
}

#[test]
fn tool_accepts_a_review_from_the_same_checkout() {
    let (tmp, main, _feature, store) = checkouts();
    let recorded = Checkout {
        key: ROOT_KEY.to_owned(),
        name: "main".to_owned(),
    };
    let (id, _pass) = reviewed_in(&main, &store, Some(&recorded));
    let init = init_storing(&main, &tmp.path().join("user"), json!({}));

    let outcome = run(
        &init,
        &call(
            "reply",
            json!({ "comment": format!("{id}#1"), "verdict": "decline", "body": "It is." }),
            CONVERSATION,
        ),
        &Options::default(),
    );

    assert_eq!(outcome, success(&format!("Replied to {id}#1, decline.")));
}

#[test]
fn a_review_started_by_a_tool_records_the_checkout_of_its_turn() {
    let (tmp, main, _feature, store) = checkouts();
    fs::create_dir_all(main.join("docs")).unwrap();
    fs::write(main.join("docs/a.md"), SOURCE).unwrap();
    let init = init_storing(&main, &tmp.path().join("user"), json!({}));

    let outcome = run(
        &init,
        &call("start", json!({ "files": ["docs/a.md"] }), CONVERSATION),
        &Options::default(),
    );

    assert!(matches!(outcome, Outcome::Success { .. }), "{outcome:?}");
    let started = store.list().unwrap();
    assert_eq!(
        started
            .into_iter()
            .map(|entry| entry.review.unwrap().checkout)
            .collect::<Vec<_>>(),
        [Some(Checkout {
            key: ROOT_KEY.to_owned(),
            name: "main".to_owned(),
        })]
    );
}

#[test]
fn a_reply_is_stored_with_its_verdict_and_its_pass() {
    let (root, id, _pass) = reviewed();

    let outcome = run_call(
        root.path(),
        "reply",
        json!({ "comment": format!("{id}#1"), "verdict": "accept", "body": " Fixed. " }),
    );

    assert_eq!(outcome, success(&format!("Replied to {id}#1, accept.")));
    let review = stored(root.path(), id);
    let reply = &comment_of(&review, 1).replies[0];
    assert_eq!(
        (
            reply.role,
            reply.author.as_str(),
            reply.body.as_str(),
            reply.verdict,
            reply.pass
        ),
        (
            Role::Assistant,
            "assistant",
            "Fixed.",
            Some(Verdict::Accept),
            Some(1)
        )
    );
}

/// The assistant rewrote the line the comment was on, and points at the words
/// it wrote, counted in the file as it is now.
#[test]
fn a_reply_says_where_it_made_its_change() {
    let (root, id, _pass) = reviewed();
    fs::write(
        root.path().join("docs/a.md"),
        "# Title\n\nThe server binds to loopback.\nBy default.\n",
    )
    .unwrap();

    let outcome = run_call(
        root.path(),
        "reply",
        json!({
            "comment": format!("{id}#1"),
            "verdict": "accept",
            "body": "Fixed.",
            "lines": "3",
            "quote": "loopback"
        }),
    );

    assert_eq!(
        outcome,
        success(&format!(
            "Replied to {id}#1, accept; the change is at docs/a.md:3:21-3:29."
        ))
    );
    let review = stored(root.path(), id);
    assert_eq!(review.latest().map(|latest| latest.number), Some(2));
    assert_eq!(
        comment_of(&review, 1).replies[0].change,
        Some(Anchor {
            version: 2,
            target: Target::Range("docs/a.md".to_owned(), "3:21-3:29".parse().unwrap()),
        })
    );
}

#[test]
fn an_answer_refers_to_its_lines_without_a_change() {
    let (root, id, _pass) = reviewed();

    let outcome = run_call(
        root.path(),
        "reply",
        json!({
            "comment": format!("{id}#1"),
            "verdict": "answered",
            "body": "Here.",
            "lines": "3",
            "quote": "every interface"
        }),
    );

    assert_eq!(
        outcome,
        success(&format!(
            "Replied to {id}#1, answered; it refers to docs/a.md:3:21-3:36."
        ))
    );
    let review = stored(root.path(), id);
    let reply = &comment_of(&review, 1).replies[0];
    assert_eq!(reply.change, None);
    assert_eq!(
        reply.reference,
        Some(Anchor {
            version: 1,
            target: Target::Range("docs/a.md".to_owned(), "3:21-3:36".parse().unwrap()),
        })
    );

    let shown = run_call(
        root.path(),
        "show",
        json!({ "review": id.to_string(), "comment": format!("{id}#1") }),
    );
    // The reply's heading carries the time it was written, from the clock, so
    // only the quoted reference under it is matched.
    let Outcome::Success { content } = shown else {
        panic!("{shown:?}");
    };
    assert!(
        content.contains("\nHere.\n\nRefers to docs/a.md:3:21-3:36:\n\n> every interface\n"),
        "{content}"
    );
}

#[test]
fn a_reply_suggests_a_change_without_making_it() {
    let (root, id, _pass) = reviewed();

    let outcome = run_call(
        root.path(),
        "reply",
        json!({
            "comment": format!("{id}#1"),
            "verdict": "suggest",
            "body": "It should say so.",
            "lines": "3",
            "quote": "every interface",
            "suggestion": "loopback"
        }),
    );

    assert_eq!(
        outcome,
        success(&format!(
            "Replied to {id}#1, suggest; it suggests a change to docs/a.md:3:21-3:36."
        ))
    );
    assert_eq!(
        fs::read_to_string(root.path().join("docs/a.md")).unwrap(),
        SOURCE
    );
    let review = stored(root.path(), id);
    let reply = &comment_of(&review, 1).replies[0];
    assert_eq!((&reply.change, &reply.reference), (&None, &None));
    assert_eq!(
        reply.suggestion,
        Some(Suggestion::new(
            Anchor {
                version: 1,
                target: Target::Range("docs/a.md".to_owned(), "3:21-3:36".parse().unwrap()),
            },
            "loopback".to_owned()
        ))
    );

    let shown = run_call(
        root.path(),
        "show",
        json!({ "review": id.to_string(), "comment": format!("{id}#1") }),
    );
    // The reply's heading carries the time it was written, from the clock, so
    // only the suggestion under it is matched.
    let Outcome::Success { content } = shown else {
        panic!("{shown:?}");
    };
    assert!(
        content.contains(
            "\nIt should say so.\n\nSuggests for docs/a.md:3:21-3:36, waiting for the \
             reviewer:\n\n```diff\n-every interface\n+loopback\n```\n"
        ),
        "{content}"
    );
}

#[test]
fn a_suggestion_needs_its_verdict_and_a_range() {
    let (root, id, _pass) = reviewed();
    let reply = |arguments: Value| run_call(root.path(), "reply", arguments);
    let comment = format!("{id}#1");

    assert_eq!(
        reply(json!({ "comment": comment, "verdict": "suggest", "body": "x", "lines": "3" })),
        error(
            "The verdict `suggest` requires `suggestion` and `lines`; to describe a change in \
             words instead, reply with verdict `ask`."
        )
    );
    assert_eq!(
        reply(
            json!({ "comment": comment, "verdict": "accept", "body": "x", "lines": "3", "suggestion": "y" })
        ),
        error(
            "`suggestion` can only be used with verdict `suggest` (or without a verdict on a \
             comment you opened). For other verdicts, edit the file directly and point at the \
             modified range with `lines`."
        )
    );
    assert_eq!(
        reply(json!({ "comment": comment, "verdict": "suggest", "body": "x", "suggestion": "y" })),
        error(
            "`suggestion` requires `lines` to identify the range to replace (and optionally \
             `quote` to narrow it to columns)."
        )
    );
    assert_eq!(
        reply(json!({ "comment": comment, "body": "x", "lines": "3", "suggestion": "y" })),
        error(&format!(
            "A reply to {id}#1, the reviewer's comment, needs a verdict: accept, amend, decline, \
             defer, ask, answered, or suggest."
        ))
    );
    assert_eq!(comment_of(&stored(root.path(), id), 1).replies, []
        as [Reply; 0]);
}

#[test]
fn a_suggestion_on_the_assistants_own_comment_takes_no_verdict() {
    let (root, id, _pass) = reviewed();
    let opened = run_call(
        root.path(),
        "comment",
        json!({ "review": id.to_string(), "path": "docs/a.md", "lines": "3", "body": "Loopback?" }),
    );
    let reply = |verdict: Option<&str>| {
        let mut arguments = json!({
            "comment": format!("{id}#2"),
            "body": "It should say so.",
            "lines": "3",
            "quote": "every interface",
            "suggestion": "loopback"
        });
        if let Some(verdict) = verdict {
            arguments["verdict"] = json!(verdict);
        }
        run_call(root.path(), "reply", arguments)
    };

    let with_verdict = reply(Some("suggest"));
    let without = reply(None);

    assert_eq!(opened, success(&format!("Opened {id}#2 on docs/a.md:3.")));
    assert_eq!(
        with_verdict,
        error(&format!(
            "{id}#2 was opened by the assistant, so a reply to it takes no verdict."
        ))
    );
    assert_eq!(
        without,
        success(&format!(
            "Replied to {id}#2; it suggests a change to docs/a.md:3:21-3:36."
        ))
    );
    assert_eq!(
        fs::read_to_string(root.path().join("docs/a.md")).unwrap(),
        SOURCE
    );
    let review = stored(root.path(), id);
    let replies = &comment_of(&review, 2).replies;
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].verdict, None);
    assert_eq!(
        replies[0].suggestion,
        Some(Suggestion::new(
            Anchor {
                version: 1,
                target: Target::Range("docs/a.md".to_owned(), "3:21-3:36".parse().unwrap()),
            },
            "loopback".to_owned()
        ))
    );
    assert_eq!(
        review
            .pending_suggestion(2)
            .map(|found| found.replacement.as_str()),
        Ok("loopback")
    );
}

#[test]
fn a_change_is_placed_by_its_lines() {
    let (root, id, _pass) = reviewed();
    let reply = |arguments: Value| run_call(root.path(), "reply", arguments);
    let comment = format!("{id}#1");

    assert_eq!(
        reply(json!({ "comment": comment, "verdict": "accept", "body": "x", "quote": "By" })),
        error("`path` and `quote` require `lines` to anchor the change or referenced passage.")
    );
    assert_eq!(
        reply(
            json!({ "comment": comment, "verdict": "accept", "body": "x", "path": "docs/b.md", "lines": "1" })
        ),
        error("`docs/b.md` is not a file in the review, which tracks docs/a.md.")
    );
    assert_eq!(
        comment_of(&stored(root.path(), id), 1).replies,
        [] as [Reply; 0],
        "a reply whose change can't be placed is not stored"
    );
}

#[test]
fn a_reply_to_the_reviewers_comment_needs_a_verdict() {
    let (root, id, _pass) = reviewed();

    let outcome = run_call(
        root.path(),
        "reply",
        json!({ "comment": format!("{id}#1"), "body": "Fixed." }),
    );

    assert_eq!(
        outcome,
        error(&format!(
            "A reply to {id}#1, the reviewer's comment, needs a verdict: accept, amend, decline, \
             defer, ask, answered, or suggest."
        ))
    );
}

#[test]
fn a_reply_is_refused_on_a_draft_or_a_missing_comment() {
    let (root, id, _pass) = reviewed();
    Store::new(root.path().join(".user/review"))
        .update(id, |review, _| {
            review
                .add_comment(NewComment {
                    role: Role::Reviewer,
                    author: "Jane".to_owned(),
                    created_at: now(),
                    content: Content {
                        anchor: Anchor {
                            version: 1,
                            target: Target::Review,
                        },
                        body: "Later.".to_owned(),
                        suggestion: None,
                        question: false,
                    },
                })
                .map_err(|refusal| refusal.message(id))
        })
        .unwrap();
    let reply = |number: u32| {
        run_call(
            root.path(),
            "reply",
            json!({ "comment": format!("{id}#{number}"), "verdict": "ask", "body": "Why?" }),
        )
    };

    assert_eq!(
        reply(2),
        error(&format!("{id}#2 is a draft, not yet sent."))
    );
    assert_eq!(reply(9), error(&format!("No comment {id}#9.")));
}

/// The assistant's edit carried the sentence the comment is on down a line, and
/// it moves the comment after it, counting lines in the file as it is now.
#[test]
fn the_assistant_moves_a_sent_comment_to_where_its_text_went() {
    let (root, id, _pass) = reviewed();
    fs::write(
        root.path().join("docs/a.md"),
        "# Title\n\nBy default.\nThe server binds to every interface.\n",
    )
    .unwrap();

    let outcome = run_call(
        root.path(),
        "move",
        json!({ "comment": format!("{id}#1"), "lines": "4", "quote": "every interface" }),
    );

    assert_eq!(
        outcome,
        success(&format!("Moved {id}#1 to docs/a.md:4:21-4:36."))
    );
    let review = stored(root.path(), id);
    let comment = comment_of(&review, 1);
    assert_eq!(comment.content.anchor, Anchor {
        version: 2,
        target: Target::Range("docs/a.md".to_owned(), "4:21-4:36".parse().unwrap()),
    });
    assert_eq!(
        comment
            .moves
            .iter()
            .map(|found| (found.role, found.author.as_str(), found.from.version))
            .collect::<Vec<_>>(),
        [(Role::Assistant, "assistant", 1)]
    );
}

#[test]
fn assistant_records_file_rename() {
    let (root, id, _pass) = reviewed();
    fs::rename(root.path().join("docs/a.md"), root.path().join("docs/b.md")).unwrap();

    let outcome = run_call(
        root.path(),
        "rename",
        json!({ "review": id.to_string(), "from": "docs/a.md", "to": "./docs/b.md" }),
    );

    assert_eq!(
        outcome,
        success(&format!(
            "Renamed docs/a.md to docs/b.md in {id} (version 2). The review tracks the file under \
             its new path. Refer to it by that path in subsequent calls."
        ))
    );
    let review = stored(root.path(), id);
    assert_eq!(review.paths, ["docs/b.md"]);
    assert_eq!(
        review
            .renames
            .iter()
            .map(|rename| (rename.role, rename.author.as_str(), rename.version))
            .collect::<Vec<_>>(),
        [(Role::Assistant, "assistant", 2)]
    );
    assert_eq!(comment_of(&review, 1).content.anchor, Anchor {
        version: 1,
        target: Target::Range("docs/b.md".to_owned(), "3".parse().unwrap()),
    });
}

#[test]
fn former_path_resolves_in_subsequent_tool_call() {
    let (root, id, _pass) = reviewed();
    fs::rename(root.path().join("docs/a.md"), root.path().join("docs/b.md")).unwrap();
    run_call(
        root.path(),
        "rename",
        json!({ "review": id.to_string(), "from": "docs/a.md", "to": "docs/b.md" }),
    );

    let outcome = run_call(
        root.path(),
        "comment",
        json!({ "review": id.to_string(), "path": "docs/a.md", "lines": "4", "body": "Vague." }),
    );

    assert_eq!(outcome, success(&format!("Opened {id}#2 on docs/b.md:4.")));
}

#[test]
fn rename_rejected_from_unbound_conversation_or_unreadable_file() {
    let (root, id, _pass) = reviewed();
    fs::rename(root.path().join("docs/a.md"), root.path().join("docs/b.md")).unwrap();
    let arguments = json!({ "review": id.to_string(), "from": "docs/a.md", "to": "docs/b.md" });

    let elsewhere = run_with(
        root.path(),
        json!({}),
        &call("rename", arguments.clone(), "jp-c17629380000"),
    );
    let mut unreadable = call("rename", arguments, CONVERSATION);
    unreadable.access = Some(json!({
        "fs": [{ "lexical_path": ".user", "read": true, "update": true, "create": true }]
    }));
    let unreadable = run_with(root.path(), json!({}), &unreadable);

    assert_eq!(
        elsewhere,
        error(&format!(
            "{id} runs its passes in {CONVERSATION}, and this call comes from jp-c17629380000."
        ))
    );
    assert!(
        matches!(&unreadable, Outcome::Error { message, .. }
            if message.starts_with("`rename` can't read docs/b.md: ")),
        "{unreadable:?}"
    );
    assert_eq!(stored(root.path(), id).paths, ["docs/a.md"]);
}

#[test]
fn the_assistant_does_not_move_a_draft() {
    let (root, id, _pass) = reviewed();
    Store::new(root.path().join(".user/review"))
        .update(id, |review, _| {
            review
                .add_comment(NewComment {
                    role: Role::Reviewer,
                    author: "Jane".to_owned(),
                    created_at: now(),
                    content: Content {
                        anchor: Anchor {
                            version: 1,
                            target: Target::Range("docs/a.md".to_owned(), "4".parse().unwrap()),
                        },
                        body: "Later.".to_owned(),
                        suggestion: None,
                        question: false,
                    },
                })
                .map_err(|refusal| refusal.message(id))
        })
        .unwrap();

    let outcome = run_call(
        root.path(),
        "move",
        json!({ "comment": format!("{id}#2"), "lines": "3" }),
    );

    assert_eq!(outcome, error(&format!("{id}#2 is a draft, not yet sent.")));
    assert_eq!(
        comment_of(&stored(root.path(), id), 2)
            .content
            .anchor
            .target,
        Target::Range("docs/a.md".to_owned(), "4".parse().unwrap())
    );
}

#[test]
fn a_body_longer_than_max_chars_is_refused() {
    let (root, id, _pass) = reviewed();
    let reply = call(
        "reply",
        json!({ "comment": format!("{id}#1"), "verdict": "decline", "body": "Twelve chars" }),
        CONVERSATION,
    );

    let outcome = run_with(root.path(), json!({ "max_chars": 11 }), &reply);

    assert_eq!(
        outcome,
        error(
            "`body` holds 12 characters, and a reply or comment holds at most 11. Say it in fewer \
             words."
        )
    );
    assert_eq!(comment_of(&stored(root.path(), id), 1).replies, []
        as [Reply; 0]);
}

#[test]
fn a_call_from_another_conversation_is_refused() {
    let (root, id, _pass) = reviewed();
    let arguments = json!({ "comment": format!("{id}#1"), "verdict": "accept", "body": "Done." });

    let elsewhere = run_with(
        root.path(),
        json!({}),
        &call("reply", arguments.clone(), "jp-c1"),
    );
    let nowhere = run_with(root.path(), json!({}), &call("reply", arguments, ""));

    assert_eq!(
        elsewhere,
        error(&format!(
            "{id} runs its passes in {CONVERSATION}, and this call comes from jp-c1."
        ))
    );
    assert_eq!(
        nowhere,
        error(&format!(
            "{id} runs its passes in {CONVERSATION}, and this call comes from no conversation."
        ))
    );
}

#[test]
fn a_comment_is_narrowed_to_its_quote() {
    let (root, id, _pass) = reviewed();

    let outcome = run_call(
        root.path(),
        "comment",
        json!({
            "review": id.to_string(),
            "path": "docs/a.md",
            "lines": "3-4",
            "quote": "every interface",
            "body": "Loopback?"
        }),
    );

    assert_eq!(
        outcome,
        success(&format!("Opened {id}#2 on docs/a.md:3:21-3:36."))
    );
    let review = stored(root.path(), id);
    let opened = comment_of(&review, 2);
    assert_eq!(
        (opened.role, opened.pass, opened.content.anchor.version),
        (Role::Assistant, Some(1), 1)
    );
    assert_eq!(
        opened.status(),
        Status::Open,
        "an assistant's comment awaits the reviewer"
    );
}

/// The assistant may have edited the file before commenting, and its lines
/// count in the file as it is now.
#[test]
fn a_comment_records_the_working_tree_it_counts_lines_in() {
    let (root, id, _pass) = reviewed();
    fs::write(
        root.path().join("docs/a.md"),
        "# Title\n\nIntro.\n\nThe server binds to loopback.\n",
    )
    .unwrap();

    let outcome = run_call(
        root.path(),
        "comment",
        json!({ "review": id.to_string(), "path": "./docs/a.md", "lines": "5", "body": "Say why." }),
    );

    assert_eq!(outcome, success(&format!("Opened {id}#2 on docs/a.md:5.")));
    let review = stored(root.path(), id);
    assert_eq!(review.latest().map(|latest| latest.number), Some(2));
    assert_eq!(comment_of(&review, 2).content.anchor.version, 2);
}

#[test]
fn a_comment_on_the_review_or_a_file_needs_no_lines() {
    let (root, id, _pass) = reviewed();

    let on_review = run_call(
        root.path(),
        "comment",
        json!({ "review": id.to_string(), "body": "Two ids." }),
    );
    let on_file = run_call(
        root.path(),
        "comment",
        json!({ "review": id.to_string(), "path": "docs/a.md", "body": "Long." }),
    );

    assert_eq!(on_review, success(&format!("Opened {id}#2 on the review.")));
    assert_eq!(on_file, success(&format!("Opened {id}#3 on docs/a.md.")));
}

#[test]
fn a_place_the_review_does_not_hold_is_refused() {
    let (root, id, _pass) = reviewed();
    let comment = |arguments: Value| run_call(root.path(), "comment", arguments);
    let review = id.to_string();

    assert_eq!(
        comment(json!({ "review": review, "lines": "3", "body": "x" })),
        error("`lines` needs `path`, the file they are in.")
    );
    assert_eq!(
        comment(json!({ "review": review, "path": "docs/a.md", "quote": "x", "body": "x" })),
        error("`quote` narrows `lines`; give `lines` too.")
    );
    assert_eq!(
        comment(json!({ "review": review, "path": "docs/b.md", "body": "x" })),
        error("`docs/b.md` is not a file in the review, which tracks docs/a.md.")
    );
    assert_eq!(
        comment(json!({ "review": review, "path": "docs/a.md", "lines": "9", "body": "x" })),
        error("docs/a.md:9 lies outside docs/a.md as version 1 holds it.")
    );
    assert_eq!(
        comment(json!({ "review": review, "path": "docs/a.md", "lines": "3:1-3:4", "body": "x" })),
        error(
            "`lines` takes a line, `42`, or lines, `42-45`, not `3:1-3:4`; narrow them to the \
             text you mean with `quote`."
        )
    );
    assert_eq!(
        comment(
            json!({ "review": review, "path": "docs/a.md", "lines": "3", "quote": "in", "body": "x" })
        ),
        error("`quote` occurs 2 times in lines 3; quote more of the line to name one of them.")
    );
}

#[test]
fn arguments_that_do_not_fit_the_tool_are_refused() {
    let (root, id, _pass) = reviewed();

    let outcome = run_call(root.path(), "comment", json!({ "review": id.to_string() }));

    assert_eq!(
        outcome,
        error("The arguments don't fit the tool: missing field `body`.")
    );
}

#[test]
fn an_unknown_tool_and_a_preview_are_refused() {
    let (root, _, _pass) = reviewed();
    let mut preview = call("reply", json!({}), CONVERSATION);
    preview.action = ToolAction::FormatArguments;

    assert_eq!(
        run_call(root.path(), "resolve", json!({})),
        error(
            "`jp review` serves no tool named `resolve`. It serves: apply, comment, diff, move, \
             propose, rename, reply, show, start."
        )
    );
    assert_eq!(
        run_with(root.path(), json!({}), &preview),
        error(
            "`reply` has no preview of its own; style its parameters as `function_call` or `json` \
             rather than `tool`."
        )
    );
}

/// A store inside the workspace is held to the call's access policy, as the
/// files a tool writes there are the workspace's.
#[test]
fn a_store_inside_the_workspace_is_held_to_the_access_policy() {
    let (root, id, pass) = reviewed();
    let user = root.path().join(".user/review");
    let inside = root.path().join("reviews");
    drop(pass);
    fs::rename(&user, &inside).unwrap();
    let _pass = Store::new(inside.clone()).lock_pass(id).unwrap().unwrap();
    let options = json!({ "dir": "reviews" });
    let mut reply = call(
        "reply",
        json!({ "comment": format!("{id}#1"), "verdict": "accept", "body": "Done." }),
        CONVERSATION,
    );

    reply.access = Some(json!({ "fs": [{ "lexical_path": "docs", "read": true }] }));
    let denied = run_with(root.path(), options.clone(), &reply);
    assert!(
        matches!(&denied, Outcome::Error { message, .. }
            if message.starts_with("`reply` can't write to the review store: ")),
        "{denied:?}"
    );

    reply.access = Some(json!({
        "fs": [{ "lexical_path": "reviews", "read": true, "update": true }]
    }));
    let allowed = run_with(root.path(), options, &reply);
    assert_eq!(allowed, success(&format!("Replied to {id}#1, accept.")));
    assert_eq!(
        Store::new(inside)
            .peek(id)
            .unwrap()
            .comment(1)
            .unwrap()
            .replies
            .len(),
        1
    );
}

/// A reply saying where its change is records the working tree as a version,
/// whose blobs are new files in the store, so it needs `create` there.
#[test]
fn a_reply_that_records_a_version_needs_to_create_in_the_store() {
    let (root, id, pass) = reviewed();
    let inside = root.path().join("reviews");
    drop(pass);
    fs::rename(root.path().join(".user/review"), &inside).unwrap();
    let _pass = Store::new(inside.clone()).lock_pass(id).unwrap().unwrap();
    fs::write(
        root.path().join("docs/a.md"),
        "# Title\n\nThe server binds to loopback.\nBy default.\n",
    )
    .unwrap();
    let without_create = |arguments: Value| {
        let mut reply = call("reply", arguments, CONVERSATION);
        reply.access = Some(json!({
            "fs": [
                { "lexical_path": "reviews", "read": true, "update": true },
                { "lexical_path": "docs", "read": true }
            ]
        }));
        run_with(root.path(), json!({ "dir": "reviews" }), &reply)
    };

    let pointing = without_create(json!({
        "comment": format!("{id}#1"),
        "verdict": "accept",
        "body": "Fixed.",
        "lines": "3"
    }));
    assert!(
        matches!(&pointing, Outcome::Error { message, .. }
            if message.starts_with("`reply` can't write to the review store: ")),
        "{pointing:?}"
    );
    let review = Store::new(inside.clone()).peek(id).unwrap();
    assert_eq!(review.latest().map(|latest| latest.number), Some(1));
    assert_eq!(comment_of(&review, 1).replies, [] as [Reply; 0]);

    let plain = without_create(
        json!({ "comment": format!("{id}#1"), "verdict": "accept", "body": "Fixed." }),
    );
    assert_eq!(plain, success(&format!("Replied to {id}#1, accept.")));
}

/// The conversation the passes run in reads what passes sent, and not what the
/// reviewer hasn't: proposals, drafts, draft replies, and delegated reviews.
/// The delegate's conversation reads it all.
#[test]
fn the_authors_conversation_reads_only_what_was_sent() {
    let (root, id, pass) = reviewed();
    drop(pass);
    let store = Store::new(root.path().join(".user/review"));
    let on_review = |body: &str| NewComment {
        role: Role::Reviewer,
        author: "Jane Doe <jane@example.com>".to_owned(),
        created_at: now(),
        content: Content {
            anchor: Anchor {
                version: 1,
                target: Target::Review,
            },
            body: body.to_owned(),
            suggestion: None,
            question: false,
        },
    };
    store
        .update(id, |review, _| {
            let refused = |refusal: Refusal| refusal.message(id);
            review.passes.interrupt(now());
            review
                .add_comment(on_review("Unsent draft."))
                .map_err(refused)?;
            review
                .reply(1, "Jane".to_owned(), now(), "Unsent reply.".to_owned())
                .map_err(refused)?;
            review
                .delegate(NewDelegation {
                    profile: "rfd".to_owned(),
                    author: "Jane".to_owned(),
                    created_at: now(),
                    version: 1,
                    message: None,
                })
                .map_err(refused)?;
            review.delegations.created(1, "jp-c-delegate");
            review
                .propose(1, on_review("Unread proposal."))
                .map_err(refused)?;
            review.delegations.interrupt(now());
            Ok::<_, String>(())
        })
        .unwrap();
    let show = |conversation: &str, comment: Option<String>| {
        let mut arguments = json!({ "review": id.to_string() });
        if let Some(comment) = comment {
            arguments["comment"] = json!(comment);
        }
        match run_with(
            root.path(),
            json!({}),
            &call("show", arguments, conversation),
        ) {
            Outcome::Success { content } => content,
            other => format!("{other:?}"),
        }
    };

    let author = show(CONVERSATION, None);
    let delegate = show("jp-c-delegate", None);

    assert!(author.contains("Loopback only."), "{author}");
    for hidden in [
        "Unsent draft.",
        "Unsent reply.",
        "Unread proposal.",
        "Delegated review",
    ] {
        assert!(!author.contains(hidden), "{hidden} in:\n{author}");
        assert!(delegate.contains(hidden), "{hidden} not in:\n{delegate}");
    }
    assert_eq!(
        show(CONVERSATION, Some(format!("{id}#3"))),
        format!("{:?}", error(&format!("{id} holds no comment {id}#3.")))
    );

    // A record naming the passes' conversation a delegate's too still reads as
    // the passes'.
    store
        .update(id, |review, _| {
            review
                .delegations
                .delegates
                .insert("security".to_owned(), CONVERSATION.to_owned());
            Ok::<_, String>(())
        })
        .unwrap();
    let both = show(CONVERSATION, None);
    assert!(!both.contains("Unread proposal."), "{both}");
}

/// A read tool writes nothing, even where a pass was left without an outcome:
/// recording it as interrupted is left to the next writer.
#[test]
fn reading_a_review_leaves_a_run_left_running_as_it_is() {
    let (root, id, pass) = reviewed();
    // The process running the pass is gone.
    drop(pass);
    let before = stored(root.path(), id);

    let shown = run_with(
        root.path(),
        json!({}),
        &call("show", json!({ "review": id.to_string() }), CONVERSATION),
    );

    assert!(matches!(shown, Outcome::Success { .. }), "{shown:?}");
    assert_eq!(stored(root.path(), id), before);
}

/// A workspace holding `docs/a.md`, and a review of it whose first pass is
/// running in [`CONVERSATION`] and sends three suggestions: #1 replaces `every
/// interface` with `loopback`, #2 deletes `By default.`, and #3, overlapping
/// #1, replaces `interface` with `network`.
fn suggested() -> (Utf8TempDir, ReviewId, File) {
    let root = Utf8TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("docs")).unwrap();
    fs::write(root.path().join("docs/a.md"), SOURCE).unwrap();

    let store = Store::new(root.path().join(".user/review"));
    let at = now();
    let mut review = Review::new(
        "Review".to_owned(),
        "Jane Doe <jane@example.com>".to_owned(),
        at,
        vec!["docs/a.md".to_owned()],
    );
    let contents = snapshot::working_tree(root.path(), &review.paths).unwrap();
    let (files, _) = snapshot::manifest(contents, &Options::default().generated());
    review.record(files, None, at);
    let id = store.create(&review, &[SOURCE]).unwrap();
    let suggestion = |range: &str, replacement: &str| NewComment {
        role: Role::Reviewer,
        author: "Jane Doe <jane@example.com>".to_owned(),
        created_at: at,
        content: Content {
            anchor: Anchor {
                version: 1,
                target: Target::Range("docs/a.md".to_owned(), range.parse().unwrap()),
            },
            body: String::new(),
            suggestion: Some(replacement.to_owned()),
            question: false,
        },
    };

    store
        .update(id, |review, _| {
            let refused = |refusal: Refusal| refusal.message(id);
            review
                .add_comment(suggestion("3:21-3:36", "loopback"))
                .map_err(refused)?;
            review
                .add_comment(suggestion("4:1-4:12", ""))
                .map_err(refused)?;
            review
                .add_comment(suggestion("3:27-3:36", "network"))
                .map_err(refused)?;
            review
                .submit(NewPass {
                    author: "Jane Doe <jane@example.com>".to_owned(),
                    created_at: at,
                    version: 1,
                    only: vec![],
                    message: None,
                    conversation: None,
                })
                .map_err(refused)?;
            review.passes.created(1, CONVERSATION);

            Ok::<_, String>(())
        })
        .unwrap();
    let pass = store.lock_pass(id).unwrap().unwrap();

    (root, id, pass)
}

/// Suggestions apply in one call: each that can is written and accepted,
/// pointing at its new text, and each that can't is reported without stopping
/// the rest.
#[test]
fn suggestions_apply_in_one_call_and_each_failure_stands_alone() {
    let (root, id, _pass) = suggested();

    let outcome = run_call(
        root.path(),
        "apply",
        json!({ "comments": [
            format!("{id}#1"), format!("{id}#2"), format!("{id}#3"), format!("{id}#9")
        ] }),
    );

    assert_eq!(
        outcome,
        success(&format!(
            "Applied {id}#1; the change is at docs/a.md:3:21-3:29.\nApplied {id}#2, which deletes \
             its text.\nDidn't apply {id}#3: its text overlaps {id}#1, which applied \
             first.\nDidn't apply {id}#9: No comment {id}#9."
        ))
    );
    assert_eq!(
        fs::read_to_string(root.path().join("docs/a.md")).unwrap(),
        "# Title\n\nThe server binds to loopback.\n\n"
    );
    let review = stored(root.path(), id);
    let accepted = &comment_of(&review, 1).replies[0];
    assert_eq!(accepted.verdict, Some(Verdict::Accept));
    assert_eq!(accepted.body, "Applied as suggested.");
    assert_eq!(
        accepted.change.as_ref().map(|change| change.version),
        review.latest().map(|latest| latest.number)
    );
    assert_eq!(comment_of(&review, 2).replies[0].change, None);
    assert_eq!(comment_of(&review, 3).replies, []);
}

/// A suggestion whose text changed since it was written isn't applied, and a
/// call that applies nothing fails, leaving the file as it was.
#[test]
fn a_suggestion_on_changed_text_is_refused() {
    let (root, id, _pass) = suggested();
    fs::write(
        root.path().join("docs/a.md"),
        "# Title\n\nThe server binds to every interface.\nBy design.\n",
    )
    .unwrap();

    let changed = run_call(
        root.path(),
        "apply",
        json!({ "comments": [format!("{id}#2")] }),
    );

    assert_eq!(
        changed,
        error(&format!(
            "Didn't apply {id}#2: the text it replaces changed since it was written; make the \
             change by hand, or say why not."
        ))
    );
    assert_eq!(
        fs::read_to_string(root.path().join("docs/a.md")).unwrap(),
        "# Title\n\nThe server binds to every interface.\nBy design.\n"
    );
}

/// A workspace holding `docs/a.md`, and a review of it whose first pass is
/// running in [`CONVERSATION`] and sends suggestion #1, which replaces `every
/// interface` with `loopback`: a delegated review proposed it, and the reviewer
/// referred it.
fn referred() -> (Utf8TempDir, ReviewId, File) {
    let root = Utf8TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("docs")).unwrap();
    fs::write(root.path().join("docs/a.md"), SOURCE).unwrap();

    let store = Store::new(root.path().join(".user/review"));
    let at = now();
    let mut review = Review::new(
        "Review".to_owned(),
        "Jane Doe <jane@example.com>".to_owned(),
        at,
        vec!["docs/a.md".to_owned()],
    );
    let contents = snapshot::working_tree(root.path(), &review.paths).unwrap();
    let (files, _) = snapshot::manifest(contents, &Options::default().generated());
    review.record(files, None, at);
    let id = store.create(&review, &[SOURCE]).unwrap();

    store
        .update(id, |review, _| {
            let refused = |refusal: Refusal| refusal.message(id);
            review
                .delegate(NewDelegation {
                    profile: "rfd".to_owned(),
                    author: "Jane Doe <jane@example.com>".to_owned(),
                    created_at: at,
                    version: 1,
                    message: None,
                })
                .map_err(refused)?;
            review
                .propose(1, NewComment {
                    role: Role::Reviewer,
                    author: "rfd".to_owned(),
                    created_at: at,
                    content: Content {
                        anchor: Anchor {
                            version: 1,
                            target: Target::Range(
                                "docs/a.md".to_owned(),
                                "3:21-3:36".parse().unwrap(),
                            ),
                        },
                        body: String::new(),
                        suggestion: Some("loopback".to_owned()),
                        question: false,
                    },
                })
                .map_err(refused)?;
            review.delegations.interrupt(at);
            review
                .answer_proposal(1, Answer::Refer, at, None)
                .map_err(refused)?;
            review
                .submit(NewPass {
                    author: "Jane Doe <jane@example.com>".to_owned(),
                    created_at: at,
                    version: 1,
                    only: vec![],
                    message: None,
                    conversation: None,
                })
                .map_err(refused)?;
            review.passes.created(1, CONVERSATION);

            Ok::<_, String>(())
        })
        .unwrap();
    let pass = store.lock_pass(id).unwrap().unwrap();

    (root, id, pass)
}

/// `review_apply` refuses a referred suggestion until the assistant has replied
/// with an evaluation and the reviewer asks for the change in the thread.
#[test]
fn a_referred_suggestion_applies_only_after_it_was_evaluated() {
    let (root, id, _pass) = referred();
    let file = root.path().join("docs/a.md");
    let apply = || {
        run_call(
            root.path(),
            "apply",
            json!({ "comments": [format!("{id}#1")] }),
        )
    };

    let unevaluated = apply();
    let untouched = fs::read_to_string(&file).unwrap();
    let evaluated = run_call(
        root.path(),
        "reply",
        json!({ "comment": format!("{id}#1"), "verdict": "ask", "body": "It holds. Apply it?" }),
    );
    Store::new(root.path().join(".user/review"))
        .update(id, |review, _| {
            let refused = |refusal: Refusal| refusal.message(id);
            review.passes.interrupt(now());
            review
                .reply(1, "Jane".to_owned(), now(), "Apply it.".to_owned())
                .map_err(refused)?;
            review
                .submit(NewPass {
                    author: "Jane".to_owned(),
                    created_at: now(),
                    version: 1,
                    only: vec![],
                    message: None,
                    conversation: None,
                })
                .map_err(refused)?;

            Ok::<_, String>(())
        })
        .unwrap();
    let asked = apply();

    assert_eq!(
        unevaluated,
        error(&format!(
            "Didn't apply {id}#1: the reviewer referred it for you to evaluate first; reply with \
             `review_reply`, and apply it once the reviewer asks for the change."
        ))
    );
    assert_eq!(untouched, SOURCE);
    assert_eq!(evaluated, success(&format!("Replied to {id}#1, ask.")));
    assert_eq!(
        asked,
        success(&format!(
            "Applied {id}#1; the change is at docs/a.md:3:21-3:29."
        ))
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "# Title\n\nThe server binds to loopback.\nBy default.\n"
    );
}

/// A workspace holding `docs/a.md`, with no review.
fn unreviewed() -> Utf8TempDir {
    let root = Utf8TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("docs")).unwrap();
    fs::write(root.path().join("docs/a.md"), SOURCE).unwrap();

    root
}

/// Run `call` the way the host does, the reviewer being Jane.
fn run_as_jane(root: &Utf8Path, call: &ToolCall) -> Outcome {
    let mut init = init(root, json!({}));
    init.config = json!({ "user": { "name": "Jane Doe <jane@example.com>" } });
    let options = Options::read(&init.options).unwrap();

    run(&init, call, &options)
}

fn reviews(root: &Utf8Path) -> Vec<ReviewId> {
    Store::new(root.join(".user/review"))
        .list()
        .unwrap()
        .into_iter()
        .map(|entry| entry.id)
        .collect()
}

/// The conversation that calls `review_start` is the one the reviewer's passes
/// run in, so its tool calls are the review's from the start.
#[test]
fn a_review_started_by_the_assistant_is_bound_to_its_conversation() {
    let root = unreviewed();

    let outcome = run_as_jane(
        root.path(),
        &call("start", json!({ "files": ["./docs/a.md"] }), CONVERSATION),
    );

    let [id] = reviews(root.path())[..] else {
        panic!("one review is started");
    };
    assert_eq!(
        outcome,
        success(&format!(
            "Started {id} of docs/a.md, at version 1; its passes run in this conversation.\nNo \
             `jp review serve` runs for this workspace's reviews; the reviewer starts one with \
             `jp review serve`, then opens it with `jp review open {id}`."
        ))
    );
    let review = stored(root.path(), id);
    assert_eq!(
        (
            review.passes.conversation.as_deref(),
            review.author.as_str(),
            review.title.as_str()
        ),
        (
            Some(CONVERSATION),
            "Jane Doe <jane@example.com>",
            "docs/a.md"
        )
    );

    let comment = json!({ "review": id.to_string(), "body": "Read the second half first." });
    let from_elsewhere = run_with(
        root.path(),
        json!({}),
        &call("comment", comment.clone(), "jp-c1"),
    );
    let from_its_own = run_call(root.path(), "comment", comment);
    assert_eq!(
        from_elsewhere,
        error(&format!(
            "{id} runs its passes in {CONVERSATION}, and this call comes from jp-c1."
        ))
    );
    assert_eq!(
        from_its_own,
        success(&format!("Opened {id}#1 on the review."))
    );
}

#[test]
fn a_review_started_with_a_server_running_answers_with_its_address() {
    let root = unreviewed();
    let store = Store::new(root.path().join(".user/review"));
    let Serving::Claimed(_server) = store.claim_server().unwrap() else {
        panic!("no server runs yet");
    };
    store.serving_at("http://127.0.0.1:3001").unwrap();

    let outcome = run_as_jane(
        root.path(),
        &call(
            "start",
            json!({ "files": ["docs/a.md"], "title": "The title" }),
            CONVERSATION,
        ),
    );

    let [id] = reviews(root.path())[..] else {
        panic!("one review is started");
    };
    assert_eq!(
        outcome,
        success(&format!(
            "Started {id} of docs/a.md, at version 1; its passes run in this conversation.\nThe \
             reviewer reads it at http://127.0.0.1:3001/reviews/{id}."
        ))
    );
    assert_eq!(stored(root.path(), id).title, "The title");
}

/// Each refusal leaves the store without a review, so a call the assistant
/// corrects starts the only one.
#[test]
fn a_review_is_not_started_without_a_conversation_files_or_read_access() {
    let root = unreviewed();
    let files = json!({ "files": ["docs/a.md"] });

    let nowhere = run_as_jane(root.path(), &call("start", files.clone(), ""));
    let nothing = run_as_jane(
        root.path(),
        &call("start", json!({ "files": [] }), CONVERSATION),
    );
    let missing = run_as_jane(
        root.path(),
        &call("start", json!({ "files": ["docs/b.md"] }), CONVERSATION),
    );
    let mut unreadable = call("start", files, CONVERSATION);
    unreadable.access = Some(json!({
        "fs": [{ "lexical_path": ".user", "read": true, "update": true, "create": true }]
    }));
    let unreadable = run_as_jane(root.path(), &unreadable);

    assert_eq!(
        nowhere,
        error(
            "`start` binds the review to the conversation it is called from, and this call comes \
             from none."
        )
    );
    assert_eq!(nothing, error("`files` names no file to review."));
    assert_eq!(missing, error("No file at docs/b.md."));
    assert!(
        matches!(&unreadable, Outcome::Error { message, .. }
            if message.starts_with("`start` can't read docs/a.md: ")),
        "{unreadable:?}"
    );
    assert_eq!(reviews(root.path()), []);
}

#[test]
fn whole_lines_are_a_line_or_a_range_of_them() {
    assert_eq!(
        whole_lines("42-45"),
        Ok(Range::Lines {
            first: 42,
            last: 45
        })
    );
    assert!(whole_lines("x").is_err());
}

#[test]
fn a_body_is_trimmed_and_bounded() {
    assert_eq!(bounded(" ok ", 2), Ok("ok".to_owned()));
    assert_eq!(bounded("éé", 2), Ok("éé".to_owned()));
    assert_eq!(bounded(" ", 2), Err("`body` is empty.".to_owned()));
}
