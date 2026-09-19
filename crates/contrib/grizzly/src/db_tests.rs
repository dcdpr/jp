use camino_tempfile::tempdir;
use rusqlite::{Connection, ErrorCode};

use super::{BearDb, DbPath, tests::setup_test_schema};
use crate::{SearchMode, SearchParams, schema};

#[test]
fn file_backed_search_can_index_without_writing_bear_notes() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("bear.sqlite");
    let conn = Connection::open(&path).unwrap();
    setup_test_schema(&conn);
    let meta = schema::discover(&conn).unwrap();
    let db = BearDb {
        path: DbPath::File(path.to_string()),
        cte: schema::normalizing_cte(&meta),
    };
    drop(conn);

    db.with_connection(|conn, _| {
        let error = conn
            .execute("UPDATE ZSFNOTE SET ZTITLE = 'overwritten'", [])
            .unwrap_err();
        assert_eq!(error.sqlite_error_code(), Some(ErrorCode::ReadOnly));
        Ok(())
    })
    .unwrap();

    let words = db
        .search(&SearchParams {
            queries: vec!["productivity".into()],
            mode: SearchMode::Fts,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(words.len(), 1);
    assert_eq!(words[0].note_id, "note-1");
    assert_eq!(words[0].title, "Getting Things Done");

    // This substring requires the temporary trigram table, not the word index.
    let trigrams = db
        .search(&SearchParams {
            queries: vec!["ductiv".into()],
            mode: SearchMode::Fts,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(trigrams.len(), 1);
    assert_eq!(trigrams[0].note_id, "note-1");
}
