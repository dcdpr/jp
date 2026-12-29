use std::{fs, time::Duration};

use camino_tempfile::tempdir;
use chrono::{DateTime, Utc};
use jp_clock::ManualClock;
use jp_config::AppConfig;
use jp_conversation::Conversation;
use jp_plugin::message::{OptionalId, ReadConfigRequest};
use jp_printer::{OutputFormat, Printer};
use jp_test::env_var::EnvVarGuard;
use serial_test::serial;
use tokio::runtime::Runtime;

use self::test_support::Checkouts;
use super::*;
use crate::Globals;

#[path = "test_support.rs"]
pub(crate) mod test_support;

/// Extract and sort `RootInfo` entries by directory name because registry order
/// depends on timestamps.
fn listed(response: HostToPlugin) -> Vec<RootInfo> {
    let HostToPlugin::Roots(mut roots) = response else {
        panic!("expected a roots response, got {response:?}");
    };
    roots.data.sort_by(|a, b| a.name.cmp(&b.name));

    roots.data
}

#[test]
#[serial(env_vars)]
fn entering_a_root_puts_its_state_in_the_context_until_the_guard_drops() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let feature = checkouts.add("feature-x");
    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    let mut roots = Roots::new(&ctx);

    {
        let in_root = roots.enter(&mut ctx, &root_key(&feature)).unwrap();

        assert_eq!(in_root.workspace.root(), feature);
        assert_eq!(in_root.storage_path(), Some(feature.join(".jp").as_path()));
        assert_eq!(in_root.exec.root, feature);
        assert_eq!(in_root.exec.config_cwd(), feature);
        assert_eq!(in_root.exec.child_cwd(), Some(feature.as_path()));
    }

    assert_eq!(ctx.workspace.root(), main);
    assert_eq!(ctx.storage_path(), Some(main.join(".jp").as_path()));
    assert_eq!(ctx.exec.root, main);
    assert_eq!(ctx.exec.child_cwd(), Some(main.as_path()));
}

#[test]
#[serial(env_vars)]
fn a_root_is_opened_once_and_kept() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let feature = checkouts.add("feature-x");
    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    let mut roots = Roots::new(&ctx);
    let key = root_key(&feature);

    let created = {
        let mut in_root = roots.enter(&mut ctx, &key).unwrap();
        let config = in_root.config();

        in_root
            .workspace
            .create_conversation(Conversation::default(), config)
    };

    let in_root = roots.enter(&mut ctx, &key).unwrap();
    assert!(in_root.workspace.acquire_conversation(&created).is_ok());
    drop(in_root);

    assert!(
        ctx.workspace.acquire_conversation(&created).is_err(),
        "launch root workspace should not contain the conversation"
    );
}

/// A plugin that reads from every root must not change which checkout `jp -w
/// recent` selects.
#[test]
#[serial(env_vars)]
fn entering_a_root_leaves_its_last_used_unchanged() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let feature = checkouts.add("feature-x");
    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    let mut roots = Roots::new(&ctx);
    let key = root_key(&feature);

    // Set `last_used` months in the past so `upsert_root` would rewrite the
    // entry rather than skipping it as recently refreshed.
    let file = ctx
        .user_storage_path()
        .unwrap()
        .join(format!("roots/{key}.json"));
    let entry = RootEntry {
        path: feature,
        last_used: DateTime::<Utc>::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
    };
    fs::write(&file, serde_json::to_string(&entry).unwrap()).unwrap();

    drop(roots.enter(&mut ctx, &key).unwrap());

    let stored: RootEntry = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(stored, entry);
}

#[test]
#[serial(env_vars)]
fn entering_the_launch_root_leaves_the_context_as_it_is() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    let mut roots = Roots::new(&ctx);

    let in_root = roots.enter(&mut ctx, &root_key(&main)).unwrap();

    assert_eq!(in_root.workspace.root(), main);
    assert_eq!(in_root.exec.child_cwd(), Some(main.as_path()));
}

#[test]
#[serial(env_vars)]
fn a_request_that_names_no_root_is_refused() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    let mut roots = Roots::new(&ctx);

    let error = roots.enter(&mut ctx, "").err();

    assert_eq!(
        error.as_deref(),
        Some(
            "this plugin sent a request without `root_key` to identify the target workspace root. \
             Update the plugin for this version of `jp`."
        )
    );
}

#[test]
#[serial(env_vars)]
fn unknown_root_key_is_refused() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let elsewhere = checkouts.path("elsewhere");
    fs::create_dir_all(elsewhere.join(".jp")).unwrap();
    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    let mut roots = Roots::new(&ctx);
    let key = root_key(&elsewhere);

    let error = roots.enter(&mut ctx, &key).err();

    assert_eq!(
        error,
        Some(format!(
            "`{key}` does not match any live root of this workspace; call `list_roots` to list \
             valid root keys"
        ))
    );
    assert_eq!(
        ctx.workspace.root(),
        main,
        "context should remain on launch root"
    );
}

#[test]
#[serial(env_vars)]
fn a_root_removed_after_it_was_opened_is_refused() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let feature = checkouts.add("feature-x");
    let mut ctx = checkouts.ctx(&main, AppConfig::new_test());
    let mut roots = Roots::new(&ctx);
    let key = root_key(&feature);

    drop(roots.enter(&mut ctx, &key).unwrap());
    fs::remove_dir_all(&feature).unwrap();

    let error = roots.enter(&mut ctx, &key).err();

    assert_eq!(
        error,
        Some(format!(
            "`{key}` does not match any live root of this workspace; call `list_roots` to list \
             valid root keys"
        ))
    );
}

#[test]
#[serial(env_vars)]
fn list_roots_returns_all_live_workspace_roots() {
    let checkouts = Checkouts::new();
    let main = checkouts.add("main");
    let feature = checkouts.add("feature-x");
    let ctx = checkouts.ctx(&main, AppConfig::new_test());
    let roots = Roots::new(&ctx);

    let response = roots.list(&ctx, Some("1".to_owned()));

    assert_eq!(response.id(), Some("1"));
    assert_eq!(listed(response), [
        RootInfo {
            root_key: root_key(&feature),
            name: "feature-x".to_owned(),
            path: feature,
        },
        RootInfo {
            root_key: root_key(&main),
            name: "main".to_owned(),
            path: main,
        },
    ]);
}

#[test]
#[serial(env_vars)]
fn list_roots_includes_launch_root_without_registry() {
    let tmp = tempdir().unwrap();
    let _data = EnvVarGuard::set("JP_USER_DATA_DIR", tmp.path().join("data").as_str());
    let root = tmp.path().join("project");
    let workspace = Workspace::in_memory(&root);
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
    let roots = Roots::new(&ctx);

    assert_eq!(listed(roots.list(&ctx, None)), [RootInfo {
        root_key: root_key(&root),
        name: "project".to_owned(),
        path: root,
    }]);
    assert_eq!(roots.launch_key(), root_key(ctx.workspace.root()));
}

#[test]
fn addressed_root_matches_only_root_scoped_requests() {
    let read_config = PluginToHost::ReadConfig(ReadConfigRequest {
        id: None,
        root_key: "b81e07c45a92df36".to_owned(),
        path: None,
        reload: false,
    });
    assert_eq!(
        addressed_root(&read_config),
        Some(("read_config", "b81e07c45a92df36"))
    );

    let unkeyed: PluginToHost =
        serde_json::from_str(r#"{"type":"query","id":"1","content":"hi"}"#).unwrap();
    assert_eq!(addressed_root(&unkeyed), Some(("query", "")));

    let list_roots = PluginToHost::ListRoots(OptionalId { id: None });
    assert_eq!(addressed_root(&list_roots), None);
}
