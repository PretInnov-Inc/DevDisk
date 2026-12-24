/// Folders in ~/Library that no installed app seems to own.
///
/// This is a guess by nature, so it is tuned to stay quiet: when a name can
/// plausibly belong to something installed, to a command-line tool or to
/// macOS itself, it is not listed. What is listed is never pre-selected.

use crate::mole;
use std::collections::HashSet;
use std::path::PathBuf;

pub struct OrphanCandidate {
    pub path: PathBuf,
    pub size: u64,
    pub last_modified: Option<String>,
}

pub fn find_orphans(installed_bundle_ids: &HashSet<String>, installed_names: &HashSet<String>) -> Vec<OrphanCandidate> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    // Without a list of what IS installed, everything would look orphaned.
    if installed_bundle_ids.is_empty() {
        return vec![];
    }

    let mut candidates = Vec::new();
    for dir_suffix in ["Library/Application Support", "Library/Containers", "Library/Logs"] {
        let dir = home.join(dir_suffix);
        if !dir.exists() {
            continue;
        }
        let Ok(result) = mole::run_analyze(&dir) else { continue };
        for entry in result.entries {
            if !entry.is_dir
                || is_macos_folder(&entry.name)
                || has_owner(&entry.name, installed_bundle_ids, installed_names)
                || crate::system::tool_flush::find_bin(&entry.name.to_lowercase()).is_some()
            {
                continue;
            }
            let path = PathBuf::from(&entry.path);
            let last_modified = super::utils::fmt_mtime(&path);
            candidates.push(OrphanCandidate { path, size: entry.size, last_modified });
        }
    }
    candidates
}

/// Identifier parts that say nothing about who made an app.
const GENERIC: &[&str] = &[
    "com", "org", "net", "io", "app", "apps", "dev", "co", "me", "mac", "macos", "osx", "desktop", "client",
    "helper", "github", "www", "electron", "software", "tool", "tools", "global", "browser", "update", "updater",
];

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// True if a folder called `name` plausibly belongs to an installed app.
pub fn has_owner(name: &str, ids: &HashSet<String>, app_names: &HashSet<String>) -> bool {
    let n = name.to_lowercase();
    let n_parts: Vec<&str> = n.split('.').collect();
    let n_words = words(name);
    if n_words.is_empty() {
        return true;
    }

    let by_id = ids.iter().any(|id| {
        let id = id.to_lowercase();
        if id == n || id.starts_with(&format!("{n}.")) || n.starts_with(&format!("{id}.")) {
            return true;
        }
        let parts: Vec<&str> = id.split('.').collect();
        // com.microsoft.pasteboard-xpc while com.microsoft.Word is installed:
        // a shared component of a vendor whose apps are still here
        if n_parts.len() >= 3 && parts.len() >= 3 && n_parts[..2] == parts[..2] && !GENERIC.contains(&parts[1]) {
            return true;
        }
        // "Google", "BraveSoftware", "ZoomUpdater" ← com.google.Chrome, …
        n_parts.len() == 1
            && parts.iter().any(|p| {
                !GENERIC.contains(p) && (n_words.iter().any(|w| w == p) || (p.len() >= 4 && n.starts_with(p)))
            })
    });
    by_id
        || app_names.iter().any(|a| {
            // whole words only: "Code" is in "Visual Studio Code", "Go" is not in "Google"
            let a = words(a);
            let within = |big: &[String], small: &[String]| {
                !small.is_empty() && big.windows(small.len()).any(|w| w == small)
            };
            within(&a, &n_words) || within(&n_words, &a)
        })
}

/// Folders macOS itself keeps next to those of third-party apps.
const MACOS_FOLDERS: &[&str] = &[
    "accessibilityuiserver", "addressbook", "animoji", "app store", "appanalytics", "apple", "assistant",
    "baseband", "caches", "callhistorydb", "callhistorytransactions", "categories", "clouddocs", "cloudkit",
    "controlcenter", "coresimulator", "crashreporter", "diagnosticreports", "differentialprivacy", "discrecording",
    "diskimages", "dock", "facetime", "fileprovider", "icloud", "icloudmailagent", "imovie", "intelligenceflow",
    "knowledge", "messages", "mobilesync", "music", "networkserviceproxy", "photos", "photossearch",
    "photosupgrade", "privacypreservingmeasurement", "quick look", "safari", "sestorage", "sesstorage", "siri",
    "siritts", "sirittsservice", "spotlight", "syncservices", "xcode", "mole", "devdisk",
];

/// True for anything macOS (or DevDisk's own tooling) created.
pub fn is_macos_folder(name: &str) -> bool {
    let n = name.to_lowercase();
    let is_uuid = n.len() == 36 && n.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    // system daemons store under their own name: contactsd, homeenergyd, icdd
    let is_daemon = n.len() >= 4 && n.ends_with('d') && name.chars().all(|c| c.is_ascii_lowercase());
    n.starts_with('.')
        || n.starts_with("com.apple.")
        || n.starts_with("default.store")
        || is_uuid
        || is_daemon
        || MACOS_FOLDERS.contains(&n.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[&str]) -> HashSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn data_of_installed_apps_is_recognised_however_it_is_named() {
        let ids = set(&["com.google.Chrome", "com.brave.Browser", "us.zoom.xos", "com.microsoft.Word",
                        "net.whatsapp.WhatsApp", "com.docker.docker"]);
        let names = set(&["Google Chrome", "zoom.us", "Microsoft Word", "Steam", "Visual Studio Code"]);
        for owned in ["Google", "com.google.Chrome", "com.google.Chrome.helper", "com.google", "BraveSoftware",
                      "ZoomUpdater", "zoom.us", "com.microsoft.pasteboard-xpc", "whatsapp-desktop",
                      "net.whatsapp.WhatsApp.Intents", "Docker Desktop", "Steam", "Microsoft", "Code"] {
            assert!(has_owner(owned, &ids, &names), "{owned} has an owner");
        }
        for orphan in ["Notion", "TeamViewer", "com.tinyspeck.slackmacgap", "Go", "Zo", "RustDesk",
                       "com.vendor.zoom", "Goo"] {
            assert!(!has_owner(orphan, &ids, &names), "{orphan} has no owner");
        }
    }

    #[test]
    fn macos_folders_are_never_called_leftovers() {
        for n in ["CallHistoryTransactions", "contactsd", "homeenergyd", "icdd", "default.store-wal", "Knowledge",
                  "D70EDF8B-3256-4602-A801-DF297371ABD8", "com.apple.wallpaper", ".hidden", "FileProvider"] {
            assert!(is_macos_folder(n), "{n}");
        }
        for n in ["Notion", "Discord", "RustDesk", "com.openai.chat", "obs-studio"] {
            assert!(!is_macos_folder(n), "{n}");
        }
    }

    #[test]
    fn without_an_app_list_nothing_is_an_orphan() {
        assert!(find_orphans(&HashSet::new(), &HashSet::new()).is_empty());
    }
}
