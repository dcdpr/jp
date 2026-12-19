use pretty_assertions::assert_eq;
use serde_json::json;
use test_log::test;

use super::*;
use crate::AppConfig;

/// An MCP server's transport is chosen by its `type` tag, so its keys are
/// walked against that transport: a field only the other transport has is
/// unknown.
#[test]
fn a_tagged_variant_is_walked_against_the_transport_its_tag_names() {
    let mut value = json!({
        "providers": { "mcp": {
            "kagi": { "type": "stdio", "command": "kagi", "cheksum": "abc" },
            "moneybird": {
                "type": "http",
                "url": "https://example.com/mcp",
                "command": "npx"
            }
        } }
    });

    let stripped = strip_unknown_fields(&mut value, &AppConfig::schema());

    let paths: Vec<_> = stripped.paths().iter().map(|path| path.join(".")).collect();
    assert_eq!(paths, [
        "providers.mcp.kagi.cheksum",
        "providers.mcp.moneybird.command"
    ]);
}

#[test]
fn strip_removes_each_unknown_key_and_reports_its_path() {
    let mut value = json!({
        "gone_top": true,
        "style": {
            "code": { "color": true, "gone_leaf": 99 }
        },
        "conversation": {
            "compaction": { "rules": [{ "keep_last": 1 }, { "gone_in_list": 1 }] }
        }
    });

    let stripped = strip_unknown_fields(&mut value, &AppConfig::schema());

    let paths: Vec<_> = stripped.paths().iter().map(|path| path.join(".")).collect();
    assert_eq!(paths, [
        "gone_top",
        "style.code.gone_leaf",
        "conversation.compaction.rules.1.gone_in_list",
    ]);
    assert_eq!(
        value,
        json!({
            "style": { "code": { "color": true } },
            "conversation": { "compaction": { "rules": [{ "keep_last": 1 }, {}] } }
        })
    );
}

#[test]
fn strip_leaves_a_catch_all_map_alone() {
    // `parameters` collects provider-specific keys, and a tool's `options` is
    // free-form: neither holds a key the schema could call unknown.
    let mut value = json!({
        "assistant": { "model": { "parameters": { "provider_specific": 1 } } },
        "conversation": { "tools": { "bash": { "options": { "anything": [1, 2] } } } }
    });
    let original = value.clone();

    let stripped = strip_unknown_fields(&mut value, &AppConfig::schema());

    assert_eq!(stripped.count(), 0);
    assert_eq!(value, original);
}

/// A map that states its merge strategy keeps the struct's own fields beside
/// the wrapper, such as the `"*"` defaults of the command plugins.
#[test]
fn fields_beside_a_flattened_strategy_wrapper_are_walked() {
    let mut value = json!({
        "plugins": { "command": {
            "value": { "serve": { "rnu": "allow" } },
            "strategy": "replace",
            "*": { "rnu": "deny" }
        } }
    });

    let stripped = strip_unknown_fields(&mut value, &AppConfig::schema());

    let paths: Vec<_> = stripped.paths().iter().map(|path| path.join(".")).collect();
    assert_eq!(paths, [
        "plugins.command.serve.rnu",
        "plugins.command.*.rnu"
    ]);
}

/// A misspelled key of the wrapper itself is reported where the wrapper sits,
/// while its known keys and the struct's own fields beside it are not.
#[test]
fn a_typo_in_a_flattened_strategy_wrapper_is_reported() {
    let mut value = json!({
        "conversation": { "tools": {
            "value": {},
            "strategy": "replace",
            "discard_when_mergd": true,
            "*": { "run": "ask" }
        } }
    });

    let stripped = strip_unknown_fields(&mut value, &AppConfig::schema());

    let paths: Vec<_> = stripped.paths().iter().map(|path| path.join(".")).collect();
    assert_eq!(paths, ["conversation.tools.discard_when_mergd"]);
}

/// The wrapper stating a collection's merge strategy is not part of the path: a
/// key inside it is reported where the plain form puts it, for a flattened map,
/// a map, and a list.
#[test]
fn a_key_inside_a_strategy_wrapper_is_reported_at_its_plain_path() {
    let mut value = json!({
        "providers": { "mcp": {
            "value": { "kagi": { "type": "stdio", "command": "kagi", "cheksum": "abc" } },
            "strategy": "replace"
        } },
        "conversation": { "tools": {
            "value": { "bash": {
                "rnu": "ask",
                "access": { "fs": {
                    "value": [{ "path": ".", "raed": true }],
                    "strategy": "replace",
                    "dedpu": true
                } }
            } },
            "strategy": "replace"
        } }
    });

    let stripped = strip_unknown_fields(&mut value, &AppConfig::schema());

    let paths: Vec<_> = stripped.paths().iter().map(|path| path.join(".")).collect();
    assert_eq!(paths, [
        "providers.mcp.kagi.cheksum",
        "conversation.tools.bash.rnu",
        "conversation.tools.bash.access.fs.dedpu",
        "conversation.tools.bash.access.fs.0.raed",
    ]);
}

#[test]
fn stripped_groups_keys_by_the_object_that_held_them() {
    let mut value = json!({
        "gone_top": true,
        "style": { "gone_mid": 1, "code": { "gone_leaf": 2, "also_gone": 3 } }
    });

    let stripped = strip_unknown_fields(&mut value, &AppConfig::schema());

    assert_eq!(stripped.count(), 4);
    assert_eq!(
        json!(stripped.by_parent()),
        json!({
            ".": ["gone_top"],
            "style": ["gone_mid"],
            "style.code": ["gone_leaf", "also_gone"],
        })
    );
    assert_eq!(value, json!({ "style": { "code": {} } }));
}
