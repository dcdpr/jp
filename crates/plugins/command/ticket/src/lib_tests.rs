use std::fs;

use camino_tempfile::Utf8TempDir;
use clap::CommandFactory;
use comfort::format::FormatOptions;
use jp_plugin::message::{
    EditFilesRequest, EditedResponse, ErrorResponse, ExitMessage, OutputFormat, PrintMessage,
    ToolAction, WorkspaceInfo,
};
use jp_test::env_var::EnvVarGuard;
use serde_json::{Map, json};
use serial_test::serial;
use ticket::epoch::EPOCH_FILE;

use super::*;

fn parse(args: &[&str]) -> Result<Args, clap::Error> {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();

    Args::try_parse_from(std::iter::once("jp ticket".to_owned()).chain(with_show_alias(&args)))
}

/// Every command that writes needs an author; the tests supply one rather than
/// depending on the machine's git config.
///
/// The board defines [`labelled`]'s vocabulary, so label writes have something
/// to check against.
fn run_command(dir: &Utf8TempDir, command: Command) -> Result<Output, String> {
    run_with_options(dir.path(), command, &labelled())
}

/// The plugin's default options, with a label vocabulary.
fn labelled() -> Options {
    let options = json!({
        "labels": {
            "client": { "description": "The client.", "values": ["cli", "macos"] },
            "package": {
                "description": "The crate.",
                "values": ["jp_cli", "jp_config"],
                "retired": ["jp_legacy"]
            }
        }
    });
    let Value::Object(options) = options else {
        unreachable!("options are an object");
    };

    Options::read(&options).unwrap()
}

/// Run a command against `dir` as both the workspace root and the ticket
/// directory, with the plugin's default options.
fn run_in(dir: &Utf8Path, command: Command) -> Result<Output, String> {
    run_with_options(dir, command, &Options::default())
}

fn run_with_options(dir: &Utf8Path, command: Command, options: &Options) -> Result<Output, String> {
    run_with(dir, command, options, OutputFormat::default())
}

/// [`run_command`], as `jp -F json` runs it.
fn run_json(dir: &Utf8TempDir, command: Command) -> Result<Output, String> {
    run_with(dir.path(), command, &labelled(), OutputFormat::Json)
}

fn run_with(
    dir: &Utf8Path,
    command: Command,
    options: &Options,
    format: OutputFormat,
) -> Result<Output, String> {
    let config = serde_json::json!({
      "user": {
        "name": "tester"
      }
    });

    execute(
        &Context {
            dir: dir.to_path_buf(),
            root: dir,
            config: &config,
            options,
            formatting: Formatting::default(),
            format,
        },
        command,
    )
}

/// Write a ticket under a fixed id at `status`, so a test can name it in the
/// board's order file.
fn write_ticket(dir: &Utf8Path, body: &str, title: &str, status: Status) -> TicketId {
    let document = ticket::render::ticket(&NewTicket {
        title,
        authors: "john",
        date: "2026-08-05",
        labels: &Labels::default(),
        description: "",
        parent: None,
    });
    let document = ticket::render::set_metadata(&document, "Status", &status.to_string()).unwrap();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(format!("{body}-slug.md")), document).unwrap();

    body.parse().unwrap()
}

/// Read `id`'s filing date from disk so tests that run `add` (which uses
/// today's date) don't hardcode a date.
fn filed_on(dir: &Utf8Path, id: TicketId) -> String {
    store::list(dir)
        .unwrap()
        .into_iter()
        .find(|entry| entry.id == id)
        .and_then(|entry| entry.ticket.ok())
        .expect("the ticket to be readable")
        .metadata
        .date
}

/// File a labelled ticket and hand back its id.
fn add_labelled(dir: &Utf8TempDir, title: &str, labels: &[&str]) -> TicketId {
    run_command(dir, Command::Add {
        parent: None,
        title: Some(title.to_owned()),
        author: Some("john".to_owned()),
        body: None,
        labels: labels.iter().map(|label| (*label).to_owned()).collect(),
    })
    .unwrap();

    store::list(dir.path())
        .unwrap()
        .into_iter()
        .find(|entry| entry.ticket.as_ref().is_ok_and(|t| t.title == title))
        .expect("the ticket that was just filed")
        .id
}

/// Run git in `dir`, failing the test with its stderr rather than a bare status
/// code.
fn git(dir: &Utf8Path, args: &[&str]) -> String {
    let output = git_command(dir)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("git {args:?}: {error}"));

    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    String::from_utf8(output.stdout).unwrap()
}

fn git_command(dir: &Utf8Path) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command.current_dir(dir);

    command
}

/// A repository with `docs/ticket/`, one commit on `main`, and nothing else.
fn git_repo() -> Utf8TempDir {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();

    git(root, &["init", "--initial-branch=main"]);
    git(root, &["config", "user.name", "tester"]);
    git(root, &["config", "user.email", "tester@example.com"]);

    std::fs::create_dir_all(root.join("docs/ticket")).unwrap();
    std::fs::write(root.join("docs/ticket").join(EPOCH_FILE), "2026-08-10\n").unwrap();
    std::fs::write(root.join("README.md"), "# Fixture\n").unwrap();
    commit(root, "Initial commit", None);

    dir
}

/// Stage everything and commit, optionally at a fixed instant.
///
/// `at` fixes both dates so a test that reads a commit's timestamp back gets
/// the value it wrote rather than whatever the clock said.
fn commit(root: &Utf8Path, message: &str, at: Option<&str>) {
    git(root, &["add", "-A"]);

    let mut command = git_command(root);
    command.args(["commit", "-m", message]);
    if let Some(at) = at {
        command
            .env("GIT_AUTHOR_DATE", at)
            .env("GIT_COMMITTER_DATE", at);
    }

    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Drive the plugin the way the host does: one JSON message in, the reply
/// stream out.
fn exchange(message: &HostToPlugin) -> Vec<PluginToHost> {
    let input = serde_json::to_string(message).unwrap() + "\n";
    let mut output = vec![];
    run(input.as_bytes(), &mut output).unwrap();

    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Drive a full exchange: one message in, then a scripted reply to each request
/// the plugin makes.
///
/// The plugin reads its replies from the same stream, so a composition is just
/// more lines of input.
fn exchange_with(message: &HostToPlugin, replies: &[HostToPlugin]) -> Vec<PluginToHost> {
    let mut input = serde_json::to_string(message).unwrap() + "\n";
    for reply in replies {
        input.push_str(&serde_json::to_string(reply).unwrap());
        input.push('\n');
    }

    let mut output = vec![];
    run(input.as_bytes(), &mut output).unwrap();

    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// A composed answer carrying `text`.
fn composed(text: &str) -> HostToPlugin {
    HostToPlugin::Composed(jp_plugin::message::ComposeResponse {
        id: None,
        text: Some(text.to_owned()),
        values: vec![],
    })
}

fn init(root: &Utf8Path, args: &[&str]) -> HostToPlugin {
    init_at(jp_plugin::PROTOCOL_VERSION, root, args)
}

fn init_at(version: u32, root: &Utf8Path, args: &[&str]) -> HostToPlugin {
    HostToPlugin::Init(Box::new(init_message(version, root, args)))
}

fn init_message(version: u32, root: &Utf8Path, args: &[&str]) -> InitMessage {
    InitMessage {
        version,
        workspace: WorkspaceInfo {
            root: root.to_path_buf(),
            storage: root.join(".jp"),
            id: "test".to_owned(),
        },
        paths: jp_plugin::message::PathsInfo::default(),
        config: serde_json::json!({
          "user": {
            "name": "tester"
          }
        }),
        options: serde_json::Map::new(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        log_level: 0,
        output_format: OutputFormat::default(),
        tool: None,
    }
}

/// An `init` carrying the plugin's `options`.
fn init_with_options(root: &Utf8Path, args: &[&str], options: serde_json::Value) -> HostToPlugin {
    let mut message = init_message(jp_plugin::PROTOCOL_VERSION, root, args);
    let serde_json::Value::Object(options) = options else {
        panic!("options are an object");
    };
    message.options = options;

    HostToPlugin::Init(Box::new(message))
}

#[test]
fn cli_definition_is_valid() {
    Args::command().debug_assert();
}

#[test]
fn add_takes_a_title_and_defaults_the_author() {
    let args = parse(&["add", "Tool call header misaligned"]).unwrap();

    assert_eq!(args.dir, None);
    match args.command {
        Command::Add {
            title,
            author,
            body,
            labels,
            parent,
        } => {
            assert_eq!(title.as_deref(), Some("Tool call header misaligned"));
            assert_eq!(author, None);
            assert_eq!(body, None);
            assert_eq!(labels, [] as [String; 0]);
            assert_eq!(parent, None);
        }
        other => panic!("expected add, got {other:?}"),
    }
}

/// A title is one argument, so `add bug "Title"` is refused rather than filing
/// a ticket titled `bug`.
#[test]
fn add_takes_one_title() {
    let error = parse(&["add", "bug", "Title"]).unwrap_err();

    assert!(
        error.to_string().contains("unexpected argument 'Title'"),
        "{error}"
    );
    assert!(
        error.use_stderr(),
        "a stray argument is a failure, not help output"
    );
}

#[test]
fn comment_takes_an_author_and_a_reply_target() {
    let args = parse(&["comment", "T-02wt0kx", "--author", "jp", "--re", "1"]).unwrap();

    match args.command {
        Command::Comment {
            id,
            author,
            re,
            body,
        } => {
            assert_eq!(id, Some("T-02wt0kx".parse().unwrap()));
            assert_eq!(author.as_deref(), Some("jp"));
            assert_eq!(re, Some(1));
            assert_eq!(body, None);
        }
        other => panic!("expected comment, got {other:?}"),
    }
}

/// A bare id is the common case, so it reads as `show`.
#[test]
fn a_bare_id_is_a_show() {
    for args in [&["02wt0kx"][..], &["T02wt0kx"], &["T-02wt0kx"], &[
        "t-02WT0KX",
    ]] {
        match parse(args).unwrap().command {
            Command::Show { id } => {
                assert_eq!(id, Some("T-02wt0kx".parse().unwrap()), "{args:?}");
            }
            other => panic!("expected show for {args:?}, got {other:?}"),
        }
    }
}

/// A path is what tab completion and a file listing hand over, so every ticket
/// argument takes one as readily as an id, and a bare path reads as `show`.
#[test]
fn ticket_arguments_take_a_file_path() {
    let path = "docs/ticket/02wt0kx-turn-summaries.md";
    let expected: TicketId = "T-02wt0kx".parse().unwrap();

    match parse(&["close", path]).unwrap().command {
        Command::Close { id } => assert_eq!(id, Some(expected)),
        other => panic!("expected close, got {other:?}"),
    }
    match parse(&[path]).unwrap().command {
        Command::Show { id } => assert_eq!(id, Some(expected)),
        other => panic!("expected show, got {other:?}"),
    }
    match parse(&["rank", "T-02wt0k1", "--before", path])
        .unwrap()
        .command
    {
        Command::Rank { before, .. } => assert_eq!(before, Some(expected)),
        other => panic!("expected rank, got {other:?}"),
    }
    match parse(&["label", "--id", path, "ls"]).unwrap().command {
        Command::Label { ids, .. } => assert_eq!(ids, [expected]),
        other => panic!("expected label, got {other:?}"),
    }
}

/// An exact subcommand always wins over id parsing.
///
/// `comment` and `promote` are seven characters that fold onto the id alphabet,
/// so they genuinely parse as ids; only the subcommand check keeps the alias
/// from swallowing them.
#[test]
fn subcommands_are_not_mistaken_for_ids() {
    assert!(
        "comment".parse::<TicketId>().is_ok(),
        "this test guards nothing if `comment` stops parsing as an id"
    );

    for name in [
        "add", "comment", "close", "show", "promote", "import", "list", "status", "rename",
        "board", "rank", "init", "tools",
    ] {
        assert_eq!(
            with_show_alias(&[name.to_owned()]),
            vec![name.to_owned()],
            "{name} was read as an id"
        );
    }

    match parse(&["comment", "T-02wt0kx", "--body", "Hi."])
        .unwrap()
        .command
    {
        Command::Comment { .. } => {}
        other => panic!("expected comment, got {other:?}"),
    }
}

#[test]
#[serial(env_vars)]
fn the_author_falls_back_through_jp_then_git_then_the_environment() {
    let _git_global = EnvVarGuard::set("GIT_CONFIG_GLOBAL", "");
    let _git_system = EnvVarGuard::set("GIT_CONFIG_SYSTEM", "");
    let jp = serde_json::json!({
      "user": {
        "name": "John Doe"
      }
    });

    // An explicit author wins outright and never reaches git, so this is the
    // one case with a fully fixed answer.
    assert_eq!(
        resolve_author(Some("  Someone Else  ".to_owned()), &jp),
        Ok("Someone Else".to_owned())
    );

    // A blank `--author` is no answer at all, so the configured name applies
    // just as it would with no flag at all.
    assert_eq!(
        resolve_author(Some("   ".to_owned()), &jp),
        resolve_author(None, &jp)
    );

    // The configured name picks up git's email, so a ticket's author line reads
    // like an RFD's. With the user's and the system's git config hidden, the
    // address comes from the repository the test runs in and may be missing
    // entirely, so only the shape is pinned: the name, and nothing after it but
    // a bracketed address.
    let resolved = resolve_author(None, &jp).unwrap();
    assert!(
        resolved == "John Doe" || (resolved.starts_with("John Doe <") && resolved.ends_with('>')),
        "{resolved}"
    );

    // The git and OS-username fallbacks are deliberately not exercised. Whether
    // they yield a name or an error is a property of the machine, not of this
    // function: CI has neither a git identity nor a username in the
    // environment, and a developer's machine has both. Asserting `is_ok()` here
    // passes for whichever branch happens to fire, which is how this test came
    // to fail on Windows. Covering them means having `resolve_author` take
    // those two values as arguments instead of reading them itself.
}

/// A `--body` given on the command line stays the description.
///
/// It used to seed the whole-ticket buffer, where a single line reads back as a
/// title: the description became the summary and the ticket was filed with
/// none.
/// Only the title is asked for now, so the text keeps the field it was given
/// for.
#[test]
fn an_explicit_body_is_not_read_back_as_the_title() {
    let dir = Utf8TempDir::new().unwrap();

    let messages = exchange_with(
        &init(dir.path(), &["add", "--body", "Steps to reproduce"]),
        &[composed("Header misaligned")],
    );

    // One prompt, and it asks for the title rather than the whole ticket.
    let asked: Vec<&jp_plugin::message::ComposeRequest> = messages
        .iter()
        .filter_map(|message| match message {
            PluginToHost::Compose(request) => Some(request),
            _ => None,
        })
        .collect();

    assert_eq!(asked.len(), 1, "asked more than once: {messages:?}");
    assert_eq!(asked[0].message, "Title");
    assert!(
        matches!(asked[0].mode, ComposeMode::Line { .. }),
        "asked for a whole ticket, not a title: {:?}",
        asked[0].mode
    );

    // Read back through the store rather than by filename: the id is allocated,
    // so the path is not something the test gets to predict.
    let entries = ticket::store::list(&dir.path().join(ticket::store::DEFAULT_DIR)).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("expected exactly one ticket, got {entries:?}");
    };
    let filed = entry.ticket.as_ref().expect("a well-formed ticket");

    assert_eq!(filed.title, "Header misaligned");
    assert_eq!(
        filed.description.trim(),
        "Steps to reproduce",
        "the description should be the text `--body` supplied"
    );
}

#[test]
fn composed_text_splits_into_a_title_and_a_body() {
    // A single line, however many blank lines follow it, is a title alone.
    assert_eq!(
        Composition::read("Tool call header misaligned"),
        Composition::Title("Tool call header misaligned".to_owned())
    );
    assert_eq!(
        Composition::read("Tool call header misaligned\n\n\n"),
        Composition::Title("Tool call header misaligned".to_owned())
    );

    // Subject, blank line, body.
    assert_eq!(
        Composition::read("Header misaligned\n\nIt wraps one column early.\n"),
        Composition::TitleAndBody {
            title: "Header misaligned".to_owned(),
            body: "It wraps one column early.".to_owned(),
        }
    );

    // Prose running straight on from the first line has no subject.
    assert_eq!(
        Composition::read("The header wraps one column\nearly, below 80 columns."),
        Composition::Body("The header wraps one column\nearly, below 80 columns.".to_owned())
    );

    assert_eq!(Composition::read(""), Composition::Empty);
    assert_eq!(Composition::read("  \n\n"), Composition::Empty);
}

#[test]
fn list_filters_are_optional() {
    let args = parse(&["list", "--status", "In Progress"]).unwrap();

    match args.command {
        Command::List {
            order,
            status,
            labels,
            query,
            under,
        } => {
            assert_eq!(query, None);
            assert_eq!(status, Some(Status::InProgress));
            assert_eq!(labels, [] as [String; 0]);
            assert_eq!(under, None);
            assert_eq!(order, None);
        }
        other => panic!("expected list, got {other:?}"),
    }
}

#[test]
fn list_takes_an_order() {
    match parse(&["list", "--order", "due:desc"]).unwrap().command {
        Command::List { order, .. } => assert_eq!(order.as_deref(), Some("due:desc")),
        other => panic!("expected list, got {other:?}"),
    }
}

fn write_dated(dir: &Utf8Path, body: &str, title: &str, date: &str, labels: &[&str]) {
    let document = ticket::render::ticket(&NewTicket {
        title,
        authors: "john",
        date,
        labels: &Labels::from_tokens(labels).unwrap(),
        description: "",
        parent: None,
    });
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(format!("{body}-slug.md")), document).unwrap();
}

#[test]
fn list_orders_by_a_label_or_by_filing_date() {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();
    write_dated(root, "02wt0k1", "Undated", "2026-03-01", &[]);
    write_dated(root, "02wt0k2", "Due later", "2026-01-01", &[
        "due=2026-12-01",
    ]);
    write_dated(root, "02wt0k3", "Due sooner", "2026-02-01", &[
        "due=2026-11-20",
    ]);
    let listing = |order: &str| {
        run_with_options(
            root,
            Command::List {
                order: Some(order.to_owned()),
                under: None,
                status: None,
                labels: vec![],
                query: None,
            },
            &dated_board(),
        )
    };

    assert_eq!(
        listing("due").unwrap().text,
        "T-02wt0k3 Todo         2026-02-01 Due sooner [due=2026-11-20]\nT-02wt0k2 Todo         \
         2026-01-01 Due later [due=2026-12-01]\nT-02wt0k1 Todo         2026-03-01 Undated\n"
    );
    assert_eq!(
        listing("filed:desc").unwrap().text,
        "T-02wt0k1 Todo         2026-03-01 Undated\nT-02wt0k3 Todo         2026-02-01 Due sooner \
         [due=2026-11-20]\nT-02wt0k2 Todo         2026-01-01 Due later [due=2026-12-01]\n"
    );
}

#[test]
fn list_follows_the_board_when_asked() {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();
    write_ticket(root, "02wt0k1", "Finished", Status::Done);
    write_ticket(root, "02wt0k2", "Queued second", Status::Todo);
    write_ticket(root, "02wt0k3", "Queued first", Status::Todo);
    std::fs::write(
        root.join(board::BOARD_FILE),
        r#"{"todo": ["T-02wt0k3"], "in_progress": [], "done": []}"#,
    )
    .unwrap();
    let listing = |order: Option<&str>| {
        run_in(root, Command::List {
            order: order.map(ToOwned::to_owned),
            under: None,
            status: None,
            labels: vec![],
            query: None,
        })
        .unwrap()
        .text
    };

    assert_eq!(
        listing(None),
        "T-02wt0k1 Done         2026-08-05 Finished\nT-02wt0k2 Todo         2026-08-05 Queued \
         second\nT-02wt0k3 Todo         2026-08-05 Queued first\n"
    );
    assert_eq!(
        listing(Some("board")),
        "T-02wt0k3 Todo         2026-08-05 Queued first\nT-02wt0k2 Todo         2026-08-05 Queued \
         second\nT-02wt0k1 Done         2026-08-05 Finished\n"
    );
}

#[test]
fn list_refuses_an_order_the_board_cannot_sort_by() {
    let dir = Utf8TempDir::new().unwrap();

    let error = run_with_options(
        dir.path(),
        Command::List {
            order: Some("priority".to_owned()),
            under: None,
            status: None,
            labels: vec![],
            query: None,
        },
        &dated_board(),
    )
    .unwrap_err();

    assert_eq!(
        error,
        "`--order` must be one of: board, filed, filed:desc, due, due:desc."
    );
}

/// Repeating `--label` narrows the listing rather than replacing the previous
/// value, so several can be required at once.
#[test]
fn list_takes_repeated_label_filters() {
    let args = parse(&[
        "list",
        "--label",
        "package=jp_cli",
        "--label",
        "client=macos",
    ])
    .unwrap();

    match args.command {
        Command::List { labels, .. } => assert_eq!(labels, ["package=jp_cli", "client=macos"]),
        other => panic!("expected list, got {other:?}"),
    }
}

/// An omitted id reaches the picker rather than the "no terminal" refusal,
/// which is what the subcommand's `Omit it to choose` promises.
///
/// Asserted through the picker's own empty-board error: reaching it at all is
/// the thing under test, and it fires before any protocol exchange.
#[test]
fn labelling_without_an_id_offers_the_picker() {
    let dir = Utf8TempDir::new().unwrap();

    let error = compose_missing(
        dir.path(),
        &labelled(),
        label_on(&[], LabelVerb::Add {
            labels: owned(&["client=cli"]),
        }),
        &mut &b""[..],
        &mut Vec::new(),
    )
    .unwrap_err();

    assert_eq!(error, "No tickets to choose from.");
}

/// `jp ticket label VERB` on the tickets `ids` names.
fn label_on(ids: &[TicketId], verb: LabelVerb) -> Command {
    Command::Label {
        ids: ids.to_vec(),
        verb: Some(verb),
    }
}

fn owned(labels: &[&str]) -> Vec<String> {
    labels.iter().map(|label| (*label).to_owned()).collect()
}

/// `--id` names the tickets on either side of the verb, repeated or
/// comma-separated, so labels stay bare arguments.
#[test]
fn label_takes_its_tickets_with_id_on_either_side_of_the_verb() {
    let expected = ["T-02wt0kx".parse::<TicketId>().unwrap()];
    for args in [
        &["label", "--id", "T-02wt0kx", "add", "client=cli"][..],
        &["label", "add", "--id", "T-02wt0kx", "client=cli"][..],
        &["label", "a", "-i", "02wt0kx", "client=cli"][..],
    ] {
        match parse(args).unwrap().command {
            Command::Label {
                ids,
                verb: Some(LabelVerb::Add { labels }),
            } => {
                assert_eq!(ids, expected, "{args:?}");
                assert_eq!(labels, ["client=cli"], "{args:?}");
            }
            other => panic!("expected label add, got {other:?}"),
        }
    }

    match parse(&[
        "label",
        "rm",
        "--id",
        "T-02wt0kx,T-02wt0k1",
        "-i",
        "T-02wt0k2",
    ])
    .unwrap()
    .command
    {
        Command::Label { ids, .. } => assert_eq!(ids.len(), 3),
        other => panic!("expected label rm, got {other:?}"),
    }
}

#[test]
fn label_verbs_take_what_they_need() {
    assert!(matches!(
        parse(&["label"]).unwrap().command,
        Command::Label { verb: None, .. }
    ));
    assert!(matches!(
        parse(&["label", "ls", "--id", "T-02wt0kx"])
            .unwrap()
            .command,
        Command::Label {
            verb: Some(LabelVerb::Ls),
            ..
        }
    ));
    assert!(parse(&["label", "add"]).is_err());
    assert!(parse(&["label", "set"]).is_err());
    assert!(parse(&["label", "rm"]).is_ok());

    // The form that replaced every label fails rather than doing something
    // else.
    assert!(parse(&["label", "T-02wt0kx", "--label", "client=cli"]).is_err());
}

/// A ticket id written where a label goes is refused before the picker opens,
/// and when `--id` named the tickets, where nothing else would catch it.
#[test]
fn a_label_written_as_a_ticket_id_is_refused() {
    let dir = Utf8TempDir::new().unwrap();
    let named = "T-02wt0k1".parse::<TicketId>().unwrap();

    for ids in [&[][..], &[named][..]] {
        let error = compose_missing(
            dir.path(),
            &labelled(),
            label_on(ids, LabelVerb::Add {
                labels: owned(&["T-02wt0kx", "client=cli"]),
            }),
            &mut &b""[..],
            &mut Vec::new(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            "`T-02wt0kx` is a ticket id, not a label; name each ticket to change with its own \
             `--id`, as in `--id T-02wt0kx`."
        );
    }

    // Only the form `jp ticket` prints ids in: a word is a label.
    assert!(refuse_ticket_ids(&owned(&["blocked", "tracking", "t-shirt-size"])).is_ok());
}

/// `jp vite serve` reads the revision of the site files this plugin was built
/// alongside out of the parentheses.
#[test]
fn the_version_names_the_site_revision() {
    let error = parse(&["--version"]).unwrap_err();

    assert!(!error.use_stderr());
    assert_eq!(error.to_string(), format!("jp ticket {VERSION}\n"));

    let revision = VERSION
        .split_once("(site ")
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .unwrap();
    assert_eq!(revision.len(), 16, "{VERSION}");
    assert!(revision.chars().all(|c| c.is_ascii_hexdigit()), "{VERSION}");
}

/// A board whose every ticket carries exactly one `type`, and each of whose
/// `rfd` values one ticket may carry.
fn checked_board() -> Value {
    json!({
        "labels": {
            "type": {
                "description": "The kind of work.",
                "values": ["bug", "task"],
                "min": 1,
                "max": 1
            },
            "rfd": { "description": "The RFD.", "values": [], "unique": "key-value" }
        }
    })
}

fn options_from(options: Value) -> Options {
    let Value::Object(options) = options else {
        unreachable!("options are an object");
    };

    Options::read(&options).unwrap()
}

/// Write a ticket under a fixed id carrying `labels`, as a hand edit would:
/// nothing checks them on the way in.
fn write_with_labels(dir: &Utf8Path, body: &str, labels: &[(&str, &str)]) {
    let labels: Labels = labels.iter().map(|(key, value)| (*key, [*value])).collect();
    let document = ticket::render::ticket(&NewTicket {
        title: "A ticket",
        authors: "john",
        date: "2026-08-05",
        labels: &labels,
        description: "",
        parent: None,
    });
    fs::write(dir.join(format!("{body}-slug.md")), document).unwrap();
}

/// Give `dir` the epoch file a board with tickets in it has.
fn write_epoch(dir: &Utf8Path) {
    fs::write(dir.join(EPOCH_FILE), "2026-08-10\n").unwrap();
}

#[test]
fn check_reports_a_board_meeting_every_rule_and_exits_zero() {
    let dir = Utf8TempDir::new().unwrap();
    write_epoch(dir.path());
    write_with_labels(dir.path(), "0aaaaaa", &[("type", "bug"), ("rfd", "116")]);
    write_with_labels(dir.path(), "0bbbbbb", &[("type", "task"), ("rfd", "117")]);

    let output =
        run_with_options(dir.path(), Command::Check, &options_from(checked_board())).unwrap();

    assert_eq!(output.text, "Checked 2 tickets: no problems.\n");
    assert_eq!(output.code, 0);
}

/// A board whose vocabulary misspells `ordered` on one key.
fn board_with_an_unknown_field() -> Value {
    json!({
        "labels": {
            "priority": { "values": ["high", "low"], "max": 1, "ordred": true }
        }
    })
}

/// `check` lists a field the vocabulary doesn't read as a problem, also when
/// the host would have refused the vocabulary to any other command.
#[test]
fn check_reports_a_vocabulary_field_this_plugin_does_not_read() {
    let dir = Utf8TempDir::new().unwrap();
    let Value::Object(options) = board_with_an_unknown_field() else {
        unreachable!("options are an object");
    };
    let expected = "`priority.ordred` in the label vocabulary is not a field a key takes, so it \
                    is ignored. Fix or remove it, or upgrade to a version that reads \
                    it.\n\nChecked 0 tickets: 1 problem.\n";

    for config in [
        json!({}),
        json!({ "config": { "unknown_fields": { "default": "error" } } }),
    ] {
        let options = Options::from_init(&options, &config).unwrap();

        let output = run_with_options(dir.path(), Command::Check, &options).unwrap();

        assert_eq!(output.text, expected);
        assert_eq!(output.code, 1);
    }
}

/// Any other command ignores the field, and says so on the chrome channel ahead
/// of its own output.
#[test]
fn a_command_warns_about_a_vocabulary_field_this_plugin_does_not_read() {
    let root = Utf8TempDir::new().unwrap();

    let messages = exchange(&init_with_options(
        root.path(),
        &["labels"],
        board_with_an_unknown_field(),
    ));

    assert_eq!(
        messages[1],
        PluginToHost::Print(PrintMessage {
            text: "Warning: Ignoring unknown configuration field \
                   `plugins.command.ticket.options.labels.priority.ordred`.\n"
                .to_owned(),
            channel: "chrome".to_owned(),
            format: "plain".into(),
            language: None,
        })
    );
    assert_eq!(
        messages.last(),
        Some(&PluginToHost::Exit(ExitMessage {
            code: 0,
            reason: None,
            expected: false,
        }))
    );
}

/// With the host set to refuse unknown fields, a command that needs the
/// vocabulary fails, naming the field.
#[test]
fn a_command_refuses_a_vocabulary_field_when_the_host_says_error() {
    let root = Utf8TempDir::new().unwrap();
    let HostToPlugin::Init(mut init) =
        init_with_options(root.path(), &["labels"], board_with_an_unknown_field())
    else {
        unreachable!("an init message");
    };
    init.config = json!({ "config": { "unknown_fields": { "default": "error" } } });

    let messages = exchange(&HostToPlugin::Init(init));

    assert_eq!(messages[1..], [PluginToHost::Exit(ExitMessage {
        code: 1,
        reason: Some(
            "Unknown configuration fields: \
             `plugins.command.ticket.options.labels.priority.ordred`. Fix or remove them. To load \
             a configuration that needs them, give each one an entry in \
             `config.unknown_fields.overrides` set to `notify` or `ignore`."
                .to_owned()
        ),
        expected: false,
    })]);
}

/// The host's setting holds every command but `check`, also one that never
/// reads the vocabulary, as `list` in its default order doesn't.
#[test]
fn a_command_that_reads_no_vocabulary_is_refused_when_the_host_says_error() {
    let root = Utf8TempDir::new().unwrap();
    let HostToPlugin::Init(mut init) =
        init_with_options(root.path(), &["list"], board_with_an_unknown_field())
    else {
        unreachable!("an init message");
    };
    init.config = json!({ "config": { "unknown_fields": { "default": "error" } } });

    let messages = exchange(&HostToPlugin::Init(init));

    assert_eq!(messages[1..], [PluginToHost::Exit(ExitMessage {
        code: 1,
        reason: Some(
            "Unknown configuration fields: \
             `plugins.command.ticket.options.labels.priority.ordred`. Fix or remove them. To load \
             a configuration that needs them, give each one an entry in \
             `config.unknown_fields.overrides` set to `notify` or `ignore`."
                .to_owned()
        ),
        expected: false,
    })]);
}

/// A tool call's outcome goes to the assistant, and a configuration problem is
/// the user's to act on, so a call reads the vocabulary as declared whatever
/// the host's setting: no refusal, and no warning in the outcome.
///
/// `list` with an `order` reads the vocabulary, so the call exercises the read
/// a command is refused on.
#[test]
fn a_tool_call_is_not_held_to_the_hosts_unknown_fields_setting() {
    for config in [
        json!({}),
        json!({ "config": { "unknown_fields": { "default": "error" } } }),
    ] {
        let root = Utf8TempDir::new().unwrap();
        let mut message = init_message(jp_plugin::PROTOCOL_VERSION, root.path(), &[]);
        let Value::Object(options) = board_with_an_unknown_field() else {
            unreachable!("options are an object");
        };
        message.options = options;
        message.config = config.clone();
        message.tool = Some(ToolCall {
            action: ToolAction::Run,
            name: "list".to_owned(),
            arguments: Map::from_iter([("order".to_owned(), json!("filed"))]),
            answers: Map::new(),
            options: Map::new(),
            access: None,
            conversation: "jp-c17000000000".to_owned(),
        });

        let messages = exchange(&HostToPlugin::Init(Box::new(message)));

        match messages.as_slice() {
            [
                PluginToHost::Ready(_),
                PluginToHost::ToolOutcome(answer),
                PluginToHost::Exit(exit),
            ] => {
                assert_eq!(
                    answer.outcome,
                    json!({ "type": "success", "content": "No tickets match.\n" }),
                    "{config}"
                );
                assert_eq!(exit.code, 0, "{config}");
            }
            other => panic!("unexpected exchange under {config}: {other:?}"),
        }
    }
}

#[test]
fn check_lists_every_problem_and_exits_one() {
    let dir = Utf8TempDir::new().unwrap();
    write_epoch(dir.path());
    write_with_labels(dir.path(), "0aaaaaa", &[("type", "bug"), ("rfd", "116")]);
    write_with_labels(dir.path(), "0bbbbbb", &[]);
    write_with_labels(dir.path(), "0cccccc", &[("type", "task"), ("rfd", "116")]);

    let output =
        run_with_options(dir.path(), Command::Check, &options_from(checked_board())).unwrap();

    assert_eq!(
        output.text,
        "T-0bbbbbb: `type` label missing: add one of type=bug, type=task.\n`rfd=116` is on \
         T-0aaaaaa, T-0cccccc, and the board lets one ticket carry each `rfd` value.\n\nChecked 3 \
         tickets: 2 problems.\nChange a ticket's labels with `jp ticket label add`, `set`, or \
         `rm`; `--id` takes several tickets, comma-separated. `jp ticket labels` lists the labels \
         the board defines.\n"
    );
    assert_eq!(output.code, 1);
}

/// The report reaches the host as output, and the exit carries no reason, so
/// `jp` prints the report once rather than again as an error.
/// The exit is marked as a result, so `jp` doesn't treat it as a failed run.
#[test]
fn check_prints_its_report_and_then_exits_one() {
    let root = Utf8TempDir::new().unwrap();
    let dir = root.path().join(store::DEFAULT_DIR);
    fs::create_dir_all(&dir).unwrap();
    write_epoch(&dir);
    write_with_labels(&dir, "0bbbbbb", &[]);

    let messages = exchange(&init_with_options(root.path(), &["check"], checked_board()));

    assert_eq!(messages[1..], [
        PluginToHost::Print(PrintMessage {
            text: "T-0bbbbbb: `type` label missing: add one of type=bug, type=task.\n\nChecked 1 \
                   ticket: 1 problem.\nChange a ticket's labels with `jp ticket label add`, \
                   `set`, or `rm`; `--id` takes several tickets, comma-separated. `jp ticket \
                   labels` lists the labels the board defines.\n"
                .to_owned(),
            channel: "content".to_owned(),
            format: "plain".into(),
            language: None,
        }),
        PluginToHost::Exit(ExitMessage {
            code: 1,
            reason: None,
            expected: true,
        }),
    ]);
}

#[test]
fn check_under_json_prints_one_record_per_problem() {
    let dir = Utf8TempDir::new().unwrap();
    write_epoch(dir.path());
    write_with_labels(dir.path(), "0bbbbbb", &[]);
    fs::write(dir.path().join("0001-old.md"), "# Old\n").unwrap();

    let output = run_with(
        dir.path(),
        Command::Check,
        &options_from(checked_board()),
        OutputFormat::Json,
    )
    .unwrap();

    assert!(output.json);
    assert_eq!(output.code, 1);
    let legacy = dir.path().join("0001-old.md");
    let ticket = dir.path().join("0bbbbbb-slug.md");
    assert_eq!(
        serde_json::from_str::<Value>(&output.text).unwrap(),
        json!({
            "tickets": 1,
            "problems": [
                {
                    "kind": "legacy_name",
                    "ids": [],
                    "paths": [legacy],
                    "message": format!(
                        "{legacy} is named in the four-digit `NNNN-slug.md` form, which no \
                         command reads. Rename it to the `<id>-slug.md` form."
                    ),
                },
                {
                    "kind": "labels",
                    "ids": ["T-0bbbbbb"],
                    "paths": [ticket],
                    "message": "T-0bbbbbb: `type` label missing: add one of type=bug, type=task.",
                },
            ],
        })
    );
}

/// `--help` reaches us as an error, but it is output, not a failure.
#[test]
fn help_is_not_a_failure() {
    let error = parse(&["--help"]).unwrap_err();

    assert!(!error.use_stderr());
    assert!(error.to_string().contains("jp ticket"));
}

#[test]
fn the_ticket_directory_follows_the_workspace_root() {
    let root = Utf8Path::new("/repo");

    assert_eq!(
        resolve_dir(root, Utf8Path::new("docs/ticket")),
        "/repo/docs/ticket"
    );
    assert_eq!(resolve_dir(root, Utf8Path::new("/elsewhere")), "/elsewhere");
}

/// `--dir` names the directory for one run; without it, the configured one
/// applies.
#[test]
fn the_ticket_directory_comes_from_the_options_unless_dir_names_one() {
    let dir = Utf8TempDir::new().unwrap();

    exchange(&init_with_options(
        dir.path(),
        &["add", "Filed in the configured place"],
        serde_json::json!({ "dir": "work/items" }),
    ));
    exchange(&init_with_options(
        dir.path(),
        &["--dir", "elsewhere", "add", "Filed where --dir says"],
        serde_json::json!({ "dir": "work/items" }),
    ));

    assert_eq!(
        store::list(&dir.path().join("work/items")).unwrap().len(),
        1
    );
    assert_eq!(store::list(&dir.path().join("elsewhere")).unwrap().len(), 1);
    assert!(!dir.path().join("docs/ticket").exists());
}

/// Options the plugin can't read end the run before anything is written, with a
/// reason naming the setting.
#[test]
fn unreadable_options_end_the_run() {
    let dir = Utf8TempDir::new().unwrap();

    let messages = exchange(&init_with_options(
        dir.path(),
        &["board"],
        serde_json::json!({ "board": { "done_limit": "eight" } }),
    ));

    match messages.as_slice() {
        [PluginToHost::Ready(_), PluginToHost::Exit(exit)] => {
            assert_eq!(exit.code, 1);
            assert!(
                exit.reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with("`plugins.command.ticket.options`")),
                "{:?}",
                exit.reason
            );
        }
        other => panic!("unexpected exchange: {other:?}"),
    }
}

/// A retitle moves the file with it, so a filename never disagrees with the
/// heading it carries.
/// Both paths are reported: the old one is what the caller was holding.
#[test]
fn rename_moves_the_file() {
    let dir = Utf8TempDir::new().unwrap();
    run_command(&dir, Command::Add {
        parent: None,
        title: Some("Tool call header misaligned".to_owned()),
        author: Some("John Doe".to_owned()),
        body: None,
        labels: vec![],
    })
    .unwrap();
    let id = store::list(dir.path()).unwrap()[0].id;
    let prefix = id.file_prefix();

    // Joined rather than spelled with `/`, because the reported path carries
    // native separators and reads `\` on Windows.
    let before = dir
        .path()
        .join(format!("{prefix}tool-call-header-misaligned.md"));
    let after = dir
        .path()
        .join(format!("{prefix}the-wrap-calculation-is-off.md"));

    let renamed = run_command(&dir, Command::Rename {
        id,
        title: "The wrap calculation is off".to_owned(),
    })
    .unwrap();

    assert_eq!(renamed.text, format!("Renamed {before} -> {after}\n"));
    assert!(!before.exists());

    // A title that slugs to the name the file has leaves it where it is.
    let retitled = run_command(&dir, Command::Rename {
        id,
        title: "The wrap calculation is off!".to_owned(),
    })
    .unwrap();
    assert_eq!(retitled.text, format!("Retitled {after}\n"));
}

#[test]
fn edit_takes_every_part_of_a_ticket() {
    let args = parse(&[
        "edit",
        "T-02wt0kx",
        "--title",
        "New",
        "--label",
        "client=cli",
        "--label",
        "package=jp_cli",
    ])
    .unwrap();

    match args.command {
        Command::Edit { title, labels, .. } => {
            assert_eq!(title.as_deref(), Some("New"));
            assert_eq!(labels, ["client=cli", "package=jp_cli"]);
        }
        other => panic!("expected edit, got {other:?}"),
    }
}

#[test]
fn edit_rewrites_the_description_and_keeps_the_title() {
    let dir = Utf8TempDir::new().unwrap();
    let id = write_ticket(dir.path(), "02wt0kx", "Kept title", Status::Todo);

    let edited = run_command(&dir, Command::Edit {
        parent: None,
        id: Some(id),
        title: None,
        body: Some("A new description.".to_owned()),
        status: None,
        labels: vec![],
        check: vec![],
        uncheck: vec![],
    })
    .unwrap();

    let path = dir.path().join("02wt0kx-slug.md");
    assert_eq!(edited.text, format!("Edited {path}\n"));
    let ticket = ticket::parse::document(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(ticket.title, "Kept title");
    assert_eq!(ticket.description, "A new description.");
}

/// A new title moves the file, as `rename` does, and the labels named are the
/// ones the ticket ends up with.
#[test]
fn edit_changes_the_title_and_the_labels_at_once() {
    let dir = Utf8TempDir::new().unwrap();
    let id = write_ticket(dir.path(), "02wt0kx", "Wrapping is wrong", Status::Todo);

    let edited = run_command(&dir, Command::Edit {
        parent: None,
        id: Some(id),
        title: Some("The wrap calculation is off".to_owned()),
        body: None,
        status: None,
        labels: vec!["client=cli".to_owned()],
        check: vec![],
        uncheck: vec![],
    })
    .unwrap();

    let path = dir.path().join("02wt0kx-the-wrap-calculation-is-off.md");
    assert_eq!(edited.text, format!("Edited {path}\n"));
    let ticket = ticket::parse::document(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(ticket.title, "The wrap calculation is off");
    assert_eq!(ticket.metadata.labels.to_tokens(), ["client=cli"]);
}

/// `--label` sets the whole list, so `edit` says which labels that took off.
#[test]
fn edit_reports_the_labels_it_removes() {
    let dir = Utf8TempDir::new().unwrap();
    let id = add_labelled(&dir, "Relabel me", &["client=macos", "package=jp_cli"]);
    let path = store::locate_ticket(dir.path(), id).unwrap();

    let edited = run_command(&dir, Command::Edit {
        parent: None,
        id: Some(id),
        title: None,
        body: None,
        status: None,
        labels: owned(&["client=cli"]),
        check: vec![],
        uncheck: vec![],
    })
    .unwrap();

    assert_eq!(
        edited.text,
        format!("Edited {path}\nRemoved labels: client=macos, package=jp_cli\n")
    );
    assert_eq!(labels_of(&dir, id), ["client=cli"]);
}

/// Labels are checked before anything is written, so a refused one leaves the
/// title, and the file's name, as they were.
#[test]
fn edit_refuses_a_label_before_changing_anything() {
    let dir = Utf8TempDir::new().unwrap();
    let id = write_ticket(dir.path(), "02wt0kx", "Wrapping is wrong", Status::Todo);
    let path = dir.path().join("02wt0kx-slug.md");
    let before = std::fs::read_to_string(&path).unwrap();

    let error = run_command(&dir, Command::Edit {
        parent: None,
        id: Some(id),
        title: Some("The wrap calculation is off".to_owned()),
        body: None,
        status: None,
        labels: vec!["client=windows".to_owned()],
        check: vec![],
        uncheck: vec![],
    })
    .unwrap_err();

    assert!(error.contains("client=windows"), "{error}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
}

/// With nothing to change, `edit` asks the host to open the ticket's file, and
/// reads it back once the editor closes.
#[test]
fn edit_with_nothing_to_change_opens_the_editor_through_the_host() {
    let dir = Utf8TempDir::new().unwrap();
    let tickets = dir.path().join("docs/ticket");
    write_ticket(&tickets, "02wt0kx", "Wrapping is wrong", Status::Todo);
    let path = tickets.join("02wt0kx-slug.md");

    let messages = exchange_with(&init(dir.path(), &["edit", "T-02wt0kx"]), &[
        HostToPlugin::Edited(EditedResponse {
            id: None,
            saved: true,
        }),
    ]);

    assert!(
        messages.contains(&PluginToHost::EditFiles(EditFilesRequest {
            id: None,
            paths: vec![path.clone()],
        })),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|message| matches!(
            message,
            PluginToHost::Print(print) if print.text == format!("{path}: unchanged\n")
        )),
        "{messages:?}"
    );
    assert!(
        matches!(messages.last(), Some(PluginToHost::Exit(exit)) if exit.code == 0),
        "{messages:?}"
    );
}

/// A host that can't open an editor says why, and the flags are named as the
/// way to make the same change without one.
#[test]
fn edit_without_an_editor_names_the_flags() {
    let dir = Utf8TempDir::new().unwrap();
    write_ticket(
        &dir.path().join("docs/ticket"),
        "02wt0kx",
        "Wrapping is wrong",
        Status::Todo,
    );

    let messages = exchange_with(&init(dir.path(), &["edit", "T-02wt0kx"]), &[
        HostToPlugin::Error(ErrorResponse {
            id: None,
            request: Some("edit_files".to_owned()),
            message: "there is no terminal to open an editor on".to_owned(),
        }),
    ]);

    assert_eq!(
        messages.last(),
        Some(&PluginToHost::Exit(ExitMessage {
            code: 1,
            reason: Some(
                "Couldn't open an editor: there is no terminal to open an editor on. Pass what to \
                 change instead: --title, --body, --status, or --label."
                    .to_owned()
            ),
            expected: false,
        }))
    );
}

#[test]
fn status_moves_a_ticket_to_any_column() {
    let dir = Utf8TempDir::new().unwrap();
    let id = write_ticket(dir.path(), "02wt0kx", "Moving", Status::Todo);
    let path = dir.path().join("02wt0kx-slug.md");

    let moved = run_command(&dir, Command::Status {
        id,
        status: Status::InProgress,
        before: None,
        after: None,
    })
    .unwrap();
    assert_eq!(moved.text, format!("{path}: Todo -> In Progress\n"));

    let again = run_command(&dir, Command::Status {
        id,
        status: Status::InProgress,
        before: None,
        after: None,
    })
    .unwrap();
    assert_eq!(again.text, format!("{path}: already In Progress\n"));
}

/// A drag on the site's board is this one command: the column and the place in
/// it change together.
#[test]
fn status_places_the_ticket_next_to_its_neighbour() {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();
    let moving = write_ticket(root, "02wt0k1", "Moving", Status::Todo);
    let started = write_ticket(root, "02wt0k2", "Started", Status::InProgress);
    write_ticket(root, "02wt0k3", "Also started", Status::InProgress);

    let moved = run_in(root, Command::Status {
        id: moving,
        status: Status::InProgress,
        before: None,
        after: Some(started),
    })
    .unwrap();
    assert_eq!(
        moved.text,
        format!(
            "{}: Todo -> In Progress, below T-02wt0k2\n",
            root.join("02wt0k1-slug.md")
        )
    );

    let board = run_in(root, Command::Board {
        statuses: vec![],
        limit: None,
    })
    .unwrap();
    assert!(
        board.text.contains(
            "In Progress (3)\nT-02wt0k2 2026-08-05 Started\nT-02wt0k1 2026-08-05 \
             Moving\nT-02wt0k3 2026-08-05 Also started\n"
        ),
        "{}",
        board.text
    );
}

/// The neighbour is checked before the ticket moves, so a drop next to a card
/// that has since left the column changes nothing.
#[test]
fn status_refuses_a_neighbour_outside_the_column() {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();
    let moving = write_ticket(root, "02wt0k1", "Moving", Status::Todo);
    let done = write_ticket(root, "02wt0k2", "Finished", Status::Done);

    let error = run_in(root, Command::Status {
        id: moving,
        status: Status::InProgress,
        before: Some(done),
        after: None,
    })
    .unwrap_err();

    assert_eq!(
        error,
        "T-02wt0k2 is Done, not In Progress; a ticket is placed next to one in the column it \
         moves to."
    );
    let source = std::fs::read_to_string(root.join("02wt0k1-slug.md")).unwrap();
    assert!(source.contains("- **Status**: Todo"), "{source}");
}

#[test]
fn status_takes_the_id_and_the_column() {
    match parse(&["status", "T-02wt0kx", "in progress"])
        .unwrap()
        .command
    {
        Command::Status {
            id,
            status,
            before,
            after,
        } => {
            assert_eq!(id, "T-02wt0kx".parse().unwrap());
            assert_eq!(status, Status::InProgress);
            assert_eq!((before, after), (None, None));
        }
        other => panic!("expected status, got {other:?}"),
    }

    assert!(parse(&["status", "T-02wt0kx"]).is_err());
    assert!(parse(&["status", "T-02wt0kx", "done", "--after", "T-02wt0k2"]).is_ok());
    assert!(
        parse(&[
            "status",
            "T-02wt0kx",
            "done",
            "--before",
            "T-02wt0k1",
            "--after",
            "T-02wt0k2"
        ])
        .is_err()
    );
}

/// The board reads each column in board order, then the tickets nobody ranked;
/// Done runs newest first and stops at the configured limit.
#[test]
fn board_prints_each_column_in_board_order() {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();
    write_ticket(root, "02wt0k1", "First filed", Status::Todo);
    write_ticket(root, "02wt0k2", "Second filed", Status::Todo);
    write_ticket(root, "02wt0k3", "Third filed", Status::Todo);
    write_ticket(root, "02wt0k4", "Older done", Status::Done);
    write_ticket(root, "02wt0k5", "Newer done", Status::Done);
    std::fs::write(
        root.join(board::BOARD_FILE),
        r#"{"todo": ["T-02wt0k3"], "in_progress": [], "done": []}"#,
    )
    .unwrap();
    let options = Options {
        board: options::BoardOptions { done_limit: 1 },
        ..Options::default()
    };

    let output = run_with_options(
        root,
        Command::Board {
            statuses: vec![],
            limit: None,
        },
        &options,
    )
    .unwrap();

    assert_eq!(
        output.text,
        "Todo (3)\nT-02wt0k3 2026-08-05 Third filed\nT-02wt0k1 2026-08-05 First filed\nT-02wt0k2 \
         2026-08-05 Second filed\n\nIn Progress (0)\n\nDone (1/2)\nT-02wt0k5 2026-08-05 Newer \
         done\n"
    );
}

/// Columns print in board order regardless of the order in `statuses`.
#[test]
fn board_prints_only_the_statuses_named() {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();
    write_ticket(root, "02wt0k1", "Queued", Status::Todo);
    write_ticket(root, "02wt0k2", "Started", Status::InProgress);
    write_ticket(root, "02wt0k3", "Finished", Status::Done);

    let output = run_in(root, Command::Board {
        statuses: vec![Status::InProgress, Status::Todo],
        limit: None,
    })
    .unwrap();

    assert_eq!(
        output.text,
        "Todo (1)\nT-02wt0k1 2026-08-05 Queued\n\nIn Progress (1)\nT-02wt0k2 2026-08-05 Started\n"
    );
}

/// `limit` truncates every column and overrides `board.done_limit` for Done.
#[test]
fn board_limit_cuts_every_column() {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();
    write_ticket(root, "02wt0k1", "First queued", Status::Todo);
    write_ticket(root, "02wt0k2", "Second queued", Status::Todo);
    write_ticket(root, "02wt0k3", "Third queued", Status::Todo);
    write_ticket(root, "02wt0k4", "Started", Status::InProgress);
    write_ticket(root, "02wt0k5", "Oldest done", Status::Done);
    write_ticket(root, "02wt0k6", "Older done", Status::Done);
    write_ticket(root, "02wt0k7", "Newest done", Status::Done);
    let options = Options {
        board: options::BoardOptions { done_limit: 1 },
        ..Options::default()
    };

    let output = run_with_options(
        root,
        Command::Board {
            statuses: vec![],
            limit: Some(2),
        },
        &options,
    )
    .unwrap();

    assert_eq!(
        output.text,
        "Todo (2/3)\nT-02wt0k1 2026-08-05 First queued\nT-02wt0k2 2026-08-05 Second queued\n\nIn \
         Progress (1)\nT-02wt0k4 2026-08-05 Started\n\nDone (2/3)\nT-02wt0k7 2026-08-05 Newest \
         done\nT-02wt0k6 2026-08-05 Older done\n"
    );
}

#[test]
fn board_takes_statuses_and_a_limit() {
    let named = parse(&[
        "board",
        "--status",
        "in-progress",
        "--status",
        "todo",
        "--limit",
        "10",
    ]);
    match named.unwrap().command {
        Command::Board { statuses, limit } => {
            assert_eq!(statuses, vec![Status::InProgress, Status::Todo]);
            assert_eq!(limit, Some(10));
        }
        other => panic!("expected board, got {other:?}"),
    }

    match parse(&["board"]).unwrap().command {
        Command::Board { statuses, limit } => assert_eq!((statuses, limit), (vec![], None)),
        other => panic!("expected board, got {other:?}"),
    }

    assert!(parse(&["board", "--status", "open"]).is_err());
    assert!(parse(&["board", "--limit", "ten"]).is_err());
}

#[test]
fn rank_places_a_ticket_and_the_board_follows() {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();
    let first = write_ticket(root, "02wt0k1", "First filed", Status::Todo);
    let second = write_ticket(root, "02wt0k2", "Second filed", Status::Todo);

    let ranked = run_in(root, Command::Rank {
        id: second,
        before: Some(first),
        after: None,
    })
    .unwrap();
    assert_eq!(ranked.text, "T-02wt0k2 now sits above T-02wt0k1 in Todo\n");

    let board = run_in(root, Command::Board {
        statuses: vec![],
        limit: None,
    })
    .unwrap();
    assert!(
        board
            .text
            .starts_with("Todo (2)\nT-02wt0k2 2026-08-05 Second filed\nT-02wt0k1 2026-08-05 First"),
        "{}",
        board.text
    );
}

#[test]
fn rank_takes_exactly_one_place() {
    assert!(parse(&["rank", "T-02wt0k1"]).is_err());
    assert!(
        parse(&[
            "rank",
            "T-02wt0k1",
            "--before",
            "T-02wt0k2",
            "--after",
            "T-02wt0k3"
        ])
        .is_err()
    );
    assert!(parse(&["rank", "T-02wt0k1", "--after", "T-02wt0k2"]).is_ok());
}

/// The order within one column says nothing about another.
#[test]
fn rank_refuses_tickets_in_different_columns() {
    let dir = Utf8TempDir::new().unwrap();
    let root = dir.path();
    let open = write_ticket(root, "02wt0k1", "Open", Status::Todo);
    let done = write_ticket(root, "02wt0k2", "Done", Status::Done);

    let error = run_in(root, Command::Rank {
        id: open,
        before: None,
        after: Some(done),
    })
    .unwrap_err();

    assert_eq!(
        error,
        "T-02wt0k1 is Todo and T-02wt0k2 is Done; a ticket is ranked within its own column."
    );
}

/// `init` creates the directory and its epoch file, and nothing else: the board
/// needs no order file until something is ranked.
#[test]
fn init_creates_the_ticket_directory() {
    let dir = Utf8TempDir::new().unwrap();
    let tickets = dir.path().join("docs/ticket");

    let created = run_in(&tickets, Command::Init).unwrap();
    assert_eq!(created.text, format!("Created {tickets}\n"));
    let names: Vec<String> = fs::read_dir(&tickets)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, [EPOCH_FILE]);

    let again = run_in(&tickets, Command::Init).unwrap();
    assert_eq!(again.text, format!("{tickets} already exists.\n"));
}

/// The repository is named on every call; there is no default to land issues
/// from the wrong place.
#[test]
fn import_requires_a_repository() {
    let error = parse(&["import", "123"]).unwrap_err();
    assert!(error.to_string().contains("--repo"), "{error}");

    match parse(&["import", "123", "--repo", "dcdpr/jp"])
        .unwrap()
        .command
    {
        Command::Import { numbers, repo, .. } => {
            assert_eq!(numbers, [123]);
            assert_eq!(repo, "dcdpr/jp");
        }
        other => panic!("expected import, got {other:?}"),
    }
}

#[test]
fn tools_init_takes_force() {
    for (args, expected) in [
        (&["tools", "init", "config/tools"][..], false),
        (&["tools", "init", "config/tools", "--force"][..], true),
    ] {
        match parse(args).unwrap().command {
            Command::Tools {
                command: ToolsCommand::Init { path, force },
            } => {
                assert_eq!(path, "config/tools");
                assert_eq!(force, expected, "{args:?}");
            }
            other => panic!("expected tools init, got {other:?}"),
        }
    }
}

#[test]
fn tools_init_with_force_overwrites_a_changed_definition() {
    let dir = Utf8TempDir::new().unwrap();
    let tools = dir.path().join("config/tools");
    fs::create_dir_all(&tools).unwrap();
    fs::write(tools.join("create.toml"), "# mine\n").unwrap();
    let init = |force| {
        run_in(dir.path(), Command::Tools {
            command: ToolsCommand::Init {
                path: Utf8PathBuf::from("config/tools"),
                force,
            },
        })
    };

    assert!(init(false).is_err());
    assert_eq!(
        fs::read_to_string(tools.join("create.toml")).unwrap(),
        "# mine\n"
    );

    init(true).unwrap();
    assert_eq!(
        fs::read_to_string(tools.join("create.toml")).unwrap(),
        include_str!("../tools/create.toml")
    );
}

#[test]
fn tools_init_writes_into_a_directory_under_the_root() {
    let dir = Utf8TempDir::new().unwrap();

    let output = run_in(dir.path(), Command::Tools {
        command: ToolsCommand::Init {
            path: Utf8PathBuf::from("config/tools"),
            force: false,
        },
    })
    .unwrap();

    // Use `Utf8Path::join` so path separators match the command output on
    // Windows.
    let written = dir.path().join("config/tools").join("create.toml");
    assert!(written.exists());
    assert!(
        output.text.contains(&format!("Wrote {written}\n")),
        "{}",
        output.text
    );
}

#[test]
fn commands_run_against_the_resolved_directory() {
    let dir = Utf8TempDir::new().unwrap();

    let created = run_command(&dir, Command::Add {
        parent: None,
        title: Some("Tool call header misaligned".to_owned()),
        author: Some("John Doe".to_owned()),
        body: Some("The header renders one column left of the body.".to_owned()),
        labels: vec![],
    })
    .unwrap();
    assert_eq!(created.warnings, [] as [String; 0]);

    // Ids are generated, so the rest of the lifecycle follows the one that was
    // just handed out rather than a fixed number.
    let id = store::list(dir.path()).unwrap()[0].id;
    assert!(
        created.text.contains(&format!("({id})")),
        "{}",
        created.text
    );

    let commented = run_command(&dir, Command::Comment {
        id: Some(id),
        author: Some("john".to_owned()),
        re: None,
        body: Some("Reproduced at 72 columns.".to_owned()),
    })
    .unwrap();
    assert_eq!(commented.text, format!("Added {id}#1 by john\n"));

    let listed = run_command(&dir, Command::List {
        order: None,
        under: None,
        status: None,
        labels: vec![],
        query: None,
    })
    .unwrap();
    let filed = filed_on(dir.path(), id);
    assert_eq!(
        listed.text,
        format!("{id} Todo         {filed} Tool call header misaligned\n")
    );

    let closed = run_command(&dir, Command::Close { id: Some(id) }).unwrap();
    assert!(closed.text.contains("Todo -> Done"), "{}", closed.text);

    let json = run_json(&dir, Command::List {
        order: None,
        under: None,
        status: Some(Status::Done),
        labels: vec![],
        query: None,
    })
    .unwrap();
    assert!(json.json);
    let rows: Vec<serde_json::Value> = serde_json::from_str(&json.text).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], id.to_string());
    assert_eq!(rows[0]["status"], "Done");
    assert_eq!(rows[0]["comments"], 1);
}

/// The whole point of `refresh`: the branch's own references follow the new id,
/// and references that were already on `base` do not — they belong to the
/// ticket that kept it.
#[test]
#[serial(env_vars)]
fn refresh_rewrites_the_branch_and_leaves_the_base_alone() {
    let _git_global = EnvVarGuard::set("GIT_CONFIG_GLOBAL", "");
    let _git_system = EnvVarGuard::set("GIT_CONFIG_SYSTEM", "");
    let repo = git_repo();
    let root = repo.path();
    let dir = root.join("docs/ticket");

    // On `main`: the ticket that wins the id, and a file naming it.
    std::fs::write(
        dir.join("02wt0kx-winner.md"),
        "# Winner\n\n- **Status**: Todo\n- **Authors**: john\n- **Date**: 2026-08-14\n\nBody.\n",
    )
    .unwrap();
    std::fs::write(root.join("NOTES.md"), "See T-02wt0kx for the winner.\n").unwrap();
    commit(root, "Add the winning ticket", None);

    // On the branch: a second ticket that drew the same id, and a file of its
    // own naming it.
    git(root, &["checkout", "-b", "loser"]);
    let losing = dir.join("02wt0kx-loser.md");
    std::fs::write(
        &losing,
        "# Loser\n\n- **Status**: Todo\n- **Authors**: jane\n- **Date**: 2026-08-14\n\nOther \
         body.\n",
    )
    .unwrap();
    std::fs::write(root.join("BRANCH.md"), "Fixes T-02wt0kx on this branch.\n").unwrap();
    commit(root, "Add the losing ticket", Some("2026-08-14T12:00:00Z"));

    let output = run_in(&dir, Command::Refresh {
        path: losing.clone(),
        base: "main".to_owned(),
    })
    .unwrap();

    // The loser moved.
    assert!(!losing.exists());
    let fresh = store::list(&dir)
        .unwrap()
        .into_iter()
        .find(|entry| entry.ticket.as_ref().is_ok_and(|t| t.title == "Loser"))
        .expect("the losing ticket survived under a new id");
    assert_ne!(fresh.id.to_string(), "T-02wt0kx");

    // The branch's own reference followed it.
    assert_eq!(
        std::fs::read_to_string(root.join("BRANCH.md")).unwrap(),
        format!("Fixes {} on this branch.\n", fresh.id)
    );

    // The reference that was already on `main` did not.
    assert_eq!(
        std::fs::read_to_string(root.join("NOTES.md")).unwrap(),
        "See T-02wt0kx for the winner.\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("02wt0kx-winner.md"))
            .unwrap()
            .lines()
            .next(),
        Some("# Winner")
    );

    assert!(
        output
            .text
            .starts_with(&format!("T-02wt0kx -> {} at ", fresh.id)),
        "{}",
        output.text
    );

    // `NOTES.md` names the winner but the branch never touched it, so it is not
    // a candidate at all and there is nothing to report.
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
}

/// A reply names a position, not a ticket, so a rename has nothing to fix
/// inside the file.
/// That is what lets `reassign` be a plain rename.
#[test]
#[serial(env_vars)]
fn refresh_leaves_a_reply_alone() {
    let _git_global = EnvVarGuard::set("GIT_CONFIG_GLOBAL", "");
    let _git_system = EnvVarGuard::set("GIT_CONFIG_SYSTEM", "");
    let repo = git_repo();
    let root = repo.path();
    let dir = root.join("docs/ticket");

    let losing = dir.join("02wt0kx-loser.md");
    std::fs::write(
        &losing,
        "# Loser\n\n- **Status**: Todo\n- **Authors**: jane\n- **Date**: \
         2026-08-14\n\nBody.\n\n## Comments\n\n-----\n\n- **From**: john\n- **Date**: \
         2026-08-14T10:00:00Z\n\nFirst.\n\n-----\n\n- **From**: jp\n- **Date**: \
         2026-08-14T11:00:00Z\n- **Re**: #1\n\nSecond.\n",
    )
    .unwrap();
    let before = std::fs::read_to_string(&losing).unwrap();
    commit(root, "Add the losing ticket", None);

    let output = run_in(&dir, Command::Refresh {
        path: losing,
        base: "main".to_owned(),
    })
    .unwrap();

    let entry = store::list(&dir).unwrap().pop().unwrap();
    assert_eq!(std::fs::read_to_string(&entry.path).unwrap(), before);
    assert_eq!(entry.ticket.unwrap().comments[1].re.as_deref(), Some("#1"));
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
}

/// Prose inside the renamed ticket naming its old id is ambiguous the same way
/// any other file's is — it may mean the ticket that kept the id — so it is
/// reported rather than redirected.
#[test]
#[serial(env_vars)]
fn refresh_reports_prose_naming_the_old_id_in_the_renamed_ticket() {
    let _git_global = EnvVarGuard::set("GIT_CONFIG_GLOBAL", "");
    let _git_system = EnvVarGuard::set("GIT_CONFIG_SYSTEM", "");
    let repo = git_repo();
    let root = repo.path();
    let dir = root.join("docs/ticket");

    let losing = dir.join("02wt0kx-loser.md");
    std::fs::write(
        &losing,
        "# Loser\n\n- **Status**: Todo\n- **Authors**: jane\n- **Date**: 2026-08-14\n\nProbably a \
         duplicate of T-02wt0kx.\n",
    )
    .unwrap();
    commit(root, "Add the losing ticket", None);

    let output = run_in(&dir, Command::Refresh {
        path: losing,
        base: "main".to_owned(),
    })
    .unwrap();

    let entry = store::list(&dir).unwrap().pop().unwrap();
    let source = std::fs::read_to_string(&entry.path).unwrap();
    assert!(source.contains("duplicate of T-02wt0kx."), "{source}");

    assert_eq!(output.warnings.len(), 1, "{:?}", output.warnings);
    assert!(
        output.warnings[0].contains(entry.path.as_str()),
        "{}",
        output.warnings[0]
    );
}

/// A ticket is named by its workspace-relative path, and git runs in the ticket
/// directory, so the path has to be resolved before either sees it.
#[test]
#[serial(env_vars)]
fn refresh_accepts_a_repository_relative_path() {
    let _git_global = EnvVarGuard::set("GIT_CONFIG_GLOBAL", "");
    let _git_system = EnvVarGuard::set("GIT_CONFIG_SYSTEM", "");
    let repo = git_repo();
    let root = repo.path();
    let dir = root.join("docs/ticket");

    std::fs::write(
        dir.join("02wt0kx-filed-earlier.md"),
        "# Filed earlier\n\n- **Status**: Todo\n- **Authors**: john\n- **Date**: \
         2026-08-14\n\nBody.\n",
    )
    .unwrap();
    // 2026-08-14T00:00:00Z is 345,600 seconds past the epoch: bucket 69,120.
    commit(root, "File it", Some("2026-08-14T00:00:00Z"));

    run_in(&dir, Command::Refresh {
        path: Utf8PathBuf::from("docs/ticket/02wt0kx-filed-earlier.md"),
        base: "main".to_owned(),
    })
    .unwrap();

    // The add-date drove the bucket, which only happens when git resolved the
    // path. A silent fallback would put it at the current bucket instead.
    let fresh = store::list(&dir).unwrap()[0].id;
    assert_eq!(fresh.bucket(), 69_120);
}

/// A file the branch edited that already named the id on `base` is ambiguous:
/// the occurrence may be the winning ticket's.
/// Report it, don't redirect it.
#[test]
#[serial(env_vars)]
fn refresh_reports_a_file_that_named_the_id_on_base() {
    let _git_global = EnvVarGuard::set("GIT_CONFIG_GLOBAL", "");
    let _git_system = EnvVarGuard::set("GIT_CONFIG_SYSTEM", "");
    let repo = git_repo();
    let root = repo.path();
    let dir = root.join("docs/ticket");

    std::fs::write(root.join("SHARED.md"), "Tracked in T-02wt0kx.\n").unwrap();
    commit(root, "Reference the winner", None);

    git(root, &["checkout", "-b", "loser"]);
    let losing = dir.join("02wt0kx-loser.md");
    std::fs::write(
        &losing,
        "# Loser\n\n- **Status**: Todo\n- **Authors**: jane\n- **Date**: 2026-08-14\n\nBody.\n",
    )
    .unwrap();
    // The branch touches the file for an unrelated reason.
    std::fs::write(
        root.join("SHARED.md"),
        "Tracked in T-02wt0kx.\nAlso worth reading.\n",
    )
    .unwrap();
    commit(root, "Add the losing ticket", None);

    let output = run_in(&dir, Command::Refresh {
        path: losing,
        base: "main".to_owned(),
    })
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(root.join("SHARED.md")).unwrap(),
        "Tracked in T-02wt0kx.\nAlso worth reading.\n"
    );
    assert_eq!(output.warnings.len(), 1, "{:?}", output.warnings);
    assert!(
        output.warnings[0].contains("SHARED.md"),
        "{}",
        output.warnings[0]
    );
}

/// The new id must sit where the ticket was filed, not where the clock is now,
/// or a refreshed ticket jumps ahead of everything it was created alongside.
#[test]
#[serial(env_vars)]
fn refresh_keeps_the_ticket_in_the_bucket_it_was_created_in() {
    let _git_global = EnvVarGuard::set("GIT_CONFIG_GLOBAL", "");
    let _git_system = EnvVarGuard::set("GIT_CONFIG_SYSTEM", "");
    let repo = git_repo();
    let root = repo.path();
    let dir = root.join("docs/ticket");

    let path = dir.join("02wt0kx-filed-earlier.md");
    std::fs::write(
        &path,
        "# Filed earlier\n\n- **Status**: Todo\n- **Authors**: john\n- **Date**: \
         2026-08-14\n\nBody.\n",
    )
    .unwrap();
    // 2026-08-14T00:00:00Z is 345,600 seconds past the epoch: bucket 69,120.
    commit(root, "File it", Some("2026-08-14T00:00:00Z"));

    run_in(&dir, Command::Refresh {
        path,
        base: "main".to_owned(),
    })
    .unwrap();

    let fresh = store::list(&dir).unwrap()[0].id;
    assert_eq!(fresh.bucket(), 69_120);
}

/// A ticket git added before the board's epoch, as one carried over with its
/// history from another repository is, sorts first rather than failing the
/// repair.
#[test]
#[serial(env_vars)]
fn refresh_puts_a_ticket_older_than_the_epoch_in_the_first_bucket() {
    let _git_global = EnvVarGuard::set("GIT_CONFIG_GLOBAL", "");
    let _git_system = EnvVarGuard::set("GIT_CONFIG_SYSTEM", "");
    let repo = git_repo();
    let root = repo.path();
    let dir = root.join("docs/ticket");

    let path = dir.join("02wt0kx-carried-over.md");
    std::fs::write(
        &path,
        "# Carried over\n\n- **Status**: Todo\n- **Authors**: john\n- **Date**: \
         2026-08-01\n\nBody.\n",
    )
    .unwrap();
    // Nine days before the fixture's 2026-08-10 epoch.
    commit(root, "File it", Some("2026-08-01T00:00:00Z"));

    run_in(&dir, Command::Refresh {
        path,
        base: "main".to_owned(),
    })
    .unwrap();

    let fresh = store::list(&dir).unwrap()[0].id;
    assert_eq!(fresh.bucket(), 0);
}

/// An unreadable candidate must not be mistaken for one that holds no
/// reference, or `refresh` reports success on an incomplete repair.
#[test]
fn rewriting_an_unreadable_file_is_an_error() {
    let dir = Utf8TempDir::new().unwrap();
    let directory = dir.path().join("a-directory");
    std::fs::create_dir(&directory).unwrap();

    // Reading a directory fails with neither `NotFound` nor `InvalidData`.
    let error = rewrite(&directory, &Formatting::default(), "T-02wt0kx", "T-03abcde").unwrap_err();

    assert!(error.starts_with(directory.as_str()), "{error}");
}

/// A file the branch deleted is expected to be gone, and a binary one is
/// expected not to be text.
/// Neither is a failure.
#[test]
fn rewriting_a_missing_or_binary_file_is_skipped() {
    let dir = Utf8TempDir::new().unwrap();

    assert!(
        !rewrite(
            &dir.path().join("gone.md"),
            &Formatting::default(),
            "a",
            "b"
        )
        .unwrap()
    );

    let binary = dir.path().join("binary.bin");
    std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
    assert!(!rewrite(&binary, &Formatting::default(), "a", "b").unwrap());
}

/// `jp ticket add` writes through the same formatting as the tools, so a ticket
/// filed on the command line is laid out like one the assistant filed.
#[test]
fn add_formats_the_ticket_when_the_workspace_formats_tickets() {
    let dir = Utf8TempDir::new().unwrap();
    let config = json!({});
    let options = Options::default();
    let ctx = Context {
        dir: dir.path().to_path_buf(),
        root: dir.path(),
        config: &config,
        options: &options,
        formatting: Formatting::new(
            FormatOptions {
                max_width: 80,
                ..FormatOptions::default()
            },
            vec![dir.path().to_path_buf()],
        ),
        format: OutputFormat::default(),
    };

    execute(&ctx, Command::Add {
        parent: None,
        title: Some("Wrapped".to_owned()),
        author: Some("john".to_owned()),
        body: Some("First sentence. Second sentence.".to_owned()),
        labels: vec![],
    })
    .unwrap();

    let path = store::list(dir.path()).unwrap().remove(0).path;
    let source = fs::read_to_string(&path).unwrap();
    assert!(
        source.ends_with("\n\nFirst sentence.\nSecond sentence.\n"),
        "{source}"
    );
}

/// The ticket document has no id of its own, so the output has to carry it.
#[test]
fn show_json_carries_the_id() {
    let dir = Utf8TempDir::new().unwrap();
    run_command(&dir, Command::Add {
        parent: None,
        title: Some("Tool call header misaligned".to_owned()),
        author: Some("john".to_owned()),
        body: Some("The header renders one column left.".to_owned()),
        labels: vec![],
    })
    .unwrap();
    let id = store::list(dir.path()).unwrap()[0].id;

    let out = run_json(&dir, Command::Show { id: Some(id) }).unwrap();

    assert!(out.json);
    let detail: serde_json::Value = serde_json::from_str(&out.text).unwrap();
    assert_eq!(detail["id"], id.to_string());
    assert_eq!(detail["title"], "Tool call header misaligned");
    assert_eq!(detail["description"], "The header renders one column left.");
}

#[test]
fn edit_parent_takes_an_id_or_none() {
    let args = parse(&["edit", "T-02wt0kx", "--parent", "T-02wt0m0"]).unwrap();
    let Command::Edit { parent, .. } = args.command else {
        panic!("expected edit");
    };
    assert_eq!(
        parent,
        Some(ParentArg::Ticket("T-02wt0m0".parse().unwrap()))
    );

    let args = parse(&["edit", "T-02wt0kx", "--parent", "none"]).unwrap();
    let Command::Edit { parent, .. } = args.command else {
        panic!("expected edit");
    };
    assert_eq!(parent, Some(ParentArg::None));
}

/// A parent's children follow its description, each with its status, and a
/// child names its parent with the parent's status and title.
#[test]
fn show_prints_the_parent_and_the_children() {
    let dir = Utf8TempDir::new().unwrap();
    let parent = write_ticket(dir.path(), "02wt0kx", "Investigate", Status::Todo);
    let child = write_ticket(dir.path(), "02wt0m0", "Bound output", Status::Todo);
    store::set_parent(dir.path(), &Formatting::default(), child, Some(parent)).unwrap();

    let shown = run_command(&dir, Command::Show { id: Some(parent) }).unwrap();
    assert_eq!(
        shown.text,
        format!(
            "# T-02wt0kx: Investigate\n\n- **Path**: {}\n- **Status**: Todo\n\n## Children (0 of \
             1 done)\n\nT-02wt0m0 Todo         2026-08-05 Bound output\n",
            dir.path().join("02wt0kx-slug.md")
        )
    );

    let shown = run_command(&dir, Command::Show { id: Some(child) }).unwrap();
    assert_eq!(
        shown.text,
        format!(
            "# T-02wt0m0: Bound output\n\n- **Path**: {}\n- **Status**: Todo\n- **Parent**: \
             T-02wt0kx (Todo) Investigate\n",
            dir.path().join("02wt0m0-slug.md")
        )
    );

    let json = run_json(&dir, Command::Show { id: Some(parent) }).unwrap();
    let detail: serde_json::Value = serde_json::from_str(&json.text).unwrap();
    assert_eq!(
        detail["children"],
        json!([{ "id": "T-02wt0m0", "title": "Bound output", "status": "Todo" }])
    );
}

#[test]
fn an_empty_comment_is_refused() {
    let dir = Utf8TempDir::new().unwrap();

    let error = run_command(&dir, Command::Comment {
        id: Some("T-02wt0kx".parse().unwrap()),
        author: Some("jp".to_owned()),
        re: None,
        body: Some("   ".to_owned()),
    })
    .unwrap_err();

    assert_eq!(error, "Refusing to write an empty comment; pass --body.");
}

#[test]
fn a_missing_ticket_is_an_error() {
    let dir = Utf8TempDir::new().unwrap();

    let error = run_command(&dir, Command::Close {
        id: Some("T-zzzzzzz".parse().unwrap()),
    })
    .unwrap_err();

    assert_eq!(error, "No ticket T-zzzzzzz.");
}

#[test]
fn describe_reports_the_subcommand_it_serves() {
    let messages = exchange(&HostToPlugin::Describe);

    match messages.as_slice() {
        [PluginToHost::Describe(describe)] => {
            assert_eq!(describe.name, "ticket");
            assert_eq!(describe.manifest.command, ["ticket"]);
            assert_eq!(describe.help, help_text());
        }
        other => panic!("expected a single describe, got {other:?}"),
    }
}

/// The host refuses a plugin before spawning it when the manifest asks for a
/// newer protocol, so the manifest has to state the same need the handshake
/// does.
#[test]
fn the_manifest_states_the_protocol_the_handshake_needs() {
    let manifest = jp_plugin::manifest::find(MANIFEST.as_bytes())
        .unwrap()
        .unwrap();

    assert_eq!(manifest.protocol, REQUIRED_PROTOCOL);
}

#[test]
fn a_run_reports_ready_then_output_then_exit() {
    let dir = Utf8TempDir::new().unwrap();
    let messages = exchange(&init(dir.path(), &["add", "Tool call header misaligned"]));

    match messages.as_slice() {
        [
            PluginToHost::Ready(_),
            PluginToHost::Print(print),
            PluginToHost::Exit(exit),
        ] => {
            assert_eq!(print.channel, "content");
            assert_eq!(exit.code, 0);

            // The id is generated, so the file it produced is what names it.
            let ticket_dir = dir.path().join("docs/ticket");
            let names: Vec<String> = std::fs::read_dir(&ticket_dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name != EPOCH_FILE)
                .collect();
            assert_eq!(names.len(), 1, "{names:?}");

            let id = names[0]
                .strip_suffix("-tool-call-header-misaligned.md")
                .unwrap_or_else(|| panic!("unexpected filename {}", names[0]));

            // Joined rather than concatenated with `/`: the reported path comes
            // out of `Utf8Path::join`, which separates with `\` on Windows.
            let path = ticket_dir.join(&names[0]);
            assert_eq!(print.text, format!("Created {path} (T-{id})\n"));
        }
        other => panic!("unexpected exchange: {other:?}"),
    }
}

/// An `init` carrying a tool call that files a ticket.
fn tool_call_init(root: &Utf8Path, options: serde_json::Value) -> HostToPlugin {
    let mut message = init_message(jp_plugin::PROTOCOL_VERSION, root, &[]);
    let serde_json::Value::Object(options) = options else {
        panic!("options are an object");
    };
    message.options = options;
    message.tool = Some(ToolCall {
        action: ToolAction::Run,
        name: "create".to_owned(),
        arguments: Map::from_iter([("title".to_owned(), json!("Tool call header misaligned"))]),
        answers: Map::new(),
        options: Map::new(),
        access: None,
        conversation: "jp-c17000000000".to_owned(),
    });

    HostToPlugin::Init(Box::new(message))
}

/// A tool call is answered with one outcome and an exit, and nothing printed.
/// The host closed stdin after `init`, so the plugin must not wait for more.
#[test]
fn a_tool_call_is_answered_with_its_outcome_then_exit() {
    let dir = Utf8TempDir::new().unwrap();

    let messages = exchange(&tool_call_init(dir.path(), json!({ "assistant": "jp" })));

    match messages.as_slice() {
        [
            PluginToHost::Ready(ready),
            PluginToHost::ToolOutcome(answer),
            PluginToHost::Exit(exit),
        ] => {
            assert_eq!(ready.protocol, REQUIRED_PROTOCOL);
            assert_eq!(answer.outcome["type"], "success");
            let content = answer.outcome["content"].as_str().unwrap_or_default();
            assert!(content.starts_with("Created T-"), "{content}");
            assert_eq!(exit.code, 0);
        }
        other => panic!("unexpected exchange: {other:?}"),
    }

    // Filed through a tool, so attributed to the configured assistant rather
    // than the user `init.config` names.
    let entries = store::list(&dir.path().join("docs/ticket")).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("expected one ticket, got {entries:?}");
    };
    assert_eq!(entry.ticket.as_ref().unwrap().metadata.authors, "jp");
}

/// The assistant can't fix the configuration, so options the plugin can't read
/// fail the plugin run rather than coming back as an outcome to retry.
#[test]
fn a_tool_call_with_unreadable_options_fails_the_run() {
    let dir = Utf8TempDir::new().unwrap();

    let messages = exchange(&tool_call_init(dir.path(), json!({ "assistant": "" })));

    match messages.as_slice() {
        [PluginToHost::Ready(_), PluginToHost::Exit(exit)] => {
            assert_eq!(exit.code, 1);
            assert_eq!(
                exit.reason.as_deref(),
                Some("`plugins.command.ticket.options.assistant` must be a name on one line.")
            );
        }
        other => panic!("unexpected exchange: {other:?}"),
    }
    assert!(!dir.path().join("docs/ticket").exists());
}

/// A plugin newer than its host cannot ask for anything interactive, so it says
/// so and stops, without claiming ready, rather than hanging on a reply the
/// host cannot produce.
#[test]
fn an_older_host_is_refused_up_front() {
    let dir = Utf8TempDir::new().unwrap();
    let messages = exchange(&init_at(REQUIRED_PROTOCOL - 1, dir.path(), &["list"]));

    match messages.as_slice() {
        [PluginToHost::Exit(exit)] => {
            assert_eq!(exit.code, 1);
            assert!(
                exit.reason
                    .as_ref()
                    .is_some_and(|reason| reason.contains("needs `jp` protocol 12")),
                "{:?}",
                exit.reason
            );
        }
        other => panic!("unexpected exchange: {other:?}"),
    }
}

#[test]
fn a_bad_argument_exits_non_zero_with_a_reason() {
    let dir = Utf8TempDir::new().unwrap();
    let messages = exchange(&init(dir.path(), &["close", "not-an-id"]));

    match messages.as_slice() {
        [PluginToHost::Ready(_), PluginToHost::Exit(exit)] => {
            assert_eq!(exit.code, 1);
            assert!(
                exit.reason
                    .as_ref()
                    .is_some_and(|reason| reason.contains("not-an-id")),
                "{:?}",
                exit.reason
            );
        }
        other => panic!("unexpected exchange: {other:?}"),
    }
}

#[test]
fn labels_survive_the_round_trip_and_show_in_the_listing() {
    let dir = Utf8TempDir::new().unwrap();

    let id = add_labelled(&dir, "Window title truncates", &[
        "package=jp_config",
        "client=macos",
    ]);

    let listed = run_command(&dir, Command::List {
        order: None,
        under: None,
        status: None,
        labels: vec![],
        query: None,
    })
    .unwrap();

    let filed = filed_on(dir.path(), id);
    assert_eq!(
        listed.text,
        format!(
            "{id} Todo         {filed} Window title truncates [client=macos, package=jp_config]\n"
        )
    );
}

#[test]
fn listing_narrows_to_tickets_carrying_every_label() {
    let dir = Utf8TempDir::new().unwrap();

    let both = add_labelled(&dir, "Both", &["client=macos", "package=jp_cli"]);
    add_labelled(&dir, "One", &["package=jp_cli"]);
    add_labelled(&dir, "None", &[]);

    let listed = run_command(&dir, Command::List {
        order: None,
        under: None,
        status: None,
        labels: vec!["package=jp_cli".to_owned(), "client=macos".to_owned()],
        query: None,
    })
    .unwrap();

    let filed = filed_on(dir.path(), both);
    assert_eq!(
        listed.text,
        format!("{both} Todo         {filed} Both [client=macos, package=jp_cli]\n")
    );
}

/// A bare key filters on "carries this key at all", which is how you find
/// everything touching one facet.
#[test]
fn listing_narrows_on_a_bare_key() {
    let dir = Utf8TempDir::new().unwrap();

    add_labelled(&dir, "Client work", &["client=cli"]);
    add_labelled(&dir, "Crate work", &["package=jp_cli"]);

    let listed = run_command(&dir, Command::List {
        order: None,
        under: None,
        status: None,
        labels: vec!["client".to_owned()],
        query: None,
    })
    .unwrap();

    assert_eq!(listed.text.lines().count(), 1, "{}", listed.text);
    assert!(listed.text.contains("Client work"), "{}", listed.text);
}

/// A query matches the title or the description, whatever its case, and a blank
/// one keeps every ticket.
#[test]
fn listing_narrows_on_a_query() {
    let dir = Utf8TempDir::new().unwrap();
    let titled = add_labelled(&dir, "Wrap is off by one", &[]);
    let described = add_labelled(&dir, "Header misaligned", &[]);
    add_labelled(&dir, "Unrelated", &[]);
    run_command(&dir, Command::Edit {
        parent: None,
        id: Some(described),
        title: None,
        body: Some("The WRAP width ignores the gutter.".to_owned()),
        status: None,
        labels: vec![],
        check: vec![],
        uncheck: vec![],
    })
    .unwrap();
    let listing = |query: &str| {
        run_command(&dir, Command::List {
            order: None,
            under: None,
            status: None,
            labels: vec![],
            query: Some(query.to_owned()),
        })
        .unwrap()
        .text
    };

    let titled_on = filed_on(dir.path(), titled);
    let described_on = filed_on(dir.path(), described);
    assert_eq!(
        listing("wrap"),
        format!(
            "{titled} Todo         {titled_on} Wrap is off by one\n{described} Todo         \
             {described_on} Header misaligned\n"
        )
    );
    assert_eq!(listing("  ").lines().count(), 3);
}

/// `add` keeps what the ticket carries, and says when a label was there
/// already, so running it twice changes nothing.
#[test]
fn label_add_keeps_what_the_ticket_carries() {
    let dir = Utf8TempDir::new().unwrap();
    let id = add_labelled(&dir, "Add to me", &["client=macos"]);
    let path = store::locate_ticket(dir.path(), id).unwrap();
    let add = || {
        run_command(
            &dir,
            label_on(&[id], LabelVerb::Add {
                labels: owned(&["package=jp_cli", "client=macos"]),
            }),
        )
        .unwrap()
        .text
    };

    assert_eq!(
        add(),
        format!("{path}: added package=jp_cli; already carries client=macos\n")
    );
    assert_eq!(
        add(),
        format!("{path}: already carries package=jp_cli, client=macos\n")
    );
    assert_eq!(labels_of(&dir, id), ["client=macos", "package=jp_cli"]);
}

/// `set` replaces what the keys it names hold, and leaves the other keys alone.
#[test]
fn label_set_replaces_what_a_key_holds() {
    let dir = Utf8TempDir::new().unwrap();
    let id = add_labelled(&dir, "Set me", &["client=macos", "package=jp_cli"]);
    let path = store::locate_ticket(dir.path(), id).unwrap();

    let out = run_command(
        &dir,
        label_on(&[id], LabelVerb::Set {
            labels: owned(&["package=jp_config"]),
        }),
    )
    .unwrap();

    assert_eq!(
        out.text,
        format!("{path}: removed package=jp_cli; added package=jp_config\n")
    );
    assert_eq!(labels_of(&dir, id), ["client=macos", "package=jp_config"]);
}

/// `rm` takes one label, or every label under a bare key, and names what the
/// ticket didn't carry rather than failing on it.
#[test]
fn label_rm_reports_what_it_took_and_what_was_not_there() {
    let dir = Utf8TempDir::new().unwrap();
    let id = add_labelled(&dir, "Trim me", &[
        "client=cli",
        "client=macos",
        "package=jp_cli",
    ]);
    let path = store::locate_ticket(dir.path(), id).unwrap();

    let out = run_command(
        &dir,
        label_on(&[id], LabelVerb::Rm {
            labels: owned(&["client", "package=jp_config"]),
        }),
    )
    .unwrap();

    assert_eq!(
        out.text,
        format!("{path}: removed client=cli, client=macos; doesn't carry package=jp_config\n")
    );
    assert_eq!(labels_of(&dir, id), ["package=jp_cli"]);
}

/// A bare `rm` takes every label, and drops the field rather than leaving an
/// empty one.
#[test]
fn label_rm_without_labels_removes_every_label() {
    let dir = Utf8TempDir::new().unwrap();
    let id = add_labelled(&dir, "Clear me", &["client=macos", "package=jp_cli"]);

    run_command(&dir, label_on(&[id], LabelVerb::Rm { labels: vec![] })).unwrap();

    let path = store::locate_ticket(dir.path(), id).unwrap();
    let source = std::fs::read_to_string(path).unwrap();
    assert!(!source.contains("- **Label**"), "{source}");
}

/// A label to remove has to be one: a malformed one matches nothing, which
/// would read as removed.
#[test]
fn label_rm_refuses_what_is_not_a_label() {
    let dir = Utf8TempDir::new().unwrap();
    let id = add_labelled(&dir, "Keep me", &["client=cli"]);

    let error = run_command(
        &dir,
        label_on(&[id], LabelVerb::Rm {
            labels: owned(&["1client"]),
        }),
    )
    .unwrap_err();

    assert!(error.starts_with("label key '1client'"), "{error}");
    assert_eq!(labels_of(&dir, id), ["client=cli"]);
}

/// One ticket's labels print one per line; several tickets' lines start with
/// their ids.
#[test]
fn label_ls_lists_one_label_per_line() {
    let dir = Utf8TempDir::new().unwrap();
    let first = add_labelled(&dir, "First", &["client=cli", "package=jp_cli"]);
    let second = add_labelled(&dir, "Second", &["client=macos"]);

    let one = run_command(&dir, label_on(&[first], LabelVerb::Ls)).unwrap();
    let both = run_command(&dir, Command::Label {
        ids: vec![first, second],
        verb: None,
    })
    .unwrap();

    assert_eq!(one.text, "client=cli\npackage=jp_cli\n");
    assert_eq!(
        both.text,
        format!("{first}: client=cli\n{first}: package=jp_cli\n{second}: client=macos\n")
    );
}

/// Several tickets change in one command, each from the labels it carries.
#[test]
fn label_changes_several_tickets_at_once() {
    let dir = Utf8TempDir::new().unwrap();
    let first = add_labelled(&dir, "First", &["client=cli"]);
    let second = add_labelled(&dir, "Second", &["package=jp_cli"]);

    let out = run_command(
        &dir,
        label_on(&[first, second], LabelVerb::Add {
            labels: owned(&["client=macos"]),
        }),
    )
    .unwrap();

    assert_eq!(out.text.lines().count(), 2, "{}", out.text);
    assert_eq!(labels_of(&dir, first), ["client=cli", "client=macos"]);
    assert_eq!(labels_of(&dir, second), ["client=macos", "package=jp_cli"]);
}

/// One ticket the board refuses stops the whole command, and the refusal names
/// the ticket.
#[test]
fn label_changes_no_ticket_when_one_is_refused() {
    let dir = Utf8TempDir::new().unwrap();
    let typed = typed();
    let file = |title: &str, labels: &[&str]| {
        run_with_options(
            dir.path(),
            Command::Add {
                parent: None,
                title: Some(title.to_owned()),
                author: Some("john".to_owned()),
                body: None,
                labels: owned(labels),
            },
            &typed,
        )
        .unwrap();
        store::list(dir.path())
            .unwrap()
            .into_iter()
            .find(|entry| entry.ticket.as_ref().is_ok_and(|t| t.title == title))
            .unwrap()
            .id
    };
    let bug = file("A bug", &["type=bug"]);
    let feature = file("A feature", &["type=feature"]);

    // Every ticket carries exactly one `type`: removing `type=bug` leaves the
    // bug with none, while the feature has no `type=bug` to lose.
    let error = run_with_options(
        dir.path(),
        label_on(&[feature, bug], LabelVerb::Rm {
            labels: owned(&["type=bug"]),
        }),
        &typed,
    )
    .unwrap_err();

    assert_eq!(
        error,
        format!("{bug}: `type` label missing: add one of type=bug, type=feature.")
    );
    assert_eq!(labels_of(&dir, bug), ["type=bug"]);
}

/// Adding can't make room under a key the board holds to one label, so the
/// refusal points at `set`, which can.
#[test]
fn adding_to_a_full_key_points_at_set() {
    let dir = Utf8TempDir::new().unwrap();
    run_with_options(
        dir.path(),
        Command::Add {
            parent: None,
            title: Some("A bug".to_owned()),
            author: Some("john".to_owned()),
            body: None,
            labels: owned(&["type=bug"]),
        },
        &typed(),
    )
    .unwrap();
    let id = store::list(dir.path()).unwrap()[0].id;
    let run = |verb| run_with_options(dir.path(), label_on(&[id], verb), &typed());

    let error = run(LabelVerb::Add {
        labels: owned(&["type=feature"]),
    })
    .unwrap_err();
    assert_eq!(
        error,
        "`type` takes exactly one label, and 2 are given: type=bug, type=feature.\nReplace what a \
         key holds with `jp ticket label set`."
    );

    run(LabelVerb::Set {
        labels: owned(&["type=feature"]),
    })
    .unwrap();
    assert_eq!(labels_of(&dir, id), ["type=feature"]);
}

/// The labels a ticket's file carries, as tokens.
fn labels_of(dir: &Utf8TempDir, id: TicketId) -> Vec<String> {
    let path = store::locate_ticket(dir.path(), id).unwrap();

    ticket::parse::labels(&std::fs::read_to_string(path).unwrap()).to_tokens()
}

/// A typo names the vocabulary rather than landing a label nothing groups by.
#[test]
fn an_unknown_label_is_refused_with_the_known_set() {
    let dir = Utf8TempDir::new().unwrap();

    let error = run_command(&dir, Command::Add {
        parent: None,
        title: Some("Typo".to_owned()),
        author: Some("john".to_owned()),
        body: None,
        labels: vec!["client=mcaos".to_owned()],
    })
    .unwrap_err();

    assert_eq!(
        error,
        "`client=mcaos` is not a known label. Labels you can add: client=cli, client=macos, \
         package=jp_cli, package=jp_config."
    );
    assert!(
        store::list(dir.path()).unwrap().is_empty(),
        "a ticket was filed anyway"
    );
}

#[test]
fn the_vocabulary_listing_names_each_label_and_what_it_covers() {
    let dir = Utf8TempDir::new().unwrap();

    let out = run_command(&dir, Command::Labels).unwrap();

    assert_eq!(
        out.text,
        "client  The client.\n  client=cli\n  client=macos\n\npackage  The crate.\n  \
         package=jp_cli\n  package=jp_config\n  package=jp_legacy  (retired)\n\nA retired label \
         stays on a ticket that carries it, but can't be added.\n"
    );
}

/// The case the active/retired split exists for: an old ticket carries a label
/// the board has since retired, and adding a new one must not force the retired
/// one off first.
#[test]
fn a_retired_label_already_on_a_ticket_can_be_kept() {
    let dir = Utf8TempDir::new().unwrap();

    // Written by hand: `legacy-ui` can no longer be applied through the CLI,
    // which is exactly the situation an old ticket is in.
    let id = add_labelled(&dir, "Old ticket", &[]);
    let path = store::locate_ticket(dir.path(), id).unwrap();
    let source = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        ticket::render::set_repeated_metadata(&source, "Label", &["package=jp_legacy".to_owned()])
            .unwrap(),
    )
    .unwrap();

    let out = run_command(
        &dir,
        label_on(&[id], LabelVerb::Add {
            labels: owned(&["client=cli"]),
        }),
    )
    .unwrap();

    assert!(out.text.ends_with(": added client=cli\n"), "{}", out.text);
    assert_eq!(labels_of(&dir, id), ["client=cli", "package=jp_legacy"]);
}

#[test]
fn a_retired_label_cannot_be_added_fresh() {
    let dir = Utf8TempDir::new().unwrap();
    let id = add_labelled(&dir, "Fresh", &[]);

    let error = run_command(
        &dir,
        label_on(&[id], LabelVerb::Add {
            labels: owned(&["package=jp_legacy"]),
        }),
    )
    .unwrap_err();

    assert_eq!(
        error,
        "`package=jp_legacy` is retired and can only stay on an item that already carries it. \
         Labels you can add: client=cli, client=macos, package=jp_cli, package=jp_config."
    );
}

#[test]
fn a_board_without_a_vocabulary_says_where_to_define_one() {
    let dir = Utf8TempDir::new().unwrap();

    let out = run_in(dir.path(), Command::Labels).unwrap();

    assert_eq!(
        out.text,
        "This board defines no labels, so a ticket takes any `key` or `key=value` label. List \
         them in `plugins.command.ticket.options.labels` to hold tickets to a fixed set.\n"
    );
}

/// The file the vocabulary lived in before it moved into the options is no
/// longer read, so a board that kept it is told why its labels are gone.
#[test]
fn a_leftover_labels_file_is_pointed_out() {
    let dir = Utf8TempDir::new().unwrap();
    std::fs::write(dir.path().join(".labels.json"), "{}").unwrap();

    let out = run_in(dir.path(), Command::Labels).unwrap();

    assert_eq!(
        out.text,
        format!(
            "This board defines no labels, so a ticket takes any `key` or `key=value` label. List \
             them in `plugins.command.ticket.options.labels` to hold tickets to a fixed set.\n{} \
             is no longer read: move its keys there.\n",
            dir.path().join(".labels.json")
        )
    );
}

/// A vocabulary that doesn't parse fails the commands that label or file a
/// ticket, named by where it is configured, and no others.
/// Filing reads it even with no labels named, since a board can require some.
#[test]
fn a_broken_vocabulary_fails_what_labels_or_files() {
    let dir = Utf8TempDir::new().unwrap();
    let Value::Object(options) = json!({ "labels": { "client": "The client." } }) else {
        unreachable!("options are an object");
    };
    let options = Options::read(&options).unwrap();
    let broken = "`plugins.command.ticket.options.labels`: The label vocabulary is not a map";

    let error = run_with_options(dir.path(), Command::Labels, &options).unwrap_err();
    assert!(error.starts_with(broken), "{error}");

    let error = run_with_options(
        dir.path(),
        Command::Add {
            parent: None,
            title: Some("Unlabelled".to_owned()),
            author: Some("john".to_owned()),
            body: None,
            labels: vec![],
        },
        &options,
    )
    .unwrap_err();
    assert!(error.starts_with(broken), "{error}");

    // `board` and `filed` do not depend on labels, so they succeed without a
    // valid vocabulary.
    for order in [None, Some("board"), Some("filed"), Some("filed:desc")] {
        run_with_options(
            dir.path(),
            Command::List {
                order: order.map(str::to_owned),
                under: None,
                status: None,
                labels: vec![],
                query: None,
            },
            &options,
        )
        .unwrap_or_else(|error| panic!("{order:?}: {error}"));
    }

    let error = run_with_options(
        dir.path(),
        Command::List {
            order: Some("due".to_owned()),
            under: None,
            status: None,
            labels: vec![],
            query: None,
        },
        &options,
    )
    .unwrap_err();
    assert!(error.starts_with(broken), "{error}");
}

/// A board where every ticket carries exactly one `type`.
fn typed() -> Options {
    let Value::Object(options) = json!({ "labels": {
        "type": { "description": "The type", "values": ["bug", "feature"], "min": 1, "max": 1 },
        "client": { "description": "The client.", "values": ["cli"] }
    } }) else {
        unreachable!("options are an object");
    };

    Options::read(&options).unwrap()
}

/// A ticket filed without a label the board requires is refused, naming the key
/// and the values to choose from, and nothing is written.
#[test]
fn adding_a_ticket_without_a_required_label_is_refused() {
    let dir = Utf8TempDir::new().unwrap();
    let add = |labels: &[&str]| {
        run_with_options(
            dir.path(),
            Command::Add {
                parent: None,
                title: Some("Header misaligned".to_owned()),
                author: Some("john".to_owned()),
                body: None,
                labels: labels.iter().map(|label| (*label).to_owned()).collect(),
            },
            &typed(),
        )
    };

    assert_eq!(
        add(&["client=cli"]).unwrap_err(),
        "`type` label missing: add one of type=bug, type=feature."
    );
    assert!(store::list(dir.path()).unwrap().is_empty());

    add(&["client=cli", "type=bug"]).unwrap();
    assert_eq!(store::list(dir.path()).unwrap().len(), 1);
}

/// Composing a ticket the board would refuse would throw away what the user
/// typed, so the labels are checked before the composer opens.
#[test]
fn the_labels_are_checked_before_the_composer_opens() {
    let dir = Utf8TempDir::new().unwrap();

    let error = compose_missing(
        dir.path(),
        &typed(),
        Command::Add {
            parent: None,
            title: None,
            author: None,
            body: None,
            labels: vec![],
        },
        &mut &b""[..],
        &mut Vec::new(),
    )
    .unwrap_err();

    assert_eq!(
        error,
        "`type` label missing: add one of type=bug, type=feature."
    );
}

/// Removing the required key is refused, and the ticket keeps the labels it
/// had.
#[test]
fn removing_a_required_label_is_refused() {
    let dir = Utf8TempDir::new().unwrap();
    run_with_options(
        dir.path(),
        Command::Add {
            parent: None,
            title: Some("Header misaligned".to_owned()),
            author: Some("john".to_owned()),
            body: None,
            labels: vec!["type=bug".to_owned()],
        },
        &typed(),
    )
    .unwrap();
    let id = store::list(dir.path()).unwrap()[0].id;

    let error = run_with_options(
        dir.path(),
        label_on(&[id], LabelVerb::Rm {
            labels: owned(&["type"]),
        }),
        &typed(),
    )
    .unwrap_err();

    assert_eq!(
        error,
        "`type` label missing: add one of type=bug, type=feature."
    );
    let ticket = store::list(dir.path()).unwrap().remove(0).ticket.unwrap();
    assert_eq!(ticket.metadata.labels.to_tokens(), ["type=bug"]);
}

/// An issue imported for the first time needs the labels the board requires,
/// and is refused before anything is fetched from GitHub.
#[test]
fn importing_a_new_issue_without_required_labels_fetches_nothing() {
    let dir = Utf8TempDir::new().unwrap();

    let error = import_all(
        dir.path(),
        &Formatting::default(),
        &typed(),
        &[123],
        "dcdpr/jp",
        &[],
    )
    .unwrap_err();

    assert_eq!(
        error,
        "`type` label missing: add one of type=bug, type=feature."
    );
}

/// A board whose `rfd` key takes any value, held to one ticket per value, and
/// whose `focus` sits on one ticket.
fn unique_board() -> Options {
    let Value::Object(options) = json!({ "labels": {
        "rfd": { "description": "The RFD it tracks.", "values": [], "unique": "key-value" },
        "focus": { "description": "Being worked on now.", "unique": "key" }
    } }) else {
        unreachable!("options are an object");
    };

    Options::read(&options).unwrap()
}

/// File a ticket on [`unique_board`].
fn add_unique(dir: &Utf8TempDir, title: &str, labels: &[&str]) -> Result<Output, String> {
    run_with_options(
        dir.path(),
        Command::Add {
            parent: None,
            title: Some(title.to_owned()),
            author: Some("john".to_owned()),
            body: None,
            labels: labels.iter().map(|label| (*label).to_owned()).collect(),
        },
        &unique_board(),
    )
}

/// A label the board lets one ticket carry is refused on a second one, naming
/// the ticket that holds it; a key taking any value takes a fresh one.
#[test]
fn adding_a_label_another_ticket_holds_is_refused() {
    let dir = Utf8TempDir::new().unwrap();
    add_unique(&dir, "Tracks 116", &["rfd=116"]).unwrap();
    let holder = store::list(dir.path()).unwrap()[0].id;

    assert_eq!(
        add_unique(&dir, "Also 116", &["rfd=116"]).unwrap_err(),
        format!(
            "`rfd=116` is already on {holder}, and the board lets one ticket carry each `rfd` \
             value."
        )
    );

    add_unique(&dir, "Tracks 117", &["rfd=117"]).unwrap();
    assert_eq!(store::list(dir.path()).unwrap().len(), 2);
}

/// A label another ticket holds is refused before the composer opens, so it
/// costs the user nothing they typed.
#[test]
fn a_taken_label_is_refused_before_the_composer_opens() {
    let dir = Utf8TempDir::new().unwrap();
    add_unique(&dir, "Tracks 116", &["rfd=116"]).unwrap();
    let holder = store::list(dir.path()).unwrap()[0].id;
    let mut sent = Vec::new();

    let error = compose_missing(
        dir.path(),
        &unique_board(),
        Command::Add {
            parent: None,
            title: None,
            author: None,
            body: None,
            labels: vec!["rfd=116".to_owned()],
        },
        &mut &b""[..],
        &mut sent,
    )
    .unwrap_err();

    assert_eq!(
        error,
        format!(
            "`rfd=116` is already on {holder}, and the board lets one ticket carry each `rfd` \
             value."
        )
    );
    assert!(sent.is_empty(), "the composer was asked for");
}

/// Adding what another ticket holds is refused too, and a ticket keeps a unique
/// label it already carries.
#[test]
fn relabelling_onto_a_label_another_ticket_holds_is_refused() {
    let dir = Utf8TempDir::new().unwrap();
    add_unique(&dir, "Focused", &["focus"]).unwrap();
    add_unique(&dir, "Waiting", &[]).unwrap();
    let [focused, waiting] = store::list(dir.path())
        .unwrap()
        .iter()
        .map(|entry| entry.id)
        .collect::<Vec<_>>()[..]
    else {
        panic!("expected two tickets");
    };
    let add = |id, labels: &[&str]| {
        run_with_options(
            dir.path(),
            label_on(&[id], LabelVerb::Add {
                labels: owned(labels),
            }),
            &unique_board(),
        )
    };

    assert_eq!(
        add(waiting, &["focus"]).unwrap_err(),
        format!("`focus` is already on {focused}, and the board lets one ticket carry it.")
    );
    add(focused, &["rfd=116"]).unwrap();
}

/// Two tickets labelled together can't both take a label the board lets one
/// ticket carry, though neither carries it yet.
#[test]
fn labelling_two_tickets_with_one_unique_label_is_refused() {
    let dir = Utf8TempDir::new().unwrap();
    add_unique(&dir, "First", &[]).unwrap();
    add_unique(&dir, "Second", &[]).unwrap();
    let [first, second] = store::list(dir.path())
        .unwrap()
        .iter()
        .map(|entry| entry.id)
        .collect::<Vec<_>>()[..]
    else {
        panic!("expected two tickets");
    };

    let error = run_with_options(
        dir.path(),
        label_on(&[first, second], LabelVerb::Add {
            labels: owned(&["rfd=116"]),
        }),
        &unique_board(),
    )
    .unwrap_err();

    assert_eq!(
        error,
        format!(
            "{first}: `rfd=116` would also go on {second}, and the board lets one ticket carry \
             each `rfd` value."
        )
    );
    assert_eq!(labels_of(&dir, first), [] as [String; 0]);
}

fn dated_board() -> Options {
    let Value::Object(options) = json!({ "labels": {
        "due": { "description": "When the work is wanted.", "values": [], "max": 1, "type": "date" }
    } }) else {
        unreachable!("options are an object");
    };

    Options::read(&options).unwrap()
}

fn add_dated(dir: &Utf8TempDir, title: &str, labels: &[&str]) -> Result<TicketId, String> {
    run_with_options(
        dir.path(),
        Command::Add {
            parent: None,
            title: Some(title.to_owned()),
            author: Some("john".to_owned()),
            body: None,
            labels: labels.iter().map(|label| (*label).to_owned()).collect(),
        },
        &dated_board(),
    )?;

    Ok(store::list(dir.path())
        .unwrap()
        .into_iter()
        .find(|entry| entry.ticket.as_ref().is_ok_and(|t| t.title == title))
        .expect("the ticket that was just filed")
        .id)
}

#[test]
fn a_label_that_is_not_of_its_key_s_type_is_refused() {
    let dir = Utf8TempDir::new().unwrap();

    let error = add_dated(&dir, "Ship it", &["due=1w"]).unwrap_err();

    assert_eq!(error, "`due=1w` is not a date, written YYYY-MM-DD.");
    assert!(store::list(dir.path()).unwrap().is_empty());
}

#[test]
fn listing_narrows_on_a_date_comparison() {
    let dir = Utf8TempDir::new().unwrap();
    let early = add_dated(&dir, "Early", &["due=2026-11-20"]).unwrap();
    let late = add_dated(&dir, "Late", &["due=2026-12-20"]).unwrap();
    add_dated(&dir, "Undated", &[]).unwrap();
    let listing = |label: &str| {
        run_with_options(
            dir.path(),
            Command::List {
                order: None,
                under: None,
                status: None,
                labels: vec![label.to_owned()],
                query: None,
            },
            &dated_board(),
        )
        .unwrap()
        .text
    };

    let early_on = filed_on(dir.path(), early);
    let late_on = filed_on(dir.path(), late);
    assert_eq!(
        listing("due<2026-12-01"),
        format!("{early} Todo         {early_on} Early [due=2026-11-20]\n")
    );
    assert_eq!(
        listing("due>=2026-11-21"),
        format!("{late} Todo         {late_on} Late [due=2026-12-20]\n")
    );
}

#[test]
fn listing_refuses_a_comparison_with_something_other_than_a_date() {
    let dir = Utf8TempDir::new().unwrap();

    let error = run_with_options(
        dir.path(),
        Command::List {
            order: None,
            under: None,
            status: None,
            labels: vec!["due<friday".to_owned()],
            query: None,
        },
        &dated_board(),
    )
    .unwrap_err();

    assert_eq!(
        error,
        "label value 'friday' is not a date written YYYY-MM-DD, the only kind of value `<`, `<=`, \
         `>`, and `>=` compare"
    );
}

#[test]
fn the_label_listing_names_a_key_s_type() {
    let dir = Utf8TempDir::new().unwrap();

    let out = run_with_options(dir.path(), Command::Labels, &dated_board()).unwrap();

    assert_eq!(
        out.text,
        "due  When the work is wanted. (at most one label per ticket)\n  due=<a date, written \
         YYYY-MM-DD>\n\n"
    );
}

/// `jp ticket labels` shows a key taking any value, and which keys one ticket
/// holds on its own.
#[test]
fn the_label_listing_names_open_and_unique_keys() {
    let dir = Utf8TempDir::new().unwrap();

    let out = run_with_options(dir.path(), Command::Labels, &unique_board()).unwrap();

    assert_eq!(
        out.text,
        "focus  Being worked on now. (on one ticket only)\n\nrfd  The RFD it tracks. (each value \
         on one ticket only)\n  rfd=<any value>\n\n"
    );
}

/// `jp ticket labels` says how many of a bounded key a ticket carries.
#[test]
fn the_label_listing_names_each_bound() {
    let dir = Utf8TempDir::new().unwrap();

    let out = run_with_options(dir.path(), Command::Labels, &typed()).unwrap();

    assert_eq!(
        out.text,
        "client  The client.\n  client=cli\n\ntype  The type (exactly one label per ticket)\n  \
         type=bug\n  type=feature\n\n"
    );
}

/// An unreadable ticket is a warning, not mixed into stdout where it would
/// corrupt `jp -F json`.
#[test]
fn unreadable_tickets_are_warned_about_separately() {
    let dir = Utf8TempDir::new().unwrap();
    run_command(&dir, Command::Add {
        parent: None,
        title: Some("Readable".to_owned()),
        author: Some("john".to_owned()),
        body: None,
        labels: vec![],
    })
    .unwrap();
    std::fs::write(dir.path().join("zzzzzzz-mangled.md"), "no heading here\n").unwrap();

    let listed = run_json(&dir, Command::List {
        order: None,
        under: None,
        status: None,
        labels: vec![],
        query: None,
    })
    .unwrap();

    let rows: Vec<serde_json::Value> = serde_json::from_str(&listed.text).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(listed.warnings.len(), 1);
    assert!(listed.warnings[0].contains("zzzzzzz-mangled.md"));
}

/// `jp -F json` reaches the plugin as the output format, and the listing is one
/// JSON value the host prints as a record of its own.
#[test]
fn a_json_output_format_prints_the_listing_as_json() {
    let root = Utf8TempDir::new().unwrap();
    let mut message = init_message(jp_plugin::PROTOCOL_VERSION, root.path(), &["list"]);
    message.output_format = OutputFormat::Json;

    let messages = exchange(&HostToPlugin::Init(Box::new(message)));

    let prints: Vec<&PrintMessage> = messages
        .iter()
        .filter_map(|message| match message {
            PluginToHost::Print(print) => Some(print),
            _ => None,
        })
        .collect();
    let [print] = prints[..] else {
        panic!("expected one print: {messages:?}");
    };
    assert_eq!(print.format, "json");
    assert_eq!(print.text, "[]\n");
}

/// A warning names something to check now, so it is printed on stderr rather
/// than logged, where only `-v` would show it.
#[test]
fn warnings_are_printed_on_stderr() {
    let root = Utf8TempDir::new().unwrap();
    let dir = root.path().join("docs/ticket");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("zzzzzzz-mangled.md"), "no heading here\n").unwrap();

    let messages = exchange(&init(root.path(), &["list"]));

    let stderr: Vec<&str> = messages
        .iter()
        .filter_map(|message| match message {
            PluginToHost::Print(print) if print.channel == "chrome" => Some(print.text.as_str()),
            _ => None,
        })
        .collect();
    let [warning] = stderr[..] else {
        panic!("expected one warning: {messages:?}");
    };
    assert!(warning.starts_with("Warning: "), "{warning}");
    assert!(warning.contains("zzzzzzz-mangled.md"), "{warning}");
    assert!(
        !messages
            .iter()
            .any(|message| matches!(message, PluginToHost::Log(_))),
        "{messages:?}"
    );
}

/// Write a ticket under `02wt0kx` at `status`, whose description is a checklist
/// of three items, the first one checked.
fn write_checklist_ticket(dir: &Utf8Path, status: Status) -> TicketId {
    let id = write_ticket(dir, "02wt0kx", "Exercise recorded tool rounds", status);
    store::edit(
        dir,
        &Formatting::default(),
        id,
        None,
        Some("- [x] Keep tools declared\n- [ ] Cover a second call\n- [ ] Cover parallel calls"),
    )
    .unwrap();

    id
}

#[test]
fn edit_takes_items_to_check_and_uncheck() {
    let args = parse(&[
        "edit",
        "T-02wt0kx",
        "--check",
        "second call",
        "--check",
        "parallel",
        "--uncheck",
        "declared",
    ])
    .unwrap();

    match args.command {
        Command::Edit { check, uncheck, .. } => {
            assert_eq!(check, ["second call", "parallel"]);
            assert_eq!(uncheck, ["declared"]);
        }
        other => panic!("expected edit, got {other:?}"),
    }
}

/// A new description and items to check in the old one ask two different things
/// of the same text.
#[test]
fn edit_refuses_a_body_and_items_to_check_together() {
    let error = parse(&["edit", "T-02wt0kx", "--body", "New.", "--check", "x"]).unwrap_err();

    assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
}

#[test]
fn edit_checks_items_and_reports_the_checklist() {
    let dir = Utf8TempDir::new().unwrap();
    let id = write_checklist_ticket(dir.path(), Status::Todo);
    let path = dir.path().join("02wt0kx-slug.md");

    let edited = run_command(&dir, Command::Edit {
        id: Some(id),
        title: None,
        body: None,
        status: None,
        labels: vec![],
        parent: None,
        check: owned(&["second call", "declared"]),
        uncheck: vec![],
    })
    .unwrap();

    assert_eq!(
        edited.text,
        format!(
            "Edited {path}\nChecked: Cover a second call\nAlready checked: Keep tools \
             declared\nChecklist: 2 of 3 checked\n"
        )
    );
    let ticket = ticket::parse::document(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        ticket.description,
        "- [x] Keep tools declared\n- [x] Cover a second call\n- [ ] Cover parallel calls"
    );
}

/// A name matching no item is refused before anything is written, the status
/// included.
#[test]
fn edit_refuses_an_unknown_item_before_changing_anything() {
    let dir = Utf8TempDir::new().unwrap();
    let id = write_checklist_ticket(dir.path(), Status::Todo);
    let path = dir.path().join("02wt0kx-slug.md");
    let before = std::fs::read_to_string(&path).unwrap();

    let error = run_command(&dir, Command::Edit {
        id: Some(id),
        title: None,
        body: None,
        status: Some(Status::Done),
        labels: vec![],
        parent: None,
        check: owned(&["reasoning"]),
        uncheck: vec![],
    })
    .unwrap_err();

    assert_eq!(
        error,
        "No checklist item contains `reasoning`.\nThe checklist items are:\n- [x] Keep tools \
         declared\n- [ ] Cover a second call\n- [ ] Cover parallel calls"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
}

/// Closing isn't refused, but the items left unchecked are named, by `close`
/// and by `status` alike.
#[test]
fn closing_with_unchecked_items_warns() {
    let dir = Utf8TempDir::new().unwrap();
    let id = write_checklist_ticket(dir.path(), Status::Todo);
    let warning = "closed with 2 of 3 checklist items unchecked: \"Cover a second call\", \"Cover \
                   parallel calls\". Check the ones that are done, and remove the rest with a \
                   comment saying why.";

    let closed = run_command(&dir, Command::Close { id: Some(id) }).unwrap();
    assert_eq!(closed.warnings, [warning]);

    let again = run_command(&dir, Command::Status {
        id,
        status: Status::Done,
        before: None,
        after: None,
    })
    .unwrap();
    assert_eq!(again.warnings, [warning]);

    let reopened = run_command(&dir, Command::Status {
        id,
        status: Status::Todo,
        before: None,
        after: None,
    })
    .unwrap();
    assert!(reopened.warnings.is_empty(), "{:?}", reopened.warnings);
}

/// `edit --status done` judges the checklist the edit leaves, so checking the
/// last items while closing says nothing more.
#[test]
fn edit_closing_with_the_last_items_checked_does_not_warn() {
    let dir = Utf8TempDir::new().unwrap();
    let id = write_checklist_ticket(dir.path(), Status::Todo);

    let edit = |check: &[&str]| {
        run_command(&dir, Command::Edit {
            id: Some(id),
            title: None,
            body: None,
            status: Some(Status::Done),
            labels: vec![],
            parent: None,
            check: owned(check),
            uncheck: vec![],
        })
        .unwrap()
    };

    assert_eq!(edit(&["second"]).warnings.len(), 1);
    assert_eq!(edit(&["parallel"]).warnings, [] as [String; 0]);
}

#[test]
fn show_list_and_board_count_the_checklist() {
    let dir = Utf8TempDir::new().unwrap();
    let id = write_checklist_ticket(dir.path(), Status::Todo);
    let path = dir.path().join("02wt0kx-slug.md");

    let shown = run_command(&dir, Command::Show { id: Some(id) }).unwrap();
    assert_eq!(
        shown.text,
        format!(
            "# T-02wt0kx: Exercise recorded tool rounds\n\n- **Path**: {path}\n- **Status**: \
             Todo\n- **Checklist**: 1 of 3 checked\n\n- [x] Keep tools declared\n- [ ] Cover a \
             second call\n- [ ] Cover parallel calls\n"
        )
    );

    let listed = run_command(&dir, Command::List {
        order: None,
        status: None,
        labels: vec![],
        query: None,
        under: None,
    })
    .unwrap();
    assert_eq!(
        listed.text,
        "T-02wt0kx Todo         2026-08-05 Exercise recorded tool rounds (1 of 3 checked)\n"
    );

    let board = run_command(&dir, Command::Board {
        statuses: vec![],
        limit: None,
    })
    .unwrap();
    assert_eq!(
        board.text,
        "Todo (1)\nT-02wt0kx 2026-08-05 Exercise recorded tool rounds (1 of 3 checked)\n\nIn \
         Progress (0)\n\nDone (0)\n"
    );
}

#[test]
fn list_json_counts_the_checklist() {
    let dir = Utf8TempDir::new().unwrap();
    write_checklist_ticket(dir.path(), Status::Todo);
    write_ticket(dir.path(), "02wt0kz", "No checklist", Status::Todo);

    let out = run_json(&dir, Command::List {
        order: None,
        status: None,
        labels: vec![],
        query: None,
        under: None,
    })
    .unwrap();

    let rows: serde_json::Value = serde_json::from_str(&out.text).unwrap();
    assert_eq!(rows[0]["checklist"], json!({ "checked": 1, "count": 3 }));
    assert!(rows[1].get("checklist").is_none(), "{}", rows[1]);
}
