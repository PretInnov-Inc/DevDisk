/// User-space junk scanner — Downloads, browser caches, Mail attachments, Trash.
/// Maps to "User" category in requirement §1 + §3 (Disk Clean App features).

use anyhow::Result;
use std::path::Path;
use walkdir::WalkDir;
use chrono::{DateTime, Local};
use crate::types::{CleanableEntry, LargeFileEntry, UserScanResult};
use super::utils::{allocated_size, entry, entry_with_caution, file_type_from_ext};

fn scan_downloads(home: &Path) -> Vec<LargeFileEntry> {
    let downloads = home.join("Downloads");
    if !downloads.exists() {
        return vec![];
    }

    let mut files: Vec<LargeFileEntry> = WalkDir::new(&downloads)
        .max_depth(4)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            // on-disk size: an iCloud placeholder occupies nothing and is skipped
            let size = allocated_size(&meta);
            if size < 512_000 {
                return None; // skip < 512 KB
            }
            let path = e.path().to_string_lossy().to_string();
            let name = e.file_name().to_string_lossy().to_string();
            let ext = Path::new(&name)
                .extension()
                .map(|s| s.to_string_lossy().to_lowercase().to_string())
                .unwrap_or_default();
            let last_modified = meta
                .modified()
                .ok()
                .map(|t| -> String { let dt: DateTime<Local> = t.into(); dt.format("%Y-%m-%d").to_string() });
            let last_accessed = meta
                .accessed()
                .ok()
                .map(|t| -> String { let dt: DateTime<Local> = t.into(); dt.format("%Y-%m-%d").to_string() });
            Some(LargeFileEntry {
                path,
                name,
                size,
                file_type: file_type_from_ext(&ext).to_string(),
                last_modified,
                last_accessed,
                caution: None,
            })
        })
        .collect();

    files.sort_by(|a, b| b.size.cmp(&a.size));
    files.truncate(300);
    files
}

/// Every location offered as "browser cache", relative to $HOME.
///
/// CACHES ONLY. ~/Library/Safari/LocalStorage, ~/Library/WebKit/<browser> and
/// a browser's Application Support profile are website DATA (logins, saved
/// state of web apps, history) and must never appear in this table.
const BROWSER_CACHES: &[(&str, &str)] = &[
    ("Library/Caches/Google/Chrome", "Google Chrome page cache"),
    ("Library/Caches/BraveSoftware/Brave-Browser", "Brave page cache"),
    ("Library/Caches/com.google.Chrome", "Google Chrome Cache"),
    ("Library/Caches/com.google.Chrome.beta", "Chrome Beta Cache"),
    ("Library/Caches/com.google.Chrome.canary", "Chrome Canary Cache"),
    ("Library/Caches/com.brave.Browser", "Brave Browser Cache"),
    ("Library/Caches/com.microsoft.edgemac", "Microsoft Edge Cache"),
    ("Library/Caches/com.operasoftware.Opera", "Opera Cache"),
    ("Library/Caches/com.vivaldi.Vivaldi", "Vivaldi Cache"),
    ("Library/Caches/com.codeium.codeium-browser", "Codeium Browser Cache"),
    ("Library/Caches/org.mozilla.firefox", "Firefox Cache"),
    ("Library/Caches/Firefox", "Firefox Cache"),
    ("Library/Caches/com.apple.Safari", "Safari Cache"),
    ("Library/Caches/com.apple.WebKit.WebContent", "Safari WebContent Cache"),
];

/// Is this folder in ~/Library/Caches one of the browsers above?
pub fn is_browser_cache(name: &str) -> bool {
    BROWSER_CACHES.iter().any(|(rel, _)| rel.rsplit('/').next() == Some(name)) || name == "Google" || name == "BraveSoftware"
}

fn scan_browser_caches(home: &Path) -> Vec<CleanableEntry> {
    BROWSER_CACHES
        .iter()
        .filter_map(|(rel, label)| entry(&home.join(rel), label))
        .collect()
}

/// Installer file extensions — mirrors mole's `mo installer` feature.
const INSTALLER_EXTS: &[&str] = &["dmg", "pkg", "iso", "xip", "mpkg"];

/// Find installer files in Downloads + Desktop (top 3 levels).
fn scan_installers(home: &Path) -> Vec<LargeFileEntry> {
    let mut files: Vec<LargeFileEntry> = Vec::new();

    for dir in [home.join("Downloads"), home.join("Desktop")] {
        if !dir.exists() {
            continue;
        }
        for e in WalkDir::new(&dir)
            .max_depth(3)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
        {
            let name = e.file_name().to_string_lossy().to_string();
            let ext = Path::new(&name)
                .extension()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !INSTALLER_EXTS.contains(&ext.as_str()) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            let last_modified = meta.modified().ok().map(|t| -> String {
                let dt: DateTime<Local> = t.into();
                dt.format("%Y-%m-%d").to_string()
            });
            files.push(LargeFileEntry {
                path: e.path().to_string_lossy().to_string(),
                name,
                size: allocated_size(&meta),
                file_type: "archive".to_string(),
                last_modified,
                last_accessed: None,
                caution: None,
            });
        }
    }

    files.sort_by(|a, b| b.size.cmp(&a.size));
    files
}

pub fn scan() -> Result<UserScanResult> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("No home dir"))?;

    crate::scan_ctl::phase("Downloads and installers");
    let installers = scan_installers(&home);
    let installer_paths: std::collections::HashSet<&str> =
        installers.iter().map(|f| f.path.as_str()).collect();

    // Downloads list excludes installers — they get their own section
    let downloads: Vec<LargeFileEntry> = scan_downloads(&home)
        .into_iter()
        .filter(|f| !installer_paths.contains(f.path.as_str()))
        .collect();
    crate::scan_ctl::check()?;
    crate::scan_ctl::phase("Browser caches");
    let mut browser_caches = scan_browser_caches(&home);
    let busy = super::in_use::snapshot();
    super::utils::mark_in_use(&mut browser_caches, &busy);
    // these two are filed under the maker's name, not the app's identifier
    for (folder, id) in [("/Google/Chrome", "com.google.Chrome"), ("/Brave-Browser", "com.brave.Browser")] {
        if let Some(app) = busy.app_owning(id) {
            for e in browser_caches.iter_mut().filter(|e| e.path.ends_with(folder)) {
                e.in_use.get_or_insert(format!("{app} is open"));
            }
        }
    }
    crate::scan_ctl::check()?;
    crate::scan_ctl::phase("Mail and photo caches");

    // Mail download attachments
    let mut mail_downloads = Vec::new();
    const MAIL_CAUTION: &str = "Attachments you opened from Mail. They can only be fetched again while the original message is still on the mail server.";
    for rel in [
        "Library/Mail Downloads",
        "Library/Containers/com.apple.mail/Data/Library/Mail Downloads",
    ] {
        mail_downloads.extend(entry_with_caution(&home.join(rel), "Mail Downloads", MAIL_CAUTION));
    }
    mail_downloads.extend(entry(
        &home.join("Library/Containers/com.apple.mail/Data/Library/Logs"),
        "Mail Logs",
    ));

    super::utils::mark_in_use(&mut mail_downloads, &busy);
    if let Some(app) = busy.app_owning("com.apple.mail") {
        for e in &mut mail_downloads {
            e.in_use.get_or_insert(format!("{app} is open"));
        }
    }

    // iOS Photo conversion cache
    let mut ios_photo_cache = Vec::new();
    for (rel, label) in [
        (
            "Library/Caches/com.apple.Photos.ImageConversionService",
            "Photos Conversion Cache",
        ),
        (
            "Library/Caches/com.apple.photostream-agent",
            "PhotoStream Cache",
        ),
        (
            "Library/Caches/com.apple.iCloudPhotoLibrary",
            "iCloud Photo Cache",
        ),
    ] {
        if let Some(e) = entry(&home.join(rel), label) {
            ios_photo_cache.push(e);
        }
    }

    // The Trash of every drive (display only — it has its own button)
    let trash_size: u64 = crate::system::trash_size_bytes();

    let total = downloads.iter().map(|f| f.size).sum::<u64>()
        + installers.iter().map(|f| f.size).sum::<u64>()
        + browser_caches.iter().map(|e| e.size).sum::<u64>()
        + mail_downloads.iter().map(|e| e.size).sum::<u64>()
        + ios_photo_cache.iter().map(|e| e.size).sum::<u64>()
        + trash_size;

    Ok(UserScanResult {
        downloads,
        installers,
        browser_caches,
        mail_downloads,
        ios_photo_cache,
        trash_size,
        total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Website data is not cache. Regression guard for a listing that used to
    /// offer (and pre-select) Safari's LocalStorage and WebKit stores.
    #[test]
    fn browser_caches_only_ever_point_into_caches_folders() {
        let home = std::path::PathBuf::from("/Users/nobody-for-test");
        // the function only reports entries that exist, so check the real home
        let real = dirs::home_dir().unwrap();
        for e in scan_browser_caches(&real) {
            assert!(
                e.path.contains("/Library/Caches/"),
                "non-cache path offered as browser cache: {}",
                e.path
            );
            assert!(!e.path.contains("/Library/Safari/"));
            assert!(!e.path.contains("/Library/WebKit/"));
        }
        assert!(scan_browser_caches(&home).is_empty());
    }

    /// Checks the table itself, so it holds on any Mac — whatever happens to
    /// be installed on the one running the tests.
    #[test]
    fn the_browser_cache_table_lists_caches_only() {
        let home = Path::new("/Users/alice");
        for (rel, label) in BROWSER_CACHES {
            assert!(rel.starts_with("Library/Caches/"), "{label}: `{rel}` is not a cache folder");
            for data in ["LocalStorage", "WebKit/", "Application Support", "Cookies", "History", "Safari/"] {
                assert!(!rel.contains(data), "{label}: `{rel}` is website data");
            }
            assert!(crate::actions::guard::deny_reason(&home.join(rel), home).is_none(), "{rel}");
        }
    }

    #[test]
    fn everything_the_user_scan_offers_passes_the_guard() {
        let Ok(r) = scan() else { return };
        let home = dirs::home_dir().unwrap();
        let home = home.canonicalize().unwrap_or(home);
        let paths = r.downloads.iter().map(|f| &f.path)
            .chain(r.installers.iter().map(|f| &f.path))
            .chain(r.browser_caches.iter().map(|e| &e.path))
            .chain(r.mail_downloads.iter().map(|e| &e.path))
            .chain(r.ios_photo_cache.iter().map(|e| &e.path));
        for p in paths {
            let why = crate::actions::guard::deny_reason(Path::new(p), &home);
            assert!(why.is_none(), "scanner offers a guarded path {p}: {why:?}");
        }
        for e in r.mail_downloads.iter().filter(|e| e.label == "Mail Downloads") {
            assert!(e.caution.is_some());
        }
    }
}
