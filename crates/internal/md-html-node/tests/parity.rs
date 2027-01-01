//! Compare [`render_page`] output for every RFD, ticket, and wiki page against
//! the site's markdown-it snapshot.
//!
//! `just spike-md-html-diff` writes the markdown-it snapshot under
//! `tmp/spike-md-html/diff/site/` as one reduced file per document (one line
//! per tag or text run, without `<span>`s, comments, or attributes other than
//! `class`, `href`, `id`, and `type`).
//! This test reduces [`render_page`] output the same way into
//! `tmp/spike-md-html/parity/md-html/` and writes a diff report to
//! `tmp/spike-md-html/parity/summary.txt`.
//!
//! Three intentional differences are normalized out of both sides by
//! [`normalize`] so the summary highlights remaining discrepancies: syntax
//! highlighter classes on code blocks, `<label>` wrappers added by
//! `VitePress`'s task-list plugin, and the task-list container class.
//!
//! The summary also lists internal links reported by [`render_page`] that point
//! to missing site pages (the same condition the site dead-link check rejects).
//!
//! This test generates the report without failing on differences, and exits
//! early when no snapshot exists.
//! Documents edited after the snapshot was taken will appear in the diff.
#![cfg(not(target_arch = "wasm32"))]
#![expect(
    clippy::tests_outside_test_module,
    reason = "integration tests need no cfg(test) module: rust-lang/rust-clippy#11024"
)]

use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use md_html_node::{Entry, Kind, Page, Part, Request, render_page};
use regex::{Captures, Regex};

/// Document directories under `docs/`, paired with their [`Kind`] and mention
/// key prefix.
const ROUTES: [(&str, Kind, &str); 3] = [
    ("rfd/", Kind::Rfd, ""),
    ("ticket/", Kind::Ticket, "T-"),
    ("wiki/", Kind::Wiki, "W-"),
];

/// Non-document index pages under [`ROUTES`].
const INDEX_PAGES: [&str; 4] = ["index.md", "board.md", "priority.md", "all.md"];

/// Non-dot directories under `docs/` excluded from page scanning.
const EXCLUDED_DIRS: [&str; 3] = ["node_modules", "public", "README"];

/// Repository URL configured in site settings for external repository links.
const REPOSITORY: &str = "https://github.com/dcdpr/jp";

/// Maximum example document paths listed per difference in the summary.
const MAX_EXAMPLES: usize = 3;

/// Maximum differing words listed in the summary.
const MAX_WORDS: usize = 60;

/// Matches an HTML comment, tag, or text run.
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->|<[^>]*>|[^<]+").expect("valid regex"));

static ATTRIBUTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\s([\w:@-]+)="([^"]*)""#).expect("valid regex"));

static ENTITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&(#[xX]?[0-9a-fA-F]+|[a-zA-Z]+);").expect("valid regex"));

/// Per-instance attributes (`href`, `id`) stripped when grouping tags by kind.
static INSTANCE_ATTRS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#" (?:href|id)="[^"]*""#).expect("valid regex"));

/// Reduced output and metrics for one document rendered by [`render_page`].
struct Rendered {
    lines: Vec<String>,
    dead: Vec<String>,
    bytes: usize,
    plain_bytes: usize,
}

/// Aggregate tag or word counts across documents where the two renderers
/// differ.
#[derive(Default)]
struct Difference {
    site: usize,
    ours: usize,
    documents: Vec<String>,
}

fn decode(text: &str) -> String {
    ENTITY
        .replace_all(text, |found: &Captures<'_>| {
            let name = &found[1];
            let code = match name.strip_prefix('#') {
                Some(number) => match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => number.parse().ok(),
                },
                None => match name {
                    "amp" => Some(u32::from('&')),
                    "lt" => Some(u32::from('<')),
                    "gt" => Some(u32::from('>')),
                    "quot" => Some(u32::from('"')),
                    "apos" => Some(u32::from('\'')),
                    "nbsp" => Some(0xa0),
                    _ => None,
                },
            };

            code.and_then(char::from_u32)
                .map_or_else(|| found[0].to_owned(), String::from)
        })
        .into_owned()
}

/// Format an HTML tag with only the attributes relevant to parity comparison.
fn tag_line(tag: &str) -> String {
    let name: String = tag
        .trim_start_matches(['<', '/'])
        .chars()
        .take_while(|char_| char_.is_alphanumeric() || matches!(char_, '_' | '-'))
        .collect();
    if tag.starts_with("</") {
        return format!("</{name}>");
    }

    let mut kept: Vec<String> = ATTRIBUTE
        .captures_iter(tag)
        .filter(|found| matches!(&found[1], "class" | "href" | "id" | "type"))
        .map(|found| format!("{}=\"{}\"", &found[1], decode(&found[2])))
        .collect();
    kept.sort();
    kept.insert(0, name);

    format!("<{}>", kept.join(" "))
}

/// Reduce `html` to one line per retained tag or whitespace-collapsed text run.
fn reduce(html: &str) -> Vec<String> {
    fn flush(lines: &mut Vec<String>, text: &mut String) {
        // Heading permalinks use a zero-width space as their link text.
        let run = decode(text).replace('\u{200b}', "");
        let run = run.split_whitespace().collect::<Vec<_>>().join(" ");
        if !run.is_empty() {
            lines.push(run);
        }
        text.clear();
    }

    let mut lines = vec![];
    let mut text = String::new();
    for token in TOKEN.find_iter(html).map(|found| found.as_str()) {
        if token.starts_with("<!--") {
            continue;
        }
        if !token.starts_with('<') {
            text.push_str(token);
            continue;
        }
        let span = token
            .trim_start_matches(['<', '/'])
            .strip_prefix("span")
            .is_some_and(|rest| {
                rest.starts_with(|char_: char| char_ == '>' || char_.is_whitespace())
            });
        if span {
            continue;
        }

        flush(&mut lines, &mut text);
        lines.push(tag_line(token));
    }
    flush(&mut lines, &mut text);

    lines
}

/// Strip intentional differences between the two renderers from `lines`.
fn normalize(lines: Vec<String>) -> Vec<String> {
    static TASK_ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#" id="task-item-[0-9]+""#).expect("valid regex"));

    lines
        .into_iter()
        .filter(|line| line != "<label class=\"task-list-item-label\">" && line != "</label>")
        .map(|line| {
            if line.starts_with("<pre class=\"shiki ") {
                "<pre>".to_owned()
            } else if line.starts_with("<code class=\"language-") {
                "<code>".to_owned()
            } else if line == "<ul class=\"task-list-container\">" {
                "<ul class=\"contains-task-list\">".to_owned()
            } else if line.starts_with("<input ") {
                TASK_ID.replace(&line, "").into_owned()
            } else {
                line
            }
        })
        .collect()
}

fn count<'a>(keys: impl Iterator<Item = &'a str>) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for key in keys {
        *counts.entry(key.to_owned()).or_default() += 1;
    }

    counts
}

/// Count opening tags in `lines` after stripping per-instance attributes.
fn tags(lines: &[String]) -> BTreeMap<String, usize> {
    let tags: Vec<String> = lines
        .iter()
        .filter(|line| line.starts_with('<') && !line.starts_with("</"))
        .map(|line| INSTANCE_ATTRS.replace_all(line, "").into_owned())
        .collect();

    count(tags.iter().map(String::as_str))
}

fn words(lines: &[String]) -> BTreeMap<String, usize> {
    count(
        lines
            .iter()
            .filter(|line| !line.starts_with('<'))
            .flat_map(|line| line.split(' ')),
    )
}

/// Record tag or word count differences between `site` and `ours` for `page`.
fn tally(
    totals: &mut BTreeMap<String, Difference>,
    page: &str,
    site: &BTreeMap<String, usize>,
    ours: &BTreeMap<String, usize>,
) {
    for key in site.keys().chain(ours.keys()) {
        let (theirs, mine) = (
            site.get(key).copied().unwrap_or(0),
            ours.get(key).copied().unwrap_or(0),
        );
        if theirs == mine {
            continue;
        }

        let total = totals.entry(key.clone()).or_default();
        // Avoid double-counting keys present in both maps.
        if total.documents.last().is_some_and(|last| last == page) {
            continue;
        }
        total.site += theirs;
        total.ours += mine;
        total.documents.push(page.to_owned());
    }
}

fn table(out: &mut String, title: &str, totals: &BTreeMap<String, Difference>, limit: usize) {
    let mut rows: Vec<_> = totals.iter().collect();
    rows.sort_by_key(|(_, total)| std::cmp::Reverse(total.site.abs_diff(total.ours)));

    let _ = writeln!(out, "{title} ({} in all)", totals.len());
    let _ = writeln!(out, "   site md-html  docs");
    for (key, total) in rows.into_iter().take(limit) {
        let _ = writeln!(
            out,
            "{:>7} {:>7} {:>5}  {key}",
            total.site,
            total.ours,
            total.documents.len()
        );
        for page in total.documents.iter().take(MAX_EXAMPLES) {
            let _ = writeln!(out, "                         in {page}");
        }
    }
    let _ = writeln!(out);
}

/// Collect all Markdown page paths under `docs` relative to `docs`, sorted.
fn pages(docs: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, found: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            if entry.file_type().unwrap().is_dir() {
                if !name.starts_with('.') && !EXCLUDED_DIRS.contains(&name.as_str()) {
                    walk(&entry.path(), &format!("{prefix}{name}/"), found);
                }
                continue;
            }

            let markdown = Path::new(&name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("md"));
            if markdown {
                found.push(format!("{prefix}{name}"));
            }
        }
    }

    let mut found = vec![];
    walk(docs, "", &mut found);
    found.sort();

    found
}

/// Infer the [`Kind`] of `page` from its route prefix.
fn kind_of(page: &str) -> Kind {
    ROUTES
        .iter()
        .find(|(route, ..)| page.starts_with(route))
        .map_or(Kind::Page, |(_, kind, _)| *kind)
}

fn docs() -> PathBuf {
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");

    Path::new(&manifest).join("../../../docs")
}

/// Map each document mention key to its site-relative path, excluding templates
/// and index pages.
fn known_documents(pages: &[String]) -> BTreeMap<String, String> {
    let mut documents = BTreeMap::new();
    for page in pages {
        let Some((_, _, prefix)) = ROUTES.iter().find(|(route, ..)| page.starts_with(route)) else {
            continue;
        };
        let file = page.rsplit('/').next().unwrap_or_default();
        let id = file.split('-').next().unwrap_or_default();
        if id != "000" && !INDEX_PAGES.contains(&file) {
            documents.insert(format!("{prefix}{id}"), page.clone());
        }
    }

    documents
}

/// Return `true` if internal link `url` on `page` resolves to an existing
/// Markdown file under `docs`.
fn has_page(docs: &Path, page: &str, url: &str) -> bool {
    let path = &url[..url.find(['?', '#']).unwrap_or(url.len())];
    let path = path.strip_suffix(".html").unwrap_or(path);
    let from = match path.strip_prefix('/') {
        Some(_) => docs.to_owned(),
        None => docs.join(page).parent().unwrap().to_owned(),
    };
    let index = if path.is_empty() || path.ends_with('/') {
        "index"
    } else {
        ""
    };

    PathBuf::from(format!(
        "{}/{}{index}.md",
        from.display(),
        path.trim_start_matches('/')
    ))
    .is_file()
}

/// Describe the file or directory at workspace-relative `path`.
///
/// Reports every existing path as shown by the source explorer, without the
/// site's check that git tracks it.
fn entry(docs: &Path, path: &str) -> Option<Entry> {
    let file = docs.join("..").join(path);
    let directory = fs::metadata(&file).ok()?.is_dir();
    let text = if directory {
        String::new()
    } else {
        String::from_utf8_lossy(&fs::read(&file).ok()?).into_owned()
    };

    Some(Entry {
        directory,
        line_count: text.lines().count().try_into().unwrap(),
        served: true,
    })
}

fn size(page: &Page) -> usize {
    page.parts
        .iter()
        .map(|part| match part {
            Part::Html(text) | Part::Template(text) => text.len(),
        })
        .sum()
}

/// Render `page` under `docs` and collect its reduced HTML, broken links, and
/// byte sizes.
fn rendered(docs: &Path, page: &str, kind: Kind, documents: &BTreeMap<String, String>) -> Rendered {
    let source = fs::read_to_string(docs.join(page)).unwrap();
    let mut request = Request {
        page: page.to_owned(),
        kind,
        site: "docs".to_owned(),
        repository: Some(REPOSITORY.to_owned()),
        clean_urls: true,
        omit_ranges: false,
        documents: documents.clone(),
    };
    let lookup = |path: &str| entry(docs, path);
    let rendered = render_page(&source, &request, &lookup);
    request.omit_ranges = true;
    let plain = render_page(&source, &request, &lookup);
    let html: String = rendered
        .parts
        .iter()
        .map(|part| match part {
            Part::Html(text) | Part::Template(text) => text.as_str(),
        })
        .collect();
    let dead =
        rendered
            .links
            .iter()
            .filter(|link| !has_page(docs, page, &link.url))
            .map(|link| format!("{page}:{}: {}", link.line.unwrap_or(0), link.url))
            .chain(rendered.problems.iter().map(|problem| {
                format!("{page}:{}: {}", problem.line.unwrap_or(0), problem.message)
            }))
            .collect();

    Rendered {
        lines: normalize(reduce(&html)),
        dead,
        bytes: size(&rendered),
        plain_bytes: size(&plain),
    }
}

#[test]
fn compare_with_the_site_snapshot() {
    let docs = docs();
    let out = docs.join("../tmp/spike-md-html");
    let snapshot = out.join("diff/site");
    if !snapshot.is_dir() {
        return;
    }

    let pages = pages(&docs);
    let documents = known_documents(&pages);

    let mut compared = 0;
    let mut different = vec![];
    let mut dead = vec![];
    let (mut bytes, mut plain_bytes) = (0, 0);
    let mut tag_totals = BTreeMap::new();
    let mut word_totals = BTreeMap::new();
    for page in pages {
        let Ok(site) = fs::read_to_string(snapshot.join(format!("{page}.txt"))) else {
            continue;
        };
        // An empty page appears as a single blank line in the snapshot.
        let site = site.lines().filter(|line| !line.is_empty());
        let site = normalize(site.map(str::to_owned).collect());
        let document = rendered(&docs, &page, kind_of(&page), &documents);
        let ours = document.lines;
        dead.extend(document.dead);
        bytes += document.bytes;
        plain_bytes += document.plain_bytes;

        let reduced = out.join(format!("parity/md-html/{page}.txt"));
        fs::create_dir_all(reduced.parent().unwrap()).unwrap();
        fs::write(reduced, format!("{}\n", ours.join("\n"))).unwrap();

        compared += 1;
        if site != ours {
            different.push(page.clone());
        }
        tally(&mut tag_totals, &page, &tags(&site), &tags(&ours));
        tally(&mut word_totals, &page, &words(&site), &words(&ours));
    }

    let mut summary = String::new();
    let _ = writeln!(
        summary,
        "documents: {compared}, of which {} reduce to the same lines\n",
        compared - different.len()
    );
    table(
        &mut summary,
        "Tags with count differences",
        &tag_totals,
        usize::MAX,
    );
    table(
        &mut summary,
        "Words with count differences",
        &word_totals,
        MAX_WORDS,
    );
    let _ = writeln!(summary, "Documents that differ ({})", different.len());
    for page in &different {
        let _ = writeln!(summary, "  {page}");
    }
    let _ = writeln!(
        summary,
        "\nHTML: {bytes} bytes with byte ranges, {plain_bytes} bytes without"
    );
    let _ = writeln!(summary, "\nBroken internal links ({})", dead.len());
    for link in &dead {
        let _ = writeln!(summary, "  {link}");
    }
    fs::write(out.join("parity/summary.txt"), summary).unwrap();

    assert!(
        compared > 0,
        "no snapshot matches a document under {}",
        docs.display()
    );
}
