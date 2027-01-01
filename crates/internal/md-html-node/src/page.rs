//! Render an RFD, ticket, wiki page, or standalone site page into [`Part`]s.
//!
//! [`render`] returns static HTML segments alongside framework template tags
//! (header components and document-mounted components) that the site assembles
//! into the final page.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

use camino::Utf8Path;
use doc::{
    heading::{Heading, headings},
    references::link,
};
use md_html::{Markup, Options, TextLink, render_with};
use regex::Regex;
use serde::{Deserialize, Serialize};
use ticket::{checklist::items, parse::description_end};

use crate::{
    header::{Header, header},
    links::{Site, rewrite_links},
    mentions::mentions,
    source::Source,
    workspace::Lookup,
};

/// Trailing custom heading anchor `{#id}` with preceding whitespace.
static CUSTOM_ANCHOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+\{#([\w-]+)\}\s*$").expect("valid regex"));

/// Opening marker emitted by `md-html` for a mounted component block.
const COMPONENT_OPEN: &str = "<!--component ";

/// Document kind determining header, mention-linking, and checklist rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Rfd,
    Ticket,
    Wiki,

    /// Standalone documentation page without a metadata block or auto-linked
    /// document mentions.
    Page,
}

impl Kind {
    /// Return the lowercase kind string expected by site components.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Rfd => "rfd",
            Self::Ticket => "ticket",
            Self::Wiki => "wiki",
            Self::Page => "page",
        }
    }
}

/// Parameters describing the page and site context for [`render`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Request {
    /// Page path relative to the site source directory (e.g.
    /// `rfd/042-slug.md`).
    pub page: String,

    pub kind: Kind,

    /// Site source directory relative to the repository root (`docs`, or `.`
    /// when the repository root is the site root).
    pub site: String,

    /// Repository URL on the forge without a trailing `/`.
    /// When `None`, links to workspace files the source explorer does not show
    /// are left as written.
    #[serde(default)]
    pub repository: Option<String>,

    /// Whether the site serves pages without `.html` extensions.
    pub clean_urls: bool,

    /// Whether to omit source-mapping `<span>` wrappers from rendered text.
    #[serde(default)]
    pub omit_ranges: bool,

    /// Known documents mapped from mention key to site-relative path (e.g.
    /// `042` -> `rfd/042-slug.md`, `T-005zd00` -> `ticket/005zd00-slug.md`,
    /// `W-0a1b2c3` -> `wiki/0a1b2c3-slug.md`).
    #[serde(default)]
    pub documents: BTreeMap<String, String>,
}

/// One segment of a rendered page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// Static HTML inserted directly via `v-html`.
    Html(String),

    /// Vue template markup (component tags or wrapper tags around child parts).
    Template(String),
}

/// Internal link to another site page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    /// Rewritten relative URL as emitted in the rendered HTML.
    pub url: String,

    /// 1-based source line number where the link text starts, if known.
    pub line: Option<usize>,
}

/// Rendered page output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Page {
    /// Text of the first level-1 heading, or an empty string if absent.
    pub title: String,

    /// Ordered HTML and template segments comprising the page.
    pub parts: Vec<Part>,

    /// Internal page links collected for dead-link verification.
    pub links: Vec<Link>,

    /// Links to workspace files that do not exist or lack the lines the link
    /// names.
    /// A page with any should fail the site build.
    pub problems: Vec<Problem>,
}

/// A mistake in a document that should fail the site build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub message: String,

    /// 1-based source line number, if known.
    pub line: Option<usize>,
}

/// Links and problems collected while rewriting a page.
#[derive(Default)]
struct Collected {
    links: Vec<Link>,
    problems: Vec<Problem>,
}

/// Render Markdown `source` according to `request`.
///
/// `lookup` describes the workspace files that links in `source` target.
/// Byte offsets in `data-s` and `data-e` attributes index into `source`.
#[must_use]
pub fn render(source: &str, request: &Request, lookup: &Lookup<'_>) -> Page {
    let source = Source::new(source);
    let site = Site {
        page: &request.page,
        root: &request.site,
        repository: request.repository.as_deref(),
        clean_urls: request.clean_urls,
        lookup,
    };
    let (title, mut parts) = render_parts(&source, request, request.omit_ranges);
    let mut collected = rewrite_part_links(&mut parts, &site, &source);

    // Line numbers come from source-mapped `data-s` attributes, which are absent
    // when `omit_ranges` is true. Re-render with ranges enabled and copy line
    // numbers across the matching lists.
    if request.omit_ranges && !(collected.links.is_empty() && collected.problems.is_empty()) {
        let (_, mut mapped) = render_parts(&source, request, false);
        let mapped = rewrite_part_links(&mut mapped, &site, &source);
        if mapped.links.len() == collected.links.len() {
            for (link, mapped) in collected.links.iter_mut().zip(mapped.links) {
                link.line = mapped.line;
            }
        }
        if mapped.problems.len() == collected.problems.len() {
            for (problem, mapped) in collected.problems.iter_mut().zip(mapped.problems) {
                problem.line = mapped.line;
            }
        }
    }

    Page {
        title,
        parts,
        links: collected.links,
        problems: collected.problems,
    }
}

/// Rewrite the link `href`s in the HTML of `parts` for `site`, and return the
/// internal page links and broken workspace links in document order.
fn rewrite_part_links(parts: &mut [Part], site: &Site<'_>, source: &Source<'_>) -> Collected {
    let line = |offset: Option<usize>| offset.map(|offset| source.line_of(offset) + 1);
    let mut collected = Collected::default();
    for part in parts {
        let Part::Html(html) = part else {
            continue;
        };
        let rewritten = rewrite_links(html, site);
        *html = rewritten.html;
        collected
            .links
            .extend(rewritten.links.into_iter().map(|link| Link {
                url: link.url,
                line: line(link.offset),
            }));
        collected
            .problems
            .extend(rewritten.broken.into_iter().map(|link| Problem {
                message: link.message,
                line: line(link.offset),
            }));
    }

    collected
}

/// Render `source` into its title and [`Part`] list before rewriting link
/// `href`s, without source-mapping `<span>` wrappers when `omit_ranges` is
/// `true`.
fn render_parts(source: &Source<'_>, request: &Request, omit_ranges: bool) -> (String, Vec<Part>) {
    let text = source.text;
    let doc_headings = headings(text);
    let mut options = Options {
        markup: Markup::VitePress,
        front_matter: true,
        omit_ranges,
        join_wrapped_rows: true,
        links: if request.kind == Kind::Page {
            vec![]
        } else {
            mention_links(source, &doc_headings, request)
        },
        checklist: if request.kind == Kind::Ticket {
            checklist(source)
        } else {
            BTreeMap::new()
        },
        ..Options::default()
    };
    populate_anchors(source, &doc_headings, &mut options);

    let title = doc_headings
        .iter()
        .find(|heading| heading.level == 1)
        .map_or_default(|heading| heading.text.clone());
    let mut parts = vec![];
    let header = (request.kind != Kind::Page)
        .then(|| header(source, request.kind, &options))
        .flatten();
    let Some(header) = header else {
        body_parts(&render_with(text, &options).html, &mut parts);
        return (title, parts);
    };

    let omitted = format!("<!--omitted {}-->", options.omit.len());
    options.omit.push(header.block.clone());
    let html = render_with(text, &options).html;
    // If the placeholder was not emitted, the metadata block did not parse as a
    // standalone block; keep the rendered HTML as-is.
    match html.split_once(&omitted) {
        Some((title_html, body)) => {
            headed_parts(title_html, header, body, request.kind, &mut parts);
        }
        None => body_parts(&html, &mut parts),
    }

    (title, parts)
}

/// Populate heading anchors in `options` from explicit `{#id}` suffixes or
/// heading text slugs, omitting any explicit `{#id}` suffix from the heading
/// text.
fn populate_anchors(source: &Source<'_>, headings: &[Heading], options: &mut Options) {
    for heading in headings {
        let custom = source.lines.get(heading.line).and_then(|line| {
            let captures = CUSTOM_ANCHOR.captures(line)?;
            let id = captures.get(1)?;
            let start = source.line_start(heading.line) + captures.get(0)?.start();
            // Include the closing `}` after the anchor ID.
            let end = source.line_start(heading.line) + id.end() + 1;

            Some((id.as_str().to_owned(), start..end))
        });
        let id = match custom {
            Some((id, range)) => {
                options.omit.push(range);
                id
            }
            None => heading.slug.clone(),
        };
        options.anchors.insert(heading.line, id);
    }
}

/// Resolve known document mentions in `source` into [`TextLink`] entries,
/// skipping self-links and mentions on heading lines.
fn mention_links(source: &Source<'_>, headings: &[Heading], request: &Request) -> Vec<TextLink> {
    let heading_lines: BTreeSet<usize> = headings.iter().map(|heading| heading.line).collect();
    let page = Utf8Path::new(&request.page);

    mentions(source.text)
        .into_iter()
        .filter_map(|mention| {
            let target = request.documents.get(&mention.key)?;
            let line = source.line_of(mention.range.start);
            if *target == request.page || heading_lines.contains(&line) {
                return None;
            }

            let target = Utf8Path::new(target);
            let mut href = link(page.parent()?, target.parent()?, target.file_name()?);
            if !href.starts_with('.') {
                href.insert_str(0, "./");
            }
            if let Some(section) = mention.section {
                href.push('#');
                href.push_str(&section);
            }

            Some(TextLink {
                range: mention.range,
                href,
            })
        })
        .collect()
}

/// Extract ticket description checklist items mapped from 0-based line number
/// to the item text matched by `jp ticket edit --check`.
///
/// Checklist items inside comments are excluded because only description
/// checkboxes are interactive.
fn checklist(source: &Source<'_>) -> BTreeMap<usize, String> {
    let end = description_end(source.text).min(source.lines.len());

    items(&source.lines[..end].join("\n"))
        .into_iter()
        .map(|item| (item.line, item.text))
        .collect()
}

/// Combine the title HTML, compact header parts, body HTML, optional wiki
/// children component, and footer into `parts`.
fn headed_parts(title: &str, header: Header, body: &str, kind: Kind, parts: &mut Vec<Part>) {
    push_html(parts, &with_status(title, header.status.as_deref()));
    parts.extend(header.parts);
    body_parts(body, parts);
    // Hub wiki pages with no body text list their child pages automatically.
    if kind == Kind::Wiki && body.trim().is_empty() {
        parts.push(Part::Template("<WikiChildren />".to_owned()));
    }
    parts.extend(header.footer.map(Part::Html));
}

/// Split `html` on `<!--component ...-->` markers, pushing static HTML and
/// unescaped template tags to `parts`.
fn body_parts(html: &str, parts: &mut Vec<Part>) {
    let mut rest = html;
    while let Some(start) = rest.find(COMPONENT_OPEN) {
        let Some(size) = rest[start..].find("-->") else {
            break;
        };
        let tag = &rest[start + COMPONENT_OPEN.len()..start + size];

        push_html(parts, &rest[..start]);
        parts.push(Part::Template(unescape(tag)));
        rest = &rest[start + size + "-->".len()..];
    }
    push_html(parts, rest);
}

/// Push non-blank `html` onto `parts`.
fn push_html(parts: &mut Vec<Part>, html: &str) {
    if !html.trim().is_empty() {
        parts.push(Part::Html(html.to_owned()));
    }
}

/// Insert a wiki status badge inside the `<h1>` element before its permalink
/// (or before `</h1>` if no permalink is present).
fn with_status(title: &str, status: Option<&str>) -> String {
    let at = title.find("<h1").and_then(|open| {
        let close = open + title[open..].find("</h1>")?;
        let permalink = title[open..close].find(" <a class=\"header-anchor\"");

        Some(permalink.map_or(close, |permalink| open + permalink))
    });
    let (Some(status), Some(at)) = (status, at) else {
        return title.to_owned();
    };

    format!("{}{status}{}", &title[..at], &title[at..])
}

/// Decode HTML entities inside a component marker emitted by `md-html`.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
