//! Headless-browser tests for recording a tracked-file rename from the
//! missing-file banner, with mocked `fetch` responses.
//!
//! Run with `cargo test --target wasm32-unknown-unknown --test rename` using
//! `wasm-bindgen-test-runner`.
//! Builds empty on host targets without a DOM.

#![cfg(target_arch = "wasm32")]

use std::{
    cell::{Cell, RefCell},
    future::Future,
};

use jp_review_ui::mount;
use js_sys::{Promise, Reflect};
use pretty_assertions::assert_eq;
use serde_json::json;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{
    Document, Element, Event, EventInit, HtmlElement, HtmlInputElement, Request, Response,
    ResponseInit, Window,
};

wasm_bindgen_test_configure!(run_in_browser);

const ID: &str = "R-1h4k2m9";

const NEW_PATH_INPUT: &str = r#"input[aria-label="New file path"]"#;

thread_local! {
    /// Set to `true` after the mocked `POST /renames` request runs, switching
    /// subsequent responses from `a.md` to `b.md`.
    static RENAMED: Cell<bool> = const { Cell::new(false) };

    /// Request bodies sent to `POST /renames`.
    static BODIES: RefCell<Vec<String>> = const { RefCell::new(vec![]) };

    /// Number of review detail polls issued by the page.
    static POLLS: Cell<u32> = const { Cell::new(0) };
}

fn window() -> Window {
    web_sys::window().unwrap()
}

fn document() -> Document {
    window().document().unwrap()
}

/// Mock review detail response: `a.md` (missing) before rename, `b.md`
/// afterward.
fn detail() -> String {
    let (file, missing, revision) = if RENAMED.get() {
        ("b.md", json!([]), 2)
    } else {
        ("a.md", json!(["a.md"]), 1)
    };

    json!({
        "workspace": "jp",
        "revision": revision,
        "running": null,
        "working_tree_changed": false,
        "missing": missing,
        "review": {
            "id": ID,
            "title": "Notes",
            "status": "open",
            "author": "Jane",
            "created_at": "2026-11-17T10:00:00Z",
            "files": [file],
            "revision": revision,
            "version": 1,
            "versions": [
                { "number": 1, "created_at": "2026-11-17T10:00:00Z", "files": { file: "ab" } }
            ],
            "comments": [],
        },
    })
    .to_string()
}

fn file() -> String {
    json!({
        "review": ID,
        "version": 1,
        "path": if RENAMED.get() { "b.md" } else { "a.md" },
        "source": "Text.\n",
        "html": "<p><span data-s=\"0\" data-e=\"5\">Text.</span></p>\n",
    })
    .to_string()
}

/// Install a mocked `fetch` handler for review detail, file text, and `POST
/// /renames`.
fn serve() {
    let answer = Closure::<dyn Fn(Request) -> Promise>::new(|request: Request| {
        let url = request.url();
        let (status, body) = if request.method() == "POST" && url.ends_with("/renames") {
            let keep = Closure::once(|body: JsValue| {
                BODIES.with_borrow_mut(|bodies| bodies.push(body.as_string().unwrap_or_default()));
            });
            drop(request.text().unwrap().then(&keep));
            keep.forget();
            RENAMED.set(true);
            let renamed = json!({ "review": ID, "from": "a.md", "to": "b.md", "version": 2 });
            (201, renamed.to_string())
        } else if url.contains("/versions/1/file") {
            (200, file())
        } else if url.contains(&format!("/api/reviews/{ID}")) {
            POLLS.set(POLLS.get() + 1);
            (200, detail())
        } else {
            (404, r#"{"error":"Nothing here."}"#.to_owned())
        };
        let init = ResponseInit::new();
        init.set_status(status);
        let response = Response::new_with_opt_str_and_init(Some(&body), &init).unwrap();

        Promise::resolve(&JsValue::from(response))
    });
    Reflect::set(&window(), &JsValue::from_str("fetch"), answer.as_ref()).unwrap();
    answer.forget();
}

/// Poll `condition` for up to 5 seconds, panicking with `description` on
/// timeout.
async fn until(description: &str, condition: impl Fn() -> bool) {
    for _ in 0..50 {
        if condition() {
            return;
        }
        sleep(100).await;
    }

    panic!("waited five seconds for: {description}");
}

fn sleep(milliseconds: i32) -> impl Future<Output = ()> {
    let promise = Promise::new(&mut |resolve, _| {
        window()
            .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, milliseconds)
            .unwrap();
    });

    async move {
        JsFuture::from(promise).await.unwrap();
    }
}

fn find(within: &Element, selector: &str) -> Option<Element> {
    within.query_selector(selector).unwrap()
}

fn type_into(field: &HtmlInputElement, text: &str) {
    field.set_value(text);
    let init = EventInit::new();
    init.set_bubbles(true);
    field
        .dispatch_event(&Event::new_with_event_init_dict("input", &init).unwrap())
        .unwrap();
}

/// Mock review detail response for a review of `a.md` and `c.md`, both missing
/// from the working tree.
fn detail_of_two_missing() -> String {
    json!({
        "workspace": "jp",
        "revision": 1,
        "running": null,
        "working_tree_changed": false,
        "missing": ["a.md", "c.md"],
        "review": {
            "id": ID,
            "title": "Notes",
            "status": "open",
            "author": "Jane",
            "created_at": "2026-11-17T10:00:00Z",
            "files": ["a.md", "c.md"],
            "revision": 1,
            "version": 1,
            "versions": [{
                "number": 1,
                "created_at": "2026-11-17T10:00:00Z",
                "files": { "a.md": "ab", "c.md": "cd" }
            }],
            "comments": [],
        },
    })
    .to_string()
}

/// Install a mocked `fetch` handler for a review of two missing files: review
/// detail and file text.
fn serve_two_missing() {
    let answer = Closure::<dyn Fn(Request) -> Promise>::new(|request: Request| {
        let url = request.url();
        let (status, body) = if url.contains("/versions/1/file") {
            let path = if url.contains("path=c.md") {
                "c.md"
            } else {
                "a.md"
            };
            let file = json!({
                "review": ID,
                "version": 1,
                "path": path,
                "source": "Text.\n",
                "html": "<p><span data-s=\"0\" data-e=\"5\">Text.</span></p>\n",
            });
            (200, file.to_string())
        } else if url.contains(&format!("/api/reviews/{ID}")) {
            (200, detail_of_two_missing())
        } else {
            (404, r#"{"error":"Nothing here."}"#.to_owned())
        };
        let init = ResponseInit::new();
        init.set_status(status);
        let response = Response::new_with_opt_str_and_init(Some(&body), &init).unwrap();

        Promise::resolve(&JsValue::from(response))
    });
    Reflect::set(&window(), &JsValue::from_str("fetch"), answer.as_ref()).unwrap();
    answer.forget();
}

/// The missing-file banner in `container`, as its text and the value of its
/// field; `None` while it doesn't show.
fn banner(container: &Element) -> Option<(String, String)> {
    let field: HtmlInputElement = find(container, NEW_PATH_INPUT)?.unchecked_into();
    let notice = field.closest("[role=status]").unwrap()?;
    let text = find(&notice, "p")?.text_content()?;

    Some((text, field.value()))
}

/// A destination typed for one missing file belongs to that file: showing
/// another missing file starts its field empty.
#[wasm_bindgen_test]
async fn missing_file_banner_clears_input_when_another_file_is_shown() {
    serve_two_missing();
    let history = window().history().unwrap();
    history
        .replace_state_with_url(&JsValue::NULL, "", Some(&format!("/reviews/{ID}")))
        .unwrap();
    let container = document().create_element("div").unwrap();
    document().body().unwrap().append_child(&container).unwrap();
    let mounted = mount(&container);
    until("the missing-file banner to appear", || {
        banner(&container).is_some()
    })
    .await;
    let field: HtmlInputElement = find(&container, NEW_PATH_INPUT).unwrap().unchecked_into();
    type_into(&field, "b.md");
    assert_eq!(
        banner(&container),
        Some((
            "a.md is missing from the working tree. If it moved, enter its new path.".to_owned(),
            "b.md".to_owned()
        ))
    );

    // Show `c.md`, as the file picker does.
    history
        .push_state_with_url(
            &JsValue::NULL,
            "",
            Some(&format!("/reviews/{ID}?file=c.md")),
        )
        .unwrap();
    window()
        .dispatch_event(&Event::new("popstate").unwrap())
        .unwrap();

    until("the banner to name c.md with an empty field", || {
        banner(&container)
            == Some((
                "c.md is missing from the working tree. If it moved, enter its new path."
                    .to_owned(),
                String::new(),
            ))
    })
    .await;

    drop(mounted);
    container.remove();
}

#[wasm_bindgen_test]
async fn missing_file_banner_records_rename_and_preserves_input_across_polls() {
    serve();
    let path = format!("/reviews/{ID}");
    window()
        .history()
        .unwrap()
        .replace_state_with_url(&JsValue::NULL, "", Some(&path))
        .unwrap();
    let container = document().create_element("div").unwrap();
    document().body().unwrap().append_child(&container).unwrap();
    let mounted = mount(&container);
    until("the missing-file banner to appear", || {
        find(&container, NEW_PATH_INPUT).is_some()
    })
    .await;
    let field: HtmlInputElement = find(&container, NEW_PATH_INPUT).unwrap().unchecked_into();
    let notice = field.closest("[role=status]").unwrap().unwrap();
    assert_eq!(
        find(&notice, "p").unwrap().text_content().unwrap(),
        "a.md is missing from the working tree. If it moved, enter its new path."
    );

    type_into(&field, "b.md");
    let polls = POLLS.get();
    until("the page to poll again", || POLLS.get() > polls).await;
    assert!(field.is_connected(), "a poll leaves the field in place");
    assert_eq!(field.value(), "b.md");

    find(&notice, "button[type=submit]")
        .unwrap()
        .unchecked_into::<HtmlElement>()
        .click();
    until("the rename request to be sent", || {
        BODIES.with_borrow(|bodies| !bodies.is_empty())
    })
    .await;
    assert_eq!(BODIES.with_borrow(Clone::clone), [
        r#"{"from":"a.md","to":"b.md"}"#
    ]);
    until("the banner to disappear once the file is tracked", || {
        find(&container, NEW_PATH_INPUT).is_none()
    })
    .await;

    drop(mounted);
    container.remove();
}
