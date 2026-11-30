//! Fixtures shared by the `swift_*` tools' tests.

use jp_tool::Context;

use crate::tests::test_support::context;

/// A context rooted at `/repo`.
///
/// The tools pass `ctx.root` straight to the runner and never touch the
/// filesystem, so a fixed path is enough.
pub(crate) fn ctx() -> Context {
    context("/repo")
}
