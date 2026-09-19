use std::{fs, sync::LazyLock};

use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::{dl, error::Error, query::GLOBAL_CLIENT};

static PRE_RUST: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("pre.rust").expect("static selector"));

/// Get the source resource for a crate.
pub async fn get_crate_source_resource(uri: &Url) -> Result<String, Error> {
    let dl_cfg = dl::Config::try_from(uri)?
        .root(&GLOBAL_CLIENT.crates_path)
        .client(GLOBAL_CLIENT.http_client.clone());

    let root = dl::download(dl_cfg).await?;

    // Convert from `/0.1.0/src/lib.rs` to `src/lib.rs`. Uri is guaranteed to
    // be valid, since we parsed it in `Config::try_from`.
    let path = &uri.path()[1..]
        .split_once('/')
        .map_or(uri.path(), |(_, v)| v);

    let html = fs::read_to_string(root.join(path))?;
    Ok(extract_source(&html))
}

/// Extract plain Rust source from a rustdoc source page.
fn extract_source(html: &str) -> String {
    let document = Html::parse_document(html);

    let Some(source) = document.select(&PRE_RUST).next() else {
        return String::new();
    };

    source
        .descendants()
        .filter_map(|node| {
            let text = node.value().as_text()?;
            // Line numbers have their own anchors. Removing digits from flattened
            // text would also remove numeric literals and digits inside strings.
            if node
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|element| {
                    element.value().name() == "a"
                        && element.value().attr("data-nosnippet").is_some()
                })
            {
                return None;
            }
            Some(text.text.as_ref())
        })
        .collect()
}

#[cfg(test)]
#[path = "get_crate_source_resource_tests.rs"]
mod tests;
