/// Uninstalling an app together with everything that is provably its own.
///
///   apps.rs    what is installed, and how each app can be recognised
///   owner.rs   which files belong to an app, with the evidence for each
///   remove.rs  quitting the app, moving things to the Trash, administrator part
///
/// The window only ever sends back paths from a plan. Before anything moves,
/// the plan is made again, and a path that is not in the new one is refused.

pub mod apps;
pub mod owner;
pub mod remove;

use apps::App;
use owner::{Item, Kept};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

/// One row of the list of apps.
#[derive(Debug, Clone, Serialize)]
pub struct AppRow {
    pub path: String,
    pub name: String,
    pub bundle_id: String,
    pub version: String,
    pub size: u64,
    pub last_opened: Option<String>,
    /// "App Store" · "Homebrew" · "Apple" · "Direct"
    pub source: String,
    pub running: bool,
    /// Why it cannot be uninstalled here.
    pub locked: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub app: AppRow,
    pub app_needs_admin: bool,
    /// The app itself is already gone; only what it left is listed.
    pub app_gone: bool,
    /// Extensions macOS keeps active. Finder must delete such an app.
    pub finder_first: Option<String>,
    /// The maker's own uninstaller, if there is one.
    pub own_uninstaller: Option<String>,
    pub notes: Vec<String>,
    pub items: Vec<Item>,
    pub kept: Vec<Kept>,
}

fn home() -> Result<PathBuf> {
    crate::actions::guard::canonical_home().context("cannot determine the home folder")
}

/// Why DevDisk will not uninstall this app, if so.
fn locked(app: &App) -> Option<String> {
    let id = app.main_id();
    if id == "com.guptaji.devdisk" || std::env::current_exe().map(|e| e.starts_with(&app.path)).unwrap_or(false) {
        return Some("This is DevDisk itself.".into());
    }
    let store_made = app.app_store || matches!(id.as_str(), "com.apple.dt.xcode" | "com.apple.playgrounds");
    if id.starts_with("com.apple.") && !store_made {
        return Some("Part of macOS.".into());
    }
    if id.is_empty() {
        return Some("This app does not say what it is (no identifier).".into());
    }
    None
}

fn row(app: &App, size: u64, running: &[(i32, PathBuf)]) -> AppRow {
    let source = match () {
        _ if app.main_id().starts_with("com.apple.") => "Apple",
        _ if app.app_store => "App Store",
        _ if app.cask.is_some() => "Homebrew",
        _ => "Direct",
    };
    AppRow {
        path: app.path.to_string_lossy().into(),
        name: app.name.clone(),
        bundle_id: app.bundle_id.clone(),
        version: app.version.clone(),
        size,
        last_opened: crate::inventory::bundle_resolve::last_opened(&app.path),
        source: source.into(),
        running: running.iter().any(|(_, p)| p.starts_with(&app.path)),
        locked: locked(app),
    }
}

/// Every app that could be uninstalled, largest first.
pub fn list() -> Result<Vec<AppRow>> {
    let apps = apps::installed(&home()?);
    let running = processes();
    let mut rows = crate::inventory::utils::measure_all(&apps, |a| {
        row(a, crate::inventory::utils::dir_size(&a.path), &running)
    });
    rows.sort_by(|a, b| b.size.cmp(&a.size).then(a.name.cmp(&b.name)));
    Ok(rows)
}

/// What removing the app at `path` would involve. Changes nothing.
pub fn plan(path: &str) -> Result<Plan> {
    let home = home()?;
    let path = Path::new(path);
    let gone = !path.exists();
    // an app deleted a moment ago in Finder is still known from the last look
    let app = if gone { apps::remembered(path) } else { apps::read(path) }.context("This app is no longer there")?;
    if !gone {
        if let Some(why) = crate::actions::guard::deny_app_bundle(path, &home) {
            bail!("{why}");
        }
    }
    plan_for(&app, gone, &home)
}

fn plan_for(app: &Arc<App>, gone: bool, home: &Path) -> Result<Plan> {
    let mut others: Vec<Arc<App>> = apps::installed(home);
    if others.is_empty() {
        bail!("the list of installed apps could not be read, so nothing can be told apart");
    }
    others.extend(apps::elsewhere(&others));
    others.retain(|o| o.path != app.path);

    let running = processes();
    let survey = owner::survey(app, &others, home, &open_files(&app.path, &running));
    let mut notes = Vec::new();
    if let Some(copy) = others.iter().find(|o| o.main_id() == app.main_id()) {
        notes.push(format!(
            "Another copy of this app is at {}. Both use the same data, so the data stays.",
            copy.path.display()
        ));
    }
    let active = if gone { vec![] } else { active_extensions(app) };
    let finder_first = (!active.is_empty()).then(|| {
        format!(
            "This app keeps a system extension active ({}). macOS only removes that when the app is deleted in Finder or by its maker's uninstaller.",
            active.join(", ")
        )
    });
    let size = if gone { 0 } else { crate::inventory::utils::dir_size(&app.path) };
    Ok(Plan {
        app: row(app, size, &running),
        app_needs_admin: !gone && owner::needs_admin(&app.path),
        app_gone: gone,
        finder_first,
        own_uninstaller: makers_uninstaller(app, &others).map(|p| p.to_string_lossy().into()),
        notes,
        items: survey.items,
        kept: survey.kept,
    })
}

fn makers_uninstaller(app: &App, others: &[Arc<App>]) -> Option<PathBuf> {
    let vendor = |a: &App| a.main_id().split('.').take(2).collect::<Vec<_>>().join(".");
    others
        .iter()
        .find(|o| {
            let n = o.name.to_lowercase().replace('-', "");
            n.contains("uninstall") && (vendor(o) == vendor(app) || (!app.team.is_empty() && o.team == app.team))
        })
        .map(|o| o.path.clone())
}

fn active_extensions(app: &App) -> Vec<String> {
    if app.system_extensions.is_empty() {
        return vec![];
    }
    let mut cmd = Command::new("/usr/bin/systemextensionsctl");
    cmd.arg("list");
    let text = crate::proc::run_with_timeout(cmd, Duration::from_secs(8)).map(|o| o.stdout).unwrap_or_default();
    app.system_extensions
        .iter()
        .filter(|id| text.lines().any(|l| l.contains(id.as_str()) && l.contains("[activated")))
        .cloned()
        .collect()
}

/// (pid, program) of everything running.
pub fn processes() -> Vec<(i32, PathBuf)> {
    let mut cmd = Command::new("/bin/ps");
    cmd.args(["-axo", "pid=,comm="]);
    crate::proc::run_with_timeout(cmd, Duration::from_secs(8))
        .map(|o| o.stdout)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (pid, program) = l.trim_start().split_once(' ')?;
            Some((pid.parse().ok()?, PathBuf::from(program.trim())))
        })
        .collect()
}

/// Files this app's own processes have open.
fn open_files(app: &Path, running: &[(i32, PathBuf)]) -> Vec<PathBuf> {
    let pids: Vec<String> = running.iter().filter(|(_, p)| p.starts_with(app)).map(|(pid, _)| pid.to_string()).collect();
    if pids.is_empty() {
        return vec![];
    }
    let mut cmd = Command::new("/usr/sbin/lsof");
    cmd.args(["-w", "-Fn", "-a", "-p", &pids.join(",")]);
    crate::proc::run_with_timeout(cmd, Duration::from_secs(10))
        .map(|o| o.stdout)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix('n'))
        .filter(|p| p.starts_with('/'))
        .map(PathBuf::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Read-only, on the apps of this Mac: no two apps may be offered the same
    /// file, and nothing of macOS may be offered at all.
    #[test]
    fn no_two_installed_apps_are_offered_the_same_file() {
        let home = home().unwrap();
        let installed = apps::installed(&home);
        let mut all = installed.clone();
        all.extend(apps::elsewhere(&installed));
        let mut owner: HashMap<String, String> = HashMap::new();
        for app in &installed {
            let others: Vec<_> = all.iter().filter(|o| o.path != app.path).cloned().collect();
            for i in owner::survey(app, &others, &home, &[]).items {
                assert!(!i.path.contains("/com.apple."), "{} is offered {}", app.name, i.path);
                if let Some(first) = owner.insert(i.path.clone(), app.name.clone()) {
                    panic!("{} is offered for both {first} and {}", i.path, app.name);
                }
            }
        }
    }

    /// Read-only overview of every plan on this Mac, for reviewing the rules:
    ///   cargo test --lib plans_of_this_mac -- --ignored --nocapture
    #[test]
    #[ignore = "prints what would be offered for every installed app"]
    fn plans_of_this_mac() {
        let home = home().unwrap();
        for app in apps::installed(&home) {
            let t = std::time::Instant::now();
            match plan_for(&app, false, &home) {
                Err(e) => println!("## {}: {e}", app.name),
                Ok(p) => {
                    println!(
                        "## {} [{}] {} {:.1}s admin={} locked={:?} finder={:?} notes={:?}",
                        app.name, app.bundle_id, p.app.source, t.elapsed().as_secs_f32(), p.app_needs_admin, p.app.locked, p.finder_first, p.notes
                    );
                    for i in p.items {
                        println!("   {} {:>7} MB {:<9} {}{}  | {}", if i.ticked { "x" } else { " " }, i.size / 1_000_000, i.kind, if i.needs_admin { "(admin) " } else { "" }, i.path.replace(home.to_str().unwrap(), "~"), if i.hidden { format!("[hidden] {}", i.reason) } else { i.reason });
                    }
                    for k in p.kept {
                        println!("   - kept {} | {}", k.path.replace(home.to_str().unwrap(), "~"), k.reason);
                    }
                }
            }
        }
    }

    #[test]
    fn devdisk_and_macos_apps_are_locked() {
        let app = |id: &str| App { bundle_id: id.into(), path: "/Applications/X.app".into(), ..Default::default() };
        assert!(locked(&app("com.guptaji.devdisk")).is_some());
        assert!(locked(&app("com.apple.Safari")).is_some());
        assert!(locked(&app("")).is_some());
        assert!(locked(&app("com.vendor.app")).is_none());
        assert!(locked(&App { app_store: true, ..app("com.apple.iWork.Keynote") }).is_none());
    }
}
