//! Integration tests for CLI commands operating on reviews across workspace
//! checkouts sharing a user-local store.

use jp_plugin::message::{RootInfo, RootsResponse};
use pretty_assertions::assert_eq;

use super::{
    test_support::{OTHER_KEY, root_info},
    *,
};

fn checkouts() -> (Utf8TempDir, Utf8PathBuf, Utf8PathBuf) {
    let tmp = Utf8TempDir::new().unwrap();
    let main = tmp.path().join("main");
    let feature = tmp.path().join("feature");
    fs::create_dir_all(main.join("docs")).unwrap();
    fs::create_dir_all(feature.join("docs")).unwrap();
    fs::write(main.join("docs/a.md"), SOURCE).unwrap();
    fs::write(feature.join("docs/a.md"), SOURCE).unwrap();

    (tmp, main, feature)
}

fn init_in(root: &Utf8Path, key: &str, args: &[&str], options: Map<String, Value>) -> Step {
    let mut init = init_message(root, args, OutputFormat::Text, options);
    init.workspace.root_key = key.to_owned();
    init.paths.user_workspace = Some(root.parent().unwrap().join("user"));

    Step::Send(HostToPlugin::Init(Box::new(init)))
}

fn listed(roots: Vec<RootInfo>) -> Step {
    Step::Send(HostToPlugin::Roots(RootsResponse {
        id: Some("checkouts".to_owned()),
        data: roots,
    }))
}

fn list_roots_count(messages: &[PluginToHost]) -> usize {
    messages
        .iter()
        .filter(|message| matches!(message, PluginToHost::ListRoots(_)))
        .count()
}

fn start_in(root: &Utf8Path, key: &str) -> String {
    let ran = ran(&session(vec![init_in(
        root,
        key,
        &["start", "docs/a.md"],
        Map::new(),
    )]));
    assert_eq!((ran.code, ran.reason), (0, None));

    ran.text.split_once(':').unwrap().0.to_owned()
}

fn commented_in(root: &Utf8Path, key: &str) -> String {
    let id = start_in(root, key);
    let place = ["comment", &id, "--at", "docs/a.md:3:1-3:6", "Name it."];
    let ran = ran(&session(vec![init_in(root, key, &place, Map::new())]));
    assert_eq!((ran.code, ran.reason), (0, None));

    id
}

fn review_dir(tmp: &Utf8Path, id: &str) -> Utf8PathBuf {
    tmp.join("user/review").join(id.trim_start_matches("R-"))
}

fn review(tmp: &Utf8Path, id: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(review_dir(tmp, id).join("review.json")).unwrap())
        .unwrap()
}

fn recorded(tmp: &Utf8Path, id: &str) -> Value {
    review(tmp, id)["checkout"].clone()
}

fn clear_checkout(tmp: &Utf8Path, id: &str) {
    Store::new(tmp.join("user/review"))
        .update(id.parse().unwrap(), |review, _| {
            review.checkout = None;
            Ok::<_, String>(())
        })
        .unwrap();
    assert_eq!(recorded(tmp, id), Value::Null);
}

fn main_checkout() -> Value {
    json!({ "key": "3fa9c1d27b604e18", "name": "main" })
}

fn feature_checkout() -> Value {
    json!({ "key": "b81e07c45a92df36", "name": "feature" })
}

#[test]
fn start_records_checkout_and_ls_includes_its_name() {
    let (tmp, main, _feature) = checkouts();

    let id = start_in(&main, ROOT_KEY);

    assert_eq!(recorded(tmp.path(), &id), main_checkout());
    let mut listing = init_message(&main, &["ls"], OutputFormat::Json, Map::new());
    listing.paths.user_workspace = Some(tmp.path().join("user"));
    let listing: Value = serde_json::from_str(&run_init(listing).text).unwrap();
    assert_eq!(listing[0]["checkout"], "main");
}

#[test]
fn comment_from_another_checkout_reads_review_checkout_files() {
    let (tmp, main, feature) = checkouts();
    let id = start_in(&feature, OTHER_KEY);
    fs::write(
        feature.join("docs/a.md"),
        format!("{SOURCE}A line only feature has.\n"),
    )
    .unwrap();
    let place = ["comment", &id, "--at", "docs/a.md:5", "Why?"];

    let messages = session(vec![
        init_in(&main, ROOT_KEY, &place, Map::new()),
        listed(vec![
            root_info(ROOT_KEY, &main),
            root_info(OTHER_KEY, &feature),
        ]),
    ]);

    let placed = ran(&messages);
    assert_eq!(
        (placed.code, placed.reason, placed.text),
        (0, None, format!("{id}#1\n"))
    );
    assert_eq!(list_roots_count(&messages), 1);
    let stored = review(tmp.path(), &id);
    assert_eq!(stored["versions"].as_array().unwrap().len(), 2);
    assert_eq!(
        stored["comments"][0]["anchor"],
        json!({ "version": 2, "path": "docs/a.md", "range": "5" })
    );
    assert_eq!(
        recorded(tmp.path(), &id),
        feature_checkout(),
        "checkout ownership should remain unchanged"
    );
}

#[test]
fn anchor_commands_from_another_checkout_read_review_checkout_files() {
    let (tmp, main, feature) = checkouts();
    let id = commented_in(&feature, OTHER_KEY);
    fs::write(
        feature.join("docs/a.md"),
        format!("{SOURCE}A line only feature has.\n"),
    )
    .unwrap();
    let both = || {
        listed(vec![
            root_info(ROOT_KEY, &main),
            root_info(OTHER_KEY, &feature),
        ])
    };
    let from_main = |args: &[&str]| {
        ran(&session(vec![
            init_in(&main, ROOT_KEY, args, Map::new()),
            both(),
        ]))
    };

    let approved = from_main(&["approve", &id, "--at", "docs/a.md:5"]);
    let read = from_main(&["read-until", &id, "--at", "docs/a.md:5"]);
    let edited = from_main(&["edit", &format!("{id}#1"), "--at", "docs/a.md:5"]);

    assert_eq!(
        (approved.code, approved.reason, approved.text),
        (0, None, "Approved docs/a.md:5, as approval 1.\n".to_owned())
    );
    assert_eq!(
        (read.code, read.reason, read.text),
        (0, None, "Read docs/a.md through line 5.\n".to_owned())
    );
    assert_eq!(
        (edited.code, edited.reason, edited.text),
        (0, None, format!("Edited {id}#1.\n"))
    );
    let stored = review(tmp.path(), &id);
    assert_eq!(
        stored["comments"][0]["anchor"],
        json!({ "version": 2, "path": "docs/a.md", "range": "5" })
    );
}

#[test]
fn move_from_another_checkout_reads_review_checkout_files() {
    let (tmp, main, feature) = checkouts();
    let id = commented_in(&feature, OTHER_KEY);
    fs::write(
        feature.join("docs/a.md"),
        format!("{SOURCE}A line only feature has.\n"),
    )
    .unwrap();
    let comment = format!("{id}#1");

    let messages = session(vec![
        init_in(
            &main,
            ROOT_KEY,
            &["move", &comment, "--at", "docs/a.md:5"],
            Map::new(),
        ),
        listed(vec![
            root_info(ROOT_KEY, &main),
            root_info(OTHER_KEY, &feature),
        ]),
    ]);

    let moved = ran(&messages);
    assert_eq!(
        (moved.code, moved.reason, moved.text),
        (0, None, format!("Moved {comment} to docs/a.md:5.\n"))
    );
    assert_eq!(
        review(tmp.path(), &id)["comments"][0]["anchor"],
        json!({ "version": 2, "path": "docs/a.md", "range": "5" })
    );
}

/// `main` keeps `docs/a.md` and has no `docs/b.md`, so a command reading the
/// files of `main` would report nothing missing and refuse the rename.
#[test]
fn show_and_rename_from_another_checkout_read_review_checkout_files() {
    let (tmp, main, feature) = checkouts();
    let id = commented_in(&feature, OTHER_KEY);
    fs::rename(feature.join("docs/a.md"), feature.join("docs/b.md")).unwrap();
    let from_main = |args: &[&str]| {
        ran(&session(vec![
            init_in(&main, ROOT_KEY, args, Map::new()),
            listed(vec![
                root_info(ROOT_KEY, &main),
                root_info(OTHER_KEY, &feature),
            ]),
        ]))
    };

    let lost = from_main(&["show", &id]);
    let renamed = from_main(&["rename", &id, "docs/a.md", "docs/b.md"]);
    let found = from_main(&["show", &id]);

    assert_eq!(
        lost.chrome,
        format!(
            "Warning: docs/a.md is missing from the working tree. If it moved, record the new \
             path with `jp review rename {id} docs/a.md <NEW-PATH>`.\n"
        )
    );
    assert_eq!(
        (renamed.code, renamed.reason, renamed.text),
        (
            0,
            None,
            format!("Renamed docs/a.md to docs/b.md in {id} (version 2).\n")
        )
    );
    assert_eq!(found.chrome, "");
    let stored = review(tmp.path(), &id);
    assert_eq!(stored["paths"], json!(["docs/b.md"]));
    assert_eq!(recorded(tmp.path(), &id), feature_checkout());
}

fn replying(root: &Utf8Path, key: &str, arguments: Value) -> Step {
    let Value::Object(arguments) = arguments else {
        panic!("arguments are an object");
    };
    let mut init = init_message(root, &[], OutputFormat::Text, Map::new());
    init.workspace.root_key = key.to_owned();
    init.paths.user_workspace = Some(root.parent().unwrap().join("user"));
    init.tool = Some(ToolCall {
        action: ToolAction::Run,
        name: "reply".to_owned(),
        arguments,
        answers: Map::new(),
        options: Map::new(),
        access: None,
        conversation: CONVERSATION.to_owned(),
    });

    Step::Act(Box::new(move || {
        let ran = ran(&exchange(&HostToPlugin::Init(Box::new(init))));
        assert_eq!(ran.code, 0, "{:?}", ran.reason);
    }))
}

#[test]
fn apply_from_another_checkout_edits_review_checkout_files() {
    let (tmp, main, feature) = checkouts();
    let id = commented_in(&feature, OTHER_KEY);
    let comment = format!("{id}#1");
    let suggestion = json!({
        "comment": comment,
        "verdict": "suggest",
        "body": "Like this.",
        "lines": "3",
        "quote": "First",
        "suggestion": "Opening",
    });
    let sent = ran(&session(vec![
        init_in(&feature, OTHER_KEY, &["submit", &id], Map::new()),
        created(),
        replying(&feature, OTHER_KEY, suggestion),
        completed(QueryOutcome::Finished),
    ]));
    assert_eq!((sent.code, sent.reason), (0, None));

    let messages = session(vec![
        init_in(&main, ROOT_KEY, &["apply", &comment], Map::new()),
        listed(vec![
            root_info(ROOT_KEY, &main),
            root_info(OTHER_KEY, &feature),
        ]),
    ]);

    let applied = ran(&messages);
    assert_eq!(
        (applied.code, applied.reason, applied.text),
        (
            0,
            None,
            format!(
                "Applied the suggestion on {comment} at docs/a.md:3:1-3:8 and resolved the \
                 comment.\n"
            )
        )
    );
    assert_eq!(
        fs::read_to_string(feature.join("docs/a.md")).unwrap(),
        "# Title\n\nOpening line.\nSecond line.\n"
    );
    assert_eq!(fs::read_to_string(main.join("docs/a.md")).unwrap(), SOURCE);
    assert_eq!(recorded(tmp.path(), &id), feature_checkout());
}

#[test]
fn submit_from_another_checkout_is_refused() {
    let (tmp, main, feature) = checkouts();
    let id = commented_in(&feature, OTHER_KEY);

    let messages = session(vec![
        init_in(&main, ROOT_KEY, &["submit", &id], Map::new()),
        listed(vec![
            root_info(ROOT_KEY, &main),
            root_info(OTHER_KEY, &feature),
        ]),
    ]);

    let refused = ran(&messages);
    assert_eq!(
        (refused.code, refused.reason),
        (
            1,
            Some(format!(
                "{id} belongs to checkout `feature`. Run its passes and delegated reviews from \
                 that checkout."
            ))
        )
    );
    assert!(
        !messages
            .iter()
            .any(|message| matches!(message, PluginToHost::Query(_))),
        "{messages:?}"
    );
    assert_eq!(review(tmp.path(), &id).get("passes"), None);
    assert_eq!(recorded(tmp.path(), &id), feature_checkout());
}

#[test]
fn delegate_from_another_checkout_is_refused() {
    let (tmp, main, feature) = checkouts();
    let id = start_in(&feature, OTHER_KEY);
    let profiled = Map::from_iter([("delegate".to_owned(), json!({ "profiles": { "rfd": {} } }))]);

    let messages = session(vec![
        init_in(&main, ROOT_KEY, &["delegate", &id], profiled),
        listed(vec![
            root_info(ROOT_KEY, &main),
            root_info(OTHER_KEY, &feature),
        ]),
    ]);

    let refused = ran(&messages);
    assert_eq!(
        (refused.code, refused.reason),
        (
            1,
            Some(format!(
                "{id} belongs to checkout `feature`. Run its passes and delegated reviews from \
                 that checkout."
            ))
        )
    );
    assert!(
        !messages
            .iter()
            .any(|message| matches!(message, PluginToHost::Query(_))),
        "{messages:?}"
    );
    assert_eq!(review(tmp.path(), &id).get("delegations"), None);
}

#[test]
fn submit_adopts_review_with_removed_checkout() {
    let (tmp, main, feature) = checkouts();
    let id = commented_in(&feature, OTHER_KEY);
    fs::remove_dir_all(&feature).unwrap();
    fs::write(main.join("docs/a.md"), "# Title\n\nFirst line, in main.\n").unwrap();

    let messages = session(vec![
        init_in(&main, ROOT_KEY, &["submit", &id], Map::new()),
        listed(vec![root_info(ROOT_KEY, &main)]),
        created(),
        completed(QueryOutcome::Finished),
    ]);

    let sent = ran(&messages);
    assert_eq!((sent.code, sent.reason), (0, None));
    assert_eq!(list_roots_count(&messages), 1);
    assert_eq!(query_of(&messages).root_key, ROOT_KEY);
    assert_eq!(recorded(tmp.path(), &id), main_checkout());
    let stored = review(tmp.path(), &id);
    assert_eq!(
        stored["passes"][0]["version"], 2,
        "pass should snapshot the files in main"
    );
}

#[test]
fn submit_adopts_review_without_checkout() {
    let (tmp, main, feature) = checkouts();
    let id = commented_in(&main, ROOT_KEY);
    clear_checkout(tmp.path(), &id);

    let messages = session(vec![
        init_in(&feature, OTHER_KEY, &["submit", &id], Map::new()),
        created(),
        completed(QueryOutcome::Finished),
    ]);

    let sent = ran(&messages);
    assert_eq!((sent.code, sent.reason), (0, None));
    assert_eq!(list_roots_count(&messages), 0);
    assert_eq!(query_of(&messages).root_key, OTHER_KEY);
    assert_eq!(recorded(tmp.path(), &id), feature_checkout());
}

/// A worktree can be removed while a pass waits on the model.
/// The pass records how it ended, and no version in which every file is
/// deleted.
#[test]
fn pass_whose_checkout_is_removed_during_the_turn_records_no_version() {
    let (tmp, _main, feature) = checkouts();
    let id = commented_in(&feature, OTHER_KEY);
    let removed = feature.clone();

    let messages = session(vec![
        init_in(&feature, OTHER_KEY, &["submit", &id], Map::new()),
        created(),
        Step::Act(Box::new(move || fs::remove_dir_all(&removed).unwrap())),
        completed(QueryOutcome::Finished),
    ]);

    let ran = ran(&messages);
    let unread =
        "The files couldn't be recorded after the turn: The checkout directory no longer exists.";
    assert_eq!((ran.code, ran.reason), (0, None));
    assert_eq!(ran.chrome, format!("Warning: {unread}\n"));
    let stored = review(tmp.path(), &id);
    let ended = &stored["passes"][0]["ended"];
    assert_eq!(ended["outcome"], "completed");
    assert_eq!(ended["version"], Value::Null);
    assert_eq!(ended["error"], unread);
    assert_eq!(stored["versions"].as_array().unwrap().len(), 1);
}

/// A submit that starts no pass must not claim the review: the next submit from
/// the intended checkout would be refused.
#[test]
fn refused_submit_leaves_review_without_checkout() {
    let (tmp, main, feature) = checkouts();
    let id = start_in(&main, ROOT_KEY);
    clear_checkout(tmp.path(), &id);

    let refused = ran(&session(vec![init_in(
        &feature,
        OTHER_KEY,
        &["submit", &id],
        Map::new(),
    )]));

    assert_eq!(
        (refused.code, refused.reason),
        (
            1,
            Some(format!(
                "{id} has nothing to send: no draft, and no comment waiting on the assistant. \
                 Pass `-m` to send a message on its own."
            ))
        )
    );
    assert_eq!(recorded(tmp.path(), &id), Value::Null);
    assert_eq!(review(tmp.path(), &id).get("passes"), None);
}

#[test]
fn refused_delegate_leaves_review_without_checkout() {
    let (tmp, main, feature) = checkouts();
    let id = start_in(&main, ROOT_KEY);
    let closed = ran(&session(vec![init_in(
        &main,
        ROOT_KEY,
        &["close", &id],
        Map::new(),
    )]));
    assert_eq!((closed.code, closed.reason), (0, None));
    clear_checkout(tmp.path(), &id);
    let profiled = Map::from_iter([("delegate".to_owned(), json!({ "profiles": { "rfd": {} } }))]);

    let refused = ran(&session(vec![init_in(
        &feature,
        OTHER_KEY,
        &["delegate", &id],
        profiled,
    )]));

    assert_eq!(
        (refused.code, refused.reason),
        (1, Some(format!("{id} is closed.")))
    );
    assert_eq!(recorded(tmp.path(), &id), Value::Null);
    assert_eq!(review(tmp.path(), &id).get("delegations"), None);
}

/// Both checkouts name the same absolute `dir`, which lies inside `main`.
/// The store is shared, so `main` must not treat a review of `feature` as its
/// own.
#[test]
fn absolute_dir_inside_one_checkout_is_shared_by_both_checkouts() {
    let (_tmp, main, feature) = checkouts();
    let dir = main.join(".jp/reviews");
    let options = || Map::from_iter([("dir".to_owned(), json!(dir.as_str()))]);
    let stored = |id: &str| -> Value {
        let file = dir.join(id.trim_start_matches("R-")).join("review.json");
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
    };
    let started = ran(&session(vec![init_in(
        &feature,
        OTHER_KEY,
        &["start", "docs/a.md"],
        options(),
    )]));
    assert_eq!((started.code, started.reason), (0, None));
    let id = started.text.split_once(':').unwrap().0.to_owned();
    let commented = ran(&session(vec![init_in(
        &feature,
        OTHER_KEY,
        &["comment", &id, "Name it."],
        options(),
    )]));
    assert_eq!((commented.code, commented.reason), (0, None));

    let messages = session(vec![
        init_in(&main, ROOT_KEY, &["submit", &id], options()),
        listed(vec![
            root_info(ROOT_KEY, &main),
            root_info(OTHER_KEY, &feature),
        ]),
    ]);

    let refused = ran(&messages);
    assert_eq!(
        (refused.code, refused.reason),
        (
            1,
            Some(format!(
                "{id} belongs to checkout `feature`. Run its passes and delegated reviews from \
                 that checkout."
            ))
        )
    );
    assert_eq!(stored(&id)["checkout"], feature_checkout());
    assert_eq!(stored(&id).get("passes"), None);
}
