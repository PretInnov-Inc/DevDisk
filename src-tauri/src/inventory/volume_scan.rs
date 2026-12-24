/// Junk on every connected drive, not just the startup disk.
///
/// Developers move caches to a second disk (`/Volumes/Dev/.npm`,
/// `.pnpm-store`, `.gradle`…), downloads pile up there, and each drive keeps
/// its own Trash. The startup disk's own junk is covered by `system_scan`
/// and `user_scan`; here it only contributes its Trash size.
///
/// Every connected drive is reported, including the ones left alone — with
/// the reason — so "all drives were checked" is something the user can see.

use super::{artifacts, cache_catalog, in_use::InUse, utils};
use crate::types::{DriveReport, DrivesScanResult, VolumeInfo};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Cache folders tools create in a folder of their own, relative to the root
/// of a drive. Same rule as everywhere else: the cache INSIDE a tool's
/// folder, never the folder itself, which also holds settings and tokens.
const RELOCATED_CACHES: &[(&str, &str)] = &[
    (".npm/_cacache", "npm download cache"),
    (".pnpm-store", "pnpm package store"),
    (".yarn/cache", "Yarn cache"),
    (".yarn/berry/cache", "Yarn cache"),
    (".bun/install/cache", "Bun cache"),
    (".gradle/caches", "Gradle caches"),
    (".cargo/registry/cache", "Cargo downloads"),
    (".pub-cache/hosted", "Dart packages"),
    (".nuget/packages", "NuGet packages"),
    (".terraform.d/plugin-cache", "Terraform plugins"),
    (".android/cache", "Android cache"),
];

/// Folders whose children are separate caches of different tools.
const CACHE_PARENTS: &[&str] = &[".cache", "Library/Caches"];
/// Scratch folders. Only what has been untouched for a while is listed.
const TEMP_PARENTS: &[&str] = &[".tmp", "tmp", "temp"];

const INSTALLER_EXTS: &[&str] = &["dmg", "pkg", "mpkg", "iso", "xip"];
const PARTIAL_EXTS: &[&str] = &["crdownload", "part", "partial", "download", "opdownload"];

const STALE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Rows below this are noise on a drive with hundreds of gigabytes.
const MIN_SIZE: u64 = 5_000_000;
const MAX_DEPTH: usize = 5;

const TEMP_CAUTION: &str = "In a folder named like scratch space, but DevDisk cannot tell whether you still need it.";
const INSTALLER_CAUTION: &str = "Keep it if you may need to install this again and cannot download it any more.";
const MODEL_CAUTION: &str = "Downloaded AI models or datasets — large and slow to download again.";

pub fn scan() -> Result<DrivesScanResult> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("No home dir"))?;
    let home = home.canonicalize().unwrap_or(home);
    let busy = super::in_use::snapshot();
    crate::scan_ctl::phase("Looking at every connected drive");
    let scan = crate::scan_ctl::share();
    // One thread per drive: they do not slow each other down.
    let drives: Vec<DriveReport> = std::thread::scope(|threads| {
        let jobs: Vec<_> = crate::system::get_volumes()
            .into_iter()
            .map(|volume| {
                let (scan, home, busy) = (&scan, &home, &busy);
                threads.spawn(move || scan.enter(|| look_at(volume, home, busy)))
            })
            .collect();
        jobs.into_iter().filter_map(|j| j.join().ok()).collect()
    });
    crate::scan_ctl::check()?;
    let total = drives.iter().map(|d| d.total).sum();
    Ok(DrivesScanResult { drives, total })
}

fn look_at(volume: VolumeInfo, home: &Path, busy: &InUse) -> DriveReport {
    let root = Path::new(&volume.mount).to_path_buf();
    let mut report = DriveReport {
        trash_size: crate::system::trash_size_on(&volume.mount),
        volume,
        caches: vec![],
        installers: vec![],
        partial_downloads: vec![],
        temp_files: vec![],
        total: 0,
    };
    if report.volume.role == "data" && !home.starts_with(&root) {
        scan_drive(&root, home, busy, &mut report);
    }
    report.total = [&report.caches, &report.installers, &report.partial_downloads, &report.temp_files]
        .iter()
        .flat_map(|v| v.iter())
        .map(|e| e.size)
        .sum();
    report
}

#[derive(Clone, Copy)]
enum Kind {
    Cache,
    Temp,
    Installer,
    Partial,
}

fn scan_drive(root: &Path, home: &Path, busy: &InUse, out: &mut DriveReport) {
    // First find everything, then measure it on a few threads.
    let mut found: Vec<(Kind, PathBuf, String, Option<&str>)> = Vec::new();
    let mut offer = |kind: Kind, path: &Path, label: &str, caution: Option<&'static str>| {
        // never list what the delete guard would refuse anyway
        if crate::actions::guard::deny_reason(path, home).is_none() {
            found.push((kind, path.to_path_buf(), label.to_string(), caution));
        }
    };

    for (rel, label) in RELOCATED_CACHES {
        offer(Kind::Cache, &root.join(rel), label, None);
    }
    for parent in CACHE_PARENTS {
        for (path, name) in children(&root.join(parent)) {
            let caution = cache_catalog::is_model_cache_dir(&name).then_some(MODEL_CAUTION);
            offer(Kind::Cache, &path, &format!("{name} cache"), caution);
        }
    }

    let now = SystemTime::now();
    for parent in TEMP_PARENTS {
        for (path, name) in children(&root.join(parent)) {
            if is_stale(&path, now) {
                offer(Kind::Temp, &path, &name, Some(TEMP_CAUTION));
            }
        }
    }

    let mut walk = walkdir::WalkDir::new(root).max_depth(MAX_DEPTH).follow_links(false).same_file_system(true).into_iter();
    while let Some(next) = walk.next() {
        if crate::scan_ctl::cancelled() {
            break;
        }
        let Ok(e) = next else { continue };
        crate::scan_ctl::tick(e.path());
        let name = e.file_name().to_string_lossy().to_string();
        if e.file_type().is_dir() {
            if e.depth() > 0 && !artifacts::may_enter(e.path(), &name.to_lowercase(), false, home) {
                walk.skip_current_dir();
            }
            continue;
        }
        if !e.file_type().is_file() {
            continue;
        }
        let ext = Path::new(&name).extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        if INSTALLER_EXTS.contains(&ext.as_str()) {
            offer(Kind::Installer, e.path(), &name, Some(INSTALLER_CAUTION));
        } else if PARTIAL_EXTS.contains(&ext.as_str()) && is_stale(e.path(), now) {
            offer(Kind::Partial, e.path(), &name, None);
        }
    }

    let measured = utils::measure_all(&found, |(kind, path, label, caution)| {
        let mut e = utils::entry(path, label).filter(|e| e.size >= MIN_SIZE)?;
        e.caution = caution.map(str::to_string);
        e.in_use = busy.reason(path);
        Some((*kind, e))
    });
    for (kind, e) in measured.into_iter().flatten() {
        match kind {
            Kind::Cache => out.caches.push(e),
            Kind::Temp => out.temp_files.push(e),
            Kind::Installer => out.installers.push(e),
            Kind::Partial => out.partial_downloads.push(e),
        }
    }

    for list in [&mut out.caches, &mut out.installers, &mut out.partial_downloads, &mut out.temp_files] {
        list.sort_by(|a, b| b.size.cmp(&a.size));
        list.truncate(500);
    }
}

fn children(dir: &Path) -> Vec<(PathBuf, String)> {
    // a linked folder is someone else's tree
    if !std::fs::symlink_metadata(dir).map(|m| m.is_dir()).unwrap_or(false) {
        return vec![];
    }
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| (e.path(), e.file_name().to_string_lossy().to_string())).collect())
        .unwrap_or_default()
}

/// Untouched for a week. For a folder, its direct children count too: writing
/// into a sub-folder does not change the date of the folder above it.
fn is_stale(path: &Path, now: SystemTime) -> bool {
    let old = |p: &Path| {
        std::fs::symlink_metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .map(|age| age >= STALE)
            .unwrap_or(false)
    };
    old(path) && children(path).iter().take(500).all(|(p, _)| old(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CleanableEntry;

    fn report() -> DriveReport {
        DriveReport {
            volume: VolumeInfo {
                name: "D".into(), mount: "/x".into(), total: 1, free: 1, used_percent: 0.0,
                role: "data".into(), note: String::new(),
            },
            caches: vec![], installers: vec![], partial_downloads: vec![], temp_files: vec![],
            trash_size: 0, total: 0,
        }
    }

    #[test]
    fn a_second_drive_yields_its_caches_and_nothing_personal() {
        let base = std::env::temp_dir().join(format!("devdisk-vol-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        // The guard judges by location, so the drive stands in a place where
        // it allows removal: inside a stand-in home folder.
        let home = base.join("home");
        let drive = home.join("drive");
        let put = |rel: &str, bytes: usize| {
            let p = drive.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, vec![1u8; bytes]).unwrap();
        };
        let big = 6_000_000;
        put(".npm/_cacache/blob", big);
        put(".npm/token", big); // beside the cache: a tool's own data
        put(".cache/uv/x", big);
        put(".cache/huggingface/x", big);
        put(".cache/tiny/x", 100);
        put("Downloads/setup.dmg", big);
        put("Downloads/film.mp4", big);
        put("Downloads/half.crdownload", big); // fresh: may still be downloading
        put("tmp/fresh.bin", big);
        put("shop/node_modules/pkg/inner.dmg", big);
        put("Big.app/Contents/inner.dmg", big);

        let mut out = report();
        let busy = InUse::fake(&[("uv", &drive.join(".cache/uv").to_string_lossy())], &[]);
        scan_drive(&drive, &home, &busy, &mut out);
        let names = |v: &[CleanableEntry]| {
            let mut n: Vec<String> =
                v.iter().map(|e| Path::new(&e.path).strip_prefix(&drive).unwrap().to_string_lossy().to_string()).collect();
            n.sort();
            n
        };
        assert_eq!(names(&out.caches), vec![".cache/huggingface", ".cache/uv", ".npm/_cacache"]);
        assert_eq!(names(&out.installers), vec!["Downloads/setup.dmg"]);
        assert!(out.partial_downloads.is_empty() && out.temp_files.is_empty(), "fresh files are left alone");
        let by = |n: &str| out.caches.iter().find(|e| e.path.ends_with(n)).unwrap();
        assert!(by("huggingface").caution.is_some(), "models are not a free cache");
        assert!(by("uv").in_use.is_some() && by("_cacache").in_use.is_none());
        assert!(out.installers[0].caution.is_some());

        // a week and a day later the scratch files and the dead download show up
        let later = SystemTime::now() + Duration::from_secs(8 * 24 * 60 * 60);
        assert!(is_stale(&drive.join("tmp/fresh.bin"), later));
        assert!(!is_stale(&drive.join("tmp/fresh.bin"), SystemTime::now()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn relocated_caches_are_never_a_tools_whole_folder() {
        let home = Path::new("/Users/alice");
        for (rel, label) in RELOCATED_CACHES {
            let whole = !rel.contains('/');
            assert!(!whole || *rel == ".pnpm-store", "{label}: `{rel}` is a tool's root folder");
            assert!(crate::actions::guard::deny_reason(&Path::new("/Volumes/Dev").join(rel), home).is_none(), "{rel}");
        }
    }
}
