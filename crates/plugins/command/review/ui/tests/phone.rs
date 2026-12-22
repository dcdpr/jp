//! The review page at a phone's size, mounted with the server's answers made up
//! here, and driven as a reader on a phone drives it.
//!
//! The browser tests' runner, `.config/webdriver/run`, runs a file named
//! `phone*.rs` in Chrome emulating a phone (`.config/webdriver/phone.json`):
//! the page asks the window's width, as the UI does to tell a phone from a
//! wider screen, and gets a phone's.
//! Without Chrome, the runner skips it.
//!
//! The test page loads none of the UI's stylesheet, so these tests check what
//! the page draws and which of its parts show, not where the browser places
//! them.
//! Taps are synthetic clicks: what iOS itself does with a touch is out of reach
//! here.

#![cfg(target_arch = "wasm32")]

use std::future::Future;

use jp_review_ui::{Mounted, mount};
use js_sys::{Promise, Reflect};
use pretty_assertions::assert_eq;
use serde_json::json;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{
    Document, Element, HtmlElement, MouseEvent, MouseEventInit, Request, Response, ResponseInit,
    Window,
};

wasm_bindgen_test_configure!(run_in_browser);

const ID: &str = "R-1h4k2m9";

/// The file under review: a title, then a line for each comment, the last a
/// link to the title.
const SOURCE: &str = "# Title\n\nFirst line.\n\nSecond line.\n\nSee [the title](#title).\n";

/// [`SOURCE`], as `md-html` renders it.
const HTML: &str = concat!(
    r#"<h1 id="title"><span data-s="2" data-e="7">Title</span></h1>"#,
    "\n",
    r#"<p><span data-s="9" data-e="20">First line.</span></p>"#,
    "\n",
    r#"<p><span data-s="22" data-e="34">Second line.</span></p>"#,
    "\n",
    r##"<p><span data-s="36" data-e="40">See </span><a href="#title">"##,
    r#"<span data-s="41" data-e="50">the title</span></a>"#,
    r#"<span data-s="59" data-e="60">.</span></p>"#,
    "\n",
);

fn window() -> Window {
    web_sys::window().unwrap()
}

fn document() -> Document {
    window().document().unwrap()
}

/// The open comment `number` on line `line` of the file, which is `bytes` of
/// [`SOURCE`].
fn comment(number: u32, line: u32, bytes: [usize; 2], body: &str) -> serde_json::Value {
    json!({
        "id": format!("{ID}#{number}"),
        "status": "open",
        "role": "reviewer",
        "author": "Jane",
        "created_at": "2026-11-17T10:00:00Z",
        "anchor": {
            "version": 1,
            "path": "a.md",
            "range": line.to_string(),
            "projected": { "version": 1, "range": line.to_string(), "bytes": bytes },
            "outdated": false
        },
        "body": body,
        "body_html": format!("<p>{body}</p>"),
    })
}

/// What the server answers for the review: comment 1 on the first line, comment
/// 2 on the second, and comment 3 on the link's label.
fn detail() -> String {
    json!({
        "workspace": "jp",
        "revision": 1,
        "running": null,
        "working_tree_changed": false,
        "review": {
            "id": ID,
            "title": "Notes",
            "status": "open",
            "author": "Jane",
            "created_at": "2026-11-17T10:00:00Z",
            "files": ["a.md"],
            "revision": 1,
            "version": 1,
            "versions": [
                { "number": 1, "created_at": "2026-11-17T10:00:00Z", "files": { "a.md": "ab" } }
            ],
            "comments": [
                comment(1, 3, [9, 20], "About the first."),
                comment(2, 5, [22, 34], "About the second."),
                comment(3, 7, [41, 50], "About the link."),
            ],
        },
    })
    .to_string()
}

fn file() -> String {
    json!({ "review": ID, "version": 1, "path": "a.md", "source": SOURCE, "html": HTML })
        .to_string()
}

/// Answer the page's requests: the review and its file, and a 404 for any
/// other.
fn serve() {
    let answer = Closure::<dyn Fn(Request) -> Promise>::new(|request: Request| {
        let url = request.url();
        let (status, body) = if url.contains("/versions/1/file") {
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

/// The width of the window, in CSS pixels.
fn width() -> f64 {
    window().inner_width().unwrap().as_f64().unwrap()
}

/// Lay the test page out as wide as the phone's screen, as the UI's own page
/// does: without a viewport tag, a phone's browser lays a page out 980 pixels
/// wide and scales it down.
async fn fit_to_screen() {
    if document()
        .query_selector(r#"meta[name="viewport"]"#)
        .unwrap()
        .is_none()
    {
        let meta = document().create_element("meta").unwrap();
        meta.set_attribute("name", "viewport").unwrap();
        meta.set_attribute("content", "width=device-width, initial-scale=1")
            .unwrap();
        document().head().unwrap().append_child(&meta).unwrap();
    }

    for _ in 0..20 {
        if width() < 600.0 {
            return;
        }
        sleep(50).await;
    }
    panic!(
        "the phone tests run in a window emulating a phone, and this one is {} wide: run them \
         through `.config/webdriver/run`",
        width()
    );
}

/// The review page, mounted in an element of the test page, once its comments
/// are highlighted.
async fn open() -> (Mounted, Element) {
    fit_to_screen().await;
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

    // The highlights are the page's, and a test that failed leaves its page
    // drawn: the file must be this page's too.
    until("the file is drawn and its comments highlighted", || {
        find(&container, r#"[data-s="9"]"#).is_some() && highlighted("jp-open") >= 2.0
    })
    .await;

    (mounted, container)
}

/// How many ranges the highlight the page draws under `name` holds.
fn highlighted(name: &str) -> f64 {
    let css = Reflect::get(&js_sys::global(), &JsValue::from_str("CSS")).unwrap();
    let highlights = Reflect::get(&css, &JsValue::from_str("highlights")).unwrap();
    let get: js_sys::Function = Reflect::get(&highlights, &JsValue::from_str("get"))
        .unwrap()
        .unchecked_into();
    let highlight = get.call1(&highlights, &JsValue::from_str(name)).unwrap();
    if highlight.is_undefined() {
        return 0.0;
    }

    Reflect::get(&highlight, &JsValue::from_str("size"))
        .unwrap()
        .as_f64()
        .unwrap_or_default()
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

/// Tap the middle of `element`, as a click a finger's tap ends in.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a point in a phone's window is a few hundred pixels from its corner"
)]
fn tap(element: &Element) {
    let rect = element.get_bounding_client_rect();
    let init = MouseEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_client_x((rect.left() + rect.width() / 2.0) as i32);
    init.set_client_y((rect.top() + rect.height() / 2.0) as i32);
    let click = MouseEvent::new_with_mouse_event_init_dict("click", &init).unwrap();

    element.dispatch_event(&click).unwrap();
}

/// Whether the comments' sheet is open, as the top bar's button says.
fn comments_shown(container: &Element) -> bool {
    find(container, "button[aria-expanded]")
        .and_then(|button| button.get_attribute("aria-expanded"))
        .as_deref()
        == Some("true")
}

/// The text of the sheet holding the comment picked; `None` while it doesn't
/// show.
fn picked_sheet(container: &Element) -> Option<String> {
    let sheet = find(container, r#"[aria-label="Selected comment"]"#)?;

    Some(sheet.unchecked_into::<HtmlElement>().inner_text())
}

/// A tap on a comment's passage opens its thread at the bottom of the screen,
/// and leaves the comments' sheet shut.
#[wasm_bindgen_test]
async fn a_tap_on_a_passage_opens_its_thread_at_the_bottom() {
    let (mounted, container) = open().await;

    tap(&find(&container, r#"[data-s="9"]"#).unwrap());
    until("the thread of comment 1 shows", || {
        picked_sheet(&container).is_some_and(|text| text.contains("About the first."))
    })
    .await;

    assert!(
        !comments_shown(&container),
        "the comments' sheet stays shut"
    );
    assert_eq!(
        find(&container, ".jp-plain article"),
        None,
        "no thread opens in the file's text"
    );

    drop(mounted);
    container.remove();
}

/// A tap on a link a comment is on opens the comment's thread, which offers to
/// follow the link, rather than following it.
#[wasm_bindgen_test]
async fn a_tap_on_a_commented_link_opens_its_thread() {
    let (mounted, container) = open().await;

    tap(&find(&container, r#"[data-s="41"]"#).unwrap());
    until("the thread of comment 3 shows", || {
        picked_sheet(&container).is_some_and(|text| text.contains("About the link."))
    })
    .await;

    assert!(
        find(&container, r#"[aria-label="Follow link to #title"]"#).is_some(),
        "the thread offers the link"
    );
    assert_eq!(
        window().location().hash().unwrap(),
        "",
        "the link isn't followed"
    );

    drop(mounted);
    container.remove();
}

/// Whether the card of comment `number` is picked: marked the current one, as a
/// screen reader reads it, and drawn ringed.
fn card_picked(container: &Element, number: u32) -> bool {
    let Some(card) = find(container, &format!(r#"[id="comment:{number}"]"#)) else {
        return false;
    };
    let current = card.get_attribute("aria-current").as_deref() == Some("true");
    let ringed = card
        .get_attribute("class")
        .is_some_and(|class| class.split(' ').any(|class| class == "ring-2"));
    assert_eq!(
        current, ringed,
        "a card is marked current exactly while it is ringed"
    );

    current
}

/// The comments' sheet opens only from the top bar, and is a place of its own
/// to look through the comments: a tap on a card picks it there, and the sheet
/// stays open.
/// Shutting the sheet puts the comment picked away with it, rather than opening
/// its thread in the sheet's place.
#[wasm_bindgen_test]
async fn a_tap_on_a_card_picks_it_in_the_comments() {
    let (mounted, container) = open().await;

    tap(&find(&container, "button[aria-expanded]").unwrap());
    until("the comments' sheet opens", || comments_shown(&container)).await;

    tap(&find(&container, r#"[id="comment:2"] p"#).unwrap());
    until("comment 2 is picked", || card_picked(&container, 2)).await;
    assert!(comments_shown(&container), "the comments' sheet stays open");
    assert_eq!(picked_sheet(&container), None, "no thread sheet over it");

    tap(&find(&container, "button[aria-expanded]").unwrap());
    until("the comments' sheet shuts", || !comments_shown(&container)).await;
    assert!(
        !card_picked(&container, 2),
        "the comment picked is put away"
    );
    assert_eq!(picked_sheet(&container), None, "no thread sheet opens");

    drop(mounted);
    container.remove();
}

/// The actions offered for a selection are docked at the bottom of the screen,
/// clear of the menu a phone draws by the selection, rather than placed beside
/// it.
#[wasm_bindgen_test]
async fn the_actions_for_a_selection_are_docked_at_the_bottom() {
    let (mounted, container) = open().await;
    let first = find(&container, r#"[data-s="9"]"#)
        .unwrap()
        .first_child()
        .unwrap();

    window()
        .get_selection()
        .unwrap()
        .unwrap()
        .set_base_and_extent(&first, 0, &first, 5)
        .unwrap();
    until("the actions are offered", || {
        find(&container, r#"[role="toolbar"]"#).is_some()
    })
    .await;

    let dock = find(&container, r#"[role="toolbar"]"#)
        .unwrap()
        .parent_element()
        .unwrap();
    let classes = dock.get_attribute("class").unwrap_or_default();
    assert!(
        classes.split(' ').any(|class| class == "fixed"),
        "docked: {classes}"
    );
    assert_eq!(
        dock.get_attribute("style"),
        None,
        "not placed by the selection"
    );

    window()
        .get_selection()
        .unwrap()
        .unwrap()
        .remove_all_ranges()
        .unwrap();
    drop(mounted);
    container.remove();
}
