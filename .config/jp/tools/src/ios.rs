//! The `ios_*` tools for driving Safari in the iOS Simulator through Appium
//! with real touch events.
//!
//! - `ios_sim_start` and `ios_sim_stop` (in [`sim`]) manage Appium, the
//!   worktree's simulator ([`device`]), Safari, and the Appium session.
//! - `ios_run` and `ios_touch` (in [`page`]) run JavaScript in the page and
//!   tap, long-press, or type into elements.
//! - [`appium`] implements Appium's `WebDriver` HTTP API.
//!
//! The simulator metadata, active session ID, and viewport calibration are
//! persisted in `tmp/ios-sim/session.json` between calls.

mod appium;
mod device;
mod page;
mod sim;

use std::{fs, io::ErrorKind};

use camino::{Utf8Path, Utf8PathBuf};
use jp_process::{ProcessRunner, SystemProcessRunner};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Context, Tool,
    util::{ToolResult, error, unknown_tool},
};

/// Persisted simulator metadata, active Appium session, and calibration for a
/// worktree.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct SessionRecord {
    pub udid: String,
    pub name: String,

    /// Name of the Xcode simulator this worktree's simulator was created from.
    #[serde(default)]
    pub template: String,

    /// Active Appium session ID attached to Safari.
    #[serde(default)]
    pub session: Option<String>,

    /// Cached viewport-to-screen coordinate transform for the last measured
    /// viewport.
    #[serde(default)]
    pub calibration: Option<Calibration>,
}

/// Affine transform from Safari viewport coordinates to screen points.
///
/// The transform shifts when Safari's toolbars collapse or the on-screen
/// keyboard resizes or pans the visual viewport, so it is stored alongside the
/// [`Viewport`] it was measured in.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Calibration {
    pub offset_x: f64,
    pub offset_y: f64,
    pub ratio_x: f64,
    pub ratio_y: f64,

    /// Viewport dimensions at calibration time.
    /// Defaults to all zeros when missing from an older record, which forces
    /// recalibration.
    #[serde(default)]
    pub viewport: Viewport,
}

/// Safari layout and visual viewport metrics read from the page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Viewport {
    pub inner_width: f64,
    pub inner_height: f64,
    pub width: f64,
    pub height: f64,
    pub left: f64,
    pub top: f64,
    pub scale: f64,
}

impl Viewport {
    /// Returns `true` if `other` matches within 0.5px and 0.001 scale.
    pub(crate) fn matches(&self, other: &Self) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 0.5;

        near(self.inner_width, other.inner_width)
            && near(self.inner_height, other.inner_height)
            && near(self.width, other.width)
            && near(self.height, other.height)
            && near(self.left, other.left)
            && near(self.top, other.top)
            && (self.scale - other.scale).abs() < 0.001
    }
}

impl Calibration {
    /// Maps a viewport point `(x, y)` to screen coordinates.
    pub(crate) fn map_to_screen(&self, x: f64, y: f64) -> (f64, f64) {
        (
            x * self.ratio_x + self.offset_x,
            y * self.ratio_y + self.offset_y,
        )
    }
}

pub async fn run(ctx: Context, t: Tool) -> ToolResult {
    if !cfg!(target_os = "macos") {
        return error("The iOS Simulator requires macOS.");
    }
    let dir = ctx.root.join("tmp/ios-sim");
    let appium = appium::HttpClient::new();
    let places = sim::SimPaths::for_user()?;
    let worktree = device::Worktree::from_root(&ctx.root);
    let headless = t
        .options
        .get("headless")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let sim = sim::Sim {
        session_dir: &dir,
        paths: &places,
        worktree: &worktree,
        runner: &SystemProcessRunner,
        appium: &appium,
        spawn_appium: &sim::spawn_appium,
        headless,
    };

    match t.name.trim_start_matches("ios_") {
        "sim_start" => {
            let device = match t.opt::<String>("device")? {
                Some(device) => Some(device),
                None => t
                    .options
                    .get("device")
                    .and_then(|device| device.as_str())
                    .map(str::to_owned),
            };
            sim::start(&sim, &t.req::<String>("url")?, device.as_deref()).await
        }
        "sim_stop" => sim::stop(&sim, t.opt("shutdown")?.unwrap_or(false)).await,
        "run" => page::run(&dir, &appium, &t.req::<String>("script")?).await,
        "touch" => {
            let touch = page::Touch {
                selector: t.req("selector")?,
                long_press: t.opt::<String>("action")?.as_deref() == Some("long_press"),
                duration: t.opt("duration")?.unwrap_or(1.0),
                text: t.opt("text")?,
            };
            page::touch(&dir, &appium, &touch).await
        }
        _ => unknown_tool(t),
    }
}

fn record_path(dir: &Utf8Path) -> Utf8PathBuf {
    dir.join("session.json")
}

fn load_record(dir: &Utf8Path) -> Result<Option<SessionRecord>, String> {
    let path = record_path(dir);
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("Failed to parse session record at {path}: {e}")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Failed to read {path}: {e}")),
    }
}

fn save_record(dir: &Utf8Path, record: &SessionRecord) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create {dir}: {e}"))?;
    let path = record_path(dir);
    let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())?;

    fs::write(&path, text).map_err(|e| format!("Failed to write {path}: {e}"))
}

/// Runs `program` with `args` and returns stdout, or an error with exit status
/// and stderr.
fn run_checked(runner: &dyn ProcessRunner, program: &str, args: &[&str]) -> Result<String, String> {
    let output = runner
        .run(program, args, Utf8Path::new("."))
        .map_err(|e| format!("Failed to run `{program}`: {e}"))?;
    if !output.success() {
        return Err(format!(
            "`{program} {}` failed ({}): {}",
            args.join(" "),
            output.status,
            output.stderr.trim()
        ));
    }

    Ok(output.stdout)
}

/// Loads the persisted session record and its active Appium session ID.
fn load_active_session(dir: &Utf8Path) -> Result<(SessionRecord, String), String> {
    let record = load_record(dir)?.ok_or("No simulator is running. Call `ios_sim_start` first.")?;
    let session = record
        .session
        .clone()
        .ok_or("No active Appium session is recorded. Call `ios_sim_start` again.")?;

    Ok((record, session))
}

#[cfg(test)]
mod tests;
