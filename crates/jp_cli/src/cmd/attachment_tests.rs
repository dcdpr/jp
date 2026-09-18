use camino_tempfile::tempdir;
use clap::Parser as _;
use jp_config::{
    AppConfig, PartialAppConfig, PartialConfig as _,
    conversation::attachment::PartialAttachmentConfig,
    types::vec::{MergeableVec, MergedVec, MergedVecStrategy},
};
use jp_conversation::ConversationId;
use jp_printer::{OutputFormat, Printer};
use jp_workspace::Workspace;
use tokio::runtime::Runtime;
use url::Url;

use super::*;
use crate::{Globals, ctx::Ctx, error::Error};

/// An `mcp+…` attachment is the one kind that cannot resolve until its server
/// is running, so the query path holds it back until after the startup wait.
#[test]
fn only_mcp_attachments_wait_for_a_server() {
    let mcp = Url::parse("mcp+github-mcp-server+repo://owner/repo/contents/README.md").unwrap();
    assert!(needs_mcp_server(&mcp));

    for other in [
        "jp://17861332336",
        "file://./README.md",
        "https://example.com/page",
        "cmd://git?arg=diff",
    ] {
        let url = Url::parse(other).unwrap();
        assert!(
            !needs_mcp_server(&url),
            "{other} resolves without a running MCP server"
        );
    }
}

fn make_id(secs: u64) -> ConversationId {
    ConversationId::try_from(
        chrono::DateTime::<chrono::Utc>::UNIX_EPOCH + std::time::Duration::from_secs(secs),
    )
    .unwrap()
}

/// Build a `Ctx` whose workspace has no conversations indexed.
/// All `jp://` resolutions against this Ctx therefore exercise the
/// missing-conversation path.
fn empty_ctx() -> (Ctx, Runtime) {
    let tmp = tempdir().unwrap();
    let workspace = Workspace::in_memory(tmp.path().to_path_buf());

    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let runtime = Runtime::new().unwrap();
    let ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        None,
        Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
    );

    (ctx, runtime)
}

/// A listing's JSON shape is a property of the command, not of whether this
/// particular conversation happens to have anything attached.
/// The empty case previously took a `println` shortcut, which wraps prose in a
/// `{"message": ...}` envelope and left a consumer with no `details` at all.
#[test]
fn an_empty_listing_is_still_an_array_in_json() {
    let tmp = tempdir().unwrap();
    let workspace = Workspace::in_memory(tmp.path().to_path_buf());
    let (printer, out, _err) = Printer::memory(OutputFormat::Json);
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        None,
        Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
    );

    assert!(
        ctx.config().conversation.attachments.is_empty(),
        "the test config must carry no attachments"
    );

    ls::Ls {}.run(&mut ctx).unwrap();
    ctx.printer.flush();

    let parsed: serde_json::Value = serde_json::from_str(out.lock().trim()).unwrap();
    assert_eq!(parsed["details"], serde_json::json!([]));
    assert!(
        parsed.get("message").is_none(),
        "an outcome sentence would mean the prose shortcut ran: {parsed}"
    );
}

#[test]
fn register_attachment_returns_typed_missing_for_unknown_conversation() {
    let (ctx, runtime) = empty_ctx();
    let id = make_id(1_700_000_001);
    let uri = Url::parse(&format!("jp://{id}")).unwrap();

    let err = runtime
        .block_on(register_attachment(&ctx, uri.clone()))
        .expect_err("expected the missing-conversation variant");

    match err {
        Error::AttachmentConversationMissing {
            id: missing_id,
            uri: missing_uri,
        } => {
            assert_eq!(missing_id, id);
            assert_eq!(missing_uri, uri);
        }
        other => panic!("expected AttachmentConversationMissing, got {other:?}"),
    }
}

#[test]
fn load_conversation_attachments_skips_missing_references() {
    let (ctx, runtime) = empty_ctx();
    let first = Url::parse(&format!("jp://{}", make_id(1_700_000_002))).unwrap();
    let second = Url::parse(&format!("jp://{}", make_id(1_700_000_003))).unwrap();

    let groups = runtime
        .block_on(load_conversation_attachments(&ctx, vec![first, second]))
        .expect("missing references should not propagate as errors");

    // Both URLs point at conversations the workspace doesn't know about, so
    // both get warn-and-skipped. A skipped reference still holds its slot, so
    // the groups stay aligned with the URLs and carry no attachments.
    assert_eq!(groups.len(), 2);
    assert!(groups.iter().all(Vec::is_empty), "got {groups:?}");
}

#[test]
fn load_conversation_attachments_propagates_other_errors() {
    let (ctx, runtime) = empty_ctx();
    let id = make_id(1_700_000_004);
    // An invalid selector fails before the workspace lookup runs, so the
    // error is structural (not a missing-conversation condition) and must
    // surface to the caller.
    let bad_uri = Url::parse(&format!("jp://{id}?select=zzz")).unwrap();

    let err = runtime
        .block_on(load_conversation_attachments(&ctx, vec![bad_uri.clone()]))
        .expect_err("structural attachment errors should not be silently skipped");

    match err {
        Error::AttachmentFailed { uri, .. } => assert_eq!(uri, bad_uri),
        other => panic!("expected AttachmentFailed, got {other:?}"),
    }
}

/// `rm` is a subcommand, so it parses on its own rather than through the whole
/// CLI: its `attachments` field is private to its module.
#[derive(clap::Parser)]
struct RmCli {
    #[command(flatten)]
    rm: rm::Rm,
}

/// How a list merges is a property of the list, not of how many items it holds,
/// so dropping one item must leave the merge metadata where it was.
///
/// A bare list merges by appending, so a removal that replaced the configured
/// list with a bare one puts the removed attachment back the next time the
/// layer is merged.
#[test]
fn removing_an_attachment_keeps_the_lists_merge_metadata() {
    let keep = Url::parse("https://example.com/keep").unwrap();
    let drop = Url::parse("https://example.com/drop").unwrap();

    let mut partial = PartialAppConfig::default();
    partial.conversation.attachments = MergeableVec::Merged(MergedVec {
        value: vec![keep.clone().into(), drop.clone().into()],
        strategy: Some(MergedVecStrategy::Replace),
        dedup: Some(true),
        discard_when_merged: false,
    });

    let cli = RmCli::try_parse_from(["rm", drop.as_str()]).unwrap();
    let out = cli
        .rm
        .apply_cli_config(None, partial.clone(), None)
        .unwrap();

    // The positive control: without it, a list that was never filtered at all
    // would satisfy every assertion below.
    assert_eq!(out.conversation.attachments.len(), 1);

    match &out.conversation.attachments {
        MergeableVec::Merged(merged) => {
            assert_eq!(merged.strategy, Some(MergedVecStrategy::Replace));
            assert_eq!(merged.dedup, Some(true));
        }
        MergeableVec::Vec(_) => panic!("the list lost its merge metadata"),
    }
}

/// The consequence of the metadata above, through the same merge a stored
/// config delta runs when the conversation is loaded again.
#[test]
fn a_removed_attachment_does_not_come_back_when_the_layer_merges() {
    let keep = Url::parse("https://example.com/keep").unwrap();
    let drop = Url::parse("https://example.com/drop").unwrap();

    let mut partial = PartialAppConfig::default();
    partial.conversation.attachments = MergeableVec::Merged(MergedVec {
        value: vec![keep.clone().into(), drop.clone().into()],
        strategy: Some(MergedVecStrategy::Replace),
        dedup: Some(true),
        discard_when_merged: false,
    });

    let cli = RmCli::try_parse_from(["rm", drop.as_str()]).unwrap();
    let out = cli
        .rm
        .apply_cli_config(None, partial.clone(), None)
        .unwrap();

    partial.merge(&(), out).unwrap();

    let merged: Vec<_> = partial
        .conversation
        .attachments
        .iter()
        .map(|a| match a {
            PartialAttachmentConfig::Url(url) => url.clone(),
            other @ PartialAttachmentConfig::Object(_) => {
                panic!("the fixture stores URL attachments, got {other:?}")
            }
        })
        .collect();
    assert_eq!(merged, [keep]);
}

#[test]
fn register_attachment_failure_carries_uri_and_source() {
    let (ctx, runtime) = empty_ctx();
    // The `cmd` handler accepts the URI at `add` time and only spawns the
    // binary at `get` time, so a missing binary surfaces as a handler failure
    // carrying both the URI and the underlying spawn error.
    let uri = Url::parse("cmd://jp-definitely-missing-binary").unwrap();

    let err = runtime
        .block_on(register_attachment(&ctx, uri.clone()))
        .expect_err("spawning a missing binary should fail");

    match err {
        Error::AttachmentFailed {
            uri: failed_uri,
            source,
        } => {
            assert_eq!(failed_uri, uri);
            assert!(
                source.to_string().contains("jp-definitely-missing-binary"),
                "source should name the failing command, got: {source}"
            );
        }
        other => panic!("expected AttachmentFailed, got {other:?}"),
    }
}
