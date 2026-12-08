//! Building a tool call's access for the crate's tests.

use camino::Utf8Path;
use jp_tool::{AccessPolicy, Action, Context, FsRule};

use crate::access::Access;

impl Access {
    /// A tool call's access in the workspace at `root`, granting what `rules`
    /// grant and nothing else.
    pub(crate) fn granting(root: &Utf8Path, rules: Vec<FsRule>) -> Self {
        Self::Policy(Context {
            root: root.to_owned(),
            action: Action::Run,
            access: Some(AccessPolicy {
                fs: rules,
                ..AccessPolicy::default()
            }),
            workspace_id: "test".to_owned(),
            conversation_id: "test".to_owned(),
        })
    }
}
