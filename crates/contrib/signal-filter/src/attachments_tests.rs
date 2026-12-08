use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let vars: Vec<(String, String)> = vars
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();

    move |name| {
        vars.iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value.clone())
    }
}

#[test]
fn the_default_directory_is_under_the_data_directory() {
    assert_eq!(
        default_dir(env(&[("XDG_DATA_HOME", "/data"), ("HOME", "/home/a")])),
        Some("/data/signal-cli/attachments".into())
    );
    assert_eq!(
        default_dir(env(&[("XDG_DATA_HOME", ""), ("HOME", "/home/a")])),
        Some("/home/a/.local/share/signal-cli/attachments".into())
    );
    assert_eq!(default_dir(env(&[])), None);
}

#[test]
fn an_id_that_is_not_a_file_name_has_no_path() {
    let dir = Utf8Path::new("/a");

    for id in [
        "", ".hidden", "..", "../x", "a/b.png", "a\\b.png", "a\0b.png",
    ] {
        assert_eq!(path(dir, id), None, "{id:?}");
    }
}

/// `signal-cli` appends the sent file's extension as it was sent, so a saved
/// file name can hold spaces and any letters.
#[test]
fn an_id_with_any_extension_has_a_path() {
    let dir = Utf8Path::new("/a");

    for id in [
        "Xd9f-2a_k.png",
        "Xd9f.Q3 salary",
        "Xd9f.写真",
        "Xd9f.résumé",
    ] {
        assert_eq!(path(dir, id), Some(dir.join(id)), "{id:?}");
    }
}

/// A link preview's image, a quoted attachment's thumbnail, and a shared
/// contact's avatar are saved like attachments.
#[test]
fn a_message_saves_every_attachment_preview_thumbnail_and_avatar() {
    let data = json!({
        "attachments": [
            { "contentType": "image/png", "id": "A1.png" },
            { "contentType": "image/png", "id": "../escape" },
            { "contentType": "image/png" }
        ],
        "previews": [{ "url": "https://example.com", "image": { "id": "P1.jpg" } }],
        "quote": {
            "id": 1,
            "attachments": [{ "contentType": "image/jpeg", "thumbnail": { "id": "T1.jpg" } }]
        },
        "contacts": [{ "name": {}, "avatar": { "attachment": { "id": "C1.jpg" } } }]
    });

    assert_eq!(
        saved_files(&data, Utf8Path::new("/a")),
        ["A1.png", "P1.jpg", "T1.jpg", "C1.jpg"].map(|id| Utf8PathBuf::from("/a").join(id))
    );
    assert_eq!(saved_files(&json!({}), Utf8Path::new("/a")), []
        as [Utf8PathBuf; 0]);
}

#[test]
fn a_preview_sits_beside_its_file() {
    assert_eq!(
        preview(Utf8Path::new("/a/A1.png")),
        Utf8PathBuf::from("/a/A1.png.preview")
    );
}
