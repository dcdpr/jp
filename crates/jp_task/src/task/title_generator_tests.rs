use std::sync::Arc;

use jp_conversation::Conversation;

use super::*;

/// A workspace holding one conversation titled `title`, and that conversation's
/// id.
fn workspace_with_title(title: &str) -> (Workspace, ConversationId) {
    let mut workspace = Workspace::in_memory("root");

    let lock = workspace
        .create_and_lock_conversation(
            Conversation::default(),
            Arc::new(AppConfig::new_test()),
            None,
        )
        .expect("the in-memory workspace creates a conversation");
    let id = lock.id();

    let mut conv = lock.into_mut();
    conv.update_metadata(|m| m.title = Some(title.to_owned()));
    conv.flush()
        .expect("the in-memory backend accepts the write");

    // `sync` acquires the lock itself and skips when it is already held, which
    // would make every assertion below pass without the write being attempted.
    drop(conv);

    (workspace, id)
}

/// The task under test, carrying whatever `update_title` would have left on it.
fn task(id: ConversationId, title: Option<&str>) -> Box<TitleGeneratorTask> {
    let cfg = AppConfig::new_test();

    Box::new(TitleGeneratorTask {
        conversation_id: id,
        // The same resolution `TitleGeneratorTask::new` performs, minus its
        // provider preflight, which would fail without credentials.
        model: jp_llm::title::resolve_model(&cfg, None),
        providers: cfg.providers.llm.clone(),
        events: ConversationStream::new_test(),
        title: title.map(str::to_owned),
        max_response_bytes: cfg.assistant.request.max_response_bytes.bytes(),
        is_tty: false,
    })
}

/// The title the workspace holds for `id`.
fn stored_title(workspace: &Workspace, id: ConversationId) -> Option<String> {
    let handle = workspace
        .acquire_conversation(&id)
        .expect("the conversation is in the index");

    workspace
        .metadata(&handle)
        .expect("the conversation's metadata loads")
        .title
        .clone()
}

#[test]
fn a_run_that_produced_no_title_leaves_the_existing_one_alone() {
    // `run` returns `Ok` both when the response carried no title and when the
    // task was cancelled, so `sync` is reached with `title: None` in each case.
    // A conversation reaches title generation with a title already set through
    // `stream.is_empty()`: an empty fork that was titled by hand.
    let (mut workspace, id) = workspace_with_title("Design notes");

    futures::executor::block_on(Task::sync(task(id, None), &mut workspace)).expect("sync succeeds");

    assert_eq!(
        stored_title(&workspace, id).as_deref(),
        Some("Design notes")
    );
}

#[test]
fn a_generated_title_replaces_the_existing_one() {
    // The other half of the contract, and what keeps the test above from
    // passing because `sync` writes nothing at all.
    let (mut workspace, id) = workspace_with_title("Design notes");

    futures::executor::block_on(Task::sync(task(id, Some("Generated")), &mut workspace))
        .expect("sync succeeds");

    assert_eq!(stored_title(&workspace, id).as_deref(), Some("Generated"));
}
