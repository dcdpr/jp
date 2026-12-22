use pretty_assertions::assert_eq;

use super::*;

#[path = "test_support.rs"]
pub(super) mod test_support;

#[test]
fn a_viewport_point_is_moved_and_scaled_to_the_screen() {
    let calibration = Calibration {
        offset_x: 0.0,
        offset_y: 62.0,
        ratio_x: 1.0,
        ratio_y: 2.0,
        viewport: Viewport::default(),
    };

    assert_eq!(calibration.screen(90.0, 100.0), (90.0, 262.0));
}

/// A calibration holds in the viewport it was measured in, and not once the
/// visual viewport panned, nor for a record kept without a viewport.
#[test]
fn a_calibration_holds_only_in_the_viewport_it_was_measured_in() {
    let page = Viewport {
        inner_width: 440.0,
        inner_height: 796.0,
        width: 440.0,
        height: 796.0,
        left: 0.0,
        top: 0.0,
        scale: 1.0,
    };

    assert!(page.same(&page));
    assert!(!Viewport::default().same(&page));
    assert!(!page.same(&Viewport { top: 120.0, ..page }), "panned");
}
