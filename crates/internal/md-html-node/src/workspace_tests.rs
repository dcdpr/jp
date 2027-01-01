use pretty_assertions::assert_eq;

use super::*;

const REPOSITORY: &str = "https://github.com/dcdpr/jp";

/// Test lookup with a served crate and an unserved `docs` site.
fn lookup(path: &str) -> Option<Entry> {
    let (directory, line_count, served) = match path {
        "" | "crates/x" => (true, 0, true),
        "crates/x/src/lib.rs" => (false, 3, true),
        "crates/x/src/my file.rs" => (false, 1, true),
        "docs/.vitepress" | "docs/rfd" => (true, 0, false),
        "docs/.vitepress/config.mts" => (false, 9, false),
        "docs/index.md" | "docs/guide.md" | "docs/rfd/index.md" | "docs/rfd/001-a.md" => {
            (false, 1, false)
        }
        _ => return None,
    };

    Some(Entry {
        directory,
        line_count,
        served,
    })
}

/// Test lookup where the source explorer serves no files.
fn unpublished(path: &str) -> Option<Entry> {
    lookup(path).map(|entry| Entry {
        served: false,
        ..entry
    })
}

const SITE: Site<'static> = Site {
    page: "rfd/001-a.md",
    root: "docs",
    repository: Some(REPOSITORY),
    clean_urls: true,
    lookup: &lookup,
};

const UNPUBLISHED: Site<'static> = Site {
    lookup: &unpublished,
    ..SITE
};

fn explorer(url: &str) -> WorkspaceLink {
    WorkspaceLink::Explorer(url.to_owned())
}

fn repository(rest: &str) -> WorkspaceLink {
    WorkspaceLink::Repository(format!("{REPOSITORY}/{rest}"))
}

#[test]
fn links_served_targets_to_the_explorer() {
    for (href, url) in [
        ("../../crates/x/src/lib.rs", "/source/crates/x/src/lib.rs"),
        (
            "../../crates/x/src/lib.rs#L2",
            "/source/crates/x/src/lib.rs#L2",
        ),
        (
            "../../crates/x/src/lib.rs#L2-L3",
            "/source/crates/x/src/lib.rs#L2-L3",
        ),
        (
            "../../crates/x/src/lib.rs#L2-3",
            "/source/crates/x/src/lib.rs#L2-L3",
        ),
        (
            "../../crates/x/src/lib.rs#2-3",
            "/source/crates/x/src/lib.rs#L2-L3",
        ),
        (
            "../../crates/x/src/lib.rs?plain=1#L2",
            "/source/crates/x/src/lib.rs#L2",
        ),
        (
            "../../crates/x/src/my%20file.rs",
            "/source/crates/x/src/my%20file.rs",
        ),
        ("../../crates/x", "/source/crates/x/"),
        ("../../crates/x/", "/source/crates/x/"),
        ("../..", "/source/"),
    ] {
        assert_eq!(
            workspace_link(href, &SITE),
            Ok(Some(explorer(url))),
            "{href}"
        );
    }
}

#[test]
fn explorer_file_urls_end_in_html_without_clean_urls() {
    let site = Site {
        clean_urls: false,
        ..SITE
    };

    assert_eq!(
        workspace_link("../../crates/x/src/lib.rs#L2", &site),
        Ok(Some(explorer("/source/crates/x/src/lib.rs.html#L2")))
    );
    assert_eq!(
        workspace_link("../../crates/x", &site),
        Ok(Some(explorer("/source/crates/x/")))
    );
}

#[test]
fn links_unserved_targets_to_the_repository() {
    for (href, rest) in [
        ("../../crates/x", "tree/HEAD/crates/x"),
        (
            "../../crates/x/src/lib.rs#L2-3",
            "blob/HEAD/crates/x/src/lib.rs#L2-L3",
        ),
        (
            "../../crates/x/src/lib.rs#by_rfd",
            "blob/HEAD/crates/x/src/lib.rs#by_rfd",
        ),
        (
            "../../crates/x/src/lib.rs?raw=true",
            "blob/HEAD/crates/x/src/lib.rs?raw=true",
        ),
        (
            "../../crates/x/src/lib.rs?plain=1#L2-3",
            "blob/HEAD/crates/x/src/lib.rs?plain=1#L2-L3",
        ),
        (
            "../../crates/x/src/my%20file.rs",
            "blob/HEAD/crates/x/src/my%20file.rs",
        ),
    ] {
        assert_eq!(
            workspace_link(href, &UNPUBLISHED),
            Ok(Some(repository(rest))),
            "{href}"
        );
    }
}

#[test]
fn links_non_page_site_files() {
    assert_eq!(
        workspace_link("../.vitepress/config.mts", &SITE),
        Ok(Some(repository("blob/HEAD/docs/.vitepress/config.mts")))
    );
    assert_eq!(
        workspace_link("../.vitepress", &SITE),
        Ok(Some(repository("tree/HEAD/docs/.vitepress")))
    );
}

// `./missing.md` is left for the dead-link check, which knows the site's pages.
#[test]
fn leaves_site_pages_and_public_files() {
    for href in [
        "./001-a.md",
        "./001-a",
        "001-a.html",
        "./missing.md",
        "./",
        "../",
        "../guide.md#setup",
        "../guide",
        "../public/logo.png",
    ] {
        assert_eq!(workspace_link(href, &SITE), Ok(None), "{href}");
    }
}

#[test]
fn skips_non_workspace_links() {
    for href in [
        "https://example.com/a.rs",
        "//example.com/a.rs",
        "mailto:a@example.com",
        "#summary",
        "?tab=1",
        "/rfd/",
        "../../../etc/passwd",
        "../../..",
        "",
    ] {
        assert_eq!(workspace_link(href, &SITE), Ok(None), "{href}");
    }
}

#[test]
fn leaves_unserved_targets_without_a_repository() {
    let site = Site {
        repository: None,
        ..UNPUBLISHED
    };

    assert_eq!(workspace_link("../../crates/x/src/lib.rs", &site), Ok(None));
}

#[test]
fn site_at_workspace_root_distinguishes_pages_from_source_files() {
    let site = Site {
        page: "README.md",
        root: ".",
        ..SITE
    };

    assert_eq!(
        workspace_link("crates/x/src/lib.rs", &site),
        Ok(Some(explorer("/source/crates/x/src/lib.rs")))
    );
    assert_eq!(workspace_link("docs/guide.md", &site), Ok(None));
    assert_eq!(workspace_link("docs/guide", &site), Ok(None));
}

// Broken links fail regardless of explorer or repository settings, so moved
// files are always caught.
#[test]
fn reports_missing_targets_and_lines() {
    let nowhere = Site {
        repository: None,
        ..UNPUBLISHED
    };
    for site in [SITE, UNPUBLISHED, nowhere] {
        for (href, problem) in [
            (
                "../../crates/x/src/gone.rs",
                "points at `crates/x/src/gone.rs`, which doesn't exist.",
            ),
            (
                "../../crates/x/src/lib.rs#L2-L9",
                "names lines 2 to 9, and the file has 3.",
            ),
            (
                "../../crates/x/src/lib.rs#L0-L2",
                "names lines 0 to 2, and the file has 3.",
            ),
            (
                "../../crates/x/src/lib.rs#L3-L2",
                "names lines 3 to 2, and the file has 3.",
            ),
            (
                "../../crates/x#L1-L2",
                "names lines 1 to 2 of `crates/x`, which is a directory.",
            ),
        ] {
            assert_eq!(
                workspace_link(href, &site),
                Err(format!("the link `{href}` {problem}"))
            );
        }
    }
}

#[test]
fn parses_line_range_fragments() {
    assert_eq!(parse_line_range("L12"), Some((12, 12)));
    assert_eq!(parse_line_range("L12-L24"), Some((12, 24)));
    assert_eq!(parse_line_range("L12-24"), Some((12, 24)));
    assert_eq!(parse_line_range("12-24"), Some((12, 24)));
    assert_eq!(parse_line_range("12"), None);
    assert_eq!(parse_line_range("labels"), None);
    assert_eq!(parse_line_range("L1a"), None);
}

#[test]
fn encodes_path_components_and_keeps_separators() {
    assert_eq!(encode_path("a b/c#d%20(1).rs"), "a%20b/c%23d%2520(1).rs");
}

#[test]
fn normalizes_posix_paths() {
    assert_eq!(normalize_path("docs/rfd/../../crates/x.rs"), "crates/x.rs");
    assert_eq!(normalize_path("docs/rfd/../../../x"), "../x");
    assert_eq!(normalize_path("./docs//rfd/"), "docs/rfd/");
    assert_eq!(normalize_path("a/.."), ".");
}
