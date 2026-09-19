use std::fs;

use camino_tempfile::tempdir;
use rusqlite::Connection;

use super::{Config, EntryType, index};

#[test]
fn indexing_a_crate_with_a_static_preserves_its_items() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("docs");
    fs::create_dir_all(root.join("example")).unwrap();
    fs::write(root.join("example/index.html"), "<main>Example</main>").unwrap();
    fs::write(
        root.join("example/static.DEFAULT_LIMIT.html"),
        "<main><pre>pub static DEFAULT_LIMIT: usize = 10;</pre></main>",
    )
    .unwrap();
    fs::write(
        root.join("example/fn.run.html"),
        "<main><pre>pub fn run()</pre></main>",
    )
    .unwrap();
    let database = dir.path().join("index.sqlite");

    index(Config::default().source(&root).output(&database)).unwrap();

    let connection = Connection::open(database).unwrap();
    let mut statement = connection
        .prepare("SELECT name, type, path FROM searchIndex ORDER BY name")
        .unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows, vec![
        (
            "DEFAULT_LIMIT".to_owned(),
            "Static".to_owned(),
            "example/static.DEFAULT_LIMIT.html".to_owned(),
        ),
        (
            "example".to_owned(),
            "Module".to_owned(),
            "example/index.html".to_owned(),
        ),
        (
            "run".to_owned(),
            "Function".to_owned(),
            "example/fn.run.html".to_owned(),
        ),
    ]);
    assert_eq!(
        EntryType::all()
            .iter()
            .filter(|kind| kind.to_string() == "Static")
            .count(),
        1,
    );
}
