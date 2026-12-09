//! An in-memory Bear database for other modules' tests.

use rusqlite::Connection;

use crate::BearDb;

/// A handle whose every query sees a fresh copy of [`setup_test_schema`].
pub(crate) fn test_db() -> BearDb {
    BearDb::with_opener(|| {
        let conn = Connection::open_in_memory()?;
        setup_test_schema(&conn);
        Ok(conn)
    })
    .unwrap()
}

/// Set up a Bear-like schema with sample data in an in-memory database.
pub(crate) fn setup_test_schema(conn: &Connection) {
    conn.execute_batch(
        r"
        CREATE TABLE ZSFNOTE (
            Z_PK INTEGER PRIMARY KEY,
            ZUNIQUEIDENTIFIER TEXT,
            ZTITLE TEXT,
            ZTEXT TEXT,
            ZMODIFICATIONDATE REAL,
            ZCREATIONDATE REAL,
            ZTRASHED INTEGER,
            ZARCHIVED INTEGER,
            ZENCRYPTED INTEGER DEFAULT 0
        );

        -- Creation dates are seconds from the Core Data epoch (2001-01-01),
        -- one day apart, so date filtering has something to divide.
        INSERT INTO ZSFNOTE
            (Z_PK, ZUNIQUEIDENTIFIER, ZTITLE, ZTEXT, ZMODIFICATIONDATE, ZCREATIONDATE, ZTRASHED, ZARCHIVED)
        VALUES
            (1, 'note-1', 'Getting Things Done', 'A productivity method by David Allen.' || char(10) || 'It focuses on capturing tasks.', 0, 0, 0, 0),
            (2, 'note-2', 'Pomodoro Technique', 'Work in 25-minute intervals.' || char(10) || 'Take short breaks between pomodoros.', 0, 86400, 0, 0),
            (3, 'note-3', 'Shopping List', 'Eggs' || char(10) || 'Milk' || char(10) || 'Bread', 0, 172800, 0, 0),
            (4, 'note-4', 'Trashed Note', 'This is trashed', 0, 0, 1, 0),
            (5, 'note-5', 'Archived Note', 'archivedterm appears here' || char(10) || 'and archivedterm again', 0, 0, 0, 1);

        CREATE TABLE ZSFNOTETAG (
            Z_PK INTEGER PRIMARY KEY,
            ZTITLE TEXT
        );

        INSERT INTO ZSFNOTETAG (Z_PK, ZTITLE)
        VALUES
            (1, 'productivity'),
            (2, 'personal'),
            (3, 'projects/jp');

        CREATE TABLE Z_5TAGS (
            Z_5NOTES INTEGER,
            Z_13TAGS INTEGER
        );

        INSERT INTO Z_5TAGS (Z_5NOTES, Z_13TAGS)
        VALUES
            (1, 1),
            (2, 1),
            (3, 2),
            (1, 3);
        ",
    )
    .unwrap();
}
