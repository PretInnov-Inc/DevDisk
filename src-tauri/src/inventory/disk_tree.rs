/// Disk space tree builder — folder sizes for the treemap / sunburst views.
///
/// Never follows symlinks: a link to another folder (or volume) would be
/// counted as if its target lived here, and would look like something big to
/// delete when removing it frees nothing.

use anyhow::Result;
use std::path::Path;
use crate::actions::guard;
use crate::types::DiskTreeNode;
use super::utils::{self, dir_size};

const MAX_CHILDREN: usize = 20;

fn node(path: &Path, size: u64, is_dir: bool, children: Vec<DiskTreeNode>) -> DiskTreeNode {
    DiskTreeNode {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string()),
        path: path.to_string_lossy().to_string(),
        size,
        is_dir,
        children,
    }
}

/// A space analyzer must add up to what is really used, so nothing is left
/// out by name: node_modules, .git and the Trash are often exactly the
/// "hidden space hogs" the user is looking for. Only cloud placeholders
/// (which occupy nothing locally) and, for a whole-disk scan, the system
/// areas are skipped.
fn should_skip(path: &Path, scan_root: &Path, home: &Path) -> bool {
    utils::is_cloud_path(path, home) || utils::is_system_skip(path, scan_root)
}

/// Build the tree up to `depth` levels. Each level keeps the 20 largest
/// children; the directory total still includes everything.
fn build_node(path: &Path, depth: u8, scan_root: &Path, home: &Path) -> DiskTreeNode {
    if crate::scan_ctl::cancelled() {
        return node(path, 0, false, vec![]); // the whole result is discarded
    }
    crate::scan_ctl::tick(path);
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return node(path, 0, false, vec![]);
    };
    if meta.file_type().is_symlink() {
        return node(path, 0, false, vec![]); // filtered out by the caller (size 0)
    }
    if !meta.is_dir() {
        let size = if meta.is_file() { utils::allocated_size(&meta) } else { 0 };
        return node(path, size, false, vec![]);
    }

    // Packages are shown as one block; their insides are not separately removable.
    let is_package = path
        .file_name()
        .map(|n| guard::is_sealed_package_name(&n.to_string_lossy()))
        .unwrap_or(false);
    if depth == 0 || (is_package && path != scan_root) {
        return node(path, dir_size(path), true, vec![]);
    }

    let mut children: Vec<DiskTreeNode> = std::fs::read_dir(path)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| !should_skip(p, scan_root, home))
        .map(|p| build_node(&p, depth - 1, scan_root, home))
        .filter(|n| n.size > 0)
        .collect();

    // Total from ALL children before truncating.
    let size: u64 = children.iter().map(|c| c.size).sum();
    children.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    children.truncate(MAX_CHILDREN);
    node(path, size, true, children)
}

pub fn scan(root: &str, depth: u8) -> Result<DiskTreeNode> {
    let path = utils::resolve_root(root)?;
    let home = guard::canonical_home().ok_or_else(|| anyhow::anyhow!("No home dir"))?;
    crate::scan_ctl::phase("Measuring folders");
    Ok(scan_in(&path, depth, &home))
}

pub fn scan_in(root: &Path, depth: u8, home: &Path) -> DiskTreeNode {
    // Cap depth at 4 to prevent huge responses
    build_node(root, depth.min(4), root, home)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symlinks_contribute_nothing_and_cannot_loop() {
        let root = std::env::temp_dir().join(format!(
            "devdisk-tree-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(root.join("scan/real")).unwrap();
        std::fs::create_dir_all(root.join("outside")).unwrap();
        let root = root.canonicalize().unwrap();
        std::fs::write(root.join("scan/real/file"), vec![1u8; 200_000]).unwrap();
        std::fs::write(root.join("outside/huge"), vec![1u8; 2_000_000]).unwrap();
        std::os::unix::fs::symlink(root.join("outside"), root.join("scan/link-out")).unwrap();
        std::os::unix::fs::symlink(root.join("scan"), root.join("scan/real/loop")).unwrap();
        std::fs::create_dir_all(root.join("scan/Thing.utm/Data")).unwrap();
        std::fs::write(root.join("scan/Thing.utm/Data/disk"), vec![1u8; 300_000]).unwrap();
        std::fs::create_dir_all(root.join("scan/node_modules/x")).unwrap();
        std::fs::write(root.join("scan/node_modules/x/blob"), vec![1u8; 300_000]).unwrap();

        let tree = scan_in(&root.join("scan"), 4, &root.join("home"));
        let names: Vec<&str> = tree.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.contains(&"real") && names.contains(&"Thing.utm"));
        // dependency folders are real disk usage and must be part of the total
        assert!(names.contains(&"node_modules"), "node_modules is space too");
        assert!(tree.size >= 800_000 && tree.size < 1_200_000, "wrong total: {}", tree.size);
        let pkg = tree.children.iter().find(|c| c.name == "Thing.utm").unwrap();
        assert!(pkg.children.is_empty(), "package insides must not be listed");
        let _ = std::fs::remove_dir_all(root);
    }
}
