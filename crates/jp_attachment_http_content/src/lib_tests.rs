use jp_test::mock::{GET, MockServer};

use super::*;

#[tokio::test]
async fn html_content_type_is_case_insensitive() {
    let server = MockServer::start_async().await;
    let html = server
        .mock_async(|when, then| {
            when.method(GET).path("/html");
            then.status(200)
                .header("Content-Type", "Text/HTML; charset=utf-8")
                .body("<h1>Title</h1><script>hidden()</script>");
        })
        .await;
    let plain = server
        .mock_async(|when, then| {
            when.method(GET).path("/plain");
            then.status(200)
                .header("Content-Type", "text/plain")
                .body("<h1>Keep this literal</h1>");
        })
        .await;
    let urls = BTreeSet::from([
        Url::parse(&server.url("/html")).unwrap(),
        Url::parse(&server.url("/plain")).unwrap(),
    ]);

    let attachments = fetch_all(&urls).await.unwrap();

    html.assert();
    plain.assert();
    assert_eq!(
        attachments
            .iter()
            .map(Attachment::as_text)
            .collect::<Vec<_>>(),
        [Some("# Title"), Some("<h1>Keep this literal</h1>")]
    );
}

#[tokio::test]
async fn http_errors_are_not_attached_as_content() {
    let server = MockServer::start_async().await;
    let missing = server
        .mock_async(|when, then| {
            when.method(GET).path("/missing");
            then.status(404)
                .header("Content-Type", "text/html")
                .body("<h1>Not found</h1>");
        })
        .await;
    let unavailable = server
        .mock_async(|when, then| {
            when.method(GET).path("/unavailable");
            then.status(503)
                .header("Content-Type", "text/plain")
                .body("Service unavailable");
        })
        .await;
    let valid = server
        .mock_async(|when, then| {
            when.method(GET).path("/valid");
            then.status(200)
                .header("Content-Type", "text/plain")
                .body("Requested document");
        })
        .await;
    let valid_url = Url::parse(&server.url("/valid")).unwrap();
    let urls = BTreeSet::from([
        Url::parse(&server.url("/missing")).unwrap(),
        Url::parse(&server.url("/unavailable")).unwrap(),
        valid_url.clone(),
    ]);

    let attachments = fetch_all(&urls).await.unwrap();

    missing.assert();
    unavailable.assert();
    valid.assert();
    assert_eq!(attachments, [Attachment::text(
        valid_url,
        "Requested document"
    )]);
}

#[tokio::test]
async fn html_in_a_parameter_does_not_change_the_media_type() {
    let server = MockServer::start_async().await;
    let plain = server
        .mock_async(|when, then| {
            when.method(GET).path("/plain");
            then.status(200)
                .header("Content-Type", "text/plain; profile=\"html\"")
                .body("<h1>Keep this literal</h1>");
        })
        .await;
    let xhtml = server
        .mock_async(|when, then| {
            when.method(GET).path("/xhtml");
            then.status(200)
                .header("Content-Type", "application/xhtml+xml; charset=utf-8")
                .body("<h1>Title</h1>");
        })
        .await;
    let urls = BTreeSet::from([
        Url::parse(&server.url("/plain")).unwrap(),
        Url::parse(&server.url("/xhtml")).unwrap(),
    ]);

    let attachments = fetch_all(&urls).await.unwrap();

    plain.assert();
    xhtml.assert();
    assert_eq!(
        attachments
            .iter()
            .map(Attachment::as_text)
            .collect::<Vec<_>>(),
        [Some("<h1>Keep this literal</h1>"), Some("# Title")]
    );
}

mod html_to_markdown {
    use super::*;

    #[test]
    fn strips_scripts_and_styles() {
        let html = r"
            <html><body>
                <style>body { color: red; }</style>
                <script>alert('xss')</script>
                <p>Keep this</p>
            </body></html>
        ";
        let md = html_to_markdown(html).unwrap();
        assert!(!md.contains("color: red"));
        assert!(!md.contains("alert"));
        assert!(md.contains("Keep this"));
    }

    #[test]
    fn converts_headings_and_links() {
        let html = "<h1>Title</h1><p><a href=\"https://example.com\">Link</a></p>";
        let md = html_to_markdown(html).unwrap();
        assert!(md.contains("# Title"));
        assert!(md.contains("[Link](https://example.com)"));
    }

    #[test]
    fn strips_svg_and_iframes() {
        let html = "<p>Before</p><svg><rect/></svg><iframe src=\"x\"></iframe><p>After</p>";
        let md = html_to_markdown(html).unwrap();
        assert!(!md.contains("rect"));
        assert!(!md.contains("iframe"));
        assert!(md.contains("Before"));
        assert!(md.contains("After"));
    }

    #[test]
    fn empty_body() {
        let html = "<html><head></head><body></body></html>";
        let md = html_to_markdown(html).unwrap();
        assert!(md.trim().is_empty());
    }
}

mod is_binary {
    use super::*;

    #[test]
    fn binary_types() {
        assert!(is_binary("image/png"));
        assert!(is_binary("audio/mpeg"));
        assert!(is_binary("video/mp4"));
        assert!(is_binary("application/octet-stream"));
        assert!(is_binary("application/pdf"));
        assert!(is_binary("application/zip"));
    }

    #[test]
    fn text_types() {
        assert!(!is_binary("text/html; charset=utf-8"));
        assert!(!is_binary("text/plain"));
        assert!(!is_binary("application/json"));
    }
}

mod collapse_blank_lines {
    use super::*;

    #[test]
    fn preserves_single_and_double_newlines() {
        assert_eq!(collapse_blank_lines("a\nb\n\nc"), "a\nb\n\nc");
    }

    #[test]
    fn collapses_triple_plus() {
        assert_eq!(collapse_blank_lines("a\n\n\n\n\nb"), "a\n\nb");
    }

    #[test]
    fn trims_trailing_whitespace() {
        assert_eq!(collapse_blank_lines("hello\n\n\n"), "hello");
    }

    #[test]
    fn empty() {
        assert_eq!(collapse_blank_lines(""), "");
    }
}
