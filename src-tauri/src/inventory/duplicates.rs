/// Duplicate file finder — group by size, then by a quick hash of the first
/// block, then by a full content hash.
///
/// The scan looks EVERYWHERE under the chosen root, including ~/Library,
/// hidden folders and the inside of apps and other packages: a copy of your
/// file is still a copy when the other one sits in an app's data. What differs
/// is what may be done with each copy:
///
///   * "user"    — an ordinary file of yours. Removable; the only kind that
///                 "select all but one" will ever tick.
///   * "hidden", "library" — removable if the delete guard allows it, but
///                 flagged and never ticked automatically.
///   * "package", "cloud", and anything the guard refuses — LOCKED: listed so
///                 you can see where the other copy lives, never removable.
///
/// A group is listed only if at least one copy is removable. The hash merely
/// nominates candidates; copies are compared byte for byte against a
/// surviving copy at delete time (see actions::run_dup_removal).

use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use walkdir::WalkDir;
use crate::actions::guard;
use crate::scan_ctl;
use crate::types::{DupCopy, DuplicateGroup, DuplicateScanResult};
use super::utils;

/// Never entered: version-control stores and dependency trees hold thousands
/// of identical files by design, and the Trash is already on its way out.
const SKIP_NAMES: &[&str] = &[".git", "node_modules", ".Trash", ".Trashes", "target"];

/// Top-level areas of the startup disk that hold no user-removable files.
const SYSTEM_AREAS: &[&str] = &["/Library", "/Applications", "/opt", "/usr", "/private", "/System"];

const BUNDLE_EXTS: &[&str] =
    &[".framework", ".bundle", ".xcodeproj", ".xcworkspace", ".lproj", ".plugin", ".kext", ".xcarchive"];

/// Folder-shaped things whose contents belong together.
fn is_bundle_dir(name: &str) -> bool {
    let n = name.to_lowercase();
    guard::is_sealed_package_name(&n) || BUNDLE_EXTS.iter().any(|ext| n.ends_with(ext))
}

/// Should the walk skip this entry (and, for a directory, everything in it)?
/// Never called for the scan root itself.
fn should_skip(path: &Path, scan_root: &Path) -> bool {
    if utils::has_component_below(path, scan_root, SKIP_NAMES) {
        return true;
    }
    if utils::is_system_skip(path, scan_root) {
        return true;
    }
    // system areas are skipped unless the user pointed the scan inside one
    SYSTEM_AREAS.iter().any(|a| path.starts_with(a) && !scan_root.starts_with(a))
}

/// Where a copy lives and what may be done with it.
pub fn classify(path: &Path, home: &Path) -> DupCopy {
    let mk = |area: &str, locked: Option<String>, caution: Option<&str>| DupCopy {
        path: path.to_string_lossy().to_string(),
        area: area.to_string(),
        caution: if locked.is_some() { None } else { caution.map(String::from) },
        locked,
    };
    let denied = guard::deny_reason(path, home);

    // inside a package of any kind: one missing file corrupts the whole thing
    let package = path.parent().and_then(|dir| {
        dir.components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .find(|c| is_bundle_dir(c))
    });
    if let Some(pkg) = package {
        return mk("package", Some(format!("part of \"{pkg}\" — removing one file would damage it")), None);
    }
    if utils::is_cloud_path(path, home) {
        return mk(
            "cloud",
            Some("synced with iCloud or a cloud drive — removing it here removes it on every device".into()),
            None,
        );
    }
    if path.starts_with(home.join("Library")) {
        return mk(
            "library",
            denied,
            Some("App data in ~/Library — the app that owns it may need this exact file."),
        );
    }
    let below_home = path.strip_prefix(home).unwrap_or(path);
    let hidden = below_home
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
    if hidden {
        return mk("hidden", denied, Some("In a hidden folder — usually a tool's own data, not a document."));
    }
    mk("user", denied, None)
}

fn area_rank(area: &str) -> u8 {
    match area {
        "user" => 0,
        "hidden" => 1,
        "library" => 2,
        "package" => 3,
        _ => 4,
    }
}

const QUICK_BYTES: usize = 64 * 1024;

/// MD5 of the first `limit` bytes (None = the whole file), streamed.
fn md5_file(path: &Path, limit: Option<usize>) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut ctx = md5::Context::new();
    let mut buf = vec![0u8; limit.unwrap_or(1024 * 1024).min(1024 * 1024)];
    let mut left = limit.unwrap_or(usize::MAX);
    while left > 0 {
        let want = buf.len().min(left);
        let n = file.read(&mut buf[..want]).ok()?;
        if n == 0 {
            break;
        }
        ctx.consume(&buf[..n]);
        left -= n;
    }
    Some(format!("{:x}", ctx.compute()))
}

pub fn scan(root: &str) -> Result<DuplicateScanResult> {
    let root_path = utils::resolve_root(root)?;
    let home = guard::canonical_home().ok_or_else(|| anyhow::anyhow!("No home dir"))?;
    scan_in(&root_path, &home)
}

pub fn scan_in(root_path: &Path, home: &Path) -> Result<DuplicateScanResult> {
    // ── Phase 1: group file paths by size ─────────────────────────────────────
    scan_ctl::phase("Listing files");
    let mut size_map: HashMap<u64, Vec<String>> = HashMap::new();
    let mut seen_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut files_scanned = 0u64;

    let walker = WalkDir::new(root_path)
        .follow_links(false)
        .follow_root_links(false)
        .max_depth(24)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !should_skip(e.path(), root_path));

    for entry in walker.filter_map(|e| e.ok()) {
        scan_ctl::check()?;
        scan_ctl::tick(entry.path());
        if !entry.file_type().is_file() {
            continue; // directories, symlinks, sockets…
        }
        let Ok(meta) = entry.metadata() else { continue };
        let size = meta.len();
        // Skip trivially small (padding, icons) and very large (slow to hash)
        if !(8_192..=200_000_000).contains(&size) {
            continue;
        }
        // Not on this Mac (iCloud placeholder): hashing would download it,
        // deleting it would delete it from the cloud.
        if utils::is_dataless(&meta) {
            continue;
        }
        // The same file reached twice (hard link) is not a duplicate.
        if !seen_inodes.insert((meta.dev(), meta.ino())) {
            continue;
        }
        size_map
            .entry(size)
            .or_default()
            .push(entry.path().to_string_lossy().to_string());
        files_scanned += 1;
    }

    // ── Phase 2: same size → same first block? (cheap, rules most out) ────────
    scan_ctl::phase("Comparing the start of same-sized files");
    let mut quick: HashMap<(u64, String), Vec<String>> = HashMap::new();
    for (size, paths) in size_map {
        if paths.len() < 2 {
            continue; // unique size → definitely unique file
        }
        for path in paths {
            scan_ctl::check()?;
            scan_ctl::tick(Path::new(&path));
            if let Some(h) = md5_file(Path::new(&path), Some(QUICK_BYTES)) {
                quick.entry((size, h)).or_default().push(path);
            }
        }
    }

    // ── Phase 3: full content hash of what is still tied ──────────────────────
    scan_ctl::phase("Comparing full contents");
    let mut hash_map: HashMap<(u64, String), Vec<String>> = HashMap::new();
    for ((size, quick_hash), paths) in quick {
        if paths.len() < 2 {
            continue;
        }
        for path in paths {
            scan_ctl::check()?;
            scan_ctl::tick(Path::new(&path));
            // a file no longer than the quick block is already fully hashed
            let full = if size as usize <= QUICK_BYTES {
                Some(quick_hash.clone())
            } else {
                md5_file(Path::new(&path), None)
            };
            if let Some(hash) = full {
                hash_map.entry((size, hash)).or_default().push(path);
            }
        }
    }

    // ── Phase 4: build groups; keep those with something removable ────────────
    let mut protected_only_groups = 0u64;
    let mut groups: Vec<DuplicateGroup> = Vec::new();
    for ((size_each, hash), paths) in hash_map {
        if paths.len() < 2 {
            continue;
        }
        let mut copies: Vec<DupCopy> = paths.iter().map(|p| classify(Path::new(p), home)).collect();
        copies.sort_by(|a, b| area_rank(&a.area).cmp(&area_rank(&b.area)).then_with(|| a.path.cmp(&b.path)));
        let removable = copies.iter().filter(|c| c.locked.is_none()).count() as u64;
        if removable == 0 {
            protected_only_groups += 1;
            continue;
        }
        let count = copies.len();
        let name = Path::new(&copies[0].path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        groups.push(DuplicateGroup {
            // size is part of the identity so two groups can never share a key
            hash: format!("{size_each}-{hash}"),
            name,
            size_each,
            count,
            // one copy always stays, and locked copies cannot go at all
            total_waste: size_each * removable.min(count as u64 - 1),
            paths: copies.iter().map(|c| c.path.clone()).collect(),
            copies,
        });
    }

    // Largest waste first; ties broken by name so the order is stable
    groups.sort_by(|a, b| b.total_waste.cmp(&a.total_waste).then_with(|| a.paths[0].cmp(&b.paths[0])));

    let total_waste = groups.iter().map(|g| g.total_waste).sum();

    Ok(DuplicateScanResult {
        groups,
        total_waste,
        files_scanned,
        root: root_path.to_string_lossy().to_string(),
        protected_only_groups,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "devdisk-dups-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(root.join("home")).unwrap();
        let root = root.canonicalize().unwrap();
        let home = root.join("home");
        (root, home)
    }
    fn put(home: &Path, rel: &str, byte: u8) -> PathBuf {
        let p = home.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![byte; 20_000]).unwrap();
        p
    }
    fn all_paths(r: &DuplicateScanResult) -> Vec<String> {
        r.groups.iter().flat_map(|g| g.paths.clone()).collect()
    }

    #[test]
    fn finds_real_duplicates_and_only_those() {
        let (root, home) = scratch("basic");
        let a = put(&home, "Downloads/a.bin", 1);
        let b = put(&home, "Documents/copy/b.bin", 1);
        put(&home, "Downloads/different.bin", 2); // same size, different bytes
        let r = scan_in(&home, &home).unwrap();
        assert_eq!(r.groups.len(), 1);
        let mut expect = vec![a.to_string_lossy().to_string(), b.to_string_lossy().to_string()];
        expect.sort();
        assert_eq!(r.groups[0].paths, expect);
        assert_eq!(r.total_waste, 20_000);
        let _ = std::fs::remove_dir_all(root);
    }

    fn copy<'a>(r: &'a DuplicateScanResult, suffix: &str) -> &'a DupCopy {
        r.groups
            .iter()
            .flat_map(|g| g.copies.iter())
            .find(|c| c.path.ends_with(suffix))
            .unwrap_or_else(|| panic!("{suffix} was not found by the scan: {:#?}", all_paths(r)))
    }

    #[test]
    fn library_hidden_and_package_copies_are_found_and_labelled() {
        let (root, home) = scratch("areas");
        put(&home, "Downloads/report.bin", 9);
        for rel in [
            "Documents/report copy.bin",
            "Library/Application Support/SomeApp/data.bin",
            "Library/Caches/com.example/blob.bin",
            "Library/Mail/V10/attachment.bin",
            "Library/Mobile Documents/com~apple~CloudDocs/report.bin",
            "Pictures/Photos Library.photoslibrary/originals/1.bin",
            "Applications/Foo.app/Contents/Resources/r.bin",
            "Documents/Project.xcodeproj/blob.bin",
            ".ssh/blob.bin",
            ".config/tool/blob.bin",
            "Documents/.hidden-file.bin",
            "VMs/Win.utm/disk.bin",
        ] {
            put(&home, rel, 9);
        }
        let r = scan_in(&home, &home).unwrap();
        assert_eq!(r.groups.len(), 1);
        let g = &r.groups[0];
        assert_eq!(g.count, 13, "every copy must be found: {:#?}", g.paths);
        assert_eq!(g.paths, g.copies.iter().map(|c| c.path.clone()).collect::<Vec<_>>());

        // ordinary files: removable, no note
        for s in ["Downloads/report.bin", "Documents/report copy.bin"] {
            let c = copy(&r, s);
            assert_eq!((c.area.as_str(), &c.locked, &c.caution), ("user", &None, &None), "{s}");
        }
        // removable but flagged
        for (s, area) in [
            ("Library/Application Support/SomeApp/data.bin", "library"),
            ("Library/Caches/com.example/blob.bin", "library"),
            (".config/tool/blob.bin", "hidden"),
            ("Documents/.hidden-file.bin", "hidden"),
        ] {
            let c = copy(&r, s);
            assert_eq!(c.area, area, "{s}");
            assert!(c.locked.is_none() && c.caution.is_some(), "{s}: {c:?}");
        }
        // locked: shown, never removable
        for (s, area) in [
            ("Library/Mail/V10/attachment.bin", "library"),
            ("Library/Mobile Documents/com~apple~CloudDocs/report.bin", "cloud"),
            ("Photos Library.photoslibrary/originals/1.bin", "package"),
            ("Foo.app/Contents/Resources/r.bin", "package"),
            ("Project.xcodeproj/blob.bin", "package"),
            (".ssh/blob.bin", "hidden"),
            ("Win.utm/disk.bin", "package"),
        ] {
            let c = copy(&r, s);
            assert_eq!(c.area, area, "{s}");
            assert!(c.locked.is_some() && c.caution.is_none(), "{s} must be locked: {c:?}");
        }
        // the user's own files come first
        assert!(g.copies[0].area == "user" && g.copies[1].area == "user");
        // 6 removable copies, but one copy always stays → at most 6 × size here
        assert_eq!(g.total_waste, 20_000 * 6);
        assert_eq!(r.protected_only_groups, 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_copy_is_never_unlocked_where_the_delete_guard_would_refuse_it() {
        let (root, home) = scratch("guard");
        for rel in [
            "Downloads/a.bin", "Library/Keychains/k.bin", "Library/Preferences/p.bin",
            "Library/Containers/com.apple.mail/Data/x.bin", "Library/Containers/com.apple.mail/Data/Library/Caches/c.bin",
            ".aws/c.bin", ".devdisk/d.bin", "Library/Safari/s.bin",
            "Library/Application Support/AddressBook/ab.bin", "Movies/clip.fcpbundle/x.bin",
        ] {
            put(&home, rel, 4);
        }
        let r = scan_in(&home, &home).unwrap();
        let mut unlocked = 0;
        for c in r.groups.iter().flat_map(|g| g.copies.iter()) {
            let denied = guard::deny_reason(Path::new(&c.path), &home).is_some();
            if denied {
                assert!(c.locked.is_some(), "guard refuses {} but the scan offers it", c.path);
            }
            unlocked += c.locked.is_none() as u32;
        }
        assert_eq!(unlocked, 2, "only Downloads/a.bin and the Mail container cache are removable");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ordinary_looking_copies_outside_home_are_locked_where_the_guard_refuses() {
        let home = Path::new("/Users/alice");
        for p in [
            "/Users/bob/Documents/a.bin",
            "/usr/local/a.bin",
            "/Applications/notes.bin",
            "/Library/Fonts/a.bin",
            "/Volumes/Ext/.Trashes/501/a.bin",
            "/Users/alice/Documents",
        ] {
            let c = classify(Path::new(p), home);
            assert!(c.locked.is_some(), "{p} must be locked ({})", c.area);
        }
        let c = classify(Path::new("/Volumes/Ext/photos/a.bin"), home);
        assert_eq!((c.area.as_str(), c.locked), ("user", None));
    }

    #[test]
    fn groups_with_nothing_removable_are_counted_not_listed() {
        let (root, home) = scratch("protected");
        put(&home, "Applications/A.app/Contents/Resources/shared.bin", 7);
        put(&home, "Applications/B.app/Contents/Resources/shared.bin", 7);
        put(&home, "Library/Mail/V10/a.bin", 8);
        put(&home, "Library/Mobile Documents/x/a.bin", 8);
        let r = scan_in(&home, &home).unwrap();
        assert!(r.groups.is_empty(), "{:#?}", all_paths(&r));
        assert_eq!(r.protected_only_groups, 2);
        assert_eq!(r.total_waste, 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn version_control_dependency_trees_and_the_trash_are_not_scanned() {
        let (root, home) = scratch("skip");
        put(&home, "Downloads/keep-1.bin", 9);
        put(&home, "Downloads/keep-2.bin", 9);
        for rel in ["dev/app/node_modules/pkg/blob.bin", "dev/app/.git/objects/blob.bin", ".Trash/old.bin"] {
            put(&home, rel, 9);
        }
        let r = scan_in(&home, &home).unwrap();
        let listed = all_paths(&r);
        assert_eq!(listed.len(), 2, "unexpected candidates: {listed:#?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn files_that_share_a_first_block_but_differ_later_are_not_duplicates() {
        let (root, home) = scratch("tail");
        let mut a = vec![1u8; 300_000];
        let b = a.clone();
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        std::fs::write(home.join("Downloads/same-1.bin"), &b).unwrap();
        std::fs::write(home.join("Downloads/same-2.bin"), &b).unwrap();
        *a.last_mut().unwrap() = 2; // identical for 299,999 bytes
        std::fs::write(home.join("Downloads/differs-at-end.bin"), &a).unwrap();
        let r = scan_in(&home, &home).unwrap();
        assert_eq!(r.groups.len(), 1);
        let listed = all_paths(&r);
        assert_eq!(listed.len(), 2, "{listed:#?}");
        assert!(listed.iter().all(|p| p.contains("same-")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_cancelled_scan_returns_nothing() {
        let (root, home) = scratch("cancel");
        for i in 0..200 {
            put(&home, &format!("Downloads/f{i}.bin"), 3);
        }
        let h = home.clone();
        let res = scan_ctl::run("t-dups-cancel", None, || {
            assert!(scan_ctl::cancel("t-dups-cancel"));
            scan_in(&h, &h)
        });
        assert_eq!(res.unwrap_err().to_string(), scan_ctl::CANCELLED_MSG);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn hard_links_are_one_file_and_symlinks_are_ignored() {
        let (root, home) = scratch("links");
        let a = put(&home, "Downloads/a.bin", 3);
        std::fs::hard_link(&a, home.join("Downloads/hard.bin")).unwrap();
        std::os::unix::fs::symlink(&a, home.join("Downloads/sym.bin")).unwrap();
        let r = scan_in(&home, &home).unwrap();
        assert!(r.groups.is_empty(), "links reported as duplicates: {:#?}", all_paths(&r));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_scan_root_with_a_skip_word_in_its_path_still_works() {
        let (root, home) = scratch("rootname");
        // the root lives under folders literally named "target" and "node_modules"
        let scan_root = home.join("target/node_modules/photos");
        put(&home, "target/node_modules/photos/a.bin", 5);
        put(&home, "target/node_modules/photos/sub/b.bin", 5);
        let r = scan_in(&scan_root, &home).unwrap();
        assert_eq!(r.groups.len(), 1, "skip rules must apply below the root only");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn folders_that_merely_contain_a_skip_word_are_scanned() {
        let (root, home) = scratch("substr");
        put(&home, "Documents/targets/a.bin", 6);
        put(&home, "Documents/my.gitbook/b.bin", 6);
        let r = scan_in(&home, &home).unwrap();
        assert_eq!(all_paths(&r).len(), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn groups_with_equal_hash_but_different_size_cannot_collide() {
        let (root, home) = scratch("keys");
        put(&home, "Downloads/a1.bin", 1);
        put(&home, "Downloads/a2.bin", 1);
        let r = scan_in(&home, &home).unwrap();
        assert!(r.groups[0].hash.starts_with("20000-"));
        let _ = std::fs::remove_dir_all(root);
    }
}
