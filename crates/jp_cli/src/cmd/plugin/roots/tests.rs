use std::fs;

use camino_tempfile::tempdir;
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

/// The roots a `list_roots` answer holds, sorted by name: the registry orders
/// them by when each was last used, which these tests do not set.
fn listed(response: HostToPlugin) -> Vec<RootInfo> {
    let HostToPlugin::Roots(mut roots) = response else {
        panic!("expected a roots response, got {response:?}");
    };
    roots.data.sort_by(|a, b| a.name.cmp(&b.name));

    roots.data
}

/// A request for another root is answered with that root's workspace, storage,
/// and directory in the context, and the launch root's are back once the
/// request is answered.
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

/// The state a root is opened with is the state the next request for it finds:
/// a conversation created through the root is still in its index.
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
        "the launch root's workspace never held it"
    );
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

/// A plugin built before `root_key` existed is told to update, rather than
/// being answered from the launch root.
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
            "this plugin sent a request without `root_key`, which says which root of the \
             workspace the request is for. The plugin was built for an older `jp`: update it."
        )
    );
}

/// A checkout of another workspace, or a directory that is no checkout, is not
/// reachable by its key.
#[test]
#[serial(env_vars)]
fn a_key_of_no_live_root_of_the_workspace_is_refused() {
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
            "`{key}` is not the root key of a live root of this workspace; `list_roots` lists them"
        ))
    );
    assert_eq!(ctx.workspace.root(), main, "the context is left alone");
}

/// A root deleted while the host runs stops being a root to work in, though the
/// host had it open.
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
            "`{key}` is not the root key of a live root of this workspace; `list_roots` lists them"
        ))
    );
}

#[test]
#[serial(env_vars)]
fn list_roots_names_every_live_root_of_the_workspace() {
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

/// A workspace without user-local storage has no roots registry, and still has
/// the root the host was started in.
#[test]
#[serial(env_vars)]
fn list_roots_names_the_launch_root_of_a_workspace_without_a_registry() {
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

/// Every request whose answer depends on a root is recognized as naming one,
/// and a message that depends on none is not.
#[test]
fn only_requests_that_depend_on_a_root_are_addressed_to_one() {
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
