//! `ios_sim_start` and `ios_sim_stop`.
//!
//! `ios_sim_start` boots the worktree's own simulator ([`device`]), makes sure
//! Appium answers, shows the simulator in a window unless it runs headless,
//! opens Safari on a URL, and attaches an Appium session to that Safari.
//! The simulator boots before Appium is relied on, so a worktree shutting down
//! at the same time sees it booted and leaves Appium running for it.
//! The session asks for a headless simulator unless Device Hub shows it
//! ([`capabilities`]).
//! `ios_sim_stop` ends the session, and with `shutdown` closes the simulator,
//! and Appium and the Simulator app once no other worktree's simulator needs
//! them.
//!
//! Appium and the Simulator app are one each for the whole machine.
//! Whether these tools started them is kept in a directory every worktree
//! shares ([`Places::shared`]), so whichever worktree shuts down last closes
//! them, and what was running before is left running.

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
    Record,
    appium::{Appium, Method},
    checked,
    device::{self, Device, Worktree},
    load, record_path, save,
};
use crate::util::{ToolResult, error};

/// The Simulator app, by bundle id, which survives the app being renamed.
const SIMULATOR_APP: &str = "com.apple.iphonesimulator";

/// Device Hub, which Xcode 27 ships in the Simulator app's place.
const DEVICE_HUB: &str = "com.apple.dt.Devices";

/// How long a freshly started Appium is given to answer.
const APPIUM_STARTUP: Duration = Duration::from_secs(60);

/// The bundle id of the `WebDriverAgent` runner on a simulator.
const WDA_BUNDLE: &str = "com.facebook.WebDriverAgentRunner.xctrunner";

/// In the shared directory: the pid of the Appium these tools started.
const APPIUM_PID: &str = "appium.pid";

/// In the shared directory: there when these tools opened the app showing the
/// simulators, holding its bundle id.
const OPENED_APP: &str = "opened-app";

/// Where the tools find what lives outside the workspace.
pub(crate) struct Places {
    /// Where `CoreSimulator` keeps each simulator's data.
    pub devices: Utf8PathBuf,

    /// Where Xcode puts what it builds, `WebDriverAgent` among it.
    pub derived_data: Utf8PathBuf,

    /// What every worktree on the machine shares: whether these tools started
    /// Appium and opened the Simulator app.
    pub shared: Utf8PathBuf,
}

impl Places {
    pub(crate) fn of_user() -> Result<Self, String> {
        let home = Utf8PathBuf::from(env::var("HOME").map_err(|_| "HOME is not set.")?);
        let temp = Utf8PathBuf::from_path_buf(env::temp_dir())
            .map_err(|path| format!("The temporary directory {} isn't UTF-8.", path.display()))?;

        Ok(Self {
            devices: home.join("Library/Developer/CoreSimulator/Devices"),
            derived_data: home.join("Library/Developer/Xcode/DerivedData"),
            shared: temp.join("jp-ios-sim"),
        })
    }
}

/// Where the `WebDriverAgent` runner a session launches comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wda {
    /// Already on the simulator.
    Installed,

    /// Built by Xcode at this path, and installed before it launches.
    Install(Utf8PathBuf),

    /// Nowhere yet: Appium builds it with `xcodebuild`.
    Build,
}

/// The capabilities of a session attached to Safari on `device`.
///
/// - `nativeWebTap` makes a click a touch iOS hit-tests, and
///   `nativeWebTapStrict` skips matching web elements to native ones first.
/// - `isHeadless`, unless `headless` is `false`, keeps Appium from restarting
///   the simulator to show it in Device Hub, the app Xcode 27 replaced the
///   Simulator app with: Appium doesn't count the Simulator app as showing it.
///   Where Device Hub shows the simulator, `headless` is `false`: a headless
///   session would close Device Hub and boot the simulator again without it.
/// - `safariInitialUrl` empty leaves the page `ios_sim_start` opened.
/// - `waitForIdleTimeout` bounds the wait for Safari to go idle before each
///   touch, 10s by default, which a page that polls never does.
/// - `autoAcceptAlerts` off stops the driver checking for an alert around every
///   command.
/// - `newCommandTimeout` outlasts the time an assistant takes between calls.
/// - `wdaLocalPort` and `mjpegServerPort` are the worktree's own `ports`.
/// - `usePreinstalledWDA` launches the `WebDriverAgent` runner `wda` names
///   directly, where Appium otherwise launches it through `xcodebuild`, which
///   takes about 20s; `prebuiltWDAPath` installs it first.
pub(crate) fn capabilities(device: &Device, wda: &Wda, ports: (u16, u16), headless: bool) -> Value {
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
        Wda::Build => {}
        Wda::Installed => capabilities["appium:usePreinstalledWDA"] = json!(true),
        Wda::Install(path) => {
            capabilities["appium:usePreinstalledWDA"] = json!(true);
            capabilities["appium:prebuiltWDAPath"] = json!(path.as_str());
        }
    }

    capabilities
}

/// Where the runner for `udid` comes from: the simulator when it has one
/// installed, or else the newest one Xcode built under `derived_data`.
fn wda(runner: &dyn ProcessRunner, udid: &str, derived_data: &Utf8Path) -> Wda {
    let installed = runner
        .run(
            "xcrun",
            &["simctl", "get_app_container", udid, WDA_BUNDLE],
            Utf8Path::new("."),
        )
        .is_ok_and(|output| output.success());
    if installed {
        return Wda::Installed;
    }

    prebuilt_wda(derived_data).map_or(Wda::Build, Wda::Install)
}

/// The `WebDriverAgent` runner the simulator launches without `xcodebuild`: the
/// newest one Xcode built for the simulator under `derived_data`, as it built
/// it.
/// `None` until a first session has built one.
///
/// It keeps the `XCTest` frameworks it carries, which a real device's runner is
/// stripped of: a simulator has none of its own, and the runner crashes without
/// them.
fn prebuilt_wda(derived_data: &Utf8Path) -> Option<Utf8PathBuf> {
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

/// The simulators installed, as `simctl` lists them.
fn listed(runner: &dyn ProcessRunner) -> Result<Vec<Device>, String> {
    device::devices(&checked(runner, "xcrun", &[
        "simctl",
        "list",
        "devices",
        "available",
        "-j",
    ])?)
}

/// What `ios_sim_start` and `ios_sim_stop` act on, each part one a test
/// replaces.
pub(crate) struct Sim<'a, A> {
    /// The worktree's own directory for the record of its session.
    pub dir: &'a Utf8Path,
    pub places: &'a Places,
    pub worktree: &'a Worktree,
    pub runner: &'a dyn ProcessRunner,
    pub appium: &'a A,

    /// Start Appium, logging to the path given, and answer its pid.
    pub spawn: &'a dyn Fn(&Utf8Path) -> Result<u32, String>,

    /// Run the simulator without a window showing it.
    pub headless: bool,
}

pub(crate) async fn start<A: Appium>(
    sim: &Sim<'_, A>,
    url: &str,
    wanted: Option<&str>,
) -> ToolResult {
    let Sim {
        dir,
        places,
        worktree,
        runner,
        appium,
        spawn,
        headless,
    } = *sim;
    let began = Instant::now();
    let previous = load(dir)?.unwrap_or_default();

    // A session still attached reopens the page instead of starting over.
    if let Some(session) = &previous.session
        && wanted.is_none_or(|name| name == previous.template)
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
            "Safari on {} opened {url}, in the session already started.\n",
            previous.name
        )
        .into());
    }

    let devices = listed(runner)?;
    let template = device::template(&devices, wanted)?;
    let device = device::own(runner, &devices, &template, worktree)?;
    let mut notes = Vec::new();
    notes.extend(replace(runner, appium, &previous, &device).await);

    if !device.booted {
        device::slim(runner, &places.devices, &device.udid)?;
    }
    // `bootstatus -b` boots a simulator that isn't, and waits until it has.
    checked(runner, "xcrun", &[
        "simctl",
        "bootstatus",
        &device.udid,
        "-b",
    ])?;
    let booted = began.elapsed();
    // Recorded once booted, so `ios_sim_stop` shuts it down whatever fails
    // after.
    let mut record = Record {
        udid: device.udid.clone(),
        name: device.name.clone(),
        template: template.name.clone(),
        session: None,
        calibration: None,
    };
    save(dir, &record)?;

    fs::create_dir_all(&places.shared)
        .map_err(|e| format!("Failed to create {}: {e}", places.shared))?;
    ensure_appium(runner, dir, &places.shared, appium, spawn).await?;
    let viewer = if headless {
        None
    } else {
        windowed(runner, &places.shared, &device.udid, &mut notes)?
    };
    checked(runner, "xcrun", &["simctl", "openurl", &device.udid, url])?;

    let wda = wda(runner, &device.udid, &places.derived_data);
    let capabilities = capabilities(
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
        .ok_or_else(|| format!("Appium created a session without an id: {created}"))?;
    record.session = Some(session.to_owned());
    save(dir, &record)?;
    show_page(appium, session, url).await?;

    let mut out = format!(
        "Safari on {}, this worktree's {}, shows {url}. Booted in {:.1}s, ready in {:.1}s.\n",
        device.name,
        template.name,
        booted.as_secs_f64(),
        began.elapsed().as_secs_f64()
    );
    for note in notes {
        out.push_str(&note);
        out.push('\n');
    }

    Ok(out.into())
}

/// Make the tab `session` is attached to show `url`.
///
/// Safari launching for the first time on a simulator shows a blank tab of its
/// own, which the session attaches to, rather than the page `openurl` asked
/// for.
async fn show_page<A: Appium>(appium: &A, session: &str, url: &str) -> Result<(), String> {
    let shown = appium
        .call(Method::Get, &format!("/session/{session}/url"), None)
        .await?;
    if shown.as_str() == Some(url) {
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

/// End the session and shut down the simulator `previous` records, when it is
/// another than `device`, the one starting in its place; say so.
///
/// The record names one simulator, and a simulator left booted unrecorded would
/// keep the shared Appium running for good.
async fn replace<A: Appium>(
    runner: &dyn ProcessRunner,
    appium: &A,
    previous: &Record,
    device: &Device,
) -> Option<String> {
    if previous.udid.is_empty() || previous.udid == device.udid {
        return None;
    }

    if let Some(session) = &previous.session {
        // A session Appium already ended has nothing left to end.
        drop(
            appium
                .call(Method::Delete, &format!("/session/{session}"), None)
                .await,
        );
    }
    // A simulator already shut down has nothing left to shut down.
    drop(runner.run(
        "xcrun",
        &["simctl", "shutdown", &previous.udid],
        Utf8Path::new("."),
    ));

    Some(format!(
        "Shut down {}, which this worktree ran before, to start {} in its place.",
        previous.name, device.name
    ))
}

/// Start Appium unless it answers, logging to `dir`, the starting worktree's
/// own directory, where the tools reading a worktree can read it, and recording
/// in `shared` that these tools started it.
async fn ensure_appium<A: Appium>(
    runner: &dyn ProcessRunner,
    dir: &Utf8Path,
    shared: &Utf8Path,
    appium: &A,
    spawn: &dyn Fn(&Utf8Path) -> Result<u32, String>,
) -> Result<(), String> {
    if appium.answers().await {
        return Ok(());
    }
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create {dir}: {e}"))?;
    let log = dir.join("appium.log");
    let pid = spawn(&log)?;
    if !wait_for_appium(appium).await {
        return Err(format!(
            "Started Appium (pid {pid}), but it didn't answer within {}s. Its log is at `{log}`.",
            APPIUM_STARTUP.as_secs()
        ));
    }

    // Another worktree starting Appium at the same moment wins the port, and
    // this one exits: only one that is still running is recorded.
    if is_appium(runner, pid) {
        let path = shared.join(APPIUM_PID);
        fs::write(&path, pid.to_string()).map_err(|e| format!("Failed to write {path}: {e}"))?;
    }

    Ok(())
}

/// The app a simulator is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Viewer {
    Simulator,
    DeviceHub,
}

/// Show the simulator `udid` in a window, as [`window`] does, adding to `notes`
/// that it runs without one when no app opened; the app that shows it.
fn windowed(
    runner: &dyn ProcessRunner,
    shared: &Utf8Path,
    udid: &str,
    notes: &mut Vec<String>,
) -> Result<Option<Viewer>, String> {
    let viewer = window(runner, shared, udid)?;
    if viewer.is_none() {
        notes.push(
            "Neither the Simulator app nor Device Hub opened, so the simulator runs without a \
             window."
                .to_owned(),
        );
    }

    Ok(viewer)
}

/// Show the simulator `udid` in a window: in the Simulator app, or in Device
/// Hub where Xcode ships no Simulator app, recording in `shared` which of them
/// these tools opened when it wasn't running.
///
/// Returns the app that shows it; `None` when neither opened, and the simulator
/// runs without a window.
fn window(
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
        // An app that isn't installed reads as not running, and doesn't open.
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

/// End the session, and with `shutdown`, shut the worktree's simulator down,
/// and close Appium and the Simulator app where these tools opened them and
/// nothing else needs them.
///
/// Without `shutdown`, Appium, the `WebDriverAgent` runner, the simulator and
/// Safari keep running, so the next start attaches a session in seconds.
pub(crate) async fn stop<A: Appium>(sim: &Sim<'_, A>, shutdown: bool) -> ToolResult {
    let Sim {
        dir,
        places,
        runner,
        appium,
        ..
    } = *sim;
    let Some(mut record) = load(dir)? else {
        return error("`ios_sim_start` recorded nothing to stop.");
    };

    if let Some(session) = record.session.take() {
        // A session Appium already ended has nothing left to end.
        drop(
            appium
                .call(Method::Delete, &format!("/session/{session}"), None)
                .await,
        );
    }
    if !shutdown {
        record.calibration = None;
        save(dir, &record)?;
        return Ok(format!(
            "Ended the session. Appium and {} keep running for the next `ios_sim_start`; \
             `ios_sim_stop` with `shutdown` closes them.\n",
            record.name
        )
        .into());
    }

    checked(runner, "xcrun", &["simctl", "shutdown", &record.udid])?;
    let mut notes = vec![format!("Shut down {} ({}).", record.name, record.udid)];

    let still: Vec<Device> = listed(runner)?
        .into_iter()
        .filter(|device| device.booted && device.udid != record.udid)
        .collect();
    notes.push(close_appium(runner, &places.shared, &still)?);
    notes.push(close_app(runner, &places.shared, &still)?);

    let path = record_path(dir);
    fs::remove_file(&path).map_err(|e| format!("Failed to remove {path}: {e}"))?;

    Ok(format!("{}\n", notes.join("\n")).into())
}

/// Stop the Appium these tools started, unless a worktree's simulator among
/// `still`, those still booted, needs it; say which.
fn close_appium(
    runner: &dyn ProcessRunner,
    shared: &Utf8Path,
    still: &[Device],
) -> Result<String, String> {
    let path = shared.join(APPIUM_PID);
    let pid = fs::read_to_string(&path)
        .ok()
        .and_then(|pid| pid.trim().parse::<u32>().ok());
    let Some(pid) = pid else {
        return Ok("Left Appium running: these tools didn't start it.".to_owned());
    };
    if let Some(other) = still.iter().find(|device| device.is_own()) {
        return Ok(format!(
            "Left Appium running: {} is still booted, for another worktree.",
            other.name
        ));
    }

    let note = if is_appium(runner, pid) {
        checked(runner, "kill", &[&pid.to_string()])?;
        format!("Stopped Appium (pid {pid}).")
    } else {
        format!("Appium (pid {pid}) was already gone.")
    };
    fs::remove_file(&path).map_err(|e| format!("Failed to remove {path}: {e}"))?;

    Ok(note)
}

/// Quit the app showing the simulators when these tools opened it and none of
/// the simulators it shows is `still` booted; say what became of it.
fn close_app(
    runner: &dyn ProcessRunner,
    shared: &Utf8Path,
    still: &[Device],
) -> Result<String, String> {
    let marker = shared.join(OPENED_APP);
    let Ok(app) = fs::read_to_string(&marker) else {
        return Ok(
            "Left the app showing simulators as it was: these tools didn't open it.".to_owned(),
        );
    };
    let (app, name) = match app.trim() {
        DEVICE_HUB => (DEVICE_HUB, "Device Hub"),
        _ => (SIMULATOR_APP, "the Simulator app"),
    };
    if let Some(other) = still.first() {
        return Ok(format!("Left {name} open: {} is still booted.", other.name));
    }

    checked(runner, "osascript", &[
        "-e",
        &format!("tell application id \"{app}\" to quit"),
    ])?;
    fs::remove_file(&marker).map_err(|e| format!("Failed to remove {marker}: {e}"))?;

    Ok(format!("Quit {name}."))
}

/// Poll Appium until it answers or [`APPIUM_STARTUP`] passes; whether it did.
async fn wait_for_appium<A: Appium>(appium: &A) -> bool {
    let deadline = Instant::now() + APPIUM_STARTUP;
    loop {
        if appium.answers().await {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Whether `pid` is an Appium, and not a process the number was handed to since
/// it was recorded.
fn is_appium(runner: &dyn ProcessRunner, pid: u32) -> bool {
    runner
        .run(
            "ps",
            &["-p", &pid.to_string(), "-o", "command="],
            Utf8Path::new("."),
        )
        .is_ok_and(|output| output.success() && output.stdout.contains("appium"))
}

/// Start Appium in a process group of its own, so it outlives this tool, with
/// its output in `log`.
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
