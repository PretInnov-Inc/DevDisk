/// System junk scanner — crash reports, app logs, app caches, iOS backups, temp files.
///
/// Anything that is not regenerated automatically carries a `caution` and is
/// never pre-selected by the UI.

use anyhow::Result;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::time::{Duration, SystemTime};
use crate::types::{CleanableEntry, SystemScanResult};
use super::utils::{entry, entry_with_caution, scan_children};

/// A temp item must have been untouched this long before it is offered —
/// newer ones are probably in use by something running right now.
const TEMP_MIN_AGE: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// The current user's uid, read from the home folder (avoids a libc call).
fn my_uid(home: &Path) -> Option<u32> {
    std::fs::metadata(home).ok().map(|m| m.uid())
}

/// Is this /tmp entry safe to offer? Ours, an ordinary file or folder, and stale.
pub fn is_stale_user_temp(path: &Path, uid: u32, now: SystemTime) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    let ft = meta.file_type();
    if ft.is_symlink() || ft.is_socket() || ft.is_fifo() || ft.is_block_device() || ft.is_char_device() {
        return false;
    }
    if meta.uid() != uid {
        return false;
    }
    match meta.modified().ok().and_then(|m| now.duration_since(m).ok()) {
        Some(age) => age >= TEMP_MIN_AGE,
        None => false, // modified "in the future" or unreadable — leave it
    }
}

const BACKUP_CAUTION: &str =
    "A device backup cannot be recreated once the device is gone or has changed. Check it in Finder first.";

/// Mark every entry as not freely reversible (so the UI never pre-selects it).
fn flag_all(entries: Vec<CleanableEntry>, caution: &str) -> Vec<CleanableEntry> {
    entries
        .into_iter()
        .map(|mut e| {
            e.caution = Some(caution.to_string());
            e
        })
        .collect()
}

/// Caches of ordinary apps: ~/Library/Caches minus browsers (own section),
/// developer tools (Developer page) and macOS's own services.
fn app_caches(home: &Path) -> Vec<CleanableEntry> {
    scan_children(&home.join("Library/Caches"), "")
        .into_iter()
        .filter_map(|mut e| {
            let name = Path::new(&e.path).file_name()?.to_string_lossy().to_string();
            let skip = e.size < 1_000_000
                || name.starts_with('.')
                || name.starts_with("com.apple.")
                || name == "TemporaryItems"
                || name == "com.guptaji.devdisk"
                || super::cache_catalog::is_dev_cache_dir(&name)
                || super::user_scan::is_browser_cache(&name)
                || crate::actions::guard::deny_reason(Path::new(&e.path), home).is_some();
            e.label = name;
            (!skip).then_some(e)
        })
        .collect()
}

/// Xcode's build data, device support files and simulators.
pub fn xcode_data(home: &Path, busy: &super::in_use::InUse) -> Vec<CleanableEntry> {
    let mut found = Vec::new();
    for (rel, label, caution) in [
        ("Library/Developer/Xcode/DerivedData", "Xcode DerivedData (build cache)", None),
        (
            "Library/Developer/Xcode/Archives",
            "Xcode Archives",
            Some("Not regenerated: archives hold the builds you shipped and the debug symbols needed to read their crash reports."),
        ),
        ("Library/Developer/Xcode/iOS DeviceSupport", "iOS Device Support", None),
        ("Library/Developer/Xcode/watchOS DeviceSupport", "watchOS Device Support", None),
        ("Library/Developer/Xcode/tvOS DeviceSupport", "tvOS Device Support", None),
        ("Library/Developer/CoreSimulator/Caches", "Simulator Caches", None),
        (
            "Library/Developer/CoreSimulator/Devices",
            "Simulator Devices",
            Some("Removes every simulator together with the apps and data installed in them."),
        ),
    ] {
        let p = home.join(rel);
        let e = match caution {
            Some(c) => entry_with_caution(&p, label, c),
            None => entry(&p, label),
        };
        found.extend(e);
    }
    super::utils::mark_in_use(&mut found, busy);
    // DerivedData & co. are named after no app: Xcode itself is their owner
    if let Some(app) = busy.app_owning("com.apple.dt.Xcode") {
        for e in &mut found {
            e.in_use.get_or_insert(format!("{app} is open"));
        }
    }
    found
}

pub fn scan() -> Result<SystemScanResult> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("No home dir"))?;
    let uid = my_uid(&home);

    crate::scan_ctl::phase("Crash reports and logs");
    // ── Crash / diagnostic reports ────────────────────────────────────────────
    let mut crash_reports: Vec<CleanableEntry> =
        scan_children(&home.join("Library/Logs/DiagnosticReports"), "Crash report");
    // System-wide reports are listed only when this user can actually remove them.
    crash_reports.extend(
        scan_children(Path::new("/Library/Logs/DiagnosticReports"), "Crash report (system)")
            .into_iter()
            .filter(|e| {
                uid.is_some() && std::fs::symlink_metadata(&e.path).map(|m| Some(m.uid()) == uid).unwrap_or(false)
            }),
    );

    // ── App logs ──────────────────────────────────────────────────────────────
    let mut system_logs = Vec::new();
    if let Ok(rd) = std::fs::read_dir(home.join("Library/Logs")) {
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            // mole's logs feed the history tab; crash reports are listed above
            if name == "mole" || name == "DiagnosticReports" {
                continue;
            }
            if let Some(ent) = entry(&p, &format!("App log — {name}")) {
                system_logs.push(ent);
            }
        }
    }

    crate::scan_ctl::check()?;
    crate::scan_ctl::phase("App caches");
    let mut app_caches = app_caches(&home);

    crate::scan_ctl::check()?;
    crate::scan_ctl::phase("Device backups");
    // ── iOS backups — one entry per backup, never the whole store ─────────────
    let ios_backups = flag_all(
        scan_children(&home.join("Library/Application Support/MobileSync/Backup"), "iOS Backup"),
        BACKUP_CAUTION,
    );

    crate::scan_ctl::check()?;
    crate::scan_ctl::phase("Temporary files");
    // ── Temp files ────────────────────────────────────────────────────────────
    let mut temp_files = Vec::new();
    temp_files.extend(entry(&home.join("Library/Caches/TemporaryItems"), "Temporary items"));
    if let Some(uid) = uid {
        let now = SystemTime::now();
        temp_files.extend(
            scan_children(Path::new("/private/tmp"), "Old temp file")
                .into_iter()
                .filter(|e| is_stale_user_temp(Path::new(&e.path), uid, now)),
        );
    }
    temp_files.extend(entry(&home.join("Library/Caches/com.apple.FontRegistry"), "Font registry cache"));
    temp_files.extend(entry_with_caution(
        &home.join("Library/Saved Application State"),
        "Saved window state",
        "Apps will reopen without the windows and documents they had open.",
    ));

    let busy = super::in_use::snapshot();
    for list in [&mut system_logs, &mut app_caches, &mut temp_files] {
        super::utils::mark_in_use(list, &busy);
    }
    let total = [&crash_reports, &system_logs, &app_caches, &ios_backups, &temp_files]
        .iter()
        .flat_map(|v| v.iter())
        .map(|e| e.size)
        .sum();

    Ok(SystemScanResult { crash_reports, system_logs, app_caches, ios_backups, temp_files, total })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_ordinary_files_we_own_count_as_stale_temp() {
        let dir = std::env::temp_dir().join(format!(
            "devdisk-sys-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let uid = std::fs::metadata(&dir).unwrap().uid();
        let file = dir.join("scratch.txt");
        std::fs::write(&file, b"x").unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let sock = dir.join("s.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();

        let now = SystemTime::now();
        let later = now + Duration::from_secs(10 * 24 * 60 * 60);

        // fresh → in use, leave it
        assert!(!is_stale_user_temp(&file, uid, now));
        // old enough
        assert!(is_stale_user_temp(&file, uid, later));
        // someone else's
        assert!(!is_stale_user_temp(&file, uid + 1, later));
        // links and sockets never, however old
        assert!(!is_stale_user_temp(&link, uid, later));
        assert!(!is_stale_user_temp(&sock, uid, later));
        // a clock that went backwards must not make things look ancient
        assert!(!is_stale_user_temp(&file, uid, now - Duration::from_secs(3600)));
        assert!(!is_stale_user_temp(&dir.join("missing"), uid, later));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flag_all_marks_every_entry() {
        let e = |p: &str| CleanableEntry {
            id: p.into(), path: p.into(), label: "iOS Backup".into(), size: 1, last_modified: None, caution: None, in_use: None,
        };
        let out = flag_all(vec![e("/a"), e("/b")], BACKUP_CAUTION);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|x| x.caution.as_deref() == Some(BACKUP_CAUTION)));
    }

    #[test]
    fn real_scan_never_offers_structural_folders_or_uncautioned_backups() {
        let Ok(r) = scan() else { return };
        let home = dirs::home_dir().unwrap();
        let home = home.canonicalize().unwrap_or(home);
        for e in r.ios_backups.iter() {
            assert!(e.caution.is_some(), "backup without caution: {}", e.path);
        }
        let xcode = xcode_data(&home, &Default::default());
        for e in xcode.iter().filter(|e| e.label.contains("Archives") || e.label.contains("Simulator Devices")) {
            assert!(e.caution.is_some(), "{} must carry a caution", e.label);
        }
        for e in &r.app_caches {
            let name = Path::new(&e.path).file_name().unwrap().to_string_lossy().to_string();
            assert!(!name.starts_with("com.apple.") && !super::super::cache_catalog::is_dev_cache_dir(&name), "{name}");
        }
        let all = [&r.crash_reports, &r.system_logs, &r.app_caches, &r.ios_backups, &r.temp_files];
        for e in all.iter().flat_map(|v| v.iter()) {
            // everything offered must be removable by the guard's own rules
            let why = crate::actions::guard::deny_reason(Path::new(&e.path), &home);
            assert!(why.is_none(), "scanner offers a guarded path {}: {why:?}", e.path);
            assert!(!e.path.ends_with("/MobileSync"), "whole backup store offered");
        }
        // crash reports must not also be listed as a log folder
        assert!(!r.system_logs.iter().any(|e| e.path.ends_with("/DiagnosticReports")));
    }
}
