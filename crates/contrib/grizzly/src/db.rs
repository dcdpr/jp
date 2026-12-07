use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::{Error, Note, Result, Tag, schema, search};

/// Path to the Bear SQLite database relative to the home directory.
///
/// See: <https://bear.app/faq/where-are-bears-notes-located/>
const DB_PATH: &str =
    "Library/Group Containers/9K33E3U3T4.net.shinyfrog.bear/Application Data/database.sqlite";

/// Opens a new connection to the database.
type Opener = Box<dyn Fn() -> Result<Connection> + Send + Sync>;

/// Handle to the Bear database.
///
/// Each query opens a short-lived, read-only connection to minimize
/// interference with Bear's own writes.
pub struct BearDb {
    open: Opener,
    cte: String,
}

impl BearDb {
    /// Open the Bear database at its default macOS location.
    pub fn open() -> Result<Self> {
        let home = directories::BaseDirs::new()
            .ok_or(Error::NoHomeDirectory)?
            .home_dir()
            .to_path_buf();

        let path = home.join(DB_PATH);
        if !path.exists() {
            return Err(Error::DatabaseNotFound {
                path: path.display().to_string(),
            });
        }

        let path_str = path
            .to_str()
            .ok_or_else(|| Error::Other("Non-UTF8 database path".into()))?
            .to_owned();

        Self::with_opener(move || Self::open_readonly(&path_str))
    }

    /// A handle whose queries each get a connection from `open`.
    ///
    /// `open` is called once here to discover Bear's schema, then again for
    /// every query.
    pub(crate) fn with_opener(
        open: impl Fn() -> Result<Connection> + Send + Sync + 'static,
    ) -> Result<Self> {
        let conn = open()?;
        let meta = schema::discover(&conn)?;
        tracing::info!(
            junction_table = %meta.junction_table,
            notes_column = %meta.notes_column,
            tags_column = %meta.tags_column,
            "discovered Bear schema"
        );
        let cte = schema::normalizing_cte(&meta);
        drop(conn);

        Ok(Self {
            open: Box::new(open),
            cte,
        })
    }

    /// Execute a closure with a short-lived connection.
    pub fn with_connection<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection, &str) -> Result<T>,
    {
        let conn = (self.open)()?;
        f(&conn, &self.cte)
    }

    /// Get one or more notes by their IDs.
    pub fn get_notes(&self, ids: &[&str]) -> Result<Vec<Note>> {
        self.with_connection(|conn, cte| {
            let mut notes = Vec::with_capacity(ids.len());

            for id in ids {
                let Some(note) = Note::get_by_id(conn, cte, id)? else {
                    continue;
                };

                notes.push(note);
            }

            Ok(notes)
        })
    }

    /// Search notes by query text, optionally filtering by tags and/or IDs.
    pub fn search(&self, params: &search::SearchParams) -> Result<Vec<search::SearchMatch>> {
        self.with_connection(|conn, cte| search::execute(conn, cte, params))
    }

    /// Get all tags.
    pub fn tags(&self) -> Result<Vec<Tag>> {
        self.with_connection(Tag::list)
    }

    fn open_readonly(path: &str) -> Result<Connection> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "query_only", "ON")?;

        Ok(conn)
    }
}

#[cfg(test)]
pub(crate) mod tests;
