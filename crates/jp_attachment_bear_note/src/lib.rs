use std::{collections::BTreeSet, error::Error};

use camino::Utf8Path;
use grizzly::{BearDb, search::SearchParams};
use jp_attachment::{
    BoxedHandler, HANDLERS, Handler, HandlerFuture, Resource, distributed_slice, linkme,
    percent_decode_str, percent_encode_str, typetag,
};
use serde::{Deserialize, Serialize};
use tracing::debug;
use url::Url;

#[distributed_slice(HANDLERS)]
#[linkme(crate = linkme)]
static HANDLER: fn() -> BoxedHandler = handler;

fn handler() -> BoxedHandler {
    (Box::new(BearNotes::default()) as Box<dyn Handler>).into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct BearNotes(BTreeSet<Query>);

impl BearNotes {
    fn query_to_uri(&self, query: &Query) -> Result<Url, Box<dyn Error + Send + Sync>> {
        let (host, path, query_pairs) = match query {
            Query::Get(path) => ("get", path, vec![]),
            Query::Search {
                query,
                tags,
                exclude_archived,
            } => {
                let mut pairs: Vec<(String, String)> = tags
                    .iter()
                    .map(|t| ("tag".to_owned(), t.to_owned()))
                    .collect();
                if *exclude_archived {
                    pairs.push(("exclude_archived".to_owned(), "true".to_owned()));
                }
                ("search", query, pairs)
            }
        };

        let query_pairs = query_pairs
            .iter()
            .map(|(k, v)| format!("{k}={}", percent_encode_str(v)))
            .collect::<Vec<_>>()
            .join("&");

        let mut uri = format!("{}://{}/{}", self.scheme(), host, percent_encode_str(path));
        if !query_pairs.is_empty() {
            uri.push_str(&format!("?{query_pairs}"));
        }

        Ok(Url::parse(&uri)?)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(
    tag = "type",
    content = "query",
    rename = "lowercase",
    rename_all = "snake_case"
)]
enum Query {
    /// Get a note by its unique identifier.
    Get(String),

    /// Search for a note by its title or content, optionally filtering by tags.
    Search {
        query: String,
        tags: Vec<String>,

        /// Drop archived notes from the results instead of attaching their full
        /// content.
        /// Archived notes still match; they're just not returned.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        exclude_archived: bool,
    },
}

/// A note from the Bear note-taking app, formatted for attachment XML output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Note {
    /// The unique identifier of the note.
    id: String,

    /// The title of the note.
    title: String,

    /// The content of the note.
    content: String,

    /// A list of tags associated with the note.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
}

impl Note {
    pub fn try_to_xml(&self) -> Result<String, Box<dyn Error + Send + Sync>> {
        let mut buffer = String::new();
        let mut serializer = quick_xml::se::Serializer::new(&mut buffer);
        serializer.indent(' ', 2);
        self.serialize(serializer)?;
        Ok(buffer)
    }

    /// Convert the note into a resource holding the note as XML.
    ///
    /// The resource URI is `bear://get/<id>`, regardless of which query matched
    /// the note, and its name is the note's title.
    fn into_resource(self) -> Result<Resource, Box<dyn Error + Send + Sync>> {
        let xml = self.try_to_xml()?;

        Ok(Resource::text(format!("bear://get/{}", self.id), xml)
            .with_name(self.title)
            .with_description("A note from the Bear note-taking app."))
    }
}

impl From<grizzly::Note> for Note {
    fn from(note: grizzly::Note) -> Self {
        Self {
            id: note.id,
            title: note.title,
            content: note.content.unwrap_or_default(),
            tags: note.tags,
        }
    }
}

#[typetag::serde(name = "bear")]
impl Handler for BearNotes {
    fn scheme(&self) -> &'static str {
        "bear"
    }

    fn canonical(&self, uri: &Url) -> Result<Url, Box<dyn Error + Send + Sync>> {
        let mut query = uri_to_query(uri)?;
        if let Query::Search { tags, .. } = &mut query {
            tags.sort();
            tags.dedup();
        }

        self.query_to_uri(&query)
    }

    fn add<'a>(&'a mut self, uri: &'a Url, _cwd: &'a Utf8Path) -> HandlerFuture<'a, ()> {
        Box::pin(async move {
            self.0.insert(uri_to_query(uri)?);

            Ok(())
        })
    }

    fn remove<'a>(&'a mut self, uri: &'a Url) -> HandlerFuture<'a, ()> {
        Box::pin(async move {
            self.0.remove(&uri_to_query(uri)?);

            Ok(())
        })
    }

    fn list(&self) -> HandlerFuture<'_, Vec<Url>> {
        Box::pin(async move {
            let mut uris = vec![];
            for query in &self.0 {
                uris.push(self.query_to_uri(query)?);
            }

            Ok(uris)
        })
    }

    fn get<'a>(&'a self, _: &'a Utf8Path) -> HandlerFuture<'a, Vec<Resource>> {
        Box::pin(async move {
            let db = BearDb::open().map_err(|e| e.to_string())?;

            let mut resources = vec![];
            for query in &self.0 {
                for note in get_notes(query, &db)? {
                    resources.push(note.into_resource()?);
                }
            }

            Ok(resources)
        })
    }
}

fn uri_to_query(uri: &Url) -> Result<Query, Box<dyn Error + Send + Sync>> {
    let path = uri.path().trim_start_matches('/');
    let path = percent_decode_str(path)?;
    let query_pairs = uri
        .query_pairs()
        .map(|(k, v)| percent_decode_str(&v).map(|v| (k.to_string(), v)))
        .collect::<Result<Vec<_>, _>>()?;

    let query = match uri.host_str() {
        // Support official "Copy Link" x-callback-url links:
        // bear://x-callback-url/open-note?id=E340A2C4-8671-4233-860B-6AEFF7CB00D8
        Some("x-callback-url") if path == "open-note" => query_pairs
            .into_iter()
            .find_map(|(k, v)| (k == "id").then_some(v))
            .ok_or("Missing note id")
            .map(Query::Get)?,
        Some("get") => Query::Get(path),
        Some("search") => {
            let mut tags = vec![];
            let mut exclude_archived = false;
            for (k, v) in query_pairs {
                match k.as_str() {
                    "tag" => tags.push(v),
                    "exclude_archived" => exclude_archived = v != "false" && v != "0",
                    _ => {}
                }
            }

            Query::Search {
                query: path,
                tags,
                exclude_archived,
            }
        }
        // Shorthand: `bear:NOTE_ID`. Truly opaque form (no `//`, no
        // leading `/`) — the path holds the note id directly. Gated on
        // `cannot_be_a_base()` so non-opaque hostless variants like
        // `bear:/NOTE_ID` are rejected. Mirrors the cmd handler.
        None if uri.cannot_be_a_base() && !path.is_empty() => Query::Get(path),
        _ => return Err("Invalid bear note query".into()),
    };

    Ok(query)
}

/// Retrieve notes from Bear using the grizzly database layer.
fn get_notes(query: &Query, db: &BearDb) -> Result<Vec<Note>, Box<dyn Error + Send + Sync>> {
    let notes: Vec<Note> = match query {
        Query::Get(id) => db
            .get_notes(&[id.as_str()])
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(Note::from)
            .collect(),

        Query::Search {
            query,
            tags,
            exclude_archived,
        } => {
            let matches = db
                .search(&SearchParams {
                    queries: vec![query.clone()],
                    tags: tags.clone(),
                    ..Default::default()
                })
                .map_err(|e| e.to_string())?;

            // Archived notes match like any other. When excluded, drop them
            // before fetching content so their (often large) bodies never
            // reach the assistant.
            let ids: Vec<_> = matches
                .iter()
                .filter(|m| !*exclude_archived || !m.is_archived)
                .map(|m| m.note_id.as_str())
                .collect();
            db.get_notes(&ids)
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(Note::from)
                .collect()
        }
    };

    debug!(?query, notes = %notes.len(), "Query completed.");

    Ok(notes)
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
