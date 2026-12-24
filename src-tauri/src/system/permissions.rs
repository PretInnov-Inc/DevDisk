/// Which app may use what: camera, microphone, your files, the whole disk.
///
/// macOS keeps the decisions in two protected databases. Reading them takes
/// Full Disk Access; without it DevDisk still shows what each app says it
/// wants. No app can grant a permission: only the switch in System Settings
/// does. What an app may do is reset one, after which macOS asks again.

use crate::proc::run_with_timeout;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// (service, plain name, pane in System Settings, Info.plist key asking for it)
const SERVICES: &[(&str, &str, &str, &str)] = &[
    ("SystemPolicyAllFiles", "Full Disk Access", "Privacy_AllFiles", ""),
    ("Accessibility", "Control this Mac", "Privacy_Accessibility", ""),
    ("ScreenCapture", "Record the screen", "Privacy_ScreenCapture", "NSScreenCaptureUsageDescription"),
    ("ListenEvent", "Watch the keyboard", "Privacy_ListenEvent", ""),
    ("PostEvent", "Send keystrokes", "Privacy_Accessibility", ""),
    ("SystemPolicyAppBundles", "Change other apps", "Privacy_AppBundles", ""),
    ("SystemPolicyAppData", "Data of other apps", "Privacy_FilesAndFolders", "NSAppDataUsageDescription"),
    ("DeveloperTool", "Run unchecked software", "Privacy_DevTools", ""),
    ("SystemPolicySysAdminFiles", "Administer this Mac", "Privacy_FilesAndFolders", "NSSystemAdministrationUsageDescription"),
    ("Camera", "Camera", "Privacy_Camera", "NSCameraUsageDescription"),
    ("Microphone", "Microphone", "Privacy_Microphone", "NSMicrophoneUsageDescription"),
    ("AudioCapture", "Record sound of other apps", "Privacy_ScreenCapture", "NSAudioCaptureUsageDescription"),
    ("SystemPolicyDesktopFolder", "Desktop folder", "Privacy_FilesAndFolders", "NSDesktopFolderUsageDescription"),
    ("SystemPolicyDocumentsFolder", "Documents folder", "Privacy_FilesAndFolders", "NSDocumentsFolderUsageDescription"),
    ("SystemPolicyDownloadsFolder", "Downloads folder", "Privacy_FilesAndFolders", "NSDownloadsFolderUsageDescription"),
    ("SystemPolicyRemovableVolumes", "External drives", "Privacy_FilesAndFolders", "NSRemovableVolumesUsageDescription"),
    ("SystemPolicyNetworkVolumes", "Network drives", "Privacy_FilesAndFolders", "NSNetworkVolumesUsageDescription"),
    ("AppleEvents", "Control other apps", "Privacy_Automation", "NSAppleEventsUsageDescription"),
    ("AddressBook", "Contacts", "Privacy_Contacts", "NSContactsUsageDescription"),
    ("Calendar", "Calendars", "Privacy_Calendars", "NSCalendarsUsageDescription"),
    ("Reminders", "Reminders", "Privacy_Reminders", "NSRemindersUsageDescription"),
    ("Photos", "Photos", "Privacy_Photos", "NSPhotoLibraryUsageDescription"),
    ("MediaLibrary", "Apple Music", "Privacy_Media", "NSAppleMusicUsageDescription"),
    ("SpeechRecognition", "Speech recognition", "Privacy_SpeechRecognition", "NSSpeechRecognitionUsageDescription"),
    ("BluetoothAlways", "Bluetooth", "Privacy_Bluetooth", "NSBluetoothAlwaysUsageDescription"),
    ("Willow", "Home data", "Privacy_HomeKit", "NSHomeKitUsageDescription"),
    ("UserTracking", "Track across apps", "Privacy_Tracking", "NSUserTrackingUsageDescription"),
    ("Motion", "Motion and fitness", "Privacy_Motion", "NSMotionUsageDescription"),
];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Permission {
    pub service: String,
    pub label: String,
    /// allowed · denied · limited · asks ("wants it; no decision visible")
    pub state: String,
    /// The app's own explanation, from its Info.plist.
    pub why: Option<String>,
    pub can_reset: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppPermissions {
    pub name: String,
    pub bundle_id: String,
    pub path: Option<String>,
    pub permissions: Vec<Permission>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PermissionList {
    pub apps: Vec<AppPermissions>,
    /// Could the decisions for the whole system / this user be read?
    pub system_read: bool,
    pub user_read: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Decision {
    service: String,
    client: String,
    is_path: bool,
    state: &'static str,
}

const QUERY: &str = "SELECT service, client, client_type, auth_value FROM access WHERE service LIKE 'kTCCService%'";

fn parse_rows(json: &str) -> Option<Vec<Decision>> {
    let text = if json.trim().is_empty() { "[]" } else { json };
    let rows: Vec<serde_json::Value> = serde_json::from_str(text).ok()?;
    Some(
        rows.iter()
            .filter_map(|r| {
                Some(Decision {
                    service: r["service"].as_str()?.strip_prefix("kTCCService")?.to_string(),
                    client: r["client"].as_str()?.to_string(),
                    is_path: r["client_type"].as_i64()? == 1,
                    state: match r["auth_value"].as_i64()? {
                        0 => "denied",
                        2 => "allowed",
                        3 => "limited",
                        _ => return None,
                    },
                })
            })
            .collect(),
    )
}

/// None = macOS does not let us read it.
fn read_db(db: &Path) -> Option<Vec<Decision>> {
    let mut cmd = Command::new("/usr/bin/sqlite3");
    cmd.args(["-readonly", "-json"]).arg(db).arg(QUERY);
    let out = run_with_timeout(cmd, Duration::from_secs(10)).ok()?;
    if !out.success() {
        return None;
    }
    parse_rows(&out.stdout)
}

/// The user's database moved into a protected container in recent versions.
fn user_db(home: &Path) -> Vec<PathBuf> {
    let tail = "Library/Application Support/com.apple.TCC/TCC.db";
    let mut out = vec![home.join(tail)];
    if let Ok(rd) = std::fs::read_dir("/private/var/containers/Data/ProtectedSystem") {
        out.extend(rd.flatten().map(|e| e.path().join("Data").join(tail)).filter(|p| p.exists()));
    }
    if out.len() == 1 && !out[0].exists() {
        // the folder cannot be listed, but macOS's own process has the file open
        let mut cmd = Command::new("/usr/sbin/lsof");
        cmd.args(["-w", "-Fn", "-a", "-c", "tccd", "-u", &unsafe { libc::getuid() }.to_string()]);
        let text = run_with_timeout(cmd, Duration::from_secs(8)).map(|o| o.stdout).unwrap_or_default();
        out.extend(text.lines().filter_map(|l| l.strip_prefix('n')).filter(|p| p.ends_with("/TCC.db")).map(PathBuf::from));
    }
    out
}

pub fn list() -> Result<PermissionList> {
    let home = crate::actions::guard::canonical_home().context("cannot determine the home folder")?;
    let system = read_db(Path::new("/Library/Application Support/com.apple.TCC/TCC.db"));
    let user = user_db(&home).iter().find_map(|p| read_db(p));
    let (system_read, user_read) = (system.is_some(), user.is_some());
    let mut decisions = system.unwrap_or_default();
    decisions.extend(user.unwrap_or_default());

    let mut installed = crate::uninstall::apps::installed(&home);
    installed.extend(crate::uninstall::apps::elsewhere(&installed));
    let mut apps: BTreeMap<String, AppPermissions> = BTreeMap::new();
    for a in &installed {
        if a.bundle_id.is_empty() {
            continue;
        }
        let entry = apps.entry(a.main_id()).or_insert_with(|| AppPermissions {
            name: a.name.clone(),
            bundle_id: a.bundle_id.clone(),
            path: Some(a.path.to_string_lossy().into()),
            permissions: declared(&a.path),
        });
        if entry.path.is_none() {
            entry.path = Some(a.path.to_string_lossy().into());
        }
    }
    apply(&mut apps, &decisions);
    let mut apps: Vec<AppPermissions> = apps.into_values().filter(|a| !a.permissions.is_empty()).collect();
    for a in &mut apps {
        a.permissions.sort_by_key(|p| SERVICES.iter().position(|s| s.0 == p.service).unwrap_or(usize::MAX));
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    Ok(PermissionList { apps, system_read, user_read })
}

/// What an app's Info.plist says it will ask for.
fn declared(app: &Path) -> Vec<Permission> {
    let Ok(v) = plist::Value::from_file(app.join("Contents/Info.plist")) else { return vec![] };
    let Some(d) = v.as_dictionary() else { return vec![] };
    let apples = d.get("CFBundleIdentifier").and_then(|i| i.as_string()).unwrap_or("").to_lowercase().starts_with("com.apple.");
    SERVICES
        .iter()
        .filter(|s| !s.3.is_empty())
        .filter_map(|(service, label, _, key)| {
            let why = d.get(key)?.as_string()?.trim().to_string();
            Some(Permission { service: service.to_string(), label: label.to_string(), state: "asks".into(), why: Some(why).filter(|w| !w.is_empty()), can_reset: !apples })
        })
        .collect()
}

fn apply(apps: &mut BTreeMap<String, AppPermissions>, decisions: &[Decision]) {
    for d in decisions {
        if d.client.to_lowercase().starts_with("com.apple.") || d.client.starts_with("/System/") || d.client.starts_with("/usr/") {
            continue;
        }
        let key = d.client.to_lowercase();
        let entry = apps.entry(key).or_insert_with(|| AppPermissions {
            name: if d.is_path { Path::new(&d.client).file_name().unwrap_or_default().to_string_lossy().into() } else { d.client.clone() },
            bundle_id: if d.is_path { String::new() } else { d.client.clone() },
            path: d.is_path.then(|| d.client.clone()),
            permissions: vec![],
        });
        match entry.permissions.iter_mut().find(|p| p.service == d.service) {
            Some(p) => p.state = d.state.into(),
            None => entry.permissions.push(Permission {
                service: d.service.clone(),
                label: SERVICES.iter().find(|s| s.0 == d.service).map(|s| s.1.to_string()).unwrap_or_else(|| d.service.clone()),
                state: d.state.into(),
                why: None,
                // macOS resets by app identifier only
                can_reset: !d.is_path,
            }),
        }
    }
}

/// Forget macOS's decision, so the app has to ask again.
pub fn reset(service: &str, bundle_id: &str) -> Result<()> {
    if !service.chars().all(|c| c.is_ascii_alphanumeric()) || service.is_empty() || service == "All" {
        bail!("unknown permission");
    }
    if !crate::uninstall::apps::plausible_id(bundle_id) || bundle_id.to_lowercase().starts_with("com.apple.") {
        bail!("this permission can only be changed in System Settings");
    }
    let mut cmd = Command::new("/usr/bin/tccutil");
    cmd.args(["reset", service, bundle_id]);
    let out = run_with_timeout(cmd, Duration::from_secs(20))?;
    if !out.success() {
        bail!("macOS refused: {}", out.combined().trim());
    }
    Ok(())
}

/// Open the pane of System Settings for one permission, or a named one.
pub fn open_pane(what: &str) -> Result<()> {
    let url = match what {
        "login-items" => "x-apple.systempreferences:com.apple.LoginItems-Settings.extension".to_string(),
        _ => {
            let pane = SERVICES.iter().find(|s| s.0 == what).map(|s| s.2).context("unknown settings pane")?;
            format!("x-apple.systempreferences:com.apple.preference.security?{pane}")
        }
    };
    let mut cmd = Command::new("/usr/bin/open");
    cmd.arg(url);
    run_with_timeout(cmd, Duration::from_secs(15)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decisions_are_merged_with_what_apps_ask_for() {
        let rows = r#"[{"service":"kTCCServiceCamera","client":"com.V.App","client_type":0,"auth_value":2},
            {"service":"kTCCServiceSystemPolicyAllFiles","client":"/usr/local/bin/tool","client_type":1,"auth_value":0},
            {"service":"kTCCServiceCamera","client":"com.apple.FaceTime","client_type":0,"auth_value":2}]"#;
        let d = parse_rows(rows).unwrap();
        assert_eq!(d.len(), 3);
        let camera = Permission { service: "Camera".into(), label: "Camera".into(), state: "asks".into(), why: Some("calls".into()), can_reset: true };
        let mut apps: BTreeMap<_, _> = [("com.v.app".to_string(), AppPermissions { name: "App".into(), bundle_id: "com.v.App".into(), path: None, permissions: vec![camera] })].into();
        apply(&mut apps, &d);
        assert_eq!(apps.len(), 1, "Apple's own and system tools are left out");
        let p = &apps["com.v.app"].permissions[0];
        assert_eq!((p.state.as_str(), p.why.as_deref()), ("allowed", Some("calls")));
        assert!(parse_rows("").unwrap().is_empty() && parse_rows("Error: x").is_none());
    }

    #[test]
    fn only_one_permission_of_one_app_can_be_reset() {
        for (s, b) in [("All", "com.v.app"), ("", "com.v.app"), ("Camera", ""), ("Camera", "com.apple.FaceTime"), ("Camera; ls", "com.v.app"), ("Camera", "-x")] {
            assert!(reset(s, b).is_err(), "{s} {b}");
        }
        assert!(open_pane("javascript:x").is_err());
    }

    #[test]
    fn this_macs_apps_are_listed_even_without_full_disk_access() {
        let l = list().unwrap();
        assert!(l.apps.iter().all(|a| !a.permissions.is_empty()));
        if std::env::var("DEVDISK_SHOW").is_ok() {
            println!("system={} user={}", l.system_read, l.user_read);
            for a in l.apps {
                println!("{:<28} {:?}", a.name, a.permissions.iter().map(|p| format!("{}={}", p.label, p.state)).collect::<Vec<_>>());
            }
        }
    }
}
