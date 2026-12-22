//! Per-worktree simulator management for `ios_sim_start`.
//!
//! Each worktree gets its own simulator named `JP <model> iOS <version> <key>`,
//! where `<key>` is a hash of the worktree root path.
//! Isolating simulators and `WebDriverAgent` ports per worktree lets multiple
//! worktrees test concurrently.
//! Simulators are slimmed before their first boot, and upgrading to a newer iOS
//! runtime creates a separate simulator.

use std::{cmp::Reverse, collections::BTreeSet, fs};

use camino::Utf8Path;
use jp_process::ProcessRunner;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::run_checked;

/// Name prefix for simulators created and managed by these tools.
pub(crate) const MANAGED_PREFIX: &str = "JP ";

/// Base ports for `WebDriverAgent` (default 8100) and its MJPEG stream (default
/// 9100).
/// Per-worktree offsets are added to these bases.
const WDA_PORT_BASE: u16 = 8100;
const MJPEG_PORT_BASE: u16 = 9100;

/// Number of ports available above each base port.
const PORT_SPAN: u32 = 899;

/// Launchd services disabled on managed simulators before first boot.
///
/// Skipping background indexing and Apple services (Photos, Siri, Spotlight,
/// Health, Maps) avoids minutes of CPU contention on cold boot.
/// Matches the list used by `appium/appium-workflows`'s `slim-simulator`
/// action.
const DISABLED_LAUNCHD_JOBS: &[&str] = &[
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

/// An iOS simulator reported by `xcrun simctl list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Device {
    pub udid: String,
    pub name: String,

    /// `true` when the simulator state is `Booted` or `Booting`.
    pub booted: bool,

    /// Device type identifier accepted by `simctl create`.
    pub type_id: String,

    /// Runtime identifier accepted by `simctl create`.
    pub runtime: String,
}

impl Device {
    /// Returns `true` if this simulator was created by these tools.
    pub(crate) fn is_managed(&self) -> bool {
        self.name.starts_with(MANAGED_PREFIX)
    }
}

/// Parses `xcrun simctl list devices available -j` output into iOS simulators,
/// ordered from newest runtime to oldest.
pub(crate) fn parse_devices(listing: &str) -> Result<Vec<Device>, String> {
    let value: Value = serde_json::from_str(listing)
        .map_err(|e| format!("`xcrun simctl list` returned non-JSON output: {e}"))?;
    let mut runtimes: Vec<(&String, &Value)> = value["devices"]
        .as_object()
        .map_or_default(|devices| devices.iter().collect());
    runtimes.retain(|(runtime, _)| runtime.contains("SimRuntime.iOS-"));
    runtimes.sort_by_key(|(runtime, _)| Reverse(parse_runtime_version(runtime)));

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

/// Extracts the numeric iOS version components from a runtime identifier.
///
/// For example, both `iOS-26-3` and `iOS-26-3-iPhone19-4` parse as `[26, 3]`.
fn parse_runtime_version(runtime: &str) -> Vec<u32> {
    runtime
        .rsplit("iOS-")
        .next()
        .unwrap_or_default()
        .split('-')
        .map_while(|part| part.parse().ok())
        .collect()
}

/// Formats a runtime identifier as a human-readable label such as `iOS 26.3`.
fn format_runtime_version(runtime: &str) -> String {
    let version: Vec<String> = parse_runtime_version(runtime)
        .iter()
        .map(ToString::to_string)
        .collect();

    format!("iOS {}", version.join("."))
}

/// Selects the Xcode-installed simulator to use as a template.
///
/// Matches `requested` by exact name, or picks the first iPhone on the newest
/// iOS runtime when `requested` is `None`.
/// Managed simulators are excluded.
pub(crate) fn select_template(
    devices: &[Device],
    requested: Option<&str>,
) -> Result<Device, String> {
    let installed = || devices.iter().filter(|device| !device.is_managed());
    let found = match requested {
        Some(name) => installed().find(|device| device.name == name),
        None => installed().find(|device| device.name.starts_with("iPhone")),
    };

    found.cloned().ok_or_else(|| match requested {
        Some(name) => format!(
            "No available simulator is named `{name}`. Available (newest runtime first): {}.",
            installed()
                .map(|device| device.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        None => "No iPhone simulator is available. Install an iOS runtime in Xcode.".to_owned(),
    })
}

/// Stable identifier derived from a worktree root path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Worktree {
    /// First 8 lowercase hex digits of the SHA-256 digest of the worktree path.
    pub key: String,
}

impl Worktree {
    pub(crate) fn from_root(root: &Utf8Path) -> Self {
        let digest = Sha256::digest(root.as_str().as_bytes());
        let head = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
        let key = format!("{head:08x}");

        Self { key }
    }

    /// Builds the managed simulator name for `template`.
    ///
    /// Includes the runtime version so the same model on a newer runtime gets a
    /// distinct simulator.
    pub(crate) fn device_name(&self, template: &Device) -> String {
        format!(
            "{MANAGED_PREFIX}{} {} {}",
            template.name,
            format_runtime_version(&template.runtime),
            self.key
        )
    }

    /// Computes deterministic `(wda_local_port, mjpeg_server_port)` host ports
    /// for this worktree.
    ///
    /// Offsets start at +1 above the defaults so default ports remain free for
    /// unmanaged simulators.
    /// Collisions between two worktrees occur with 1 in 899 probability.
    pub(crate) fn ports(&self) -> (u16, u16) {
        let hash = u32::from_str_radix(&self.key, 16).unwrap_or_default();
        let offset = u16::try_from(hash % PORT_SPAN + 1).unwrap_or(1);

        (WDA_PORT_BASE + offset, MJPEG_PORT_BASE + offset)
    }
}

/// Returns the existing managed simulator for `worktree` and `template`, or
/// creates one.
pub(crate) fn ensure_device(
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

    let made = run_checked(runner, "xcrun", &[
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

/// Renders a launchd `disabled.plist` XML document disabling every label in
/// `labels`.
pub(crate) fn render_disabled_plist(labels: &BTreeSet<String>) -> String {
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

/// Disables the background jobs in [`DISABLED_LAUNCHD_JOBS`] on simulator
/// `udid`, preserving any labels already disabled in its `disabled.plist`.
///
/// Takes effect on the next boot and persists until the simulator is erased.
pub(crate) fn slim_device(
    runner: &dyn ProcessRunner,
    devices_dir: &Utf8Path,
    udid: &str,
) -> Result<(), String> {
    let dir = devices_dir.join(format!("{udid}/data/var/db/com.apple.xpc.launchd"));
    let path = dir.join("disabled.plist");

    let mut labels: BTreeSet<String> = DISABLED_LAUNCHD_JOBS
        .iter()
        .map(|label| (*label).to_owned())
        .collect();
    if path.exists() {
        let json = run_checked(runner, "plutil", &[
            "-convert",
            "json",
            "-o",
            "-",
            path.as_str(),
        ])?;
        let existing: Value = serde_json::from_str(&json)
            .map_err(|e| format!("`plutil` returned non-JSON output for {path}: {e}"))?;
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
    fs::write(&path, render_disabled_plist(&labels))
        .map_err(|e| format!("Failed to write {path}: {e}"))
}

#[cfg(test)]
#[path = "device_tests.rs"]
mod tests;
