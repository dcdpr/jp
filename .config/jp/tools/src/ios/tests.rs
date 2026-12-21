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
        inner_height: 796.0,
    };

    assert_eq!(calibration.screen(90.0, 100.0), (90.0, 262.0));
}
