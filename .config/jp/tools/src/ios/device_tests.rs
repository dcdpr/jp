use camino_tempfile::tempdir;
use jp_process::MockProcessRunner;
use pretty_assertions::assert_eq;

use super::*;

const PRO: &str = "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro";
const NEW: &str = "com.apple.CoreSimulator.SimRuntime.iOS-26-3";

/// Two runtimes, the newer listed first by `simctl` only by chance: the order
/// of a JSON object says nothing.
/// One worktree's own simulator is among them, booted.
const LISTING: &str = r#"{"devices": {
  "com.apple.CoreSimulator.SimRuntime.iOS-18-6": [
    {"udid": "OLD-PHONE", "name": "iPhone 16", "state": "Shutdown",
     "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-16"}
  ],
  "com.apple.CoreSimulator.SimRuntime.iOS-26-3": [
    {"udid": "OWN", "name": "JP iPhone 17 Pro 0badf00d", "state": "Booted",
     "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"},
    {"udid": "NEW-PAD", "name": "iPad Pro 13-inch", "state": "Shutdown",
     "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13"},
    {"udid": "NEW-PHONE", "name": "iPhone 17 Pro", "state": "Shutdown",
     "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"}
  ],
  "com.apple.CoreSimulator.SimRuntime.watchOS-26-0": [
    {"udid": "WATCH", "name": "Apple Watch", "state": "Booted",
     "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.Watch"}
  ]
}}"#;

fn listed() -> Vec<Device> {
    devices(LISTING).unwrap()
}

fn phone() -> Device {
    Device {
        udid: "NEW-PHONE".to_owned(),
        name: "iPhone 17 Pro".to_owned(),
        booted: false,
        type_id: PRO.to_owned(),
        runtime: NEW.to_owned(),
    }
}

#[test]
fn the_listing_holds_ios_simulators_newest_runtime_first() {
    let names: Vec<String> = listed().into_iter().map(|device| device.name).collect();

    assert_eq!(names, [
        "JP iPhone 17 Pro 0badf00d",
        "iPad Pro 13-inch",
        "iPhone 17 Pro",
        "iPhone 16",
    ]);
}

/// Without a name, the newest iPhone, though an older one is booted: a booted
/// simulator may be another worktree's, or someone's own.
#[test]
fn without_a_name_the_newest_iphone_is_the_template_booted_or_not() {
    let listing = LISTING.replace(
        r#""OLD-PHONE", "name": "iPhone 16", "state": "Shutdown""#,
        r#""OLD-PHONE", "name": "iPhone 16", "state": "Booted""#,
    );

    assert_eq!(template(&devices(&listing).unwrap(), None), Ok(phone()));
}

#[test]
fn a_named_template_is_picked_by_its_exact_name() {
    assert_eq!(template(&listed(), Some("iPhone 17 Pro")), Ok(phone()));
    assert_eq!(
        template(&listed(), Some("JP iPhone 17 Pro 0badf00d")),
        Err(
            "No available simulator is named `JP iPhone 17 Pro 0badf00d`. Available, newest \
             runtime first: iPad Pro 13-inch, iPhone 17 Pro, iPhone 16."
                .to_owned()
        )
    );
}

/// Every worktree has a key of its own, the same each time, and ports past the
/// defaults that follow from it.
#[test]
fn a_worktree_has_a_stable_key_and_ports_of_its_own() {
    let one = Worktree::of(Utf8Path::new("/work/jp"));
    let other = Worktree::of(Utf8Path::new("/work/jp-review"));

    assert_eq!(one, Worktree::of(Utf8Path::new("/work/jp")));
    assert_eq!(one.key.len(), 8);
    assert_ne!(one.key, other.key);
    assert_eq!(
        one.device_name(&phone()),
        format!("JP iPhone 17 Pro {}", one.key)
    );

    let (wda, mjpeg) = one.ports();
    assert!((8101..=8999).contains(&wda), "{wda}");
    assert_eq!(mjpeg, wda + 1000);
    assert_ne!(one.ports(), other.ports());
}

#[test]
fn a_worktree_without_a_simulator_gets_one_made_from_the_template() {
    let worktree = Worktree {
        key: "12345678".to_owned(),
    };
    let runner = MockProcessRunner::builder()
        .expect("xcrun")
        .args(&["simctl", "create", "JP iPhone 17 Pro 12345678", PRO, NEW])
        .returns_success("MADE\n");

    assert_eq!(
        own(&runner, &listed(), &phone(), &worktree),
        Ok(Device {
            udid: "MADE".to_owned(),
            name: "JP iPhone 17 Pro 12345678".to_owned(),
            booted: false,
            type_id: PRO.to_owned(),
            runtime: NEW.to_owned(),
        })
    );
}

#[test]
fn a_worktree_with_a_simulator_keeps_it() {
    let worktree = Worktree {
        key: "0badf00d".to_owned(),
    };

    let device = own(
        &MockProcessRunner::never_called(),
        &listed(),
        &phone(),
        &worktree,
    )
    .unwrap();

    assert_eq!((device.udid.as_str(), device.booted), ("OWN", true));
}

#[test]
fn the_disabled_plist_lists_every_label_once_in_order() {
    let labels = ["com.apple.b", "com.apple.a"]
        .into_iter()
        .map(str::to_owned)
        .collect();

    assert_eq!(
        disabled_plist(&labels),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD \
         PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist \
         version=\"1.0\">\n<dict>\n\t<key>com.apple.a</key>\n\t<true/>\n\t<key>com.apple.b</key>\n\t<true/>\n</dict>\n</plist>\n"
    );
}

#[test]
fn slimming_adds_to_the_labels_already_disabled() {
    let dir = tempdir().unwrap();
    let launchd = dir.path().join("PHONE/data/var/db/com.apple.xpc.launchd");
    fs::create_dir_all(&launchd).unwrap();
    let plist = launchd.join("disabled.plist");
    fs::write(&plist, "").unwrap();
    let runner = MockProcessRunner::builder()
        .expect("plutil")
        .returns_success(r#"{"com.example.kept": true, "com.example.enabled": false}"#);

    slim(&runner, dir.path(), "PHONE").unwrap();

    let written = fs::read_to_string(&plist).unwrap();
    assert!(written.contains("<key>com.example.kept</key>"), "{written}");
    assert!(!written.contains("com.example.enabled"), "{written}");
    assert!(
        written.contains("<key>com.apple.photoanalysisd</key>"),
        "{written}"
    );
}
