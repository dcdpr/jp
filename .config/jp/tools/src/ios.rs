//! The `ios_*` tools: Safari in the iOS Simulator, driven through Appium with
//! touches iOS hit-tests as it does a finger's.
//!
//! - `ios_sim_start` and `ios_sim_stop` (in [`sim`]) start and stop Appium, the
//!   worktree's own simulator ([`device`]), Safari, and the Appium session the
//!   other tools use.
//! - `ios_run` and `ios_touch` (in [`page`]) run JavaScript in the page, and
//!   tap, long-press, or type into an element.
//! - [`appium`] is Appium's `WebDriver` API over HTTP.
//!
//! The worktree's simulator, the session, and the page-to-screen offset are
//! kept in `tmp/ios-sim/session.json` between calls.

mod appium;
mod device;
mod page;
mod sim;

use std::{fs, io::ErrorKind};

use camino::{Utf8Path, Utf8PathBuf};
use jp_process::{ProcessRunner, SystemProcessRunner};
use serde::{Deserialize, Serialize};

use crate::{
    Context, Tool,
    util::{ToolResult, error, unknown_tool},
};

/// The worktree's simulator, and the session on it the page tools use.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub udid: String,
    pub name: String,

    /// The name of the simulator the worktree's was made from.
    #[serde(default)]
    pub template: String,

    /// The Appium session attached to Safari.
    #[serde(default)]
    pub session: Option<String>,

    /// How page coordinates map to screen points, for the page height it was
    /// measured at.
    #[serde(default)]
    pub calibration: Option<Calibration>,
}

/// The map from a point in Safari's viewport to a point on the screen, which
/// moves when Safari's bars do and so is kept with the viewport height.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Calibration {
    pub offset_x: f64,
    pub offset_y: f64,
    pub ratio_x: f64,
    pub ratio_y: f64,
    pub inner_height: f64,
}

impl Calibration {
    /// The screen point of the viewport point `(x, y)`.
    pub(crate) fn screen(&self, x: f64, y: f64) -> (f64, f64) {
        (
            x * self.ratio_x + self.offset_x,
            y * self.ratio_y + self.offset_y,
        )
    }
}

pub async fn run(ctx: Context, t: Tool) -> ToolResult {
    if !cfg!(target_os = "macos") {
        return error("The iOS Simulator needs macOS.");
    }
    let dir = ctx.root.join("tmp/ios-sim");
    let appium = appium::Http::new();
    let places = sim::Places::of_user()?;
    let worktree = device::Worktree::of(&ctx.root);
    let sim = sim::Sim {
        dir: &dir,
        places: &places,
        worktree: &worktree,
        runner: &SystemProcessRunner,
        appium: &appium,
        spawn: &sim::spawn_appium,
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
                long: t.opt::<String>("action")?.as_deref() == Some("long_press"),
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

fn load(dir: &Utf8Path) -> Result<Option<Record>, String> {
    let path = record_path(dir);
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("{path} doesn't hold a session record: {e}")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Failed to read {path}: {e}")),
    }
}

fn save(dir: &Utf8Path, record: &Record) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create {dir}: {e}"))?;
    let path = record_path(dir);
    let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())?;

    fs::write(&path, text).map_err(|e| format!("Failed to write {path}: {e}"))
}

/// Run `program`, returning what it printed, or an error saying how it failed.
fn checked(runner: &dyn ProcessRunner, program: &str, args: &[&str]) -> Result<String, String> {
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

/// The record of a started session, and its id, or why there is none.
fn started(dir: &Utf8Path) -> Result<(Record, String), String> {
    let record = load(dir)?.ok_or("No simulator is running: call `ios_sim_start` first.")?;
    let session = record
        .session
        .clone()
        .ok_or("`ios_sim_start` started no Appium session: call it again.")?;

    Ok((record, session))
}

#[cfg(test)]
mod tests;
