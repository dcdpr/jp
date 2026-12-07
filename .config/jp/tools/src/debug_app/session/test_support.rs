//! Naming a session slot in the `debug_app` tests.

use crate::debug_app::session::Slot;

impl Slot {
    /// A slot with a fixed name, so a test's paths do not depend on the
    /// environment or on which conversation ran it.
    pub(crate) fn fixed(name: &str) -> Slot {
        Slot(name.to_owned())
    }
}
