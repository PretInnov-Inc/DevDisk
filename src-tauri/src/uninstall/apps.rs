/// Which apps are installed, and by which identifiers each can be recognised.
///
/// An app's name proves little: "Codex", "Notes" or "Electron" can be several
/// things at once. What does prove ownership is written inside the app itself:
/// its bundle identifier, those of the helpers it carries, and the shared
/// folders its code signature entitles it to. All of that is read here.

use crate::proc::run_with_timeout;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Default)]
pub struct App {
    pub path: PathBuf,
    pub name: String,
    pub version: String,
    /// As written in the app, for asking macOS about it.
    pub bundle_id: String,
    pub team: String,
    /// Lowercase: the app's own id first, then those of what it carries.
    pub ids: BTreeSet<String>,
    /// Names its folders may carry (lowercase).
    pub names: BTreeSet<String>,
    /// Shared folders named in its code signature (lowercase).
    pub groups: BTreeSet<String>,
    /// Extensions macOS itself keeps running (antivirus, VPN, camera).
    pub system_extensions: Vec<String>,
    pub app_store: bool,
    /// Homebrew's record of it, if Homebrew installed it.
    pub cask: Option<PathBuf>,
}

impl App {
    pub fn main_id(&self) -> String {
        self.bundle_id.to_lowercase()
    }
}

/// Components that thousands of unrelated apps carry. Their identifiers say
/// nothing about whose data a folder is.
const COMMON_PARTS: &[&str] = &[
    "com.apple", "org.sparkle-project", "com.github.squirrel", "com.github.electron", "com.electron.helper",
    "org.chromium", "com.google.keystone", "com.google.googleupdater", "com.plausiblelabs", "org.qt-project",
    "org.python", "com.breakpad", "com.crashlytics", "io.sentry", "com.microsoft.autoupdate", "com.microsoft.errorreporting", "org.cef",
];

pub fn is_common_part(id: &str) -> bool {
    let id = id.to_lowercase();
    COMMON_PARTS.iter().any(|c| id == *c || id.strip_prefix(c).map(|r| r.starts_with('.')).unwrap_or(false))
}

/// Reads like `com.vendor.app`, and can be used as a file name.
pub fn plausible_id(id: &str) -> bool {
    (5..=155).contains(&id.len())
        && id.contains('.')
        && !id.starts_with('.')
        && !id.ends_with('.')
        && !id.contains("..")
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

// ── Finding apps ──────────────────────────────────────────────────────────────

/// The folders people install apps into, on every drive that can be changed.
pub fn app_folders(home: &Path) -> Vec<PathBuf> {
    let mut out = vec![PathBuf::from("/Applications"), home.join("Applications")];
    for v in crate::system::get_volumes() {
        if v.role == "data" {
            out.push(Path::new(&v.mount).join("Applications"));
        }
    }
    out.retain(|p| std::fs::symlink_metadata(p).map(|m| m.is_dir()).unwrap_or(false));
    out
}

/// Apps in `folder`, also inside plain sub-folders ("Utilities", "Python 3.12"),
/// never inside another app. Links are left out: they are not the app.
pub fn apps_in(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut walk = walkdir::WalkDir::new(folder).max_depth(3).follow_links(false).into_iter();
    while let Some(next) = walk.next() {
        let Ok(e) = next else { continue };
        if !e.file_type().is_dir() || e.depth() == 0 {
            continue;
        }
        if e.path().extension().map(|x| x.eq_ignore_ascii_case("app")).unwrap_or(false) {
            out.push(e.path().to_path_buf());
            walk.skip_current_dir();
        } else if e.file_name().to_string_lossy().contains('.') {
            walk.skip_current_dir(); // some other kind of bundle
        }
    }
    out
}

/// Every app in the usual folders.
pub fn installed(home: &Path) -> Vec<Arc<App>> {
    let paths: Vec<PathBuf> = app_folders(home).iter().flat_map(|f| apps_in(f)).collect();
    read_all(&paths)
}

/// Apps outside the usual folders that Spotlight knows. They cannot be
/// uninstalled here, but their data must not be taken for someone else's.
pub fn elsewhere(known: &[Arc<App>]) -> Vec<Arc<App>> {
    let mut cmd = Command::new("/usr/bin/mdfind");
    cmd.arg("kMDItemContentType == 'com.apple.application-bundle'");
    let found = run_with_timeout(cmd, Duration::from_secs(8)).map(|o| o.stdout).unwrap_or_default();
    let paths: Vec<PathBuf> = found
        .lines()
        .map(PathBuf::from)
        .filter(|p| !p.starts_with("/System") && !p.starts_with("/Library/Developer"))
        .filter(|p| !p.ancestors().skip(1).any(|a| a.extension().map(|x| x == "app").unwrap_or(false)))
        .filter(|p| !p.components().any(|c| matches!(c.as_os_str().to_str(), Some(".Trash" | ".Trashes" | ".backup"))))
        .filter(|p| !known.iter().any(|k| &k.path == p))
        .take(400)
        .collect();
    read_all(&paths)
}

fn read_all(paths: &[PathBuf]) -> Vec<Arc<App>> {
    crate::inventory::utils::measure_all(paths, |p| read(p)).into_iter().flatten().collect()
}

type Cache = HashMap<PathBuf, (SystemTime, Arc<App>)>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// What an app says about itself. Remembered until the app changes.
pub fn read(path: &Path) -> Option<Arc<App>> {
    let plist = path.join("Contents/Info.plist");
    let changed = std::fs::metadata(&plist).and_then(|m| m.modified()).ok()?;
    if let Some((at, app)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().get(path) {
        if *at == changed {
            return Some(app.clone());
        }
    }
    let app = Arc::new(read_now(path)?);
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default()
        .insert(path.to_path_buf(), (changed, app.clone()));
    Some(app)
}

/// An app read earlier that has been deleted since.
pub fn remembered(path: &Path) -> Option<Arc<App>> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(path).map(|(_, a)| a.clone())
}

fn read_now(path: &Path) -> Option<App> {
    let info = plist::Value::from_file(path.join("Contents/Info.plist")).ok()?;
    let info = info.as_dictionary()?;
    let text = |k: &str| info.get(k).and_then(|v| v.as_string()).unwrap_or_default().trim().to_string();
    let bundle_id = text("CFBundleIdentifier");
    let stem = path.file_stem()?.to_string_lossy().to_string();

    let mut app = App { path: path.to_path_buf(), name: stem.clone(), bundle_id, ..Default::default() };
    app.version = [text("CFBundleShortVersionString"), text("CFBundleVersion")]
        .into_iter()
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    if plausible_id(&app.bundle_id) {
        app.ids.insert(app.main_id());
    }
    for n in [&stem, &text("CFBundleName"), &text("CFBundleDisplayName"), &text("CFBundleExecutable")] {
        add_name(&mut app.names, n);
    }
    // helpers that are installed with administrator rights carry their own id
    if let Some(d) = info.get("SMPrivilegedExecutables").and_then(|v| v.as_dictionary()) {
        app.ids.extend(d.keys().filter(|k| plausible_id(k) && !is_common_part(k)).map(|k| k.to_lowercase()));
    }

    let inside = carried(path);
    for part in &inside {
        let Some(id) = part_id(part) else { continue };
        let ext = part.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ext == "systemextension" {
            app.system_extensions.push(id.clone());
        }
        if plausible_id(&id) && !is_common_part(&id) {
            app.ids.insert(id.to_lowercase());
            // Docker.app carries "Docker Desktop.app", whose folder has that name
            let name = part.file_stem().unwrap_or_default().to_string_lossy().to_string();
            if ext == "app" && !name.to_lowercase().contains("helper") && !name.to_lowercase().contains("updat") {
                add_name(&mut app.names, &name);
            }
        }
    }

    let (team, groups) = signature(path);
    app.team = team;
    app.groups = groups;
    for part in inside.iter().filter(|p| p.extension().map(|e| e == "appex").unwrap_or(false)).take(12) {
        app.groups.extend(signature(part).1);
    }
    app.app_store = path.join("Contents/_MASReceipt").exists();
    app.cask = cask_of(path);
    Some(app)
}

fn add_name(names: &mut BTreeSet<String>, name: &str) {
    let n = name.trim().to_lowercase();
    if !n.is_empty() && !n.contains('/') && !n.contains(':') && !n.starts_with('.') {
        names.insert(n);
    }
}

/// Apps, extensions and services packed inside an app.
fn carried(app: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut walk = walkdir::WalkDir::new(app.join("Contents")).max_depth(8).follow_links(false).into_iter();
    while let Some(next) = walk.next() {
        let Ok(e) = next else { continue };
        if !e.file_type().is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy();
        // Xcode's "Developer" alone holds a million files and other people's apps
        if matches!(name.as_ref(), "_CodeSignature" | "Developer" | "node_modules" | "Headers") || name.ends_with(".lproj") {
            walk.skip_current_dir();
            continue;
        }
        let ext = e.path().extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        if matches!(ext.as_str(), "app" | "appex" | "xpc" | "systemextension") {
            out.push(e.path().to_path_buf());
        }
    }
    out
}

pub fn part_id(part: &Path) -> Option<String> {
    let v = plist::Value::from_file(part.join("Contents/Info.plist")).ok()?;
    v.as_dictionary()?.get("CFBundleIdentifier")?.as_string().map(str::to_string)
}

/// Who signed it, as macOS knows them.
pub fn team_of(path: &Path) -> String {
    signature(path).0
}

/// Team id and shared folders from the code signature.
fn signature(path: &Path) -> (String, BTreeSet<String>) {
    let mut cmd = Command::new("/usr/bin/codesign");
    cmd.args(["-d", "-vv", "--entitlements", "-", "--xml"]).arg(path);
    let Ok(out) = run_with_timeout(cmd, Duration::from_secs(10)) else { return Default::default() };
    let team = out
        .stderr
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .filter(|t| *t != "not set")
        .unwrap_or_default()
        .to_string();
    (team, groups_in(&out.stdout))
}

fn groups_in(entitlements: &str) -> BTreeSet<String> {
    let start = entitlements.find("<?xml").or_else(|| entitlements.find("<plist")).unwrap_or(0);
    plist::Value::from_reader_xml(entitlements[start..].as_bytes())
        .ok()
        .and_then(|v| v.into_dictionary())
        .and_then(|d| d.get("com.apple.security.application-groups").and_then(|v| v.as_array()).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_string())
        .map(str::to_lowercase)
        .filter(|g| !g.contains("com.apple.") && !g.contains('/') && !g.contains('*') && g.len() > 4)
        .collect()
}

/// Homebrew keeps a folder per app it installed, with a link to the app.
fn cask_of(app: &Path) -> Option<PathBuf> {
    let name = app.file_name()?;
    ["/opt/homebrew/Caskroom", "/usr/local/Caskroom"].iter().find_map(|room| {
        std::fs::read_dir(room).ok()?.flatten().map(|e| e.path()).find(|token| {
            std::fs::read_dir(token).into_iter().flatten().flatten().any(|v| {
                std::fs::read_link(v.path().join(name)).map(|to| to == app).unwrap_or(false)
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frameworks_shared_by_many_apps_identify_nobody() {
        for id in ["org.sparkle-project.Sparkle.Updater", "com.github.Electron", "com.github.Electron.helper", "com.apple.Safari"] {
            assert!(is_common_part(id), "{id}");
        }
        for id in ["com.electron.dockerdesktop", "com.github.electronics", "com.google.Chrome", "com.applegate.app"] {
            assert!(!is_common_part(id), "{id}");
        }
    }

    #[test]
    fn shared_folders_come_from_the_signature() {
        let xml = r#"<?xml version="1.0"?><plist version="1.0"><dict><key>com.apple.security.application-groups</key>
          <array><string>ABCDE12345.com.v.App</string><string>group.com.apple.notes</string><string>*</string></array></dict></plist>"#;
        assert_eq!(groups_in(xml).into_iter().collect::<Vec<_>>(), vec!["abcde12345.com.v.app"]);
        assert!(groups_in("").is_empty() && groups_in("garbage").is_empty());
    }
}
