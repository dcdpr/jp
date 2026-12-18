use std::fs;

use camino_tempfile::Utf8TempDir;
use jp_plugin::message::{OutputFormat, PathsInfo, WorkspaceInfo};
use jp_tool::FsRule;
use serde_json::json;

use super::*;

fn workspace() -> Utf8TempDir {
    let root = Utf8TempDir::new().unwrap();
    let rfds = root.path().join("docs/rfd");
    let tickets = root.path().join("docs/ticket");
    fs::create_dir_all(rfds.join("drafts")).unwrap();
    fs::create_dir_all(&tickets).unwrap();

    fs::write(
        rfds.join("042-ordered-things.md"),
        "# RFD 042: Ordered Things\n\n- **Status**: Accepted\n- **Category**: Design\n- \
         **Summary**: Keeps things in order.\n",
    )
    .unwrap();
    fs::write(
        rfds.join("drafts/D05-sketch.md"),
        "# RFD D05: Sketch\n\n- **Status**: Draft\n- **Category**: Guide\n",
    )
    .unwrap();
    fs::write(
        rfds.join(".priority.json"),
        r#"{"planned": [{"milestone": null, "ids": ["042"]}], "backlog": ["D05"]}"#,
    )
    .unwrap();
    fs::write(
        tickets.join("02wt0k1-track.md"),
        "# Ordered things\n\n- **Status**: In Progress\n- **Authors**: jp\n- **Date**: \
         2026-08-05\n- **Label**: tracking-rfd=042\n",
    )
    .unwrap();

    root
}

fn init(root: &Utf8TempDir, config: Value) -> InitMessage {
    InitMessage {
        version: jp_plugin::PROTOCOL_VERSION,
        workspace: WorkspaceInfo {
            root: root.path().to_path_buf(),
            storage: root.path().join(".jp"),
            id: "test".to_owned(),
        },
        paths: PathsInfo::default(),
        config,
        options: Map::new(),
        args: vec![],
        log_level: 0,
        output_format: OutputFormat::Text,
        tool: None,
    }
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        action: ToolAction::Run,
        name: name.to_owned(),
        arguments: object(arguments),
        answers: Map::new(),
        options: Map::new(),
        access: None,
        conversation: "test".to_owned(),
    }
}

fn run_tool(root: &Utf8TempDir, name: &str, arguments: Value) -> Outcome {
    run(
        &init(root, json!({})),
        &call(name, arguments),
        &Options::default(),
    )
}

#[test]
fn list_prints_the_planned_rfds() {
    let root = workspace();

    assert_eq!(
        Outcome::unwrap_content(run_tool(&root, "list", json!({}))),
        concat!(
            "--planned (1), --backlog (1), --all (2), --full\n",
            "\n",
            "Planned (priority order, * in development)\n",
            "\n",
            "  1  *  042  Accepted    Ordered Things\n",
        )
    );
}

/// An empty `category` reads as left out, listing every category.
#[test]
fn list_reads_an_empty_category_as_left_out() {
    let root = workspace();

    assert_eq!(
        Outcome::unwrap_content(run_tool(&root, "list", json!({ "category": "" }))),
        Outcome::unwrap_content(run_tool(&root, "list", json!({}))),
    );
}

/// An empty `ticket` reads as left out, so the draft is a fresh one and takes
/// its title.
#[test]
fn draft_reads_an_empty_ticket_as_left_out() {
    let root = workspace();
    with_template(&root);

    assert_eq!(
        Outcome::unwrap_content(run(
            &init(&root, by_jane()),
            &call(
                "draft",
                json!({ "category": "design", "title": "Tool Limits", "ticket": "" }),
            ),
            &Options::default(),
        )),
        "Created docs/rfd/drafts/D01-tool-limits.md\n"
    );
}

#[test]
fn list_takes_the_sections_and_category_the_command_does() {
    let root = workspace();

    let out = Outcome::unwrap_content(run_tool(
        &root,
        "list",
        json!({ "all": true, "full": true, "category": "guide" }),
    ));

    assert_eq!(
        out,
        concat!(
            "--planned (0), --backlog (1), --all (1)\n",
            "\n",
            "Backlog (not yet ranked)\n",
            "\n",
            "        D05  Draft       Sketch\n",
        )
    );
}

#[test]
fn list_says_when_it_could_not_read_the_board() {
    let root = workspace();
    // Join components in the same order as production code so path separators
    // match on Windows.
    let board = root.path().join("docs/rfd").join(".priority.json");
    fs::write(&board, "<<<<<<< HEAD\n{}\n").unwrap();

    let out = Outcome::unwrap_content(run_tool(&root, "list", json!({})));

    let unranked = format!("No matching RFDs.\n{board} is not valid JSON (");
    assert!(out.starts_with(&unranked), "{out}");
    assert!(out.ends_with("); every RFD reads as unranked.\n"), "{out}");
}

#[test]
fn show_says_when_it_could_not_read_a_ticket() {
    let root = workspace();
    let tickets = root.path().join("docs/ticket");
    fs::write(tickets.join("02wt0k9-broken.md"), "no heading\n").unwrap();

    let out = Outcome::unwrap_content(run_tool(&root, "show", json!({ "id": "D05" })));

    let warning = format!(
        "```\n1 ticket file in {tickets} could not be read; an RFD whose tracking ticket is among \
         them does not show as in development.\n"
    );
    assert!(out.ends_with(&warning), "{out}");
}

#[test]
fn show_prints_one_rfd_as_markdown() {
    let root = workspace();

    let out = Outcome::unwrap_content(run_tool(&root, "show", json!({ "id": "42" })));

    assert_eq!(
        out,
        concat!(
            "```markdown\n",
            "# RFD 042: Ordered Things\n",
            "\n",
            "- **File**: docs/rfd/042-ordered-things.md\n",
            "- **Status**: Accepted\n",
            "- **Category**: Design\n",
            "- **Board**: planned, rank 1\n",
            "- **In development**: yes\n",
            "- **Tracking ticket**: T-02wt0k1 [In Progress] Ordered things\n",
            "\n",
            "Keeps things in order.\n",
            "```",
        )
    );
}

#[test]
fn show_names_the_labels_a_missing_tracking_ticket_takes() {
    let root = trackable();

    let out = Outcome::unwrap_content(run_tool(&root, "show", json!({ "id": "43" })));

    assert!(
        out.ends_with(
            "```\nRFD 043 has no tracking ticket. File one as a ticket labelled \
             `tracking-rfd=043`, or with `jp rfd track 043`."
        ),
        "{out}"
    );
}

#[test]
fn show_with_the_body_fences_it_past_its_own_code_blocks() {
    let root = workspace();
    fs::write(
        root.path().join("docs/rfd/042-ordered-things.md"),
        "# RFD 042: Ordered Things\n\n- **Status**: Accepted\n\n## Design\n\n```sh\njp rfd \
         list\n```\n",
    )
    .unwrap();

    let out = Outcome::unwrap_content(run_tool(&root, "show", json!({ "id": "42", "body": true })));

    assert!(
        out.starts_with("````markdown\n# RFD 042: Ordered Things\n"),
        "{out}"
    );
    assert!(
        out.ends_with(
            "- **Tracking ticket**: T-02wt0k1 [In Progress] Ordered things\n\n## \
             Design\n\n```sh\njp rfd list\n```\n````"
        ),
        "{out}"
    );
}

#[test]
fn show_takes_an_id_as_a_number_or_a_draft_slot() {
    let root = workspace();

    assert!(
        Outcome::unwrap_content(run_tool(&root, "show", json!({ "id": 42 })))
            .contains("# RFD 042:")
    );
    assert!(
        Outcome::unwrap_content(run_tool(&root, "show", json!({ "id": "d5" })))
            .contains("# RFD D05:")
    );
}

#[test]
fn show_names_what_is_wrong_with_an_id() {
    let root = workspace();

    assert_eq!(
        Outcome::unwrap_error_message(run_tool(&root, "show", json!({}))),
        "Missing argument `id`."
    );
    assert_eq!(
        Outcome::unwrap_error_message(run_tool(&root, "show", json!({ "id": "nope" }))),
        "Invalid RFD id 'nope'. Use a number (41) or draft ID (D01)."
    );
    assert_eq!(
        Outcome::unwrap_error_message(run_tool(&root, "show", json!({ "id": true }))),
        "`true` is not an RFD id."
    );
    assert_eq!(
        Outcome::unwrap_error_message(run_tool(&root, "show", json!({ "id": "043" }))),
        "No RFD found with number 043."
    );
}

#[test]
fn an_unknown_tool_names_the_ones_served() {
    let root = workspace();

    assert_eq!(
        Outcome::unwrap_error_message(run_tool(&root, "frobnicate", json!({}))),
        "`jp rfd` serves no tool named `frobnicate`. It serves: abandon, draft, extend, list, \
         promote, rename, renumber, require, show, supersede."
    );
}

#[test]
fn every_served_tool_is_dispatched() {
    let root = workspace();

    for name in TOOLS {
        if let Outcome::Error { message, .. } = run_tool(&root, name, json!({ "id": "042" })) {
            assert!(
                !message.contains("serves no tool named"),
                "{name} is listed but not dispatched"
            );
        }
    }
}

#[test]
fn a_tool_without_a_preview_says_so() {
    let root = workspace();
    let mut call = call("list", json!({}));
    call.action = ToolAction::FormatArguments;

    assert_eq!(
        Outcome::unwrap_error_message(run(&init(&root, json!({})), &call, &Options::default())),
        "`list` has no preview of its own; style its parameters as `function_call` or `json` \
         rather than `tool`."
    );
}

#[test]
fn the_access_policy_has_to_allow_reading() {
    let root = workspace();
    let rfds_only = AccessPolicy {
        fs: vec![FsRule::new("docs/rfd").with_read(true)],
        ..AccessPolicy::default()
    };
    let everything = AccessPolicy {
        fs: vec![FsRule::new("").with_read(true)],
        ..AccessPolicy::default()
    };
    let with_access = |policy: &AccessPolicy| {
        let mut call = call("list", json!({}));
        call.access = Some(serde_json::to_value(policy).unwrap());
        run(&init(&root, json!({})), &call, &Options::default())
    };

    let message = Outcome::unwrap_error_message(with_access(&rfds_only));
    assert!(
        message.starts_with("`list` can't reach the ticket directory: access denied: read on"),
        "{message}"
    );
    assert!(Outcome::unwrap_content(with_access(&everything)).contains("042"));
}

#[test]
fn a_missing_ticket_directory_needs_no_access() {
    let root = workspace();
    fs::remove_dir_all(root.path().join("docs/ticket")).unwrap();
    let mut call = call("list", json!({}));
    call.access = Some(
        serde_json::to_value(AccessPolicy {
            fs: vec![FsRule::new("docs/rfd").with_read(true)],
            ..AccessPolicy::default()
        })
        .unwrap(),
    );

    let out = Outcome::unwrap_content(run(&init(&root, json!({})), &call, &Options::default()));

    // Nothing reads as in development without tickets.
    assert!(out.contains("  1     042"), "{out}");
}

#[test]
fn an_unreadable_access_policy_refuses_the_call() {
    let root = workspace();
    let mut call = call("list", json!({}));
    call.access = Some(json!({ "fs": "everything" }));

    let message =
        Outcome::unwrap_error_message(run(&init(&root, json!({})), &call, &Options::default()));

    assert!(
        message.starts_with("The access policy for this call can't be read: "),
        "{message}"
    );
}

#[test]
fn a_directory_outside_the_workspace_is_refused() {
    let root = workspace();
    let elsewhere = Utf8TempDir::new().unwrap();

    let outside_rfds = Options {
        dir: elsewhere.path().to_path_buf(),
        ..Options::default()
    };
    assert_eq!(
        Outcome::unwrap_error_message(run(
            &init(&root, json!({})),
            &call("list", json!({})),
            &outside_rfds
        )),
        format!(
            "The RFD directory {} is outside the workspace, which is all a tool reaches.",
            elsewhere.path()
        )
    );

    let outside_tickets = json!({
        "plugins": { "command": { "ticket": { "options": { "dir": elsewhere.path() } } } }
    });
    assert_eq!(
        Outcome::unwrap_error_message(run(
            &init(&root, outside_tickets),
            &call("list", json!({})),
            &Options::default()
        )),
        format!(
            "The ticket directory {} is outside the workspace, which is all a tool reaches.",
            elsewhere.path()
        )
    );
}

fn with_policy(name: &str, arguments: Value, rules: Vec<FsRule>) -> ToolCall {
    let mut call = call(name, arguments);
    call.access = Some(
        serde_json::to_value(AccessPolicy {
            fs: rules,
            ..AccessPolicy::default()
        })
        .unwrap(),
    );

    call
}

fn by_jane() -> Value {
    json!({ "user": { "name": "Jane Doe <jane@example.com>" } })
}

fn with_template(root: &Utf8TempDir) {
    fs::write(
        root.path().join("docs/rfd/000-design-template.md"),
        "# RFD NNN: TITLE\n\n- **Status**: Draft\n- **Category**: Design\n- **Authors**: \
         AUTHOR\n- **Date**: DATE\n\n## Summary\n\nWhat.\n",
    )
    .unwrap();
}

#[test]
fn draft_writes_a_draft() {
    let root = workspace();
    with_template(&root);

    let options = Options {
        assistant: "jp".to_owned(),
        ..Options::default()
    };
    let out = Outcome::unwrap_content(run(
        &init(&root, by_jane()),
        &call(
            "draft",
            json!({ "category": "design", "title": "Tool Limits" }),
        ),
        &options,
    ));

    assert_eq!(out, "Created docs/rfd/drafts/D01-tool-limits.md\n");
    let draft = fs::read_to_string(root.path().join("docs/rfd/drafts/D01-tool-limits.md")).unwrap();
    // Tool-created drafts use `options.assistant` rather than `user.name`.
    assert_eq!(
        draft,
        format!(
            "# RFD D01: Tool Limits\n\n- **Status**: Draft\n- **Category**: Design\n- \
             **Authors**: jp\n- **Date**: {}\n\n## Summary\n\nWhat.\n",
            today()
        )
    );
}

#[test]
fn draft_needs_a_title_unless_it_has_a_ticket() {
    let root = workspace();
    with_template(&root);
    let draft = |arguments: Value| {
        run(
            &init(&root, by_jane()),
            &call("draft", arguments),
            &Options::default(),
        )
    };

    assert_eq!(
        Outcome::unwrap_error_message(draft(json!({ "category": "design" }))),
        "Missing argument `title`."
    );
    assert_eq!(
        Outcome::unwrap_content(draft(json!({ "category": "design", "ticket": "02wt0k1" }))),
        "Created docs/rfd/drafts/D01-ordered-things.md\ndocs/ticket/02wt0k1-track.md: promoted to \
         D01, closed as Done\n"
    );
    assert_eq!(
        Outcome::unwrap_error_message(draft(json!({ "category": "design", "ticket": "nope" }))),
        "`nope` is not a ticket id (try T-02wt0kx)."
    );
}

/// Allocating a draft slot scans all tickets for cited draft IDs, so `draft`
/// requires read access to the ticket directory even when not seeding from a
/// ticket.
#[test]
fn draft_has_to_be_allowed_to_read_the_tickets() {
    let root = workspace();
    with_template(&root);
    let rules = vec![FsRule::new("docs/rfd").with_read(true).with_write(true)];

    let message = Outcome::unwrap_error_message(run(
        &init(&root, by_jane()),
        &with_policy(
            "draft",
            json!({ "category": "design", "title": "Tool Limits" }),
            rules,
        ),
        &Options::default(),
    ));

    assert!(
        message.starts_with("`draft` can't reach the ticket directory: access denied: read on"),
        "{message}"
    );
    assert!(
        !root
            .path()
            .join("docs/rfd/drafts/D01-tool-limits.md")
            .exists()
    );
}

#[test]
fn draft_from_a_ticket_has_to_be_allowed_to_write_it() {
    let root = workspace();
    with_template(&root);
    let rules = vec![
        FsRule::new("docs/rfd").with_read(true).with_write(true),
        FsRule::new("docs/ticket").with_read(true),
    ];

    let message = Outcome::unwrap_error_message(run(
        &init(&root, by_jane()),
        &with_policy(
            "draft",
            json!({ "category": "design", "ticket": "02wt0k1" }),
            rules,
        ),
        &Options::default(),
    ));

    assert!(
        message.starts_with("`draft` can't reach the ticket directory: access denied: update on"),
        "{message}"
    );
    assert!(
        !root
            .path()
            .join("docs/rfd/drafts/D01-ordered-things.md")
            .exists()
    );
}

#[test]
fn promote_asks_for_what_the_step_does() {
    let root = workspace();
    let edit_only = || {
        vec![
            FsRule::new("docs/rfd").with_read(true).with_update(true),
            FsRule::new("docs/ticket").with_read(true).with_update(true),
        ]
    };

    let message = Outcome::unwrap_error_message(run(
        &init(&root, json!({})),
        &with_policy("promote", json!({ "id": "D05" }), edit_only()),
        &Options::default(),
    ));
    assert!(
        message.starts_with("`promote` can't reach the RFD directory: access denied: create on"),
        "{message}"
    );

    let out = Outcome::unwrap_content(run(
        &init(&root, json!({})),
        &with_policy("promote", json!({ "id": 42 }), edit_only()),
        &Options::default(),
    ));
    assert_eq!(
        out,
        "docs/rfd/042-ordered-things.md: Accepted -> Implemented\n"
    );
}

#[test]
fn promote_publishes_a_draft() {
    let root = workspace();

    let out = Outcome::unwrap_content(run_tool(&root, "promote", json!({ "id": "D05" })));

    assert_eq!(
        out,
        "docs/rfd/001-sketch.md: Draft -> Discussion (assigned 001)\n"
    );
    assert!(root.path().join("docs/rfd/001-sketch.md").exists());
}

#[test]
fn relationship_tools_take_the_holding_rfd_as_id() {
    let root = workspace();

    assert_eq!(
        Outcome::unwrap_content(run_tool(
            &root,
            "extend",
            json!({ "id": "D05", "target": "042" })
        )),
        "docs/rfd/drafts/D05-sketch.md: Extends: RFD 042\ndocs/rfd/042-ordered-things.md: skipped \
         Extended by: RFD D05 (suppressed: draft -> non-draft)\n"
    );
    assert_eq!(
        Outcome::unwrap_error_message(run_tool(&root, "require", json!({ "id": "042" }))),
        "Missing argument `target`."
    );
    assert_eq!(
        Outcome::unwrap_error_message(run_tool(
            &root,
            "supersede",
            json!({ "id": "042", "target": "043" })
        )),
        "Missing argument `by`."
    );
}

#[test]
fn warnings_follow_the_result() {
    let root = workspace();
    fs::write(
        root.path().join("docs/rfd/043-depended-on.md"),
        "# RFD 043: Depended On\n\n- **Status**: Accepted\n- **Required by**: [RFD \
         050](050-x.md)\n",
    )
    .unwrap();

    let out = Outcome::unwrap_content(run_tool(
        &root,
        "abandon",
        json!({ "id": "043", "reason": "Not needed." }),
    ));

    assert_eq!(
        out,
        "docs/rfd/043-depended-on.md: Abandoned (Accepted -> Abandoned)\nWarning: the following \
         RFDs depend on this one (Required by):\n  RFD 050\nTheir dependency on RFD 043 is now \
         broken; review and update.\n"
    );
}

#[test]
fn rename_and_renumber_move_the_file() {
    let root = workspace();

    let renamed = Outcome::unwrap_content(run_tool(
        &root,
        "rename",
        json!({ "id": "042", "title": "Kept in Order" }),
    ));
    assert!(
        renamed.contains("042-ordered-things.md -> docs/rfd/042-kept-in-order.md\n"),
        "{renamed}"
    );

    let renumbered = Outcome::unwrap_content(run_tool(
        &root,
        "renumber",
        json!({ "id": "042", "new": 97 }),
    ));
    assert!(
        renumbered.contains("042-kept-in-order.md -> docs/rfd/097-kept-in-order.md (042 -> 097)\n"),
        "{renumbered}"
    );
}

#[test]
fn renumber_without_the_workspace_says_what_went_unchecked() {
    let root = workspace();
    let rules = vec![
        FsRule::new("docs/rfd").with_read(true).with_write(true),
        FsRule::new("docs/ticket").with_read(true).with_write(true),
    ];

    let out = Outcome::unwrap_content(run(
        &init(&root, json!({})),
        &with_policy("renumber", json!({ "id": "D05", "new": "D07" }), rules),
        &Options::default(),
    ));

    assert!(
        out.ends_with(
            "References outside docs/rfd/ and docs/ticket/ were not checked: the access policy \
             doesn't allow reading the workspace.\n"
        ),
        "{out}"
    );
    assert!(root.path().join("docs/rfd/drafts/D07-sketch.md").exists());
}

fn trackable() -> Utf8TempDir {
    let root = workspace();
    fs::write(
        root.path().join("docs/rfd/043-more-order.md"),
        "# RFD 043: More Order\n\n- **Status**: Accepted\n",
    )
    .unwrap();

    root
}

#[test]
fn promoting_to_accepted_names_the_labels_of_the_tracking_ticket_it_skipped() {
    let root = trackable();
    fs::write(
        root.path().join("docs/rfd/044-discussed.md"),
        "# RFD 044: Discussed\n\n- **Status**: Discussion\n",
    )
    .unwrap();
    let options = Options {
        links: Links {
            filed_with: vec!["type=tracking".to_owned()],
            ..Links::default()
        },
        ..Options::default()
    };

    let out = Outcome::unwrap_content(run(
        &init(&root, json!({})),
        &call("promote", json!({ "id": "044" })),
        &options,
    ));

    assert_eq!(
        out,
        "docs/rfd/044-discussed.md: Discussion -> Accepted\nSkipped the tracking ticket, which a \
         tool call doesn't offer. When the work starts, file it as a ticket labelled \
         `tracking-rfd=044` and `type=tracking`, or with `jp rfd track 044`.\n"
    );
}

#[test]
fn promoting_to_accepted_names_the_tracking_ticket_it_skipped() {
    let root = trackable();
    fs::write(
        root.path().join("docs/rfd/044-discussed.md"),
        "# RFD 044: Discussed\n\n- **Status**: Discussion\n",
    )
    .unwrap();

    let out = Outcome::unwrap_content(run_tool(&root, "promote", json!({ "id": "044" })));

    assert_eq!(
        out,
        "docs/rfd/044-discussed.md: Discussion -> Accepted\nSkipped the tracking ticket, which a \
         tool call doesn't offer. When the work starts, file it as a ticket labelled \
         `tracking-rfd=044`, or with `jp rfd track 044`.\n"
    );
}

#[test]
fn the_ticket_directory_is_the_one_jp_ticket_uses() {
    let root = workspace();
    fs::rename(root.path().join("docs/ticket"), root.path().join("work")).unwrap();
    let config = json!({
        "plugins": { "command": { "ticket": { "options": { "dir": "work" } } } }
    });

    let out = Outcome::unwrap_content(run(
        &init(&root, config),
        &call("list", json!({})),
        &Options::default(),
    ));

    assert!(out.contains("  1  *  042"), "{out}");
}
