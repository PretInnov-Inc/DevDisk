/// Asking every place software on this Mac comes from what is new.
/// Reads only; nothing here installs anything.

use super::policy::is_newer;
use super::Found;
use crate::proc::{run_with_timeout, CmdOutput};
use crate::system::tool_flush::{child_path_env, find_bin};
use crate::{setup, uninstall};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// A name that can be handed to a package manager without being read as an
/// option or a path.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with(['-', '.', '/'])
        && !name.contains("..")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '+' | '/' | '-'))
}

pub fn safe_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 100 && !v.starts_with('-') && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
}

// ── Homebrew ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct Brew {
    pub bin: PathBuf,
}

impl Brew {
    pub fn find() -> Option<Brew> {
        setup::find_brew().map(|bin| Brew { bin })
    }

    fn prefix(&self) -> PathBuf {
        self.bin.ancestors().nth(2).map(Path::to_path_buf).unwrap_or_default()
    }

    pub fn cellar(&self, name: &str) -> PathBuf {
        self.prefix().join("Cellar").join(name.rsplit('/').next().unwrap_or(name))
    }

    pub fn caskroom(&self, name: &str) -> PathBuf {
        self.prefix().join("Caskroom").join(name.rsplit('/').next().unwrap_or(name))
    }

    pub fn run(&self, args: &[&str], minutes: u64) -> Result<CmdOutput> {
        let mut cmd = Command::new(&self.bin);
        cmd.args(args)
            .current_dir("/")
            .env("PATH", child_path_env())
            .env("NONINTERACTIVE", "1")
            .env("HOMEBREW_NO_ASK", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .env("HOMEBREW_NO_COLOR", "1")
            .env("HOMEBREW_NO_EMOJI", "1")
            // only `brew update` itself may fetch the new catalogue
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            // an update must never turn into a cleaning
            .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
            // whatever still wants a password fails instead of waiting for one
            .env("SUDO_ASKPASS", "/usr/bin/false");
        run_with_timeout(cmd, Duration::from_secs(minutes * 60))
    }

    /// What an update would really touch: itself, what it needs, and what
    /// needs it. (name, from, to) Empty if `to` is already here.
    pub fn touched(&self, cask: bool, name: &str, to: &str) -> Result<Vec<(String, String, String)>> {
        let out = self.run(&["upgrade", if cask { "--cask" } else { "--formula" }, "--dry-run", name], 3)?;
        if !out.success() {
            bail!("Homebrew could not say what this update changes: {}", last_line(&out));
        }
        let list = parse_touched(&out.stdout);
        let short = name.rsplit('/').next().unwrap_or(name);
        if !list.iter().any(|(n, _, _)| n.rsplit('/').next() == Some(short)) {
            if !cask && self.has(name, to) {
                return Ok(vec![]);
            }
            bail!("Homebrew no longer offers this update.");
        }
        Ok(list)
    }

    /// Did this come from Homebrew's own lists? The name does not tell: a cask
    /// is listed without its source. No readable receipt counts as no.
    fn official(&self, cask: bool, name: &str, version: &str) -> bool {
        let folder = match cask {
            true => self.caskroom(name).join(".metadata"),
            false if safe_version(version) => self.cellar(name).join(version),
            false => return false,
        };
        std::fs::read_to_string(folder.join("INSTALL_RECEIPT.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(|v| v["source"]["tap"] == if cask { "homebrew/cask" } else { "homebrew/core" })
            .unwrap_or(false)
    }

    /// Is this version of a tool installed? Updates often come along with others.
    pub fn has(&self, name: &str, version: &str) -> bool {
        safe_version(version) && self.cellar(name).join(version).is_dir()
    }
}

/// Lines like `cmake  4.5.0   -> 4.5.2  (21.1MB)`.
fn parse_touched(text: &str) -> Vec<(String, String, String)> {
    text.lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let arrow = w.iter().position(|x| *x == "->")?;
            (arrow == 2 && w.len() > 3).then(|| (w[0].to_string(), w[1].to_string(), w[3].to_string()))
        })
        .collect()
}

pub fn last_line(out: &CmdOutput) -> String {
    if out.timed_out {
        return "it took too long".into();
    }
    let text = out.combined();
    let line = text.lines().rev().find(|l| l.contains("Error")).or_else(|| text.lines().rev().find(|l| !l.trim().is_empty()));
    line.unwrap_or("no answer").trim().chars().take(300).collect()
}

/// Fetch the newest catalogue. Changes Homebrew's own files only. Returns a
/// note for the user if it did not work.
pub fn refresh(brew: &Brew) -> Option<String> {
    let ok = brew.run(&["update", "--quiet"], 5).map(|o| o.success()).unwrap_or(false);
    (!ok).then(|| "Homebrew could not fetch its newest list. These are the versions it knew before.".into())
}

pub fn homebrew(brew: &Brew, casks: &Catalogue) -> Result<Vec<Found>> {
    let (list, asked) = std::thread::scope(|s| {
        let asked = s.spawn(|| brew.run(&["list", "--formula", "--installed-on-request"], 2));
        (brew.run(&["outdated", "--json=v2"], 3), asked.join())
    });
    let list = list?;
    if !list.success() {
        bail!("Homebrew: {}", last_line(&list));
    }
    let asked = asked.ok().and_then(|r| r.ok()).filter(|o| o.success()).map(|o| o.stdout).unwrap_or_default();
    parse_outdated(&list.stdout, &asked, brew, casks)
}

fn parse_outdated(json: &str, asked: &str, brew: &Brew, casks: &Catalogue) -> Result<Vec<Found>> {
    let v: Value = serde_json::from_str(json).context("Homebrew's answer could not be read")?;
    let asked: BTreeSet<&str> = asked.split_whitespace().collect();
    let mut out = Vec::new();
    for (kind, source) in [("formulae", "formula"), ("casks", "cask")] {
        for e in v[kind].as_array().into_iter().flatten() {
            let text = |k: &str| e[k].as_str().unwrap_or_default().to_string();
            let name = text("name");
            // the newest one installed; older ones may lie beside it
            let from = e["installed_versions"].as_array().and_then(|a| a.last()).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            if !safe_name(&name) {
                continue;
            }
            let short = name.rsplit('/').next().unwrap_or(&name).to_string();
            let cask = source == "cask";
            let official = brew.official(cask, &name, &from);
            // Homebrew's catalogue knows nothing about someone else's cask
            let known = casks.0.get(&short).filter(|_| official);
            let mut paths = vec![if cask { brew.caskroom(&name) } else { brew.cellar(&name) }];
            let app = known.filter(|_| cask).and_then(|k| k.apps.first()).map(|a| PathBuf::from("/Applications").join(a)).filter(|p| p.exists());
            paths.extend(app.clone());
            out.push(Found {
                id: format!("{source}:{name}"),
                source: source.into(),
                title: known.filter(|_| cask).map(|k| k.title.clone()).filter(|t| !t.is_empty()).unwrap_or(short.clone()),
                // casks add an internal number after a comma
                from: from.split(',').next().unwrap_or_default().into(),
                to: text("current_version").split(',').next().unwrap_or_default().into(),
                pinned: e["pinned"].as_bool().unwrap_or(false),
                asked_for: cask || asked.contains(short.as_str()),
                official,
                // an unknown cask might want a password too
                admin: cask && known.map(|k| k.installer).unwrap_or(true),
                app: app.map(|a| a.to_string_lossy().to_string()),
                paths: paths.iter().map(|p| p.to_string_lossy().to_string()).collect(),
                name,
                ..Default::default()
            });
        }
    }
    Ok(out)
}

// ── Homebrew's catalogue of apps ──────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct Cask {
    pub title: String,
    pub version: String,
    pub homepage: String,
    /// File names, like `VLC.app`.
    pub apps: Vec<String>,
    /// Comes with an installer that needs an administrator.
    pub installer: bool,
    pub updates_itself: bool,
}

/// Homebrew keeps a list of thousands of Mac apps with their newest version
/// on this Mac. It also tells what is new for apps installed without it, and
/// nobody has to be told which apps are here.
#[derive(Debug, Clone, Default)]
pub struct Catalogue(pub BTreeMap<String, Cask>);

impl Catalogue {
    pub fn read() -> Catalogue {
        let Some(home) = dirs::home_dir() else { return Catalogue::default() };
        let pattern = home.join("Library/Caches/Homebrew/api/internal/packages.*.jws.json");
        let newest = glob::glob(&pattern.to_string_lossy()).into_iter().flatten().flatten().max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
        newest.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| Self::parse(&t)).unwrap_or_default()
    }

    fn parse(text: &str) -> Option<Catalogue> {
        let outer: Value = serde_json::from_str(text).ok()?;
        let inner: Value = serde_json::from_str(outer["payload"].as_str()?).ok()?;
        let casks = inner["casks"].as_object()?.iter().map(|(token, c)| {
            let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
            let mut cask = Cask {
                title: text(&c["names"][0]),
                version: text(&c["version"]),
                homepage: text(&c["homepage"]),
                updates_itself: c["auto_updates"].as_bool().unwrap_or(false),
                ..Default::default()
            };
            for part in c["raw_artifacts"].as_array().into_iter().flatten() {
                match part[0].as_str() {
                    Some(":app") => cask.apps.extend(part[1][0].as_str().and_then(|a| a.rsplit('/').next()).map(str::to_string)),
                    Some(":pkg" | ":installer") => cask.installer = true,
                    _ => {}
                }
            }
            (token.clone(), cask)
        });
        Some(Catalogue(casks.collect()))
    }

    /// The one entry for an app of this file name; none if several could be it.
    fn for_app(&self, file: &str) -> Option<&Cask> {
        let mut hits = self.0.iter().filter(|(t, c)| !t.contains('@') && c.apps.iter().any(|a| a == file)).map(|(_, c)| c);
        let first = hits.next()?;
        hits.next().is_none().then_some(first)
    }
}

/// Apps that came neither from Homebrew nor from the App Store.
pub fn other_apps(casks: &Catalogue) -> Vec<Found> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    uninstall::apps::installed(&home)
        .iter()
        .filter(|a| !a.app_store && a.cask.is_none() && a.bundle_id != "com.guptaji.devdisk")
        .filter_map(|a| {
            let known = casks.for_app(&a.path.file_name()?.to_string_lossy())?;
            let to = known.version.split(',').next().unwrap_or_default().to_string();
            is_newer(&a.version, &to).then(|| Found {
                id: format!("app:{}", a.path.display()),
                source: "app".into(),
                name: a.name.clone(),
                title: a.name.clone(),
                from: a.version.split(" (").next().unwrap_or(&a.version).to_string(),
                to,
                asked_for: true,
                updates_itself: known.updates_itself,
                homepage: known.homepage.clone(),
                app: Some(a.path.to_string_lossy().to_string()),
                ..Default::default()
            })
        })
        .collect()
}

// ── App Store ─────────────────────────────────────────────────────────────────

/// `mas outdated --json`: one app per line. None if `mas` is not installed.
pub fn app_store() -> Option<Result<Vec<Found>>> {
    let mut cmd = Command::new(find_bin("mas")?);
    cmd.args(["outdated", "--json"]);
    Some(run_with_timeout(cmd, Duration::from_secs(60)).and_then(|o| {
        if !o.success() {
            bail!("App Store: {}", last_line(&o));
        }
        Ok(parse_mas(&o.stdout))
    }))
}

fn parse_mas(text: &str) -> Vec<Found> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| {
            let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            let id = v["adamID"].as_u64()?;
            Some(Found {
                id: format!("appstore:{id}"),
                source: "appstore".into(),
                name: id.to_string(),
                title: text("name"),
                from: text("version"),
                to: text("newVersion"),
                asked_for: true,
                app: Some(text("path").trim_start_matches("/System/Volumes/Data").to_string()).filter(|p| p.starts_with('/')),
                ..Default::default()
            })
        })
        .collect()
}

// ── npm and pnpm ──────────────────────────────────────────────────────────────

/// Tools installed for the whole Mac, not those inside projects.
pub fn node_tools(manager: &str) -> Option<Result<Vec<Found>>> {
    let mut cmd = Command::new(find_bin(manager)?);
    cmd.args(if manager == "npm" { ["outdated", "-g", "--json"].as_slice() } else { ["outdated", "-g", "--format", "json"].as_slice() })
        .current_dir("/")
        .env("PATH", child_path_env());
    // both end with code 1 when there is something new
    Some(run_with_timeout(cmd, Duration::from_secs(90)).and_then(|o| {
        if o.timed_out {
            bail!("{manager}: {}", last_line(&o));
        }
        parse_node(manager, &o.stdout).with_context(|| format!("{manager}: {}", last_line(&o)))
    }))
}

fn parse_node(manager: &str, text: &str) -> Result<Vec<Found>> {
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    let v: Value = serde_json::from_str(text).context("the answer could not be read")?;
    if v.get("error").is_some() {
        bail!("the registry could not be asked");
    }
    let list = v.as_object().context("the answer could not be read")?;
    Ok(list
        .iter()
        .filter_map(|(name, e)| {
            let (from, to) = (e["current"].as_str()?, e["latest"].as_str()?);
            // some packages went back to lower numbers; that is not an update
            (safe_name(name) && safe_version(to) && is_newer(from, to)).then(|| Found {
                id: format!("{manager}:{name}"),
                source: manager.into(),
                name: name.clone(),
                title: name.clone(),
                from: from.into(),
                to: to.into(),
                asked_for: true,
                paths: e["location"].as_str().map(|l| vec![l.to_string()]).unwrap_or_default(),
                ..Default::default()
            })
        })
        .collect())
}

// ── macOS ─────────────────────────────────────────────────────────────────────

pub fn macos() -> Result<Vec<Found>> {
    let mut cmd = Command::new("/usr/sbin/softwareupdate");
    cmd.arg("--list");
    let out = run_with_timeout(cmd, Duration::from_secs(150))?;
    if out.timed_out {
        bail!("Apple's update server did not answer.");
    }
    let mut sw = Command::new("/usr/bin/sw_vers");
    sw.arg("-productVersion");
    let now = run_with_timeout(sw, Duration::from_secs(5)).map(|o| o.stdout.trim().to_string()).unwrap_or_default();
    Ok(parse_softwareupdate(&out.stdout, &now))
}

/// `Title: macOS 27.3.1, Version: 27.3.1, Size: 6277347KiB, Recommended: YES, …`
fn parse_softwareupdate(text: &str, now: &str) -> Vec<Found> {
    text.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("Title: ")?;
            let (title, rest) = rest.split_once(", Version: ")?;
            let version = rest.split(',').next()?.trim();
            Some(Found {
                id: format!("macos:{title}"),
                source: "macos".into(),
                name: title.into(),
                title: title.strip_suffix(version).unwrap_or(title).trim().into(),
                from: if title.starts_with("macOS") { now.into() } else { String::new() },
                to: version.into(),
                asked_for: true,
                ..Default::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homebrews_preview_shows_everything_it_touches() {
        let text = "==> Would upgrade 4 dependencies:\nsqlite           3.54.1     -> 3.55.0\nxz 5.8.4 -> 5.8.5\n==> Would upgrade 1 requested outdated package\nredis        8.10.3 -> 8.12.2  (9.7MB)\n";
        let t = parse_touched(text);
        assert_eq!(t.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["sqlite", "xz", "redis"]);
        assert_eq!(t[2], ("redis".into(), "8.10.3".into(), "8.12.2".into()));
    }

    fn catalogue() -> Catalogue {
        let inner = r#"{"casks":{
            "vlc":{"names":["VLC media player"],"version":"3.0.24","auto_updates":true,"homepage":"https://v","raw_artifacts":[[":app",["VLC.app"]]]},
            "vlc@nightly":{"names":["VLC"],"version":"4","raw_artifacts":[[":app",["VLC.app"]]]},
            "wps":{"version":"2,1","raw_artifacts":[[":app",["W.app"]]]},"wps-cn":{"version":"3","raw_artifacts":[[":app",["W.app"]]]},
            "zoom":{"names":["Zoom"],"version":"7.3.0.9","raw_artifacts":[[":uninstall",{}],[":pkg",["z.pkg"]]]}}}"#;
        Catalogue::parse(&serde_json::json!({ "payload": inner }).to_string()).unwrap()
    }

    #[test]
    fn an_app_is_only_matched_when_there_is_one_candidate() {
        let c = catalogue();
        assert_eq!(c.for_app("VLC.app").unwrap().version, "3.0.24");
        assert!(c.for_app("W.app").is_none() && c.for_app("Else.app").is_none());
        assert!(c.0["zoom"].installer && !c.0["vlc"].installer);
        assert!(Catalogue::parse("{}").is_none() && Catalogue::parse("no").is_none());
    }

    #[test]
    fn homebrews_list_is_read() {
        let json = r#"{"formulae":[{"name":"cmake","installed_versions":["4.4.0","4.5.0"],"current_version":"4.5.2","pinned":false},
            {"name":"a/b/redis@8","installed_versions":["8.1"],"current_version":"8.2","pinned":true},{"name":"--evil","installed_versions":["1"],"current_version":"2"}],
            "casks":[{"name":"zoom","installed_versions":["7.1"],"current_version":"7.3.0.9"},{"name":"unheard-of","installed_versions":["1"],"current_version":"2"}]}"#;
        let brew = Brew { bin: "/opt/homebrew/bin/brew".into() };
        let l = parse_outdated(json, "cmake\ngit\n", &brew, &catalogue()).unwrap();
        assert_eq!(l.len(), 4, "a name that looks like an option is dropped");
        assert_eq!((l[0].from.as_str(), l[0].asked_for, l[0].paths[0].as_str()), ("4.5.0", true, "/opt/homebrew/Cellar/cmake"));
        assert!(l[1].pinned && !l[1].asked_for && l[1].paths[0].ends_with("Cellar/redis@8"));
        assert!(l[2].admin && l[3].admin);
        assert!(parse_outdated("Error", "", &brew, &catalogue()).is_err());
    }

    #[test]
    fn the_receipt_says_where_a_package_came_from() {
        let root = std::env::temp_dir().join(format!("devdisk-taps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let receipt = |folder: &str, tap: &str| {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            std::fs::write(root.join(folder).join("INSTALL_RECEIPT.json"), format!(r#"{{"source":{{"tap":"{tap}"}}}}"#)).unwrap();
        };
        receipt("Cellar/git/2.9.0", "homebrew/core");
        receipt("Cellar/curl/8.1.0", "someone/tools");
        receipt("Caskroom/firefox/.metadata", "someone/tools");
        receipt("Caskroom/arc/.metadata", "homebrew/cask");
        let one = |n: &str, v: &str| format!(r#"{{"name":"{n}","installed_versions":["{v}"],"current_version":"99"}}"#);
        let json = format!(r#"{{"formulae":[{},{},{}],"casks":[{},{},{}]}}"#,
            one("git", "2.9.0"), one("someone/tools/curl", "8.1.0"), one("xz", "5.0"), one("firefox", "1.0"), one("arc", "1.0,77"), one("signal", "1.0"));
        let list = parse_outdated(&json, "", &Brew { bin: root.join("bin/brew") }, &catalogue()).unwrap();
        let official: Vec<_> = list.iter().filter(|f| f.official).map(|f| f.name.as_str()).collect();
        assert_eq!((list.len(), official), (6, vec!["git", "arc"]), "no receipt counts as unknown");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_other_sources_are_read() {
        let mas = parse_mas("{\"adamID\":12,\"name\":\"Win\",\"version\":\"1\",\"newVersion\":\"2\",\"path\":\"/System/Volumes/Data/Applications/Win.app\"}\nnoise\n");
        assert_eq!((mas.len(), mas[0].app.as_deref()), (1, Some("/Applications/Win.app")));
        let npm = parse_node("npm", r#"{"a":{"current":"2026.1.14","latest":"2.5.0"},"@x/b":{"current":"1.0.0","latest":"1.2.0","location":"/l"},"c":{"latest":"1"}}"#).unwrap();
        assert_eq!(npm.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["@x/b"]);
        assert!(parse_node("npm", "").unwrap().is_empty() && parse_node("npm", r#"{"error":{"code":"E"}}"#).is_err());
        let os = parse_softwareupdate("* Label: x\n\tTitle: macOS 27.3.1, Version: 27.3.1, Size: 6KiB, Recommended: YES, Action: restart, \n\tTitle: Command Line Tools for Xcode 27.3, Version: 27.3, Size: 5KiB\n", "27.2.1");
        assert_eq!((os[0].title.as_str(), os[0].from.as_str(), os[1].title.as_str(), os[1].from.as_str()), ("macOS", "27.2.1", "Command Line Tools for Xcode", ""));
    }
}
