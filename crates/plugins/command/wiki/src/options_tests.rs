use camino_tempfile::Utf8TempDir;
use comfort::format::FormatOptions;
use serde_json::json;

use super::*;

fn read(value: Value) -> Result<Options, String> {
    let Value::Object(map) = value else {
        panic!("options are a table");
    };

    Options::read(&map)
}

#[test]
fn no_options_reads_as_the_defaults() {
    assert_eq!(read(json!({})), Ok(Options::default()));
}

#[test]
fn a_setting_has_to_read_as_one() {
    assert!(read(json!({ "dir": " " })).is_err());
    assert!(read(json!({ "relevant": { "key": "not a key" } })).is_err());
}

#[test]
fn the_assistant_is_a_name_on_one_line() {
    assert_eq!(
        read(json!({ "assistant": " jp " })).unwrap().assistant,
        "jp"
    );
    assert_eq!(
        read(json!({ "assistant": "two\nlines" })),
        Err("`plugins.command.wiki.options.assistant` must be a name on one line.".to_owned())
    );
    assert!(read(json!({ "assistant": "  " })).is_err());
}

/// A wiki whose vocabulary misspells `ordered` on one key.
fn wiki_with_an_unknown_field() -> Map<String, Value> {
    let Value::Object(options) = json!({
        "labels": { "domain": { "values": ["llm", "storage"], "max": 1, "ordred": true } }
    }) else {
        unreachable!("options are a table");
    };

    options
}

/// A host that says nothing about unknown fields ignores one with a warning.
#[test]
fn a_vocabulary_field_this_plugin_does_not_read_is_ignored_with_a_warning() {
    let options = Options::from_init(&wiki_with_an_unknown_field(), &json!({})).unwrap();

    assert_eq!(options.vocabulary().unwrap().tokens(), [
        "domain=llm",
        "domain=storage"
    ]);
    assert_eq!(options.vocabulary_warnings().unwrap(), [
        "Ignoring unknown configuration field `plugins.command.wiki.options.labels.domain.ordred`."
    ]);
}

#[test]
fn a_vocabulary_field_this_plugin_does_not_read_is_refused_when_the_host_says_error() {
    let options = Options::from_init(
        &wiki_with_an_unknown_field(),
        &json!({ "config": { "unknown_fields": { "default": "error" } } }),
    )
    .unwrap();

    let refusal = "Unknown configuration fields: \
                   `plugins.command.wiki.options.labels.domain.ordred`. Fix or remove them. To \
                   load a configuration that needs them, give each one an entry in \
                   `config.unknown_fields.overrides` set to `notify` or `ignore`.";
    assert_eq!(options.vocabulary().unwrap_err(), refusal);
    assert_eq!(options.vocabulary_warnings().unwrap_err(), refusal);

    // A caller that reports the field itself still reads the vocabulary.
    assert_eq!(options.declared_vocabulary().unwrap().tokens(), [
        "domain=llm",
        "domain=storage"
    ]);
}

#[test]
fn the_document_directories_come_from_their_plugins() {
    let config = json!({
        "plugins": {
            "command": {
                "rfd": { "options": { "dir": "design" } },
                "ticket": { "options": { "dir": "/abs/tickets" } },
            }
        }
    });

    let paths = Paths::new(Utf8Path::new("/w"), &config, &Options::default()).unwrap();

    assert_eq!(paths.wiki, "/w/docs/wiki");
    assert_eq!(paths.rfds, "/w/design");
    assert_eq!(paths.tickets, "/abs/tickets");
    assert_eq!(paths.docs(), "/w/docs");
}

/// Pages, RFDs, and tickets each follow their own plugin's `format_on_write`,
/// since a command here writes into all three.
#[test]
fn each_kind_of_document_is_formatted_as_its_plugin_says() {
    let root = Utf8TempDir::new().unwrap();
    let config = json!({ "plugins": { "command": {
        "wiki": { "options": { "format_on_write": true } },
        "ticket": { "options": { "format_on_write": true } },
    } } });

    let paths = Paths::new(root.path(), &config, &Options::default()).unwrap();

    assert_eq!(
        paths.formatting,
        Formatting::new(
            FormatOptions {
                max_width: 80,
                ..FormatOptions::default()
            },
            vec![
                root.path().join("docs/wiki"),
                root.path().join("docs/ticket")
            ],
        )
    );
}

#[test]
fn a_wiki_at_the_root_is_its_own_documentation_tree() {
    let options = Options {
        dir: Utf8PathBuf::from("wiki"),
        ..Options::default()
    };

    let paths = Paths::new(Utf8Path::new("/w"), &json!({}), &options).unwrap();

    assert_eq!(paths.docs(), "/w/wiki");
    assert_eq!(paths.show(Utf8Path::new("/w/wiki/a.md")), "wiki/a.md");
}

#[test]
fn the_configured_repository_wins() {
    let config = json!({
        "plugins": { "command": { "vite": { "options": {
            "repository": "https://github.com/dcdpr/jp/"
        } } } }
    });

    assert_eq!(
        repository(Utf8Path::new("/nonexistent"), &config),
        Ok(Some("https://github.com/dcdpr/jp".to_owned()))
    );

    let config = json!({
        "plugins": { "command": { "vite": { "options": { "repository": "git@github.com:x/y" } } } }
    });
    assert!(repository(Utf8Path::new("/nonexistent"), &config).is_err());
}
