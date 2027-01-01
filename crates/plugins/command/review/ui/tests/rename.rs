//! The review page of a file the working tree no longer holds, mounted in a
//! headless browser, with the server's answers mocked.
//!
//! Run with `cargo test --target wasm32-unknown-unknown --test rename`, and
//! `wasm-bindgen-test-runner` as the target's runner; the host has no DOM, and
//! builds this file empty.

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

/// The field the path a file moved to is typed in.
const FIELD: &str = r#"input[aria-label="The path the file is at now"]"#;

thread_local! {
    /// Whether the page asked the server to record a rename, after which the
    /// server tracks the file as `b.md`.
    static RENAMED: Cell<bool> = const { Cell::new(false) };

    /// The body of each rename the page asked the server to record.
    static BODIES: RefCell<Vec<String>> = const { RefCell::new(vec![]) };

    /// How many times the page asked for the review.
    static POLLS: Cell<u32> = const { Cell::new(0) };
}

fn window() -> Window {
    web_sys::window().unwrap()
}

fn document() -> Document {
    window().document().unwrap()
}

/// What the server answers for the review: a review of `a.md`, which the
/// working tree no longer holds, until the rename is recorded; a review of
/// `b.md` after.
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

/// Answer the page's requests: the review, its file, and a rename, whose body
/// is kept in [`BODIES`]; a 404 for any other.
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

/// Wait for `holds` to hold, for up to five seconds, failing with `what`.
async fn until(what: &str, holds: impl Fn() -> bool) {
    for _ in 0..50 {
        if holds() {
            return;
        }
        sleep(100).await;
    }

    panic!("waited five seconds for: {what}");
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

/// The element in `within` matching `selector`, if there is one.
fn find(within: &Element, selector: &str) -> Option<Element> {
    within.query_selector(selector).unwrap()
}

/// Type `text` into `field`, as the keyboard does.
fn type_into(field: &HtmlInputElement, text: &str) {
    field.set_value(text);
    let init = EventInit::new();
    init.set_bubbles(true);
    field
        .dispatch_event(&Event::new_with_event_init_dict("input", &init).unwrap())
        .unwrap();
}

/// The page says the file shown is gone and takes the path it moved to.
/// What is typed survives the page's next poll, and the rename asked for names
/// both paths; once the server tracks the file where it is, the notice goes.
#[wasm_bindgen_test]
async fn a_file_gone_from_the_working_tree_is_renamed_from_its_notice() {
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
    until("the notice of the missing file shows", || {
        find(&container, FIELD).is_some()
    })
    .await;
    let field: HtmlInputElement = find(&container, FIELD).unwrap().unchecked_into();
    let notice = field.closest("[role=status]").unwrap().unwrap();
    assert_eq!(
        find(&notice, "p").unwrap().text_content().unwrap(),
        "a.md is gone from the working tree. If it moved, enter the path it is at now."
    );

    type_into(&field, "b.md");
    let polls = POLLS.get();
    until("the page polls again", || POLLS.get() > polls).await;
    assert!(field.is_connected(), "a poll leaves the field in place");
    assert_eq!(field.value(), "b.md");

    find(&notice, "button[type=submit]")
        .unwrap()
        .unchecked_into::<HtmlElement>()
        .click();
    until("the page asks for the rename", || {
        BODIES.with_borrow(|bodies| !bodies.is_empty())
    })
    .await;
    assert_eq!(BODIES.with_borrow(Clone::clone), [
        r#"{"from":"a.md","to":"b.md"}"#
    ]);
    until("the notice goes once the file is tracked", || {
        find(&container, FIELD).is_none()
    })
    .await;

    drop(mounted);
    container.remove();
}
