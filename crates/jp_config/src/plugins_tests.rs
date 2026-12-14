use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::PartialAppConfig;

/// A file is not refused for the key: it is ignored like any other the config
/// does not define, and the schema walk reports it to the loader.
#[test]
fn a_shutdown_timeout_outside_the_command_section_is_unknown_in_a_file() {
    let partial =
        serde_json::from_value::<PartialPluginsConfig>(json!({ "shutdown_timeout_secs": 20 }))
            .unwrap();
    assert_eq!(partial, PartialPluginsConfig::default());

    let unknown = crate::unknown::unknown_keys(&json!({
        "plugins": { "shutdown_timeout_secs": 20 }
    }));
    let paths: Vec<_> = unknown.iter().map(|key| key.join(".")).collect();

    assert_eq!(paths, ["plugins.shutdown_timeout_secs"]);
}

#[test]
fn a_shutdown_timeout_outside_the_command_section_is_refused_naming_where_it_went() {
    let mut config = PartialAppConfig::empty();

    let error = config
        .assign_strict(KvAssignment::try_from_cli("plugins.shutdown_timeout_secs", "20").unwrap())
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "plugins.shutdown_timeout_secs: moved to `plugins.command.*.shutdown_timeout_secs`"
    );
    assert_eq!(config, PartialAppConfig::empty());
}

#[test]
fn a_shutdown_timeout_outside_the_command_section_is_refused_from_the_environment() {
    let mut config = PartialAppConfig::empty();

    let error = config
        .assign_strict(KvAssignment::try_from_env("plugins_shutdown_timeout_secs", "20").unwrap())
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "plugins_shutdown_timeout_secs: moved to `plugins.command.*.shutdown_timeout_secs`"
    );
}
