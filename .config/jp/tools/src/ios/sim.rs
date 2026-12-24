//! Lifecycle management for `ios_sim_start` and `ios_sim_stop`.
//!
//! `ios_sim_start` boots the worktree simulator ([`device`]), ensures Appium is
//! running, opens the viewer app unless running headless, opens Safari at the
//! requested URL, and attaches an Appium session.
//! Booting the simulator before relying on Appium prevents a concurrent
//! shutdown in another worktree from stopping Appium while this worktree needs
//! it.
//!
//! `ios_sim_stop` ends the Appium session.
//! With `shutdown = true`, it shuts down the worktree simulator and stops
//! Appium and the viewer app if these tools started them and no other booted
//! simulator needs them.
//! Shared startup markers live in [`SimPaths::shared`].

#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    env, fs,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use camino::{Utf8Path, Utf8PathBuf};
use jp_process::ProcessRunner;
use serde_json::{Value, json};

use super::{
    SessionRecord,
    appium::{Appium, Method},
    device::{self, Device, Worktree},
    load_record, record_path, run_checked, save_record,
};
use crate::util::{ToolResult, error};

/// Bundle ID of the Simulator app (stable across app renames).
const SIMULATOR_APP: &str = "com.apple.iphonesimulator";

/// Bundle ID of Device Hub, which replaces the Simulator app in Xcode 27.
const DEVICE_HUB: &str = "com.apple.dt.Devices";

/// Maximum wait for a newly spawned Appium process to respond on `/status`.
const APPIUM_STARTUP: Duration = Duration::from_secs(60);

/// Bundle ID of the `WebDriverAgent` runner installed on the simulator.
const WDA_BUNDLE: &str = "com.facebook.WebDriverAgentRunner.xctrunner";

/// Filename in [`SimPaths::shared`] holding the PID of the Appium process
/// started by these tools.
const APPIUM_PID: &str = "appium.pid";

/// Filename in [`SimPaths::shared`] holding the bundle ID of the viewer app
/// opened by these tools.
const OPENED_APP: &str = "opened-app";

/// Host filesystem paths outside the workspace used by the simulator tools.
pub(crate) struct SimPaths {
    /// `CoreSimulator` directory storing per-device data.
    pub devices: Utf8PathBuf,

    /// Xcode `DerivedData` directory where `WebDriverAgent` builds are placed.
    pub derived_data: Utf8PathBuf,

    /// Directory shared across all worktrees for Appium PID and viewer app
    /// markers.
    pub shared: Utf8PathBuf,
}

impl SimPaths {
    pub(crate) fn for_user() -> Result<Self, String> {
        let home = Utf8PathBuf::from(env::var("HOME").map_err(|_| "HOME is not set.")?);
        let temp = Utf8PathBuf::from_path_buf(env::temp_dir()).map_err(|path| {
            format!("Temporary directory {} is not valid UTF-8.", path.display())
        })?;

        Ok(Self {
            devices: home.join("Library/Developer/CoreSimulator/Devices"),
            derived_data: home.join("Library/Developer/Xcode/DerivedData"),
            shared: temp.join("jp-ios-sim"),
        })
    }
}

/// Source of the `WebDriverAgent` runner for a new Appium session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WdaSource {
    /// Already installed on the simulator.
    Installed,

    /// Prebuilt `.app` bundle under Xcode `DerivedData` to install before
    /// launch.
    Install(Utf8PathBuf),

    /// Not available yet; Appium will build it with `xcodebuild`.
    Build,
}

/// Builds the W3C/Appium capabilities for attaching to Safari on `device`.
///
/// - `nativeWebTap` and `nativeWebTapStrict` dispatch clicks as native touches
///   without matching web elements to native accessibility nodes.
/// - `isHeadless` stays `true` unless Device Hub is showing the simulator;
///   Appium ignores the Simulator app, whereas a headless session closes Device
///   Hub and reboots the simulator.
/// - `safariInitialUrl` is empty so Safari keeps the URL opened by `simctl`.
/// - `waitForIdleTimeout` caps idle waiting at 0.5s (default is 10s, which
///   stalls on polling pages).
/// - `autoAcceptAlerts` is disabled to skip alert checks around every command.
/// - `newCommandTimeout` keeps the session alive across assistant turns.
/// - `wdaLocalPort` and `mjpegServerPort` isolate the worktree runner.
/// - `usePreinstalledWDA` (and `prebuiltWDAPath`) skip the ~20s `xcodebuild`
///   launch path when a runner is already installed or built.
pub(crate) fn build_capabilities(
    device: &Device,
    wda: &WdaSource,
    ports: (u16, u16),
    headless: bool,
) -> Value {
    let mut capabilities = json!({
        "platformName": "iOS",
        "browserName": "Safari",
        "appium:automationName": "XCUITest",
        "appium:deviceName": device.name,
        "appium:udid": device.udid,
        "appium:noReset": true,
        "appium:nativeWebTap": true,
        "appium:nativeWebTapStrict": true,
        "appium:isHeadless": headless,
        "appium:safariInitialUrl": "",
        "appium:waitForIdleTimeout": 0.5,
        "appium:autoAcceptAlerts": false,
        "appium:newCommandTimeout": 900,
        "appium:wdaLocalPort": ports.0,
        "appium:mjpegServerPort": ports.1,
    });
    match wda {
        WdaSource::Build => {}
        WdaSource::Installed => capabilities["appium:usePreinstalledWDA"] = json!(true),
        WdaSource::Install(path) => {
            capabilities["appium:usePreinstalledWDA"] = json!(true);
            capabilities["appium:prebuiltWDAPath"] = json!(path.as_str());
        }
    }

    capabilities
}

/// Resolves whether `WebDriverAgent` is already installed on `udid`, prebuilt
/// under `derived_data`, or must be built.
fn resolve_wda(runner: &dyn ProcessRunner, udid: &str, derived_data: &Utf8Path) -> WdaSource {
    let installed = runner
        .run(
            "xcrun",
            &["simctl", "get_app_container", udid, WDA_BUNDLE],
            Utf8Path::new("."),
        )
        .is_ok_and(|output| output.success());
    if installed {
        return WdaSource::Installed;
    }

    find_prebuilt_wda(derived_data).map_or(WdaSource::Build, WdaSource::Install)
}

/// Finds the most recently modified simulator `WebDriverAgent` runner under
/// `derived_data`, or `None` before the first build.
///
/// Uses the simulator build directly because it retains the embedded `XCTest`
/// frameworks that simulators require (device builds strip them).
fn find_prebuilt_wda(derived_data: &Utf8Path) -> Option<Utf8PathBuf> {
    fs::read_dir(derived_data)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("WebDriverAgent-")
        })
        .filter_map(|entry| {
            let app = Utf8PathBuf::from_path_buf(entry.path())
                .ok()?
                .join("Build/Products/Debug-iphonesimulator/WebDriverAgentRunner-Runner.app");
            let modified = fs::metadata(&app).and_then(|meta| meta.modified()).ok()?;
            Some((modified, app))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, app)| app)
}

/// Lists available iOS simulators from `xcrun simctl`.
fn list_devices(runner: &dyn ProcessRunner) -> Result<Vec<Device>, String> {
    device::parse_devices(&run_checked(runner, "xcrun", &[
        "simctl",
        "list",
        "devices",
        "available",
        "-j",
    ])?)
}

/// Dependencies and settings for `ios_sim_start` and `ios_sim_stop`.
pub(crate) struct Sim<'a, A> {
    /// Per-worktree directory storing `session.json` and `appium.log`.
    pub session_dir: &'a Utf8Path,
    pub paths: &'a SimPaths,
    pub worktree: &'a Worktree,
    pub runner: &'a dyn ProcessRunner,
    pub appium: &'a A,

    /// Spawns Appium writing output to the given log path and returns its PID.
    pub spawn_appium: &'a dyn Fn(&Utf8Path) -> Result<u32, String>,

    /// Run the simulator without opening a viewer window.
    pub headless: bool,
}

pub(crate) async fn start<A: Appium>(
    sim: &Sim<'_, A>,
    url: &str,
    requested_device: Option<&str>,
) -> ToolResult {
    let Sim {
        session_dir: dir,
        paths,
        worktree,
        runner,
        appium,
        spawn_appium: spawn,
        headless,
    } = *sim;
    let started_at = Instant::now();
    let previous = load_record(dir)?.unwrap_or_default();

    // Reuse an active session if the requested device matches.
    if let Some(session) = &previous.session
        && requested_device.is_none_or(|name| name == previous.template)
        && appium
            .call(
                Method::Post,
                &format!("/session/{session}/url"),
                Some(json!({ "url": url })),
            )
            .await
            .is_ok()
    {
        return Ok(format!(
            "Opened {url} in Safari on {} (reused existing session).\n",
            previous.name
        )
        .into());
    }

    let devices = list_devices(runner)?;
    let template = device::select_template(&devices, requested_device)?;
    let device = device::ensure_device(runner, &devices, &template, worktree)?;
    let mut notes = Vec::new();
    notes.extend(shutdown_previous_device(runner, appium, &previous, &device).await);

    if !device.booted {
        device::slim_device(runner, &paths.devices, &device.udid)?;
    }
    // `bootstatus -b` boots the simulator if needed and waits until boot completes.
    run_checked(runner, "xcrun", &[
        "simctl",
        "bootstatus",
        &device.udid,
        "-b",
    ])?;
    let boot_duration = started_at.elapsed();
    // Persist before starting Appium so `ios_sim_stop` can shut down the
    // simulator if later steps fail.
    let mut record = SessionRecord {
        udid: device.udid.clone(),
        name: device.name.clone(),
        template: template.name.clone(),
        session: None,
        calibration: None,
    };
    save_record(dir, &record)?;

    fs::create_dir_all(&paths.shared)
        .map_err(|e| format!("Failed to create {}: {e}", paths.shared))?;
    ensure_appium(runner, dir, &paths.shared, appium, spawn).await?;
    let viewer = if headless {
        None
    } else {
        open_viewer_with_note(runner, &paths.shared, &device.udid, &mut notes)?
    };
    run_checked(runner, "xcrun", &["simctl", "openurl", &device.udid, url])?;

    let wda = resolve_wda(runner, &device.udid, &paths.derived_data);
    let capabilities = build_capabilities(
        &device,
        &wda,
        worktree.ports(),
        viewer != Some(Viewer::DeviceHub),
    );
    let created = appium
        .call(
            Method::Post,
            "/session",
            Some(json!({ "capabilities": { "alwaysMatch": capabilities } })),
        )
        .await?;
    let session = created["sessionId"]
        .as_str()
        .ok_or_else(|| format!("Appium created a session without a sessionId: {created}"))?;
    record.session = Some(session.to_owned());
    save_record(dir, &record)?;
    navigate_to_url(appium, session, url).await?;

    let mut out = format!(
        "Safari on {} ({}) opened {url}. Booted in {:.1}s, ready in {:.1}s.\n",
        device.name,
        template.name,
        boot_duration.as_secs_f64(),
        started_at.elapsed().as_secs_f64()
    );
    for note in notes {
        out.push_str(&note);
        out.push('\n');
    }

    Ok(out.into())
}

/// Ensures the tab attached to `session` is showing `url`.
///
/// On a simulator's first Safari launch, Safari opens a blank tab that the
/// session attaches to instead of the URL passed to `simctl openurl`.
async fn navigate_to_url<A: Appium>(appium: &A, session: &str, url: &str) -> Result<(), String> {
    let current_url = appium
        .call(Method::Get, &format!("/session/{session}/url"), None)
        .await?;
    if current_url.as_str() == Some(url) {
        return Ok(());
    }

    appium
        .call(
            Method::Post,
            &format!("/session/{session}/url"),
            Some(json!({ "url": url })),
        )
        .await
        .map(drop)
}

/// Ends the session and shuts down the simulator recorded in `previous` if it
/// differs from `device`.
///
/// Leaving an unrecorded simulator booted would prevent shared Appium shutdown.
async fn shutdown_previous_device<A: Appium>(
    runner: &dyn ProcessRunner,
    appium: &A,
    previous: &SessionRecord,
    device: &Device,
) -> Option<String> {
    if previous.udid.is_empty() || previous.udid == device.udid {
        return None;
    }

    if let Some(session) = &previous.session {
        // Ignore errors if Appium already closed the session.
        drop(
            appium
                .call(Method::Delete, &format!("/session/{session}"), None)
                .await,
        );
    }
    // Ignore errors if the simulator is already shut down.
    drop(runner.run(
        "xcrun",
        &["simctl", "shutdown", &previous.udid],
        Utf8Path::new("."),
    ));

    Some(format!(
        "Shut down previous simulator {} before starting {}.",
        previous.name, device.name
    ))
}

/// Starts Appium if it is not already responding, writing logs to `dir` and
/// recording its PID in `shared`.
async fn ensure_appium<A: Appium>(
    runner: &dyn ProcessRunner,
    dir: &Utf8Path,
    shared: &Utf8Path,
    appium: &A,
    spawn: &dyn Fn(&Utf8Path) -> Result<u32, String>,
) -> Result<(), String> {
    if appium.is_ready().await {
        return Ok(());
    }
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create {dir}: {e}"))?;
    let log = dir.join("appium.log");
    let pid = spawn(&log)?;
    if !wait_for_appium(appium).await {
        return Err(format!(
            "Started Appium (pid {pid}), but it did not respond within {}s. See `{log}`.",
            APPIUM_STARTUP.as_secs()
        ));
    }

    // If another worktree raced and bound port 4723 first, our process exits;
    // only record a running PID.
    if is_appium_process(runner, pid) {
        let path = shared.join(APPIUM_PID);
        fs::write(&path, pid.to_string()).map_err(|e| format!("Failed to write {path}: {e}"))?;
    }

    Ok(())
}

/// macOS application displaying the simulator window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Viewer {
    Simulator,
    DeviceHub,
}

/// Opens a viewer app for `udid`, appending a note to `notes` if neither viewer
/// app is available.
fn open_viewer_with_note(
    runner: &dyn ProcessRunner,
    shared: &Utf8Path,
    udid: &str,
    notes: &mut Vec<String>,
) -> Result<Option<Viewer>, String> {
    let viewer = open_viewer(runner, shared, udid)?;
    if viewer.is_none() {
        notes.push(
            "Neither the Simulator app nor Device Hub could be opened; running headless."
                .to_owned(),
        );
    }

    Ok(viewer)
}

/// Opens `udid` in the Simulator app, falling back to Device Hub when the
/// Simulator app is unavailable.
///
/// Records the viewer app's bundle ID in `shared` if it was not already
/// running.
fn open_viewer(
    runner: &dyn ProcessRunner,
    shared: &Utf8Path,
    udid: &str,
) -> Result<Option<Viewer>, String> {
    let device_url = format!("devices://device/open?id={udid}");
    let apps: [(Viewer, &str, Vec<&str>); 2] = [
        (Viewer::Simulator, SIMULATOR_APP, vec![
            "-b",
            SIMULATOR_APP,
            "--args",
            "-CurrentDeviceUDID",
            udid,
        ]),
        (Viewer::DeviceHub, DEVICE_HUB, vec![
            "-b",
            DEVICE_HUB,
            &device_url,
        ]),
    ];

    for (viewer, app, args) in apps {
        // Uninstalled apps report as not running and fail to open.
        let running = runner
            .run(
                "osascript",
                &["-e", &format!("application id \"{app}\" is running")],
                Utf8Path::new("."),
            )
            .is_ok_and(|output| output.success() && output.stdout.trim() == "true");
        let opened = runner
            .run("open", &args, Utf8Path::new("."))
            .is_ok_and(|output| output.success());
        if !opened {
            continue;
        }
        if !running {
            let path = shared.join(OPENED_APP);
            fs::write(&path, app).map_err(|e| format!("Failed to write {path}: {e}"))?;
        }
        return Ok(Some(viewer));
    }

    Ok(None)
}

/// Ends the active Appium session.
///
/// Without `shutdown`, Appium, `WebDriverAgent`, the simulator, and Safari keep
/// running so the next `ios_sim_start` attaches in seconds.
/// With `shutdown`, shuts down the worktree simulator and stops Appium and the
/// viewer app if these tools started them and no other booted simulator needs
/// them.
pub(crate) async fn stop<A: Appium>(sim: &Sim<'_, A>, shutdown: bool) -> ToolResult {
    let Sim {
        session_dir: dir,
        paths,
        runner,
        appium,
        ..
    } = *sim;
    let Some(mut record) = load_record(dir)? else {
        return error("No simulator session is recorded; nothing to stop.");
    };

    if let Some(session) = record.session.take() {
        // Ignore errors if Appium already closed the session.
        drop(
            appium
                .call(Method::Delete, &format!("/session/{session}"), None)
                .await,
        );
    }
    if !shutdown {
        record.calibration = None;
        save_record(dir, &record)?;
        return Ok(format!(
            "Ended the Appium session. Appium and {} remain running for the next `ios_sim_start`; \
             call `ios_sim_stop` with `shutdown: true` to close them.\n",
            record.name
        )
        .into());
    }

    run_checked(runner, "xcrun", &["simctl", "shutdown", &record.udid])?;
    let mut notes = vec![format!("Shut down {} ({}).", record.name, record.udid)];

    let booted_devices: Vec<Device> = list_devices(runner)?
        .into_iter()
        .filter(|device| device.booted && device.udid != record.udid)
        .collect();
    notes.push(stop_appium(runner, &paths.shared, &booted_devices)?);
    notes.push(quit_viewer_app(runner, &paths.shared, &booted_devices)?);

    let path = record_path(dir);
    fs::remove_file(&path).map_err(|e| format!("Failed to remove {path}: {e}"))?;

    Ok(format!("{}\n", notes.join("\n")).into())
}

/// Stops the Appium process started by these tools unless another managed
/// simulator in `booted_devices` still needs it.
fn stop_appium(
    runner: &dyn ProcessRunner,
    shared: &Utf8Path,
    booted_devices: &[Device],
) -> Result<String, String> {
    let path = shared.join(APPIUM_PID);
    let pid = fs::read_to_string(&path)
        .ok()
        .and_then(|pid| pid.trim().parse::<u32>().ok());
    let Some(pid) = pid else {
        return Ok("Left Appium running (not started by these tools).".to_owned());
    };
    if let Some(other) = booted_devices.iter().find(|device| device.is_managed()) {
        return Ok(format!(
            "Left Appium running because {} is still booted for another worktree.",
            other.name
        ));
    }

    let note = if is_appium_process(runner, pid) {
        run_checked(runner, "kill", &[&pid.to_string()])?;
        format!("Stopped Appium (pid {pid}).")
    } else {
        format!("Appium (pid {pid}) had already exited.")
    };
    fs::remove_file(&path).map_err(|e| format!("Failed to remove {path}: {e}"))?;

    Ok(note)
}

/// Quits the viewer app opened by these tools if no simulators in
/// `booted_devices` remain booted.
fn quit_viewer_app(
    runner: &dyn ProcessRunner,
    shared: &Utf8Path,
    booted_devices: &[Device],
) -> Result<String, String> {
    let marker = shared.join(OPENED_APP);
    let Ok(app) = fs::read_to_string(&marker) else {
        return Ok("Left the viewer app open (not opened by these tools).".to_owned());
    };
    let (app, name) = match app.trim() {
        DEVICE_HUB => (DEVICE_HUB, "Device Hub"),
        _ => (SIMULATOR_APP, "the Simulator app"),
    };
    if let Some(other) = booted_devices.first() {
        return Ok(format!(
            "Left {name} open because {} is still booted.",
            other.name
        ));
    }

    run_checked(runner, "osascript", &[
        "-e",
        &format!("tell application id \"{app}\" to quit"),
    ])?;
    fs::remove_file(&marker).map_err(|e| format!("Failed to remove {marker}: {e}"))?;

    Ok(format!("Quit {name}."))
}

/// Polls `/status` until Appium responds or [`APPIUM_STARTUP`] elapses.
async fn wait_for_appium<A: Appium>(appium: &A) -> bool {
    let deadline = Instant::now() + APPIUM_STARTUP;
    loop {
        if appium.is_ready().await {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Returns `true` if `pid` is still an Appium process (guards against PID
/// reuse).
fn is_appium_process(runner: &dyn ProcessRunner, pid: u32) -> bool {
    runner
        .run(
            "ps",
            &["-p", &pid.to_string(), "-o", "command="],
            Utf8Path::new("."),
        )
        .is_ok_and(|output| output.success() && output.stdout.contains("appium"))
}

/// Spawns Appium in its own process group so it outlives this tool, logging to
/// `log`.
pub(crate) fn spawn_appium(log: &Utf8Path) -> Result<u32, String> {
    let out = fs::File::create(log).map_err(|e| format!("Failed to create {log}: {e}"))?;
    let err = out
        .try_clone()
        .map_err(|e| format!("Failed to open {log}: {e}"))?;
    let mut command = Command::new("appium");
    command
        .args(["--address", "127.0.0.1", "--port", "4723"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    #[cfg(unix)]
    command.process_group(0);
    let child = command.spawn().map_err(|e| {
        format!(
            "Failed to start `appium`: {e}. Install it with `npm i -g appium` and `appium driver \
             install xcuitest`."
        )
    })?;

    Ok(child.id())
}

#[cfg(test)]
#[cfg(unix)]
#[path = "sim_tests.rs"]
mod tests;
