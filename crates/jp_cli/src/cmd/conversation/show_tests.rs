use std::sync::Arc;

use camino_tempfile::tempdir;
use chrono::{DateTime, Utc};
use jp_clock::ManualClock;
use jp_config::{
    AppConfig, Config as _,
    conversation::tool::{EnableConfig, PartialEnableConfig, PartialToolConfig, ToolConfig},
};
use jp_conversation::{Conversation, ConversationId};
use jp_printer::{OutputFormat, Printer, SharedBuffer};
use jp_storage::backend::FsStorageBackend;
use jp_workspace::{ConversationHandle, Workspace};
use serde_json::json;
use strip_ansi_escapes::strip_str;

use super::*;
use crate::Globals;

/// A context holding one conversation titled `title`, printing in `format` to
/// the returned buffer, and the handle `show` is given.
fn setup(title: &str, format: OutputFormat) -> (Ctx, SharedBuffer, ConversationHandle) {
    setup_with_config(title, format, AppConfig::new_test())
}

/// [`setup`], with the conversation created under `config`.
fn setup_with_config(
    title: &str,
    format: OutputFormat,
    config: AppConfig,
) -> (Ctx, SharedBuffer, ConversationHandle) {
    let tmp = tempdir().unwrap();
    let workspace = Workspace::in_memory(tmp.path());
    let (printer, out, _err) = Printer::memory(format);
    let mut ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        None,
        tokio::runtime::Runtime::new().unwrap(),
        Globals::default(),
        config,
        None,
        printer,
        Arc::new(ManualClock::default()),
    );

    let id = ConversationId::try_from(
        DateTime::<Utc>::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000),
    )
    .unwrap();
    let conversation = Conversation {
        title: Some(title.into()),
        ..Default::default()
    };
    ctx.workspace
        .create_conversation_with_id(id, conversation, ctx.config());
    let handle = ctx.workspace.acquire_conversation(&id).unwrap();

    (ctx, out, handle)
}

/// `jp conversation show` with no flags.
fn show() -> Show {
    Show {
        target: PositionalIds::default(),
    }
}

#[test]
fn a_terminal_shows_the_title_without_its_escapes() {
    let (mut ctx, out, handle) = setup("Evil\x1b[2J title", OutputFormat::TextPretty);

    show().run(&mut ctx, vec![handle]).unwrap();
    ctx.printer.flush();
    let raw = out.lock().clone();

    assert!(!raw.contains("\x1b[2J"), "raw: {raw:?}");
    assert!(strip_str(&raw).contains("Evil title"), "raw: {raw:?}");
}

#[test]
fn json_lists_where_the_conversation_is_stored() {
    let tmp = tempdir().unwrap();
    let fs = Arc::new(FsStorageBackend::new(&tmp.path().join(".jp")).unwrap());
    let id = ConversationId::try_from(
        DateTime::<Utc>::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000),
    )
    .unwrap();
    fs.write_test_conversation(&id, &Conversation::default());

    let mut workspace = Workspace::in_memory(tmp.path()).with_backend(Arc::clone(&fs));
    workspace.load_conversation_index();
    let handle = workspace.acquire_conversation(&id).unwrap();
    let (printer, out, _err) = Printer::memory(OutputFormat::Json);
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

    show().run(&mut ctx, vec![handle]).unwrap();
    ctx.printer.flush();
    let details: serde_json::Value = serde_json::from_str(&out.lock().clone()).unwrap();

    let dir = tmp
        .path()
        .join(".jp")
        .join("conversations")
        .join("10000000");
    assert_eq!(details["locations"], serde_json::json!([dir.as_str()]));
    assert_eq!(details["status"], serde_json::Value::Null);
}

#[test]
fn json_keeps_the_title_as_stored() {
    // Only a terminal is shown the filtered title: a machine reader gets the
    // data.
    let (mut ctx, out, handle) = setup("Evil\x1b[2J title", OutputFormat::Json);

    show().run(&mut ctx, vec![handle]).unwrap();
    ctx.printer.flush();
    let details: serde_json::Value = serde_json::from_str(&out.lock().clone()).unwrap();

    assert_eq!(details["title"], "Evil\u{1b}[2J title");
}

fn tool(partial: serde_json::Value) -> ToolConfig {
    let partial: PartialToolConfig = serde_json::from_value(partial).unwrap();
    ToolConfig::from_partial(partial, vec![]).unwrap()
}

#[test]
fn json_lists_the_enabled_tools_of_the_stored_config_by_name() {
    let mut config = AppConfig::new_test();
    let tools = &mut config.conversation.tools;
    tools.insert("fs_read_file".into(), tool(json!({"source": "builtin"})));
    tools.insert(
        "git_commit".into(),
        tool(json!({"source": "builtin", "enable": false})),
    );
    tools.insert(
        "cargo_check".into(),
        tool(json!({"source": "builtin", "enable": true})),
    );
    let (mut ctx, out, handle) = setup_with_config("Tools", OutputFormat::Json, config);

    // The invocation's config disagrees with the stored one, so only a list
    // read from the conversation passes.
    let mut invocation = AppConfig::new_test();
    invocation
        .conversation
        .tools
        .insert("lint".into(), tool(json!({"source": "builtin"})));
    ctx.swap_config(Arc::new(invocation));

    show().run(&mut ctx, vec![handle]).unwrap();
    ctx.printer.flush();
    let details: serde_json::Value = serde_json::from_str(&out.lock().clone()).unwrap();

    assert_eq!(details["tools"], json!(["cargo_check", "fs_read_file"]));
}

/// A tool without its own `enable` takes the `*` default, so a workspace that
/// disables tools by default lists only the ones it turns back on.
#[test]
fn json_applies_the_default_enable_state_to_tools_that_set_none() {
    let mut config = AppConfig::new_test();
    let tools = &mut config.conversation.tools;
    tools.defaults.enable =
        Some(EnableConfig::from_partial(PartialEnableConfig::OFF, vec![]).unwrap());
    tools.insert("fs_read_file".into(), tool(json!({"source": "builtin"})));
    tools.insert(
        "cargo_check".into(),
        tool(json!({"source": "builtin", "enable": true})),
    );
    let (mut ctx, out, handle) = setup_with_config("Tools", OutputFormat::Json, config);

    show().run(&mut ctx, vec![handle]).unwrap();
    ctx.printer.flush();
    let details: serde_json::Value = serde_json::from_str(&out.lock().clone()).unwrap();

    assert_eq!(details["tools"], json!(["cargo_check"]));
}
