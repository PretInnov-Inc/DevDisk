/// Shared helpers for the inventory scanner modules.

use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use walkdir::WalkDir;
use chrono::{DateTime, Local};
use crate::types::CleanableEntry;

/// Bytes a file really occupies on disk. Unlike `len()` this is honest for
/// sparse files (a 60 GB disk image that uses 8 GB) and for iCloud files that
/// are not downloaded (0 — removing them frees nothing locally).
pub fn allocated_size(meta: &std::fs::Metadata) -> u64 {
    meta.blocks().saturating_mul(512)
}

/// True for an iCloud/File Provider placeholder whose content is not on this
/// Mac. Reading one forces a download; deleting one deletes it from the cloud.
pub fn is_dataless(meta: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt as MacMetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    meta.st_flags() & SF_DATALESS != 0
}

/// Disk space used by `path` (file or directory tree). Never follows
/// symlinks — not even when `path` itself is one — and counts a hard-linked
/// file once.
pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return if meta.is_file() { allocated_size(&meta) } else { 0 };
    }
    let mut seen_links: HashSet<(u64, u64)> = HashSet::new();
    WalkDir::new(path)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        // a cancelled scan stops measuring; scan_ctl discards the partial sum
        .take_while(|_| !crate::scan_ctl::cancelled())
        .filter_map(|e| e.ok())
        .inspect(|e| crate::scan_ctl::tick(e.path()))
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.nlink() <= 1 || seen_links.insert((m.dev(), m.ino())))
        .map(|m| allocated_size(&m))
        .sum()
}

/// `items.map(f)` on a few threads, results in order. Measuring folders is
/// mostly waiting for the disk. The threads belong to the running scan, so
/// progress and cancelling work; cancelled, the rest is left out.
pub fn measure_all<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    const THREADS: usize = 4;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let scan = crate::scan_ctl::share();
    let work = || {
        scan.enter(|| {
            let mut mine = Vec::new();
            while !crate::scan_ctl::cancelled() {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                mine.push((i, f(item)));
            }
            mine
        })
    };
    let mut all: Vec<(usize, R)> = std::thread::scope(|threads| {
        let workers: Vec<_> = (0..THREADS.min(items.len())).map(|_| threads.spawn(work)).collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, r)| r).collect()
}

/// Format a path's modification time as "YYYY-MM-DD".
pub fn fmt_mtime(path: &Path) -> Option<String> {
    let dt: DateTime<Local> = std::fs::symlink_metadata(path).ok()?.modified().ok()?.into();
    Some(dt.format("%Y-%m-%d").to_string())
}

/// Build a CleanableEntry for a directory or file. Returns None when it does
/// not exist, is empty, or is a symlink (a link is not junk with a size).
pub fn entry(path: &Path, label: &str) -> Option<CleanableEntry> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    let size = dir_size(path);
    if size == 0 {
        return None;
    }
    Some(CleanableEntry {
        id: path.to_string_lossy().to_string(),
        path: path.to_string_lossy().to_string(),
        label: label.to_string(),
        size,
        last_modified: fmt_mtime(path),
        caution: None,
        in_use: None,
    })
}

/// Like `entry`, flagged as not freely reversible.
pub fn entry_with_caution(path: &Path, label: &str, caution: &str) -> Option<CleanableEntry> {
    entry(path, label).map(|mut e| {
        e.caution = Some(caution.to_string());
        e
    })
}

/// Note on each entry whether a running app or process depends on it.
pub fn mark_in_use(entries: &mut [CleanableEntry], busy: &super::in_use::InUse) {
    for e in entries {
        e.in_use = busy.reason(Path::new(&e.path));
    }
}

/// Scan immediate children of `dir`, returning CleanableEntry for each.
pub fn scan_children(dir: &Path, label_prefix: &str) -> Vec<CleanableEntry> {
    std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_string_lossy().to_string();
            let label = format!("{} — {}", label_prefix, name);
            self::entry(&p, &label)
        })
        .collect()
}

/// True if any path component BELOW `root` equals one of `names`
/// (ASCII case-insensitive). Matching whole components — never substrings —
/// means a folder called "targets" or a scan root that itself lives under
/// "node_modules" is not skipped by accident.
pub fn has_component_below(path: &Path, root: &Path, names: &[&str]) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components().any(|c| {
        let c = c.as_os_str().to_string_lossy();
        names.iter().any(|n| c.eq_ignore_ascii_case(n))
    })
}

/// True if the final component is hidden (starts with a dot).
pub fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .map(|n| n.to_string_lossy().starts_with('.'))
        .unwrap_or(false)
}

/// True if `path` is inside (or is) the home folder's cloud-synced areas.
pub fn is_cloud_path(path: &Path, home: &Path) -> bool {
    path.starts_with(home.join("Library/CloudStorage"))
        || path.starts_with(home.join("Library/Mobile Documents"))
}

/// Absolute prefixes that full-system ("/") scans must skip:
/// the sealed system snapshot, virtual filesystems, firmlink duplicates,
/// and binary directories that can never hold user-cleanable data.
pub const SYSTEM_SKIP_PREFIXES: &[&str] = &[
    "/System",      // sealed snapshot (read-only) + /System/Volumes firmlinks
    "/dev",
    "/private/var/db",
    "/private/var/folders",
    "/private/var/vm",
    "/Network",
    "/cores",
    "/bin", "/sbin",
    "/usr/bin", "/usr/sbin", "/usr/lib", "/usr/libexec",
    "/usr/share", "/usr/standalone",
];

/// Resolve "~" / "$HOME" and validate; returns canonical scan root.
pub fn resolve_root(root: &str) -> anyhow::Result<std::path::PathBuf> {
    let path = if root == "~" || root == "$HOME" {
        dirs::home_dir().ok_or_else(|| anyhow::anyhow!("No home dir"))?
    } else if let Some(rest) = root.strip_prefix("~/") {
        dirs::home_dir()
            .ok_or_else(|| anyhow::anyhow!("No home dir"))?
            .join(rest)
    } else {
        std::path::PathBuf::from(root)
    };
    if !path.is_absolute() {
        anyhow::bail!("Scan root must be an absolute path (or ~): {}", path.display());
    }
    // Canonical form: real case, no symlinked prefix — so paths reported by a
    // scan are the same paths the delete guard will see.
    let path = path
        .canonicalize()
        .map_err(|_| anyhow::anyhow!("Path does not exist: {}", path.display()))?;
    if !path.is_dir() {
        anyhow::bail!("Scan root is not a folder: {}", path.display());
    }
    Ok(path)
}

/// True if `path` must be skipped during a scan rooted at `scan_root`.
/// When scanning "/", also skips /Volumes (externals get scanned explicitly)
/// and Time Machine snapshots are always skipped.
pub fn is_system_skip(path: &Path, scan_root: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.contains("com.apple.TimeMachine") {
        return true;
    }
    let root_is_slash = scan_root == Path::new("/");
    if root_is_slash {
        if s.starts_with("/Volumes/") || s == "/Volumes" {
            return true;
        }
        if SYSTEM_SKIP_PREFIXES.iter().any(|p| path.starts_with(p)) {
            return true;
        }
    }
    false
}

/// Map a file extension to a friendly type category string.
pub fn file_type_from_ext(ext: &str) -> &'static str {
    match ext.to_lowercase().as_str() {
        "mp4" | "mov" | "mkv" | "avi" | "m4v" | "wmv" | "flv" | "webm" | "m2ts" | "mts" => "video",
        "jpg" | "jpeg" | "png" | "gif" | "heic" | "tiff" | "raw" | "bmp" | "psd" => "image",
        "zip" | "tar" | "gz" | "bz2" | "7z" | "rar" | "dmg" | "pkg" | "iso" | "img" => "archive",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pages" | "numbers" | "key" => {
            "document"
        }
        "app" => "app",
        "vmdk" | "vdi" | "vhd" | "vhdx" | "ova" | "qcow2" | "utm" | "vmwarevm" | "pvm" | "sparsebundle"
        | "sparseimage" => "vm",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "devdisk-utils-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    #[test]
    fn skip_matching_is_by_whole_component_below_the_root() {
        let root = Path::new("/Volumes/Dev/node_modules-archive/target-practice");
        // the root's own name must never cause a skip
        assert!(!has_component_below(root, root, &["target", "node_modules"]));
        assert!(!has_component_below(&root.join("targets/a.txt"), root, &["target"]));
        assert!(!has_component_below(&root.join("my.git/a"), root, &[".git"]));
        assert!(has_component_below(&root.join("app/target/debug/x"), root, &["target"]));
        assert!(has_component_below(&root.join("app/Node_Modules/x"), root, &["node_modules"]));
    }

    #[test]
    fn system_skip_is_by_component_too() {
        let root = Path::new("/");
        assert!(is_system_skip(Path::new("/System/Library"), root));
        assert!(is_system_skip(Path::new("/usr/bin"), root));
        assert!(is_system_skip(Path::new("/Volumes/X"), root));
        // "/Systematic" and "/developer" merely share a prefix string
        assert!(!is_system_skip(Path::new("/Systematic/data"), root));
        assert!(!is_system_skip(Path::new("/developer/x"), root));
        assert!(!is_system_skip(Path::new("/usr/binaries"), root));
        // not a root scan → only Time Machine is skipped
        assert!(!is_system_skip(Path::new("/usr/bin"), Path::new("/usr")));
    }

    #[test]
    fn dir_size_does_not_follow_symlinks_or_double_count_hard_links() {
        let d = scratch("size");
        let big = d.join("outside-big");
        std::fs::write(&big, vec![7u8; 400_000]).unwrap();

        let tree = d.join("tree");
        std::fs::create_dir_all(tree.join("sub")).unwrap();
        std::fs::write(tree.join("sub/a"), vec![1u8; 100_000]).unwrap();
        std::fs::hard_link(tree.join("sub/a"), tree.join("sub/a-link")).unwrap();
        std::os::unix::fs::symlink(&big, tree.join("link-to-big")).unwrap();
        std::os::unix::fs::symlink(&d, tree.join("link-to-parent")).unwrap();

        let size = dir_size(&tree);
        assert!(size >= 100_000, "must count the real file: {size}");
        assert!(size < 200_000, "hard link or symlink target was counted: {size}");

        // a symlink given directly is not followed either
        assert_eq!(dir_size(&tree.join("link-to-parent")), 0);
        assert_eq!(dir_size(&d.join("missing")), 0);
        // a plain file reports its own usage
        assert!(dir_size(&big) >= 400_000);

        // and a symlink never becomes a cleanable entry
        assert!(entry(&tree.join("link-to-big"), "x").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sparse_files_report_real_usage_not_apparent_length() {
        let d = scratch("sparse");
        let f = d.join("sparse.img");
        let file = std::fs::File::create(&f).unwrap();
        file.set_len(512 * 1024 * 1024).unwrap(); // 512 MB apparent, nothing written
        drop(file);
        let meta = std::fs::metadata(&f).unwrap();
        assert_eq!(meta.len(), 512 * 1024 * 1024);
        assert!(allocated_size(&meta) < 4 * 1024 * 1024, "sparse file counted at full length");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn measure_all_keeps_the_order_and_misses_nothing() {
        let n: Vec<usize> = (0..200).collect();
        assert_eq!(measure_all(&n, |x| x * 2), n.iter().map(|x| x * 2).collect::<Vec<_>>());
        assert!(measure_all(&[] as &[u8], |x| *x).is_empty());
    }

    #[test]
    fn scan_roots_must_be_real_absolute_folders() {
        assert!(resolve_root("relative/path").is_err());
        assert!(resolve_root("").is_err());
        assert!(resolve_root("/definitely/not/here").is_err());
        assert!(resolve_root("/etc/hosts").is_err(), "a file is not a scan root");
        assert!(resolve_root("~").is_ok());
        // symlinked roots come back canonical
        assert_eq!(resolve_root("/tmp").unwrap(), PathBuf::from("/private/tmp"));
    }
}
