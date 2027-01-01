//! Headless-browser tests for starting an automated review from the composer of
//! a delegated review, watching the countdown to its next run, and cancelling
//! it, with mocked `fetch` responses.
//!
//! Run with `cargo test --target wasm32-unknown-unknown --test automation`
//! using `wasm-bindgen-test-runner`.
//! Builds empty on host targets without a DOM.
//!
//! The test page does not load the UI stylesheet, so what a wide and a narrow
//! screen show are both in the document.

#![cfg(target_arch = "wasm32")]

use std::{
    cell::{Cell, RefCell},
    future::Future,
};

use jp_review_ui::{Mounted, mount};
use js_sys::{Promise, Reflect};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{
    Document, Element, Event, EventInit, HtmlElement, HtmlInputElement, Request, Response,
    ResponseInit, Window,
};

wasm_bindgen_test_configure!(run_in_browser);

const ID: &str = "R-1h4k2m9";

/// Where the automated review the mocked server holds stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// None was started.
    Idle,

    /// One waits to start its first pass, after `POST /automations`.
    Waiting,

    /// It was cancelled, after `POST /stop`.
    Cancelled,
}

thread_local! {
    static STAGE: Cell<Stage> = const { Cell::new(Stage::Idle) };

    /// Whether the review holds a proposal that waits for an answer.
    static PROPOSED: Cell<bool> = const { Cell::new(false) };

    /// The path and body of each `POST` the page sent.
    static POSTS: RefCell<Vec<(String, String)>> = const { RefCell::new(vec![]) };
}

fn window() -> Window {
    web_sys::window().unwrap()
}

fn document() -> Document {
    window().document().unwrap()
}

/// The automated review the mocked server holds, as recorded at each stage.
fn automation() -> Option<Value> {
    let started = json!({
        "number": 1,
        "author": "Jane",
        "created_at": "2026-11-17T10:00:00Z",
        "profile": "rfd",
        "max_rounds": 3,
        "escalate": false,
        "version": 1,
        "runs": [{ "round": 1, "kind": "delegation", "number": 1 }],
    });
    let mut automation = started;
    match STAGE.get() {
        Stage::Idle => return None,
        Stage::Waiting => {
            automation["next"] =
                json!({ "round": 1, "kind": "pass", "at": "2026-11-17T10:01:05Z" });
        }
        Stage::Cancelled => {
            automation["ended"] =
                json!({ "reason": "cancelled", "at": "2026-11-17T10:01:02Z", "version": 1 });
        }
    }

    Some(automation)
}

/// Mock review detail response for a review of `a.md`, on a server with the
/// profile `rfd` that runs automated reviews.
fn detail() -> String {
    let stage = STAGE.get();
    let revision = match stage {
        Stage::Idle => 1,
        Stage::Waiting => 2,
        Stage::Cancelled => 3,
    };
    let waiting = (stage == Stage::Waiting).then(|| {
        json!({
            "number": 1,
            "stoppable": true,
            "next": { "round": 1, "kind": "pass", "number": 1, "in_secs": 5 }
        })
    });
    let proposal = PROPOSED.get().then(|| {
        json!({
            "id": format!("{ID}#1"),
            "status": "proposed",
            "role": "reviewer",
            "author": "rfd",
            "created_at": "2026-11-17T10:00:00Z",
            "anchor": {
                "version": 1,
                "path": "a.md",
                "range": "1",
                "projected": { "version": 1, "range": "1", "bytes": [0, 5] },
                "outdated": false
            },
            "body": "Name it.",
            "body_html": "<p>Name it.</p>",
            "proposal": { "delegation": 1, "profile": "rfd" },
        })
    });

    json!({
        "workspace": "jp",
        "revision": revision,
        "running": null,
        "working_tree_changed": false,
        "profiles": [{ "name": "rfd", "label": "RFD review", "default": true }],
        "automation": waiting,
        "automate": { "max_rounds": 10, "escalate": true },
        "review": {
            "id": ID,
            "title": "Notes",
            "status": "open",
            "author": "Jane",
            "created_at": "2026-11-17T10:00:00Z",
            "files": ["a.md"],
            "revision": revision,
            "version": 1,
            "versions": [
                { "number": 1, "created_at": "2026-11-17T10:00:00Z", "files": { "a.md": "ab" } }
            ],
            "comments": proposal.into_iter().collect::<Vec<_>>(),
            "automations": automation().into_iter().collect::<Vec<_>>(),
        },
    })
    .to_string()
}

fn file() -> String {
    json!({
        "review": ID,
        "version": 1,
        "path": "a.md",
        "source": "Text.\n",
        "html": "<p><span data-s=\"0\" data-e=\"5\">Text.</span></p>\n",
    })
    .to_string()
}

/// Install a mocked `fetch` handler for review detail, file text, `POST
/// /automations`, and `POST /stop`, keeping what each `POST` sent.
fn serve() {
    let answer = Closure::<dyn Fn(Request) -> Promise>::new(|request: Request| {
        let url = request.url();
        let posted = request.method() == "POST";
        if posted {
            let path = url
                .split_once(ID)
                .map_or_else(String::new, |(_, path)| path.to_owned());
            let keep = Closure::once(move |body: JsValue| {
                let body = body.as_string().unwrap_or_default();
                POSTS.with_borrow_mut(|posts| posts.push((path, body)));
            });
            drop(request.text().unwrap().then(&keep));
            keep.forget();
        }

        let (status, body) = if posted && url.ends_with("/automations") {
            STAGE.set(Stage::Waiting);
            let mut started = automation().unwrap_or_default();
            started["review"] = json!(ID);
            (202, started.to_string())
        } else if posted && url.ends_with("/stop") {
            STAGE.set(Stage::Cancelled);
            let mut ended = automation().unwrap_or_default();
            ended["review"] = json!(ID);
            (200, ended.to_string())
        } else if url.contains("/versions/1/file") {
            (200, file())
        } else if url.contains(&format!("/api/reviews/{ID}")) {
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

/// The elements matching `selector` within `within`, in document order.
fn all(within: &Element, selector: &str) -> Vec<Element> {
    let found = within.query_selector_all(selector).unwrap();

    (0..found.length())
        .filter_map(|index| found.item(index))
        .filter_map(|node| node.dyn_into().ok())
        .collect()
}

/// The button within `within` that reads `label`.
fn button(within: &Element, label: &str) -> Option<HtmlElement> {
    all(within, "button")
        .into_iter()
        .find(|button| button.text_content().as_deref() == Some(label))
        .map(JsCast::unchecked_into)
}

/// What the button that opens the composer of a delegated review reads: its
/// label for a wide screen and the one for a narrow screen, both in the
/// document without the stylesheet.
const REVIEW_WITH: &str = "Review with RFD reviewReview";

/// Mount the UI on the review's page in a container of its own, over a mocked
/// server that holds no automated review, and a waiting proposal when
/// `proposed` says so; returns once the button that opens the composer shows.
async fn opened(proposed: bool) -> (Element, Mounted) {
    STAGE.set(Stage::Idle);
    PROPOSED.set(proposed);
    POSTS.with_borrow_mut(Vec::clear);
    serve();
    window()
        .history()
        .unwrap()
        .replace_state_with_url(&JsValue::NULL, "", Some(&format!("/reviews/{ID}")))
        .unwrap();
    let container = document().create_element("div").unwrap();
    document().body().unwrap().append_child(&container).unwrap();
    let mounted = mount(&container);
    until("the button that opens the composer", || {
        button(&container, REVIEW_WITH).is_some()
    })
    .await;

    (container, mounted)
}

/// Open the composer of a delegated review, returning its dialog.
async fn compose(container: &Element) -> Element {
    button(container, REVIEW_WITH).unwrap().click();
    until("the composer to open", || {
        !all(container, "[role=dialog]").is_empty()
    })
    .await;

    all(container, "[role=dialog]").remove(0)
}

/// The checkboxes of `dialog`, in document order.
fn checkboxes(dialog: &Element) -> Vec<HtmlInputElement> {
    all(dialog, "input[type=checkbox]")
        .into_iter()
        .map(JsCast::unchecked_into)
        .collect()
}

/// The text of each element matching `selector` within `within`.
fn texts(within: &Element, selector: &str) -> Vec<String> {
    all(within, selector)
        .iter()
        .filter_map(|found| found.text_content())
        .collect()
}

fn type_into(field: &HtmlInputElement, text: &str) {
    field.set_value(text);
    let init = EventInit::new();
    init.set_bubbles(true);
    field
        .dispatch_event(&Event::new_with_event_init_dict("input", &init).unwrap())
        .unwrap();
}

/// The composer of a delegated review starts one delegated review until the
/// reviewer checks **Automated review**, which shows the settings, at the
/// server's defaults, and renames the button.
/// Started, the top bar counts down to the pass the automated review waits to
/// start, and **Cancel** ends it, after which the comments say how it ended.
#[wasm_bindgen_test]
async fn an_automated_review_is_started_counted_down_to_and_cancelled() {
    let (container, mounted) = opened(false).await;
    let dialog = compose(&container).await;

    let automated = checkboxes(&dialog).remove(0);
    assert!(!automated.checked());
    assert!(!automated.disabled());
    assert_eq!(all(&dialog, "input[type=number]").len(), 0);
    assert_eq!(texts(&dialog, "p"), [] as [&str; 0]);
    assert!(button(&dialog, "Start").is_some());
    assert_eq!(texts(&dialog, "label span"), [
        "Automated review",
        "Optional instructions for the delegate (e.g. a section or concern to focus on)"
    ]);

    automated.click();
    until("the settings to show", || {
        !all(&dialog, "input[type=number]").is_empty()
    })
    .await;
    let rounds: HtmlInputElement = all(&dialog, "input[type=number]")
        .remove(0)
        .unchecked_into();
    let escalate = checkboxes(&dialog).remove(1);
    assert_eq!(rounds.value(), "10", "the server's default");
    assert!(escalate.checked(), "the server's default");
    assert_eq!(texts(&dialog, "p"), ["Refers each proposal to the \
                                      assistant unread, with edits \
                                      allowed, and reviews again, until \
                                      nothing is proposed."]);
    assert_eq!(button(&dialog, "Start"), None);

    type_into(&rounds, "3");
    escalate.click();
    button(&dialog, "Start automated review").unwrap().click();
    until("the automated review to be asked for", || {
        POSTS.with_borrow(|posts| !posts.is_empty())
    })
    .await;
    assert_eq!(POSTS.with_borrow(Clone::clone), [(
        "/automations".to_owned(),
        r#"{"profile":"rfd","max_rounds":3,"escalate":false}"#.to_owned()
    )]);

    until("the countdown to the pass", || {
        texts(&container, "[role=status] span").contains(&"Pass 1 starts in 5s".to_owned())
    })
    .await;
    assert_eq!(texts(&container, "[role=status] span"), [
        "",
        "Pass 1 starts in 5s",
        "Pass 1 in 5s"
    ]);
    assert_eq!(
        all(&container, "[role=dialog]").len(),
        0,
        "the composer closed"
    );
    // Nothing is started while it waits.
    assert_eq!(button(&container, REVIEW_WITH), None);
    assert_eq!(texts(&container, "aside section p"), ["Automated review \
                                                       1 is in round 1 \
                                                       of at most 3."]);

    button(&container, "Cancel").unwrap().click();
    until("the automated review to be cancelled", || {
        POSTS.with_borrow(|posts| posts.len() == 2)
    })
    .await;
    assert_eq!(
        POSTS.with_borrow(|posts| posts[1].clone()),
        ("/stop".to_owned(), r#"{"automation":1}"#.to_owned())
    );

    until("the comments to say how it ended", || {
        texts(&container, "aside section p")
            == ["Automated review 1 ended after 1 round: the reviewer stopped it."]
    })
    .await;
    assert_eq!(texts(&container, "[role=status] span"), [] as [&str; 0]);
    assert!(button(&container, REVIEW_WITH).is_some());
    assert_eq!(button(&container, "Cancel"), None);

    drop(mounted);
    container.remove();
}

/// Left unchecked, the composer starts one delegated review, as it does on a
/// server that runs no automated reviews.
#[wasm_bindgen_test]
async fn the_composer_starts_one_delegated_review_unless_automated() {
    let (container, mounted) = opened(false).await;
    let dialog = compose(&container).await;

    button(&dialog, "Start").unwrap().click();
    until("the delegated review to be asked for", || {
        POSTS.with_borrow(|posts| !posts.is_empty())
    })
    .await;

    assert_eq!(POSTS.with_borrow(Clone::clone), [(
        "/delegations".to_owned(),
        r#"{"profile":"rfd"}"#.to_owned()
    )]);

    drop(mounted);
    container.remove();
}

/// While a proposal waits, an automated review can't start: the box is disabled
/// and says why, and the composer still starts a delegated review.
#[wasm_bindgen_test]
async fn an_automated_review_is_not_offered_while_a_proposal_waits() {
    let (container, mounted) = opened(true).await;
    let dialog = compose(&container).await;

    let automated = checkboxes(&dialog).remove(0);
    assert!(automated.disabled());
    assert!(!automated.checked());
    assert_eq!(texts(&dialog, "p"), ["Answer the 1 proposal that waits \
                                      before starting an automated \
                                      review."]);
    assert!(button(&dialog, "Start").is_some());

    drop(mounted);
    container.remove();
}
