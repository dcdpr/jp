use std::path::Path;

use rusqlite::Connection;
use url::Url;

use crate::{dl, docs, docs::Item, error::Error, index, query::GLOBAL_CLIENT};

/// Get the documentation for a specific crate item.
pub async fn get_crate_item_resource(uri: &Url) -> Result<Item, Error> {
    // Download the crate.
    let dl_cfg = dl::Config::try_from(uri)?
        .root(&GLOBAL_CLIENT.crates_path)
        .client(GLOBAL_CLIENT.http_client.clone());
    let root = dl::download(dl_cfg).await?;
    read_item(uri, &root)
}

/// Read an item URI from a local docset, indexing it if needed.
fn read_item(uri: &Url, root: &Path) -> Result<Item, Error> {
    let path = uri.path()[1..]
        .split_once('/')
        .and_then(|(_, rest)| rest.split_once('/'))
        .map_or(uri.path(), |(_, v)| v);
    // The index identifies methods and variants by the page path plus fragment.
    let path = match uri.fragment() {
        Some(fragment) => format!("{path}#{fragment}"),
        None => path.to_owned(),
    };

    // Index the crate.
    let index_file = root.join("index.sqlite");
    let index_cfg = index::Config::default().source(root).output(&index_file);
    index::index(index_cfg)?;

    // Get the item details.
    let conn = Connection::open(index_file)?;
    docs::Docs::new(root, &conn)?.item(&path)
}

#[cfg(test)]
#[path = "get_crate_item_resource_tests.rs"]
mod tests;
