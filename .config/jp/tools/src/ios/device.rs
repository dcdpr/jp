//! The simulator `ios_sim_start` boots: one of each worktree's own, made from
//! the model and runtime of a simulator Xcode installed, so worktrees testing
//! at once never share a simulator, its `WebDriverAgent` runner, or its ports.
//!
//! A worktree's simulator is named `JP <model> iOS <version> <key>`, where the
//! key is a hash of the worktree's path, and is slimmed before its first boot.
//! A newer iOS runtime installed later gets a simulator of its own, rather than
//! the worktree's older one.

use std::{cmp::Reverse, collections::BTreeSet, fs};

use camino::Utf8Path;
use jp_process::ProcessRunner;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::checked;

/// What the name of every simulator these tools made starts with.
pub(crate) const OWN_PREFIX: &str = "JP ";

/// The first port of the ranges a worktree's runner ports are taken from:
/// `WebDriverAgent`'s and the screen stream's, 8100 and 9100 by default.
const WDA_PORTS: u16 = 8100;
const MJPEG_PORTS: u16 = 9100;

/// How many ports each range holds past its default.
const PORT_SPAN: u32 = 899;

/// The launchd jobs a simulator never starts once slimmed: background work a
/// first boot otherwise spends minutes of CPU on (photo and media analysis,
/// Siri, Spotlight, health, maps), and none of which a page in Safari needs.
///
/// The list Appium's own CI disables, from `appium/appium-workflows`'s
/// `slim-simulator` action.
const SLIMMED: &[&str] = &[
    "com.apple.apsd",
    "com.apple.cloudphotod",
    "com.apple.homed",
    "com.apple.knowledgeconstructiond",
    "com.apple.biomed",
    "com.apple.biomesyncd",
    "com.apple.nanonewscd",
    "com.apple.newsd",
    "com.apple.diagnosticextensionsd",
    "com.apple.intelligenceplatformd",
    "com.apple.intelligencetasksd",
    "com.apple.intelligenceflowd",
    "com.apple.intelligencecontextd",
    "com.apple.tipsd",
    "com.apple.GeoServices.MapsOfflineServices",
    "com.apple.assistant_service",
    "com.apple.assistant_cdmd",
    "com.apple.assistantd",
    "com.apple.icloudsubscriptionoptimizerd",
    "com.apple.icloudmailagent",
    "com.apple.mediaanalysisd.service",
    "com.apple.mediaanalysisd",
    "com.apple.photoanalysisd",
    "com.apple.photos.ImageConversionService",
    "com.apple.photos.VideoConversionService",
    "com.apple.Maps.geocorrectiond",
    "com.apple.maps.destinationd",
    "com.apple.Maps.mapssyncd",
    "com.apple.Maps.mapspushd",
    "com.apple.nanomapscd",
    "com.apple.ScreenTimeAgent",
    "com.apple.ScreenTimeSettingsAgent",
    "com.apple.contacts.postersyncd",
    "com.apple.healthrecordsd",
    "com.apple.healthd",
    "com.apple.healtheventsd",
    "com.apple.healthcontentd",
    "com.apple.healthappd",
    "com.apple.finhealthd",
    "com.apple.financed",
    "com.apple.callintelligenced",
    "com.apple.siri.context.service",
    "com.apple.siri.acousticsignature",
    "com.apple.siriactionsd",
    "com.apple.siriknowledged",
    "com.apple.siriinferenced",
    "com.apple.sirittsd",
    "com.apple.spotlightknowledged",
    "com.apple.spotlightknowledged.updater",
    "com.apple.corespotlightservice",
    "com.apple.suggestd",
    "com.apple.RemoteManagementAgent",
    "com.apple.remotemanagementd",
    "com.apple.fitnessintelligenced",
    "com.apple.chronod",
];

/// A simulator `xcrun simctl list` reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Device {
    pub udid: String,
    pub name: String,

    /// Whether it is booted, or booting: not shut down.
    pub booted: bool,

    /// The model, as `simctl create` names it.
    pub type_id: String,

    /// The runtime, as `simctl create` names it.
    pub runtime: String,
}

impl Device {
    /// Whether these tools made this simulator for a worktree.
    pub(crate) fn is_own(&self) -> bool {
        self.name.starts_with(OWN_PREFIX)
    }
}

/// The iOS simulators `listing` names, newest runtime first.
///
/// `listing` is what `xcrun simctl list devices available -j` prints.
pub(crate) fn devices(listing: &str) -> Result<Vec<Device>, String> {
    let value: Value = serde_json::from_str(listing)
        .map_err(|e| format!("`xcrun simctl list` printed something other than JSON: {e}"))?;
    let mut runtimes: Vec<(&String, &Value)> = value["devices"]
        .as_object()
        .map_or_default(|devices| devices.iter().collect());
    runtimes.retain(|(runtime, _)| runtime.contains("SimRuntime.iOS-"));
    runtimes.sort_by_key(|(runtime, _)| Reverse(version(runtime)));

    Ok(runtimes
        .iter()
        .filter_map(|(runtime, list)| Some((runtime, list.as_array()?)))
        .flat_map(|(runtime, list)| list.iter().map(move |device| (runtime, device)))
        .filter_map(|(runtime, device)| {
            Some(Device {
                udid: device["udid"].as_str()?.to_owned(),
                name: device["name"].as_str()?.to_owned(),
                booted: matches!(device["state"].as_str(), Some("Booted" | "Booting")),
                type_id: device["deviceTypeIdentifier"].as_str()?.to_owned(),
                runtime: (*runtime).clone(),
            })
        })
        .collect())
}

/// The version a runtime id names: `iOS-26-3` is `[26, 3]`, and so is the
/// device-specific `iOS-26-3-iPhone19-4`.
fn version(runtime: &str) -> Vec<u32> {
    runtime
        .rsplit("iOS-")
        .next()
        .unwrap_or_default()
        .split('-')
        .map_while(|part| part.parse().ok())
        .collect()
}

/// A runtime id as a person reads it: `iOS 26.3`.
fn runtime_label(runtime: &str) -> String {
    let version: Vec<String> = version(runtime).iter().map(ToString::to_string).collect();

    format!("iOS {}", version.join("."))
}

/// The simulator a worktree's own is made from: the one named `wanted`, or else
/// the first iPhone of the newest iOS runtime; never one of the worktrees' own.
pub(crate) fn template(devices: &[Device], wanted: Option<&str>) -> Result<Device, String> {
    let installed = || devices.iter().filter(|device| !device.is_own());
    let found = match wanted {
        Some(name) => installed().find(|device| device.name == name),
        None => installed().find(|device| device.name.starts_with("iPhone")),
    };

    found.cloned().ok_or_else(|| match wanted {
        Some(name) => format!(
            "No available simulator is named `{name}`. Available, newest runtime first: {}.",
            installed()
                .map(|device| device.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        None => "No iPhone simulator is available. Install an iOS runtime in Xcode.".to_owned(),
    })
}

/// A worktree, as the simulator tools tell one from another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Worktree {
    /// The first eight hex digits of the SHA-256 of the worktree's path.
    pub key: String,
}

impl Worktree {
    pub(crate) fn of(root: &Utf8Path) -> Self {
        let digest = Sha256::digest(root.as_str().as_bytes());
        let head = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
        let key = format!("{head:08x}");

        Self { key }
    }

    /// The name of this worktree's simulator made from `template`, which names
    /// its runtime: the same model on a newer runtime is another simulator.
    pub(crate) fn device_name(&self, template: &Device) -> String {
        format!(
            "{OWN_PREFIX}{} {} {}",
            template.name,
            runtime_label(&template.runtime),
            self.key
        )
    }

    /// The host ports this worktree's `WebDriverAgent` runner and its screen
    /// stream listen on, which a simulator shares with the Mac: past the
    /// defaults, so a runner a worktree didn't start keeps its own, and the
    /// same for a worktree every time, as Appium finds a runner by its port.
    ///
    /// Two worktrees get the same ports one time in 899.
    pub(crate) fn ports(&self) -> (u16, u16) {
        let hash = u32::from_str_radix(&self.key, 16).unwrap_or_default();
        let offset = u16::try_from(hash % PORT_SPAN + 1).unwrap_or(1);

        (WDA_PORTS + offset, MJPEG_PORTS + offset)
    }
}

/// The simulator of `worktree` made from `template`, of its model and on its
/// runtime, made when `devices` has none yet.
pub(crate) fn own(
    runner: &dyn ProcessRunner,
    devices: &[Device],
    template: &Device,
    worktree: &Worktree,
) -> Result<Device, String> {
    let name = worktree.device_name(template);
    let found = devices.iter().find(|device| {
        device.name == name
            && device.type_id == template.type_id
            && device.runtime == template.runtime
    });
    if let Some(device) = found {
        return Ok(device.clone());
    }

    let made = checked(runner, "xcrun", &[
        "simctl",
        "create",
        &name,
        &template.type_id,
        &template.runtime,
    ])?;

    Ok(Device {
        udid: made.trim().to_owned(),
        name,
        booted: false,
        type_id: template.type_id.clone(),
        runtime: template.runtime.clone(),
    })
}

/// The launchd `disabled.plist` that keeps `labels` from starting, as XML.
pub(crate) fn disabled_plist(labels: &BTreeSet<String>) -> String {
    let mut entries = String::new();
    for label in labels {
        entries.push_str("\t<key>");
        entries.push_str(label);
        entries.push_str("</key>\n\t<true/>\n");
    }

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD \
         PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist \
         version=\"1.0\">\n<dict>\n{entries}</dict>\n</plist>\n"
    )
}

/// Keep the background jobs of [`SLIMMED`] from starting on `udid`, whose data
/// is under `devices`, adding them to the labels its `disabled.plist` already
/// holds.
///
/// Takes effect at the simulator's next boot, and lasts until it is erased.
pub(crate) fn slim(
    runner: &dyn ProcessRunner,
    devices: &Utf8Path,
    udid: &str,
) -> Result<(), String> {
    let dir = devices.join(format!("{udid}/data/var/db/com.apple.xpc.launchd"));
    let path = dir.join("disabled.plist");

    let mut labels: BTreeSet<String> = SLIMMED.iter().map(|label| (*label).to_owned()).collect();
    if path.exists() {
        let json = checked(runner, "plutil", &[
            "-convert",
            "json",
            "-o",
            "-",
            path.as_str(),
        ])?;
        let existing: Value = serde_json::from_str(&json)
            .map_err(|e| format!("`plutil` printed something other than JSON for {path}: {e}"))?;
        if let Some(existing) = existing.as_object() {
            labels.extend(
                existing
                    .iter()
                    .filter(|(_, disabled)| disabled.as_bool() == Some(true))
                    .map(|(label, _)| label.clone()),
            );
        }
    }

    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {dir}: {e}"))?;
    fs::write(&path, disabled_plist(&labels)).map_err(|e| format!("Failed to write {path}: {e}"))
}

#[cfg(test)]
#[path = "device_tests.rs"]
mod tests;
