use serde_json::json;

use super::*;

fn paths(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

/// The settings as the host serializes them.
fn settings(default: &str, overrides: &Value) -> UnknownFields {
    UnknownFields::from_config(&json!({
        "config": { "unknown_fields": { "default": default, "overrides": overrides } }
    }))
}

#[test]
fn a_config_without_the_section_notifies_about_every_path() {
    let settings = UnknownFields::from_config(&json!({ "assistant": { "name": "jp" } }));

    assert_eq!(settings, UnknownFields::default());
    assert_eq!(
        settings.check(paths(&["plugins.command.ticket.options.labels.due.type"])),
        Ok(paths(&["plugins.command.ticket.options.labels.due.type"]))
    );
}

#[test]
fn default_error_refuses_every_path_by_name() {
    assert_eq!(
        settings("error", &json!({})).check(paths(&["a.b", "c.d"])),
        Err(
            "Unknown configuration fields: `a.b`, `c.d`. Fix or remove them. To load a \
             configuration that needs them, give each one an entry in \
             `config.unknown_fields.overrides` set to `notify` or `ignore`."
                .to_owned()
        )
    );
}

#[test]
fn default_error_accepts_a_plugin_without_unknown_paths() {
    assert_eq!(settings("error", &json!({})).check(vec![]), Ok(vec![]));
}

#[test]
fn default_ignore_notifies_about_nothing() {
    assert_eq!(
        settings("ignore", &json!({})).check(paths(&["a.b", "c.d"])),
        Ok(vec![])
    );
}

#[test]
fn an_override_covers_the_path_it_names_and_every_path_below_it() {
    let settings = settings(
        "error",
        &json!({
            "plugins.command.ticket.options.labels.*.type": "ignore",
            "a.b": "notify",
        }),
    );

    assert_eq!(
        settings.check(paths(&[
            "plugins.command.ticket.options.labels.due.type",
            "a.b",
            "a.b.c",
        ])),
        Ok(paths(&["a.b", "a.b.c"]))
    );
}

#[test]
fn an_override_does_not_cover_a_sibling_or_a_parent() {
    let settings = settings("notify", &json!({ "a.b.c": "ignore" }));

    assert_eq!(
        settings.check(paths(&["a.b", "a.b.cd", "a.x.c"])),
        Ok(paths(&["a.b", "a.b.cd", "a.x.c"]))
    );
}

/// The longest path decides, and a named segment counts for more than a `*`,
/// whichever entry was written first.
#[test]
fn the_most_specific_override_covering_a_path_decides() {
    for overrides in [
        json!({ "a": "ignore", "a.*.c": "ignore", "a.b.c": "error" }),
        json!({ "a.b.c": "error", "a.*.c": "ignore", "a": "ignore" }),
    ] {
        let settings = settings("notify", &overrides);

        assert_eq!(
            settings.check(paths(&["a.x", "a.x.c"])),
            Ok(vec![]),
            "paths the `error` entry does not cover are ignored"
        );
        assert!(settings.check(paths(&["a.b.c"])).is_err());
        assert!(settings.check(paths(&["a.b.c.d"])).is_err());
    }
}

#[test]
fn warnings_word_each_notified_path_and_refuse_a_rejected_one() {
    let settings = settings("notify", &json!({ "a.b": "ignore", "c": "error" }));

    assert_eq!(
        settings.warnings(paths(&["a.b", "x.y"])),
        Ok(paths(&["Ignoring unknown configuration field `x.y`."]))
    );
    assert_eq!(
        settings.warnings(paths(&["x.y", "c.d"])),
        Err(
            "Unknown configuration fields: `c.d`. Fix or remove them. To load a configuration \
             that needs them, give each one an entry in `config.unknown_fields.overrides` set to \
             `notify` or `ignore`."
                .to_owned()
        )
    );
}

/// A value in a shape JP does not write, such as a bare string for the section,
/// reads as the default instead of failing the plugin.
#[test]
fn a_setting_in_another_shape_reads_as_the_default() {
    for config in [
        json!({ "config": { "unknown_fields": "error" } }),
        json!({ "config": { "unknown_fields": { "default": "deny", "overrides": ["a.b"] } } }),
        json!({ "config": { "unknown_fields": { "overrides": { "a.b": "deny" } } } }),
    ] {
        assert_eq!(
            UnknownFields::from_config(&config),
            UnknownFields::default()
        );
    }
}
