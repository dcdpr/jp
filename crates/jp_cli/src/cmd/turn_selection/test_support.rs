//! Turn selections for other modules' tests.

use jp_conversation::position::{Position, PositionSpec};

use crate::cmd::turn_selection::TurnSelection;

impl TurnSelection {
    /// Build a selection from explicit `--last`/`--turn` values.
    pub(crate) fn from_last_turn(last: Option<usize>, turn: Option<usize>) -> Self {
        Self {
            last,
            turn: turn
                .map(|n| PositionSpec::Single(Position::Absolute(n)))
                .into_iter()
                .collect(),
            ..Self::default()
        }
    }
}
