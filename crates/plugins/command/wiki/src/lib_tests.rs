use std::fs;

use camino::{Utf8Path, Utf8PathBuf};
use camino_tempfile::Utf8TempDir;
use jp_plugin::message::{OutputFormat, PathsInfo, ToolAction, WorkspaceInfo};
use jp_tool::Outcome;
use serde_json::{Map, json};

use super::*;

/// A workspace with an initialized wiki and one ticket.
fn workspace() -> Utf8TempDir {
    let root = Utf8TempDir::new().unwrap();
    let wiki = root.path().join("docs/wiki");
    let tickets = root.path().join("docs/ticket");
    fs::create_dir_all(&wiki).unwrap();
    fs::create_dir_all(&tickets).unwrap();
    fs::write(wiki.join(".epoch"), "2026-08-10\n").unwrap();
    fs::write(tickets.join(".epoch"), "2026-08-10\n").unwrap();
    fs::write(
        tickets.join("02wt0kx-paper-notes.md"),
        concat!(
            "# Paper notes\n\n",
            "- **Status**: Todo\n",
            "- **Authors**: Jane Doe\n",
            "- **Date**: 2026-08-05\n",
            "- **Label**: type=note\n",
            "- **Label**: domain=llm\n\n",
            "What the paper found.\n",
        ),
    )
    .unwrap();

    root
}

fn init_message(root: &Utf8Path, args: &[&str], format: OutputFormat) -> HostToPlugin {
    HostToPlugin::Init(Box::new(InitMessage {
        version: jp_plugin::PROTOCOL_VERSION,
        workspace: WorkspaceInfo {
            root: root.to_path_buf(),
            storage: root.join(".jp"),
            id: "test".to_owned(),
        },
        paths: PathsInfo::default(),
        config: json!({ "user": { "name": "Jane Doe <jane@example.com>" } }),
        options: Map::from_iter([(
            "labels".to_owned(),
            json!({ "domain": { "description": "The subsystem", "values": ["llm", "storage"] } }),
        )]),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        log_level: 0,
        output_format: format,
        tool: None,
    }))
}

/// Run `args` the way the host does, returning what was printed on stdout and
/// on stderr, and the exit code with its reason.
fn run_args(root: &Utf8Path, args: &[&str]) -> (String, String, u8, Option<String>) {
    run_as(root, args, OutputFormat::default())
}

fn run_as(
    root: &Utf8Path,
    args: &[&str],
    format: OutputFormat,
) -> (String, String, u8, Option<String>) {
    let input = serde_json::to_string(&init_message(root, args, format)).unwrap() + "\n";
    let mut output = vec![];
    run(input.as_bytes(), &mut output).unwrap();

    let mut text = String::new();
    let mut chrome = String::new();
    let mut exit = None;
    for line in String::from_utf8(output).unwrap().lines() {
        match serde_json::from_str::<PluginToHost>(line).unwrap() {
            PluginToHost::Print(print) if print.channel == "content" => text.push_str(&print.text),
            PluginToHost::Print(print) => chrome.push_str(&print.text),
            PluginToHost::Exit(done) => exit = Some((done.code, done.reason)),
            _ => {}
        }
    }
    let (code, reason) = exit.expect("the plugin exits");

    (text, chrome, code, reason)
}

/// The one page file in the wiki directory whose name ends with `slug.md`.
fn page_file(root: &Utf8Path, slug: &str) -> Utf8PathBuf {
    let dir = root.join("docs/wiki");
    let found: Vec<Utf8PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| Utf8PathBuf::try_from(entry.unwrap().path()).unwrap())
        .filter(|path| path.as_str().ends_with(&format!("-{slug}.md")))
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");

    found[0].clone()
}

/// The id of the page in `file`, from its name.
fn id_of(file: &Utf8Path) -> String {
    format!("W-{}", &file.file_name().unwrap()[..7])
}

#[test]
fn cli_definition_is_valid() {
    Args::command().debug_assert();
}

/// Run `args` against a wiki whose vocabulary misspells `ordered`, under the
/// host configuration `config`, returning the chrome output and the exit.
fn run_with_an_unknown_vocabulary_field(
    root: &Utf8Path,
    args: &[&str],
    config: Value,
) -> (String, u8, Option<String>) {
    let HostToPlugin::Init(mut init) = init_message(root, args, OutputFormat::default()) else {
        unreachable!("an init message");
    };
    init.config = config;
    init.options = Map::from_iter([(
        "labels".to_owned(),
        json!({ "domain": { "values": ["llm"], "ordred": true } }),
    )]);

    let input = serde_json::to_string(&HostToPlugin::Init(init)).unwrap() + "\n";
    let mut output = vec![];
    run(input.as_bytes(), &mut output).unwrap();

    let mut chrome = String::new();
    let mut exit = None;
    for line in String::from_utf8(output).unwrap().lines() {
        match serde_json::from_str::<PluginToHost>(line).unwrap() {
            PluginToHost::Print(print) if print.channel == "chrome" => chrome.push_str(&print.text),
            PluginToHost::Exit(done) => exit = Some((done.code, done.reason)),
            _ => {}
        }
    }
    let (code, reason) = exit.expect("the plugin exits");

    (chrome, code, reason)
}

/// A command ignores a vocabulary field this plugin doesn't read, and says so
/// on the chrome channel.
#[test]
fn a_command_warns_about_a_vocabulary_field_this_plugin_does_not_read() {
    let root = workspace();

    let (chrome, code, reason) =
        run_with_an_unknown_vocabulary_field(root.path(), &["list"], json!({}));

    assert_eq!(
        chrome,
        "Warning: Ignoring unknown configuration field \
         `plugins.command.wiki.options.labels.domain.ordred`.\n"
    );
    assert_eq!((code, reason), (0, None));
}

/// The host's setting holds every command but `check`, also one that never
/// reads the vocabulary, as `list` doesn't.
#[test]
fn a_command_that_reads_no_vocabulary_is_refused_when_the_host_says_error() {
    let root = workspace();

    let (chrome, code, reason) = run_with_an_unknown_vocabulary_field(
        root.path(),
        &["list"],
        json!({ "config": { "unknown_fields": { "default": "error" } } }),
    );

    assert_eq!(chrome, "");
    assert_eq!(
        (code, reason.as_deref()),
        (
            1,
            Some(
                "Unknown configuration fields: \
                 `plugins.command.wiki.options.labels.domain.ordred`. Fix or remove them. To load \
                 a configuration that needs them, give each one an entry in \
                 `config.unknown_fields.overrides` set to `notify` or `ignore`."
            )
        )
    );
}

/// A tool call's outcome goes to the assistant, and a configuration problem is
/// the user's to act on, so a call reads the vocabulary as declared whatever
/// the host's setting: no refusal, and no warning in the outcome.
///
/// `create` with a label reads the vocabulary, so the call exercises the read a
/// command is refused on.
#[test]
fn a_tool_call_is_not_held_to_the_hosts_unknown_fields_setting() {
    for config in [
        json!({}),
        json!({ "config": { "unknown_fields": { "default": "error" } } }),
    ] {
        let root = workspace();
        let HostToPlugin::Init(mut init) = init_message(root.path(), &[], OutputFormat::default())
        else {
            unreachable!("an init message");
        };
        init.config = config.clone();
        init.options = Map::from_iter([(
            "labels".to_owned(),
            json!({ "domain": { "values": ["llm"], "ordred": true } }),
        )]);
        init.tool = Some(ToolCall {
            action: ToolAction::Run,
            name: "create".to_owned(),
            arguments: Map::from_iter([
                ("title".to_owned(), json!("Runbook")),
                ("summary".to_owned(), json!("How to release.")),
                ("labels".to_owned(), json!(["domain=llm"])),
            ]),
            answers: Map::new(),
            options: Map::new(),
            access: None,
            conversation: "test".to_owned(),
        });

        let input = serde_json::to_string(&HostToPlugin::Init(init)).unwrap() + "\n";
        let mut output = vec![];
        run(input.as_bytes(), &mut output).unwrap();

        let mut outcome = None;
        let mut exit = None;
        for line in String::from_utf8(output).unwrap().lines() {
            match serde_json::from_str::<PluginToHost>(line).unwrap() {
                PluginToHost::ToolOutcome(message) => {
                    outcome = Some(serde_json::from_value::<Outcome>(message.outcome).unwrap());
                }
                PluginToHost::Exit(done) => exit = Some((done.code, done.reason)),
                _ => {}
            }
        }

        assert_eq!(exit, Some((0, None)), "{config}");
        let file = page_file(root.path(), "runbook");
        assert_eq!(
            outcome,
            Some(Outcome::Success {
                content: format!(
                    "Created docs/wiki/{} ({})\n",
                    file.file_name().unwrap(),
                    id_of(&file)
                )
            }),
            "{config}"
        );
    }
}

/// With the host set to refuse unknown fields, a command that labels a page
/// fails before it writes one, naming the field.
#[test]
fn a_write_refuses_a_vocabulary_field_when_the_host_says_error() {
    let root = workspace();

    let (chrome, code, reason) = run_with_an_unknown_vocabulary_field(
        root.path(),
        &[
            "add",
            "A page",
            "--summary",
            "A page.",
            "--label",
            "domain=llm",
        ],
        json!({ "config": { "unknown_fields": { "default": "error" } } }),
    );

    let pages: Vec<_> = fs::read_dir(root.path().join("docs/wiki"))
        .unwrap()
        .map(|entry| Utf8PathBuf::try_from(entry.unwrap().path()).unwrap())
        .filter(|path| path.extension() == Some("md"))
        .collect();
    assert_eq!(pages, Vec::<Utf8PathBuf>::new());

    assert_eq!(chrome, "");
    assert_eq!(
        (code, reason.as_deref()),
        (
            1,
            Some(
                "Unknown configuration fields: \
                 `plugins.command.wiki.options.labels.domain.ordred`. Fix or remove them. To load \
                 a configuration that needs them, give each one an entry in \
                 `config.unknown_fields.overrides` set to `notify` or `ignore`."
            )
        )
    );
}

/// `jp vite serve` reads the revision of the site files this plugin was built
/// alongside out of the parentheses.
#[test]
fn the_version_names_the_site_revision() {
    let root = Utf8TempDir::new().unwrap();

    let (text, _, code, _) = run_args(root.path(), &["--version"]);

    assert_eq!(code, 0);
    assert_eq!(text, format!("jp wiki {VERSION}\n"));

    let revision = VERSION
        .split_once("(site ")
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .unwrap();
    assert_eq!(revision.len(), 16, "{VERSION}");
    assert!(revision.chars().all(|c| c.is_ascii_hexdigit()), "{VERSION}");
}

#[test]
fn init_creates_the_directory_and_its_epoch() {
    let root = Utf8TempDir::new().unwrap();

    let (text, _, code, _) = run_args(root.path(), &["init"]);

    assert_eq!(code, 0);
    assert_eq!(text, "Created docs/wiki\n");
    let epoch = fs::read_to_string(root.path().join("docs/wiki/.epoch")).unwrap();
    assert!(epoch.starts_with("DO NOT EDIT THIS FILE! IT IS AUTO-GENERATED BY JP-WIKI\n"));
}

#[test]
fn a_page_is_added_shown_listed_and_checked() {
    let root = workspace();

    let (text, chrome, code, reason) = run_args(root.path(), &[
        "add",
        "Ubiquitous",
        "Language",
        "--summary",
        "The words the project uses.",
        "--label",
        "domain=llm",
        "--body",
        "## Turn\n\nOne cycle.",
    ]);
    assert_eq!((code, reason), (0, None));
    assert_eq!(chrome, "");
    let file = page_file(root.path(), "ubiquitous-language");
    let id = id_of(&file);
    assert_eq!(
        text,
        format!("Created docs/wiki/{} ({id})\n", file.file_name().unwrap())
    );

    let source = fs::read_to_string(&file).unwrap();
    assert_eq!(
        source,
        "# Ubiquitous Language\n\n- **Status**: Reference\n- **Authors**: Jane Doe \
         <jane@example.com>\n- **Date**: "
            .to_owned()
            + &crate::cmd::today()
            + "\n- **Label**: domain=llm\n- **Summary**: The words the project uses.\n\n## \
               Turn\n\nOne cycle.\n"
    );

    let (shown, _, code, _) = run_args(root.path(), &["show", &id]);
    assert_eq!(code, 0);
    assert!(
        shown.starts_with(&format!("# {id}: Ubiquitous Language\n")),
        "{shown}"
    );
    assert!(
        shown.ends_with("## Contents\n\n- Turn `#turn`\n"),
        "{shown}"
    );

    let (listed, _, _, _) = run_args(root.path(), &["list"]);
    assert_eq!(
        listed,
        format!("{id}  Reference  Ubiquitous Language [domain=llm]\n")
    );

    // A lone page is an orphan, which warns without failing.
    let (checked, _, code, _) = run_args(root.path(), &["check"]);
    assert_eq!(code, 0, "{checked}");
    assert!(checked.contains("is an orphan"), "{checked}");
    assert!(
        checked.ends_with("Checked 1 page: 0 errors, 1 warning.\n"),
        "{checked}"
    );

    let (_, _, code, _) = run_args(root.path(), &["check", "--strict"]);
    assert_eq!(code, 1);
}

#[test]
fn a_page_without_a_summary_is_created_and_named_as_missing_one() {
    let root = workspace();

    let (_, chrome, code, _) = run_args(root.path(), &["add", "Runbook"]);

    assert_eq!(code, 0);
    assert!(chrome.contains("has no summary yet"), "{chrome}");
    let (checked, _, code, _) = run_args(root.path(), &["check"]);
    assert_eq!(code, 1);
    assert!(checked.contains("The page has no `Summary`."), "{checked}");
}

#[test]
fn a_label_the_vocabulary_refuses_creates_nothing() {
    let root = workspace();

    let (_, _, code, reason) = run_args(root.path(), &["add", "Runbook", "--label", "domain=nope"]);

    assert_eq!(code, 1);
    assert!(reason.unwrap().contains("domain=nope"));
    assert_eq!(
        fs::read_dir(root.path().join("docs/wiki")).unwrap().count(),
        1
    );
}

#[test]
fn list_prints_json_under_the_json_format() {
    let root = workspace();
    run_args(root.path(), &["add", "Terms", "--summary", "Words."]);

    let (text, _, code, _) = run_as(root.path(), &["list"], OutputFormat::Json);

    assert_eq!(code, 0);
    let rows: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(rows[0]["title"], "Terms");
    assert_eq!(rows[0]["status"], "Reference");
    assert_eq!(rows[0]["depth"], 0);
}

#[test]
fn ranking_moves_a_page_among_its_siblings() {
    let root = workspace();
    run_args(root.path(), &["add", "First", "--summary", "One."]);
    run_args(root.path(), &["add", "Second", "--summary", "Two."]);
    let first = id_of(&page_file(root.path(), "first"));
    let second = id_of(&page_file(root.path(), "second"));

    let (text, _, code, _) = run_args(root.path(), &["rank", &second, "--before", &first]);

    assert_eq!(code, 0);
    assert_eq!(text, format!("{second} now sits above {first}.\n"));
    let (listed, _, _, _) = run_args(root.path(), &["list"]);
    assert!(listed.starts_with(&second), "{listed}");
}

#[test]
fn archiving_refuses_a_page_with_active_children() {
    let root = workspace();
    run_args(root.path(), &["add", "Parent", "--summary", "P."]);
    let parent = id_of(&page_file(root.path(), "parent"));
    run_args(root.path(), &[
        "add",
        "Child",
        "--summary",
        "C.",
        "--parent",
        &parent,
    ]);
    let child = id_of(&page_file(root.path(), "child"));

    let (_, _, code, reason) = run_args(root.path(), &["archive", &parent]);
    assert_eq!(code, 1);
    assert_eq!(
        reason.unwrap(),
        format!(
            "{parent} has active children: {child}. Archive them, or give them another parent, \
             first."
        )
    );

    let (text, _, code, _) = run_args(root.path(), &[
        "archive",
        &child,
        "--superseded-by",
        &parent,
    ]);
    assert_eq!(code, 0);
    assert!(text.ends_with(": Reference -> Archived\n"), "{text}");
    let source = fs::read_to_string(page_file(root.path(), "child")).unwrap();
    assert!(source.contains("- **Status**: Archived\n"), "{source}");
    assert!(
        source.contains(&format!("- **Superseded by**: {parent}\n- **Summary**: C.")),
        "{source}"
    );

    let (listed, _, _, _) = run_args(root.path(), &["list"]);
    assert!(!listed.contains(&child), "{listed}");
    let (listed, _, _, _) = run_args(root.path(), &["list", "--archived"]);
    assert!(listed.starts_with(&child), "{listed}");
}

#[test]
fn a_ticket_moves_into_the_wiki_once() {
    let root = workspace();

    let (text, chrome, code, reason) = run_args(root.path(), &[
        "from-ticket",
        "T-02wt0kx",
        "--status",
        "snapshot",
        "--summary",
        "What the paper found.",
    ]);
    assert_eq!((code, reason), (0, None));
    let file = page_file(root.path(), "paper-notes");
    let id = id_of(&file);
    assert!(
        text.contains("docs/ticket/02wt0kx-paper-notes.md: promoted to"),
        "{text}"
    );
    assert!(
        chrome.contains("Left out the labels the wiki doesn't take: type=note."),
        "{chrome}"
    );

    let source = fs::read_to_string(&file).unwrap();
    assert!(source.contains("- **Status**: Snapshot\n"), "{source}");
    assert!(
        source.contains("- **Authors**: Jane Doe\n- **Date**: 2026-08-05\n"),
        "{source}"
    );
    assert!(source.contains("- **Label**: domain=llm\n"), "{source}");
    assert!(
        source.ends_with("What the paper found.\n\nMoved from ticket T-02wt0kx.\n"),
        "{source}"
    );

    let ticket =
        fs::read_to_string(root.path().join("docs/ticket/02wt0kx-paper-notes.md")).unwrap();
    assert!(
        ticket.contains(&format!("- **Promoted to**: {id}\n")),
        "{ticket}"
    );
    assert!(ticket.contains("- **Status**: Done\n"), "{ticket}");

    let (again, _, code, _) = run_args(root.path(), &["from-ticket", "T-02wt0kx"]);
    assert_eq!(code, 0);
    assert!(
        again.starts_with(&format!("T-02wt0kx is already moved to {id}")),
        "{again}"
    );
}

#[test]
fn edit_without_changes_needs_the_editor_protocol() {
    let root = workspace();
    run_args(root.path(), &["add", "Runbook", "--summary", "R."]);
    let id = id_of(&page_file(root.path(), "runbook"));

    let message = match init_message(root.path(), &["edit", &id], OutputFormat::default()) {
        HostToPlugin::Init(mut init) => {
            init.version = 12;
            HostToPlugin::Init(init)
        }
        other => other,
    };
    let input = serde_json::to_string(&message).unwrap() + "\n";
    let mut output = vec![];
    run(input.as_bytes(), &mut output).unwrap();

    let output = String::from_utf8(output).unwrap();
    assert!(
        output.contains("Opening an editor needs `jp` protocol 13"),
        "{output}"
    );
}

/// A tool call is answered with its outcome, then a clean exit, whatever the
/// outcome says: a refusal is the assistant's to read, not a failed run.
#[test]
fn a_tool_call_is_answered_with_its_outcome() {
    let root = workspace();
    run_args(root.path(), &["add", "Runbook", "--summary", "R."]);
    let id = id_of(&page_file(root.path(), "runbook"));

    let message = match init_message(root.path(), &[], OutputFormat::default()) {
        HostToPlugin::Init(mut init) => {
            init.tool = Some(ToolCall {
                action: ToolAction::Run,
                name: "list".to_owned(),
                arguments: Map::new(),
                answers: Map::new(),
                options: Map::new(),
                access: None,
                conversation: "test".to_owned(),
            });
            HostToPlugin::Init(init)
        }
        other => other,
    };
    let input = serde_json::to_string(&message).unwrap() + "\n";
    let mut output = vec![];
    run(input.as_bytes(), &mut output).unwrap();

    let mut outcome = None;
    let mut code = None;
    for line in String::from_utf8(output).unwrap().lines() {
        match serde_json::from_str::<PluginToHost>(line).unwrap() {
            PluginToHost::ToolOutcome(message) => {
                outcome = Some(serde_json::from_value::<Outcome>(message.outcome).unwrap());
            }
            PluginToHost::Exit(exit) => code = Some(exit.code),
            _ => {}
        }
    }

    assert_eq!(code, Some(0));
    assert_eq!(
        outcome,
        Some(Outcome::Success {
            content: format!("{id}  Reference  Runbook\n")
        })
    );
}

#[test]
fn tools_init_writes_the_definitions_under_the_workspace_root() {
    let root = workspace();

    let (text, _, code, _) = run_args(root.path(), &["tools", "init", "tools/wiki"]);

    assert_eq!(code, 0);
    assert!(text.ends_with("to offer the labels.\n"), "{text}");
    for name in ["create.toml", "edit.toml", "list.toml", "show.toml"] {
        assert!(
            root.path().join("tools/wiki").join(name).is_file(),
            "{name}"
        );
    }
}

#[test]
fn a_parent_that_is_no_id_is_refused() {
    let root = workspace();
    run_args(root.path(), &["add", "Runbook", "--summary", "R."]);
    let id = id_of(&page_file(root.path(), "runbook"));

    let (_, _, code, reason) = run_args(root.path(), &["edit", &id, "--parent", "nope"]);

    assert_eq!(code, 1);
    assert_eq!(
        reason.as_deref(),
        Some("`nope` is not a page id; give `W-0a1b2c3`, or `none`.")
    );
}
