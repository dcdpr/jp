//! Inspecting shutdown budgets from other modules' tests.

use std::time::Duration;

use crate::shutdown::ShutdownBudgets;

impl ShutdownBudgets {
    /// Return the maximum claimed budget, or `None` if no claims are active.
    pub(crate) fn longest(&self) -> Option<Duration> {
        self.claims.borrow().longest()
    }
}
