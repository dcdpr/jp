use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use assert_matches::assert_matches;
use test_support::setup_test_schema;

use super::*;

#[path = "test_support.rs"]
pub(crate) mod test_support;

/// Schema discovery runs at open, so a database that is not Bear's is refused
/// there rather than on the first query.
#[test]
fn a_database_without_bear_s_tables_is_refused_at_open() {
    let result = BearDb::with_opener(|| Ok(Connection::open_in_memory()?));

    assert_matches!(result.err(), Some(Error::SchemaDiscovery));
}

/// One connection discovers the schema, and every query after that opens its
/// own, so a query never shares a connection with Bear's writes for longer than
/// it runs.
#[test]
fn every_query_opens_its_own_connection() {
    let opened = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&opened);
    let db = BearDb::with_opener(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        let conn = Connection::open_in_memory()?;
        setup_test_schema(&conn);
        Ok(conn)
    })
    .unwrap();
    assert_eq!(opened.load(Ordering::SeqCst), 1);

    db.tags().unwrap();
    db.get_notes(&["note-1"]).unwrap();

    assert_eq!(opened.load(Ordering::SeqCst), 3);
}
