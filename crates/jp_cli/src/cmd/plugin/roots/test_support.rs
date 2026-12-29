//! Temporary multi-root workspace fixtures for plugin host tests.

use std::{fs, str::FromStr as _, sync::Arc};

use camino::{Utf8Path, Utf8PathBuf};
use camino_tempfile::{Utf8TempDir, tempdir};
use jp_clock::ManualClock;
use jp_config::AppConfig;
use jp_printer::{OutputFormat, Printer};
use jp_test::env_var::EnvVarGuard;
use jp_workspace::{DEFAULT_STORAGE_DIR, Id};
use tokio::runtime::Runtime;

use crate::{
    Ctx, Globals,
    bootstrap::ExecutionContext,
    workspace_load::{LoadIntent, load_workspace},
};

/// Temporary checkouts of workspace `ws123`, each registered in the roots
/// registry.
///
/// Overrides `JP_USER_DATA_DIR` and `JP_GLOBAL_CONFIG_DIR` for its lifetime, so
/// tests using it must be marked `#[serial(env_vars)]`.
pub(crate) struct Checkouts {
    tmp: Utf8TempDir,
    _env: [EnvVarGuard; 2],
}

impl Checkouts {
    pub(crate) fn new() -> Self {
        let tmp = tempdir().unwrap();
        let env = [
            EnvVarGuard::set("JP_USER_DATA_DIR", tmp.path().join("data").as_str()),
            EnvVarGuard::set("JP_GLOBAL_CONFIG_DIR", tmp.path().join("global").as_str()),
        ];

        Self { tmp, _env: env }
    }

    /// Create a checkout directory named `name` and register it as a workspace
    /// root.
    ///
    /// Returns the canonical path stored in the roots registry.
    pub(crate) fn add(&self, name: &str) -> Utf8PathBuf {
        let root = self.tmp.path().join(name);
        let storage = root.join(DEFAULT_STORAGE_DIR);
        fs::create_dir_all(&storage).unwrap();
        Id::from_str("ws123").unwrap().store(&storage).unwrap();

        // Opening the workspace with `LoadIntent::Run` registers the checkout.
        drop(load_workspace(&root, true, LoadIntent::Run).unwrap());

        root.canonicalize_utf8().unwrap()
    }

    /// Return a path inside the temporary directory that is not a checkout.
    pub(crate) fn path(&self, name: &str) -> Utf8PathBuf {
        self.tmp.path().join(name)
    }

    /// Build a [`Ctx`] targeting `root` with `config`, simulating `jp
    /// --workspace <root>` launched from the temporary directory outside any
    /// checkout.
    ///
    /// Because the test process runs outside the temporary checkouts, launching
    /// from an external cwd ensures spawned children use `root` as their
    /// working directory.
    pub(crate) fn ctx(&self, root: &Utf8Path, config: AppConfig) -> Ctx {
        let (mut workspace, fs_backend) = load_workspace(root, true, LoadIntent::Run).unwrap();
        workspace.load_conversation_index();
        let (printer, _out, _err) = Printer::memory(OutputFormat::Text);

        Ctx::new(
            ExecutionContext::for_workspace_from(&workspace, self.tmp.path()),
            workspace,
            fs_backend,
            Runtime::new().unwrap(),
            Globals::default(),
            config,
            None,
            printer,
            Arc::new(ManualClock::default()),
        )
    }
}
