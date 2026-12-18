use std::{
    collections::BTreeMap,
    error::Error as StdError,
    fs,
    sync::{Arc, Mutex},
};

use camino_tempfile::{Utf8TempDir, tempdir};
use jp_attachment::{
    BoxedHandler, HANDLERS, Handler, HandlerFuture, distributed_slice, linkme, typetag,
};
use jp_clock::ManualClock;
use jp_config::{
    PartialAppConfig,
    conversation::attachment::AttachmentConfig,
    model::id::{PartialModelIdConfig, ProviderId},
    util::build,
};
use jp_conversation::{Compaction, ConversationId, SummaryPolicy, event::ChatResponse};
use jp_llm::{provider::mock::MockProvider, query::ChatQuery};
use jp_printer::{OutputFormat, Printer};
use jp_storage::backend::FsStorageBackend;
use jp_workspace::Workspace;
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use tokio::runtime::Runtime;

use super::*;
use crate::{
    Globals,
    bootstrap::ExecutionContext,
    cmd::query::{tests::test_support::query_from, thread::build_thread},
    ctx::tests::test_support::FixedProvider,
    tests::test_support::make_id,
};

/// A checkout of a workspace: a directory of files, and a context rooted there.
struct Checkout {
    dir: Utf8TempDir,
    ctx: Ctx,
    runtime: Runtime,
}

impl Checkout {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let workspace = Workspace::in_memory(dir.path().to_path_buf());
        let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
        let ctx = Ctx::new(
            ExecutionContext::for_workspace(&workspace),
            workspace,
            None,
            Runtime::new().unwrap(),
            Globals::default(),
            AppConfig::new_test(),
            None,
            printer,
            Arc::new(ManualClock::default()),
        );

        Self {
            dir,
            ctx,
            runtime: Runtime::new().unwrap(),
        }
    }

    fn write(&self, path: &str, content: &str) {
        fs::write(self.dir.path().join(path), content).unwrap();
    }

    /// Resolve the attachments of `request`, which starts the next turn of
    /// `stream`, with `attached` named by `--attach`.
    fn resolve(
        &self,
        config: &AppConfig,
        stream: &ConversationStream,
        attached: &[&str],
        request: &mut ChatRequest,
    ) -> Result<()> {
        let attached: Vec<Url> = attached
            .iter()
            .map(|url| Url::parse(url).unwrap())
            .collect();

        self.runtime.block_on(attach_declared(
            &self.ctx, config, stream, &attached, request,
        ))
    }

    /// The request that starts the next turn of `stream`, with its attachments
    /// resolved.
    fn request(
        &self,
        config: &AppConfig,
        stream: &ConversationStream,
        attached: &[&str],
    ) -> ChatRequest {
        let mut request = ChatRequest::from("hello");
        self.resolve(config, stream, attached, &mut request)
            .unwrap();

        request
    }
}

/// A config that declares `urls` as the conversation's attachments.
fn declaring(urls: &[&str]) -> AppConfig {
    let mut config = AppConfig::new_test();
    config.conversation.attachments = urls
        .iter()
        .map(|url| AttachmentConfig::Url(Url::parse(url).unwrap()))
        .collect();

    config
}

/// The URI and text of each resource on `request`, ordered by URI.
///
/// A glob's files come back in the order the directory walk finds them, which
/// differs between runs.
fn snapshots(request: &ChatRequest) -> Vec<(&str, &str)> {
    let mut snapshots: Vec<_> = request
        .resources
        .iter()
        .map(|resource| (resource.uri.as_str(), resource.content.as_text().unwrap()))
        .collect();
    snapshots.sort_unstable();

    snapshots
}

/// The declarations `select_unresolved` selects from `declared`, as declared.
fn selected(declared: &[&str], recorded: &[&str], attached: &[&str]) -> Vec<String> {
    let declared = declared
        .iter()
        .map(|url| Url::parse(url).unwrap())
        .collect();
    let recorded = recorded.iter().copied().collect();
    let attached = attached.iter().map(|&url| url.to_owned()).collect();

    select_unresolved(declared, &recorded, &attached)
        .into_iter()
        .map(|declaration| declaration.url.into())
        .collect()
}

#[test]
fn a_declaration_is_recorded_on_the_request_with_the_url_that_identifies_it() {
    let checkout = Checkout::new();
    checkout.write("notes.md", "The trip starts in Paris.");

    let request = checkout.request(
        &declaring(&["file:notes.md"]),
        &ConversationStream::new_test(),
        &[],
    );

    assert_eq!(request.resources, vec![Resource {
        metadata: Some(Map::from_iter([(
            "computer.jp/attachments".to_owned(),
            json!(["file:///notes.md"])
        )])),
        ..Resource::text("file:///notes.md", "The trip starts in Paris.").with_name("notes.md")
    }]);
}

/// The file changes after the first turn recorded it.
/// Resolving it for the second turn would attach the changed file.
#[test]
fn a_recorded_declaration_is_not_resolved_again() {
    let checkout = Checkout::new();
    let config = declaring(&["file:notes.md"]);
    checkout.write("notes.md", "day one");

    let mut stream = ConversationStream::new_test();
    stream.start_turn(checkout.request(&config, &stream, &[]));
    checkout.write("notes.md", "day two");

    let request = checkout.request(&config, &stream, &[]);

    assert_eq!(request.resources, vec![]);
}

#[test]
fn attaching_a_recorded_declaration_explicitly_resolves_it_again() {
    let checkout = Checkout::new();
    let config = declaring(&["file:notes.md"]);
    checkout.write("notes.md", "day one");

    let mut stream = ConversationStream::new_test();
    stream.start_turn(checkout.request(&config, &stream, &[]));
    checkout.write("notes.md", "day two");

    // `file://notes.md` is another spelling of the declaration.
    let request = checkout.request(&config, &stream, &["file://notes.md"]);

    assert_eq!(snapshots(&request), vec![("file:///notes.md", "day two")]);
}

/// Only the declaration that `--attach` names is resolved again.
#[test]
fn attaching_one_declaration_explicitly_leaves_the_others_recorded() {
    let checkout = Checkout::new();
    let config = declaring(&["file:notes.md", "file:todo.md"]);
    checkout.write("notes.md", "day one");
    checkout.write("todo.md", "pack");

    let mut stream = ConversationStream::new_test();
    stream.start_turn(checkout.request(&config, &stream, &[]));
    checkout.write("notes.md", "day two");
    checkout.write("todo.md", "unpack");

    let request = checkout.request(&config, &stream, &["file:todo.md"]);

    assert_eq!(snapshots(&request), vec![("file:///todo.md", "unpack")]);
}

#[test]
fn a_declaration_added_after_the_first_turn_is_resolved_on_the_next() {
    let checkout = Checkout::new();
    checkout.write("notes.md", "day one");
    checkout.write("todo.md", "pack");

    let mut stream = ConversationStream::new_test();
    stream.start_turn(checkout.request(&declaring(&["file:notes.md"]), &stream, &[]));

    let request = checkout.request(&declaring(&["file:notes.md", "file:todo.md"]), &stream, &[]);

    assert_eq!(snapshots(&request), vec![("file:///todo.md", "pack")]);
}

/// A glob is resolved once, to the files it matches then.
#[test]
fn a_file_that_starts_matching_a_recorded_glob_is_not_attached() {
    let checkout = Checkout::new();
    let config = declaring(&["file:*.md"]);
    checkout.write("notes.md", "day one");

    let mut stream = ConversationStream::new_test();
    let first = checkout.request(&config, &stream, &[]);
    assert_eq!(snapshots(&first), vec![("file:///notes.md", "day one")]);
    stream.start_turn(first);
    checkout.write("todo.md", "pack");

    let request = checkout.request(&config, &stream, &[]);

    assert_eq!(request.resources, vec![]);
}

#[test]
fn attaching_a_recorded_glob_explicitly_resolves_the_files_it_matches_now() {
    let checkout = Checkout::new();
    let config = declaring(&["file:*.md"]);
    checkout.write("notes.md", "day one");

    let mut stream = ConversationStream::new_test();
    stream.start_turn(checkout.request(&config, &stream, &[]));
    checkout.write("todo.md", "pack");

    let request = checkout.request(&config, &stream, &["file:*.md"]);

    assert_eq!(snapshots(&request), vec![
        ("file:///notes.md", "day one"),
        ("file:///todo.md", "pack"),
    ]);
    assert_eq!(request.attached_declarations().collect::<Vec<_>>(), vec![
        "file:///*.md",
        "file:///*.md"
    ]);
}

/// A declaration that resolved to nothing left no resource to name it.
#[test]
fn a_declaration_that_resolved_to_nothing_is_resolved_again() {
    let checkout = Checkout::new();
    let config = declaring(&["file:notes.md"]);

    let mut stream = ConversationStream::new_test();
    let first = checkout.request(&config, &stream, &[]);
    assert_eq!(first.resources, vec![]);
    stream.start_turn(first);
    checkout.write("notes.md", "day two");

    let request = checkout.request(&config, &stream, &[]);

    assert_eq!(snapshots(&request), vec![("file:///notes.md", "day two")]);
}

/// A path and a glob that matches it resolve to one file in the same turn.
#[test]
fn two_declarations_of_one_file_record_one_resource_that_lists_both() {
    let checkout = Checkout::new();
    checkout.write("notes.md", "day one");

    let request = checkout.request(
        &declaring(&["file:notes.md", "file:*.md"]),
        &ConversationStream::new_test(),
        &[],
    );

    assert_eq!(snapshots(&request), vec![("file:///notes.md", "day one")]);
    assert_eq!(request.attached_declarations().collect::<Vec<_>>(), vec![
        "file:///notes.md",
        "file:///*.md"
    ]);
}

/// A stored config can hold one declaration under several spellings.
#[test]
fn a_declaration_repeated_under_another_spelling_is_resolved_once() {
    let checkout = Checkout::new();
    fs::create_dir(checkout.dir.path().join("docs")).unwrap();
    checkout.write("docs/notes.md", "day one");

    // In `file://docs/notes.md`, `Url::parse` places `docs` in the host.
    let request = checkout.request(
        &declaring(&[
            "file:docs/notes.md",
            "file:docs/notes.md",
            "file://docs/notes.md",
        ]),
        &ConversationStream::new_test(),
        &[],
    );

    assert_eq!(snapshots(&request), vec![(
        "file:///docs/notes.md",
        "day one"
    )]);
    assert_eq!(request.attached_declarations().collect::<Vec<_>>(), vec![
        "file:///docs/notes.md"
    ]);
}

/// A file declaration is rooted at the workspace, so the snapshot recorded in
/// one checkout names the declaration in every other.
/// The second checkout holds a different `notes.md`, which resolving the
/// declaration there would attach.
#[test]
fn a_conversation_continued_from_a_second_checkout_reads_no_file() {
    let config = declaring(&["file:notes.md"]);

    let first = Checkout::new();
    first.write("notes.md", "first checkout");
    let mut stream = ConversationStream::new_test();
    stream.start_turn(first.request(&config, &stream, &[]));

    let second = Checkout::new();
    second.write("notes.md", "second checkout");

    let request = second.request(&config, &stream, &[]);

    assert_eq!(request.resources, vec![]);
}

/// A turn summary hides that turn's attached resources from the assistant,
/// while the declaration stays recorded so the next request neither resends nor
/// re-resolves it.
#[test]
fn a_summarized_turn_keeps_its_attachment_out_of_later_requests() {
    let checkout = Checkout::new();
    let config = declaring(&["file:notes.md"]);
    checkout.write("notes.md", "day one");

    let mut stream = ConversationStream::new_test();
    stream.start_turn(checkout.request(&config, &stream, &[]));
    stream
        .current_turn_mut()
        .add_chat_response(ChatResponse::message("Noted."))
        .build()
        .unwrap();
    stream.add_compaction(
        Compaction::new(0, 0).with_summary(SummaryPolicy::generated("The user shared notes.")),
    );
    checkout.write("notes.md", "day two");

    let request = checkout.request(&config, &stream, &[]);
    assert_eq!(request.resources, vec![]);

    stream.start_turn(request);
    let sent = build_thread(stream, &config.assistant)
        .unwrap()
        .into_parts()
        .events;
    let sent: Vec<_> = sent
        .iter()
        .filter_map(ConversationEvent::as_chat_request)
        .map(|request| (request.content.as_str(), request.resources.len()))
        .collect();

    assert_eq!(sent, vec![
        (
            "[Summary of the earlier part of this conversation. The messages after it are still \
             in your context.]",
            0
        ),
        ("hello", 0),
    ]);
}

/// A request sent again arrives with the resources of the turn it replaces.
/// An earlier turn names the declaration too, so the request's own resource is
/// the only reason to resolve it.
#[test]
fn a_request_sent_again_resolves_the_attachments_it_held() {
    let checkout = Checkout::new();
    let config = declaring(&["file:notes.md"]);
    checkout.write("notes.md", "day one");

    let mut stream = ConversationStream::new_test();
    stream.start_turn(checkout.request(&config, &stream, &[]));

    let mut request = ChatRequest::from("hello again");
    request.attach(
        "file:///notes.md",
        Resource::text("file:///notes.md", "day two").with_name("notes.md"),
    );
    checkout.write("notes.md", "day three");

    checkout
        .resolve(&config, &stream, &[], &mut request)
        .unwrap();

    assert_eq!(snapshots(&request), vec![("file:///notes.md", "day three")]);
}

#[test]
fn a_request_sent_again_drops_a_resource_that_is_no_longer_declared() {
    let checkout = Checkout::new();
    checkout.write("notes.md", "day one");

    let mut request = ChatRequest::from("hello again");
    request.attach(
        "file:///notes.md",
        Resource::text("file:///notes.md", "day one").with_name("notes.md"),
    );

    checkout
        .resolve(
            &declaring(&[]),
            &ConversationStream::new_test(),
            &[],
            &mut request,
        )
        .unwrap();

    assert_eq!(request.resources, vec![]);
}

/// The conversations these declarations name are not in the workspace.
#[test]
fn a_declaration_of_a_missing_conversation_is_skipped() {
    let checkout = Checkout::new();
    let first = format!("jp://{}", make_id(1_700_000_002));
    let second = format!("jp://{}", make_id(1_700_000_003));

    let request = checkout.request(
        &declaring(&[&first, &second]),
        &ConversationStream::new_test(),
        &[],
    );

    assert_eq!(request.resources, vec![]);
}

/// An invalid selector fails before the workspace lookup, so it is not the
/// missing-conversation case that is skipped.
#[test]
fn a_declaration_that_fails_to_resolve_fails_the_turn() {
    let checkout = Checkout::new();
    checkout.write("notes.md", "day one");
    let invalid = format!("jp://{}?select=zzz", make_id(1_700_000_004));

    let mut request = ChatRequest::from("hello");
    let error = checkout
        .resolve(
            &declaring(&["file:notes.md", &invalid]),
            &ConversationStream::new_test(),
            &[],
            &mut request,
        )
        .unwrap_err();

    match error {
        Error::AttachmentFailed { uri, .. } => assert_eq!(uri.as_str(), invalid),
        other => panic!("expected AttachmentFailed, got {other:?}"),
    }
    assert_eq!(request, ChatRequest::from("hello"));
}

/// A request received by the provider: its message text and resource
/// [`snapshots`].
type Sent<'a> = (&'a str, Vec<(&'a str, &'a str)>);

/// Run `jp query <args>` on `ctx`, continuing `conversation` when one is given.
fn run_query(ctx: &mut Ctx, conversation: Option<ConversationId>, args: &[&str]) {
    let handle = conversation.map(|id| ctx.workspace.acquire_conversation(&id).unwrap());
    let query = query_from(args).unwrap();

    Runtime::new()
        .unwrap()
        .block_on(query.run(ctx, handle, false))
        .unwrap();
}

/// A context for running `jp query` in the workspace at `root`, declaring
/// `attachments`, with a provider that records every request it receives.
fn query_ctx(root: &Utf8Path, attachments: &[&str]) -> (Ctx, Arc<Mutex<Vec<ChatQuery>>>) {
    let storage = Arc::new(
        FsStorageBackend::new(&root.join(".jp"))
            .unwrap()
            .with_user_storage(&root.join("user"), None, "abc")
            .unwrap(),
    );
    let workspace = Workspace::in_memory(root).with_backend(Arc::clone(&storage));

    let mut partial = PartialAppConfig::new_test();
    partial.assistant.model.id = PartialModelIdConfig {
        provider: Some(ProviderId::Test),
        name: Some("mock".parse().unwrap()),
    }
    .into();
    let mut config = build(partial).unwrap();
    config.conversation.attachments = declaring(attachments).conversation.attachments;

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let mut ctx = Ctx::new(
        ExecutionContext::for_workspace(&workspace),
        workspace,
        Some(storage),
        Runtime::new().unwrap(),
        Globals::default(),
        config,
        None,
        printer,
        Arc::new(ManualClock::default()),
    );
    let (provider, requests) = MockProvider::with_message("Noted.").capturing_requests();
    ctx.providers = Arc::new(FixedProvider(Arc::new(provider)));

    (ctx, requests)
}

/// Each request the provider received, as the chat requests of its thread.
fn sent(requests: &[ChatQuery]) -> Vec<Vec<Sent<'_>>> {
    requests
        .iter()
        .map(|query| {
            query
                .thread
                .events
                .iter()
                .filter_map(ConversationEvent::as_chat_request)
                .map(|request| (request.content.as_str(), snapshots(request)))
                .collect()
        })
        .collect()
}

/// The attached file changes between queries.
/// Every request sent to the provider keeps the first query's message and
/// resource snapshot, while `--attach` records the updated file on the new
/// turn.
#[test]
fn a_changed_attachment_leaves_the_messages_already_sent_unchanged() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("notes.md"), "day one").unwrap();
    let (mut ctx, requests) = query_ctx(root, &["file:notes.md"]);

    run_query(&mut ctx, None, &["--new", "What day is it?"]);
    let id = *ctx.workspace.conversations().next().unwrap().0;
    fs::write(root.join("notes.md"), "day two").unwrap();
    run_query(&mut ctx, Some(id), &["And now?"]);
    run_query(&mut ctx, Some(id), &[
        "--attach",
        "file:notes.md",
        "Read it again.",
    ]);

    let requests = requests.lock().unwrap();

    assert_eq!(sent(&requests), vec![
        vec![("What day is it?", vec![("file:///notes.md", "day one")])],
        vec![
            ("What day is it?", vec![("file:///notes.md", "day one")]),
            ("And now?", vec![]),
        ],
        vec![
            ("What day is it?", vec![("file:///notes.md", "day one")]),
            ("And now?", vec![]),
            ("Read it again.", vec![("file:///notes.md", "day two")]),
        ],
    ]);
}

/// An excluded file is left out of every pattern declared beside it, so it is
/// neither sent nor stored in the conversation.
#[test]
fn an_excluded_file_is_neither_sent_nor_stored() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("docs")).unwrap();
    fs::write(root.join("docs/public.md"), "public").unwrap();
    fs::write(root.join("docs/private.md"), "private").unwrap();
    let (mut ctx, requests) = query_ctx(root, &[
        "file:docs/*.md",
        "file:docs/private.md?exclude=true",
    ]);

    run_query(&mut ctx, None, &["--new", "Summarize the docs."]);

    assert_eq!(sent(&requests.lock().unwrap()), vec![vec![(
        "Summarize the docs.",
        vec![("file:///docs/public.md", "public")]
    )]]);

    let id = *ctx.workspace.conversations().next().unwrap().0;
    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let stored = ctx.workspace.events(&handle).unwrap();
    let stored: Vec<_> = stored
        .iter()
        .filter_map(ConversationEvent::as_chat_request)
        .map(snapshots)
        .collect();

    assert_eq!(stored, vec![vec![("file:///docs/public.md", "public")]]);
}

/// The number of times each `lookup` search ran, by its URL.
static LOOKUPS: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// The number of times the `lookup` search `url` ran.
fn lookups(url: &str) -> usize {
    LOOKUPS.lock().unwrap().get(url).copied().unwrap_or(0)
}

/// An attachment handler for searches, registered in the test binary under the
/// `lookup` scheme.
///
/// `lookup://search/<name>?hit=<a>&hit=<b>` resolves to one resource per `hit`,
/// with the URI `lookup://item/<hit>`, so a resource URI never equals the URL
/// of the search that found it.
/// Every search that runs is counted in [`LOOKUPS`].
#[derive(Debug, Clone, Default, Hash, Serialize, Deserialize)]
struct Lookup(Vec<String>);

#[distributed_slice(HANDLERS)]
#[linkme(crate = linkme)]
static LOOKUP: fn() -> BoxedHandler = lookup_handler;

fn lookup_handler() -> BoxedHandler {
    (Box::new(Lookup::default()) as Box<dyn Handler>).into()
}

#[typetag::serde(name = "test_lookup")]
impl Handler for Lookup {
    fn scheme(&self) -> &'static str {
        "lookup"
    }

    fn canonical(&self, uri: &Url) -> std::result::Result<Url, Box<dyn StdError + Send + Sync>> {
        Ok(uri.clone())
    }

    fn add<'a>(&'a mut self, uri: &'a Url, _: &'a Utf8Path) -> HandlerFuture<'a, ()> {
        Box::pin(async move {
            self.0.push(uri.to_string());

            Ok(())
        })
    }

    fn remove<'a>(&'a mut self, uri: &'a Url) -> HandlerFuture<'a, ()> {
        Box::pin(async move {
            self.0.retain(|search| search != uri.as_str());

            Ok(())
        })
    }

    fn list(&self) -> HandlerFuture<'_, Vec<Url>> {
        Box::pin(async move {
            let mut urls = vec![];
            for search in &self.0 {
                urls.push(Url::parse(search)?);
            }

            Ok(urls)
        })
    }

    fn get<'a>(&'a self, _: &'a Utf8Path) -> HandlerFuture<'a, Vec<Resource>> {
        Box::pin(async move {
            let mut resources = vec![];
            for search in &self.0 {
                *LOOKUPS.lock().unwrap().entry(search.clone()).or_default() += 1;

                let url = Url::parse(search)?;
                for (_, hit) in url.query_pairs().filter(|(key, _)| key == "hit") {
                    resources.push(Resource::text(
                        format!("lookup://item/{hit}"),
                        format!("Item {hit}."),
                    ));
                }
            }

            Ok(resources)
        })
    }
}

/// A search is one declaration.
/// Each item it finds is a resource with a URI of its own, which lists the
/// search as the declaration it was resolved for.
#[test]
fn a_search_records_each_item_it_finds_under_the_items_own_uri() {
    let checkout = Checkout::new();
    let search = "lookup://search/fruit?hit=kiwi&hit=mango";

    let request = checkout.request(&declaring(&[search]), &ConversationStream::new_test(), &[]);

    assert_eq!(snapshots(&request), vec![
        ("lookup://item/kiwi", "Item kiwi."),
        ("lookup://item/mango", "Item mango."),
    ]);
    assert_eq!(request.attached_declarations().collect::<Vec<_>>(), vec![
        search, search
    ]);
}

/// Recorded resources carry their item URIs rather than the search URL, and
/// list the search declaration in metadata so the search is not run again.
#[test]
fn a_recorded_search_is_not_run_again() {
    let checkout = Checkout::new();
    let search = "lookup://search/recorded?hit=kiwi";
    let config = declaring(&[search]);

    let mut stream = ConversationStream::new_test();
    stream.start_turn(checkout.request(&config, &stream, &[]));

    let request = checkout.request(&config, &stream, &[]);

    assert_eq!(request.resources, vec![]);
    assert_eq!(lookups(search), 1);
}

/// A search that found nothing left no resource to list it.
#[test]
fn a_search_that_found_nothing_is_run_again() {
    let checkout = Checkout::new();
    let search = "lookup://search/nothing";
    let config = declaring(&[search]);

    let mut stream = ConversationStream::new_test();
    let first = checkout.request(&config, &stream, &[]);
    assert_eq!(first.resources, vec![]);
    stream.start_turn(first);

    let request = checkout.request(&config, &stream, &[]);

    assert_eq!(request.resources, vec![]);
    assert_eq!(lookups(search), 2);
}

#[test]
fn declarations_are_selected_in_declaration_order() {
    assert_eq!(
        selected(
            &["cmd://date", "file:notes.md", "https://example.com/"],
            &["file:///notes.md"],
            &[],
        ),
        vec!["cmd://date", "https://example.com/"]
    );
}
