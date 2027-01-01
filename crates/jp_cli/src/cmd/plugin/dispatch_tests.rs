#![cfg_attr(
    unix,
    expect(
        clippy::unused_async_trait_impl,
        reason = "test doubles implement async traits synchronously"
    )
)]

#[cfg(unix)]
use std::task::Poll;

use camino_tempfile::{Utf8TempDir, tempdir};
#[cfg(unix)]
use chrono::Utc;
#[cfg(unix)]
use futures::{StreamExt as _, executor::block_on, stream};
use inquire::InquireError;
use jp_clock::ManualClock;
#[cfg(unix)]
use jp_config::model::id::{ModelIdConfig, Name, ProviderId};
use jp_config::{
    PartialAppConfig,
    assignment::{AssignKeyValue as _, KvAssignment},
    plugins::command::{CommandPluginConfig, RunPolicy},
    types::map::MergeableMap,
};
#[cfg(unix)]
use jp_conversation::ConversationEvent;
use jp_conversation::{Conversation, ConversationId, event::ChatResponse};
use jp_editor::MockEditorBackend;
use jp_inquire::InlineOption;
use jp_llm::turn_summary::{GeneratedTurnSummary, transcripts};
#[cfg(unix)]
use jp_llm::{
    DynProvider, Error as LlmError, EventStream, Provider, error::StreamError, event::Event,
    model::ModelDetails, provider::mock::MockProvider, query::ChatQuery,
};
#[cfg(unix)]
use jp_plugin::registry::ApprovedPlugin;
use jp_plugin::{
    message::{ExitMessage, InterruptRequest, ReadEventsRequest, ReadyMessage, RootRequest},
    registry::{PluginKind, RegistryPlugin},
};
use jp_storage::backend::{FsStorageBackend, PersistBackend as _};
use jp_test::env_var::EnvVarGuard;
use relative_path::RelativePathBuf;
use serde_json::json;
use serial_test::serial;
#[cfg(unix)]
use tokio::sync::Barrier;
use tokio::sync::{Notify, oneshot};

use super::*;
use crate::{
    Globals, cmd::plugin::roots::tests::test_support::Checkouts, editor::tests::CUT_MARKER,
    shutdown::until_shutdown, tests::test_support::make_id,
};
#[cfg(unix)]
use crate::{ctx::tests::test_support::FixedProvider, signals::tests::test_support::test_router};

/// Placeholder root key for direct handler tests that already pass a workspace.
const ROOT_KEY: &str = "3fa9c1d27b604e18";

/// A workspace no request in these tests reaches into, so it needs no storage.
fn bare_workspace() -> Workspace {
    Workspace::in_memory("/tmp/jp-test-plugin")
}

/// How a conversation is spelled on the wire, matching `list_conversations`.
fn wire_id(id: ConversationId) -> String {
    id.to_string()
}

/// A composer with `editor` configured, and a terminal behind it when
/// `interactive` says so.
fn editing_composer(editor: Option<MockEditorBackend>, interactive: bool) -> Composer {
    Composer {
        printer: Arc::new(Printer::sink()),
        prompts: Arc::new(TerminalPromptBackend),
        editor: editor.map(|editor| Arc::new(editor) as Arc<dyn EditorBackend>),
        edit_mode: ReplyEditMode::default(),
        interactive,
    }
}

fn edit_request(path: impl Into<Utf8PathBuf>) -> EditFilesRequest {
    EditFilesRequest {
        id: Some("1".to_owned()),
        paths: vec![path.into()],
    }
}

/// A file under the temporary directory, which is absolute on every platform.
fn absolute(name: &str) -> Utf8PathBuf {
    Utf8PathBuf::try_from(std::env::temp_dir())
        .unwrap()
        .join(name)
}

fn edit_refused(message: &str) -> HostToPlugin {
    HostToPlugin::Error(ErrorResponse {
        id: Some("1".to_owned()),
        request: Some("edit_files".to_owned()),
        message: message.to_owned(),
    })
}

/// Mock prompt backend whose `inline_reply` blocks until the test sends a
/// [`ReplyOutcome`].
struct HeldReply {
    outcomes: Mutex<std::sync::mpsc::Receiver<ReplyOutcome>>,
    opened: Arc<Notify>,
}

impl HeldReply {
    fn new(outcomes: std::sync::mpsc::Receiver<ReplyOutcome>) -> Self {
        Self {
            outcomes: Mutex::new(outcomes),
            opened: Arc::new(Notify::new()),
        }
    }
}

impl PromptBackend for HeldReply {
    fn inline_select(
        &self,
        message: &str,
        _options: Vec<InlineOption>,
        _default: Option<char>,
        _writer: &mut dyn Write,
    ) -> Result<char, InquireError> {
        panic!("unexpected prompt: {message}")
    }

    fn inline_reply(
        &self,
        _message: &str,
        _initial_text: &str,
        _edit_mode: ReplyEditMode,
        _editor_escape: bool,
        _help: Option<&str>,
        _output: Box<dyn Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        self.opened.notify_one();
        self.outcomes
            .lock()
            .unwrap()
            .recv()
            .map_err(|_| InquireError::OperationCanceled)
    }

    fn select(
        &self,
        message: &str,
        _options: Vec<String>,
        _default: Option<usize>,
        _writer: &mut dyn Write,
    ) -> Result<usize, InquireError> {
        panic!("unexpected prompt: {message}")
    }

    fn password(&self, message: &str, _writer: &mut dyn Write) -> Result<String, InquireError> {
        panic!("unexpected prompt: {message}")
    }
}

fn composer_asking(prompts: Arc<HeldReply>) -> Composer {
    Composer {
        printer: Arc::new(Printer::sink()),
        prompts,
        editor: None,
        edit_mode: ReplyEditMode::default(),
        interactive: true,
    }
}

fn reply_request() -> ComposeRequest {
    ComposeRequest {
        id: Some("1".to_owned()),
        message: "Reply".to_owned(),
        mode: ComposeMode::Buffer { initial_text: None },
        help: None,
    }
}

#[tokio::test]
async fn a_compose_request_is_answered_with_what_the_user_submits() {
    let (submit, outcomes) = std::sync::mpsc::channel();
    let prompts = Arc::new(HeldReply::new(outcomes));
    let composer = composer_asking(Arc::clone(&prompts));

    tokio::spawn(async move {
        prompts.opened.notified().await;
        submit
            .send(ReplyOutcome::Submit("hello".to_owned()))
            .unwrap();
    });

    let response = tokio::time::timeout(
        Duration::from_secs(5),
        compose(&composer, reply_request(), &CancellationToken::new()),
    )
    .await
    .expect("the prompt was answered");

    assert_eq!(
        response,
        Some(ComposeResponse {
            id: Some("1".to_owned()),
            text: Some("hello".to_owned()),
            values: vec![],
        })
    );
}

#[tokio::test]
async fn a_shutdown_request_ends_the_wait_for_a_compose_prompt_left_open() {
    let (submit, outcomes) = std::sync::mpsc::channel();
    let prompts = Arc::new(HeldReply::new(outcomes));
    let composer = composer_asking(Arc::clone(&prompts));

    let shutdown = CancellationToken::new();
    {
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            prompts.opened.notified().await;
            shutdown.cancel();
        });
    }

    let response = tokio::time::timeout(
        Duration::from_secs(5),
        compose(&composer, reply_request(), &shutdown),
    )
    .await
    .expect("the wait ended at the shutdown request");

    assert_eq!(response, None);

    submit.send(ReplyOutcome::Cancelled).unwrap();
}

#[test]
fn edit_files_answers_once_the_editor_exits() {
    let composer = editing_composer(Some(MockEditorBackend::always("")), true);

    assert_eq!(
        composer.edit_files(&edit_request(absolute("02wt0kx-slug.md"))),
        HostToPlugin::Edited(EditedResponse {
            id: Some("1".to_owned()),
            saved: true,
        })
    );
}

/// An editor nobody can close would block the plugin forever.
#[test]
fn edit_files_is_refused_without_a_terminal() {
    let composer = editing_composer(Some(MockEditorBackend::always("")), false);

    assert_eq!(
        composer.edit_files(&edit_request(absolute("02wt0kx-slug.md"))),
        edit_refused("there is no terminal to open an editor on")
    );
}

#[test]
fn edit_files_is_refused_without_an_editor() {
    let composer = editing_composer(None, true);

    assert_eq!(
        composer.edit_files(&edit_request(absolute("02wt0kx-slug.md"))),
        edit_refused(
            "no editor is configured: set `editor.cmd`, or one of the `JP_EDITOR`, `VISUAL`, or \
             `EDITOR` variables"
        )
    );
}

/// The editor starts in the host's directory, which need not be the plugin's.
#[test]
fn edit_files_refuses_a_relative_path() {
    let composer = editing_composer(Some(MockEditorBackend::always("")), true);

    assert_eq!(
        composer.edit_files(&edit_request("docs/ticket/02wt0kx-slug.md")),
        edit_refused("`docs/ticket/02wt0kx-slug.md` is not an absolute path")
    );
}

#[test]
fn edit_files_reports_an_editor_that_fails_to_start() {
    let composer = editing_composer(Some(MockEditorBackend::failing()), true);

    assert_eq!(
        composer.edit_files(&edit_request(absolute("02wt0kx-slug.md"))),
        edit_refused("failed to run the editor: failed to spawn editor: mock editor failure")
    );
}

/// The turn is told to stop whether or not anything is listening to logs.
///
/// A run whose `--log-file` names a directory that does not exist installs no
/// tracing subscriber at all, and a `tracing` field expression does not run
/// when its callsite is disabled.
/// These tests install no subscriber either, so a delivery written inside the
/// macro is never made.
#[test]
fn an_interrupt_is_issued_without_a_tracing_subscriber() {
    let turns = RunningTurns::default();

    let id = make_id(1_700_000_000);
    let mut interrupted = turns.register(id);

    // Fire-and-forget, so nothing waits on an answer: queueing it is all the
    // request does.
    assert!(handle_interrupt(InterruptRequest::stop(wire_id(id)), &turns).is_none());

    assert_eq!(
        interrupted.try_next(),
        Some(InterruptAction::Stop),
        "the turn was never told to stop"
    );
}

/// An interrupt naming something that is not a conversation id is the plugin's
/// bug, and must not be mistaken for a turn that already finished.
#[tokio::test]
async fn an_unparseable_interrupt_reaches_no_handler() {
    let turns = RunningTurns::default();

    let mut interrupted = turns.register(make_id(1_700_000_000));

    let answer = handle_interrupt(
        InterruptRequest::stop("not-an-id".to_owned()).with_id("req-1".to_owned()),
        &turns,
    )
    .expect("a request with an id is answered")
    .await;

    assert_eq!(
        interrupted.try_next(),
        None,
        "a malformed id must not stop an unrelated turn"
    );
    assert!(
        matches!(answer, HostToPlugin::Error(ErrorResponse { ref message, .. }) if !message.contains("no turn is running")),
        "reported as the plugin's mistake, not as a finished turn: {answer:?}"
    );
}

/// A workspace holding one conversation already on disk.
///
/// The temp dir comes back so the caller keeps it alive; dropping it takes the
/// storage with it.
fn workspace_with_conversation() -> (Workspace, ConversationId, Utf8TempDir) {
    let (ws, id, _fs, tmp) = workspace_with_drafts();
    (ws, id, tmp)
}

/// The same, with user-local storage configured so drafts have somewhere to go.
fn workspace_with_drafts() -> (
    Workspace,
    ConversationId,
    Arc<FsStorageBackend>,
    Utf8TempDir,
) {
    let tmp = tempdir().unwrap();
    let fs = Arc::new(
        FsStorageBackend::new(&tmp.path().join(".jp"))
            .unwrap()
            .with_user_storage(&tmp.path().join("user"), None, "test-workspace")
            .unwrap(),
    );

    let id = ConversationId::try_from(
        chrono::DateTime::<chrono::Utc>::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
    )
    .unwrap();
    fs.write_test_conversation(&id, &Conversation::default());

    let mut workspace = Workspace::in_memory(tmp.path()).with_backend(fs.clone());
    workspace.load_conversation_index();

    (workspace, id, fs, tmp)
}

/// Unwrap a draft response, or say what came back instead.
fn draft(response: HostToPlugin) -> jp_plugin::message::DraftResponse {
    match response {
        HostToPlugin::Draft(draft) => draft,
        other => panic!("expected a draft response, got {other:?}"),
    }
}

/// Unwrap an events response, or say what came back instead.
fn events(response: HostToPlugin) -> jp_plugin::message::EventsResponse {
    match response {
        HostToPlugin::Events(events) => events,
        other => panic!("expected an events response, got {other:?}"),
    }
}

/// Every entry a plugin reads carries the `event_id` its stored form has.
///
/// This is the one user-visible consequence of stable event IDs: a plugin can
/// name an entry it read and have that name still mean the same entry later.
/// Asserted for every entry rather than the first, because only conversation
/// events reach the iteration views — a compaction is addressable here and
/// nowhere else.
#[test]
fn read_events_gives_a_plugin_each_entrys_id() {
    let (ws, id, _tmp) = workspace_with_conversation();
    let handle = ws.acquire_conversation(&id).unwrap();
    let stored_ids = ws.test_lock(handle).as_mut().update_events(|stream| {
        stream.start_turn("question");
        stream.add_compaction(jp_conversation::Compaction::new(0, 0));
        stream
            .to_parts()
            .unwrap()
            .1
            .iter()
            .map(|event| event["event_id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    });

    let read = events(handle_read_events(&ws, &wire_id(id), None));

    assert_eq!(read.conversation, wire_id(id));
    let read_ids: Vec<_> = read
        .data
        .iter()
        .map(|event| event["event_id"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(read_ids, stored_ids);
    assert!(read_ids.iter().all(|id| !id.is_empty()));
}

/// Decoding content for the plugin must not disturb the entry's identity.
#[test]
fn read_events_decodes_content_without_touching_the_id() {
    let (ws, id, _tmp) = workspace_with_conversation();
    let handle = ws.acquire_conversation(&id).unwrap();
    ws.test_lock(handle)
        .as_mut()
        .update_events(|stream| stream.start_turn("a question"));

    let read = events(handle_read_events(&ws, &wire_id(id), None));

    let request = read
        .data
        .iter()
        .find(|event| event["type"] == "chat_request")
        .expect("the turn's chat request");
    assert_eq!(request["content"], "a question");
    assert!(
        request["event_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
}

/// A conversation with no draft reads back empty rather than as an error: most
/// conversations never have one.
#[test]
fn an_absent_draft_reads_as_empty() {
    let (ws, id, fs, _tmp) = workspace_with_drafts();

    let read = draft(handle_read_draft(Some(&fs), &ws, &wire_id(id), None));

    assert_eq!(read.content, "");
    assert_eq!(read.revision, None);
    assert!(!read.conflict);
}

#[test]
fn a_written_draft_reads_back_with_its_revision() {
    let (ws, id, fs, _tmp) = workspace_with_drafts();

    let written = draft(handle_write_draft(Some(&fs), &ws, WriteDraftRequest {
        id: Some("w1".to_owned()),
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: "half a thought".to_owned(),
        revision: None,
    }));

    assert_eq!(written.id.as_deref(), Some("w1"));
    assert_eq!(written.content, "half a thought");
    assert!(!written.conflict);

    let read = draft(handle_read_draft(Some(&fs), &ws, &wire_id(id), None));

    assert_eq!(read.content, "half a thought");
    assert_eq!(
        read.revision, written.revision,
        "the revision a write reports is the one a read gives back"
    );
}

/// The whole point of the revision: a write based on a version that has since
/// moved on is refused, and the caller is handed what it had not seen.
#[test]
fn a_write_against_a_stale_revision_is_refused() {
    let (ws, id, fs, _tmp) = workspace_with_drafts();

    let first = draft(handle_write_draft(Some(&fs), &ws, WriteDraftRequest {
        id: None,
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: "what the other writer typed".to_owned(),
        revision: None,
    }));

    // A second writer that started from no draft at all, and so never saw the
    // first write.
    let refused = draft(handle_write_draft(Some(&fs), &ws, WriteDraftRequest {
        id: Some("w2".to_owned()),
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: "what I typed".to_owned(),
        revision: None,
    }));

    assert!(refused.conflict);
    assert_eq!(refused.id.as_deref(), Some("w2"));
    assert_eq!(
        refused.content, "what the other writer typed",
        "the refusal carries the text on disk, not the text submitted"
    );
    assert_eq!(refused.revision, first.revision);

    // And nothing was overwritten.
    let read = draft(handle_read_draft(Some(&fs), &ws, &wire_id(id), None));
    assert_eq!(read.content, "what the other writer typed");
}

/// An empty write removes the draft rather than leaving a blank file, which the
/// CLI would otherwise seed an editor from and treat as a recovery copy.
#[test]
fn an_empty_write_removes_the_draft() {
    let (ws, id, fs, _tmp) = workspace_with_drafts();

    let written = draft(handle_write_draft(Some(&fs), &ws, WriteDraftRequest {
        id: None,
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: "to be discarded".to_owned(),
        revision: None,
    }));

    let cleared = draft(handle_write_draft(Some(&fs), &ws, WriteDraftRequest {
        id: None,
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: String::new(),
        revision: written.revision,
    }));

    assert_eq!(cleared.content, "");
    assert_eq!(cleared.revision, None);
    assert!(!cleared.conflict);

    let path = draft_path(Some(&fs), &ws, &id, false);
    assert!(
        path.is_none_or(|path| !path.exists()),
        "the draft file is gone, not blank"
    );
}

/// Without user-local storage there is nowhere a draft may live, and saying so
/// beats writing it into the workspace where a teammate would see it.
#[test]
fn writing_a_draft_without_user_local_storage_fails() {
    let (ws, id, _tmp) = workspace_with_conversation();

    let response = handle_write_draft(None, &ws, WriteDraftRequest {
        id: Some("w3".to_owned()),
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: "nowhere to go".to_owned(),
        revision: None,
    });

    match response {
        HostToPlugin::Error(error) => {
            assert_eq!(error.request.as_deref(), Some("write_draft"));
            assert!(error.message.contains("user-local storage"), "{error:?}");
        }
        other => panic!("expected an error, got {other:?}"),
    }
}

/// A conversation that has been archived is no longer somewhere a draft can go:
/// `jp query` never looks beside the archive, and unarchiving deletes whatever
/// occupies the live path.
#[test]
fn writing_a_draft_for_an_archived_conversation_fails() {
    let (mut ws, id, fs, _tmp) = workspace_with_drafts();

    handle_archive(&mut ws, None, &wire_id(id), None);

    let response = handle_write_draft(Some(&fs), &ws, WriteDraftRequest {
        id: Some("w4".to_owned()),
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: "typed against a stale list".to_owned(),
        revision: None,
    });

    match response {
        HostToPlugin::Error(error) => {
            assert_eq!(error.request.as_deref(), Some("write_draft"));
            assert!(error.message.contains("does not exist"), "{error:?}");
        }
        other => panic!("expected an error, got {other:?}"),
    }

    assert!(
        !fs.build_conversation_dir(&id, None, true).exists(),
        "no live directory is left beside the archived one"
    );
}

/// The answer is the query text, while the revision covers the stored file: a
/// draft composed in an editor keeps its configuration and history sections on
/// disk, and neither reaches the plugin.
#[test]
fn a_stored_draft_reads_back_as_its_query_text() {
    let (ws, id, fs, _tmp) = workspace_with_drafts();
    let path = draft_path(Some(&fs), &ws, &id, true).unwrap();

    // The shape `jp q --edit` leaves on disk, built from the real marker so the
    // fixture cannot drift from the parser.
    let document = format!(
        "half a thought\n\n{CUT_MARKER}\n\n# Active \
         Configuration\n\n```toml\n[assistant.model]\nid = \"anthropic/claude\"\n```\n"
    );

    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &document).unwrap();

    let read = draft(handle_read_draft(Some(&fs), &ws, &wire_id(id), None));
    assert_eq!(
        read.content, "half a thought",
        "the configuration section stays on disk"
    );

    let written = draft(handle_write_draft(Some(&fs), &ws, WriteDraftRequest {
        id: None,
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: "half a thought, finished".to_owned(),
        revision: read.revision,
    }));

    assert!(
        !written.conflict,
        "the revision covers the bytes the answer left out, and a write based on it is still \
         accepted"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "half a thought, finished"
    );
}

/// The conversation index is a snapshot from startup, so a host that stays up
/// while another process archives a conversation has to ask the store before
/// writing a draft nothing would read.
#[test]
fn writing_a_draft_for_a_conversation_archived_elsewhere_fails() {
    let (ws, id, fs, _tmp) = workspace_with_drafts();

    // Another process archives it, leaving this host's index stale.
    fs.archive(&id).unwrap();
    assert!(
        ws.acquire_conversation(&id).is_ok(),
        "the host still believes the conversation is live, which is the point"
    );

    let response = handle_write_draft(Some(&fs), &ws, WriteDraftRequest {
        id: Some("w5".to_owned()),
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: "typed against a stale list".to_owned(),
        revision: None,
    });

    match response {
        HostToPlugin::Error(error) => {
            assert_eq!(error.request.as_deref(), Some("write_draft"));
            assert!(error.message.contains("does not exist"), "{error:?}");
        }
        other => panic!("expected an error, got {other:?}"),
    }

    assert!(
        !fs.build_conversation_dir(&id, None, true).exists(),
        "no live directory is left beside the archived one"
    );
}

/// A draft the host cannot read is not an absent draft.
/// Reporting it as one would have a plugin compose from nothing, and then
/// overwrite text it never saw.
#[test]
fn an_unreadable_draft_is_reported_rather_than_read_as_empty() {
    let (ws, id, fs, _tmp) = workspace_with_drafts();
    let path = draft_path(Some(&fs), &ws, &id, true).unwrap();

    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, [0xff, 0xfe]).unwrap();

    match handle_read_draft(Some(&fs), &ws, &wire_id(id), Some("r5".to_owned())) {
        HostToPlugin::Error(error) => {
            assert_eq!(error.id.as_deref(), Some("r5"));
            assert_eq!(error.request.as_deref(), Some("read_draft"));
        }
        other => panic!("expected an error, got {other:?}"),
    }

    let response = handle_write_draft(Some(&fs), &ws, WriteDraftRequest {
        id: None,
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        content: "mine".to_owned(),
        revision: None,
    });

    match response {
        HostToPlugin::Error(error) => assert_eq!(error.request.as_deref(), Some("write_draft")),
        other => panic!("expected an error, got {other:?}"),
    }

    assert_eq!(
        std::fs::read(&path).unwrap(),
        [0xff, 0xfe],
        "the bytes the host could not read are still there"
    );
}

#[test]
fn set_title_names_a_conversation() {
    let (mut ws, id, _tmp) = workspace_with_conversation();

    let response = handle_set_title(&mut ws, None, SetTitleRequest {
        id: Some("r1".to_owned()),
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        title: Some("  Tool call header misaligns  ".to_owned()),
    });

    assert_eq!(
        response,
        HostToPlugin::Done(DoneResponse {
            id: Some("r1".to_owned())
        })
    );

    let handle = ws.acquire_conversation(&id).unwrap();
    assert_eq!(
        ws.metadata(&handle).unwrap().title.as_deref(),
        Some("Tool call header misaligns"),
        "the title is stored trimmed"
    );
}

/// A blank title clears the name rather than storing an empty one, which leaves
/// the conversation eligible for a generated title again.
#[test]
fn a_blank_set_title_clears_the_name() {
    let (mut ws, id, _tmp) = workspace_with_conversation();

    handle_set_title(&mut ws, None, SetTitleRequest {
        id: None,
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        title: Some("Named".to_owned()),
    });

    handle_set_title(&mut ws, None, SetTitleRequest {
        id: None,
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        title: Some("   ".to_owned()),
    });

    let handle = ws.acquire_conversation(&id).unwrap();
    assert_eq!(ws.metadata(&handle).unwrap().title, None);
}

#[test]
fn archiving_takes_a_conversation_out_of_the_index() {
    let (mut ws, id, _tmp) = workspace_with_conversation();

    let response = handle_archive(&mut ws, None, &wire_id(id), Some("r2".to_owned()));

    assert_eq!(
        response,
        HostToPlugin::Done(DoneResponse {
            id: Some("r2".to_owned())
        })
    );
    assert!(
        ws.acquire_conversation(&id).is_err(),
        "an archived conversation is no longer in the index"
    );
}

/// A store that will not take the write answers `error`, not `done`.
///
/// The write happens under a lock, and a persist failure has no other way to
/// reach the plugin: nothing about the conversation on disk says the title
/// changed, so `done` would be the only thing it ever learned.
#[test]
fn a_failed_write_is_reported_rather_than_confirmed() {
    let (ws, id, _tmp) = workspace_with_conversation();
    let mut ws = ws.with_persist(Arc::new(RefusingBackend));

    let response = handle_set_title(&mut ws, None, SetTitleRequest {
        id: Some("r4".to_owned()),
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        title: Some("Never stored".to_owned()),
    });

    match response {
        HostToPlugin::Error(error) => {
            assert_eq!(error.id.as_deref(), Some("r4"));
            assert_eq!(error.request.as_deref(), Some("set_title"));
            assert!(
                error.message.contains("failed to save the title"),
                "{error:?}"
            );
        }
        other => panic!("expected an error, got {other:?}"),
    }
}

/// A persist backend that refuses every write.
#[derive(Debug)]
struct RefusingBackend;

impl jp_storage::backend::PersistBackend for RefusingBackend {
    fn write(
        &self,
        _id: &ConversationId,
        _metadata: &Conversation,
        _events: &jp_conversation::ConversationStream,
        _projection: jp_storage::backend::Projection,
    ) -> Result<(), jp_storage::Error> {
        Err(jp_storage::Error::write_failed(
            "/read-only/events.json",
            std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        ))
    }

    fn remove(&self, _id: &ConversationId) -> Result<(), jp_storage::Error> {
        Ok(())
    }

    fn archive(&self, _id: &ConversationId) -> Result<(), jp_storage::Error> {
        Ok(())
    }

    fn unarchive(&self, _id: &ConversationId) -> Result<(), jp_storage::Error> {
        Ok(())
    }
}

/// A failure names the request it belongs to, so a plugin with several in
/// flight can tell which one it answers.
#[test]
fn an_unknown_conversation_fails_against_its_request() {
    let mut ws = bare_workspace();

    let response = handle_archive(&mut ws, None, "not-an-id", Some("r3".to_owned()));

    match response {
        HostToPlugin::Error(error) => {
            assert_eq!(error.id.as_deref(), Some("r3"));
            assert_eq!(error.request.as_deref(), Some("archive_conversation"));
            assert!(
                error.message.contains("invalid conversation ID"),
                "{error:?}"
            );
        }
        other => panic!("expected an error, got {other:?}"),
    }
}

/// The messages the host wrote back, in the order the plugin receives them.
fn replies(sink: &[u8]) -> Vec<HostToPlugin> {
    String::from_utf8(sink.to_vec())
        .expect("the host writes utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a host message"))
        .collect()
}

/// A long-running host sees what another process wrote after it started.
///
/// The host loads the index once at startup.
/// Without re-reading it, a plugin asking for the conversation list is served
/// that snapshot for the life of the process, so a conversation started in a
/// terminal never appears.
#[tokio::test]
async fn a_conversation_written_after_startup_is_listed() {
    let (mut ws, _first, fs, tmp) = workspace_with_drafts();
    let mut sink: Vec<u8> = Vec::new();

    // The host's view, taken at startup.
    ws.load_conversation_index();
    assert_eq!(ws.conversations().count(), 1);

    // Another process writes a second conversation. Same store, its own handle,
    // which is what a `jp query` in a terminal amounts to.
    let second = make_id(1_700_000_001);
    fs.write_test_conversation(&second, &Conversation::default());

    let response = handle_request(
        PluginToHost::ListConversations(RootRequest {
            id: None,
            root_key: ROOT_KEY.to_owned(),
        }),
        &mut sink,
        &mut ws,
        None,
        None,
    )
    .unwrap();
    assert_eq!(response, Flow::Continue);

    // Asserted against what reached the plugin rather than the workspace: a
    // refresh running after the response is serialized leaves the workspace
    // right and the plugin holding the stale list.
    let sent = replies(&sink);
    let [HostToPlugin::Conversations(listed)] = sent.as_slice() else {
        panic!("expected one conversations response, got {sent:?}");
    };

    // Sorted because the index is a map, and the order it iterates in is not
    // what this test is about.
    let mut ids: Vec<&str> = listed.data.iter().map(|c| c.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["jp-c17000000000", "jp-c17000000010"]);

    drop(tmp);
}

/// A conversation the host has already read is read again, not served from the
/// copy it kept.
///
/// The first read loads the stream and caches it.
/// A `jp query` in a terminal appends to the same conversation, and without
/// dropping that cache the plugin is served the events as they stood before
/// that turn ran, for the life of the process.
#[tokio::test]
async fn an_event_written_after_a_read_is_served_by_the_next_read() {
    let (mut ws, id, fs, tmp) = workspace_with_drafts();
    let mut sink: Vec<u8> = Vec::new();

    let request = || {
        PluginToHost::ReadEvents(ReadEventsRequest {
            id: None,
            root_key: ROOT_KEY.to_owned(),
            conversation: wire_id(id),
        })
    };

    // The read that populates the host's stream cache.
    handle_request(request(), &mut sink, &mut ws, None, None).unwrap();

    // Another process runs a turn on that same conversation.
    let stream = ConversationStream::new_test().with_turn("what the other terminal asked");
    fs.write(
        &id,
        &Conversation::default(),
        &stream,
        Projection::Projected,
    )
    .unwrap();

    handle_request(request(), &mut sink, &mut ws, None, None).unwrap();

    let sent = replies(&sink);
    let [HostToPlugin::Events(before), HostToPlugin::Events(after)] = sent.as_slice() else {
        panic!("expected two events responses, got {sent:?}");
    };

    assert!(
        before.data.is_empty(),
        "the conversation had no events when it was first read: {before:?}"
    );

    let [turn_start, chat_request] = after.data.as_slice() else {
        panic!("expected the turn the other process wrote, got {after:?}");
    };
    assert_eq!(turn_start["type"], "turn_start");
    assert_eq!(chat_request["type"], "chat_request");
    assert_eq!(chat_request["content"], "what the other terminal asked");

    drop(tmp);
}

/// A context for a host whose workspace stores its conversations in `fs`.
fn host_ctx(workspace: Workspace, fs: Arc<FsStorageBackend>) -> Ctx {
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);

    Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        Some(fs),
        tokio::runtime::Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
        Arc::new(ManualClock::default()),
    )
}

/// A `query` can run in a conversation another process created after the host
/// loaded its conversation index.
#[test]
fn a_query_locks_a_conversation_written_after_startup() {
    let (ws, _first, fs, _tmp) = workspace_with_drafts();
    let mut ctx = host_ctx(ws, Arc::clone(&fs));

    // Another process writes a second conversation, which the index loaded by
    // `workspace_with_drafts` does not hold.
    let second = make_id(1_700_000_001);
    fs.write_test_conversation(&second, &Conversation::default());

    let request = QueryRequest {
        conversation: wire_id(second),
        ..expiring_query(false, None)
    };
    let locked = lock_for_query(&mut ctx, &request, None).map(|lock| lock.id());

    assert_eq!(locked, Ok(second));
}

#[test]
fn a_query_for_a_conversation_no_store_holds_is_not_found() {
    let (ws, _first, fs, _tmp) = workspace_with_drafts();
    let mut ctx = host_ctx(ws, fs);

    let request = QueryRequest {
        conversation: wire_id(make_id(1_700_000_001)),
        ..expiring_query(false, None)
    };
    let locked = lock_for_query(&mut ctx, &request, None).map(|lock| lock.id());

    assert_eq!(
        locked,
        Err("conversation jp-c17000000010: Conversation not found: jp-c17000000010".to_owned())
    );
}

/// `set_title` reaches a conversation another process created after the host
/// loaded its conversation index.
#[test]
fn set_title_names_a_conversation_written_after_startup() {
    let (mut ws, _first, fs, _tmp) = workspace_with_drafts();

    let second = make_id(1_700_000_001);
    fs.write_test_conversation(&second, &Conversation::default());

    let response = handle_set_title(&mut ws, None, SetTitleRequest {
        id: Some("r1".to_owned()),
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(second),
        title: Some("Started in a terminal".to_owned()),
    });

    assert_eq!(
        response,
        HostToPlugin::Done(DoneResponse {
            id: Some("r1".to_owned())
        })
    );

    let handle = ws.acquire_conversation(&second).unwrap();
    assert_eq!(
        ws.metadata(&handle).unwrap().title.as_deref(),
        Some("Started in a terminal")
    );
}

#[test]
fn set_title_for_a_conversation_no_store_holds_is_not_found() {
    let (mut ws, _first, _fs, _tmp) = workspace_with_drafts();

    let response = handle_set_title(&mut ws, None, SetTitleRequest {
        id: Some("r1".to_owned()),
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(make_id(1_700_000_001)),
        title: Some("Never stored".to_owned()),
    });

    assert_eq!(
        response,
        HostToPlugin::Error(ErrorResponse {
            id: Some("r1".to_owned()),
            request: Some("set_title".to_owned()),
            message: "conversation jp-c17000000010: Conversation not found: jp-c17000000010"
                .to_owned(),
        })
    );
}

/// The canonical spelling is what JP prints, and bare deciseconds still resolve
/// because that is what the wire carried before.
#[test]
fn a_conversation_is_named_the_way_jp_prints_it() {
    let (ws, id, _tmp) = workspace_with_conversation();

    assert_eq!(
        wire_id(id),
        "jp-c17000000000",
        "a plugin is handed the spelling a user can paste back into `jp`"
    );

    assert_eq!(parse_conversation_id("jp-c17000000000").unwrap(), id);
    assert_eq!(parse_conversation_id("17000000000").unwrap(), id);
    assert!(parse_conversation_id("not-an-id").is_err());

    // Asserted exactly, not round-tripped: both spellings parse, so a
    // round-trip would pass whichever one the host emitted.
    let HostToPlugin::Conversations(listed) = handle_list_conversations(&ws, None) else {
        panic!("expected a conversations response");
    };
    let [summary] = listed.data.as_slice() else {
        panic!("expected exactly one conversation");
    };
    assert_eq!(summary.id, "jp-c17000000000");
}

#[tokio::test]
async fn a_ready_carries_on_and_a_clean_exit_stops() {
    let mut ws = bare_workspace();
    let mut sink: Vec<u8> = Vec::new();

    assert_eq!(
        handle_request(
            PluginToHost::Ready(ReadyMessage { protocol: 1 }),
            &mut sink,
            &mut ws,
            None,
            None,
        )
        .unwrap(),
        Flow::Continue
    );

    assert_eq!(
        handle_request(
            PluginToHost::Exit(ExitMessage {
                code: 0,
                reason: None,
                expected: false,
            }),
            &mut sink,
            &mut ws,
            None,
            None,
        )
        .unwrap(),
        Flow::Stop
    );
}

/// A non-zero exit is the plugin's failure, so it surfaces as one rather than
/// ending the run quietly.
#[tokio::test]
async fn a_failing_exit_carries_its_code_and_reason() {
    let mut ws = bare_workspace();
    let mut sink: Vec<u8> = Vec::new();

    let error = handle_request(
        PluginToHost::Exit(ExitMessage {
            code: 3,
            reason: Some("no such ticket".to_owned()),
            expected: false,
        }),
        &mut sink,
        &mut ws,
        None,
        None,
    )
    .expect_err("a non-zero exit is an error");

    assert_eq!(error.code.get(), 3);
    assert_eq!(error.message.as_deref(), Some("no such ticket"));
    assert!(!error.expected);
}

/// A non-zero exit the plugin marks as a result keeps its code, but doesn't
/// count as a failed run, so `jp` keeps no trace log for it.
#[tokio::test]
async fn an_exit_reporting_a_result_is_an_expected_error() {
    let mut ws = bare_workspace();
    let mut sink: Vec<u8> = Vec::new();

    let error = handle_request(
        PluginToHost::Exit(ExitMessage {
            code: 1,
            reason: None,
            expected: true,
        }),
        &mut sink,
        &mut ws,
        None,
        None,
    )
    .expect_err("a non-zero exit is still an error");

    assert_eq!(error.code.get(), 1);
    assert_eq!(error.message, None);
    assert!(error.expected);
}

/// A plugin that ignores `Shutdown` is killed rather than waited on forever,
/// and so is every process it started.
///
/// The host holds the only handles to the plugin's stdin — this scope and the
/// shutdown thread — so a plugin blocked on a read never sees EOF and never
/// exits on its own.
/// Waiting on one is a wait with no end, and it takes the error that caused it
/// down with it.
///
/// The plugin here is a shell script running a worker, which is exactly that
/// plugin: it reads nothing and exits on nothing short of a signal.
///
/// The worker inherits the plugin's stderr, so the pipe closing is how the test
/// sees the worker die.
/// Its PID is no evidence either way: once the plugin is gone the worker
/// belongs to PID 1, and a container whose PID 1 does not reap leaves it a
/// zombie that still answers to its PID.
#[cfg(unix)]
#[test]
fn stop_plugin_kills_a_plugin_and_its_workers() {
    use std::{os::unix::fs::PermissionsExt as _, sync::mpsc};

    let dir = tempdir().unwrap();
    let script = dir.path().join("jp-worker");
    fs::write(&script, "#!/bin/sh\nsleep 600 &\necho ready\nwait\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let PluginProcess {
        mut child,
        tree,
        stdin,
        stdout,
        stderr_handle,
    } = spawn_plugin(&script, None).unwrap();

    // Waited for, so the worker exists before the plugin is told to stop.
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    let plugin = tree.pid();

    // On its own thread with a deadline: if `stop_plugin` ever goes back to
    // waiting indefinitely, this fails rather than hanging the suite — which is
    // the failure mode being guarded against.
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let sent = AtomicBool::new(false);
        stop_plugin(&stdin, &sent, &tree, Duration::from_millis(200));
        let _ = tx.send(());
    });

    rx.recv_timeout(Duration::from_secs(10))
        .expect("stop_plugin returned rather than waiting forever");

    // Killed, not finished: left alone, the child runs for a minute and exits
    // successfully.
    let status = child.wait().unwrap();
    assert!(!status.success(), "the plugin was killed: {status:?}");
    assert!(
        !is_process_alive(plugin),
        "a plugin that ignored the request is gone"
    );

    assert!(
        join_within(stderr_handle, Duration::from_secs(5)),
        "the plugin's worker is killed with it, so nothing holds its stderr open"
    );
}

/// A plugin that ignores `Shutdown` is killed, and so is every process it
/// started.
///
/// The plugin is a batch file that starts a worker in the background and then
/// waits in the foreground.
/// Both inherit the plugin's stderr, so the pipe closing is how the test sees
/// the worker die.
///
/// The worker starts after the plugin is resumed, so this covers the job being
/// killed, not the window between spawn and joining the job: no test can make a
/// plugin reliably win that race.
#[cfg(windows)]
#[test]
fn stop_plugin_kills_a_plugin_and_its_workers() {
    use std::sync::mpsc;

    let dir = tempdir().unwrap();
    let script = dir.path().join("jp-worker.bat");
    fs::write(
        &script,
        "@echo off\r\nstart /b \"\" ping -n 600 127.0.0.1 >nul\r\necho ready\r\nping -n 600 \
         127.0.0.1 >nul\r\n",
    )
    .unwrap();

    let PluginProcess {
        mut child,
        tree,
        stdin,
        stdout,
        stderr_handle,
    } = spawn_plugin(&script, None).unwrap();

    // Waited for, so the worker exists before the plugin is told to stop.
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line).unwrap();
    assert_eq!(line, "ready\r\n");
    let plugin = tree.pid();

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let sent = AtomicBool::new(false);
        stop_plugin(&stdin, &sent, &tree, Duration::from_millis(200));
        let _ = tx.send(());
    });

    rx.recv_timeout(Duration::from_secs(10))
        .expect("stop_plugin returned rather than waiting forever");

    assert!(child.wait().is_ok(), "the plugin is reaped");
    assert!(
        !is_process_alive(plugin),
        "a plugin that ignored the request is gone"
    );

    assert!(
        join_within(stderr_handle, Duration::from_secs(5)),
        "the plugin's worker is killed with it, so nothing holds its stderr open"
    );
}

/// A thread that never finishes is left behind rather than waited on.
#[test]
fn join_within_gives_up_on_a_thread_that_does_not_finish() {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let blocked = thread::spawn(move || {
        let _ = held.recv();
    });

    assert!(!join_within(blocked, Duration::from_millis(50)));

    drop(release);
}

#[test]
fn join_within_joins_a_thread_that_finishes() {
    let finished = thread::spawn(|| {});

    assert!(join_within(finished, Duration::from_secs(5)));
}

#[test]
fn handle_read_config_full() {
    let config = json!({"assistant": {"name": "JP"}, "style": {"code": {}}});
    let resp = handle_read_config(&config, None, None);

    if let HostToPlugin::Config(cfg) = resp {
        assert_eq!(cfg.data, config);
        assert!(cfg.path.is_none());
    } else {
        panic!("expected Config response");
    }
}

#[test]
fn handle_read_config_path() {
    let config = json!({"assistant": {"name": "JP", "model": {"id": "test"}}});
    let resp = handle_read_config(
        &config,
        Some("assistant.model".to_owned()),
        Some("r1".to_owned()),
    );

    if let HostToPlugin::Config(cfg) = resp {
        assert_eq!(cfg.data, json!({"id": "test"}));
        assert_eq!(cfg.path.as_deref(), Some("assistant.model"));
        assert_eq!(cfg.id.as_deref(), Some("r1"));
    } else {
        panic!("expected Config response");
    }
}

#[test]
fn handle_read_config_invalid_path() {
    let config = json!({"assistant": {"name": "JP"}});
    let resp = handle_read_config(&config, Some("nonexistent.path".to_owned()), None);

    assert!(matches!(resp, HostToPlugin::Error(_)));
}

/// A workspace whose `.jp/config.toml` names the assistant `name`.
///
/// The user-global config directory is pointed at an empty directory, so the
/// configuration of whoever runs the tests stays out of the result.
fn workspace_with_config(
    name: &str,
) -> (Workspace, Arc<FsStorageBackend>, Utf8TempDir, EnvVarGuard) {
    let tmp = tempdir().unwrap();
    let env = EnvVarGuard::set("JP_GLOBAL_CONFIG_DIR", tmp.path().join("global").as_str());

    let fs = Arc::new(FsStorageBackend::new(&tmp.path().join(".jp")).unwrap());
    write_workspace_config(&tmp, name);

    let workspace = Workspace::in_memory(tmp.path()).with_backend(fs.clone());
    (workspace, fs, tmp, env)
}

fn write_workspace_config(tmp: &Utf8TempDir, name: &str) {
    fs::write(
        tmp.path().join(".jp/config.toml"),
        format!(
            "[assistant]\nname = \"{name}\"\nmodel.id = \
             \"anthropic/test\"\n\n[conversation.tools.'*']\nrun = \"ask\"\n"
        ),
    )
    .unwrap();
}

/// A long-running plugin polls with `reload` to see an edit made while it runs.
#[test]
#[serial(env_vars)]
fn a_reload_reads_a_config_file_changed_since_startup() {
    let (workspace, fs, tmp, _env) = workspace_with_config("before");

    let first = reload_config(&[], &workspace, Some(&fs), tmp.path()).unwrap();
    assert_eq!(first.json["assistant"]["name"], json!("before"));

    write_workspace_config(&tmp, "after");

    let second = reload_config(&[], &workspace, Some(&fs), tmp.path()).unwrap();
    assert_eq!(second.json["assistant"]["name"], json!("after"));
}

/// The invocation's `--cfg` arguments still win over the files they are layered
/// on, as they did when the plugin started.
#[test]
#[serial(env_vars)]
fn a_reload_layers_the_invocation_cfg_arguments_over_the_files() {
    let (workspace, fs, tmp, _env) = workspace_with_config("from-file");
    let overrides = vec!["assistant.name=from-cfg".parse::<KeyValueOrPath>().unwrap()];

    let config = reload_config(&overrides, &workspace, Some(&fs), tmp.path()).unwrap();

    assert_eq!(config.json["assistant"]["name"], json!("from-cfg"));
}

/// A file saved halfway through an edit is reported, not read as empty.
#[test]
#[serial(env_vars)]
fn a_reload_of_an_unparseable_config_file_is_an_error() {
    let (workspace, fs, tmp, _env) = workspace_with_config("before");
    fs::write(tmp.path().join(".jp/config.toml"), "[assistant\nname = ").unwrap();

    let error = reload_config(&[], &workspace, Some(&fs), tmp.path()).unwrap_err();

    // The parser's diagnostic says what is wrong and where in the file. It
    // sits below a bare `Configuration error`, which on its own tells the
    // plugin nothing to pass on.
    assert_eq!(
        error,
        "failed to read the workspace configuration: Configuration error: TOML parse error at \
         line 1, column 11\n  |\n1 | [assistant\n  |           ^\nunclosed table, expected `]`\n"
    );
}

/// The options `init` carries are a plain map of option to value, and a plugin
/// reading them again through `read_config` has to find the same shape.
#[test]
#[serial(env_vars)]
fn read_config_returns_plugin_options_in_the_shape_init_sends() {
    let (workspace, fs, tmp, _env) = workspace_with_config("jp");
    let path = tmp.path().join(".jp/config.toml");
    let mut toml = fs::read_to_string(&path).unwrap();
    toml.push_str("\n[plugins.command.ticket.options]\ndir = \"docs/ticket\"\n");
    fs::write(&path, toml).unwrap();

    let config = reload_config(&[], &workspace, Some(&fs), tmp.path()).unwrap();

    assert_eq!(
        config.json["plugins"]["command"]["ticket"]["options"],
        json!({"dir": "docs/ticket"})
    );
}

/// Options declared with an explicit merge strategy are still just options to
/// the plugin: the strategy steers how config layers combine, and is not part
/// of what the plugin was configured with.
#[test]
#[serial(env_vars)]
fn read_config_returns_plugin_options_without_their_merge_strategy() {
    let (workspace, fs, tmp, _env) = workspace_with_config("jp");
    let path = tmp.path().join(".jp/config.toml");
    let mut toml = fs::read_to_string(&path).unwrap();
    toml.push_str(
        "\n[plugins.command.ticket]\noptions = { value = { dir = \"docs/ticket\" }, strategy = \
         \"replace\" }\n",
    );
    fs::write(&path, toml).unwrap();

    let config = reload_config(&[], &workspace, Some(&fs), tmp.path()).unwrap();

    assert_eq!(
        config.json["plugins"]["command"]["ticket"]["options"],
        json!({"dir": "docs/ticket"})
    );
}

/// An error whose `Display` says one thing and whose source says another.
#[derive(Debug)]
struct Layered {
    message: &'static str,
    source: Option<Box<Layered>>,
}

impl std::fmt::Display for Layered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for Layered {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn std::error::Error + 'static))
    }
}

fn layered(message: &'static str, source: Option<Layered>) -> Layered {
    Layered {
        message,
        source: source.map(Box::new),
    }
}

/// The outermost message is a category, so sending it alone tells the reader
/// nothing.
/// A plugin cannot ask for the sources, so they are flattened in.
#[test]
fn an_error_is_reported_with_its_causes() {
    let error = layered(
        "LLM error",
        Some(layered(
            "request failed",
            Some(layered(
                "prompt is too long: 1000327 tokens > 1000000 maximum",
                None,
            )),
        )),
    );

    assert_eq!(
        error_chain(&error),
        "LLM error: request failed: prompt is too long: 1000327 tokens > 1000000 maximum"
    );
}

/// A wrapper that already quotes its source should not say it twice.
#[test]
fn a_restated_cause_is_not_repeated() {
    let error = layered(
        "config error: no such model `haiku`",
        Some(layered("no such model `haiku`", None)),
    );

    assert_eq!(error_chain(&error), "config error: no such model `haiku`");
}

#[test]
fn a_lone_error_is_reported_as_itself() {
    assert_eq!(
        error_chain(&layered("nothing underneath", None)),
        "nothing underneath"
    );
}

/// A plugin needing a newer protocol than this host is refused on its `ready`,
/// before it can send anything the host would fail to parse.
#[tokio::test]
async fn a_plugin_needing_a_newer_protocol_is_refused() {
    let mut ws = bare_workspace();
    let mut sink: Vec<u8> = Vec::new();

    let error = handle_request(
        PluginToHost::Ready(ReadyMessage {
            protocol: PROTOCOL_VERSION + 1,
        }),
        &mut sink,
        &mut ws,
        None,
        None,
    )
    .expect_err("a plugin needing a newer protocol must be refused");

    assert!(
        error.to_string().contains("Reinstall the two together"),
        "{error}"
    );
}

/// An interrupt reaches the turn it names and no other.
///
/// The failure this guards against is stopping the wrong turn: a host runs
/// several at once, and the request is the only thing that says which.
#[test]
fn an_interrupt_reaches_only_the_turn_it_names() {
    let turns = RunningTurns::default();
    let wanted = make_id(1_700_000_000);
    let other = make_id(1_700_000_001);

    let mut wanted_rx = turns.register(wanted);
    let mut other_rx = turns.register(other);

    turns.interrupt(wanted, InterruptAction::Stop).unwrap();

    assert_eq!(wanted_rx.try_next(), Some(InterruptAction::Stop));
    assert_eq!(other_rx.try_next(), None);
}

/// A turn that has finished is reported as gone rather than silently accepting
/// an interrupt nothing will read.
///
/// This is what lets a client tell "interrupted" from "it had already
/// finished", and send its message as a new turn instead of losing it.
#[test]
fn interrupting_a_finished_turn_says_so() {
    let turns = RunningTurns::default();
    let id = make_id(1_700_000_000);

    let _rx = turns.register(id);
    turns.interrupt(id, InterruptAction::Stop).unwrap();

    turns.finished(id);

    let error = turns
        .interrupt(id, InterruptAction::Stop)
        .expect_err("the turn is gone");

    assert_eq!(
        error,
        format!("no turn is running on conversation {id}"),
        "the message names the conversation, because a client can be watching several"
    );
}

/// A turn whose receiver is gone is reported as ended, not as never having
/// existed: the entry is still registered, so the two are distinguishable.
#[test]
fn interrupting_a_turn_that_stopped_reading_says_it_ended() {
    let turns = RunningTurns::default();
    let id = make_id(1_700_000_000);

    drop(turns.register(id));

    let error = turns
        .interrupt(id, InterruptAction::Stop)
        .expect_err("nothing is reading");

    assert_eq!(error, format!("the turn on conversation {id} has ended"));
}

/// The wire's `reply` carries the text the turn answers with.
#[test]
fn a_reply_request_carries_its_content_to_the_turn() {
    let action = requested_action(&InterruptRequest::reply(
        "jp-c17000000000".to_owned(),
        "  use Rust instead  ".to_owned(),
    ))
    .expect("a reply with content is deliverable");

    assert_eq!(action, InterruptAction::Reply {
        // Trimmed, because a browser's textarea keeps the newline a user
        // pressed Enter on before deciding to send.
        content: "use Rust instead".to_owned(),

        // Nobody watched this arrive at the terminal the turn runs in.
        echo: true,
    });
}

/// A `reply` with nothing to say is refused rather than delivered as an empty
/// message the assistant has to answer.
#[test]
fn a_reply_request_without_content_is_refused() {
    let blank = InterruptRequest {
        content: Some("   \n ".to_owned()),
        ..InterruptRequest::reply("jp-c17000000000".to_owned(), String::new())
    };

    assert_eq!(
        requested_action(&blank).expect_err("a blank reply is not deliverable"),
        "a reply needs `content`"
    );

    let missing = InterruptRequest {
        action: WireAction::Reply,
        ..InterruptRequest::stop("jp-c17000000000".to_owned())
    };

    assert_eq!(
        requested_action(&missing).expect_err("a reply with no content field is not deliverable"),
        "a reply needs `content`"
    );
}

/// An `interrupt` from a protocol 8 plugin carries no action, and means the
/// stop it meant then.
#[test]
fn an_interrupt_without_an_action_stops_the_turn() {
    let request: InterruptRequest =
        serde_json::from_value(json!({ "conversation": "jp-c17000000000" })).unwrap();

    assert_eq!(requested_action(&request).unwrap(), InterruptAction::Stop);
}

/// A request that asked for an answer gets one once the turn has taken it; one
/// that did not is left alone.
///
/// An uncorrelated response is a message the plugin has nowhere to put, and the
/// dispatcher pairs replies to requests by id.
#[tokio::test]
async fn only_an_interrupt_with_an_id_is_answered() {
    let turns = RunningTurns::default();
    let id = make_id(1_700_000_000);
    let mut rx = turns.register(id);

    assert!(
        handle_interrupt(InterruptRequest::stop(id.to_string()), &turns).is_none(),
        "a fire-and-forget interrupt is not answered"
    );
    assert_eq!(rx.try_next(), Some(InterruptAction::Stop));

    let answer = handle_interrupt(
        InterruptRequest::stop(id.to_string()).with_id("req-1".to_owned()),
        &turns,
    )
    .expect("a request with an id is answered");

    // The turn acts on it, and only then is it reported delivered.
    assert_eq!(rx.try_next(), Some(InterruptAction::Stop));

    assert_eq!(
        answer.await,
        HostToPlugin::Done(DoneResponse {
            id: Some("req-1".to_owned())
        })
    );
}

/// A reply queued for a turn that ends without reading it is refused, not
/// reported delivered.
///
/// The turn can pass its last read and still be registered for a moment, so
/// queueing succeeds; the refusal is what tells the client to send the message
/// as a turn of its own rather than lose it.
#[tokio::test]
async fn a_reply_the_turn_never_read_is_refused() {
    let turns = RunningTurns::default();
    let id = make_id(1_700_000_000);
    let rx = turns.register(id);

    let answer = handle_interrupt(
        InterruptRequest::reply(id.to_string(), "use Rust instead".to_owned())
            .with_id("req-1".to_owned()),
        &turns,
    )
    .expect("a request with an id is answered");

    // The turn ends with the reply still queued.
    drop(rx);
    turns.finished(id);

    assert_eq!(
        answer.await,
        HostToPlugin::Error(ErrorResponse {
            id: Some("req-1".to_owned()),
            request: Some("interrupt".to_owned()),
            message: format!("the turn on conversation {id} ended before acting on this"),
        })
    );
}

/// A turn that finishes while its title is still being generated answers
/// straight away, and hands the title on rather than waiting for it.
///
/// Waiting would keep the conversation locked, and the client's next message
/// would be refused as already-locked for as long as the title model took.
#[tokio::test]
async fn a_turn_does_not_wait_for_its_title() {
    let written = Arc::new(Mutex::new(Vec::<String>::new()));

    let (outcome, outstanding) = tokio::time::timeout(
        Duration::from_secs(5),
        beside_title(
            async { "answered" },
            Some(Box::pin(std::future::pending())),
            |title| written.lock().unwrap().push(title),
        ),
    )
    .await
    .expect("the turn's outcome must not wait on the title");

    assert_eq!(outcome, "answered");
    assert!(outstanding.is_some(), "the title is handed on");
    assert!(written.lock().unwrap().is_empty());
}

/// A title that arrives while the turn runs is written through the turn's own
/// lock, and nothing is left outstanding.
#[tokio::test]
async fn a_title_that_arrives_first_is_written_by_the_turn() {
    let written = Arc::new(Mutex::new(Vec::<String>::new()));
    let (finish, finished) = tokio::sync::oneshot::channel::<()>();

    let turn = async move {
        finished.await.unwrap();
        "answered"
    };
    let title: TitleFuture = Box::pin(async move {
        finish.send(()).unwrap();
        Some("Rust or Python".to_owned())
    });

    let (outcome, outstanding) = beside_title(turn, Some(title), |title| {
        written.lock().unwrap().push(title);
    })
    .await;

    assert_eq!(outcome, "answered");
    assert!(outstanding.is_none());
    assert_eq!(*written.lock().unwrap(), ["Rust or Python"]);
}

/// A title that finishes after its turn, while the next turn on the same
/// conversation holds it, is written when that turn lets go rather than lost.
#[test]
fn a_late_title_waits_for_a_busy_conversation() {
    let (ws, id, _tmp) = workspace_with_conversation();
    let (late, _arrivals) = LateWrites::new();
    let title_of = |ws: &Workspace| {
        let handle = ws.acquire_conversation(&id).unwrap();
        ws.metadata(&handle).unwrap().title.clone()
    };

    let handle = ws.acquire_conversation(&id).unwrap();
    let LockResult::Acquired(next_turn) = ws.lock_conversation(handle, None).unwrap() else {
        panic!("the conversation starts unlocked");
    };

    late.offer(
        &ws,
        Arrival::Title(ArrivedTitle {
            conversation: id,
            title: "Rust or Python".to_owned(),
        }),
    );
    assert_eq!(title_of(&ws), None, "the busy conversation is left alone");

    late.release(next_turn);
    assert_eq!(title_of(&ws).as_deref(), Some("Rust or Python"));
}

/// A generated title never replaces one the user set while the model worked.
#[test]
fn a_late_title_does_not_replace_a_chosen_one() {
    let (mut ws, id, _tmp) = workspace_with_conversation();
    let (late, _arrivals) = LateWrites::new();

    handle_set_title(&mut ws, None, SetTitleRequest {
        id: None,
        root_key: ROOT_KEY.to_owned(),
        conversation: wire_id(id),
        title: Some("Chosen".to_owned()),
    });

    late.offer(
        &ws,
        Arrival::Title(ArrivedTitle {
            conversation: id,
            title: "Generated".to_owned(),
        }),
    );

    let handle = ws.acquire_conversation(&id).unwrap();
    assert_eq!(
        ws.metadata(&handle).unwrap().title.as_deref(),
        Some("Chosen")
    );
}

fn workspace_with_a_turn() -> (Workspace, ConversationId, Utf8TempDir) {
    let (ws, id, tmp) = workspace_with_conversation();
    let handle = ws.acquire_conversation(&id).unwrap();
    ws.test_lock(handle)
        .as_mut()
        .update_events(|stream| add_turn(stream, ChatResponse::message("An answer")));

    (ws, id, tmp)
}

fn summarized(ws: &Workspace, id: ConversationId) -> TurnSummaries {
    let handle = ws.acquire_conversation(&id).unwrap();
    let events = ws.events(&handle).unwrap().clone();
    let turn_ids: Vec<EventId> = events
        .iter_turns()
        .filter_map(|turn| turn.id().cloned())
        .collect();

    TurnSummaries {
        conversation_id: id,
        summaries: transcripts(&events, &turn_ids)
            .into_iter()
            .map(|transcript| GeneratedTurnSummary {
                turn_id: transcript.turn_id().clone(),
                summary: "Answer a question".to_owned(),
                fingerprint: transcript.fingerprint(),
            })
            .collect(),
    }
}

fn lock_for_turn(ws: &Workspace, id: ConversationId) -> ConversationLock {
    let handle = ws.acquire_conversation(&id).unwrap();
    let LockResult::Acquired(lock) = ws.lock_conversation(handle, None).unwrap() else {
        panic!("conversation is unlocked");
    };

    lock
}

fn stored_summaries(ws: &Workspace, id: ConversationId) -> Vec<Option<String>> {
    lock_for_turn(ws, id).with_events(|events| {
        events
            .iter_turns()
            .map(|turn| turn.summary().map(str::to_owned))
            .collect()
    })
}

#[tokio::test]
async fn a_turn_stores_ready_summaries_through_its_lock() {
    let (ws, id, _tmp) = workspace_with_a_turn();
    let summaries = summarized(&ws, id);
    let (late, mut arrivals) = LateWrites::new();
    let turn = lock_for_turn(&ws, id);

    let ready = tokio::spawn(async move { Some(summaries) });
    while !ready.is_finished() {
        tokio::task::yield_now().await;
    }

    settle_summaries(Some(ready), &turn, &late, ROOT_KEY).await;
    drop(turn);

    assert_eq!(stored_summaries(&ws, id), [Some(
        "Answer a question".to_owned()
    )]);
    assert!(arrivals.try_recv().is_err());
}

#[tokio::test]
async fn a_turn_does_not_wait_for_its_summaries() {
    const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);

    let (ws, id, _tmp) = workspace_with_a_turn();
    let summaries = summarized(&ws, id);
    let (late, mut arrivals) = LateWrites::new();
    let (finish, finished) = tokio::sync::oneshot::channel::<()>();
    let turn = lock_for_turn(&ws, id);

    let generating = tokio::spawn(async move {
        finished.await.unwrap();
        Some(summaries)
    });

    tokio::time::timeout(
        SETTLE_TIMEOUT,
        settle_summaries(Some(generating), &turn, &late, ROOT_KEY),
    )
    .await
    .expect("settle_summaries must not wait on in-flight summaries");
    drop(turn);
    assert_eq!(stored_summaries(&ws, id), [None]);

    finish.send(()).unwrap();
    let Some(RootArrival {
        root_key,
        arrival: Arrival::Summaries(arrived),
    }) = arrivals.recv().await
    else {
        panic!("summaries should arrive on the channel");
    };
    assert_eq!(arrived, summarized(&ws, id));
    assert_eq!(root_key, ROOT_KEY, "named for the root the turn ran in");
}

#[test]
fn late_summaries_are_stored_only_while_the_conversation_is_free() {
    let (ws, id, _tmp) = workspace_with_a_turn();
    let (late, _arrivals) = LateWrites::new();

    let next_turn = lock_for_turn(&ws, id);
    late.offer(&ws, Arrival::Summaries(summarized(&ws, id)));
    late.release(next_turn);
    assert_eq!(stored_summaries(&ws, id), [None]);

    late.offer(&ws, Arrival::Summaries(summarized(&ws, id)));
    assert_eq!(stored_summaries(&ws, id), [Some(
        "Answer a question".to_owned()
    )]);
}

/// The user-global root is `<config dir>/config/`, the directory `--cfg` itself
/// searches, so a listing built from its parent reports nothing.
///
/// `JP_GLOBAL_CONFIG_DIR` also has to reach this handler: it is honoured
/// wherever else the roots are built.
#[test]
#[serial(env_vars)]
fn list_configs_reports_the_user_global_root() {
    let tmp = tempdir().unwrap();
    let global_dir = tmp.path().join("global");
    let _env = EnvVarGuard::set("JP_GLOBAL_CONFIG_DIR", global_dir.as_str());

    let path = global_dir.join("config/profiles/skill/rfd.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "").unwrap();

    let mut config = AppConfig::new_test();
    config.config_load_paths = vec![RelativePathBuf::from("profiles")];

    let response = handle_list_configs(
        &config,
        &Workspace::in_memory(tmp.path().join("workspace")),
        None,
        None,
    );

    let HostToPlugin::Configs(configs) = response else {
        panic!("expected a configs response, got {response:?}");
    };

    assert_eq!(configs.data, vec![ConfigEntry {
        segment: "skill/rfd".to_owned(),
        namespace: "skill".to_owned(),
        name: "rfd".to_owned(),
    }]);
}

/// A `query` asking for `new` and, optionally, an expiry.
fn expiring_query(new: bool, expires_in: Option<&str>) -> QueryRequest {
    QueryRequest {
        id: None,
        root_key: ROOT_KEY.to_owned(),
        conversation: String::new(),
        content: "Summarize".to_owned(),
        new,
        title: None,
        cfg: vec![],
        schema: None,
        expires_in: expires_in.map(str::to_owned),
    }
}

fn at(secs: i64) -> DateTime<Utc> {
    DateTime::<Utc>::UNIX_EPOCH + TimeDelta::seconds(secs)
}

#[test]
fn a_query_without_expires_in_creates_a_lasting_conversation() {
    assert_eq!(
        query_expiry(&expiring_query(true, None), at(1_700_000_000)),
        Ok(None)
    );
}

#[test]
fn expires_in_counts_from_when_the_conversation_is_created() {
    assert_eq!(
        query_expiry(&expiring_query(true, Some("5m")), at(1_700_000_000)),
        Ok(Some(at(1_700_000_300)))
    );
}

/// `jp query --tmp` requires `--new`, and silently keeping a conversation the
/// plugin asked to be temporary is the failure a refusal avoids.
#[test]
fn expires_in_on_an_existing_conversation_is_refused() {
    assert_eq!(
        query_expiry(&expiring_query(false, Some("5m")), at(1_700_000_000)),
        Err("`expires_in` applies only to a conversation the query creates".to_owned())
    );
}

#[test]
fn an_unparseable_expires_in_is_refused() {
    let error = query_expiry(&expiring_query(true, Some("soon")), at(1_700_000_000)).unwrap_err();

    assert!(
        error.starts_with(r#"invalid `expires_in` "soon": "#),
        "the message names the field and the value: {error}"
    );
}

/// Append a turn that ends in `response`, the way a query's turn does.
fn add_turn(stream: &mut ConversationStream, response: ChatResponse) {
    stream.start_turn(ChatRequest::from("Summarize"));
    stream
        .current_turn_mut()
        .add_chat_response(response)
        .build()
        .unwrap();
}

/// A stream of one turn per entry in `responses`, each ending in that response.
fn stream_of(responses: Vec<ChatResponse>) -> ConversationStream {
    let mut stream = ConversationStream::new_test();
    for response in responses {
        add_turn(&mut stream, response);
    }
    stream
}

/// A schema asking for a JSON object.
fn object_schema() -> Map<String, Value> {
    Map::from_iter([("type".to_owned(), json!("object"))])
}

#[test]
fn a_structured_query_replies_with_the_last_turns_data() {
    let mut events = stream_of(vec![ChatResponse::structured(json!({"turn": 1}))]);
    let before = last_request_id(&events);
    add_turn(&mut events, ChatResponse::structured(json!({"turn": 2})));

    assert_eq!(
        completed(
            Some("q1".to_owned()),
            "123".to_owned(),
            QueryOutcome::Finished,
            &events,
            before.as_ref(),
            Some(&object_schema()),
        ),
        HostToPlugin::QueryComplete(QueryCompleteResponse {
            id: Some("q1".to_owned()),
            conversation: "123".to_owned(),
            outcome: QueryOutcome::Finished,
            data: Some(json!({"turn": 2})),
            answer: None,
        })
    );
}

/// The turn that just ran answered in prose, so an earlier turn's data must not
/// be handed back in its place.
#[test]
fn a_structured_query_whose_turn_produced_no_data_fails() {
    let mut events = stream_of(vec![ChatResponse::structured(json!({"turn": 1}))]);
    let before = last_request_id(&events);
    add_turn(&mut events, ChatResponse::message("I would rather not."));

    assert_eq!(
        completed(
            Some("q1".to_owned()),
            "123".to_owned(),
            QueryOutcome::Finished,
            &events,
            before.as_ref(),
            Some(&object_schema()),
        ),
        HostToPlugin::Error(ErrorResponse {
            id: Some("q1".to_owned()),
            request: Some("query".to_owned()),
            message: "conversation 123: no structured data in the assistant's response".to_owned(),
        })
    );
}

/// A client stop that lands while MCP servers start or the model is looked up
/// ends the turn before its request is appended, leaving the previous turn's
/// data last in the conversation.
#[test]
fn a_structured_query_stopped_before_its_turn_started_fails() {
    let events = stream_of(vec![ChatResponse::structured(json!({"turn": 1}))]);
    let before = last_request_id(&events);

    assert_eq!(
        completed(
            Some("q1".to_owned()),
            "123".to_owned(),
            QueryOutcome::Stopped,
            &events,
            before.as_ref(),
            Some(&object_schema()),
        ),
        HostToPlugin::Error(ErrorResponse {
            id: Some("q1".to_owned()),
            request: Some("query".to_owned()),
            message: "conversation 123: the turn was stopped before it started".to_owned(),
        })
    );
}

/// A response cut off at the output token limit mid-object is recorded as its
/// raw text, which an object schema rules out as an answer.
#[test]
fn a_structured_query_whose_response_was_cut_short_fails() {
    // The query created the conversation, so there was no request before it.
    let events = stream_of(vec![ChatResponse::structured(json!(r#"{"summary": "sho"#))]);

    assert_eq!(
        completed(
            Some("q1".to_owned()),
            "123".to_owned(),
            QueryOutcome::Finished,
            &events,
            None,
            Some(&object_schema()),
        ),
        HostToPlugin::Error(ErrorResponse {
            id: Some("q1".to_owned()),
            request: Some("query".to_owned()),
            message: "conversation 123: the assistant's structured response is not valid JSON; it \
                      may have been cut off at the output token limit"
                .to_owned(),
        })
    );
}

#[test]
fn a_query_without_a_schema_replies_without_data() {
    let events = stream_of(vec![ChatResponse::structured(json!({"turn": 1}))]);

    assert_eq!(
        completed(
            None,
            "123".to_owned(),
            QueryOutcome::Finished,
            &events,
            None,
            None
        ),
        HostToPlugin::QueryComplete(QueryCompleteResponse {
            id: None,
            conversation: "123".to_owned(),
            outcome: QueryOutcome::Finished,
            data: None,
            answer: None,
        })
    );
}

#[test]
fn a_stopped_structured_query_replies_with_its_data_and_its_outcome() {
    let events = stream_of(vec![ChatResponse::structured(json!({"turn": 1}))]);

    assert_eq!(
        completed(
            Some("q1".to_owned()),
            "123".to_owned(),
            QueryOutcome::Stopped,
            &events,
            None,
            Some(&object_schema()),
        ),
        HostToPlugin::QueryComplete(QueryCompleteResponse {
            id: Some("q1".to_owned()),
            conversation: "123".to_owned(),
            outcome: QueryOutcome::Stopped,
            data: Some(json!({"turn": 1})),
            answer: None,
        })
    );
}

/// The answer is the turn's own last message, never an earlier turn's.
#[test]
fn a_query_replies_with_the_last_message_of_its_turn() {
    let mut events = stream_of(vec![ChatResponse::message("First turn.")]);
    let before = last_request_id(&events);
    events.start_turn(ChatRequest::from("Review this"));
    events
        .current_turn_mut()
        .add_chat_response(ChatResponse::message("Looking at it."))
        .add_chat_response(ChatResponse::reasoning("Two points to make."))
        .add_chat_response(ChatResponse::message("Done: two points."))
        .add_chat_response(ChatResponse::message("  \n"))
        .build()
        .unwrap();

    assert_eq!(
        completed(
            None,
            "123".to_owned(),
            QueryOutcome::Finished,
            &events,
            before.as_ref(),
            None,
        ),
        HostToPlugin::QueryComplete(QueryCompleteResponse {
            id: None,
            conversation: "123".to_owned(),
            outcome: QueryOutcome::Finished,
            data: None,
            answer: Some("Done: two points.".to_owned()),
        })
    );
}

/// A turn stopped before it started wrote nothing, so the message last in the
/// conversation belongs to an earlier turn.
#[test]
fn a_query_stopped_before_its_turn_started_has_no_answer() {
    let events = stream_of(vec![ChatResponse::message("First turn.")]);
    let before = last_request_id(&events);

    assert_eq!(
        completed(
            None,
            "123".to_owned(),
            QueryOutcome::Stopped,
            &events,
            before.as_ref(),
            None,
        ),
        HostToPlugin::QueryComplete(QueryCompleteResponse {
            id: None,
            conversation: "123".to_owned(),
            outcome: QueryOutcome::Stopped,
            data: None,
            answer: None,
        })
    );
}

#[test]
fn each_turn_ending_has_its_own_outcome() {
    assert_eq!(query_outcome(TurnEnding::Finished), QueryOutcome::Finished);
    assert_eq!(query_outcome(TurnEnding::Stopped), QueryOutcome::Stopped);
    assert_eq!(query_outcome(TurnEnding::Aborted), QueryOutcome::Aborted);
}

/// `jp <plugin> -h` without a terminal: a binary nobody approved is refused
/// before it runs, and once approved it answers.
///
/// The script writes a marker whenever it runs, so its absence proves it was
/// never spawned, `describe` included.
///
/// Unix only: on Windows a plugin is a `jp-*.exe`, which a test cannot write as
/// a script.
#[cfg(unix)]
#[test]
#[serial(env_vars)]
fn plugin_help_does_not_run_an_unapproved_binary() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempdir().unwrap();
    let bin = tmp.path().join("bin");
    let data = tmp.path().join("data");
    let marker = tmp.path().join("ran");
    fs::create_dir_all(&bin).unwrap();

    let script = bin.join("jp-titles");
    fs::write(
        &script,
        format!(
            r#"#!/bin/sh
# jp-plugin/v1 {{"protocol":1,"description":"Titles","command":["titles"]}}
: > {marker}
read -r msg
echo '{{"type":"describe","protocol":1,"name":"titles","version":"0.1.0","description":"Titles","command":["titles"],"help":"Usage: jp titles"}}'
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let _path = EnvVarGuard::set("PATH", bin.as_str());
    let _data = EnvVarGuard::set("JP_USER_DATA_DIR", data.as_str());
    let _offline = EnvVarGuard::set("JP_NO_PLUGIN_DOWNLOAD", "1");

    let workspace = Workspace::in_memory(tmp.path().join("workspace"));
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        None,
        tokio::runtime::Runtime::new().unwrap(),
        Globals {
            no_interactive: true,
            ..Globals::default()
        },
        AppConfig::new_test(),
        None,
        printer,
        Arc::new(ManualClock::default()),
    );
    let args = ["titles".to_owned(), "-h".to_owned()];

    let error = runtime.block_on(run_external(&args, &mut ctx)).unwrap_err();
    assert_eq!(
        error.message.as_deref(),
        Some(
            format!(
                "plugin `titles` at {script} is not approved. Approve it with `jp plugin approve \
                 {script}`, or set plugins.command.titles.run = \"allow\" in config."
            )
            .as_str()
        )
    );
    assert!(!marker.exists(), "the unapproved binary was never run");

    ApprovalStore::load()
        .record("titles", ApprovedPlugin {
            path: script.canonicalize_utf8().unwrap(),
            sha256: registry::sha256_file(&script).unwrap(),
            approved_at: Utc::now(),
            installed: false,
            manifest: None,
        })
        .unwrap();

    runtime.block_on(run_external(&args, &mut ctx)).unwrap();
    assert!(marker.exists(), "the approved binary answered describe");
}

/// A plugin that starts a worker, answers `init`, sends `exit`, and exits on
/// its own: the worker is stopped with it, not left running once `jp` returns.
///
/// Unix only: on Windows a plugin is a `jp-*.exe`, which a test cannot write as
/// a script.
/// `process_tree::tests` covers the tree on every platform.
#[cfg(unix)]
#[test]
fn a_worker_dies_with_a_plugin_that_exits_on_its_own() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempdir().unwrap();
    let script = tmp.path().join("jp-server");
    let pid_file = tmp.path().join("worker.pid");
    fs::write(
        &script,
        format!(
            r#"#!/bin/sh
sleep 600 &
echo $! > {pid_file}
read -r msg
echo '{{"type":"ready","protocol":1}}'
echo '{{"type":"exit","code":0}}'
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let root = tmp.path().join("workspace");
    let backend = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
    let workspace = Workspace::in_memory(&root);
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        Some(backend),
        tokio::runtime::Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
        Arc::new(ManualClock::default()),
    );

    runtime
        .block_on(run_plugin("server", &script, &[], &mut ctx))
        .unwrap();

    let worker: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // The killed worker is an orphan, reaped by init a moment later.
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_process_alive(worker) {
        assert!(Instant::now() < deadline, "the worker outlived its plugin");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A plugin that exits without sending `exit`, leaving behind a worker that
/// holds its stdout: the run ends, and the worker is stopped.
///
/// The host reads the plugin's messages until its stdout closes, and the worker
/// inherited it, so the messages end only once something kills the worker.
///
/// Unix only: on Windows a plugin is a `jp-*.exe`, which a test cannot write as
/// a script.
#[cfg(unix)]
#[test]
fn a_worker_holding_stdout_dies_with_a_plugin_that_exits_without_saying_so() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempdir().unwrap();
    let script = tmp.path().join("jp-quitter");
    let pid_file = tmp.path().join("worker.pid");
    fs::write(
        &script,
        format!(
            r#"#!/bin/sh
read -r msg
echo '{{"type":"ready","protocol":1}}'
sleep 600 &
echo $! > {pid_file}
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let root = tmp.path().join("workspace");
    let backend = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
    let workspace = Workspace::in_memory(&root);
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        Some(backend),
        tokio::runtime::Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
        Arc::new(ManualClock::default()),
    );

    // Bounded: a host that never notices the plugin exiting reads for as long
    // as the worker runs.
    let error = runtime
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(10),
                run_plugin("quitter", &script, &[], &mut ctx),
            )
            .await
        })
        .expect("the run ended once the plugin exited")
        .unwrap_err();

    assert_eq!(
        error.message.as_deref(),
        Some("plugin exited unexpectedly without sending exit message")
    );

    let worker: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // The killed worker is an orphan, reaped by init a moment later.
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_process_alive(worker) {
        assert!(Instant::now() < deadline, "the worker outlived its plugin");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A plugin that closes its stdin, starts a worker, and exits without reading
/// `init`: the host's write fails, and the worker is stopped all the same.
///
/// The argument is larger than any pipe buffer, so the write cannot complete
/// into the buffer before the plugin exits, and fails with a broken pipe every
/// time.
///
/// Unix only: on Windows a plugin is a `jp-*.exe`, which a test cannot write as
/// a script.
#[cfg(unix)]
#[test]
fn a_worker_dies_with_a_plugin_that_never_reads_init() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempdir().unwrap();
    let script = tmp.path().join("jp-launcher");
    let pid_file = tmp.path().join("worker.pid");

    // Stdin is closed before the worker starts, so the worker does not inherit
    // it and keep the host's write blocked.
    fs::write(
        &script,
        format!("#!/bin/sh\nexec 0<&-\nsleep 600 &\necho $! > {pid_file}\n"),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let root = tmp.path().join("workspace");
    let backend = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
    let workspace = Workspace::in_memory(&root);
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        Some(backend),
        tokio::runtime::Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
        Arc::new(ManualClock::default()),
    );

    let args = ["x".repeat(1024 * 1024)];
    let error = runtime
        .block_on(run_plugin("launcher", &script, &args, &mut ctx))
        .unwrap_err();

    // Prefix only: the rest is the operating system's wording for a broken
    // pipe.
    let message = error.message.unwrap_or_default();
    assert!(message.starts_with("failed to send init: "), "{message}");

    let worker: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // The killed worker is an orphan, reaped by init a moment later.
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_process_alive(worker) {
        assert!(Instant::now() < deadline, "the worker outlived its plugin");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Write a test plugin script `jp-{name}` into `dir` and return its executable
/// path.
#[cfg(unix)]
fn script_plugin(dir: &Utf8Path, name: &str, sh: &str, _powershell: &str) -> Utf8PathBuf {
    use std::os::unix::fs::PermissionsExt as _;

    let path = dir.join(format!("jp-{name}"));
    fs::write(&path, format!("#!/bin/sh\n{sh}")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();

    path
}

/// Write a test plugin script `jp-{name}` into `dir` and return its executable
/// path.
///
/// Writes a `.bat` wrapper that invokes PowerShell on a companion `.ps1`
/// script, since `cmd.exe`'s `set /p` truncates long protocol lines.
#[cfg(windows)]
fn script_plugin(dir: &Utf8Path, name: &str, _sh: &str, powershell: &str) -> Utf8PathBuf {
    let path = dir.join(format!("jp-{name}.bat"));
    fs::write(dir.join(format!("jp-{name}.ps1")), powershell).unwrap();
    fs::write(
        &path,
        "@echo off\r\npowershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \
         \"%~dpn0.ps1\"\r\n",
    )
    .unwrap();

    path
}

/// Mock provider that yields a partial message and then hangs, notifying
/// `parked` once the turn's streaming loop polls past the initial events.
#[cfg(unix)]
struct ParkedProvider {
    parked: Arc<Notify>,
}

#[cfg(unix)]
impl jp_llm::Provider for ParkedProvider {
    async fn model_details(&self, name: &Name) -> Result<ModelDetails, LlmError> {
        Ok(ModelDetails::empty(ModelIdConfig {
            provider: ProviderId::Test,
            name: name.clone(),
        }))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        let events: [Result<Event, StreamError>; 2] =
            [Ok(Event::message(0, "Partial")), Ok(Event::flush(0))];

        let parked = Arc::clone(&self.parked);
        let tail = stream::poll_fn(move |_| {
            parked.notify_one();
            Poll::Pending
        });

        Ok(Box::pin(stream::iter(events).chain(tail)))
    }
}

/// Run a plugin that sends `query` followed by `follow_up`, and return the
/// host's reply to the query.
///
/// When `press_once_parked` is set, sends a host interrupt signal as soon as
/// the notification fires.
#[cfg(unix)]
fn reply_to_query(
    provider: Arc<dyn DynProvider>,
    follow_up: &str,
    press_once_parked: Option<Arc<Notify>>,
) -> String {
    let (workspace, _id, fs, tmp) = workspace_with_drafts();
    let reply = tmp.path().join("reply");
    let root_key = root_key(workspace.root());

    let script = script_plugin(
        tmp.path(),
        "asker",
        &format!(
            r#"read -r msg
echo '{{"type":"ready","protocol":17}}'
echo '{{"type":"query","id":"q","root_key":"{root_key}","conversation":"jp-c17000000000","content":"Summarize"}}'
{follow_up}
while read -r msg; do
  case "$msg" in
    *'"id":"q"'*) printf '%s' "$msg" > {reply}; break ;;
  esac
done
echo '{{"type":"exit","code":0}}'
"#
        ),
        "",
    );

    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        Some(fs),
        tokio::runtime::Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
        Arc::new(ManualClock::default()),
    );
    ctx.providers = Arc::new(FixedProvider(provider));

    let (router, signals) = {
        let _runtime = runtime.enter();
        test_router()
    };
    ctx.signals = router;

    let presser = press_once_parked.map(|parked| {
        thread::spawn(move || {
            block_on(async {
                parked.notified().await;
                signals.interrupt().await;
            });
        })
    });

    runtime
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(10),
                run_plugin("asker", &script, &[], &mut ctx),
            )
            .await
        })
        .expect("the turn ended; a hang here means the stop never reached it")
        .unwrap();

    if let Some(presser) = presser {
        presser.join().unwrap();
    }

    fs::read_to_string(&reply).expect("the plugin received a reply to its query")
}

/// `reply`, the host's answer to a query, without its `answer`.
///
/// A plugin's interrupt races the provider's first message, so whether the
/// stopped turn holds one depends on which arrives first.
#[cfg(unix)]
fn without_answer(reply: &str) -> Value {
    let mut reply: Value = serde_json::from_str(reply).unwrap();
    reply.as_object_mut().unwrap().remove("answer");

    reply
}

#[cfg(unix)]
#[test]
fn a_turn_that_finishes_is_reported_as_finished() {
    let reply = reply_to_query(Arc::new(MockProvider::with_message("Done.")), "", None);

    assert_eq!(
        reply,
        r#"{"type":"query_complete","id":"q","conversation":"jp-c17000000000","outcome":"finished","answer":"Done."}"#
    );
}

#[cfg(unix)]
#[test]
fn a_turn_the_plugin_stops_is_reported_as_stopped() {
    let provider = Arc::new(ParkedProvider {
        parked: Arc::new(Notify::new()),
    });

    let reply = reply_to_query(
        provider,
        r#"echo '{"type":"interrupt","conversation":"jp-c17000000000","action":"stop"}'"#,
        None,
    );

    assert_eq!(
        without_answer(&reply),
        json!({
            "type": "query_complete",
            "id": "q",
            "conversation": "jp-c17000000000",
            "outcome": "stopped"
        })
    );
}

/// Host Ctrl-C is routed to the active turn's interrupt handler rather than the
/// plugin, so `outcome` is how the plugin learns the turn was stopped.
#[cfg(unix)]
#[test]
fn a_turn_stopped_at_the_hosts_terminal_is_reported_as_stopped() {
    let parked = Arc::new(Notify::new());
    let provider = Arc::new(ParkedProvider {
        parked: Arc::clone(&parked),
    });

    let reply = reply_to_query(provider, "", Some(parked));

    // The stop lands once the provider has streamed its partial message, which
    // the stopped turn keeps.
    assert_eq!(
        reply,
        r#"{"type":"query_complete","id":"q","conversation":"jp-c17000000000","outcome":"stopped","answer":"Partial"}"#
    );
}

#[cfg(unix)]
#[test]
fn a_turn_the_plugin_aborts_is_reported_as_aborted() {
    let provider = Arc::new(ParkedProvider {
        parked: Arc::new(Notify::new()),
    });

    let reply = reply_to_query(
        provider,
        r#"echo '{"type":"interrupt","conversation":"jp-c17000000000","action":"abort"}'"#,
        None,
    );

    assert_eq!(
        without_answer(&reply),
        json!({
            "type": "query_complete",
            "id": "q",
            "conversation": "jp-c17000000000",
            "outcome": "aborted"
        })
    );
}

/// Provider wrapper that blocks on a [`Barrier`] until two requests arrive
/// concurrently, proving both turns execute in parallel rather than serially.
#[cfg(unix)]
struct BarrierProvider {
    inner: MockProvider,
    meet: Barrier,
}

#[cfg(unix)]
impl Provider for BarrierProvider {
    async fn model_details(&self, name: &Name) -> Result<ModelDetails, LlmError> {
        Provider::model_details(&self.inner, name).await
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Provider::models(&self.inner).await
    }

    async fn chat_completion_stream(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        self.meet.wait().await;
        Provider::chat_completion_stream(&self.inner, model, query).await
    }
}

/// Write `.jp/config.toml` for the checkout at `root`.
///
/// Configures `assistant.name`, attaches `attachment`, and registers an
/// optional MCP probe server that writes its working directory to `mcp-cwd` and
/// exits.
#[cfg(unix)]
fn write_root_config(root: &Utf8Path, name: &str, attachment: &str) {
    fs::write(
        root.join(".jp/config.toml"),
        format!(
            r#"[assistant]
name = "{name}"
model.id = "anthropic/test"

[conversation]
attachments = ["file:{attachment}"]

[conversation.title.generate]
auto = false

[conversation.turn_summary.generate]
auto = false

[conversation.tools.'*']
run = "ask"

[conversation.tools.probe]
source = "mcp.probe"
enable = true

[providers.mcp.probe]
type = "stdio"
command = "sh"
arguments = ["-c", "pwd -P > mcp-cwd"]
optional = true
"#
        ),
    )
    .unwrap();
}

/// Extract `(content, resources)` pairs for every chat request sent to the
/// provider, sorted by content.
#[cfg(unix)]
fn turns_sent(requests: &[ChatQuery]) -> Vec<(String, Vec<(String, String)>)> {
    let mut sent: Vec<_> = requests
        .iter()
        .flat_map(|query| query.thread.events.iter())
        .filter_map(ConversationEvent::as_chat_request)
        .map(|request| {
            let resources = request
                .resources
                .iter()
                .map(|resource| {
                    let text = resource.content.as_text().unwrap_or_default();
                    (resource.uri.as_str().to_owned(), text.to_owned())
                })
                .collect();

            (request.content.clone(), resources)
        })
        .collect();
    sent.sort();

    sent
}

/// Return the sorted title slugs of conversations projected under
/// `<root>/.jp/conversations`.
#[cfg(unix)]
fn projected_titles(root: &Utf8Path) -> Vec<String> {
    let mut titles: Vec<_> = root
        .join(".jp/conversations")
        .read_dir_utf8()
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_owned())
        .map(|name| {
            name.split_once('-')
                .map_or_default(|(_, title)| title.to_owned())
        })
        .collect();
    titles.sort();

    titles
}

/// Verify concurrent turns in two roots each use their own root's config,
/// attachments, MCP working directory, and conversation projection.
///
/// Both roots contain `one.md` and `two.md` with distinct contents while
/// configuring different attachments, so each turn's attached URI proves which
/// root's config ran and its text proves which root's files were read.
#[cfg(unix)]
#[test]
#[serial(env_vars)]
fn turns_in_two_roots_run_concurrently_in_their_own_roots() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let feature = checkouts.add("feature-x");
    write_root_config(&main, "Main", "one.md");
    write_root_config(&feature, "Feature", "two.md");
    fs::write(main.join("one.md"), "one in main").unwrap();
    fs::write(main.join("two.md"), "two in main").unwrap();
    fs::write(feature.join("one.md"), "one in feature-x").unwrap();
    fs::write(feature.join("two.md"), "two in feature-x").unwrap();

    let bin = checkouts.path("bin");
    fs::create_dir_all(&bin).unwrap();
    let replies = checkouts.path("replies");
    let (main_key, feature_key) = (root_key(&main), root_key(&feature));

    // Wait for the first conversation to be created plus >100 ms so the second
    // conversation ID (0.1 s granularity) does not collide.
    let script = script_plugin(
        &bin,
        "asker",
        &format!(
            r#"read -r msg
echo '{{"type":"ready","protocol":17}}'
echo '{{"type":"query","id":"a","root_key":"{main_key}","content":"asked in main","new":true,"title":"In main"}}'
answered=0
while [ "$answered" -lt 2 ] && read -r msg; do
  case "$msg" in
    *'"type":"created","id":"a"'*)
      sleep 0.2
      echo '{{"type":"query","id":"b","root_key":"{feature_key}","content":"asked in feature-x","new":true,"title":"In feature-x"}}' ;;
    *'"type":"query_complete"'*|*'"type":"error"'*)
      printf '%s\n' "$msg" >> {replies}
      answered=$((answered + 1)) ;;
  esac
done
echo '{{"type":"exit","code":0}}'
"#
        ),
        "",
    );

    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    let (provider, requests) = MockProvider::with_message("Done.").capturing_requests();
    ctx.providers = Arc::new(FixedProvider(Arc::new(BarrierProvider {
        inner: provider,
        meet: Barrier::new(2),
    })));

    let ran = tokio::runtime::Runtime::new().unwrap().block_on(async {
        tokio::time::timeout(
            Duration::from_secs(30),
            run_plugin("asker", &script, &[], &mut ctx),
        )
        .await
    });
    let answered = fs::read_to_string(&replies).unwrap_or_default();
    ran.unwrap_or_else(|_| panic!("the turns never met at the provider; answered: {answered}"))
        .unwrap();

    let mut outcomes: Vec<_> = answered
        .lines()
        .map(|line| match serde_json::from_str(line).unwrap() {
            HostToPlugin::QueryComplete(done) => (done.id, done.outcome, done.answer),
            other => panic!("expected a finished turn, got {other:?}"),
        })
        .collect();
    outcomes.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(outcomes, [
        (
            Some("a".to_owned()),
            QueryOutcome::Finished,
            Some("Done.".to_owned())
        ),
        (
            Some("b".to_owned()),
            QueryOutcome::Finished,
            Some("Done.".to_owned())
        ),
    ]);

    assert_eq!(turns_sent(&requests.lock().unwrap()), [
        ("asked in feature-x".to_owned(), vec![(
            "file:///two.md".to_owned(),
            "two in feature-x".to_owned()
        )]),
        ("asked in main".to_owned(), vec![(
            "file:///one.md".to_owned(),
            "one in main".to_owned()
        )]),
    ]);

    assert_eq!(
        fs::read_to_string(main.join("mcp-cwd")).unwrap(),
        format!("{main}\n")
    );
    assert_eq!(
        fs::read_to_string(feature.join("mcp-cwd")).unwrap(),
        format!("{feature}\n")
    );

    assert_eq!(projected_titles(&main), ["in-main"]);
    assert_eq!(projected_titles(&feature), ["in-feature-x"]);
}

#[cfg(unix)]
#[test]
#[serial(env_vars)]
fn read_config_loads_from_target_root() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let feature = checkouts.add("feature-x");
    write_root_config(&main, "Main", "one.md");
    write_root_config(&feature, "Feature", "two.md");

    let bin = checkouts.path("bin");
    fs::create_dir_all(&bin).unwrap();
    let replies = checkouts.path("replies");
    let (main_key, feature_key) = (root_key(&main), root_key(&feature));

    let script = script_plugin(
        &bin,
        "reader",
        &format!(
            r#"read -r msg
echo '{{"type":"ready","protocol":17}}'
echo '{{"type":"read_config","id":"a","root_key":"{feature_key}","path":"assistant.name"}}'
read -r msg
printf '%s\n' "$msg" >> {replies}
echo '{{"type":"read_config","id":"b","root_key":"{main_key}","path":"assistant.name","reload":true}}'
read -r msg
printf '%s\n' "$msg" >> {replies}
echo '{{"type":"exit","code":0}}'
"#
        ),
        "",
    );

    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(run_plugin("reader", &script, &[], &mut ctx))
        .unwrap();

    assert_eq!(
        fs::read_to_string(&replies).unwrap(),
        r#"{"type":"config","id":"a","path":"assistant.name","data":"Feature"}
{"type":"config","id":"b","path":"assistant.name","data":"Main"}
"#
    );
}

/// A request omitting `root_key` returns an error without terminating the
/// plugin session.
#[cfg(unix)]
#[test]
fn a_request_without_a_root_key_is_refused_and_the_plugin_carries_on() {
    let tmp = tempdir().unwrap();
    let reply = tmp.path().join("reply");
    let script = script_plugin(
        tmp.path(),
        "dated",
        &format!(
            r#"read -r msg
echo '{{"type":"ready","protocol":16}}'
echo '{{"type":"read_config","id":"c"}}'
read -r msg
printf '%s' "$msg" > {reply}
echo '{{"type":"exit","code":0}}'
"#
        ),
        "",
    );

    let root = tmp.path().join("workspace");
    let backend = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
    let workspace = Workspace::in_memory(&root);
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        Some(backend),
        tokio::runtime::Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
        Arc::new(ManualClock::default()),
    );

    runtime
        .block_on(run_plugin("dated", &script, &[], &mut ctx))
        .unwrap();

    assert_eq!(
        fs::read_to_string(&reply).unwrap(),
        r#"{"type":"error","id":"c","request":"read_config","message":"this plugin sent a request without `root_key` to identify the target workspace root. Update the plugin for this version of `jp`."}"#
    );
}

#[test]
#[serial(env_vars)]
fn a_late_title_is_stored_through_the_root_its_turn_ran_in() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let feature = checkouts.add("feature-x");

    // Conversation exists only in the feature root's `.jp` directory.
    let id = make_id(1_700_000_000);
    FsStorageBackend::new(&feature.join(".jp"))
        .unwrap()
        .write_test_conversation(&id, &Conversation::default());

    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    let mut roots = Roots::new(&ctx);
    let (late, _arrivals) = LateWrites::new();

    late.store(&mut roots, &mut ctx, RootArrival {
        root_key: root_key(&feature),
        arrival: Arrival::Title(ArrivedTitle {
            conversation: id,
            title: "Rust or Python".to_owned(),
        }),
    });

    // Reload from disk through the feature root.
    let mut in_feature = roots.enter(&mut ctx, &root_key(&feature)).unwrap();
    refresh_conversations(&mut in_feature.workspace);
    let handle = in_feature.workspace.acquire_conversation(&id).unwrap();
    assert_eq!(
        in_feature
            .workspace
            .metadata(&handle)
            .unwrap()
            .title
            .as_deref(),
        Some("Rust or Python")
    );
}

/// Timing and shutdown budget observations from
/// [`shut_down_a_plugin_ignoring_shutdown`].
struct IgnoredShutdown {
    took: Duration,
    claimed_while_running: Option<Duration>,
    claimed_afterwards: Option<Duration>,
}

/// Run the plugin `stubborn`, which ignores `Shutdown`, under `config`, and
/// request a shutdown once it is running.
fn shut_down_a_plugin_ignoring_shutdown(config: AppConfig) -> IgnoredShutdown {
    let tmp = tempdir().unwrap();
    let started = tmp.path().join("started");

    // Reads `init` and never reads stdin again, so the `Shutdown` it is sent
    // goes unanswered.
    let script = script_plugin(
        tmp.path(),
        "stubborn",
        &format!(
            r#"read -r msg
echo '{{"type":"ready","protocol":1}}'
: > {started}
sleep 600
"#
        ),
        &format!(
            r#"$null = [Console]::In.ReadLine()
[Console]::Out.WriteLine('{{"type":"ready","protocol":1}}')
[IO.File]::WriteAllText('{started}', '')
Start-Sleep -Seconds 600
"#
        ),
    );

    let root = tmp.path().join("workspace");
    let backend = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
    let workspace = Workspace::in_memory(&root);
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        Some(backend),
        tokio::runtime::Runtime::new().unwrap(),
        Globals::default(),
        config,
        None,
        printer,
        Arc::new(ManualClock::default()),
    );

    // Requested once the plugin is running, the way a SIGTERM would be.
    let shutdown = ctx.signals.shutdown_token();
    let budgets = ctx.shutdown_budgets.clone();
    let requested = Arc::new(Mutex::new(None));
    {
        let requested = Arc::clone(&requested);
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !started.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            *requested.lock().unwrap() = Some((Instant::now(), budgets.longest()));
            shutdown.cancel();
        });
    }

    runtime
        .block_on(run_plugin("stubborn", &script, &[], &mut ctx))
        .unwrap();

    let (requested, claimed_while_running) =
        requested.lock().unwrap().expect("shutdown was requested");

    IgnoredShutdown {
        took: requested.elapsed(),
        claimed_while_running,
        claimed_afterwards: ctx.shutdown_budgets.longest(),
    }
}

#[test]
fn a_plugin_ignoring_shutdown_is_killed_after_the_configured_grace() {
    let mut config = AppConfig::new_test();
    config.plugins.command.defaults.shutdown_timeout_secs = 0;

    let shown = shut_down_a_plugin_ignoring_shutdown(config);

    assert!(
        shown.took < Duration::from_secs(3),
        "killed {:?} after shutdown was requested",
        shown.took
    );
    // 0s plugin grace + 5s turn grace + 2s margin.
    assert_eq!(shown.claimed_while_running, Some(Duration::from_secs(7)));
    assert_eq!(shown.claimed_afterwards, None);
}

#[test]
fn a_plugin_ignoring_shutdown_is_killed_after_its_own_grace() {
    let mut partial = PartialAppConfig::new_test();
    for assignment in [
        "plugins.command.*.shutdown_timeout_secs=5",
        "plugins.command.stubborn.shutdown_timeout_secs=0",
        "plugins.command.patient.shutdown_timeout_secs=3600",
    ] {
        partial
            .assign(assignment.parse::<KvAssignment>().unwrap())
            .unwrap();
    }
    let config = build(partial).unwrap();

    let shown = shut_down_a_plugin_ignoring_shutdown(config);

    assert!(
        shown.took < Duration::from_secs(3),
        "killed {:?} after shutdown was requested",
        shown.took
    );
    assert_eq!(shown.claimed_while_running, Some(Duration::from_secs(7)));
}

#[test]
fn a_shutdown_request_waits_for_the_plugin_to_stop() {
    let tmp = tempdir().unwrap();
    let started = tmp.path().join("started");
    let stopped = tmp.path().join("stopped");

    let script = script_plugin(
        tmp.path(),
        "careful",
        &format!(
            r#"read -r msg
echo '{{"type":"ready","protocol":1}}'
: > {started}
read -r msg
sleep 0.2
echo "$msg" > {stopped}
echo '{{"type":"exit","code":0}}'
"#
        ),
        &format!(
            r#"$null = [Console]::In.ReadLine()
[Console]::Out.WriteLine('{{"type":"ready","protocol":1}}')
[IO.File]::WriteAllText('{started}', '')
$msg = [Console]::In.ReadLine()
Start-Sleep -Milliseconds 200
[IO.File]::WriteAllText('{stopped}', $msg + "`n")
[Console]::Out.WriteLine('{{"type":"exit","code":0}}')
"#
        ),
    );

    let root = tmp.path().join("workspace");
    let backend = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
    let workspace = Workspace::in_memory(&root);
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        Some(backend),
        tokio::runtime::Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
        Arc::new(ManualClock::default()),
    );

    let budgets = ctx.shutdown_budgets.clone();

    // Requested once the plugin is running, the way a SIGTERM would be.
    //
    // A PowerShell plugin can take well over 10s to start on a loaded Windows
    // runner. Shutdown requested before then lands while the plugin is still
    // starting, and the grace can run out before it writes `stopped`, so the
    // wait is generous and a plugin that never starts fails the test as such.
    let shutdown = ctx.signals.shutdown_token();
    let claimed_while_running = Arc::new(Mutex::new(None));
    let started_in_time = Arc::new(AtomicBool::new(false));
    {
        let shutdown = shutdown.clone();
        let budgets = budgets.clone();
        let claimed = Arc::clone(&claimed_while_running);
        let started_in_time = Arc::clone(&started_in_time);
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !started.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            started_in_time.store(started.exists(), Ordering::Release);
            *claimed.lock().unwrap() = budgets.longest();
            shutdown.cancel();
        });
    }

    runtime
        .block_on(until_shutdown(
            run_plugin("careful", &script, &[], &mut ctx),
            &shutdown,
            &budgets,
        ))
        .unwrap();

    assert!(
        started_in_time.load(Ordering::Acquire),
        "the plugin did not start within 60s"
    );
    assert_eq!(
        fs::read_to_string(&stopped).unwrap(),
        "{\"type\":\"shutdown\"}\n"
    );
    // 5s default plugin grace + 5s turn grace + 2s margin.
    assert_eq!(
        *claimed_while_running.lock().unwrap(),
        Some(Duration::from_secs(12))
    );
    assert_eq!(budgets.longest(), None);
}

#[test]
fn a_plugin_the_default_policy_denies_is_refused_before_it_is_installed() {
    let mut plugins = AppConfig::new_test().plugins;
    plugins.command.defaults.run = RunPolicy::Deny;

    assert_eq!(
        check_not_denied("serve-web", &plugins).map_err(|e| e.message.unwrap_or_default()),
        Err(
            "plugin `serve-web` is denied by configuration (plugins.command.'*'.run = \"deny\")"
                .to_owned()
        )
    );

    plugins
        .command
        .insert("serve-web".to_owned(), CommandPluginConfig {
            run: Some(RunPolicy::Allow),
            checksum: None,
            shutdown_timeout_secs: None,
            options: MergeableMap::default(),
        });

    assert_eq!(
        check_not_denied("serve-web", &plugins).map_err(|e| e.message.unwrap_or_default()),
        Ok(())
    );
}

#[test]
fn a_plugin_run_gets_its_grace_and_its_turns_grace_to_shut_down() {
    // 30s plugin grace + 5s turn grace + 2s margin.
    assert_eq!(
        shutdown_budget(Duration::from_secs(30)),
        Duration::from_secs(37)
    );
}

struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[tokio::test(start_paused = true)]
async fn a_shutdown_request_stops_the_turns_still_running() {
    let running = RunningTurns::default();
    let mut interrupts = running.register(make_id(1));
    let (acted, action) = oneshot::channel();

    let mut turns = JoinSet::new();
    turns.spawn(async move {
        drop(acted.send(interrupts.next().await));
    });

    let shutdown = CancellationToken::new();
    {
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            shutdown.cancel();
        });
    }

    let started = tokio::time::Instant::now();
    tokio::time::timeout(
        Duration::from_mins(10),
        finish_turns(&mut turns, &running, &shutdown, Duration::from_secs(5)),
    )
    .await
    .expect("the turn ended once it was asked to stop");

    assert_eq!(action.await.unwrap(), Some(InterruptAction::Stop));
    assert_eq!(started.elapsed(), Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn a_turn_that_does_not_stop_is_aborted_after_its_grace() {
    let running = RunningTurns::default();
    let interrupts = running.register(make_id(1));
    let dropped = Arc::new(AtomicBool::new(false));

    let mut turns = JoinSet::new();
    {
        let held = (DropFlag(Arc::clone(&dropped)), interrupts);
        turns.spawn(async move {
            let _held = held;
            std::future::pending::<()>().await;
        });
    }

    let shutdown = CancellationToken::new();
    shutdown.cancel();

    let started = tokio::time::Instant::now();
    tokio::time::timeout(
        Duration::from_mins(10),
        finish_turns(&mut turns, &running, &shutdown, Duration::from_secs(5)),
    )
    .await
    .expect("the turn was aborted");

    assert_eq!(started.elapsed(), Duration::from_secs(5));
    assert!(turns.is_empty());
    assert!(dropped.load(Ordering::Acquire));
}

#[tokio::test(start_paused = true)]
async fn a_turn_is_waited_for_while_no_shutdown_is_requested() {
    let running = RunningTurns::default();
    let mut interrupts = running.register(make_id(1));
    let (ended, interrupted) = oneshot::channel();

    // Takes an hour, far past the grace a stopped turn gets.
    let mut turns = JoinSet::new();
    turns.spawn(async move {
        tokio::time::sleep(Duration::from_hours(1)).await;
        drop(ended.send(interrupts.try_next()));
    });

    let shutdown = CancellationToken::new();
    let started = tokio::time::Instant::now();
    finish_turns(&mut turns, &running, &shutdown, Duration::from_secs(5)).await;

    assert_eq!(started.elapsed(), Duration::from_hours(1));
    assert_eq!(interrupted.await.unwrap(), None);
}

#[test]
fn a_describe_answer_is_compared_with_the_manifest_field_by_field() {
    let manifest = Manifest {
        protocol: 1,
        description: "Titles".to_owned(),
        command: vec!["titles".to_owned()],
    };

    assert_eq!(manifest_differences(&manifest, &manifest), [] as [&str; 0]);
    assert_eq!(
        manifest_differences(&manifest, &Manifest {
            protocol: 2,
            command: vec!["other".to_owned()],
            ..manifest.clone()
        }),
        ["protocol", "command"]
    );
}

/// A script plugin whose `describe` answer claims another command than its
/// manifest: the host refuses the answer rather than choosing between them.
///
/// Unix only: on Windows a plugin is a `jp-*.exe`, which a test cannot write as
/// a script.
/// `a_describe_answer_is_compared_with_the_manifest_field_by_field` covers the
/// comparison on every platform.
#[cfg(unix)]
#[test]
fn a_describe_answer_that_disagrees_with_the_manifest_is_refused() {
    use crate::cmd::plugin::discovery::{Location, ManifestState, read_manifest};

    let tmp = tempdir().unwrap();
    let path = tmp.path().join("jp-titles");
    fs::write(
        &path,
        r#"#!/bin/sh
# jp-plugin/v1 {"protocol":1,"description":"Titles","command":["titles"]}
read -r msg
echo '{"type":"describe","protocol":1,"name":"titles","version":"0.1.0","description":"Titles","command":["other"],"help":"Usage"}'
"#,
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let plugin = LocalPlugin {
        name: "titles".to_owned(),
        manifest: read_manifest(&path),
        path: path.clone(),
        location: Location::Path,
    };
    assert!(matches!(plugin.manifest, ManifestState::Valid(_)));

    let error = describe(&plugin, &CancellationToken::new()).unwrap_err();

    assert_eq!(
        error.message.as_deref(),
        Some(
            format!(
                "the plugin `titles` at {path} describes itself differently from its manifest \
                 (command), so it does not run"
            )
            .as_str()
        )
    );
}

/// A plugin that starts a worker, answers `describe`, and then keeps running:
/// asking it to describe itself returns, and takes the worker with it.
///
/// Unix only: on Windows a plugin is a `jp-*.exe`, which a test cannot write as
/// a script.
/// `process_tree::tests` covers the tree on every platform.
#[cfg(unix)]
#[test]
fn describing_a_plugin_stops_everything_it_started() {
    use std::{os::unix::fs::PermissionsExt as _, sync::mpsc};

    let tmp = tempdir().unwrap();
    let path = tmp.path().join("jp-titles");
    let pid_file = tmp.path().join("worker.pid");
    fs::write(
        &path,
        format!(
            r#"#!/bin/sh
sleep 60 &
echo $! > {pid_file}
read -r msg
echo '{{"type":"describe","protocol":1,"name":"titles","version":"0.1.0","description":"Titles","command":["titles"],"help":"Usage"}}'
sleep 60
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();

    // On a thread, so a describe that waits on the plugin fails the test
    // instead of hanging it.
    let (tx, rx) = mpsc::channel();
    let binary = path.clone();
    thread::spawn(move || drop(tx.send(describe_plugin(&binary, &CancellationToken::new()))));

    let answer = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("describe returned rather than waiting on the plugin");
    assert_eq!(answer.map(|a| a.name).as_deref(), Some("titles"));

    let worker: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // The killed worker is an orphan, reaped by init a moment later.
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_process_alive(worker) {
        assert!(Instant::now() < deadline, "the worker outlived describe");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A plugin that starts a worker and never answers: cancelling the describe, as
/// Ctrl-C does, stops it and the worker, and reports the call as interrupted.
///
/// Unix only: on Windows a plugin is a `jp-*.exe`, which a test cannot write as
/// a script.
#[cfg(unix)]
#[test]
fn a_cancelled_describe_stops_everything_the_plugin_started() {
    use std::{os::unix::fs::PermissionsExt as _, sync::mpsc};

    use crate::cmd::plugin::discovery::{Location, ManifestState};

    let tmp = tempdir().unwrap();
    let path = tmp.path().join("jp-slow");
    let pid_file = tmp.path().join("worker.pid");
    fs::write(
        &path,
        format!("#!/bin/sh\nsleep 60 &\necho $! > {pid_file}\nsleep 60\n"),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();

    let plugin = LocalPlugin {
        name: "slow".to_owned(),
        path,
        location: Location::Path,
        manifest: ManifestState::Missing,
    };

    let cancel = CancellationToken::new();
    let (tx, rx) = mpsc::channel();
    {
        let cancel = cancel.clone();
        thread::spawn(move || {
            let result = describe(&plugin, &cancel).map_err(|e| (e.code.get(), e.message));
            drop(tx.send(result));
        });
    }

    // Cancelled once the plugin is running, and before it could answer.
    let deadline = Instant::now() + Duration::from_secs(10);
    let worker: u32 = loop {
        if let Ok(pid) = fs::read_to_string(&pid_file)
            && let Ok(pid) = pid.trim().parse()
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "the plugin never started");
        thread::sleep(Duration::from_millis(20));
    };
    cancel.cancel();

    let result = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("describe returned rather than waiting on the plugin");
    assert_eq!(result.unwrap_err(), (130, Some("Interrupted".to_owned())));

    let deadline = Instant::now() + Duration::from_secs(10);
    while is_process_alive(worker) {
        assert!(Instant::now() < deadline, "the worker outlived the cancel");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A registry with the official `serve` group and nothing under it.
fn serve_group() -> Registry {
    Registry {
        version: 1,
        plugins: [("serve".to_owned(), RegistryPlugin {
            id: "serve".to_owned(),
            description: "JP server components".to_owned(),
            official: true,
            repository: None,
            kind: PluginKind::CommandGroup { suggests: vec![] },
        })]
        .into_iter()
        .collect(),
    }
}

fn needs(line: &str, registry: &Registry) -> bool {
    let args: Vec<String> = line.split(' ').map(ToOwned::to_owned).collect();
    let route = routing::route(&args, &[], Some(registry));
    needs_registry(&args, &route)
}

/// A command published under a group after the cache was written routes to the
/// group, which knows nothing of it: only a fresh registry can.
#[test]
fn an_unknown_command_under_a_group_needs_the_registry() {
    let registry = serve_group();

    assert!(needs("serve http-api", &registry));
    assert!(needs("serve http-api --port 1", &registry));
}

/// The group itself, and its help, are answered from the cache.
#[test]
fn a_group_or_its_help_does_not_need_the_registry() {
    let registry = serve_group();

    assert!(!needs("serve", &registry));
    assert!(!needs("serve -h", &registry));
    assert!(!needs("serve --help", &registry));
}

#[test]
fn a_command_nothing_claims_needs_the_registry() {
    assert!(needs("frobnicate", &serve_group()));
}

/// Running a plugin installed on this machine never reaches the network.
#[test]
fn a_command_an_installed_plugin_claims_does_not_need_the_registry() {
    use crate::cmd::plugin::discovery::{Location, ManifestState};

    let local = [LocalPlugin {
        name: "webui".to_owned(),
        path: "/bin/jp-webui".into(),
        location: Location::Path,
        manifest: ManifestState::Valid(Manifest {
            protocol: 1,
            description: "Web UI".to_owned(),
            command: vec!["serve".to_owned(), "web".to_owned()],
        }),
    }];
    let args = vec!["serve".to_owned(), "web".to_owned()];
    let registry = serve_group();

    let route = routing::route(&args, &local, Some(&registry));

    assert!(!needs_registry(&args, &route));
}

/// A third-party command entry, which claims nothing and only feeds hints.
fn third_party(id: &str) -> RegistryPlugin {
    RegistryPlugin {
        id: id.to_owned(),
        description: format!("{id} plugin"),
        official: false,
        repository: Some(format!("https://example.com/{id}")),
        kind: PluginKind::default(),
    }
}

/// The group's route, and the third-party entry its error names, for `line`.
fn group_hint(line: &str, registry: &Registry) -> (usize, Option<String>) {
    let args: Vec<String> = line.split(' ').map(ToOwned::to_owned).collect();
    let Ok(Route::Group { consumed, .. }) = routing::route(&args, &[], Some(registry)) else {
        panic!("`{line}` should route to the group");
    };

    let hint = third_party_below(&args, consumed, Some(registry)).map(|(key, _)| key.to_owned());
    (consumed, hint)
}

/// A third-party command under an official group is named in the error, the way
/// one at the root is, and still claims nothing: the command routes to the
/// group.
#[test]
fn a_third_party_command_under_a_group_is_named() {
    let mut registry = serve_group();
    registry
        .plugins
        .insert("serve metrics".to_owned(), third_party("metrics"));

    assert_eq!(
        group_hint("serve metrics", &registry),
        (1, Some("serve metrics".to_owned()))
    );
    assert_eq!(group_hint("serve http-api", &registry), (1, None));
}

/// An entry at or above the group's own path is not what was typed.
#[test]
fn a_third_party_entry_above_the_group_is_not_named() {
    let mut registry = serve_group();
    let group = registry.plugins.remove("serve").unwrap();
    registry.plugins.insert("tools serve".to_owned(), group);
    registry
        .plugins
        .insert("tools".to_owned(), third_party("tools"));

    assert_eq!(group_hint("tools serve web", &registry), (2, None));
}

#[test]
fn the_third_party_hint_says_where_the_plugin_comes_from() {
    assert_eq!(
        third_party_hint("serve metrics", &third_party("metrics")),
        "\n  `jp serve metrics` is provided by the third-party plugin `metrics` \
         (https://example.com/metrics).\n  Install it with `jp plugin install metrics`."
    );
}

#[test]
fn a_plugin_logs_fields_are_forwarded_as_compact_json() {
    let log = LogMessage {
        level: "info".to_owned(),
        message: "Turn ended.".to_owned(),
        fields: Map::from_iter([
            ("chat".to_owned(), json!("direct:1")),
            ("run_ms".to_owned(), json!(5200)),
        ]),
    };

    assert_eq!(
        log_fields(&log).as_deref(),
        Some(r#"{"chat":"direct:1","run_ms":5200}"#)
    );
}

#[test]
fn a_plugin_log_without_fields_forwards_none() {
    let log = LogMessage {
        level: "info".to_owned(),
        message: "Turn ended.".to_owned(),
        fields: Map::new(),
    };

    assert_eq!(log_fields(&log), None);
}
