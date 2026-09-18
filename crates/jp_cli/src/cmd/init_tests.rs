use camino_tempfile::tempdir;
use jp_printer::{OutputFormat, Printer};
use schematic::{SchemaBuilder, Schematic as _};

use super::*;

#[test]
fn test_app_config_schema_serializes_to_json() {
    let builder = SchemaBuilder::default();
    let schema = jp_config::AppConfig::build_schema(builder);
    serde_json::to_string_pretty(&schema)
        .expect("AppConfig schema should serialize to JSON without errors");
}

/// The wizard is the only way to answer what `init` needs, so a run that cannot
/// prompt has to stop, and stop having written nothing.
#[test]
fn init_without_a_user_writes_nothing() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("project");

    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let init = Init {
        path: Some(root.clone()),
    };

    let error = init
        .run(&printer, true)
        .expect_err("the wizard cannot run without a user");
    assert_eq!(
        error.message.as_deref(),
        Some(
            "`jp init` asks which model to use and whether to confirm tool calls, and nobody is \
             available to answer; run it without --no-interactive"
        )
    );
    assert!(!root.exists(), "a refused init created the workspace root");
}

/// Everything `init` writes, it writes here — and only once the wizard has
/// handed over every answer.
/// A directory carrying `.jp/.id` reads as a workspace to every later command,
/// so the ID and the config it needs are written in one go.
#[test]
fn create_workspace_writes_the_id_and_the_collected_answers() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("project");

    Init::create_workspace(
        &root,
        RunMode::Ask,
        ProviderId::Anthropic,
        &Name("claude-sonnet-4".to_owned()),
    )
    .unwrap();

    let storage = root.join(".jp");
    assert!(storage.join(".id").exists(), "no workspace ID was stored");
    assert_eq!(
        fs::read_to_string(storage.join("config.toml")).unwrap(),
        "[assistant.model.id]\nprovider = \"anthropic\"\nname = \
         \"claude-sonnet-4\"\n\n[conversation.tools.'*']\nrun = \"ask\"\n"
    );
}

/// A workspace already standing at the target is left exactly as it was.
///
/// Both files matter: the ID selects the user-local conversation store, so
/// replacing it orphans every `--local` conversation, and `config.toml` is
/// written whole rather than merged.
#[test]
fn create_workspace_refuses_to_overwrite_an_existing_workspace() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("project");
    let storage = root.join(".jp");
    fs::create_dir_all(&storage).unwrap();
    fs::write(storage.join(".id"), "preamble\nab3cd\n").unwrap();
    fs::write(
        storage.join("config.toml"),
        "[assistant.model.id]\nprovider = \"openai\"\nname = \"gpt-5.6-terra\"\n",
    )
    .unwrap();

    let error = Init::create_workspace(
        &root,
        RunMode::Ask,
        ProviderId::Anthropic,
        &Name("claude-sonnet-4".to_owned()),
    )
    .expect_err("a second init overwrote the workspace");

    assert_eq!(error.message, Some(already_initialized(&storage)));
    assert_eq!(
        fs::read_to_string(storage.join(".id")).unwrap(),
        "preamble\nab3cd\n",
        "the workspace ID was replaced"
    );
    assert_eq!(
        fs::read_to_string(storage.join("config.toml")).unwrap(),
        "[assistant.model.id]\nprovider = \"openai\"\nname = \"gpt-5.6-terra\"\n",
        "the workspace config was replaced"
    );
}

/// The refusal comes before the wizard, so a second `init` asks nothing — and
/// in particular does not write `user.name` to user-global config on its way to
/// refusing.
#[test]
fn init_refuses_an_existing_workspace_before_it_prompts() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("project");
    fs::create_dir_all(root.join(".jp")).unwrap();

    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let init = Init {
        path: Some(root.clone()),
    };

    let error = init
        .run(&printer, true)
        .expect_err("a second init was allowed to proceed");
    assert_eq!(error.message, Some(already_initialized(&root.join(".jp"))));
}

/// The refusal message for a workspace already standing at `storage`.
fn already_initialized(storage: &Utf8Path) -> String {
    format!(
        "Workspace already initialized at {storage}. Use `jp config set` to change its settings, \
         or remove it to start over"
    )
}

#[test]
fn suggests_a_current_ga_model_for_supported_providers() {
    let id = |provider| default_model_id_for(provider).map(|id| id.name.to_string());

    assert_eq!(
        id(ProviderId::Anthropic).as_deref(),
        Some("claude-sonnet-5")
    );
    // A GA endpoint, deliberately: a preview one can be renamed or pulled out
    // from under a workspace that was initialized with it.
    assert_eq!(id(ProviderId::Google).as_deref(), Some("gemini-3.8-flash"));
    assert_eq!(id(ProviderId::Openai).as_deref(), Some("gpt-5.6-terra"));
    assert_eq!(id(ProviderId::Ollama), None);
}
