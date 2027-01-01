//! Validate links to workspace files and resolve their target URLs.
//!
//! Documents link to workspace files and directories using relative paths such
//! as `../../crates/doc/src/lib.rs#L12-L24`.
//! [`workspace_link`] verifies that the target exists and contains any
//! referenced line range, then rewrites the link to the source explorer when
//! the target is served, or to the forge repository otherwise.
//!
//! Because this crate has no filesystem access, callers supply a [`Lookup`]
//! callback to inspect workspace paths.
//!
//! Mirrors `jp-vite`'s `source-links.mjs` and `source-urls.mjs`.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

use crate::links::{Site, has_extension};

/// Base route for the source explorer.
pub(crate) const SOURCE_ROUTE: &str = "/source/";

/// Characters JavaScript `encodeURIComponent` percent-encodes.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// Metadata for a workspace file or directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub directory: bool,

    /// Number of lines in the file; `0` for a directory.
    pub line_count: u32,

    /// Whether the source explorer serves this entry in the current build.
    pub served: bool,
}

/// Callback returning the [`Entry`] for a workspace-relative path, or `None` if
/// missing.
///
/// Paths use `/` separators; the empty path is the workspace root.
pub type Lookup<'a> = dyn Fn(&str) -> Option<Entry> + 'a;

/// Resolved URL of a link to a workspace file or directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WorkspaceLink {
    /// Site-absolute URL in the source explorer.
    Explorer(String),

    /// URL on the forge.
    Repository(String),
}

/// Parsed target of a link to a workspace file or directory.
struct Target {
    /// Path relative to the workspace root, without a trailing `/`.
    path: String,

    /// Query as written, including its `?`; empty if absent.
    query: String,

    /// Decoded fragment without its `#`; empty if absent.
    fragment: String,
}

/// Resolve link `href` on `site.page` if it targets a workspace file or
/// directory that is not part of the site.
///
/// Returns `None` when the link should be handled as a page or external link:
/// it has a URI scheme, is site-absolute, targets a site page or a file under
/// `public/`, leaves the workspace, or is not served by the explorer and no
/// repository URL is configured.
///
/// # Errors
///
/// Returns an error message naming the link when its target does not exist or
/// its line range is out of bounds.
pub(crate) fn workspace_link(href: &str, site: &Site<'_>) -> Result<Option<WorkspaceLink>, String> {
    let Some(target) = parse_target(href, site) else {
        return Ok(None);
    };
    let range = parse_line_range(&target.fragment);
    let entry = validate_target(&target, range, site)
        .map_err(|problem| format!("the link `{href}` {problem}"))?;

    if entry.served {
        let url = explorer_url(&target.path, entry.directory, range, site.clean_urls);
        return Ok(Some(WorkspaceLink::Explorer(url)));
    }

    Ok(site.repository.map(|repository| {
        WorkspaceLink::Repository(repository_url(repository, &target, entry.directory, range))
    }))
}

/// Parse `href` into a [`Target`], or `None` if it does not target a workspace
/// file outside the site.
fn parse_target(href: &str, site: &Site<'_>) -> Option<Target> {
    if href.is_empty() || has_uri_scheme(href) || href.starts_with(['#', '/', '?']) {
        return None;
    }

    let path_end = href.find(['?', '#']).unwrap_or(href.len());
    let (link_path, suffix) = href.split_at(path_end);
    let (query, fragment) = suffix.split_once('#').unwrap_or((suffix, ""));

    let page = normalize_path(&format!("{}/{}", site.root, site.page));
    let directory = page
        .rsplit_once('/')
        .map_or(".", |(directory, _)| directory);
    let resolved = normalize_path(&format!("{directory}/{}", percent_decode(link_path)));
    let path = resolved.trim_end_matches('/');
    if path == ".." || path.starts_with("../") {
        return None;
    }

    let path = if path == "." { "" } else { path };
    if belongs_to_site(path, site) {
        return None;
    }

    Some(Target {
        path: path.to_owned(),
        query: query.to_owned(),
        fragment: percent_decode(fragment),
    })
}

/// Return `true` if workspace-relative `path` is a site page (linked with or
/// without its extension, or as the directory of an `index.md`) or a file under
/// the site's `public/` directory.
fn belongs_to_site(path: &str, site: &Site<'_>) -> bool {
    let below = if site.root == "." {
        path
    } else if path == site.root {
        ""
    } else {
        let Some(below) = path
            .strip_prefix(site.root)
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            return false;
        };
        below
    };

    if below == "public"
        || below.starts_with("public/")
        || has_extension(below, "md")
        || has_extension(below, "html")
    {
        return true;
    }

    let index = if path.is_empty() {
        "index.md".to_owned()
    } else {
        format!("{path}/index.md")
    };
    let is_file = |path: &str| (site.lookup)(path).is_some_and(|entry| !entry.directory);

    is_file(&format!("{path}.md")) || is_file(&index)
}

/// Look up `target` and validate any referenced line range.
///
/// Error strings form a predicate appended after `"the link {href} "`.
fn validate_target(
    target: &Target,
    range: Option<(u64, u64)>,
    site: &Site<'_>,
) -> Result<Entry, String> {
    let shown = if target.path.is_empty() {
        "."
    } else {
        &target.path
    };
    let entry = (site.lookup)(&target.path)
        .ok_or_else(|| format!("points at `{shown}`, which doesn't exist."))?;
    let Some((start, end)) = range else {
        return Ok(entry);
    };

    if entry.directory {
        return Err(format!(
            "names lines {start} to {end} of `{shown}`, which is a directory."
        ));
    }
    if start < 1 || end < start || end > u64::from(entry.line_count) {
        return Err(format!(
            "names lines {start} to {end}, and the file has {}.",
            entry.line_count
        ));
    }

    Ok(entry)
}

/// Return the source explorer URL for the file or directory at `path`.
///
/// File URLs end in `.html` when `clean_urls` is `false`.
fn explorer_url(
    path: &str,
    directory: bool,
    range: Option<(u64, u64)>,
    clean_urls: bool,
) -> String {
    if path.is_empty() {
        return SOURCE_ROUTE.to_owned();
    }

    let end = match (directory, clean_urls) {
        (true, _) => "/",
        (false, true) => "",
        (false, false) => ".html",
    };

    format!(
        "{SOURCE_ROUTE}{}{end}{}",
        encode_path(path),
        line_fragment(range)
    )
}

/// Return the forge URL for `target` on the default branch of `repository`.
///
/// The query and non-line-range fragments are preserved because the forge may
/// define a meaning for them, such as `?plain=1`.
fn repository_url(
    repository: &str,
    target: &Target,
    directory: bool,
    range: Option<(u64, u64)>,
) -> String {
    let kind = if directory { "tree" } else { "blob" };
    let fragment = if range.is_none() && !target.fragment.is_empty() {
        format!("#{}", utf8_percent_encode(&target.fragment, COMPONENT))
    } else {
        line_fragment(range)
    };

    format!(
        "{repository}/{kind}/HEAD/{}{}{fragment}",
        encode_path(&target.path),
        target.query
    )
}

/// Percent-encode each component of `path`, keeping the `/` separators.
fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|component| utf8_percent_encode(component, COMPONENT).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

/// Percent-decode `text` like JavaScript `decodeURIComponent`.
///
/// Returns `text` unchanged if the decoded bytes are not valid UTF-8.
fn percent_decode(text: &str) -> String {
    percent_decode_str(text)
        .decode_utf8()
        .map_or_else(|_| text.to_owned(), Into::into)
}

/// Return `true` if `href` begins with a URI scheme (such as `https:` or
/// `mailto:`).
fn has_uri_scheme(href: &str) -> bool {
    let size = href
        .find(|char_: char| !(char_.is_ascii_alphanumeric() || "+.-".contains(char_)))
        .unwrap_or(href.len());

    href.starts_with(|char_: char| char_.is_ascii_alphabetic()) && href[size..].starts_with(':')
}

/// Format a line range as a forge writes it: `#L12`, `#L12-L24`, or an empty
/// string for `None`.
fn line_fragment(range: Option<(u64, u64)>) -> String {
    match range {
        Some((start, end)) if start == end => format!("#L{start}"),
        Some((start, end)) => format!("#L{start}-L{end}"),
        None => String::new(),
    }
}

/// Parse a 1-based line range fragment (`L12`, `L12-L24`, `L12-24`, or
/// `12-24`).
fn parse_line_range(fragment: &str) -> Option<(u64, u64)> {
    let number = |text: &str| {
        text.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| text.parse::<u64>().ok())
            .flatten()
    };

    let Some(rest) = fragment.strip_prefix('L') else {
        let (start, end) = fragment.split_once('-')?;
        return Some((number(start)?, number(end)?));
    };
    let Some((start, end)) = rest.split_once('-') else {
        let line = number(rest)?;
        return Some((line, line));
    };

    Some((
        number(start)?,
        number(end.strip_prefix('L').unwrap_or(end))?,
    ))
}

/// Normalize a POSIX path by collapsing `.` and `..` segments, matching Node's
/// `path.posix.normalize`.
fn normalize_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = vec![];
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if absolute => {}
            _ => parts.push(part),
        }
    }

    let mut normalized = parts.join("/");
    if absolute {
        normalized.insert(0, '/');
    }
    if normalized.is_empty() {
        normalized.push('.');
    }
    if path.ends_with('/') && !normalized.ends_with('/') {
        normalized.push('/');
    }

    normalized
}

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;
