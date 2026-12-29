//! Checkouts of one workspace on disk, for tests of a plugin host that works in
//! more than one root.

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

/// Checkouts of the workspace `ws123` in a temporary directory, each registered
/// as a root of it.
///
/// For as long as this lives, `JP_USER_DATA_DIR` and `JP_GLOBAL_CONFIG_DIR`
/// name directories under the temporary one, so a test holding it has to be
/// marked `#[serial(env_vars)]`.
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

    /// Create the checkout `name` and register it as a root.
    ///
    /// Returns its canonical path, which is how the roots registry names it.
    pub(crate) fn add(&self, name: &str) -> Utf8PathBuf {
        let root = self.tmp.path().join(name);
        let storage = root.join(DEFAULT_STORAGE_DIR);
        fs::create_dir_all(&storage).unwrap();
        Id::from_str("ws123").unwrap().store(&storage).unwrap();

        // Opening a workspace to run a command in registers its checkout.
        drop(load_workspace(&root, true, LoadIntent::Run).unwrap());

        root.canonicalize_utf8().unwrap()
    }

    /// A path under the temporary directory that is no checkout.
    pub(crate) fn path(&self, name: &str) -> Utf8PathBuf {
        self.tmp.path().join(name)
    }

    /// A context for a host working in the checkout at `root` under `config`,
    /// started from the temporary directory with `--workspace <root>`.
    ///
    /// The test process is in none of the checkouts, so a host started the way
    /// `jp` is from inside one would run its children outside them.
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
