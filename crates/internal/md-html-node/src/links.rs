//! Rewrite link `href` attributes in rendered HTML to match site URLs.
//!
//! Documents write relative Markdown paths such as `042-slug.md#section` or
//! `../../crates/doc/src/lib.rs#L12`.
//! [`rewrite_links`] rewrites each link `href` produced by `md-html`:
//!
//! - Links to workspace files resolve to the source explorer or the forge, and
//!   are checked; see [`workspace_link`].
//! - Links to site pages drop `.md` (or replace it with `.html`) and slugify
//!   heading fragments.
//! - External links receive `target="_blank" rel="noreferrer"`.
//!
//! Mirrors `VitePress`'s link plugin.

use std::sync::LazyLock;

use camino::Utf8Path;
use doc::heading::slugify;
use regex::{Captures, Regex};

use crate::workspace::{Lookup, SOURCE_ROUTE, WorkspaceLink, workspace_link};

/// Matches opening `<a href="...">` tags written by `md-html` (heading
/// permalinks start with `class="..."` and are skipped).
static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<a href="([^"]*)""#).expect("valid regex"));

/// Comma-separated file extensions that `VitePress` treats as static assets
/// rather than pages.
const FILE_EXTENSIONS: &str =
    "3g2,3gp,aac,ai,apng,au,avif,bin,bmp,cer,class,conf,crl,css,csv,dll,doc,eps,epub,exe,gif,gz,\
     ics,ief,jar,jpe,jpeg,jpg,js,json,jsonld,m4a,man,mid,midi,mjs,mov,mp2,mp3,mp4,mpe,mpeg,mpg,\
     mpp,oga,ogg,ogv,ogx,opus,otf,p10,p7c,p7m,p7s,pdf,png,ps,qt,roff,rtf,rtx,ser,svg,t,tif,tiff,\
     tr,ts,tsv,ttf,txt,vtt,wav,weba,webm,webp,woff,woff2,xhtml,xml,yaml,yml,zip";

/// Characters that JavaScript `decodeURI` leaves percent-encoded.
const RESERVED: &[u8] = b";/?:@&=+$,#";

/// Byte length of one percent-encoded octet (`%XX`).
const ENCODED_SIZE: usize = "%00".len();

/// Radix for hexadecimal digits in percent-encoding.
const HEXADECIMAL: u32 = 16;

/// Site routing metadata used when rewriting links on a page.
#[derive(Clone, Copy)]
pub(crate) struct Site<'a> {
    /// Page path relative to the site source directory (e.g.
    /// `rfd/042-slug.md`).
    pub page: &'a str,

    /// Site source directory relative to the repository root (`docs`, or `.`
    /// when the repository root is the site root).
    pub root: &'a str,

    /// Repository URL on the forge without a trailing `/`.
    pub repository: Option<&'a str>,

    /// Whether site pages are served without `.html` extensions.
    pub clean_urls: bool,

    pub lookup: &'a Lookup<'a>,
}

/// An internal link to another page on the site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PageLink {
    /// Rewritten URL relative to the current page.
    pub url: String,

    /// Starting byte offset of the link text in the source, if source-mapped.
    pub offset: Option<usize>,
}

/// A link to a workspace file that does not exist or lacks the lines it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrokenLink {
    pub message: String,

    /// Starting byte offset of the link text in the source, if source-mapped.
    pub offset: Option<usize>,
}

/// Output of [`rewrite_links`], with links in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rewritten {
    pub html: String,
    pub links: Vec<PageLink>,
    pub broken: Vec<BrokenLink>,
}

/// Rewrite every `<a href>` in `html` for `site`.
///
/// A link to the source explorer is listed in [`Rewritten::links`] as a link to
/// the explorer's own page, the only one of its pages `VitePress` knows.
/// Broken links are left as written.
pub(crate) fn rewrite_links(html: &str, site: &Site<'_>) -> Rewritten {
    let mut links = vec![];
    let mut broken = vec![];
    let finished = LINK.replace_all(html, |captures: &Captures<'_>| {
        let offset = || {
            captures
                .get(0)
                .and_then(|link| text_offset(&html[link.end()..]))
        };
        let href = unescape(&captures[1]);
        let url = match workspace_link(&href, site) {
            Ok(Some(WorkspaceLink::Explorer(url))) => {
                links.push(PageLink {
                    url: SOURCE_ROUTE.to_owned(),
                    offset: offset(),
                });
                return format!("<a href=\"{}\"", escape(&url));
            }
            Ok(Some(WorkspaceLink::Repository(url))) => url,
            Ok(None) => href,
            Err(message) => {
                broken.push(BrokenLink {
                    message,
                    offset: offset(),
                });
                return captures[0].to_owned();
            }
        };
        if is_external(&url) {
            return format!(
                "<a href=\"{}\" target=\"_blank\" rel=\"noreferrer\"",
                escape(&url)
            );
        }

        let rewritten = page_link(&url, site.clean_urls);
        if is_page_link(&url) {
            links.push(PageLink {
                url: rewritten.clone(),
                offset: offset(),
            });
        }

        format!("<a href=\"{}\"", escape(&rewritten))
    });

    Rewritten {
        html: finished.into_owned(),
        links,
        broken,
    }
}

/// Extract the starting source byte offset from the first `data-s` span inside
/// a link's body (with `html` starting immediately after `<a href="...">`).
fn text_offset(html: &str) -> Option<usize> {
    let (text, _) = html.split_once("</a>")?;
    let (_, rest) = text.split_once("data-s=\"")?;
    let (offset, _) = rest.split_once('"')?;

    offset.parse().ok()
}

/// Return `true` if internal `url` points to a site page rather than a local
/// fragment or static asset.
fn is_page_link(url: &str) -> bool {
    let path = &url[..url.find(['?', '#']).unwrap_or(url.len())];
    let extension = path.rsplit('.').next().unwrap_or_default().to_lowercase();

    !url.starts_with('#') && !FILE_EXTENSIONS.split(',').any(|known| known == extension)
}

/// Return `true` if `url` is protocol-relative (`//`) or has a URI scheme.
fn is_external(url: &str) -> bool {
    let letters = url
        .find(|char_: char| !char_.is_ascii_alphabetic())
        .unwrap_or(url.len());

    url.starts_with("//") || (letters > 0 && url[letters..].starts_with(':'))
}

/// Rewrite an internal `url` to the path served by the site.
///
/// Strips `.md` (or replaces it with `.html` when `clean_urls` is `false`),
/// rewrites `index.md` to its directory, and slugifies `#fragment` anchors.
/// Static asset links are returned unchanged.
fn page_link(url: &str, clean_urls: bool) -> String {
    if let Some(fragment) = url.strip_prefix('#') {
        return format!("#{}", slugify(&decode(fragment)));
    }

    if !is_page_link(url) {
        return url.to_owned();
    }

    let (rest, fragment) = url.split_once('#').unwrap_or((url, ""));
    let (path, query) = rest.split_at(rest.find('?').unwrap_or(rest.len()));

    let mut page = page_path(path, clean_urls);
    page.push_str(query);
    if !fragment.is_empty() {
        page.push('#');
        page.push_str(&slugify(&decode(fragment)));
    }
    if !page.starts_with('/') && !page.starts_with("./") {
        page.insert_str(0, "./");
    }

    decode(&page)
}

/// Rewrite a page path (without query or fragment) according to `clean_urls`.
fn page_path(path: &str, clean_urls: bool) -> String {
    let file_at = path.rfind('/').map_or(0, |slash| slash + 1);
    if path[file_at..].eq_ignore_ascii_case("index.md") {
        return path[..file_at].to_owned();
    }

    let Some(stem) = path.strip_suffix(".md") else {
        let served = clean_urls || path.ends_with('/') || has_extension(path, "html");
        return if served {
            path.to_owned()
        } else {
            format!("{path}.html")
        };
    };
    if clean_urls {
        return stem.to_owned();
    }

    format!("{stem}.html")
}

/// Return `true` if `path` ends with `.{extension}` (case-insensitive).
pub(crate) fn has_extension(path: &str, extension: &str) -> bool {
    Utf8Path::new(path)
        .extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

/// Percent-decode `text` like JavaScript `decodeURI`, preserving reserved URI
/// characters.
///
/// Returns `text` unchanged if the decoded bytes are not valid UTF-8.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut offset = 0;
    while offset < bytes.len() {
        let byte = text
            .get(offset + 1..offset + ENCODED_SIZE)
            .filter(|_| bytes[offset] == b'%')
            .and_then(|digits| u8::from_str_radix(digits, HEXADECIMAL).ok())
            .filter(|byte| !RESERVED.contains(byte));

        decoded.push(byte.unwrap_or(bytes[offset]));
        offset += if byte.is_some() { ENCODED_SIZE } else { 1 };
    }

    String::from_utf8(decoded).unwrap_or_else(|_| text.to_owned())
}

/// Decode HTML entities inside an `href` attribute emitted by `md-html`.
fn unescape(href: &str) -> String {
    href.replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// Escape special characters for an HTML attribute value.
fn escape(href: &str) -> String {
    href.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
