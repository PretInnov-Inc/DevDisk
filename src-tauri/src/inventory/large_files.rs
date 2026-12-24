/// Large Files scanner — the biggest space consumers under a root.
///
/// Sizes are what a file really occupies on disk, so sparse disk images are
/// not overstated and iCloud placeholders (which free nothing) never appear.
/// A package such as a VM or disk-image bundle is listed as ONE item — its
/// inner files cannot be removed separately without corrupting it.

use anyhow::Result;
use std::path::Path;
use walkdir::WalkDir;
use chrono::{DateTime, Local};
use crate::actions::guard;
use crate::types::{LargeFileEntry, LargeFilesScanResult};
use super::utils::{self, file_type_from_ext};

const SKIP_NAMES: &[&str] = &[".git", "node_modules", ".Trash", ".Trashes"];
const MAX_RESULTS: usize = 200;

fn fmt_time(t: std::io::Result<std::time::SystemTime>) -> Option<String> {
    let dt: DateTime<Local> = t.ok()?.into();
    Some(dt.format("%Y-%m-%d").to_string())
}

/// A note for items that live in an app's private data.
fn caution_for(path: &Path, home: &Path) -> Option<String> {
    if path.starts_with(home.join("Library")) {
        return Some("App data — removing it can break or reset the app that owns it.".into());
    }
    None
}

fn make_entry(path: &Path, size: u64, meta: &std::fs::Metadata, home: &Path) -> LargeFileEntry {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let ext = Path::new(&name)
        .extension()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    LargeFileEntry {
        path: path.to_string_lossy().to_string(),
        name,
        size,
        file_type: file_type_from_ext(&ext).to_string(),
        last_modified: fmt_time(meta.modified()),
        last_accessed: fmt_time(meta.accessed()),
        caution: caution_for(path, home),
    }
}

pub fn scan(root: &str, min_size_mb: u64) -> Result<LargeFilesScanResult> {
    let root_path = utils::resolve_root(root)?;
    let home = guard::canonical_home().ok_or_else(|| anyhow::anyhow!("No home dir"))?;
    scan_in(&root_path, min_size_mb, &home)
}

pub fn scan_in(root_path: &Path, min_size_mb: u64, home: &Path) -> Result<LargeFilesScanResult> {
    let min_bytes = min_size_mb.saturating_mul(1_048_576);
    let mut files: Vec<LargeFileEntry> = Vec::new();

    let mut walker = WalkDir::new(root_path)
        .follow_links(false)
        .follow_root_links(false)
        .max_depth(16)
        .into_iter();

    crate::scan_ctl::phase("Looking for large files");
    while let Some(next) = walker.next() {
        crate::scan_ctl::check()?;
        let Ok(entry) = next else { continue };
        let path = entry.path();
        crate::scan_ctl::tick(path);
        let ft = entry.file_type();

        if entry.depth() > 0 && ft.is_dir() {
            if utils::has_component_below(path, root_path, SKIP_NAMES)
                || utils::is_cloud_path(path, home)
                || utils::is_system_skip(path, root_path)
            {
                walker.skip_current_dir();
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if guard::is_sealed_package_name(&name) {
                walker.skip_current_dir();
                // Installed/bundled apps are the uninstaller's job; other
                // packages are offered whole.
                if !name.ends_with(".app") && guard::deny_reason(path, home).is_none() {
                    let size = utils::dir_size(path);
                    if size >= min_bytes {
                        if let Ok(meta) = entry.metadata() {
                            files.push(make_entry(path, size, &meta, home));
                        }
                    }
                }
                continue;
            }
        }

        if !ft.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let size = utils::allocated_size(&meta);
        if size < min_bytes || size == 0 {
            continue;
        }
        // Never list what the delete guard would refuse.
        if guard::deny_reason(path, home).is_some() {
            continue;
        }
        files.push(make_entry(path, size, &meta, home));
    }

    files.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    files.truncate(MAX_RESULTS);
    let total_size = files.iter().map(|f| f.size).sum();

    Ok(LargeFilesScanResult {
        files,
        total_size,
        min_size_mb,
        root: root_path.to_string_lossy().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "devdisk-large-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(root.join("home")).unwrap();
        let root = root.canonicalize().unwrap();
        let home = root.join("home");
        (root, home)
    }
    fn put(home: &Path, rel: &str, bytes: usize) -> PathBuf {
        let p = home.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![0xAB; bytes]).unwrap();
        p
    }
    const MB: usize = 1_048_576;

    #[test]
    fn lists_big_real_files_and_hides_what_cannot_be_removed() {
        let (root, home) = scratch("basic");
        put(&home, "Movies/big.mov", 3 * MB);
        put(&home, "Movies/small.mov", MB / 2);
        put(&home, ".ssh/huge-key-archive", 3 * MB); // guarded
        put(&home, "Pictures/Photos Library.photoslibrary/originals/a.heic", 3 * MB); // sealed
        put(&home, "Applications/Foo.app/Contents/Resources/big.dat", 3 * MB); // app
        put(&home, "dev/app/node_modules/x/big.node", 3 * MB); // skipped name
        put(&home, "Library/Application Support/Docker/disk.raw", 3 * MB); // app data, flagged

        let r = scan_in(&home, 2, &home).unwrap();
        let names: Vec<&str> = r.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.contains(&"big.mov") && names.contains(&"disk.raw"));
        let raw = r.files.iter().find(|f| f.name == "disk.raw").unwrap();
        assert!(raw.caution.is_some(), "app data must carry a caution");
        assert!(r.files.iter().find(|f| f.name == "big.mov").unwrap().caution.is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_vm_package_is_one_item_not_its_inner_files() {
        let (root, home) = scratch("pkg");
        put(&home, "VMs/Ubuntu.utm/Data/disk.qcow2", 3 * MB);
        put(&home, "VMs/Ubuntu.utm/Data/efi.fd", 3 * MB);
        let r = scan_in(&home, 2, &home).unwrap();
        assert_eq!(r.files.len(), 1);
        assert_eq!(r.files[0].name, "Ubuntu.utm");
        assert_eq!(r.files[0].file_type, "vm");
        assert!(r.files[0].size >= (6 * MB) as u64);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sparse_files_do_not_masquerade_as_large() {
        let (root, home) = scratch("sparse");
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        let f = std::fs::File::create(home.join("Downloads/sparse.img")).unwrap();
        f.set_len(64 * MB as u64).unwrap();
        drop(f);
        let r = scan_in(&home, 2, &home).unwrap();
        assert!(r.files.is_empty(), "a file using no disk space was listed as large");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn symlinks_are_not_followed_and_huge_thresholds_do_not_overflow() {
        let (root, home) = scratch("links");
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("big.bin"), vec![1u8; 3 * MB]).unwrap();
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("Downloads/link")).unwrap();
        assert!(scan_in(&home, 2, &home).unwrap().files.is_empty());
        assert!(scan_in(&home, u64::MAX, &home).unwrap().files.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
