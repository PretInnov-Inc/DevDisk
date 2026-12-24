/// Whose file is it? The rules that decide what an uninstall may offer.
///
/// Every candidate needs evidence, and evidence another app can also show is
/// worth nothing:
///   * "proven": carries this app's identifier, is named in its signature,
///     starts a program inside it, or is open in it right now;
///   * "likely": named exactly like this app and like no other installed app;
///   * "unsure": the name could mean something else. Never ticked.
/// Anything a second installed app has an equal claim to is not offered at
/// all; the plan says which app it is kept for.

use super::apps::{self, App};
use crate::inventory::utils;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub path: String,
    pub size: u64,
    /// app · data · container · cache · settings · log · launch · helper · record
    pub kind: String,
    pub proof: String,
    pub reason: String,
    pub ticked: bool,
    pub needs_admin: bool,
    /// macOS does not let DevDisk look inside yet, so the size is unknown.
    pub hidden: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caution: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Kept {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Proof {
    Proven,
    Likely,
    Unsure,
}

/// A folder whose entries are named after apps: (path, kind, by name too?)
struct Place {
    dir: PathBuf,
    kind: &'static str,
    by_name: bool,
}

fn places(home: &Path) -> Vec<Place> {
    let lib = home.join("Library");
    let p = |dir: PathBuf, kind, by_name| Place { dir, kind, by_name };
    let mut out = vec![
        p(lib.join("Application Support"), "data", true),
        p(lib.join("Containers"), "container", false),
        p(lib.join("Application Scripts"), "data", false),
        p(lib.join("Caches"), "cache", true),
        p(lib.join("Caches/com.crashlytics.data"), "cache", false),
        p(lib.join("Caches/com.plausiblelabs.crashreporter.data"), "cache", false),
        p(lib.join("HTTPStorages"), "cache", false),
        p(lib.join("WebKit"), "data", false),
        p(lib.join("Cookies"), "data", false),
        p(lib.join("Saved Application State"), "settings", false),
        p(lib.join("Autosave Information"), "data", false),
        p(lib.join("Preferences"), "settings", false),
        p(lib.join("Preferences/ByHost"), "settings", false),
        p(lib.join("SyncedPreferences"), "settings", false),
        p(lib.join("Logs"), "log", true),
        p("/Library/Application Support".into(), "data", true),
        p("/Library/Caches".into(), "cache", false),
        p("/Library/Logs".into(), "log", true),
        p("/Library/Preferences".into(), "settings", false),
        p("/Library/PrivilegedHelperTools".into(), "helper", false),
    ];
    if let Some(cache) = std::env::temp_dir().parent().map(|d| d.join("C")) {
        out.push(p(cache.canonicalize().unwrap_or(cache), "cache", false));
    }
    out
}

/// Folders apps create under a name nothing in the app gives away.
/// `*` at the end: every folder that starts so ("AndroidStudio2026.1").
const KNOWN: &[(&str, &[&str])] = &[
    ("com.google.chrome", &["Library/Application Support/Google/Chrome", "Library/Caches/Google/Chrome"]),
    ("com.google.chrome.canary", &["Library/Application Support/Google/Chrome Canary", "Library/Caches/Google/Chrome Canary"]),
    ("com.brave.browser", &["Library/Application Support/BraveSoftware/Brave-Browser", "Library/Caches/BraveSoftware/Brave-Browser"]),
    ("com.microsoft.edgemac", &["Library/Application Support/Microsoft Edge", "Library/Caches/Microsoft Edge"]),
    ("com.vivaldi.vivaldi", &["Library/Application Support/Vivaldi", "Library/Caches/Vivaldi"]),
    ("org.mozilla.firefox", &["Library/Application Support/Firefox", "Library/Caches/Firefox"]),
    ("com.microsoft.vscode", &["Library/Application Support/Code", ".vscode"]),
    ("com.microsoft.vscodeinsiders", &["Library/Application Support/Code - Insiders", ".vscode-insiders"]),
    ("com.todesktop.230313mzl4w4u92", &["Library/Application Support/Cursor", ".cursor"]),
    ("com.google.android.studio", &["Library/Application Support/Google/AndroidStudio*", "Library/Caches/Google/AndroidStudio*", "Library/Logs/Google/AndroidStudio*"]),
    ("com.jetbrains.intellij", &["Library/Application Support/JetBrains/IntelliJIdea*", "Library/Caches/JetBrains/IntelliJIdea*", "Library/Logs/JetBrains/IntelliJIdea*"]),
    ("com.jetbrains.pycharm", &["Library/Application Support/JetBrains/PyCharm2*", "Library/Caches/JetBrains/PyCharm2*", "Library/Logs/JetBrains/PyCharm2*"]),
    ("com.jetbrains.webstorm", &["Library/Application Support/JetBrains/WebStorm*", "Library/Caches/JetBrains/WebStorm*", "Library/Logs/JetBrains/WebStorm*"]),
    ("com.obsproject.obs-studio", &["Library/Application Support/obs-studio"]),
    ("com.docker.docker", &["Library/Application Support/Docker Desktop"]),
    ("org.libreoffice.script", &["Library/Application Support/LibreOffice"]),
];

/// Names that many things share. A folder called so is never tied to an app
/// by its name alone.
const VAGUE: &[&str] = &[
    "app", "apps", "agent", "cache", "caches", "client", "code", "common", "crashreporter", "data", "default",
    "desktop", "electron", "google", "helper", "java", "launcher", "local", "logs", "main", "microsoft", "node",
    "openai", "adobe", "plugins", "python", "server", "service", "settings", "shared", "source", "studio", "support",
    "temp", "tools", "update", "updater", "user", "web", "jetbrains", "mozilla", "chromium",
];

// ── Reading a file name ───────────────────────────────────────────────────────

/// The identifier in a file name: without the group or team in front, and
/// without `.plist`, `.savedState` and the like behind it.
fn bare(name: &str) -> String {
    let mut n = name.to_lowercase();
    for end in [".plist", ".savedstate", ".binarycookies", ".shipit", ".lockfile"] {
        if let Some(s) = n.strip_suffix(end) {
            n = s.to_string();
        }
    }
    let team = |s: &str| s.len() == 10 && s.chars().all(|c| c.is_ascii_alphanumeric());
    if let Some((first, rest)) = n.split_once('.') {
        if (team(first) && first.chars().any(|c| c.is_ascii_digit())) || first == "group" {
            n = rest.to_string();
        }
    }
    n
}

/// Separate products that extend another product's identifier:
/// `com.google.Chrome.canary` is not part of Chrome.
const EDITIONS: &[&str] = &["alpha", "beta", "canary", "dev", "developer", "nightly", "preview", "insiders", "for", "eap", "edge"];

/// How exactly `name` matches one of the app's identifiers (length of the
/// identifier; 0 = not at all). `com.v.app.widget` belongs to `com.v.app`;
/// `com.v.app2` does not.
fn id_match(app: &App, name: &str) -> usize {
    app.ids
        .iter()
        .filter(|id| {
            // "com.vendor" alone is a company, not an app
            let deep = id.matches('.').count() >= 2;
            name == id.as_str() || (deep
                    && name
                        .strip_prefix(id.as_str())
                        .and_then(|r| r.strip_prefix('.'))
                        .map(|r| !EDITIONS.contains(&r.split(['.', '-']).next().unwrap_or(r)))
                        .unwrap_or(false))
        })
        .map(|id| id.len())
        .max()
        .unwrap_or(0)
}

/// `Ok` if `name` identifies `app` better than any other; `Err` names the app
/// that has an equal or better claim.
fn owner_by_id(app: &App, others: &[Arc<App>], name: &str) -> Option<Result<(), String>> {
    let mine = id_match(app, name);
    if mine == 0 {
        return None;
    }
    let rival = others.iter().map(|o| (id_match(o, name), o)).filter(|(n, _)| *n >= mine).max_by_key(|(n, _)| *n);
    Some(match rival {
        Some((_, o)) => Err(o.name.clone()),
        None => Ok(()),
    })
}

// ── The survey ────────────────────────────────────────────────────────────────

pub struct Survey {
    pub items: Vec<Item>,
    pub kept: Vec<Kept>,
}

struct Found {
    path: PathBuf,
    kind: &'static str,
    proof: Proof,
    reason: String,
}

/// Everything on this Mac that belongs to `app`. Changes nothing.
/// `others` = every other installed app; `open` = files the app has open now.
pub fn survey(app: &App, others: &[Arc<App>], home: &Path, open: &[PathBuf]) -> Survey {
    // A helper app inside a data folder ("Steam Helper") is a part of this app.
    let part = |o: &App| {
        o.path.starts_with(home.join("Library")) && o.main_id().starts_with(&format!("{}.", app.main_id()))
    };
    let others: Vec<Arc<App>> = others.iter().filter(|o| !part(o)).cloned().collect();
    let others = others.as_slice();
    let stem = |a: &App| a.path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut found: BTreeMap<PathBuf, Found> = BTreeMap::new();
    let mut kept: Vec<Kept> = Vec::new();
    let mut add = |path: PathBuf, kind: &'static str, proof: Proof, reason: String| {
        // the best evidence wins
        if found.get(&path).map(|f| f.proof <= proof).unwrap_or(false) {
            return;
        }
        found.insert(path.clone(), Found { path, kind, proof, reason });
    };
    let mut keep = |path: &Path, reason: String| kept.push(Kept { path: path.to_string_lossy().into(), reason });

    for place in places(home) {
        for (path, name) in children(&place.dir) {
            let id = container_id(&path, &name).unwrap_or_else(|| bare(&name));
            if apps::is_common_part(&id) {
                continue;
            }
            match owner_by_id(app, others, &id) {
                Some(Ok(())) => {
                    add(path, place.kind, Proof::Proven, format!("Carries this app's identifier ({id})"));
                    continue;
                }
                Some(Err(who)) => {
                    keep(&path, format!("{who} uses the same identifier"));
                    continue;
                }
                None => {}
            }
            if !place.by_name || others.iter().any(|o| id_match(o, &id) > 0) {
                continue;
            }
            let plain = name.to_lowercase();
            if !app.names.contains(&plain) {
                continue;
            }
            let rivals: Vec<&Arc<App>> = others
                .iter()
                // an app kept inside this very folder goes with it
                .filter(|o| o.names.contains(&plain) && !o.path.starts_with(&path))
                .collect();
            // the app whose file is called exactly so comes before one that
            // merely mentions the name; still the user's call
            if !rivals.is_empty() && stem(app) == plain && rivals.iter().all(|o| stem(o) != plain) {
                add(path, place.kind, Proof::Unsure, format!("Named exactly like this app, but {} goes by that name too", rivals[0].name));
            } else if let Some(o) = rivals.first() {
                keep(&path, format!("{} has the same name", o.name));
            } else if open.iter().any(|f| f.starts_with(&path)) {
                add(path, place.kind, Proof::Proven, "This app has files open in it right now".into());
            } else if VAGUE.contains(&plain.as_str()) || plain.chars().count() < 3 {
                add(path, place.kind, Proof::Unsure, format!("Only the name matches, and “{name}” is a common name"));
            } else if other_command(&plain, app) {
                add(path, place.kind, Proof::Unsure, format!("Only the name matches, and a command-line tool is called “{plain}” too"));
            } else {
                add(path, place.kind, Proof::Likely, "Named exactly like this app, and like no other installed app".into());
            }
        }
    }

    for (id, folders) in KNOWN.iter().filter(|(id, _)| *id == app.main_id()) {
        for rel in *folders {
            for path in expand(home, rel) {
                // two versions of one app (Android Studio and its preview) share these
                match others.iter().find(|o| o.main_id().starts_with(&format!("{id}."))) {
                    Some(o) if rel.ends_with('*') => keep(&path, format!("{} may use it", o.name)),
                    _ => add(path, if rel.contains("/Caches/") { "cache" } else { "data" }, Proof::Proven, "Known folder of this app".into()),
                }
            }
        }
    }

    // Shared folders: only those this app's signature entitles it to.
    for (path, name) in children(&home.join("Library/Group Containers")) {
        let n = name.to_lowercase();
        let entitled = app.groups.contains(&n);
        if !entitled && id_match(app, &bare(&name)) == 0 {
            continue;
        }
        let rival = others.iter().find(|o| o.groups.contains(&n) || id_match(o, &bare(&name)) > id_match(app, &bare(&name)));
        match rival {
            Some(o) => keep(&path, format!("Shared with {}", o.name)),
            None if entitled => add(path, "container", Proof::Proven, "Shared folder named in this app's signature; no other installed app uses it".into()),
            None => add(path, "container", Proof::Proven, "Carries this app's identifier".into()),
        }
    }

    plug_ins(app, others, home, &mut add, &mut keep);
    launch_items(app, others, home, &mut add, &mut keep);

    for (path, name) in children(&home.join("Library/Logs/DiagnosticReports")) {
        if name.ends_with(".ips") && report_id(&path).map(|id| id == app.main_id()).unwrap_or(false) {
            add(path, "log", Proof::Proven, "Crash report of this app".into());
        }
    }
    if let Some(cask) = &app.cask {
        add(cask.clone(), "record", Proof::Proven, "Homebrew's record that it installed this app".into());
    }

    let found: Vec<Found> = found.into_values().collect();
    // a folder inside another listed folder goes with it
    let tops: HashSet<PathBuf> = found.iter().map(|f| f.path.clone()).collect();
    let found: Vec<Found> =
        found.into_iter().filter(|f| !f.path.ancestors().skip(1).any(|a| tops.contains(a))).collect();
    let mut items: Vec<Item> = utils::measure_all(&found, |f| Item {
        path: f.path.to_string_lossy().into(),
        size: utils::dir_size(&f.path),
        kind: f.kind.into(),
        proof: match f.proof {
            Proof::Proven => "proven",
            Proof::Likely => "likely",
            Proof::Unsure => "unsure",
        }
        .into(),
        reason: f.reason.clone(),
        ticked: f.proof != Proof::Unsure,
        needs_admin: needs_admin(&f.path),
        hidden: write_error(&f.path) == Some(libc::EPERM),
        caution: documents_in(&f.path),
    });
    // what the delete guard would refuse is not offered
    items.retain(|i| match crate::actions::guard::deny_app_item(Path::new(&i.path), home) {
        None => true,
        Some(why) => {
            kept.push(Kept { path: i.path.clone(), reason: why });
            false
        }
    });
    items.sort_by(|a, b| b.size.cmp(&a.size).then(a.path.cmp(&b.path)));
    kept.sort_by(|a, b| a.path.cmp(&b.path));
    kept.dedup_by(|a, b| a.path == b.path);
    Survey { items, kept }
}

fn children(dir: &Path) -> Vec<(PathBuf, String)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.path(), e.file_name().to_string_lossy().to_string()))
        .filter(|(_, n)| !n.starts_with('.'))
        .collect()
}

fn expand(home: &Path, rel: &str) -> Vec<PathBuf> {
    match rel.strip_suffix('*') {
        None => vec![home.join(rel)].into_iter().filter(|p| p.exists()).collect(),
        Some(start) => {
            let full = home.join(start);
            let (Some(dir), Some(begin)) = (full.parent(), full.file_name()) else { return vec![] };
            let begin = begin.to_string_lossy().to_string();
            children(dir).into_iter().filter(|(_, n)| n.starts_with(&begin)).map(|(p, _)| p).collect()
        }
    }
}

/// Some containers are named by a random number; a file inside says whose
/// they are.
fn container_id(path: &Path, name: &str) -> Option<String> {
    let random = name.len() == 36 && name.matches('-').count() == 4;
    if !random {
        return None;
    }
    let v = plist::Value::from_file(path.join(".com.apple.containermanagerd.metadata.plist")).ok()?;
    v.as_dictionary()?.get("MCMMetadataIdentifier")?.as_string().map(str::to_lowercase)
}

/// The first line of a crash report is JSON naming the app.
fn report_id(path: &Path) -> Option<String> {
    use std::io::BufRead;
    let mut line = String::new();
    std::io::BufReader::new(std::io::Read::take(std::fs::File::open(path).ok()?, 8192)).read_line(&mut line).ok()?;
    let v: serde_json::Value = serde_json::from_str(&line).ok()?;
    v.get("bundleID")?.as_str().map(str::to_lowercase)
}

/// A command of this name that is not simply a link into the app.
fn other_command(name: &str, app: &App) -> bool {
    crate::system::tool_flush::find_bin(name)
        .map(|p| !p.canonicalize().map(|real| real.starts_with(&app.path)).unwrap_or(false))
        .unwrap_or(false)
}

fn documents_in(path: &Path) -> Option<String> {
    let docs = path.join("Data/Documents");
    let any = std::fs::read_dir(docs).ok()?.flatten().any(|e| !e.file_name().to_string_lossy().starts_with('.'));
    any.then(|| "Holds documents you may have saved in this app.".to_string())
}

/// Why macOS would refuse a change to `path`, if it would. EACCES means the
/// item belongs to someone else; EPERM means privacy protection, which a
/// permission in System Settings lifts and an administrator password does not.
fn write_error(path: &Path) -> Option<i32> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    if unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0 {
        return None;
    }
    std::io::Error::last_os_error().raw_os_error()
}

/// Can this account move the item itself, or does it take an administrator?
pub fn needs_admin(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // moving a folder also changes the folder itself
    let foreign_dir = std::fs::symlink_metadata(path)
        .map(|m| m.is_dir() && m.uid() != unsafe { libc::getuid() })
        .unwrap_or(false);
    let blocked = |p: &Path| write_error(p) == Some(libc::EACCES);
    path.parent().map(blocked).unwrap_or(true) || (foreign_dir && write_error(path).is_some())
}

// ── Plug-ins and drivers ──────────────────────────────────────────────────────

/// Where installers put parts of an app that other programs load.
fn plug_in_folders(home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = ["Audio/Plug-Ins/HAL", "Audio/Plug-Ins/Components", "CoreMediaIO/Plug-Ins/DAL", "Extensions"]
        .iter()
        .map(|d| Path::new("/Library").join(d))
        .collect();
    for d in ["Internet Plug-Ins", "QuickLook", "PreferencePanes", "Screen Savers", "Input Methods", "Services", "Spotlight"] {
        out.push(Path::new("/Library").join(d));
        out.push(home.join("Library").join(d));
    }
    out.push("/Library/PrivilegedHelperTools".into());
    out
}

fn plug_ins(
    app: &App,
    others: &[Arc<App>],
    home: &Path,
    add: &mut impl FnMut(PathBuf, &'static str, Proof, String),
    keep: &mut impl FnMut(&Path, String),
) {
    // a maker with a second app here may share its plug-ins between them
    let only_app_of_its_maker = !app.team.is_empty() && !others.iter().any(|o| o.team == app.team);
    for dir in plug_in_folders(home) {
        for (path, _) in children(&dir) {
            let id = apps::part_id(&path).unwrap_or_default().to_lowercase();
            if apps::is_common_part(&id) {
                continue;
            }
            match owner_by_id(app, others, &id) {
                Some(Ok(())) => add(path, "helper", Proof::Proven, format!("Carries this app's identifier ({id})")),
                Some(Err(who)) => keep(&path, format!("{who} uses the same identifier")),
                None if only_app_of_its_maker && apps::team_of(&path) == app.team => {
                    add(path, "helper", Proof::Proven, "Signed by this app's maker, who has no other app here".into())
                }
                None => {}
            }
        }
    }
}

// ── Launch items ──────────────────────────────────────────────────────────────

/// The program a launch item starts, and its label.
pub fn launch_program(plist_path: &Path) -> Option<(String, PathBuf, Vec<String>)> {
    let v = plist::Value::from_file(plist_path).ok()?;
    let d = v.as_dictionary()?;
    let args: Vec<String> =
        d.get("ProgramArguments").and_then(|a| a.as_array()).into_iter().flatten().filter_map(|s| s.as_string()).map(str::to_string).collect();
    let program = d.get("Program").and_then(|p| p.as_string()).map(str::to_string).or_else(|| args.first().cloned()).unwrap_or_default();
    let label = d.get("Label").and_then(|l| l.as_string()).unwrap_or_default().to_string();
    Some((label, PathBuf::from(program), args))
}

fn launch_items(
    app: &App,
    others: &[Arc<App>],
    home: &Path,
    add: &mut impl FnMut(PathBuf, &'static str, Proof, String),
    keep: &mut impl FnMut(&Path, String),
) {
    for dir in [home.join("Library/LaunchAgents"), "/Library/LaunchAgents".into(), "/Library/LaunchDaemons".into()] {
        for (path, name) in children(&dir) {
            let Some((label, program, args)) = launch_program(&path) else { continue };
            let inside = |a: &App| program.starts_with(&a.path) || args.iter().any(|x| Path::new(x).starts_with(&a.path));
            if inside(app) {
                add(path, "launch", Proof::Proven, "Starts a program inside this app".into());
                continue;
            }
            if let Some(o) = others.iter().find(|o| inside(o)) {
                if id_match(app, &label.to_lowercase()) > 0 {
                    keep(&path, format!("Starts a program inside {}", o.name));
                }
                continue;
            }
            for id in [label.to_lowercase(), bare(&name)] {
                match owner_by_id(app, others, &id) {
                    Some(Ok(())) => add(path.clone(), "launch", Proof::Proven, format!("Background item of this app ({id})")),
                    Some(Err(who)) => keep(&path, format!("{who} uses the same identifier")),
                    None => continue,
                }
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, id: &str, names: &[&str]) -> App {
        App {
            path: PathBuf::from(format!("/Applications/{name}.app")),
            name: name.into(),
            bundle_id: id.into(),
            ids: [id.to_lowercase()].into(),
            names: names.iter().map(|n| n.to_lowercase()).collect(),
            ..Default::default()
        }
    }

    struct Home(PathBuf);
    impl Home {
        fn new(tag: &str, dirs: &[&str]) -> Self {
            let root = std::env::temp_dir().join(format!("devdisk-own-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for d in dirs {
                std::fs::create_dir_all(root.join("Library").join(d)).unwrap();
            }
            Home(root.canonicalize().unwrap())
        }
        fn survey(&self, a: &App, others: Vec<App>, open: &[&str]) -> (Vec<(String, String)>, Vec<String>) {
            let others: Vec<Arc<App>> = others.into_iter().map(Arc::new).collect();
            let open: Vec<PathBuf> = open.iter().map(|o| self.0.join("Library").join(o)).collect();
            let s = survey(a, &others, &self.0, &open);
            let short = |p: &str| Path::new(p).strip_prefix(self.0.join("Library")).ok().map(|p| p.to_string_lossy().to_string());
            let mut items: Vec<_> = s.items.iter().filter_map(|i| Some((short(&i.path)?, i.proof.clone()))).collect();
            items.sort();
            (items, s.kept.iter().filter_map(|k| short(&k.path)).collect())
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn proven(names: &[&str]) -> Vec<(String, String)> {
        names.iter().map(|n| (n.to_string(), "proven".to_string())).collect()
    }

    #[test]
    fn identifiers_decide_and_the_closest_app_wins() {
        let h = Home::new("ids", &[
            "Application Support/com.vendor.app", "Containers/com.vendor.app.widget", "Containers/com.vendor.app.pro",
            "Containers/com.vendor.app2", "Caches/com.vendor.app.ShipIt", "Caches/com.vendor.application",
            "Saved Application State/com.vendor.app.savedState",
        ]);
        let (items, _) = h.survey(&app("App", "com.vendor.app", &[]), vec![app("App Pro", "com.vendor.app.pro", &[])], &[]);
        assert_eq!(items, proven(&[
            "Application Support/com.vendor.app", "Caches/com.vendor.app.ShipIt", "Containers/com.vendor.app.widget",
            "Saved Application State/com.vendor.app.savedState",
        ]));
    }

    /// The bug that was reported: another app's files went along because the
    /// names were the same.
    #[test]
    fn a_name_two_apps_share_is_never_offered() {
        let h = Home::new("same", &["Application Support/Codex", "Caches/Codex", "Application Support/com.a.codex"]);
        let mine = app("Codex", "com.a.codex", &["Codex"]);
        let (items, kept) = h.survey(&mine, vec![app("Codex", "org.b.codex", &["Codex"])], &[]);
        assert_eq!(items, proven(&["Application Support/com.a.codex"]));
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn similar_names_and_shorter_names_do_not_match() {
        let h = Home::new("similar", &["Application Support/Zed", "Application Support/Zed Tools", "Application Support/ZedNightly"]);
        let (items, _) = h.survey(&app("Zed Nightly", "dev.zed.Zed-Nightly", &["Zed Nightly"]), vec![], &[]);
        assert!(items.is_empty(), "{items:?}");
    }

    #[test]
    fn a_name_alone_is_marked_as_such_and_common_names_stay_unticked() {
        let h = Home::new("names", &["Application Support/Qorvexa", "Application Support/Studio", "Logs/Qorvexa"]);
        let (items, _) = h.survey(&app("Qorvexa", "com.q.x", &["Qorvexa", "Studio"]), vec![], &[]);
        let proof: Vec<&str> = items.iter().map(|(_, p)| p.as_str()).collect();
        assert_eq!(proof, vec!["likely", "unsure", "likely"]);
        // seeing the app use the folder settles it
        let (items, _) = h.survey(&app("Qorvexa", "com.q.x", &["Studio"]), vec![], &["Application Support/Studio/db"]);
        assert_eq!(items, proven(&["Application Support/Studio"]));
    }

    #[test]
    fn shared_folders_need_the_signature_and_no_second_user() {
        let h = Home::new("groups", &["Group Containers/ABCDE12345.suite", "Group Containers/ABCDE12345.solo", "Group Containers/group.other"]);
        let mut a = app("One", "com.v.one", &[]);
        a.groups = ["abcde12345.suite".to_string(), "abcde12345.solo".to_string()].into();
        let mut b = app("Two", "com.v.two", &[]);
        b.groups = ["abcde12345.suite".to_string()].into();
        let (items, kept) = h.survey(&a, vec![b], &[]);
        assert_eq!(items, proven(&["Group Containers/ABCDE12345.solo"]));
        assert_eq!(kept, vec!["Group Containers/ABCDE12345.suite"]);
    }

    #[test]
    fn launch_items_follow_the_program_they_start() {
        let h = Home::new("launch", &["LaunchAgents"]);
        let write = |file: &str, label: &str, program: &str| {
            let text = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>{label}</string><key>ProgramArguments</key><array><string>{program}</string></array></dict></plist>");
            std::fs::write(h.0.join("Library/LaunchAgents").join(file), text).unwrap();
        };
        write("x.plist", "x.y.z", "/Applications/One.app/Contents/MacOS/agent");
        write("com.v.one.up.plist", "com.v.one.up", "/usr/local/bin/tool");
        write("com.v.one.b.plist", "com.v.one.b", "/Applications/Two.app/Contents/MacOS/Two");
        write("other.plist", "com.other", "/Applications/One.app.backup/agent");
        let (items, kept) = h.survey(&app("One", "com.v.one", &["One"]), vec![app("Two", "com.v.two", &[])], &[]);
        assert_eq!(items, proven(&["LaunchAgents/com.v.one.up.plist", "LaunchAgents/x.plist"]));
        assert_eq!(kept, vec!["LaunchAgents/com.v.one.b.plist"]);
    }

    #[test]
    fn other_editions_are_other_products_even_when_not_installed() {
        let h = Home::new("editions", &["Caches/com.google.Chrome", "Caches/com.google.Chrome.canary", "Caches/com.google.chrome.for.testing", "Caches/com.google.Chrome.helper"]);
        let (items, _) = h.survey(&app("Google Chrome", "com.google.Chrome", &[]), vec![], &[]);
        assert_eq!(items, proven(&["Caches/com.google.Chrome", "Caches/com.google.Chrome.helper"]));
    }

    #[test]
    fn a_helper_kept_in_the_apps_own_folder_is_part_of_it() {
        let h = Home::new("helper", &["Application Support/Stoom/Stoom Helper.app", "Caches/com.v.stoom.helper"]);
        let mut helper = app("Stoom Helper", "com.v.stoom.helper", &["Stoom"]);
        helper.path = h.0.join("Library/Application Support/Stoom/Stoom Helper.app");
        let (items, _) = h.survey(&app("Stoom", "com.v.stoom", &["Stoom"]), vec![helper], &[]);
        assert_eq!(items, vec![
            ("Application Support/Stoom".to_string(), "likely".to_string()),
            ("Caches/com.v.stoom.helper".to_string(), "proven".to_string()),
        ]);
    }

    #[test]
    fn the_app_named_exactly_so_may_claim_a_name_another_only_mentions() {
        let h = Home::new("mention", &["Application Support/Claudia"]);
        let (a, b) = (app("Claudia", "com.a.x", &["Claudia"]), app("Claudia Link Opener", "com.a.y", &["Claudia"]));
        let (items, _) = h.survey(&a, vec![b.clone()], &[]);
        assert_eq!(items, vec![("Application Support/Claudia".to_string(), "unsure".to_string())]);
        let (items, kept) = h.survey(&b, vec![a], &[]);
        assert!(items.is_empty() && kept.len() == 1);
    }

    #[test]
    fn a_company_is_not_an_app() {
        let h = Home::new("company", &["Containers/com.vendor", "Containers/com.vendor.other"]);
        let (items, _) = h.survey(&app("V", "com.vendor", &[]), vec![], &[]);
        assert_eq!(items, proven(&["Containers/com.vendor"]));
    }
}
