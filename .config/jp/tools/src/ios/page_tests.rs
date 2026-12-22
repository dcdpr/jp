use camino_tempfile::tempdir;
use jp_tool::Outcome;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

use super::*;
use crate::ios::{
    SessionRecord, Viewport,
    appium::Method,
    load_record,
    tests::test_support::{MockAppium, reply},
};

fn state(shown: &[&str], focus: Option<&str>, selection: &str) -> PageState {
    PageState {
        url: "http://localhost:3001/reviews/R-1".to_owned(),
        focus: focus.map(str::to_owned),
        selection: selection.to_owned(),
        shown: shown.iter().map(|shown| (*shown).to_owned()).collect(),
    }
}

fn tap(selector: &str) -> Touch {
    Touch {
        selector: selector.to_owned(),
        long_press: false,
        duration: 1.0,
        text: None,
    }
}

fn started_record(dir: &Utf8Path, calibration: Option<Calibration>) {
    save_record(dir, &SessionRecord {
        udid: "PHONE".to_owned(),
        name: "iPhone 18 Pro Max".to_owned(),
        session: Some("S1".to_owned()),
        calibration,
        ..SessionRecord::default()
    })
    .unwrap();
}

const VIEWPORT: Viewport = Viewport {
    inner_width: 440.0,
    inner_height: 796.0,
    width: 440.0,
    height: 796.0,
    left: 0.0,
    top: 0.0,
    scale: 1.0,
};

const CALIBRATED: Calibration = Calibration {
    offset_x: 0.0,
    offset_y: 62.0,
    ratio_x: 1.0,
    ratio_y: 1.0,
    viewport: VIEWPORT,
};

fn located(count: usize, x: f64, y: f64, viewport: Viewport, element: &str) -> Value {
    json!({
        "count": count, "x": x, "y": y,
        "viewport": viewport,
        "element": element, "cover": null,
        "before": { "url": "u", "focus": null, "selection": "", "shown": [] },
    })
}

#[test]
fn what_opened_and_closed_is_named() {
    let before = state(&["button \"10 comments\""], None, "");
    let after = state(&["region \"Comment picked\""], Some("button \"Close\""), "");

    assert_eq!(describe_changes(&before, &after), [
        "Opened region \"Comment picked\".",
        "Closed button \"10 comments\".",
        "Focus moved to button \"Close\".",
    ]);
}

#[test]
fn a_selection_and_a_new_address_are_named() {
    let before = state(&[], None, "");
    let after = PageState {
        url: "http://localhost:3001/".to_owned(),
        ..state(&[], None, "JP derives")
    };

    assert_eq!(describe_changes(&before, &after), [
        "Navigated to http://localhost:3001/.",
        "Selected \"JP derives\".",
    ]);
    assert_eq!(
        describe_changes(&after, &state(&[], None, ""))[1],
        "Selection cleared."
    );
}

#[test]
fn a_touch_that_changed_nothing_says_so() {
    let same = state(&["aside \"Comments\""], None, "");

    assert_eq!(describe_changes(&same, &same), [
        "No visible page state changed."
    ]);
}

#[tokio::test]
async fn a_first_tap_calibrates_then_taps_the_line_box() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), None);
    let appium = MockAppium::new(vec![
        reply(
            Method::Post,
            "/session/S1/execute/sync",
            Ok(located(
                1,
                90.0,
                335.0,
                VIEWPORT,
                "span \"Definition source\"",
            )),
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
        load_record(dir.path()).unwrap().unwrap().calibration,
        Some(CALIBRATED),
        "the calibration is persisted for the next touch"
    );
}

#[tokio::test]
async fn a_cached_calibration_is_reused_while_the_viewport_matches() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), Some(CALIBRATED));
    let appium = MockAppium::new(vec![
        reply(
            Method::Post,
            "/execute/sync",
            Ok(located(2, 10.0, 20.0, VIEWPORT, "button \"Close\"")),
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
        content: "Tapped button \"Close\" at (10, 82) on screen, the first of 2 matches.\nNo \
                  visible page state changed.\n"
            .to_owned()
    });
}

#[tokio::test]
async fn text_after_a_touch_that_focused_nothing_is_refused() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), Some(CALIBRATED));
    let appium = MockAppium::new(vec![
        reply(
            Method::Post,
            "/execute/sync",
            Ok(located(1, 10.0, 20.0, VIEWPORT, "p \"Some text\"")),
        ),
        reply(Method::Post, "/execute/sync", Ok(json!(null))),
        reply(Method::Post, "/execute/sync", Ok(json!(null))),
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
        "Tapped p \"Some text\", but no editable element received focus, so text was not entered."
    );
    let calls = appium.calls.borrow();
    assert_eq!(calls[2].2.as_ref().unwrap()["args"], json!(["hello", "p"]));
}

#[tokio::test]
async fn text_is_refused_when_another_field_kept_the_focus() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), Some(CALIBRATED));
    let appium = MockAppium::new(vec![
        reply(
            Method::Post,
            "/execute/sync",
            Ok(located(1, 10.0, 20.0, VIEWPORT, "textarea \"Reply\"")),
        ),
        reply(Method::Post, "/execute/sync", Ok(json!(null))),
        reply(
            Method::Post,
            "/execute/sync",
            Ok(json!("textarea \"Comment\"")),
        ),
    ]);
    let touch_with_text = Touch {
        text: Some("hello".to_owned()),
        ..tap("#reply")
    };

    let outcome = touch(dir.path(), &appium, &touch_with_text).await.unwrap();

    let Outcome::Error { message, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        message,
        "Tapped textarea \"Reply\", but focus is on textarea \"Comment\" instead of the target \
         element, so text was not entered."
    );
}

#[tokio::test]
async fn a_panned_visual_viewport_is_calibrated_again() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), Some(CALIBRATED));
    let panned = Viewport {
        height: 474.0,
        top: 120.0,
        ..VIEWPORT
    };
    let appium = MockAppium::new(vec![
        reply(
            Method::Post,
            "/execute/sync",
            Ok(located(1, 10.0, 300.0, panned, "button \"Save\"")),
        ),
        reply(
            Method::Post,
            "/execute/sync",
            Ok(json!({ "offsetX": 0, "offsetY": -58, "pixelRatioX": 1, "pixelRatioY": 1 })),
        ),
        reply(Method::Post, "/execute/sync", Ok(json!(null))),
        reply(
            Method::Post,
            "/execute/sync",
            Ok(json!({ "url": "u", "focus": null, "selection": "", "shown": [] })),
        ),
    ]);

    touch(dir.path(), &appium, &tap("button")).await.unwrap();

    let calls = appium.calls.borrow();
    assert_eq!(
        calls[1].2.as_ref().unwrap()["script"],
        "mobile: calibrateWebToRealCoordinatesTranslation"
    );
    assert_eq!(
        calls[2].2.as_ref().unwrap()["args"],
        json!([{ "x": 10.0, "y": 242.0 }])
    );
    assert_eq!(
        load_record(dir.path())
            .unwrap()
            .unwrap()
            .calibration
            .unwrap()
            .viewport,
        panned
    );
}

#[tokio::test]
async fn a_covered_element_is_not_touched() {
    let dir = tempdir().unwrap();
    started_record(dir.path(), Some(CALIBRATED));
    let mut covered = located(1, 10.0, 20.0, VIEWPORT, "span \"Definition source\"");
    covered["cover"] = json!("region \"Comment picked\"");
    let appium = MockAppium::new(vec![reply(Method::Post, "/execute/sync", Ok(covered))]);

    let outcome = touch(dir.path(), &appium, &tap("#passage")).await.unwrap();

    let Outcome::Error { message, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        message,
        "span \"Definition source\" is covered by region \"Comment picked\", which would \
         intercept the touch."
    );
    assert_eq!(appium.calls.borrow().len(), 1, "nothing is tapped");
}
