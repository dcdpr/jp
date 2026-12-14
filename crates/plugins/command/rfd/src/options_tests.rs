use serde_json::json;

use super::*;

fn read(options: Value) -> Result<Options, String> {
    let Value::Object(options) = options else {
        panic!("options are an object");
    };

    Options::read(&options)
}

#[test]
fn every_option_has_a_default() {
    assert_eq!(
        read(json!({})),
        Ok(Options {
            dir: Utf8PathBuf::from("docs/rfd"),
            categories: vec![
                "design".to_owned(),
                "decision".to_owned(),
                "guide".to_owned(),
                "process".to_owned(),
            ],
            assistant: "assistant".to_owned(),
            links: Links::default(),
        })
    );
}

#[test]
fn configured_options_replace_the_defaults() {
    let options = read(json!({ "dir": "design", "categories": ["adr", "how-to"] })).unwrap();

    assert_eq!(options, Options {
        dir: Utf8PathBuf::from("design"),
        categories: vec!["adr".to_owned(), "how-to".to_owned()],
        assistant: "assistant".to_owned(),
        links: Links::default(),
    });
}

#[test]
fn the_assistant_is_a_name_on_one_line() {
    assert_eq!(
        read(json!({ "assistant": " jp " })).unwrap().assistant,
        "jp"
    );
    assert_eq!(
        read(json!({ "assistant": "two\nlines" })),
        Err("`plugins.command.rfd.options.assistant` must be a name on one line.".to_owned())
    );
    assert!(read(json!({ "assistant": "  " })).is_err());
}

#[test]
fn the_link_keys_and_tracking_labels_are_configurable() {
    let options = read(json!({
        "tracking": { "key": "tracks", "labels": ["type=tracking"] },
        "relevant": { "key": "rfd" }
    }))
    .unwrap();

    assert_eq!(options.links, Links {
        tracking: "tracks".to_owned(),
        relevant: "rfd".to_owned(),
        filed_with: vec!["type=tracking".to_owned()],
    });

    // A table that sets one field keeps the other's default.
    let options = read(json!({ "tracking": { "labels": ["type=tracking"] } })).unwrap();
    assert_eq!(options.links.tracking, "tracking-rfd");
    assert_eq!(options.links.relevant, "relevant-rfd");
}

#[test]
fn a_link_key_has_to_be_a_label_key() {
    assert_eq!(
        read(json!({ "tracking": { "key": "1st" } })),
        Err(
            "`plugins.command.rfd.options.tracking.key` is invalid: label key '1st' starts with \
             '1': a label key starts with an ASCII letter, followed by any number of letters, \
             digits, underscores, and hyphens."
                .to_owned()
        )
    );
    assert!(read(json!({ "relevant": { "key": "" } })).is_err());
}

#[test]
fn the_two_link_keys_have_to_differ() {
    assert_eq!(
        read(json!({ "tracking": { "key": "rfd" }, "relevant": { "key": "RFD" } })),
        Err(
            "`plugins.command.rfd.options.tracking.key` and `relevant.key` are both `rfd`; a \
             ticket naming an RFD under it would both track it and only relate to it."
                .to_owned()
        )
    );
}

#[test]
fn the_tracking_labels_cannot_hold_a_link() {
    assert_eq!(
        read(json!({ "tracking": { "labels": ["type=tracking", "tracking-rfd=1"] } })),
        Err(
            "`plugins.command.rfd.options.tracking.labels` holds `tracking-rfd=1`; the label \
             naming the RFD is added on its own."
                .to_owned()
        )
    );
    assert!(read(json!({ "tracking": { "labels": ["relevant-rfd"] } })).is_err());
}

#[test]
fn categories_are_lowercased_and_named_once() {
    let options = read(json!({ "categories": ["Design", " design ", "ADR"] })).unwrap();

    assert_eq!(options.categories, ["design", "adr"]);
}

#[test]
fn a_category_that_cannot_name_a_file_is_refused() {
    for category in ["", "two words", "a/b", "-dash"] {
        assert!(
            read(json!({ "categories": [category] })).is_err(),
            "{category:?} was accepted"
        );
    }

    assert_eq!(
        read(json!({ "categories": ["a/b"] })),
        Err(
            "`plugins.command.rfd.options.categories` holds `a/b`; a category is letters, digits, \
             and dashes, like `design`."
                .to_owned()
        )
    );
}

#[test]
fn an_empty_category_list_is_refused() {
    assert_eq!(
        read(json!({ "categories": [] })),
        Err(
            "`plugins.command.rfd.options.categories` is empty; name at least one category."
                .to_owned()
        )
    );
}

#[test]
fn an_option_of_the_wrong_type_is_named() {
    let error = read(json!({ "categories": "design" })).unwrap_err();

    assert!(
        error.starts_with("`plugins.command.rfd.options` is invalid: invalid type: string"),
        "{error}"
    );
}

#[test]
fn an_unknown_option_is_ignored() {
    assert_eq!(read(json!({ "milestones": [] })), Ok(Options::default()));
}

#[test]
fn an_empty_directory_is_refused() {
    assert_eq!(
        read(json!({ "dir": " " })),
        Err("`plugins.command.rfd.options.dir` is empty.".to_owned())
    );
}

#[test]
fn the_ticket_directory_comes_from_the_ticket_plugins_options() {
    assert_eq!(ticket_dir(&json!({})), Ok(Utf8PathBuf::from("docs/ticket")));
    assert_eq!(
        ticket_dir(&json!({ "plugins": { "command": { "ticket": { "run": "allow" } } } })),
        Ok(Utf8PathBuf::from("docs/ticket"))
    );
    assert_eq!(
        ticket_dir(&json!({
            "plugins": { "command": { "ticket": { "options": { "dir": "work/items" } } } }
        })),
        Ok(Utf8PathBuf::from("work/items"))
    );
    assert_eq!(
        ticket_dir(&json!({
            "plugins": { "command": { "ticket": { "options": { "dir": 7 } } } }
        })),
        Err("`plugins.command.ticket.options.dir` is not a directory path.".to_owned())
    );
}

#[test]
fn the_ticket_vocabulary_comes_from_the_ticket_plugins_options() {
    let (vocabulary, warnings) = ticket_vocabulary(&json!({})).unwrap();
    assert!(vocabulary.is_empty());
    assert_eq!(warnings, Vec::<String>::new());

    let (vocabulary, warnings) = ticket_vocabulary(&json!({
        "plugins": { "command": { "ticket": { "options": {
            "labels": { "type": { "description": "The type", "values": ["tracking"] } }
        } } } }
    }))
    .unwrap();
    assert_eq!(vocabulary.tokens(), ["type=tracking"]);
    assert_eq!(warnings, Vec::<String>::new());

    let error = ticket_vocabulary(&json!({
        "plugins": { "command": { "ticket": { "options": { "labels": { "type": "x" } } } } }
    }))
    .unwrap_err();
    assert!(
        error.starts_with(
            "`plugins.command.ticket.options.labels`: The label vocabulary is not a map"
        ),
        "{error}"
    );
}

/// A ticket filed from here is a write to the board, so a field of its
/// vocabulary this version doesn't read is held to the host's setting.
#[test]
fn a_ticket_vocabulary_field_this_version_does_not_read_follows_the_host_setting() {
    let ticket = json!({ "options": {
        "labels": { "type": { "values": ["tracking"], "requierd": true } }
    } });

    let (vocabulary, warnings) =
        ticket_vocabulary(&json!({ "plugins": { "command": { "ticket": ticket } } })).unwrap();
    assert_eq!(vocabulary.tokens(), ["type=tracking"]);
    assert_eq!(warnings, ["Warning: Ignoring unknown configuration field \
                           `plugins.command.ticket.options.labels.type.\
                           requierd`."]);

    let (_, warnings) = ticket_vocabulary(&json!({
        "config": { "unknown_fields": { "default": "ignore" } },
        "plugins": { "command": { "ticket": ticket } }
    }))
    .unwrap();
    assert_eq!(warnings, Vec::<String>::new());

    let refused = ticket_vocabulary(&json!({
        "config": { "unknown_fields": { "default": "error" } },
        "plugins": { "command": { "ticket": ticket } }
    }));
    assert_eq!(
        refused.unwrap_err(),
        "Unknown configuration fields: `plugins.command.ticket.options.labels.type.requierd`. Fix \
         or remove them. To load a configuration that needs them, give each one an entry in \
         `config.unknown_fields.overrides` set to `notify` or `ignore`."
    );
}
