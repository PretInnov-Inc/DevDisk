/// Inventory orchestrator — §3 of the spec.
/// Runs mo analyze across all §3.1 roots, normalises entries, enriches with
/// bundle resolution + orphan + cache-catalog tagging, and emits §3.4 contract.

pub mod artifacts;
pub mod bundle_resolve;
pub mod cache_catalog;
pub mod disk_tree;
pub mod duplicates;
pub mod in_use;
pub mod large_files;
pub mod orphans;
pub mod system_scan;
pub mod user_scan;
pub mod utils;
pub mod volume_scan;

use crate::mole;
use crate::types::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Build the full §3.4 inventory. All mole calls are synchronous; callers that
/// need async should use `tokio::task::spawn_blocking`.
pub fn build_inventory() -> anyhow::Result<Inventory> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Cannot locate home dir"))?;

    use crate::scan_ctl::{check, phase};
    phase("Listing volumes and installed apps");
    // ── Step 1: Volumes from mo status ────────────────────────────────────────
    let volumes = collect_volumes();

    // ── Step 2: Installed apps ───────────────────────────────────────────────
    // An empty list must not pass for "nothing is installed": every app's data
    // would then look like the leftover of a removed one.
    let mut warnings: Vec<String> = Vec::new();
    let mut apps = crate::uninstall::apps::installed(&home);
    if apps.is_empty() {
        warnings.push("The list of installed apps could not be read, so leftovers were not looked for.".into());
    } else {
        apps.extend(crate::uninstall::apps::elsewhere(&apps));
    }
    let busy = in_use::snapshot();
    // helpers inside an app keep data of their own
    let installed_bundle_ids: HashSet<String> = apps.iter().flat_map(|a| a.ids.iter().cloned()).collect();
    let installed_names: HashSet<String> = apps.iter().map(|a| a.name.clone()).collect();

    // Project build folders are the slow part. Every drive gets its own thread
    // and starts now, while the rest is being measured.
    let canon_home = home.canonicalize().unwrap_or_else(|_| home.clone());
    let project_jobs: Vec<_> = artifacts::search_roots(&canon_home)
        .into_iter()
        .map(|root| {
            let (scan, home, busy) = (crate::scan_ctl::share(), canon_home.clone(), busy.clone());
            std::thread::spawn(move || scan.enter(|| artifacts::find_in(&root, &home, &busy)))
        })
        .collect();

    check()?;
    phase("Measuring your home folder");
    // ── Step 3: Scan home dir — toolchains, project artifacts, unknowns ───────
    let home_result = mole::run_analyze(&home)?;

    check()?;
    phase("Measuring app caches");
    // ── Step 4: Scan ~/Library/Caches — app caches ────────────────────────────
    let caches_path = home.join("Library/Caches");
    let caches_result = mole::run_analyze(&caches_path).ok();

    check()?;
    phase("Matching caches to applications");
    // ── Step 5: names for cache folders that carry a bundle id ────────────────
    let names_by_id: HashMap<String, String> =
        apps.iter().flat_map(|a| a.ids.iter().map(|id| (id.clone(), a.name.clone()))).collect();

    check()?;
    phase("Measuring developer tools");
    // ── Step 6: Scan ~/Library/Developer/Xcode — Xcode toolchain dirs ─────────
    let xcode_path = home.join("Library/Developer/Xcode");
    let xcode_result = if xcode_path.exists() {
        mole::run_analyze(&xcode_path).ok()
    } else {
        None
    };

    // ── Step 7: Scan /Library/Caches — system caches ──────────────────────────
    let sys_caches_result = mole::run_analyze(Path::new("/Library/Caches")).ok();

    check()?;
    phase("Sorting what was found");
    // ── Step 9: Classify home-dir entries ─────────────────────────────────────
    let (mut toolchains, mut project_artifacts, unknown_from_home) =
        classify_home_entries(&home_result);
    // ~/.cache is listed child by child — it mixes throwaway caches with
    // multi-GB model downloads that must not be lumped together.
    toolchains.extend(classify_dot_cache(&home));

    // ── Step 10: Collect Xcode toolchain entries ───────────────────────────────
    let mut all_toolchains = toolchains;
    if let Some(xr) = &xcode_result {
        let xcode_tools = classify_xcode_entries(xr);
        all_toolchains.extend(xcode_tools);
    }

    // ── Step 11: App caches from ~/Library/Caches ─────────────────────────────
    let app_caches = collect_app_caches(
        &caches_result,
        &sys_caches_result,
        &names_by_id,
        &busy,
    );

    check()?;
    phase("Looking for leftovers of removed apps");
    // ── Step 13: Orphan detection ─────────────────────────────────────────────
    let orphans = collect_orphans(&installed_bundle_ids, &installed_names);

    // ── Step 14: Unknown large files from mole's large_files ──────────────────
    let mut unknown = unknown_from_home;
    collect_large_file_unknowns(&home_result, &mut unknown, &all_toolchains);

    // ── Step 15: Project artifacts — verified build output, on every disk ──
    phase("Looking for project build folders on every drive");
    for job in project_jobs {
        match job.join() {
            Ok(found) => project_artifacts.extend(found),
            Err(_) => warnings.push("One drive could not be searched for project build folders.".into()),
        }
    }
    check()?;

    // Never offer what the delete guard would refuse anyway.
    let xcode: Vec<_> = system_scan::xcode_data(&canon_home, &busy)
        .into_iter()
        .filter(|e| crate::actions::guard::deny_reason(Path::new(&e.path), &canon_home).is_none())
        .collect();
    let removable = |p: &str| crate::actions::guard::deny_reason(Path::new(p), &canon_home).is_none();
    let all_toolchains: Vec<ToolchainEntry> = all_toolchains
        .into_iter()
        .filter(|t| t.marker.as_deref() == Some("config") || removable(&t.root))
        .collect();
    let app_caches: Vec<AppCacheEntry> = app_caches.into_iter().filter(|c| removable(&c.root)).collect();
    let orphans: Vec<OrphanEntry> = orphans.into_iter().filter(|o| o.size > 0 && removable(&o.path)).collect();
    unknown.retain(|u| removable(&u.path));
    project_artifacts.retain(|a| removable(&a.path));

    Ok(Inventory {
        scanned_at: chrono::Utc::now().to_rfc3339(),
        volumes,
        toolchains: all_toolchains,
        app_caches,
        xcode,
        project_artifacts,
        orphans,
        unknown,
        warnings,
    })
}

// ── Volume collection ─────────────────────────────────────────────────────────

fn collect_volumes() -> Vec<VolumeInfo> {
    // Use the df-based enumerator (system::get_volumes) — it sees every mounted
    // volume, including externals that `mo status` omits (/Volumes/Dev, …).
    crate::system::get_volumes()
}

// ── Home dir classification ───────────────────────────────────────────────────

fn classify_home_entries(
    home_result: &crate::mole::types::MoleAnalyzeResult,
) -> (Vec<ToolchainEntry>, Vec<ProjectArtifact>, Vec<UnknownEntry>) {
    let mut toolchains: Vec<ToolchainEntry> = Vec::new();
    let project_artifacts: Vec<ProjectArtifact> = Vec::new();
    let mut unknown: Vec<UnknownEntry> = Vec::new();

    for entry in &home_result.entries {
        if !entry.is_dir || entry.size == 0 {
            continue;
        }

        // Skip likely important top-level dirs
        if matches!(
            entry.name.as_str(),
            "Desktop" | "Documents" | "Downloads" | "Movies" | "Music" | "Pictures"
                | "Public" | "Shared" | "Library" | "Applications" | ".Trash"
                | ".config" // handle individually below
        ) {
            continue;
        }

        // Only dot-folders are tool state. A visible folder in the home root
        // is the user's own, whatever it is called: ~/go may hold source code,
        // ~/Archives, ~/models, ~/build, ~/Android are ordinary folders that
        // merely share a name with a catalog pattern.
        if !entry.name.starts_with('.') || entry.name.len() <= 1 {
            continue;
        }
        // listed child-by-child by classify_dot_cache
        if entry.name == ".cache" {
            continue;
        }

        if let Some((tool, kind, _regen_hint)) = cache_catalog::lookup(&entry.name) {
            let path = PathBuf::from(&entry.path);
            let subdirs = collect_subdirs(&path);
            let last_modified = get_last_modified(&path);
            toolchains.push(ToolchainEntry {
                tool: tool.to_string(),
                root: entry.path.clone(),
                size: entry.size,
                size_source: "mole".to_string(),
                last_used: last_modified,
                // a project-artifact pattern in the HOME root has no project
                // beside it to prove it — treat as an ordinary tool folder
                marker: Some(if kind == "project-artifact" { "toolchain" } else { kind }.to_string()),
                subdirs,
            });
        } else {
            // Unrecognised dotdir
            let path = PathBuf::from(&entry.path);
            let last_modified = get_last_modified(&path);
            unknown.push(UnknownEntry {
                path: entry.path.clone(),
                size: entry.size,
                last_modified,
            });
        }
    }

    (toolchains, project_artifacts, unknown)
}

// ── Xcode toolchain entries ───────────────────────────────────────────────────

fn classify_xcode_entries(
    result: &crate::mole::types::MoleAnalyzeResult,
) -> Vec<ToolchainEntry> {
    result
        .entries
        .iter()
        .filter(|e| e.is_dir && e.size > 0)
        .map(|e| {
            let path = PathBuf::from(&e.path);
            let subdirs = collect_subdirs(&path);
            ToolchainEntry {
                tool: format!("xcode/{}", e.name),
                root: e.path.clone(),
                size: e.size,
                size_source: "mole".to_string(),
                last_used: get_last_modified(&path),
                // the KIND (cache / config / archive / toolchain), like every
                // other toolchain entry — not the folder name
                marker: Some(cache_catalog::xcode_kind(&e.name).to_string()),
                subdirs,
            }
        })
        .collect()
}

// ── App caches ────────────────────────────────────────────────────────────────

fn collect_app_caches(
    caches_result: &Option<crate::mole::types::MoleAnalyzeResult>,
    sys_caches_result: &Option<crate::mole::types::MoleAnalyzeResult>,
    names_by_id: &HashMap<String, String>,
    busy: &in_use::InUse,
) -> Vec<AppCacheEntry> {
    let mut caches: Vec<AppCacheEntry> = Vec::new();
    for entry in [caches_result, sys_caches_result].into_iter().flatten().flat_map(|r| &r.entries) {
        if !entry.is_dir || entry.size == 0 || !cache_catalog::is_dev_cache_dir(&entry.name) {
            continue;
        }
        let Some(name) = cache_display_name(&entry.name, entry.size, names_by_id) else { continue };
        // Model weights in a cache folder are expensive to fetch again.
        let lower = entry.name.to_lowercase();
        let redownload_cost = ["ollama", "huggingface", "models"]
            .iter()
            .any(|m| lower.contains(m))
            .then(|| "network — large re-download".to_string());
        let path = PathBuf::from(&entry.path);
        caches.push(AppCacheEntry {
            name,
            root: entry.path.clone(),
            size: entry.size,
            last_used: get_last_modified(&path),
            redownload_cost,
            in_use: busy.reason(&path),
        });
    }
    caches
}

/// What to call a cache folder: the app it belongs to, or its own name.
/// None = too small to list and nobody's we know.
fn cache_display_name(folder: &str, size: u64, names_by_id: &HashMap<String, String>) -> Option<String> {
    // exact id, or "<id>.something" — com.vendor.app2 is not com.vendor.app
    let owner = names_by_id
        .iter()
        .filter(|(id, _)| crate::actions::named_after_bundle(folder, id))
        .max_by_key(|(id, _)| id.len());
    match owner {
        Some((_, name)) => Some(name.clone()),
        None if size < 5_000_000 => None,
        None => Some(folder.to_string()),
    }
}

// ── Orphan detection ──────────────────────────────────────────────────────────

fn collect_orphans(
    bundle_ids: &HashSet<String>,
    installed_names: &HashSet<String>,
) -> Vec<OrphanEntry> {
    orphans::find_orphans(bundle_ids, installed_names)
        .into_iter()
        .map(|c| OrphanEntry {
            path: c.path.to_string_lossy().to_string(),
            size: c.size,
            owner_app_present: false,
            last_modified: c.last_modified,
        })
        .collect()
}

// ── Large file unknowns ───────────────────────────────────────────────────────

/// Promote large_files from mole that aren't already covered by toolchains.
fn collect_large_file_unknowns(
    home_result: &crate::mole::types::MoleAnalyzeResult,
    unknown: &mut Vec<UnknownEntry>,
    toolchains: &[ToolchainEntry],
) {
    let known_roots: HashSet<&str> = toolchains.iter().map(|t| t.root.as_str()).collect();

    for lf in &home_result.large_files {
        // Only surface files > 500 MB that aren't under a known toolchain root
        if lf.size < 500_000_000 {
            continue;
        }
        // component-wise: "~/.gradle" must not swallow "~/.gradle-backup/…"
        let already_covered = known_roots
            .iter()
            .any(|root| Path::new(&lf.path).starts_with(root));
        if !already_covered {
            let path = PathBuf::from(&lf.path);
            let last_modified = get_last_modified(&path);
            unknown.push(UnknownEntry {
                path: lf.path.clone(),
                size: lf.size,
                last_modified,
            });
        }
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn get_last_modified(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let dt: chrono::DateTime<chrono::Utc> = modified.into();
    Some(dt.format("%Y-%m-%d").to_string())
}

/// List immediate subdirs with sizes (from filesystem, as a supplement to mole).
fn collect_subdirs(path: &Path) -> Vec<SubdirEntry> {
    let Ok(rd) = std::fs::read_dir(path) else {
        return vec![];
    };
    rd.flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .take(8) // cap to avoid too much I/O
        .map(|e| {
            let size = dir_size_approx(&e.path());
            SubdirEntry {
                path: e
                    .path()
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
                size,
            }
        })
        .collect()
}

/// Recursive dir size (capped walk). The old first-level-only approximation
/// under-reported nested App Support / toolchain dirs by orders of magnitude.
fn dir_size_approx(path: &Path) -> u64 {
    utils::dir_size(path)
}

/// ~/.cache, one entry per child folder (≥ 5 MB), tagged cache or model-weights.
fn classify_dot_cache(home: &Path) -> Vec<ToolchainEntry> {
    let root = home.join(".cache");
    let Ok(rd) = std::fs::read_dir(&root) else { return vec![] };
    rd.flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| {
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let size = utils::dir_size(&path);
            if size < 5_000_000 {
                return None;
            }
            let kind = if cache_catalog::is_model_cache_dir(&name) { "model-weights" } else { "cache" };
            Some(ToolchainEntry {
                tool: format!("cache/{name}"),
                root: path.to_string_lossy().to_string(),
                size,
                size_source: "stat".to_string(),
                last_used: get_last_modified(&path),
                marker: Some(kind.to_string()),
                subdirs: vec![],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mole::types::{MoleAnalyzeResult, MoleEntry};

    fn entry(name: &str) -> MoleEntry {
        MoleEntry { name: name.into(), path: format!("/Users/alice/{name}"), size: 900_000_000, is_dir: true }
    }

    #[test]
    fn a_cache_is_named_after_its_own_app_only() {
        let ids: HashMap<String, String> =
            [("com.vendor.app", "App"), ("com.vendor.app.pro", "App Pro")].map(|(a, b)| (a.into(), b.into())).into();
        let name = |f: &str| cache_display_name(f, 9_000_000, &ids);
        assert_eq!(name("com.vendor.app").as_deref(), Some("App"));
        assert_eq!(name("com.vendor.app.ShipIt").as_deref(), Some("App"));
        assert_eq!(name("com.vendor.app.pro.x").as_deref(), Some("App Pro"), "the longest id wins");
        assert_eq!(name("com.vendor.app2").as_deref(), Some("com.vendor.app2"));
        assert_eq!(cache_display_name("com.vendor.app2", 10, &ids), None);
    }

    #[test]
    fn visible_home_folders_are_never_classified_as_tool_data() {
        let result = MoleAnalyzeResult {
            path: "/Users/alice".into(),
            entries: ["go", "Archives", "models", "build", "dist", "target", "Android", "node_modules",
                      "DerivedData", "MyStuff", ".cargo", ".weirdtool", ".cache", ".ssh"]
                .iter().map(|n| entry(n)).collect(),
            large_files: vec![],
            total_size: 0,
            total_files: 0,
        };
        let (toolchains, artifacts, unknown) = classify_home_entries(&result);
        let roots: Vec<&str> = toolchains.iter().map(|t| t.root.as_str()).collect();
        assert_eq!(roots, vec!["/Users/alice/.cargo", "/Users/alice/.ssh"], "{roots:?}");
        assert!(artifacts.is_empty(), "home-root folders are not project artifacts");
        let unk: Vec<&str> = unknown.iter().map(|u| u.path.as_str()).collect();
        assert_eq!(unk, vec!["/Users/alice/.weirdtool"]);
        // credentials keep their config kind so the UI and policy hold them back
        assert_eq!(toolchains[1].marker.as_deref(), Some("config"));
    }
}
