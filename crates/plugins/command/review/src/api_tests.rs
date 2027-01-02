use std::{
    collections::BTreeMap,
    fs::{self, File},
};

use camino_tempfile::Utf8TempDir;
use jp_review_api::{ReadQuery, RenameRequest};
use pretty_assertions::assert_eq;
use serde_json::json;

use super::{
    checkouts::list as checkouts_of,
    progress::{approve, read_until, unapprove, unread},
    renames::rename,
    *,
};
use crate::{
    checkout::{LiveCheckout, NoHostRoots, Roots, StoreScope},
    model::{self, Verdict},
    pass::{Ended, NewPass, Outcome},
    store::hash_bytes,
    tests::test_support::{
        MockRoots, OTHER_KEY, ROOT_KEY, commit, git, git_options, init_repository, live_checkout,
    },
};

/// What `docs/a.md` holds when a test starts.
const MARKDOWN: &str = "# Title\n\nFirst line.\nSecond line.\n";

/// A workspace named `notes` holding `docs/a.md` and `docs/b.txt`, its reviews
/// kept in user-local storage.
fn workspace() -> (Utf8TempDir, Workspace) {
    let tmp = Utf8TempDir::new().unwrap();
    let root = tmp.path().join("notes");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/a.md"), MARKDOWN).unwrap();
    fs::write(root.join("docs/b.txt"), "plain <text>\n").unwrap();
    let store = Store::new(root.join(".user/review"));
    let workspace = Workspace {
        checkouts: Arc::new(Checkouts::new(
            live_checkout(ROOT_KEY, &root),
            StoreScope::CheckoutLocal,
            Box::new(NoHostRoots),
        )),
        store,
        config: json!({ "user": { "name": "Jane Doe <jane@example.com>" } }),
        options: Options::default(),
    };

    (tmp, workspace)
}

/// Two checkouts (`notes` and `feature`) sharing a user-local review store.
///
/// Returns workspaces for the server running in `notes` and a command running
/// in `feature`, plus the shared mock host roots registry.
fn checkouts() -> (Utf8TempDir, Workspace, Workspace, Arc<MockRoots>) {
    let tmp = Utf8TempDir::new().unwrap();
    let notes = tmp.path().join("notes");
    let feature = tmp.path().join("feature");
    for root in [&notes, &feature] {
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/a.md"), MARKDOWN).unwrap();
        fs::write(root.join("docs/b.txt"), "plain <text>\n").unwrap();
    }
    let store = Store::new(tmp.path().join("user/review"));
    let listed = MockRoots::of(vec![
        live_checkout(ROOT_KEY, &notes),
        live_checkout(OTHER_KEY, &feature),
    ]);
    let seen_from = |here: LiveCheckout, roots: Box<dyn Roots>| Workspace {
        checkouts: Arc::new(Checkouts::new(here, StoreScope::Shared, roots)),
        store: store.clone(),
        config: json!({ "user": { "name": "Jane Doe <jane@example.com>" } }),
        options: Options::default(),
    };
    let server = seen_from(
        live_checkout(ROOT_KEY, &notes),
        Box::new(Arc::clone(&listed)),
    );
    let command = seen_from(live_checkout(OTHER_KEY, &feature), Box::new(NoHostRoots));

    (tmp, server, command, listed)
}

fn body(reply: &Reply) -> Value {
    serde_json::from_str(&reply.json).unwrap()
}

/// Start a review of both files, returning its id.
fn started(workspace: &Workspace) -> ReviewId {
    let reply = create(&workspace.context(), &NewReview {
        files: vec!["docs/a.md".to_owned(), "docs/b.txt".to_owned()],
        title: None,
        checkout: None,
    })
    .unwrap();

    body(&reply)["id"].as_str().unwrap().parse().unwrap()
}

/// Record what the working tree holds as the review's next version.
fn record_tree(workspace: &Workspace, id: ReviewId) {
    workspace
        .store
        .update(id, |review, blobs| {
            Tree::new(workspace.root(), &workspace.options, workspace.store.dir())
                .record(review, blobs, now())
                .map(drop)
        })
        .unwrap();
}

/// Send every draft of the review in a pass, which runs until `end` is called.
///
/// The pass runs as long as the returned [`File`], which holds its `.pass` lock
/// the way the process running a pass does, is kept: a pass nobody holds the
/// lock for was left by a process that is gone.
fn send(workspace: &Workspace, id: ReviewId) -> File {
    let pass = workspace.store.lock_pass(id).unwrap().unwrap();
    workspace
        .store
        .update(id, |review, _| {
            review
                .submit(NewPass {
                    author: "Jane".to_owned(),
                    created_at: now(),
                    version: 1,
                    only: vec![],
                    message: Some("Go.".to_owned()),
                    conversation: None,
                })
                .map(drop)
                .map_err(|refusal| refusal.message(id))
        })
        .unwrap();

    pass
}

fn end(workspace: &Workspace, id: ReviewId) {
    workspace
        .store
        .update(id, |review, _| {
            review.passes.end(1, Ended {
                outcome: Outcome::Completed,
                at: now(),
                version: Some(1),
                error: None,
                answer: None,
            });
            Ok::<_, String>(())
        })
        .unwrap();
}

fn new_comment(anchor: &Value, body: &str) -> NewCommentRequest {
    serde_json::from_value(json!({ "anchor": anchor, "body": body })).unwrap()
}

#[test]
fn creating_a_review_answers_its_summary() {
    let (_tmp, workspace) = workspace();

    let reply = create(&workspace.context(), &NewReview {
        files: vec!["docs/a.md".to_owned(), "./docs/a.md".to_owned()],
        title: Some(" The title ".to_owned()),
        checkout: None,
    })
    .unwrap();

    let summary = body(&reply);
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(summary["title"], "The title");
    assert_eq!(summary["files"], json!(["docs/a.md"]));
    assert_eq!(summary["latest"], 1);
    assert_eq!(summary["author"], "Jane Doe <jane@example.com>");
}

#[test]
fn a_review_needs_files_inside_the_workspace() {
    let (_tmp, workspace) = workspace();
    let start = |files: &[&str]| {
        create(&workspace.context(), &NewReview {
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            title: None,
            checkout: None,
        })
        .unwrap_err()
    };

    assert_eq!(
        start(&[]),
        ApiError::invalid("A review needs at least one file.")
    );
    assert_eq!(
        start(&["docs/c.md"]),
        ApiError::invalid("No file at docs/c.md.")
    );
    assert_eq!(
        start(&["../outside.md"]),
        ApiError::invalid("../outside.md is outside the workspace.")
    );
}

/// Binary files store only a hash and accept whole-file comments but not line
/// ranges.
#[test]
fn a_binary_file_is_recorded_by_its_hash_and_commented_on_as_a_whole() {
    let (_tmp, workspace) = workspace();
    let logo = [0x89, 0x50, 0xff, 0xfe];
    fs::write(workspace.root().join("docs/logo.png"), logo).unwrap();
    let ctx = workspace.context();
    let created = create(&ctx, &NewReview {
        files: vec!["docs/logo.png".to_owned()],
        title: None,
        checkout: None,
    })
    .unwrap();
    let id: ReviewId = body(&created)["id"].as_str().unwrap().parse().unwrap();

    let whole = new_comment(&json!({ "path": "docs/logo.png" }), "Too large.");
    assert_eq!(
        comment(&ctx, id, whole).unwrap().status,
        StatusCode::CREATED
    );
    let lines = new_comment(
        &json!({ "version": 1, "path": "docs/logo.png", "range": "1" }),
        "This line.",
    );
    assert_eq!(
        comment(&ctx, id, lines).unwrap_err(),
        ApiError::invalid(
            "docs/logo.png is binary (not UTF-8 text) in version 1; comment on the file as a \
             whole."
        )
    );
    let query: FileQuery = serde_json::from_value(json!({ "path": "docs/logo.png" })).unwrap();
    assert_eq!(
        file(&workspace.store, id, 1, &query).unwrap_err(),
        ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "docs/logo.png is binary (not UTF-8 text) in version 1; only its hash is recorded."
        )
    );

    let shown = body(&detail(&workspace, id, &DetailQuery::default(), None).unwrap());
    assert_eq!(
        shown["review"]["versions"][0]["files"],
        json!({ "docs/logo.png": { "binary": hash_bytes(&logo) } })
    );
    assert_eq!(
        shown["review"]["comments"][0]["anchor"],
        json!({
            "version": 1,
            "path": "docs/logo.png",
            "projected": { "version": 1 },
            "outdated": false
        })
    );
    assert_eq!(shown["working_tree_changed"], false);
}

/// One review that can't be read doesn't hide the others.
#[test]
fn the_list_holds_every_review_and_those_that_cant_be_read() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let broken = started(&workspace);
    fs::write(
        workspace
            .root()
            .join(".user/review")
            .join(broken.as_str())
            .join("review.json"),
        "{",
    )
    .unwrap();

    let listing = body(&list(&workspace).unwrap());

    assert_eq!(listing["reviews"].as_array().unwrap().len(), 1);
    assert_eq!(listing["reviews"][0]["id"], id.to_string());
    assert_eq!(listing["unreadable"][0]["id"], broken.to_string());
}

/// A caller polling with the revision it has is told nothing changed, and still
/// who is running a pass.
#[test]
fn the_review_is_left_out_when_the_caller_has_its_revision() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let first = body(&detail(&workspace, id, &DetailQuery::default(), None).unwrap());
    assert_eq!(first["revision"], 1);
    assert_eq!(first["running"], Value::Null);
    assert_eq!(first["review"]["id"], id.to_string());

    let unchanged = detail(
        &workspace,
        id,
        &DetailQuery {
            revision: Some(1),
            version: None,
        },
        None,
    )
    .unwrap();

    assert_eq!(
        body(&unchanged),
        json!({
            "workspace": "notes",
            "revision": 1,
            "running": null,
            "working_tree_changed": false
        })
    );
}

/// Every poll says whether the files changed on disk, the caller holding the
/// revision or not; a pass running records them itself when it ends.
#[test]
fn the_review_says_whether_the_working_tree_changed_since_the_latest_version() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let polled = || {
        body(
            &detail(
                &workspace,
                id,
                &DetailQuery {
                    revision: Some(1),
                    version: None,
                },
                None,
            )
            .unwrap(),
        )["working_tree_changed"]
            .clone()
    };
    assert_eq!(polled(), json!(false));

    fs::write(workspace.root().join("docs/b.txt"), "edited\n").unwrap();
    assert_eq!(polled(), json!(true));

    let pass = send(&workspace, id);
    assert_eq!(polled(), json!(false));
    drop(pass);
}

#[test]
fn the_list_names_the_workspace() {
    let (_tmp, workspace) = workspace();

    assert_eq!(
        body(&list(&workspace).unwrap()),
        json!({ "workspace": "notes", "reviews": [] })
    );
}

/// The banner's button: what changed on disk becomes the latest version, once.
#[test]
fn the_working_tree_is_recorded_as_a_version_when_it_changed() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);

    let unchanged = record(&workspace.context(), id).unwrap();
    assert_eq!(
        (unchanged.status, body(&unchanged)),
        (
            StatusCode::OK,
            json!({ "review": id.to_string(), "version": 1, "recorded": false })
        )
    );

    fs::write(workspace.root().join("docs/a.md"), "# Title\n").unwrap();
    let recorded = record(&workspace.context(), id).unwrap();
    assert_eq!(
        (recorded.status, body(&recorded)),
        (
            StatusCode::CREATED,
            json!({ "review": id.to_string(), "version": 2, "recorded": true })
        )
    );
}

/// A pass whose process is gone holds no `.pass` lock, so recording the files
/// takes the lock, and records the pass as interrupted.
#[test]
fn recording_the_working_tree_settles_a_pass_whose_process_is_gone() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    drop(send(&workspace, id));
    fs::write(workspace.root().join("docs/a.md"), "# Title\n").unwrap();

    let recorded = record(&workspace.context(), id).unwrap();

    assert_eq!(recorded.status, StatusCode::CREATED);
    let review = workspace.store.peek(id).unwrap();
    assert_eq!(
        review
            .passes
            .get(1)
            .unwrap()
            .ended
            .as_ref()
            .map(|ended| ended.outcome),
        Some(Outcome::Interrupted)
    );
}

/// The version a pass records when it ends holds the files; one recorded beside
/// it would split the pass's edits in two.
#[test]
fn the_working_tree_is_not_recorded_while_a_pass_runs() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    fs::write(workspace.root().join("docs/a.md"), "# Title\n").unwrap();
    let pass = send(&workspace, id);

    assert_eq!(
        record(&workspace.context(), id),
        Err(ApiError::conflict(format!(
            "A pass or delegated review of {id} is running; wait for it to end, or stop it where \
             it runs."
        )))
    );
    drop(pass);
}

#[test]
fn the_running_pass_says_whether_this_server_runs_it() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let _pass = send(&workspace, id);

    let here = body(&detail(&workspace, id, &DetailQuery::default(), Some(Run::Pass(1))).unwrap());
    let elsewhere = body(&detail(&workspace, id, &DetailQuery::default(), None).unwrap());

    assert_eq!(
        here["running"],
        json!({ "kind": "pass", "number": 1, "stoppable": true })
    );
    assert_eq!(
        elsewhere["running"],
        json!({ "kind": "pass", "number": 1, "stoppable": false })
    );
}

#[test]
fn a_review_names_the_checkout_it_was_started_in() {
    let (_tmp, server, command, listed) = checkouts();
    let created = create(&server.context(), &NewReview {
        files: vec!["docs/a.md".to_owned()],
        title: None,
        checkout: None,
    })
    .unwrap();
    let here: ReviewId = body(&created)["id"].as_str().unwrap().parse().unwrap();
    let there = started(&command);

    let listing = body(&list(&server).unwrap());
    let of_here = body(&detail(&server, here, &DetailQuery::default(), None).unwrap());
    let of_there = body(&detail(&server, there, &DetailQuery::default(), None).unwrap());

    assert_eq!(body(&created)["checkout"], "notes");
    assert_eq!(
        (
            listing["reviews"][0]["checkout"].clone(),
            listing["reviews"][1]["checkout"].clone()
        ),
        (json!("notes"), json!("feature"))
    );
    assert_eq!(
        of_here["checkout"],
        json!({ "name": "notes", "here": true })
    );
    assert_eq!(
        of_there["checkout"],
        json!({ "name": "feature", "here": false })
    );
    assert_eq!(
        listed.request_count(),
        1,
        "only the foreign checkout should query the host"
    );
}

#[test]
fn the_checkouts_a_review_can_start_in_are_listed_by_key_and_name() {
    let (_tmp, server, _command, _listed) = checkouts();

    let reply = checkouts_of(&server).unwrap();

    assert_eq!(
        (reply.status, body(&reply)),
        (
            StatusCode::OK,
            json!({
                "checkouts": [
                    { "key": ROOT_KEY, "name": "notes", "here": true },
                    { "key": OTHER_KEY, "name": "feature" }
                ]
            })
        )
    );
}

#[test]
fn a_review_is_started_in_the_checkout_the_request_names() {
    let (_tmp, server, command, _listed) = checkouts();
    fs::write(command.root().join("docs/only.md"), "Only in feature.\n").unwrap();
    let start_in = |checkout: Option<&str>| {
        create(&server.context(), &NewReview {
            files: vec!["docs/only.md".to_owned()],
            title: None,
            checkout: checkout.map(ToOwned::to_owned),
        })
    };

    let here = start_in(None);
    let unknown = start_in(Some("0000000000000000"));
    let there = start_in(Some(OTHER_KEY)).unwrap();

    assert_eq!(here, Err(ApiError::invalid("No file at docs/only.md.")));
    assert_eq!(
        unknown,
        Err(ApiError::invalid(
            "Unknown checkout `0000000000000000`. List available checkouts with `GET \
             /api/checkouts`."
        ))
    );
    assert_eq!(there.status, StatusCode::CREATED);
    assert_eq!(body(&there)["checkout"], "feature");
    let id: ReviewId = body(&there)["id"].as_str().unwrap().parse().unwrap();
    let held = file(&server.store, id, 1, &FileQuery {
        path: "docs/only.md".to_owned(),
        format: Format::Text,
    })
    .unwrap();
    assert_eq!(body(&held)["source"], "Only in feature.\n");
    assert_eq!(
        body(&detail(&server, id, &DetailQuery::default(), None).unwrap())["checkout"],
        json!({ "name": "feature", "here": false })
    );
}

/// The host lists the server's checkout for as long as the server runs, whether
/// or not its directory still exists.
#[test]
fn a_review_is_not_started_in_a_removed_checkout() {
    let (_tmp, server, _command, _listed) = checkouts();
    fs::remove_dir_all(server.root()).unwrap();
    let start_in = |checkout: Option<&str>| {
        create(&server.context(), &NewReview {
            files: vec!["docs/a.md".to_owned()],
            title: None,
            checkout: checkout.map(ToOwned::to_owned),
        })
    };
    let removed = || {
        Err(ApiError::conflict(
            "Checkout `notes` no longer exists. Start the review in another checkout.",
        ))
    };

    let by_default = start_in(None);
    let by_key = start_in(Some(ROOT_KEY));
    let elsewhere = start_in(Some(OTHER_KEY)).unwrap();

    assert_eq!(by_default, removed());
    assert_eq!(by_key, removed());
    assert_eq!(elsewhere.status, StatusCode::CREATED);
    assert_eq!(body(&elsewhere)["checkout"], "feature");
}

#[cfg(unix)]
#[test]
fn the_base_of_a_review_started_in_another_checkout_is_read_there() {
    let (_tmp, mut server, command, _listed) = checkouts();
    fs::write(command.root().join("docs/only.md"), "Only in feature.\n").unwrap();
    server.options.base = Some(vec!["cat".to_owned(), "./{path}".to_owned()]);

    let reply = create(&server.context(), &NewReview {
        files: vec!["docs/only.md".to_owned()],
        title: None,
        checkout: Some(OTHER_KEY.to_owned()),
    })
    .unwrap();

    let id: ReviewId = body(&reply)["id"].as_str().unwrap().parse().unwrap();
    let base = file(&server.store, id, 1, &FileQuery {
        path: "docs/only.md".to_owned(),
        format: Format::Text,
    })
    .unwrap();
    assert_eq!(body(&reply)["base"], 1);
    assert_eq!(body(&base)["source"], "Only in feature.\n");
}

#[test]
fn a_store_inside_the_checkout_starts_reviews_there_alone() {
    let (_tmp, workspace) = workspace();

    let listed = checkouts_of(&workspace).unwrap();
    let elsewhere = create(&workspace.context(), &NewReview {
        files: vec!["docs/a.md".to_owned()],
        title: None,
        checkout: Some(OTHER_KEY.to_owned()),
    });

    assert_eq!(
        body(&listed),
        json!({ "checkouts": [{ "key": ROOT_KEY, "name": "notes", "here": true }] })
    );
    assert_eq!(
        elsewhere,
        Err(ApiError::invalid(format!(
            "Unknown checkout `{OTHER_KEY}`. List available checkouts with `GET /api/checkouts`."
        )))
    );
}

#[test]
fn the_working_tree_of_a_review_is_the_one_of_its_checkout() {
    let (_tmp, server, command, listed) = checkouts();
    let id = started(&command);
    let changed = || {
        body(&detail(&server, id, &DetailQuery::default(), None).unwrap())["working_tree_changed"]
            .clone()
    };

    fs::write(server.root().join("docs/a.md"), "# In notes\n").unwrap();
    let after_notes = changed();
    fs::write(command.root().join("docs/a.md"), "# In feature\n").unwrap();
    let after_feature = changed();

    assert_eq!((after_notes, after_feature), (json!(false), json!(true)));
    assert_eq!(
        listed.request_count(),
        1,
        "the host should be queried once for `feature`"
    );
}

#[test]
fn the_working_tree_is_recorded_from_the_checkout_of_the_review() {
    let (_tmp, server, command, _listed) = checkouts();
    let id = started(&command);

    fs::write(server.root().join("docs/a.md"), "# In notes\n").unwrap();
    let unchanged = record(&server.context(), id).unwrap();
    fs::write(command.root().join("docs/a.md"), "# In feature\n").unwrap();
    let recorded = record(&server.context(), id).unwrap();

    assert_eq!(
        (unchanged.status, body(&unchanged)),
        (
            StatusCode::OK,
            json!({ "review": id.to_string(), "version": 1, "recorded": false })
        )
    );
    assert_eq!(
        (recorded.status, body(&recorded)),
        (
            StatusCode::CREATED,
            json!({ "review": id.to_string(), "version": 2, "recorded": true })
        )
    );
    let held = file(&server.store, id, 2, &FileQuery {
        path: "docs/a.md".to_owned(),
        format: Format::Text,
    })
    .unwrap();
    assert_eq!(body(&held)["source"], "# In feature\n");
}

/// `feature` compares its branch with `main`, and `notes` defines the same
/// comparison name as the uncommitted changes.
/// Snapshotting `feature` with the definition of `notes` would record a version
/// in which `a.md` left the review.
#[test]
fn a_comparison_review_of_another_checkout_is_not_snapshotted_by_the_server() {
    let tmp = Utf8TempDir::new().unwrap();
    let notes = tmp.path().join("notes");
    let feature = tmp.path().join("feature");
    fs::create_dir(&notes).unwrap();
    fs::create_dir(&feature).unwrap();
    init_repository(&feature);
    fs::write(feature.join("a.md"), "one\ntwo\n").unwrap();
    commit(&feature);
    git(&feature, &["checkout", "--quiet", "-b", "topic"]);
    fs::write(feature.join("a.md"), "one\nTWO\n").unwrap();
    commit(&feature);
    let mut redefined = git_options();
    let uncommitted = redefined["comparisons"]["uncommitted"]["diff"].clone();
    redefined["comparisons"]["branch"]["diff"] = uncommitted;
    let store = Store::new(tmp.path().join("user/review"));
    let listed = MockRoots::of(vec![
        live_checkout(ROOT_KEY, &notes),
        live_checkout(OTHER_KEY, &feature),
    ]);
    let seen_from = |here: LiveCheckout, roots: Box<dyn Roots>, options: Options| Workspace {
        checkouts: Arc::new(Checkouts::new(here, StoreScope::Shared, roots)),
        store: store.clone(),
        config: json!({ "user": { "name": "Jane Doe <jane@example.com>" } }),
        options,
    };
    let server = seen_from(
        live_checkout(ROOT_KEY, &notes),
        Box::new(listed),
        Options::read(&redefined).unwrap(),
    );
    let command = seen_from(
        live_checkout(OTHER_KEY, &feature),
        Box::new(NoHostRoots),
        Options::read(&git_options()).unwrap(),
    );
    let ctx = command.context();
    let subject = Subject::Comparison {
        name: Some("branch"),
        args: &BTreeMap::new(),
    };
    let (id, _) = cmd::create(&ctx, ctx.checkouts.here(), subject, None, None).unwrap();

    let polled = body(&detail(&server, id, &DetailQuery::default(), None).unwrap());
    let from_notes = record(&server.context(), id);
    let versions = server.store.peek(id).unwrap().versions.len();
    let from_feature = record(&command.context(), id).unwrap();

    assert_eq!(
        polled["checkout"],
        json!({ "name": "feature", "here": false })
    );
    assert_eq!(
        polled["working_tree_changed"], false,
        "the server holds no definition of the comparison to snapshot with"
    );
    assert_eq!(
        from_notes,
        Err(ApiError::conflict(format!(
            "{id} belongs to checkout `feature`, which configures its `branch` comparison, so its \
             working tree can only be read from that checkout."
        )))
    );
    assert_eq!(versions, 2, "no version should be recorded");
    assert_eq!(
        (from_feature.status, body(&from_feature)),
        (
            StatusCode::OK,
            json!({ "review": id.to_string(), "version": 2, "recorded": false })
        )
    );
}

#[test]
fn a_review_of_a_removed_checkout_is_read_and_commented_on_but_not_recorded() {
    let (_tmp, server, command, listed) = checkouts();
    let id = started(&command);
    fs::remove_dir_all(command.root()).unwrap();
    listed.set(vec![live_checkout(ROOT_KEY, server.root())]);

    let polled = body(&detail(&server, id, &DetailQuery::default(), None).unwrap());
    let commented = comment(
        &server.context(),
        id,
        new_comment(
            &json!({ "path": "docs/a.md", "version": 1, "range": "3" }),
            "Still wrong.",
        ),
    )
    .unwrap();
    let recorded = record(&server.context(), id);

    assert_eq!(polled["review"]["id"], id.to_string());
    assert_eq!(
        polled["checkout"],
        json!({ "name": "feature", "here": false, "removed": true })
    );
    assert_eq!(
        polled["working_tree_changed"], false,
        "a removed checkout has no files to record"
    );
    assert_eq!(commented.status, StatusCode::CREATED);
    assert_eq!(
        recorded,
        Err(ApiError::conflict(format!(
            "{id} belongs to checkout `feature`, which no longer exists, so its files cannot be \
             read. Run `jp review submit {id}` from another checkout to adopt it."
        )))
    );
}

/// A server can outlive the worktree it was started in; stored versions remain
/// readable, and no snapshot with every file deleted is recorded.
#[test]
fn a_review_of_a_removed_server_checkout_is_read_but_not_recorded() {
    let (_tmp, server, _command, listed) = checkouts();
    let id = started(&server);
    fs::remove_dir_all(server.root()).unwrap();

    let polled = body(&detail(&server, id, &DetailQuery::default(), None).unwrap());
    let held = file(&server.store, id, 1, &FileQuery {
        path: "docs/a.md".to_owned(),
        format: Format::Text,
    })
    .unwrap();
    let recorded = record(&server.context(), id);

    assert_eq!(
        polled["checkout"],
        json!({ "name": "notes", "here": false, "removed": true })
    );
    assert_eq!(
        polled["working_tree_changed"], false,
        "a removed checkout has no files to record"
    );
    assert_eq!(body(&held)["source"], MARKDOWN);
    assert_eq!(
        recorded,
        Err(ApiError::conflict(format!(
            "{id} belongs to checkout `notes`, which no longer exists, so its files cannot be \
             read. Run `jp review submit {id}` from another checkout to adopt it."
        )))
    );
    assert_eq!(
        server.store.peek(id).unwrap().versions.len(),
        1,
        "no version should be recorded"
    );
    assert_eq!(listed.request_count(), 0);
}

#[test]
fn a_review_or_version_that_isnt_there_is_not_found() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let other: ReviewId = "R-0000000".parse().unwrap();

    assert_eq!(
        review_id("nope"),
        Err(ApiError::not_found("No review nope."))
    );
    assert_eq!(
        detail(&workspace, other, &DetailQuery::default(), None),
        Err(ApiError::not_found("No review R-0000000."))
    );
    assert_eq!(
        detail(
            &workspace,
            id,
            &DetailQuery {
                revision: None,
                version: Some(9),
            },
            None
        ),
        Err(ApiError::not_found(format!(
            "{id} has no version 9; its latest is 1."
        )))
    );
    assert_eq!(
        comment_ref(id, "0"),
        Err(ApiError::not_found(format!("No comment {id}#0.")))
    );
    assert_eq!(
        version_number(id, "x"),
        Err(ApiError::not_found(format!("{id} has no version x.")))
    );
}

#[test]
fn markdown_is_rendered_as_markdown_and_other_files_as_text() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let html = |path: &str| FileQuery {
        path: path.to_owned(),
        format: Format::Html,
    };

    let markdown = body(&file(&workspace.store, id, 1, &html("docs/a.md")).unwrap());
    let text = body(&file(&workspace.store, id, 1, &html("docs/b.txt")).unwrap());

    assert_eq!(markdown["source"], MARKDOWN);
    // The heading carries the anchor the site gives it.
    assert_eq!(
        markdown["html"],
        "<h1 id=\"title\"><span data-s=\"2\" data-e=\"7\">Title</span></h1>\n<p><span \
         data-s=\"9\" data-e=\"20\">First line.</span>\n<span data-s=\"21\" data-e=\"33\">Second \
         line.</span></p>\n"
    );
    assert_eq!(
        markdown["headings"],
        json!([{ "level": 1, "text": "Title", "anchor": "title" }])
    );
    assert_eq!(
        text["html"],
        "<pre><span data-s=\"0\" data-e=\"12\">plain &lt;text&gt;</span>\n</pre>\n"
    );
    assert_eq!(text.get("headings"), None, "a text file has none");
}

#[test]
fn a_file_as_text_carries_only_its_source() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);

    let reply = file(&workspace.store, id, 1, &FileQuery {
        path: "docs/b.txt".to_owned(),
        format: Format::Text,
    })
    .unwrap();

    assert_eq!(
        body(&reply),
        json!({
            "review": id.to_string(),
            "version": 1,
            "path": "docs/b.txt",
            "source": "plain <text>\n"
        })
    );
}

#[test]
fn a_file_the_review_doesnt_track_or_the_version_lacks_is_not_found() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    fs::remove_file(workspace.root().join("docs/b.txt")).unwrap();
    record_tree(&workspace, id);
    let text = |path: &str| FileQuery {
        path: path.to_owned(),
        format: Format::Text,
    };

    assert_eq!(
        file(&workspace.store, id, 2, &text("docs/b.txt")),
        Err(ApiError::not_found("docs/b.txt is absent from version 2."))
    );
    assert_eq!(
        file(&workspace.store, id, 1, &text("docs/c.md")),
        Err(ApiError::not_found(format!(
            "`docs/c.md` is not a file in {id}, which tracks docs/a.md, docs/b.txt."
        )))
    );
}

#[test]
fn a_diff_can_be_of_one_file() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    fs::write(workspace.root().join("docs/a.md"), "# Title\n").unwrap();
    fs::write(workspace.root().join("docs/b.txt"), "changed\n").unwrap();
    record_tree(&workspace, id);

    let both = body(&diff(&workspace.store, id, &DiffQuery::default()).unwrap());
    let one = body(
        &diff(&workspace.store, id, &DiffQuery {
            from: Some(1),
            to: Some(2),
            path: Some("docs/b.txt".to_owned()),
            ..DiffQuery::default()
        })
        .unwrap(),
    );

    assert_eq!(
        (both["from"].clone(), both["to"].clone()),
        (json!(1), json!(2))
    );
    assert_eq!(both["files"].as_array().unwrap().len(), 2);
    assert_eq!(one["files"].as_array().unwrap().len(), 1);
    assert_eq!(one["files"][0]["path"], "docs/b.txt");
}

/// The changes are placed in the later version, for a page rendering it to
/// highlight: the lines removed from `docs/a.md` were at its end, and the one
/// line of `docs/b.txt` changed.
#[test]
fn a_diff_places_what_changed_in_the_later_version() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    fs::write(workspace.root().join("docs/a.md"), "# Title\n").unwrap();
    fs::write(workspace.root().join("docs/b.txt"), "changed\n").unwrap();
    record_tree(&workspace, id);

    let changes = body(&diff(&workspace.store, id, &DiffQuery::default()).unwrap());

    assert_eq!(
        (
            changes["files"][0]["added"].clone(),
            changes["files"][0]["removed"].clone()
        ),
        (json!([]), json!([8]))
    );
    assert_eq!(
        (
            changes["files"][1]["added"].clone(),
            changes["files"][1]["removed"].clone()
        ),
        (json!([[0, 7]]), json!([]))
    );
}

/// What a pass changed is from the version it was sent against to the one
/// recorded when it ended, which only an ended pass has.
#[test]
fn a_diff_can_be_of_what_a_pass_changed() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let pass = send(&workspace, id);
    let of_pass = |pass, from| DiffQuery {
        pass: Some(pass),
        from,
        ..DiffQuery::default()
    };

    assert_eq!(
        diff(&workspace.store, id, &of_pass(1, None)),
        Err(ApiError::conflict(format!(
            "Pass 1 of {id} is still running; what it changes is recorded when it ends."
        )))
    );

    fs::write(workspace.root().join("docs/b.txt"), "changed\n").unwrap();
    record_tree(&workspace, id);
    workspace
        .store
        .update(id, |review, _| {
            review.passes.end(1, Ended {
                outcome: Outcome::Completed,
                at: now(),
                version: Some(2),
                error: None,
                answer: None,
            });
            Ok::<_, String>(())
        })
        .unwrap();
    drop(pass);

    let changed = body(&diff(&workspace.store, id, &of_pass(1, None)).unwrap());
    assert_eq!(
        (changed["from"].clone(), changed["to"].clone()),
        (json!(1), json!(2))
    );
    assert_eq!(changed["files"][0]["path"], "docs/b.txt");
    assert_eq!(
        diff(&workspace.store, id, &of_pass(2, None)),
        Err(ApiError::not_found(format!("{id} has no pass 2.")))
    );
    assert_eq!(
        diff(&workspace.store, id, &of_pass(1, Some(1))),
        Err(ApiError::invalid(
            "Name either `pass`, or `from` and `to`, not both."
        ))
    );
}

/// The browser addresses the text by bytes; the review keeps lines and columns,
/// and gives the bytes back in every projection.
#[test]
fn a_comment_on_bytes_is_kept_as_lines_and_columns() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);

    let reply = comment(
        &workspace.context(),
        id,
        new_comment(
            &json!({ "version": 1, "path": "docs/a.md", "bytes": [9, 14] }),
            "Name it.",
        ),
    )
    .unwrap();

    let made = body(&reply);
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(made["id"], format!("{id}#1"));
    assert_eq!(made["status"], "draft");
    assert_eq!(made["excerpt"], "First");
    assert_eq!(
        made["body_html"],
        "<p><span data-s=\"0\" data-e=\"8\">Name it.</span></p>\n"
    );
    assert_eq!(
        made["anchor"],
        json!({
            "version": 1,
            "path": "docs/a.md",
            "range": "3:1-3:6",
            "projected": { "version": 1, "range": "3:1-3:6", "bytes": [9, 14] },
            "outdated": false
        })
    );
}

#[test]
fn a_comment_without_an_anchor_is_on_the_review_in_its_latest_version() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);

    let reply = comment(
        &workspace.context(),
        id,
        serde_json::from_value(json!({ "body": "Too long." })).unwrap(),
    )
    .unwrap();

    assert_eq!(
        body(&reply)["anchor"],
        json!({ "version": 1, "projected": { "version": 1 }, "outdated": false })
    );
}

#[test]
fn a_range_names_its_file_and_the_version_it_was_read_in() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let refused =
        |anchor: Value| comment(&workspace.context(), id, new_comment(&anchor, "x")).unwrap_err();

    assert_eq!(
        refused(json!({ "version": 1, "range": "3" })),
        ApiError::invalid("A range needs `path`, the file it is in.")
    );
    assert_eq!(
        refused(json!({ "path": "docs/a.md", "range": "3" })),
        ApiError::invalid("A range needs `version`, the version of the file it was read in.")
    );
    assert_eq!(
        refused(json!({ "version": 1, "path": "docs/a.md", "range": "3", "bytes": [0, 1] })),
        ApiError::invalid("Give the range as `range` or as `bytes`, not both.")
    );
    assert_eq!(
        refused(json!({ "version": 1, "path": "docs/a.md", "range": "9" })),
        ApiError::invalid("9 lies outside docs/a.md as version 1 holds it.")
    );
    assert_eq!(
        refused(json!({ "version": 1, "path": "docs/a.md", "bytes": [0, 999] })),
        ApiError::invalid(
            "Bytes 0 to 999 lie outside docs/a.md as version 1 holds it, inside a character, or \
             end before they start."
        )
    );
    assert_eq!(
        refused(json!({ "version": 1, "path": "docs/c.md" })).status,
        StatusCode::NOT_FOUND
    );
}

#[test]
fn a_comment_the_review_refuses_answers_with_the_status_that_fits() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);

    let empty = comment(
        &workspace.context(),
        id,
        new_comment(&json!({ "version": 1 }), " "),
    );
    close(&workspace.store, id).unwrap();
    let closed = comment(&workspace.context(), id, new_comment(&json!(null), "Late."));

    assert_eq!(empty, Err(ApiError::invalid("The body is empty.")));
    assert_eq!(closed, Err(ApiError::conflict(format!("{id} is closed."))));
}

#[test]
fn a_question_is_persisted_and_rejects_a_suggestion() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let anchor = json!({ "version": 1, "path": "docs/a.md", "range": "3" });

    let asked = comment(
        &workspace.context(),
        id,
        serde_json::from_value(json!({
            "anchor": anchor,
            "body": "Why this line?",
            "question": true
        }))
        .unwrap(),
    )
    .unwrap();
    let suggested = comment(
        &workspace.context(),
        id,
        serde_json::from_value(json!({
            "anchor": anchor,
            "body": "Why this line?",
            "suggestion": "Line one.",
            "question": true
        }))
        .unwrap(),
    );

    assert_eq!(body(&asked)["question"], true);
    assert_eq!(
        suggested,
        Err(ApiError::invalid("A question cannot include a suggestion."))
    );
}

#[test]
fn a_draft_is_edited_and_withdrawn() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    comment(
        &workspace.context(),
        id,
        new_comment(&json!(null), "Draft."),
    )
    .unwrap();
    let first = CommentRef {
        review: id,
        number: 1,
    };

    let edited = edit(
        &workspace.context(),
        first,
        serde_json::from_value(json!({
            "anchor": { "version": 1, "path": "docs/a.md", "range": "3" },
            "suggestion": "Line one."
        }))
        .unwrap(),
    )
    .unwrap();
    let withdrawn = withdraw(&workspace.store, first, &WithdrawQuery::default()).unwrap();

    assert_eq!(body(&edited)["suggestion"], "Line one.");
    assert_eq!(body(&edited)["body"], "Draft.");
    assert_eq!(
        body(&withdrawn),
        json!({ "id": format!("{id}#1"), "withdrawn": "comment" })
    );
    assert_eq!(
        withdraw(&workspace.store, first, &WithdrawQuery::default()),
        Err(ApiError::not_found(format!("{id}#1 was withdrawn.")))
    );
}

/// A reply goes on a sent comment, and resolving one closes it.
#[test]
fn a_sent_comment_takes_a_reply_and_is_resolved() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    comment(&workspace.context(), id, new_comment(&json!(null), "Hm.")).unwrap();
    let first = CommentRef {
        review: id,
        number: 1,
    };
    let replying = ReplyRequest {
        body: " Why? ".to_owned(),
    };

    assert_eq!(
        reply(&workspace.context(), first, &replying),
        Err(ApiError::conflict(format!(
            "{id}#1 is a draft, not yet sent."
        )))
    );
    let pass = send(&workspace, id);
    end(&workspace, id);
    drop(pass);
    let replied = reply(&workspace.context(), first, &replying).unwrap();
    assert_eq!(body(&replied)["draft_reply"]["body"], "Why?");

    withdraw(&workspace.store, first, &WithdrawQuery::default()).unwrap();
    let resolved = resolve(&workspace.store, first).unwrap();
    assert_eq!(
        body(&resolved),
        json!({ "id": format!("{id}#1"), "outcome": "resolved" })
    );
}

#[test]
fn a_resolved_comment_is_opened_again() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    comment(&workspace.context(), id, new_comment(&json!(null), "Hm.")).unwrap();
    comment(
        &workspace.context(),
        id,
        new_comment(&json!(null), "Later."),
    )
    .unwrap();
    let first = CommentRef {
        review: id,
        number: 1,
    };
    let pass = send(&workspace, id);
    end(&workspace, id);
    drop(pass);
    comment(&workspace.context(), id, new_comment(&json!(null), "New.")).unwrap();
    resolve(&workspace.store, first).unwrap();

    let reopened = reopen_comment(&workspace.store, first).unwrap();
    let again = reopen_comment(&workspace.store, first).unwrap();

    assert_eq!(reopened.status, StatusCode::OK);
    assert_eq!(body(&reopened)["id"], format!("{id}#1"));
    assert_eq!(body(&reopened)["status"], "open");
    assert_eq!(body(&reopened).get("resolved_at"), None);
    assert_eq!(body(&again)["status"], "open");
    assert_eq!(
        reopen_comment(&workspace.store, CommentRef {
            review: id,
            number: 3,
        }),
        Err(ApiError::conflict(format!(
            "{id}#3 is a draft, not yet sent."
        )))
    );
    assert_eq!(
        reopen_comment(&workspace.store, CommentRef {
            review: id,
            number: 9,
        }),
        Err(ApiError::not_found(format!("No comment {id}#9.")))
    );
}

/// A sent comment moved to another line shows where it was; a draft moved shows
/// nothing of it.
#[test]
fn a_moved_comment_records_where_it_was_once_sent() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let line = |range: &str| json!({ "version": 1, "path": "docs/a.md", "range": range });
    comment(&workspace.context(), id, new_comment(&line("3"), "Sent.")).unwrap();
    let pass = send(&workspace, id);
    end(&workspace, id);
    drop(pass);
    comment(&workspace.context(), id, new_comment(&line("3"), "Draft.")).unwrap();
    let (sent, draft) = (
        CommentRef {
            review: id,
            number: 1,
        },
        CommentRef {
            review: id,
            number: 2,
        },
    );

    let moved = body(&move_comment(&workspace.context(), sent, place(&line("4"))).unwrap());
    let redrafted = body(&move_comment(&workspace.context(), draft, place(&line("4"))).unwrap());

    assert_eq!(moved["anchor"]["range"], "4");
    assert_eq!(moved["moves"][0]["path"], "docs/a.md");
    assert_eq!(moved["moves"][0]["range"], "3");
    assert_eq!(moved["moves"][0]["version"], 1);
    assert_eq!(moved["moves"][0]["after"], 0);
    assert_eq!(redrafted["anchor"]["range"], "4");
    assert_eq!(redrafted.get("moves"), None);
    assert_eq!(
        move_comment(
            &workspace.context(),
            sent,
            place(&json!({ "path": "docs/a.md" }))
        ),
        Err(ApiError::invalid(
            "Only range-anchored comments can be moved, and only to another range."
        ))
    );
}

/// The assistant answering a running pass could no longer write its replies.
#[test]
fn a_review_with_a_pass_running_is_not_closed() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let pass = send(&workspace, id);

    assert_eq!(
        close(&workspace.store, id),
        Err(ApiError::conflict(format!("Pass 1 of {id} has not ended.")))
    );
    end(&workspace, id);
    drop(pass);
    assert_eq!(
        body(&close(&workspace.store, id).unwrap())["status"],
        "closed"
    );
}

fn place(anchor: &Value) -> AnchorRequest {
    serde_json::from_value(anchor.clone()).unwrap()
}

/// The review as `GET /api/reviews/{id}` answers it, in its latest version.
fn shown(workspace: &Workspace, id: ReviewId) -> Value {
    let reply = detail(workspace, id, &DetailQuery::default(), None).unwrap();

    body(&reply)["review"].clone()
}

#[test]
fn a_closed_review_is_opened_again() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    close(&workspace.store, id).unwrap();

    let reopened = reopen(&workspace.store, id).unwrap();
    let again = reopen(&workspace.store, id).unwrap();
    let commented = comment(&workspace.context(), id, new_comment(&json!(null), "More."));

    assert_eq!(reopened.status, StatusCode::OK);
    assert_eq!(body(&reopened)["status"], "open");
    assert_eq!(body(&reopened).get("closed_at"), None);
    assert_eq!(body(&again)["status"], "open");
    assert_eq!(commented.map(|reply| reply.status), Ok(StatusCode::CREATED));
}

#[test]
fn a_passage_approved_is_listed_with_the_review() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);

    let reply = approve(
        &workspace.context(),
        id,
        place(&json!({ "version": 1, "path": "docs/a.md", "bytes": [9, 14] })),
    )
    .unwrap();

    let made = body(&reply);
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(made["number"], 1);
    assert_eq!(made["author"], "Jane Doe <jane@example.com>");
    assert_eq!(made["excerpt"], "First");
    assert_eq!(
        made["anchor"],
        json!({
            "version": 1,
            "path": "docs/a.md",
            "range": "3:1-3:6",
            "projected": { "version": 1, "range": "3:1-3:6", "bytes": [9, 14] },
            "outdated": false
        })
    );
    assert_eq!(shown(&workspace, id)["approvals"], json!([made]));
}

/// The approval was of the text as it stood.
#[test]
fn an_approval_is_outdated_once_a_line_of_its_passage_changes() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    approve(
        &workspace.context(),
        id,
        place(&json!({ "version": 1, "path": "docs/a.md", "range": "3" })),
    )
    .unwrap();
    approve(
        &workspace.context(),
        id,
        place(&json!({ "version": 1, "path": "docs/a.md", "range": "4" })),
    )
    .unwrap();

    fs::write(
        workspace.root().join("docs/a.md"),
        "# Title\n\nFirst line, changed.\nSecond line.\n",
    )
    .unwrap();
    record_tree(&workspace, id);

    let approvals = shown(&workspace, id)["approvals"].clone();
    assert_eq!(
        approvals[0]["anchor"],
        json!({
            "version": 1,
            "path": "docs/a.md",
            "range": "3",
            "outdated": true,
            "resolved": { "version": 1, "range": "3", "bytes": [9, 20] },
            "replaced": {
                "version": 2,
                "range": "3",
                "bytes": [9, 29],
                "text": "First line, changed.",
                "was": "First line."
            }
        })
    );
    assert_eq!(
        approvals[1]["anchor"]["projected"],
        json!({ "version": 2, "range": "4", "bytes": [30, 42] })
    );
}

/// Comment `#1` on `Second` in line 4, sent in pass 1, whose turn writes
/// `after` to `docs/a.md` and records it as version 2.
fn rewritten_by_a_pass(after: &str) -> (Utf8TempDir, Workspace, ReviewId) {
    let (tmp, workspace) = workspace();
    let id = started(&workspace);
    comment(
        &workspace.context(),
        id,
        new_comment(
            &json!({ "version": 1, "path": "docs/a.md", "range": "4:1-4:7" }),
            "Say which.",
        ),
    )
    .unwrap();
    let pass = send(&workspace, id);
    fs::write(workspace.root().join("docs/a.md"), after).unwrap();
    record_tree(&workspace, id);
    workspace
        .store
        .update(id, |review, _| {
            review.passes.end(1, Ended {
                outcome: Outcome::Completed,
                at: now(),
                version: Some(2),
                error: None,
                answer: None,
            });
            Ok::<_, String>(())
        })
        .unwrap();
    drop(pass);

    (tmp, workspace, id)
}

/// The comment's text is gone, and the lines the pass wrote in its place say
/// where to look and what it became.
#[test]
fn an_outdated_comment_names_the_lines_that_replaced_its_text() {
    let (_tmp, workspace, id) =
        rewritten_by_a_pass("# Title\n\nAdded.\nFirst line.\nThe second line.\nAnd a third.\n");

    assert_eq!(
        shown(&workspace, id)["comments"][0]["anchor"],
        json!({
            "version": 1,
            "path": "docs/a.md",
            "range": "4:1-4:7",
            "outdated": true,
            "resolved": { "version": 1, "range": "4:1-4:7", "bytes": [21, 27] },
            "replaced": {
                "version": 2,
                "pass": 1,
                "range": "5-6",
                "bytes": [28, 57],
                "text": "The second line.\nAnd a third.",
                "was": "Second line."
            }
        })
    );
}

/// A cell of another row growing pads this row again, and the comment on it
/// stays on its word.
#[test]
fn a_comment_on_a_table_cell_survives_the_table_being_padded_again() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    fs::write(
        workspace.root().join("docs/a.md"),
        "| a | x |\n| - | - |\n| b | y |\n",
    )
    .unwrap();
    record_tree(&workspace, id);
    comment(
        &workspace.context(),
        id,
        new_comment(
            &json!({ "version": 2, "path": "docs/a.md", "range": "1:7-1:8" }),
            "Why x?",
        ),
    )
    .unwrap();
    fs::write(
        workspace.root().join("docs/a.md"),
        "| a   | x |\n| --- | - |\n| bcd | y |\n",
    )
    .unwrap();
    record_tree(&workspace, id);

    assert_eq!(
        shown(&workspace, id)["comments"][0]["anchor"],
        json!({
            "version": 2,
            "path": "docs/a.md",
            "range": "1:7-1:8",
            "projected": { "version": 3, "range": "1:9-1:10", "bytes": [8, 9] },
            "outdated": false
        })
    );
}

/// A reply pointing at the word it wrote is placed in the version shown, with
/// that word, beside the lines the diff names.
#[test]
fn a_reply_carries_where_its_change_was_made() {
    let (_tmp, workspace, id) =
        rewritten_by_a_pass("# Title\n\nAdded.\nFirst line.\nThe second line.\nAnd a third.\n");
    workspace
        .store
        .update(id, |review, _| {
            review
                .answer(1, model::Reply {
                    role: Role::Assistant,
                    author: "jp".to_owned(),
                    created_at: now(),
                    body: "Named it.".to_owned(),
                    verdict: Some(Verdict::Accept),
                    pass: None,
                    change: Some(Anchor {
                        version: 2,
                        target: Target::Range("docs/a.md".to_owned(), "5:5-5:11".parse().unwrap()),
                    }),
                    reference: None,
                    proposed: None,
                    suggestion: None,
                })
                .map_err(|refusal| refusal.message(id))
        })
        .unwrap();

    assert_eq!(
        shown(&workspace, id)["comments"][0]["replies"][0]["change"],
        json!({
            "anchor": {
                "version": 2,
                "path": "docs/a.md",
                "range": "5:5-5:11",
                "projected": { "version": 2, "range": "5:5-5:11", "bytes": [32, 38] },
                "outdated": false
            },
            "excerpt": "second"
        })
    );
}

/// The pass rewrote the line before the comment's text in the same change as
/// the comment's line, so the card compares both lines on both sides, rather
/// than the comment's word against two rewritten lines.
#[test]
fn an_outdated_comment_carries_both_sides_of_the_change_to_its_text() {
    let (_tmp, workspace, id) =
        rewritten_by_a_pass("# Title\n\nFirst line, rewritten.\nThe second line.\n");

    assert_eq!(
        shown(&workspace, id)["comments"][0]["anchor"]["replaced"],
        json!({
            "version": 2,
            "pass": 1,
            "range": "3-4",
            "bytes": [9, 48],
            "text": "First line, rewritten.\nThe second line.",
            "was": "First line.\nSecond line."
        })
    );
}

#[test]
fn an_outdated_comment_whose_text_was_removed_names_where_it_was() {
    let (_tmp, workspace, id) = rewritten_by_a_pass("# Title\n\nFirst line.\n");

    assert_eq!(
        shown(&workspace, id)["comments"][0]["anchor"]["replaced"],
        json!({ "version": 2, "pass": 1, "bytes": [21, 21], "was": "Second line." })
    );
}

/// An approval is anchored to the passage text: if a later version restores the
/// modified lines, the approval resolves again.
#[test]
fn an_approval_holds_again_once_its_passage_is_restored() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    approve(
        &workspace.context(),
        id,
        place(&json!({ "version": 1, "path": "docs/a.md", "range": "3" })),
    )
    .unwrap();
    fs::write(
        workspace.root().join("docs/a.md"),
        "# Title\n\nFirst line, changed.\nSecond line.\n",
    )
    .unwrap();
    record_tree(&workspace, id);
    assert_eq!(
        shown(&workspace, id)["approvals"][0]["anchor"]["outdated"],
        true
    );

    fs::write(workspace.root().join("docs/a.md"), MARKDOWN).unwrap();
    record_tree(&workspace, id);

    assert_eq!(
        shown(&workspace, id)["approvals"][0]["anchor"],
        json!({
            "version": 1,
            "path": "docs/a.md",
            "range": "3",
            "projected": { "version": 3, "range": "3", "bytes": [9, 20] },
            "outdated": false
        })
    );
}

#[test]
fn an_approval_is_taken_back_by_its_number() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    approve(
        &workspace.context(),
        id,
        place(&json!({ "version": 1, "path": "docs/a.md", "range": "3" })),
    )
    .unwrap();

    let taken = unapprove(&workspace.store, id, 1).unwrap();
    let again = unapprove(&workspace.store, id, 1);

    assert_eq!(
        body(&taken),
        json!({ "review": id.to_string(), "approval": 1 })
    );
    assert_eq!(
        again,
        Err(ApiError::not_found(format!("{id} has no approval 1.")))
    );
    assert_eq!(shown(&workspace, id).get("approvals"), None);
}

#[test]
fn only_a_range_is_approved_or_read_to() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let whole_file = json!({ "version": 1, "path": "docs/a.md" });

    assert_eq!(
        approve(&workspace.context(), id, place(&whole_file)),
        Err(ApiError::invalid(
            "An approval is of a range of a file: lines, or a span within them."
        ))
    );
    assert_eq!(
        read_until(&workspace.context(), id, place(&whole_file)),
        Err(ApiError::invalid(
            "Name the last line read, as a range in `path`."
        ))
    );
}

/// The browser names the end of the block read by its bytes; the review keeps
/// the line, which moves with the lines added above it.
#[test]
fn a_file_is_read_through_the_last_line_of_a_range() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);

    let reply = read_until(
        &workspace.context(),
        id,
        place(&json!({ "version": 1, "path": "docs/a.md", "bytes": [20, 20] })),
    )
    .unwrap();

    let read = body(&reply);
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(read["path"], "docs/a.md");
    assert_eq!(read["author"], "Jane Doe <jane@example.com>");
    assert_eq!((&read["version"], &read["line"]), (&json!(1), &json!(3)));
    assert_eq!(
        read["projected"],
        json!({ "version": 1, "range": "3", "bytes": [9, 20] })
    );

    fs::write(
        workspace.root().join("docs/a.md"),
        format!("Intro.\n{MARKDOWN}"),
    )
    .unwrap();
    record_tree(&workspace, id);

    let listed = shown(&workspace, id)["read_until"].clone();
    assert_eq!(listed.as_array().map(Vec::len), Some(1));
    assert_eq!(
        (&listed[0]["version"], &listed[0]["line"]),
        (&json!(1), &json!(3))
    );
    assert_eq!(
        listed[0]["projected"],
        json!({ "version": 2, "range": "4", "bytes": [16, 27] })
    );
}

#[test]
fn reading_a_file_further_replaces_how_far_it_was_read() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let read = |range: &str| {
        read_until(
            &workspace.context(),
            id,
            place(&json!({ "version": 1, "path": "docs/a.md", "range": range })),
        )
        .unwrap()
    };

    read("1");
    read("3-4");

    let listed = shown(&workspace, id)["read_until"].clone();
    assert_eq!(listed.as_array().map(Vec::len), Some(1));
    assert_eq!(listed[0]["line"], 4);
}

#[test]
fn how_far_a_file_was_read_is_forgotten() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    read_until(
        &workspace.context(),
        id,
        place(&json!({ "version": 1, "path": "docs/a.md", "range": "3" })),
    )
    .unwrap();
    let forget = |path: &str| {
        unread(&workspace.store, id, &ReadQuery {
            path: path.to_owned(),
        })
    };

    let cleared = forget("docs/a.md").unwrap();
    let again = forget("docs/a.md").unwrap();

    assert_eq!(
        body(&cleared),
        json!({ "review": id.to_string(), "path": "docs/a.md", "cleared": true })
    );
    assert_eq!(body(&again)["cleared"], false);
    assert_eq!(
        forget("docs/c.md").map_err(|error| error.status),
        Err(StatusCode::NOT_FOUND)
    );
    assert_eq!(shown(&workspace, id).get("read_until"), None);
}

#[test]
fn a_closed_review_takes_no_approval_and_no_line_read() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let line = json!({ "version": 1, "path": "docs/a.md", "range": "3" });
    approve(&workspace.context(), id, place(&line)).unwrap();
    read_until(&workspace.context(), id, place(&line)).unwrap();
    close(&workspace.store, id).unwrap();
    let closed = || Err(ApiError::conflict(format!("{id} is closed.")));

    assert_eq!(approve(&workspace.context(), id, place(&line)), closed());
    assert_eq!(unapprove(&workspace.store, id, 1), closed());
    assert_eq!(read_until(&workspace.context(), id, place(&line)), closed());
    assert_eq!(
        unread(&workspace.store, id, &ReadQuery {
            path: "docs/a.md".to_owned(),
        }),
        closed()
    );
}

#[test]
fn pass_request_accepts_conversation_id_and_rejects_invalid_input() {
    let id: ReviewId = "R-1h4k2m9".parse().unwrap();
    let named = |conversation: &str| {
        pass_request(id, PassRequest {
            only: vec![],
            message: None,
            conversation: Some(conversation.to_owned()),
        })
        .map(|request| request.conversation)
    };

    assert_eq!(
        named("jp-c17629384710"),
        Ok(Some("jp-c17629384710".to_owned()))
    );
    assert_eq!(
        named(" 17629384710 "),
        Ok(Some("jp-c17629384710".to_owned()))
    );
    assert_eq!(
        named("the drafting one"),
        Err(ApiError::invalid(
            "`the drafting one` is not a conversation (try jp-c17629384710)."
        ))
    );
    assert_eq!(
        pass_request(id, PassRequest::default()).map(|request| request.conversation),
        Ok(None)
    );
}

#[test]
fn a_refusal_answers_with_the_status_that_fits_it() {
    let id: ReviewId = "R-1h4k2m9".parse().unwrap();
    let status = |refusal: Refusal| ApiError::refused(id, &refusal).status;

    assert_eq!(
        status(Refusal::Comment(2, Why::Missing)),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(Refusal::Comment(2, Why::Withdrawn)),
        StatusCode::NOT_FOUND
    );
    assert_eq!(status(Refusal::Approval(2)), StatusCode::NOT_FOUND);
    assert_eq!(
        status(Refusal::ApprovalWithoutRange),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(status(Refusal::NothingToChange), StatusCode::BAD_REQUEST);
    assert_eq!(
        status(Refusal::SuggestionWithoutRange),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        status(Refusal::QuestionWithSuggestion),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        status(Refusal::Comment(2, Why::Draft)),
        StatusCode::CONFLICT
    );
    assert_eq!(status(Refusal::NothingToSend), StatusCode::CONFLICT);
    assert_eq!(
        status(Refusal::Bound("jp-c1".to_owned())),
        StatusCode::CONFLICT
    );
    assert_eq!(
        ApiError::from(Failure::Other("disk full".to_owned())),
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "disk full")
    );
    assert_eq!(
        ApiError::from(Failure::Invalid("No file at docs/c.md.".to_owned())),
        ApiError::invalid("No file at docs/c.md.")
    );
}

fn rename_a_to_c() -> RenameRequest {
    RenameRequest {
        from: "docs/a.md".to_owned(),
        to: "docs/c.md".to_owned(),
    }
}

#[test]
fn moved_file_reported_missing_until_rename_recorded() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let ctx = workspace.context();
    let on_line_3 = json!({ "version": 1, "path": "docs/a.md", "range": "3" });
    comment(&ctx, id, new_comment(&on_line_3, "Name it.")).unwrap();
    fs::rename(
        workspace.root().join("docs/a.md"),
        workspace.root().join("docs/c.md"),
    )
    .unwrap();
    let polled = || body(&detail(&workspace, id, &DetailQuery::default(), None).unwrap());

    let before = polled();
    let reply = rename(&ctx, id, &rename_a_to_c()).unwrap();
    let after = polled();

    assert_eq!(before["missing"], json!(["docs/a.md"]));
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(
        body(&reply),
        json!({ "review": id.to_string(), "from": "docs/a.md", "to": "docs/c.md", "version": 2 })
    );
    assert_eq!(after.get("missing"), None);
    assert_eq!(after["review"]["files"], json!(["docs/c.md", "docs/b.txt"]));
    assert_eq!(
        after["review"]["comments"][0]["anchor"],
        json!({
            "version": 1,
            "path": "docs/c.md",
            "range": "3",
            "projected": { "version": 2, "range": "3", "bytes": [9, 20] },
            "outdated": false
        })
    );
}

/// The server's checkout keeps `docs/a.md` and has no `docs/c.md`, so reading
/// its files would report nothing missing and refuse the rename.
#[test]
fn missing_files_and_renames_are_read_from_the_checkout_of_the_review() {
    let (_tmp, server, command, _listed) = checkouts();
    let id = started(&command);
    fs::rename(
        command.root().join("docs/a.md"),
        command.root().join("docs/c.md"),
    )
    .unwrap();
    let polled = || body(&detail(&server, id, &DetailQuery::default(), None).unwrap());

    let before = polled();
    let reply = rename(&server.context(), id, &rename_a_to_c()).unwrap();
    let after = polled();

    assert_eq!(before["missing"], json!(["docs/a.md"]));
    assert_eq!(
        (reply.status, body(&reply)),
        (
            StatusCode::CREATED,
            json!({ "review": id.to_string(), "from": "docs/a.md", "to": "docs/c.md", "version": 2 })
        )
    );
    assert_eq!(after.get("missing"), None);
    assert_eq!(after["review"]["files"], json!(["docs/c.md", "docs/b.txt"]));
}

#[test]
fn missing_file_suppressed_while_pass_runs() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let pass = send(&workspace, id);
    fs::remove_file(workspace.root().join("docs/a.md")).unwrap();

    let polled = body(&detail(&workspace, id, &DetailQuery::default(), None).unwrap());

    assert_eq!(polled.get("missing"), None);
    drop(pass);
}

#[test]
fn former_path_resolves_in_file_endpoint() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    fs::rename(
        workspace.root().join("docs/a.md"),
        workspace.root().join("docs/c.md"),
    )
    .unwrap();
    rename(&workspace.context(), id, &rename_a_to_c()).unwrap();

    let reply = file(&workspace.store, id, 1, &FileQuery {
        path: "docs/a.md".to_owned(),
        format: Format::Text,
    })
    .unwrap();

    assert_eq!(
        body(&reply),
        json!({
            "review": id.to_string(),
            "version": 1,
            "path": "docs/c.md",
            "source": MARKDOWN
        })
    );
}

#[test]
fn rename_refusals_return_expected_statuses_and_leave_review_unchanged() {
    let (_tmp, workspace) = workspace();
    let id = started(&workspace);
    let ctx = workspace.context();
    let asked = |from: &str, to: &str| {
        rename(&ctx, id, &RenameRequest {
            from: from.to_owned(),
            to: to.to_owned(),
        })
    };

    assert_eq!(
        asked("docs/a.md", "docs/c.md"),
        Err(ApiError::invalid("No file at docs/c.md."))
    );
    assert_eq!(
        asked("docs/a.md", "../c.md"),
        Err(ApiError::invalid("../c.md is outside the workspace."))
    );
    fs::write(workspace.root().join("docs/c.md"), MARKDOWN).unwrap();
    assert_eq!(
        asked("docs/a.md", "docs/c.md"),
        Err(ApiError::conflict(
            "`docs/a.md` still exists in the working tree. Recording a rename does not move \
             files. Move the file first, or pass the tracked path that moved."
        ))
    );
    assert_eq!(
        asked("docs/z.md", "docs/c.md"),
        Err(ApiError::not_found(format!(
            "`docs/z.md` is not a file in {id}, which tracks docs/a.md, docs/b.txt."
        )))
    );
    assert_eq!(
        asked("docs/a.md", "docs/b.txt"),
        Err(ApiError::conflict(format!(
            "{id} already tracks `docs/b.txt`."
        )))
    );
    assert_eq!(workspace.store.read(id).unwrap().revision, 1);
}

#[test]
fn an_error_is_answered_as_json() {
    assert_eq!(
        ApiError::not_found("No review R-1h4k2m9.").body(),
        r#"{"error":"No review R-1h4k2m9."}"#
    );
}
