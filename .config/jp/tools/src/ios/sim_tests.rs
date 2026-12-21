use std::{cell::Cell, sync::LazyLock, time::UNIX_EPOCH};

use camino_tempfile::{Utf8TempDir, tempdir};
use jp_process::{MockProcessRunner, ProcessRunner};
use jp_tool::Outcome;
use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::ios::{
    Calibration,
    tests::test_support::{Fake, reply},
};

/// The simulators installed: Xcode's iPhone 17 Pro, and nothing of this
/// worktree's yet.
const LISTING: &str = r#"{"devices": {
  "com.apple.CoreSimulator.SimRuntime.iOS-26-3": [
    {"udid": "PHONE", "name": "iPhone 17 Pro", "state": "Shutdown",
     "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"}
  ]
}}"#;

/// What `simctl` lists once this worktree's simulator is shut down, with
/// `other` booted beside it.
fn after_shutdown(other: Option<&str>) -> String {
    let other = other.map_or_default(|name| {
        format!(
            r#",{{"udid": "OTHER", "name": "{name}", "state": "Booted",
                 "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"}}"#
        )
    });

    format!(
        r#"{{"devices": {{"com.apple.CoreSimulator.SimRuntime.iOS-26-3": [
            {{"udid": "MINE", "name": "JP iPhone 17 Pro 12345678", "state": "Shutdown",
              "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"}}
            {other}]}}}}"#
    )
}

fn worktree() -> &'static Worktree {
    static WORKTREE: LazyLock<Worktree> = LazyLock::new(|| Worktree {
        key: "12345678".to_owned(),
    });

    &WORKTREE
}

fn places(dir: &Utf8TempDir) -> Places {
    Places {
        devices: dir.path().join("devices"),
        derived_data: dir.path().join("derived"),
        shared: dir.path().join("shared"),
    }
}

fn record(session: Option<&str>) -> Record {
    Record {
        udid: "MINE".to_owned(),
        name: "JP iPhone 17 Pro 12345678".to_owned(),
        template: "iPhone 17 Pro".to_owned(),
        session: session.map(str::to_owned),
        calibration: None,
    }
}

fn never_spawn(_: &Utf8Path) -> Result<u32, String> {
    panic!("Appium is not started")
}

fn machine<'a, A>(
    dir: &'a Utf8Path,
    places: &'a Places,
    worktree: &'a Worktree,
    runner: &'a dyn ProcessRunner,
    appium: &'a A,
    spawn: &'a dyn Fn(&Utf8Path) -> Result<u32, String>,
) -> Sim<'a, A> {
    Sim {
        dir,
        places,
        worktree,
        runner,
        appium,
        spawn,
    }
}

/// The processes a first start runs, with nothing running: the worktree's
/// simulator made from Xcode's iPhone 17 Pro, the Appium just spawned checked,
/// the simulator booted, the app opened, Safari pointed at the URL, and no
/// runner installed yet.
fn first_start() -> MockProcessRunner {
    MockProcessRunner::builder()
        .expect("xcrun")
        .args(&["simctl", "list", "devices", "available", "-j"])
        .returns_success(LISTING)
        .expect("xcrun")
        .args(&[
            "simctl",
            "create",
            "JP iPhone 17 Pro 12345678",
            "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro",
            "com.apple.CoreSimulator.SimRuntime.iOS-26-3",
        ])
        .returns_success("MINE\n")
        .expect("ps")
        .returns_success("node /opt/homebrew/bin/appium --port 4723\n")
        .expect("xcrun")
        .args(&["simctl", "bootstatus", "MINE", "-b"])
        .returns_success("")
        .expect("osascript")
        .returns_success("false\n")
        .expect("open")
        .args(&[
            "-b",
            "com.apple.iphonesimulator",
            "--args",
            "-CurrentDeviceUDID",
            "MINE",
        ])
        .returns_success("")
        .expect("xcrun")
        .args(&["simctl", "openurl", "MINE", "http://localhost:3001"])
        .returns_success("")
        .expect("xcrun")
        .args(&[
            "simctl",
            "get_app_container",
            "MINE",
            "com.facebook.WebDriverAgentRunner.xctrunner",
        ])
        .returns_error("No such app")
}

/// A start with nothing running: the worktree's simulator is made, Appium is
/// started and recorded as the tools', the simulator slimmed and booted, the
/// app opened and recorded as opened, Safari pointed at the URL, and a session
/// attached on the worktree's own ports.
#[tokio::test]
async fn a_first_start_makes_the_worktrees_simulator_and_opens_everything() {
    let dir = tempdir().unwrap();
    let places = places(&dir);
    let worktree = worktree();
    let runner = first_start();
    let appium = Fake::new(vec![
        reply(Method::Get, "/status", Err("refused".to_owned())),
        reply(Method::Get, "/status", Ok(json!({}))),
        reply(Method::Post, "/session", Ok(json!({ "sessionId": "S1" }))),
        // Safari's first launch shows a blank tab, which the session holds.
        reply(Method::Get, "/session/S1/url", Ok(json!("about:blank"))),
        reply(Method::Post, "/session/S1/url", Ok(json!(null))),
    ]);
    let spawned = Cell::new(0);
    let spawn = |_: &Utf8Path| {
        spawned.set(spawned.get() + 1);
        Ok(4242)
    };
    let sim = machine(dir.path(), &places, worktree, &runner, &appium, &spawn);

    let outcome = start(&sim, "http://localhost:3001", None).await.unwrap();

    assert_eq!(spawned.get(), 1, "Appium is started once");
    assert_eq!(load(dir.path()).unwrap(), Some(record(Some("S1"))));
    assert_eq!(
        fs::read_to_string(places.shared.join("appium.pid")).unwrap(),
        "4242"
    );
    assert!(
        places.shared.join("opened-app").exists(),
        "the app was opened here"
    );
    let plist = fs::read_to_string(
        places
            .devices
            .join("MINE/data/var/db/com.apple.xpc.launchd/disabled.plist"),
    )
    .unwrap();
    assert!(
        plist.contains("<key>com.apple.photoanalysisd</key>"),
        "the simulator is slimmed before it boots: {plist}"
    );
    let calls = appium.calls.borrow();
    let capabilities = &calls[2].2.as_ref().unwrap()["capabilities"]["alwaysMatch"];
    assert_eq!(capabilities["appium:udid"], "MINE");
    let (wda, mjpeg) = worktree.ports();
    assert_eq!(capabilities["appium:wdaLocalPort"], wda);
    assert_eq!(capabilities["appium:mjpegServerPort"], mjpeg);
    assert_eq!(
        capabilities.get("appium:usePreinstalledWDA"),
        None,
        "with nothing built yet, Appium builds WebDriverAgent itself"
    );
    assert_eq!(
        calls[4].2,
        Some(json!({ "url": "http://localhost:3001" })),
        "the page is loaded in the session's own tab"
    );
    let Outcome::Success { content } = outcome else {
        panic!("{outcome:?}");
    };
    assert!(
        content.starts_with(
            "Safari on JP iPhone 17 Pro 12345678, this worktree's iPhone 17 Pro, shows \
             http://localhost:3001."
        ),
        "{content}"
    );
}

/// A session still attached is reused: the page is opened in it, and nothing is
/// booted or started.
#[tokio::test]
async fn a_start_reuses_a_session_still_attached() {
    let dir = tempdir().unwrap();
    let places = places(&dir);
    save(dir.path(), &record(Some("S1"))).unwrap();
    let runner = MockProcessRunner::never_called();
    let appium = Fake::new(vec![reply(
        Method::Post,
        "/session/S1/url",
        Ok(json!(null)),
    )]);
    let sim = machine(
        dir.path(),
        &places,
        worktree(),
        &runner,
        &appium,
        &never_spawn,
    );

    let outcome = start(
        &sim,
        "http://localhost:3001/reviews/R-1",
        Some("iPhone 17 Pro"),
    )
    .await
    .unwrap();

    assert_eq!(outcome, Outcome::Success {
        content: "Safari on JP iPhone 17 Pro 12345678 opened http://localhost:3001/reviews/R-1, \
                  in the session already started.\n"
            .to_owned()
    });
}

/// A stop without `shutdown` ends the session and nothing else.
#[tokio::test]
async fn a_stop_ends_only_the_session_by_default() {
    let dir = tempdir().unwrap();
    let places = places(&dir);
    save(dir.path(), &Record {
        calibration: Some(Calibration {
            offset_x: 0.0,
            offset_y: 62.0,
            ratio_x: 1.0,
            ratio_y: 1.0,
            inner_height: 796.0,
        }),
        ..record(Some("S1"))
    })
    .unwrap();
    let runner = MockProcessRunner::never_called();
    let appium = Fake::new(vec![reply(Method::Delete, "/session/S1", Ok(json!(null)))]);
    let sim = machine(
        dir.path(),
        &places,
        worktree(),
        &runner,
        &appium,
        &never_spawn,
    );

    let outcome = stop(&sim, false).await.unwrap();

    assert_eq!(outcome, Outcome::Success {
        content: "Ended the session. Appium and JP iPhone 17 Pro 12345678 keep running for the \
                  next `ios_sim_start`; `ios_sim_stop` with `shutdown` closes them.\n"
            .to_owned()
    });
    assert_eq!(load(dir.path()).unwrap(), Some(record(None)));
}

/// The processes a shutdown runs first: the worktree's simulator is shut down,
/// and the listing after it holds `other` booted.
fn shutting_down(other: Option<&str>) -> MockProcessRunner {
    MockProcessRunner::builder()
        .expect("xcrun")
        .args(&["simctl", "shutdown", "MINE"])
        .returns_success("")
        .expect("xcrun")
        .args(&["simctl", "list", "devices", "available", "-j"])
        .returns_success(after_shutdown(other))
}

/// While another worktree's simulator is booted, a shutdown leaves Appium and
/// the Simulator app running for it, and keeps the record that the tools
/// started them.
#[tokio::test]
async fn a_shutdown_leaves_what_another_worktree_still_uses() {
    let dir = tempdir().unwrap();
    let places = places(&dir);
    save(dir.path(), &record(Some("S1"))).unwrap();
    fs::create_dir_all(&places.shared).unwrap();
    fs::write(places.shared.join("appium.pid"), "4242").unwrap();
    fs::write(places.shared.join("opened-app"), "").unwrap();
    let runner = shutting_down(Some("JP iPhone 17 Pro 9abcdef0"));
    let appium = Fake::new(vec![reply(Method::Delete, "/session/S1", Ok(json!(null)))]);
    let sim = machine(
        dir.path(),
        &places,
        worktree(),
        &runner,
        &appium,
        &never_spawn,
    );

    let outcome = stop(&sim, true).await.unwrap();

    assert_eq!(outcome, Outcome::Success {
        content: "Shut down JP iPhone 17 Pro 12345678 (MINE).\nLeft Appium running: JP iPhone 17 \
                  Pro 9abcdef0 is still booted, for another worktree.\nLeft the Simulator app \
                  open: JP iPhone 17 Pro 9abcdef0 is still booted.\n"
            .to_owned()
    });
    assert!(places.shared.join("appium.pid").exists());
    assert!(places.shared.join("opened-app").exists());
    assert_eq!(load(dir.path()).unwrap(), None, "the record is gone");
}

/// The last worktree to shut down stops the Appium the tools started and quits
/// the app they opened.
#[tokio::test]
async fn the_last_shutdown_closes_what_the_tools_opened() {
    let dir = tempdir().unwrap();
    let places = places(&dir);
    save(dir.path(), &record(None)).unwrap();
    fs::create_dir_all(&places.shared).unwrap();
    fs::write(places.shared.join("appium.pid"), "4242").unwrap();
    fs::write(places.shared.join("opened-app"), "").unwrap();
    let runner = shutting_down(None)
        .expect("ps")
        .args(&["-p", "4242", "-o", "command="])
        .returns_success("node /opt/homebrew/bin/appium --port 4723\n")
        .expect("kill")
        .args(&["4242"])
        .returns_success("")
        .expect("osascript")
        .args(&[
            "-e",
            "tell application id \"com.apple.iphonesimulator\" to quit",
        ])
        .returns_success("");
    let appium = Fake::new(vec![]);
    let sim = machine(
        dir.path(),
        &places,
        worktree(),
        &runner,
        &appium,
        &never_spawn,
    );

    let outcome = stop(&sim, true).await.unwrap();

    assert_eq!(outcome, Outcome::Success {
        content: "Shut down JP iPhone 17 Pro 12345678 (MINE).\nStopped Appium (pid 4242).\nQuit \
                  the Simulator app.\n"
            .to_owned()
    });
    assert!(!places.shared.join("appium.pid").exists());
    assert!(!places.shared.join("opened-app").exists());
}

/// What the tools didn't start is left as it is, and a pid handed to another
/// process since is never signalled.
#[tokio::test]
async fn a_shutdown_leaves_what_the_tools_did_not_start() {
    let dir = tempdir().unwrap();
    let places = places(&dir);
    save(dir.path(), &record(None)).unwrap();
    let appium = Fake::new(vec![]);

    let runner = shutting_down(Some("iPhone 16"));
    let sim = machine(
        dir.path(),
        &places,
        worktree(),
        &runner,
        &appium,
        &never_spawn,
    );
    assert_eq!(stop(&sim, true).await.unwrap(), Outcome::Success {
        content: "Shut down JP iPhone 17 Pro 12345678 (MINE).\nLeft Appium running: these tools \
                  didn't start it.\nLeft the Simulator app open: it was open before.\n"
            .to_owned()
    });

    save(dir.path(), &record(None)).unwrap();
    fs::create_dir_all(&places.shared).unwrap();
    fs::write(places.shared.join("appium.pid"), "4242").unwrap();
    let runner = shutting_down(None)
        .expect("ps")
        .returns_success("/usr/bin/vim\n");
    let sim = machine(
        dir.path(),
        &places,
        worktree(),
        &runner,
        &appium,
        &never_spawn,
    );
    let Outcome::Success { content } = stop(&sim, true).await.unwrap() else {
        panic!("the stop failed");
    };
    assert!(
        content.contains("Appium (pid 4242) was already gone."),
        "{content}"
    );
    assert_eq!(runner.calls().len(), 3, "nothing is killed");
}

/// A runner already on the simulator is launched as it is, without installing
/// one Xcode built.
#[test]
fn an_installed_runner_is_launched_without_installing_it_again() {
    let dir = tempdir().unwrap();
    let built = dir.path().join(
        "WebDriverAgent-abc/Build/Products/Debug-iphonesimulator/WebDriverAgentRunner-Runner.app",
    );
    fs::create_dir_all(&built).unwrap();
    let installed = MockProcessRunner::builder()
        .expect("xcrun")
        .returns_success("/path/to/container\n");
    let missing = MockProcessRunner::builder()
        .expect("xcrun")
        .returns_error("No such app");

    assert_eq!(wda(&installed, "PHONE", dir.path()), Wda::Installed);
    assert_eq!(wda(&missing, "PHONE", dir.path()), Wda::Install(built));

    let device = device::devices(LISTING).unwrap().remove(0);
    let caps = capabilities(&device, &Wda::Installed, (8200, 9200));
    assert_eq!(caps["appium:usePreinstalledWDA"], true);
    assert_eq!(caps.get("appium:prebuiltWDAPath"), None);
}

/// The newest runner Xcode built for the simulator is the one used.
#[test]
fn the_newest_simulator_runner_is_picked() {
    let dir = tempdir().unwrap();
    let runner = |build: &str| {
        dir.path().join(format!(
            "{build}/Build/Products/Debug-iphonesimulator/WebDriverAgentRunner-Runner.app"
        ))
    };
    let (old, new) = (runner("WebDriverAgent-old"), runner("WebDriverAgent-new"));
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(&new).unwrap();
    fs::create_dir_all(runner("Unrelated-abc")).unwrap();
    fs::File::open(&old)
        .unwrap()
        .set_modified(UNIX_EPOCH)
        .unwrap();

    assert_eq!(prebuilt_wda(dir.path()), Some(new));
}

#[test]
fn nothing_built_means_no_prebuilt_runner() {
    let dir = tempdir().unwrap();

    assert_eq!(prebuilt_wda(dir.path()), None);
}
