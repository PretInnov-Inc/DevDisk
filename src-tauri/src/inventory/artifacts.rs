/// Project build output, wherever the projects live.
///
/// Projects are not confined to ~/dev: they sit in Downloads, on the Desktop,
/// on a second internal disk or an external drive. This walks the home folder
/// and every writable local volume and lists a folder ONLY when
///   * its name is a known build-output name (node_modules, target, .venv…),
///   * the project file that produces it sits right beside it
///     (cache_catalog::artifact_marker) — a folder merely called "build" or
///     "dist" is never listed, and
///   * it is a real directory owned by the current user.
///
/// The walk never follows symlinks and never enters app data, packages,
/// cloud-synced folders, backups or a found artifact itself.

use super::{cache_catalog, in_use::InUse, utils};
use crate::actions::guard;
use crate::types::ProjectArtifact;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub const ARTIFACT_NAMES: &[&str] = &[
    "node_modules", "target", ".next", ".nuxt", "dist", "build", ".venv", "venv", ".gradle",
    ".turbo", ".parcel-cache",
];

/// How deep below a search root a project may sit.
const MAX_DEPTH: usize = 9;
/// Upper bound on listed artifacts — a runaway tree must not flood the UI.
const MAX_ARTIFACTS: usize = 3_000;
/// Smaller than this is not worth a row.
const MIN_SIZE: u64 = 10_000_000;
/// A project touched within this long is treated as in use.
pub const ACTIVE_WINDOW: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);

/// When the project that owns `artifact` was last worked on: the newest
/// modification time among the project folder, its direct entries, its
/// version-control state and the artifact folder itself. Looking only at the
/// artifact would miss a project whose sources changed yesterday but whose
/// dependencies were installed last year.
pub fn project_last_activity(project: &Path, artifact: &Path) -> Option<std::time::SystemTime> {
    let mtime = |p: &Path| std::fs::symlink_metadata(p).ok().and_then(|m| m.modified().ok());
    let mut newest = mtime(project);
    let mut consider = |t: Option<std::time::SystemTime>| {
        if let Some(t) = t {
            if newest.map(|n| t > n).unwrap_or(true) {
                newest = Some(t);
            }
        }
    };
    consider(mtime(artifact));
    for rel in [".git", ".git/index", ".git/HEAD", ".git/logs/HEAD", "src", "app", "lib"] {
        consider(mtime(&project.join(rel)));
    }
    if let Ok(rd) = std::fs::read_dir(project) {
        for e in rd.flatten().take(400) {
            consider(e.metadata().ok().and_then(|m| m.modified().ok()));
        }
    }
    newest
}

/// True if `last` falls within the active window before `now`. A timestamp
/// in the future (clock change, restored backup) counts as active — when in
/// doubt the item is not pre-selected.
pub fn is_active(last: Option<std::time::SystemTime>, now: std::time::SystemTime) -> bool {
    match last {
        None => true,
        Some(t) => match now.duration_since(t) {
            Ok(age) => age < ACTIVE_WINDOW,
            Err(_) => true,
        },
    }
}

/// Folder names that are never descended into (compared lowercase).
const NEVER_ENTER: &[&str] = &[
    "node_modules",
    "backups.backupdb",
    "system volume information",
    "$recycle.bin",
    "lost+found",
];

/// Extensions of folders that are one item, not a place to look for projects.
const BUNDLE_EXTS: &[&str] = &[
    ".framework", ".bundle", ".xcodeproj", ".xcworkspace", ".xcarchive", ".lproj", ".plugin", ".kext",
    ".xcassets", ".playground",
];

/// One row of `mount` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub device: String,
    pub point: String,
    pub flags: Vec<String>,
}

/// Parse `mount` output: `<device> on <mount point> (<flag>, <flag>, …)`.
/// Mount points may contain spaces, " on " and parentheses, so the line is
/// split at the FIRST " on " and the LAST " (".
pub fn parse_mount(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let (device, rest) = line.split_once(" on ")?;
            let open = rest.rfind(" (")?;
            let point = rest[..open].to_string();
            let flags = rest[open + 2..]
                .trim_end_matches(')')
                .split(',')
                .map(|f| f.trim().to_string())
                .filter(|f| !f.is_empty())
                .collect();
            Some(Mount { device: device.to_string(), point, flags })
        })
        .collect()
}

/// Volumes worth searching: mounted under /Volumes, on a local disk,
/// writable, and shown in Finder. That excludes network shares, read-only
/// media and disk images, Recovery, and Time Machine snapshots.
pub fn searchable_volumes(mounts: &[Mount]) -> Vec<PathBuf> {
    mounts
        .iter()
        .filter(|m| {
            let has = |f: &str| m.flags.iter().any(|x| x == f);
            Path::new(&m.point).parent() == Some(Path::new("/Volumes"))
                && has("local")
                && !has("read-only")
                && !has("nobrowse")
        })
        .map(|m| PathBuf::from(&m.point))
        .collect()
}

/// Mount points that hold Time Machine backups, told from the outside.
///
/// macOS refuses to list a backup volume without Full Disk Access, so looking
/// inside is not enough. Two independent signs are used: a mounted backup
/// snapshot (`com.apple.TimeMachine.<date>.backup@<device>`) names the device
/// it comes from, and `tmutil destinationinfo` names the mount point.
pub fn backup_mount_points(mounts: &[Mount], destination_info: &str) -> Vec<String> {
    let devices: Vec<&str> = mounts
        .iter()
        .filter_map(|m| m.device.split_once(".backup@"))
        .filter(|(name, _)| name.starts_with("com.apple.TimeMachine"))
        .map(|(_, dev)| dev)
        .collect();
    let mut out: Vec<String> = mounts
        .iter()
        .filter(|m| devices.contains(&m.device.as_str()))
        .map(|m| m.point.clone())
        .collect();
    for line in destination_info.lines() {
        if let Some((key, value)) = line.split_once(':') {
            if key.trim() == "Mount Point" && !value.trim().is_empty() {
                out.push(value.trim().to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The mount table plus the backup volumes in it.
pub fn read_mounts() -> (Vec<Mount>, Vec<String>) {
    let run = |bin: &str, args: &[&str], secs: u64| {
        let mut cmd = std::process::Command::new(bin);
        cmd.args(args).env("LC_ALL", "C");
        crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(secs))
            .map(|o| o.stdout)
            .unwrap_or_default()
    };
    let mounts = parse_mount(&run("/sbin/mount", &[], 15));
    let backups = backup_mount_points(&mounts, &run("/usr/bin/tmutil", &["destinationinfo"], 5));
    (mounts, backups)
}

/// What a mounted volume is to DevDisk, and why it may be left alone.
/// ("startup" | "data" | "backup" | "read-only" | "locked", explanation)
pub fn volume_role(point: &str, mounts: &[Mount], backups: &[String]) -> (&'static str, &'static str) {
    if point == "/" {
        return ("startup", "");
    }
    if backups.iter().any(|b| b == point) || is_time_machine_volume(Path::new(point)) {
        return ("backup", "Time Machine backups — DevDisk never cleans here");
    }
    if mounts.iter().any(|m| m.point == point && m.flags.iter().any(|f| f == "read-only")) {
        return ("read-only", "macOS can only read this drive, so nothing on it can be removed");
    }
    if std::fs::read_dir(point).is_err() {
        return ("locked", "macOS does not let DevDisk read this drive");
    }
    ("data", "")
}

/// A Time Machine destination holds backups, not projects to clean.
pub fn is_time_machine_volume(root: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(root) else { return false };
    rd.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        n == "backups.backupdb"
            || n == "backup_manifest.plist"
            || n.ends_with(".backup")
            || n.ends_with(".previous")
            || n.ends_with(".inprogress")
            || n.ends_with(".interrupted")
            || n.ends_with(".backupbundle")
            || n.ends_with(".sparsebundle") && n.contains("backup")
    })
}

/// The home folder plus every searchable volume that does not contain it.
pub fn search_roots(home: &Path) -> Vec<PathBuf> {
    let mut roots = vec![home.to_path_buf()];
    let (mounts, backups) = read_mounts();
    for vol in searchable_volumes(&mounts) {
        let Ok(canon) = vol.canonicalize() else { continue };
        // "/Volumes/Macintosh HD" is a link to "/": the startup disk is
        // covered through the home folder, never walked from its root.
        if canon == Path::new("/") || home.starts_with(&canon) || roots.contains(&canon) {
            continue;
        }
        if volume_role(&vol.to_string_lossy(), &mounts, &backups).0 == "data" {
            roots.push(canon);
        }
    }
    roots
}

pub fn may_enter(dir: &Path, name_lower: &str, parent_is_home: bool, home: &Path) -> bool {
    if name_lower.starts_with('.') {
        return false; // hidden folders are tool state (and volume bookkeeping)
    }
    if NEVER_ENTER.contains(&name_lower) {
        return false;
    }
    if parent_is_home && matches!(name_lower, "library" | "applications") {
        return false;
    }
    if guard::is_sealed_package_name(name_lower) || BUNDLE_EXTS.iter().any(|e| name_lower.ends_with(e)) {
        return false;
    }
    if name_lower.contains("com.apple.timemachine") || utils::is_cloud_path(dir, home) {
        return false;
    }
    true
}

fn measure(path: &Path, marker: &str, busy: &InUse) -> Option<ProjectArtifact> {
    let size = utils::dir_size(path);
    if size <= MIN_SIZE {
        return None;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let last = path.parent().and_then(|project| project_last_activity(project, path));
    Some(ProjectArtifact {
        path: path.to_string_lossy().to_string(),
        size,
        marker: Some(marker.to_string()),
        regen_hint: cache_catalog::lookup(&name).and_then(|(_, _, h)| h).map(|s| s.to_string()),
        last_modified: last.map(|t| {
            let dt: chrono::DateTime<chrono::Local> = t.into();
            dt.format("%Y-%m-%d").to_string()
        }),
        active: is_active(last, std::time::SystemTime::now()),
        in_use: busy.project_reason(path),
    })
}

/// Verified build output under `root`, largest first.
pub fn find_in(root: &Path, home: &Path, busy: &InUse) -> Vec<ProjectArtifact> {
    let Ok(meta) = std::fs::symlink_metadata(root) else { return vec![] };
    if !meta.is_dir() {
        return vec![]; // a symlinked root is someone else's tree
    }
    let Some(uid) = std::fs::symlink_metadata(home).ok().map(|m| m.uid()) else { return vec![] };
    let root_dev = meta.dev();

    // (project folder, depth below root)
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut found: Vec<(PathBuf, &'static str)> = Vec::new();

    while let Some((project, depth)) = stack.pop() {
        if crate::scan_ctl::cancelled() || found.len() >= MAX_ARTIFACTS {
            break;
        }
        crate::scan_ctl::tick(&project);
        let Ok(rd) = std::fs::read_dir(&project) else { continue };
        let parent_is_home = project == home;

        for e in rd.flatten() {
            // file_type() does not follow symlinks: a link is never a dir here
            if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();

            if ARTIFACT_NAMES.contains(&name.as_str()) {
                if let Some(marker) = cache_catalog::artifact_marker(&project, &name) {
                    let owned = e.metadata().map(|m| m.uid() == uid).unwrap_or(false);
                    if owned && guard::deny_reason(&path, home).is_none() {
                        found.push((path, marker));
                    }
                    continue; // never look inside build output
                }
            }
            let lower = name.to_lowercase();
            if depth + 1 > MAX_DEPTH || !may_enter(&path, &lower, parent_is_home, home) {
                continue;
            }
            // stay on this volume: another disk mounted inside is its own root
            if e.metadata().map(|m| m.dev() != root_dev).unwrap_or(true) {
                continue;
            }
            stack.push((path, depth + 1));
        }
    }

    let mut out: Vec<ProjectArtifact> =
        utils::measure_all(&found, |(path, marker)| measure(path, marker, busy)).into_iter().flatten().collect();
    out.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL_MOUNT: &str = "\
/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)
devfs on /dev (devfs, local, nobrowse)
/dev/disk3s5 on /System/Volumes/Data (apfs, local, journaled, nobrowse, protect, root data)
map auto_home on /System/Volumes/Data/home (autofs, automounted, nobrowse)
/dev/disk5s1 on /Volumes/Dev (apfs, local, nodev, nosuid, journaled, noowners)
/dev/disk7s2 on /Volumes/Ann's External Drive (ntfs, local, nodev, nosuid, read-only, noowners, noatime, fskit)
/dev/disk5s2 on /Volumes/Backup (apfs, local, nodev, nosuid, journaled)
/dev/disk3s3 on /Volumes/Recovery (apfs, local, journaled, nobrowse)
com.apple.TimeMachine.2026-01-26-182410.backup@/dev/disk5s2 on /Volumes/.timemachine/77938063/2026-01-26-182410.backup (apfs, local, nodev, nosuid, read-only, journaled, nobrowse)
//user@nas/share on /Volumes/share (smbfs, nodev, nosuid, mounted by alice)
/dev/disk9s1 on /Volumes/Odd on (name) here (apfs, local, journaled)
/dev/disk8s1 on /Volumes/Installer (hfs, local, nodev, nosuid, read-only, noowners, quarantine, mounted by alice)
";

    #[test]
    fn only_writable_local_finder_volumes_are_searched() {
        let mounts = parse_mount(REAL_MOUNT);
        assert_eq!(mounts.len(), 12);
        let vols: Vec<String> =
            searchable_volumes(&mounts).iter().map(|p| p.to_string_lossy().to_string()).collect();
        assert_eq!(vols, vec!["/Volumes/Dev", "/Volumes/Backup", "/Volumes/Odd on (name) here"], "{vols:?}");
    }

    #[test]
    fn a_backup_drive_is_recognised_without_looking_inside() {
        let mounts = parse_mount(REAL_MOUNT);
        // the mounted snapshot names /dev/disk5s2, which is /Volumes/Backup
        let by_snapshot = backup_mount_points(&mounts, "");
        assert!(by_snapshot.contains(&"/Volumes/Backup".to_string()), "{by_snapshot:?}");
        assert!(!by_snapshot.contains(&"/Volumes/Dev".to_string()));
        // with no snapshot mounted, tmutil says it
        let info = "====\nName          : B\nKind          : Local\nMount Point   : /Volumes/My Backups\nID   : 1\n";
        assert_eq!(backup_mount_points(&[], info), vec!["/Volumes/My Backups"]);
        // a LOCAL snapshot of a data drive does not make it a backup drive
        let local = parse_mount("/dev/disk5s1 on /Volumes/Dev (apfs, local)\ncom.apple.TimeMachine.2026-01-26-182410.local@/dev/disk5s1 on /Volumes/x/y (apfs, local, nobrowse)\n");
        assert!(backup_mount_points(&local, "tmutil: No destinations configured.").is_empty());

        let backups = vec!["/Volumes/Backup".to_string()];
        assert_eq!(volume_role("/", &mounts, &backups).0, "startup");
        assert_eq!(volume_role("/Volumes/Backup", &mounts, &backups).0, "backup");
        assert_eq!(volume_role("/Volumes/Installer", &mounts, &backups).0, "read-only");
        assert_eq!(volume_role("/Volumes/not-there-at-all", &mounts, &backups).0, "locked");
    }

    fn scratch(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "devdisk-art-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(root.join("home")).unwrap();
        let root = root.canonicalize().unwrap();
        let home = root.join("home");
        (root, home)
    }
    fn big(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("blob"), vec![0u8; 11_000_000]).unwrap();
    }
    fn touch(file: &Path) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "{}").unwrap();
    }
    fn rel(found: &[ProjectArtifact], base: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            found.iter().map(|a| a.path.replace(&base.to_string_lossy().to_string(), "")).collect();
        v.sort();
        v
    }

    #[test]
    fn projects_are_found_anywhere_but_only_with_proof() {
        let (root, home) = scratch("anywhere");
        // real projects in unusual places, at various depths
        touch(&home.join("Downloads/some-repo-main/package.json"));
        big(&home.join("Downloads/some-repo-main/node_modules/x"));
        touch(&home.join("Desktop/client work/2024/api/Cargo.toml"));
        big(&home.join("Desktop/client work/2024/api/target/debug"));
        touch(&home.join("Documents/py/requirements.txt"));
        big(&home.join("Documents/py/.venv/lib"));
        // a monorepo: nested packages are still reached
        touch(&home.join("code/mono/package.json"));
        big(&home.join("code/mono/node_modules/a"));
        touch(&home.join("code/mono/packages/web/package.json"));
        big(&home.join("code/mono/packages/web/.next/cache"));

        // NOT build output: same names, no project file beside them
        big(&home.join("Documents/thesis/build"));
        big(&home.join("Downloads/dist"));
        big(&home.join("Movies/target"));
        // a project file in the PARENT's parent proves nothing
        touch(&home.join("Documents/site/package.json"));
        big(&home.join("Documents/site/assets/build"));
        // "target" needs a Rust/Maven project, not a JS one
        touch(&home.join("Documents/jsonly/package.json"));
        big(&home.join("Documents/jsonly/target"));
        // verified but tiny → noise
        touch(&home.join("code/small/package.json"));
        std::fs::create_dir_all(home.join("code/small/node_modules")).unwrap();

        let found = find_in(&home, &home, &InUse::default());
        assert_eq!(
            rel(&found, &home),
            vec![
                "/Desktop/client work/2024/api/target",
                "/Documents/py/.venv",
                "/Downloads/some-repo-main/node_modules",
                "/code/mono/node_modules",
                "/code/mono/packages/web/.next",
            ]
        );
        assert!(found.iter().all(|a| a.marker.is_some()));
        assert!(found.windows(2).all(|w| w[0].size >= w[1].size), "largest first");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn app_data_packages_hidden_folders_and_build_output_are_never_entered() {
        let (root, home) = scratch("skip");
        for project in [
            "Library/Application Support/SomeApp/embedded",
            "Applications/Tool.app/Contents/Resources/app",
            "Documents/Thing.xcodeproj/inner",
            "Pictures/Photos Library.photoslibrary/proj",
            ".hidden-tool/checkout",
            "Library/Mobile Documents/com~apple~CloudDocs/proj",
            "code/app/node_modules/dep", // a dependency's own node_modules
            "VMs/Win.utm/share",
        ] {
            touch(&home.join(project).join("package.json"));
            big(&home.join(project).join("node_modules/x"));
        }
        touch(&home.join("code/app/package.json"));
        let found = find_in(&home, &home, &InUse::default());
        assert_eq!(rel(&found, &home), vec!["/code/app/node_modules"], "only the project's own folder");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn symlinks_are_never_followed_or_listed() {
        let (root, home) = scratch("links");
        // a real project outside the search root
        touch(&root.join("elsewhere/proj/package.json"));
        big(&root.join("elsewhere/proj/node_modules/x"));
        std::fs::create_dir_all(home.join("code")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), home.join("code/link")).unwrap();
        // a project whose node_modules is itself a link to somewhere else
        touch(&home.join("code/linked/package.json"));
        std::os::unix::fs::symlink(root.join("elsewhere/proj/node_modules"), home.join("code/linked/node_modules"))
            .unwrap();
        assert!(find_in(&home, &home, &InUse::default()).is_empty());
        // a symlinked search root is refused outright
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("rootlink")).unwrap();
        assert!(find_in(&root.join("rootlink"), &home, &InUse::default()).is_empty());
        assert!(find_in(&root.join("missing"), &home, &InUse::default()).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_volume_outside_home_is_searched_with_the_same_rules() {
        let (root, home) = scratch("volume");
        let vol = root.join("ExternalDisk");
        touch(&vol.join("work/site/package.json"));
        big(&vol.join("work/site/node_modules/x"));
        big(&vol.join("Backups.backupdb/Mac/proj/node_modules"));
        touch(&vol.join("Backups.backupdb/Mac/proj/package.json"));
        big(&vol.join(".Trashes/501/old/node_modules"));
        touch(&vol.join(".Trashes/501/old/package.json"));
        let found = find_in(&vol, &home, &InUse::default());
        assert_eq!(rel(&found, &vol), vec!["/work/site/node_modules"]);

        assert!(!is_time_machine_volume(&vol.join("work")));
        assert!(is_time_machine_volume(&vol));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_project_touched_recently_is_active_whatever_the_age_of_its_build_output() {
        use std::time::{Duration, SystemTime};
        let (root, home) = scratch("active");
        let old = SystemTime::now() - Duration::from_secs(400 * 24 * 60 * 60);
        let age = |p: &Path| {
            let f = std::fs::File::open(p).unwrap();
            f.set_modified(old).unwrap();
        };
        // an abandoned project: everything is over a year old
        touch(&home.join("code/abandoned/package.json"));
        big(&home.join("code/abandoned/node_modules/x"));
        // a live project: dependencies installed long ago, source edited just now
        touch(&home.join("code/live/package.json"));
        big(&home.join("code/live/node_modules/x"));
        std::fs::create_dir_all(home.join("code/live/src")).unwrap();
        for p in [
            "code/abandoned/package.json", "code/abandoned/node_modules", "code/abandoned",
            "code/live/package.json", "code/live/node_modules", "code/live",
        ] {
            age(&home.join(p));
        }
        std::fs::write(home.join("code/live/src/index.ts"), "x").unwrap(); // bumps src's mtime

        let found = find_in(&home, &home, &InUse::default());
        let get = |s: &str| found.iter().find(|a| a.path.contains(s)).unwrap();
        assert!(!get("abandoned").active, "nothing touched for over a year");
        assert!(get("live").active, "its source folder changed a moment ago");

        let now = SystemTime::now();
        assert!(is_active(Some(now), now));
        assert!(is_active(Some(now - ACTIVE_WINDOW + Duration::from_secs(60)), now));
        assert!(!is_active(Some(now - ACTIVE_WINDOW - Duration::from_secs(60)), now));
        assert!(is_active(Some(now + Duration::from_secs(3600)), now), "a future date is not proof of age");
        assert!(is_active(None, now), "unknown age is not proof of age");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn depth_is_bounded() {
        let (root, home) = scratch("depth");
        let mut deep = home.clone();
        for i in 0..(MAX_DEPTH + 3) {
            deep = deep.join(format!("d{i}"));
        }
        touch(&deep.join("package.json"));
        big(&deep.join("node_modules/x"));
        assert!(find_in(&home, &home, &InUse::default()).is_empty(), "too deep to be a project folder");
        let _ = std::fs::remove_dir_all(root);
    }
}
