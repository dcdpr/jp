use camino_tempfile::tempdir;
use jp_tool::Outcome;
use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::ios::{
    Record,
    appium::Method,
    load,
    tests::test_support::{Fake, reply},
};

fn state(shown: &[&str], focus: Option<&str>, selection: &str) -> State {
    State {
        url: "http://localhost:3001/reviews/R-1".to_owned(),
        focus: focus.map(str::to_owned),
        selection: selection.to_owned(),
        shown: shown.iter().map(|shown| (*shown).to_owned()).collect(),
    }
}

fn tap(selector: &str) -> Touch {
    Touch {
        selector: selector.to_owned(),
        long: false,
        duration: 1.0,
        text: None,
    }
}

fn started_record(dir: &Utf8Path, calibration: Option<Calibration>) {
    save(dir, &Record {
        udid: "PHONE".to_owned(),
        name: "iPhone 18 Pro Max".to_owned(),
        session: Some("S1".to_owned()),
        calibration,
        ..Record::default()
    })
    .unwrap();
}

const CALIBRATED: Calibration = Calibration {
    offset_x: 0.0,
    offset_y: 62.0,
    ratio_x: 1.0,
    ratio_y: 1.0,
    inner_height: 796.0,
};

#[test]
fn what_opened_and_closed_is_named() {
    let before = state(&["button \"10 comments\""], None, "");
    let after = state(&["region \"Comment picked\""], Some("button \"Close\""), "");

    assert_eq!(changes(&before, &after), [
        "Opened region \"Comment picked\".",
        "Closed button \"10 comments\".",
        "Focus moved to button \"Close\".",
    ]);
}

#[test]
fn a_selection_and_a_new_address_are_named() {
    let before = state(&[], None, "");
    let after = State {
        url: "http://localhost:3001/".to_owned(),
        ..state(&[], None, "JP derives")
    };

    assert_eq!(changes(&before, &after), [
        "Went to http://localhost:3001/.",
        "Selected \"JP derives\".",
    ]);
    assert_eq!(
        changes(&after, &state(&[], None, ""))[1],
        "The selection cleared."
    );
}

#[test]
fn a_touch_that_changed_nothing_says_so() {
    let same = state(&["aside \"Comments\""], None, "");

    assert_eq!(changes(&same, &same), ["Nothing that shows changed."]);
}

/// The first touch measures the offset, taps the element's line box at that
/// offset, and says what the tap opened.
#[tokio::test]
async fn a_first_tap_calibrates_then_taps_the_line_box() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), None);
    let appium = Fake::new(vec![
        reply(
            Method::Post,
            "/session/S1/execute/sync",
            Ok(json!({
                "count": 1, "x": 90.0, "y": 335.0, "inner_height": 796.0,
                "element": "span \"Definition source\"", "cover": null,
                "before": { "url": "u", "focus": null, "selection": "", "shown": [] },
            })),
        ),
        reply(
            Method::Post,
            "/session/S1/execute/sync",
            Ok(json!({ "offsetX": 0, "offsetY": 62, "pixelRatioX": 1, "pixelRatioY": 1 })),
        ),
        reply(Method::Post, "/session/S1/execute/sync", Ok(json!(null))),
        reply(
            Method::Post,
            "/session/S1/execute/sync",
            Ok(json!({
                "url": "u", "focus": null, "selection": "",
                "shown": ["region \"Comment picked\""],
            })),
        ),
    ]);

    let outcome = touch(dir.path(), &appium, &tap("#passage")).await.unwrap();

    assert_eq!(outcome, Outcome::Success {
        content: "Tapped span \"Definition source\" at (90, 397) on screen.\nOpened region \
                  \"Comment picked\".\n"
            .to_owned()
    });
    let calls = appium.calls.borrow();
    assert_eq!(calls[2].2.as_ref().unwrap()["script"], "mobile: tap");
    assert_eq!(
        calls[2].2.as_ref().unwrap()["args"],
        json!([{ "x": 90.0, "y": 397.0 }])
    );
    assert_eq!(
        load(dir.path()).unwrap().unwrap().calibration,
        Some(CALIBRATED),
        "the offset is kept for the next touch"
    );
}

/// A viewport as tall as when the offset was measured taps without measuring
/// again.
#[tokio::test]
async fn a_kept_offset_is_reused_while_the_viewport_keeps_its_height() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), Some(CALIBRATED));
    let appium = Fake::new(vec![
        reply(
            Method::Post,
            "/execute/sync",
            Ok(json!({
                "count": 2, "x": 10.0, "y": 20.0, "inner_height": 796.0,
                "element": "button \"Close\"", "cover": null,
                "before": { "url": "u", "focus": null, "selection": "", "shown": [] },
            })),
        ),
        reply(Method::Post, "/execute/sync", Ok(json!(null))),
        reply(
            Method::Post,
            "/execute/sync",
            Ok(json!({ "url": "u", "focus": null, "selection": "", "shown": [] })),
        ),
    ]);

    let outcome = touch(dir.path(), &appium, &tap("button")).await.unwrap();

    assert_eq!(outcome, Outcome::Success {
        content: "Tapped button \"Close\" at (10, 82) on screen, the first of 2 matches.\nNothing \
                  that shows changed.\n"
            .to_owned()
    });
}

/// Text for a touch that focused nothing is refused, rather than reported as
/// entered.
#[tokio::test]
async fn text_after_a_touch_that_focused_nothing_is_refused() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), Some(CALIBRATED));
    let appium = Fake::new(vec![
        reply(
            Method::Post,
            "/execute/sync",
            Ok(json!({
                "count": 1, "x": 10.0, "y": 20.0, "inner_height": 796.0,
                "element": "p \"Some text\"", "cover": null,
                "before": { "url": "u", "focus": null, "selection": "", "shown": [] },
            })),
        ),
        reply(Method::Post, "/execute/sync", Ok(json!(null))),
        reply(Method::Post, "/execute/sync", Ok(json!(false))),
    ]);
    let touch_with_text = Touch {
        text: Some("hello".to_owned()),
        ..tap("p")
    };

    let outcome = touch(dir.path(), &appium, &touch_with_text).await.unwrap();

    let Outcome::Error { message, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        message,
        "Tapped p \"Some text\", but nothing that takes text had focus after it."
    );
    let calls = appium.calls.borrow();
    assert_eq!(calls[2].2.as_ref().unwrap()["args"], json!(["hello"]));
}

/// A point something else covers is not touched: the touch would reach what
/// covers it.
#[tokio::test]
async fn a_covered_element_is_not_touched() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), Some(CALIBRATED));
    let appium = Fake::new(vec![reply(
        Method::Post,
        "/execute/sync",
        Ok(json!({
            "count": 1, "x": 10.0, "y": 20.0, "inner_height": 796.0,
            "element": "span \"Definition source\"", "cover": "region \"Comment picked\"",
            "before": { "url": "u", "focus": null, "selection": "", "shown": [] },
        })),
    )]);

    let outcome = touch(dir.path(), &appium, &tap("#passage")).await.unwrap();

    let Outcome::Error { message, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        message,
        "span \"Definition source\" is covered by region \"Comment picked\", which a touch there \
         would reach instead."
    );
    assert_eq!(appium.calls.borrow().len(), 1, "nothing is tapped");
}
