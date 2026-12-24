/// Updates: what is new for the software on this Mac, wherever it came from,
/// and installing the part that matters without being asked.
///
/// `sources` asks, `policy` decides, this file keeps the results and installs.
/// The window only ever names an entry of the last check; what is run is
/// always built here from what the package manager itself said.

pub mod policy;
pub mod sources;

use crate::inventory::in_use::{self, InUse};
use crate::proc::run_with_timeout;
use crate::settings::{self, Settings};
use crate::system::tool_flush::{child_path_env, find_bin};
use anyhow::{bail, Context, Result};
use policy::{Decision, Jump};
use serde::{Deserialize, Serialize};
use sources::{Brew, Catalogue};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// One program with a newer version.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Found {
    pub id: String,
    /// formula · cask · app · appstore · npm · pnpm · macos
    pub source: String,
    pub name: String,
    pub title: String,
    pub from: String,
    pub to: String,
    pub pinned: bool,
    /// Installed because the user wanted it, not as a part of something else.
    pub asked_for: bool,
    /// Installed from Homebrew's own lists, as its receipt says.
    pub official: bool,
    pub admin: bool,
    pub updates_itself: bool,
    pub homepage: String,
    pub app: Option<String>,
    /// Where its files are, to see whether it is running.
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Done {
    pub at: i64,
    pub title: String,
    pub from: String,
    pub to: String,
    pub ok: bool,
    /// Installed without being asked.
    pub by_itself: bool,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// Unix seconds; 0 = never.
    checked: i64,
    found: Vec<Found>,
    /// Sources that could not be asked, in words for the user.
    notes: Vec<String>,
    done: Vec<Done>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    #[serde(flatten)]
    pub found: Found,
    #[serde(flatten)]
    pub decision: Decision,
    pub jump: Jump,
}

#[derive(Debug, Clone, Serialize)]
pub struct State {
    pub checked: i64,
    pub rows: Vec<Row>,
    pub notes: Vec<String>,
    pub done: Vec<Done>,
    /// "" · checking · installing
    pub busy: String,
}

const KEEP_DONE: usize = 200;
static BUSY: AtomicBool = AtomicBool::new(false);
static DOING: Mutex<&'static str> = Mutex::new("");
/// Guards reading, changing and writing the file as one step.
static FILE: Mutex<()> = Mutex::new(());

struct Turn;
impl Turn {
    fn take(what: &'static str) -> Result<Turn> {
        if BUSY.swap(true, Ordering::SeqCst) {
            bail!("DevDisk is already busy with updates.");
        }
        *DOING.lock().unwrap_or_else(|e| e.into_inner()) = what;
        Ok(Turn)
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        *DOING.lock().unwrap_or_else(|e| e.into_inner()) = "";
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn file() -> Result<PathBuf> {
    Ok(dirs::home_dir().context("no home folder")?.join(".devdisk/updates.json"))
}

fn load() -> Saved {
    file().ok().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn change(edit: impl FnOnce(&mut Saved)) -> Result<()> {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = load();
    edit(&mut s);
    let extra = s.done.len().saturating_sub(KEEP_DONE);
    s.done.drain(..extra);
    let file = file()?;
    std::fs::create_dir_all(file.parent().context("no folder")?)?;
    settings::write_private(&file, &serde_json::to_string(&s)?)
}

// ── Looking ───────────────────────────────────────────────────────────────────

pub fn last_check() -> Option<i64> {
    Some(load().checked).filter(|t| *t > 0)
}

/// Why it should not be replaced at this moment.
fn busy_reason(paths: &[String], seen: &InUse) -> Option<String> {
    paths.iter().find_map(|p| seen.holder(Path::new(p))).map(|program| format!("{program} is using it right now"))
}

fn row(f: Found, cfg: &Settings, seen: &InUse, done: &[Done]) -> Row {
    let busy = busy_reason(&f.paths, seen);
    let mut decision = policy::decide(&f, &cfg.auto_update, cfg.update_rules.get(&f.id).map(String::as_str), busy.as_deref());
    // what failed once would fail every day, with a notice each time
    let failed = done.iter().rev().find(|d| d.title == f.title && d.to == f.to && !d.ok);
    if let (Some(d), "auto" | "waits") = (failed, decision.state.as_str()) {
        decision = Decision { state: "you".into(), why: format!("It did not work last time: {}", d.message) };
    }
    Row { jump: policy::jump(&f.from, &f.to), decision, found: f }
}

/// The last check, judged by the settings and the running programs of now.
pub fn state() -> State {
    let s = load();
    let cfg = settings::load();
    let seen = if s.found.iter().any(|f| !f.paths.is_empty()) { in_use::snapshot() } else { Default::default() };
    let doing = *DOING.lock().unwrap_or_else(|e| e.into_inner());
    State {
        checked: s.checked,
        rows: s.found.into_iter().map(|f| row(f, &cfg, &seen, &s.done)).collect(),
        notes: s.notes,
        done: s.done.into_iter().rev().collect(),
        busy: doing.into(),
    }
}

/// Ask every source. Installs nothing.
pub fn check() -> Result<State> {
    {
        let _turn = Turn::take("checking")?;
        // a test copy leaves Homebrew's own files alone
        look(!cfg!(debug_assertions))?;
    }
    Ok(state())
}

fn look(refresh: bool) -> Result<()> {
    let mut notes = Vec::new();
    let mut found = Vec::new();
    let others = std::thread::scope(|s| {
        let others = [
            s.spawn(sources::app_store),
            s.spawn(|| sources::node_tools("npm")),
            s.spawn(|| sources::node_tools("pnpm")),
            s.spawn(|| Some(sources::macos())),
        ];
        let brew = Brew::find();
        match &brew {
            Some(b) if refresh => notes.extend(sources::refresh(b)),
            Some(_) => {}
            None => notes.push("Homebrew is not installed, so its programs were left out.".into()),
        }
        // read after the refresh, so it is the new one
        let casks = Catalogue::read();
        if let Some(b) = &brew {
            match sources::homebrew(b, &casks) {
                Ok(l) => found.extend(l),
                Err(e) => notes.push(format!("{e:#}")),
            }
        }
        found.extend(sources::other_apps(&casks));
        others.map(|h| h.join().ok().flatten())
    });
    for list in others.into_iter().flatten() {
        match list {
            Ok(l) => found.extend(l),
            Err(e) => notes.push(format!("{e:#}")),
        }
    }
    found.sort_by_key(|f| f.title.to_lowercase());
    change(|s| {
        s.checked = chrono::Utc::now().timestamp();
        s.found = found;
        s.notes = notes;
    })
}

// ── Installing ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Touched {
    pub name: String,
    pub from: String,
    pub to: String,
    pub busy: Option<String>,
    pub server: bool,
}

fn known(id: &str) -> Result<Found> {
    load().found.into_iter().find(|f| f.id == id).context("This update is no longer in the list. Check again.")
}

fn touched(f: &Found, brew: Option<&Brew>, seen: &InUse) -> Result<Vec<Touched>> {
    let own = || Touched { name: f.name.clone(), from: f.from.clone(), to: f.to.clone(), busy: busy_reason(&f.paths, seen), server: policy::is_server(&f.name) };
    match f.source.as_str() {
        "npm" | "pnpm" => Ok(vec![own()]),
        "formula" | "cask" => {
            let brew = brew.context("Homebrew was not found")?;
            let list = brew.touched(f.source == "cask", &f.name, &f.to)?;
            Ok(list
                .into_iter()
                .map(|(name, from, to)| {
                    if name.rsplit('/').next() == f.name.rsplit('/').next() {
                        return Touched { from, to, ..own() };
                    }
                    let cellar = brew.cellar(&name).to_string_lossy().to_string();
                    Touched { busy: busy_reason(&[cellar], seen), server: policy::is_server(&name), name, from, to }
                })
                .collect())
        }
        _ => bail!("DevDisk cannot install this one."),
    }
}

/// Everything one update would change, for the question before it.
pub fn preview(id: &str) -> Result<Vec<Touched>> {
    let list = touched(&known(id)?, Brew::find().as_ref(), &in_use::snapshot())?;
    if list.is_empty() {
        bail!("It is already up to date. Check again to refresh the list.");
    }
    Ok(list)
}

/// Why an update that nobody is watching must not go ahead.
fn hold(list: &[Touched], f: &Found, rules: &std::collections::BTreeMap<String, String>) -> Option<String> {
    list.iter().find_map(|t| {
        let itself = t.name.rsplit('/').next() == f.name.rsplit('/').next();
        if let Some(b) = &t.busy {
            return Some(format!("{}: {b}", t.name));
        }
        if !itself && t.server {
            return Some(format!("it would also change {}", t.name));
        }
        let never = rules.get(&format!("formula:{}", t.name)).map(|r| r == "never").unwrap_or(false);
        (!itself && never).then(|| format!("it would also change {}, which you want left alone", t.name))
    })
}

/// `careful`: nobody has seen the list of what comes along, so leave out what
/// touches something running or a database. Err is why nothing was installed.
fn install_one(f: &Found, brew: Option<&Brew>, careful: bool, cfg: &Settings) -> Result<()> {
    let list = touched(f, brew, &in_use::look())?;
    if list.is_empty() {
        // came along with an earlier one
        return Ok(());
    }
    if careful {
        if let Some(why) = hold(&list, f, &cfg.update_rules) {
            bail!("Waiting: {why}.");
        }
    } else if f.source == "cask" && list.iter().any(|t| t.busy.is_some()) {
        bail!("Close {} first.", f.title);
    }
    let out = match f.source.as_str() {
        "formula" | "cask" => {
            let brew = brew.context("Homebrew was not found")?;
            let args: &[&str] = if f.source == "cask" { &["upgrade", "--cask", "--yes", "--no-quit", &f.name] } else { &["upgrade", "--formula", "--yes", &f.name] };
            brew.run(args, 45)?
        }
        "npm" | "pnpm" => {
            if !sources::safe_name(&f.name) || !sources::safe_version(&f.to) {
                bail!("The name of this package looks wrong.");
            }
            let mut cmd = Command::new(find_bin(&f.source).with_context(|| format!("{} was not found", f.source))?);
            cmd.args([if f.source == "npm" { "install" } else { "add" }, "-g", &format!("{}@{}", f.name, f.to)]).current_dir("/").env("PATH", child_path_env());
            run_with_timeout(cmd, Duration::from_secs(15 * 60))?
        }
        _ => bail!("DevDisk cannot install this one."),
    };
    if !out.success() {
        bail!("{}", sources::last_line(&out));
    }
    Ok(())
}

/// Install updates from the last check, one after the other. A failure does
/// not stop the rest. `step` hears the id and running · done · failed.
fn install(list: Vec<Found>, brew: Option<&Brew>, careful: bool, step: &dyn Fn(&str, &str, &str)) -> Vec<(Done, String)> {
    let mut out = Vec::new();
    for f in list {
        let cfg = settings::load();
        step(&f.id, "running", "");
        let r = install_one(&f, brew, careful, &cfg);
        let message = r.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default();
        step(&f.id, if r.is_ok() { "done" } else { "failed" }, &message);
        out.push((Done { at: chrono::Utc::now().timestamp(), title: f.title.clone(), from: f.from.clone(), to: f.to.clone(), ok: r.is_ok(), by_itself: false, message }, f.id));
    }
    out
}

fn remember(results: &[(Done, String)], brew: Option<&Brew>) -> Result<()> {
    change(|s| {
        // what only waited for a quiet moment is not news
        s.done.extend(results.iter().filter(|(d, _)| d.ok || !d.message.starts_with("Waiting")).map(|(d, _)| d.clone()));
        s.found.retain(|f| !results.iter().any(|(d, id)| d.ok && *id == f.id));
        s.found.retain(|f| f.source != "formula" || !brew.is_some_and(|b| b.has(&f.name, &f.to)));
    })
}

/// What the user picked.
pub fn install_chosen(ids: &[String], careful: bool, step: &dyn Fn(&str, &str, &str)) -> Result<Vec<Done>> {
    let _turn = Turn::take("installing")?;
    let list = ids.iter().map(|id| known(id)).collect::<Result<Vec<_>>>()?;
    let brew = Brew::find();
    let results = install(list, brew.as_ref(), careful, step);
    remember(&results, brew.as_ref())?;
    Ok(results.into_iter().map(|(d, _)| d).collect())
}

/// The background's turn: check, then install what the policy lets through.
/// Returns a sentence for a notice when something happened.
pub fn by_itself(step: &dyn Fn(&str, &str, &str)) -> Result<Option<String>> {
    let now = check()?;
    // looking is always fine, installing needs room
    if crate::system::get_volumes().iter().any(|v| v.mount == "/" && v.free < 5_000_000_000) {
        return Ok(None);
    }
    let list: Vec<Found> = now.rows.iter().filter(|r| r.decision.state == "auto").map(|r| r.found.clone()).collect();
    let _turn = Turn::take("installing")?;
    let brew = Brew::find();
    let mut results = install(list, brew.as_ref(), true, step);
    results.iter_mut().for_each(|(d, _)| d.by_itself = true);
    remember(&results, brew.as_ref())?;
    Ok(sentence(&results.iter().map(|(d, _)| d).collect::<Vec<_>>()))
}

pub fn on_battery() -> bool {
    let mut cmd = Command::new("/usr/bin/pmset");
    cmd.args(["-g", "batt"]);
    run_with_timeout(cmd, Duration::from_secs(5)).map(|o| o.stdout.contains("'Battery Power'")).unwrap_or(false)
}

/// Ending DevDisk now would leave a program half installed.
pub fn installing() -> bool {
    *DOING.lock().unwrap_or_else(|e| e.into_inner()) == "installing"
}

fn sentence(results: &[&Done]) -> Option<String> {
    let ok: Vec<&str> = results.iter().filter(|d| d.ok).map(|d| d.title.as_str()).collect();
    let failed = results.iter().filter(|d| !d.ok && !d.message.starts_with("Waiting")).count();
    let mut text = match ok.len() {
        0 => String::new(),
        n if n <= 3 => format!("Updated {}.", ok.join(", ")),
        n => format!("Updated {} and {} more.", ok[..2].join(", "), n - 2),
    };
    if failed > 0 {
        text = format!("{text} {failed} did not work. Open Updates to see why.").trim().to_string();
    }
    (!text.is_empty()).then_some(text)
}

/// Where an update that DevDisk cannot install itself is installed.
pub fn open(id: &str) -> Result<()> {
    let f = known(id)?;
    let mut cmd = Command::new("/usr/bin/open");
    match (f.source.as_str(), &f.app) {
        ("macos", _) => cmd.arg("x-apple.systempreferences:com.apple.Software-Update-Settings.extension"),
        ("appstore", _) => cmd.arg("macappstore://showUpdatesPage"),
        ("app", Some(app)) if f.updates_itself => cmd.args(["-a", app]),
        ("app", _) if f.homepage.starts_with("https://") => cmd.arg(&f.homepage),
        _ => bail!("There is nothing to open for this one."),
    };
    let out = run_with_timeout(cmd, Duration::from_secs(20))?;
    if !out.success() {
        bail!("{}", sources::last_line(&out));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A stand-in for Homebrew that writes down what it was asked.
    fn fake_brew(tag: &str, preview: &str, code: i32) -> (Brew, PathBuf) {
        let dir = std::env::temp_dir().join(format!("devdisk-brew-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let bin = dir.join("bin/brew");
        let log = dir.join("log");
        std::fs::write(
            &bin,
            format!("#!/bin/sh\necho \"$* cleanup=$HOMEBREW_NO_INSTALL_CLEANUP\" >> '{}'\ncase \"$*\" in *--dry-run*) printf '{preview}';; *) echo 'Error: broken' >&2; exit {code};; esac\n", log.display()),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        (Brew { bin }, dir)
    }
    fn formula(name: &str) -> Found {
        Found { id: format!("formula:{name}"), source: "formula".into(), name: name.into(), title: name.into(), from: "1.0".into(), to: "1.1".into(), asked_for: true, ..Default::default() }
    }

    #[test]
    fn an_update_runs_once_and_never_cleans() {
        let (brew, dir) = fake_brew("ok", "tool 1.0 -> 1.1\\n", 0);
        let r = install(vec![formula("tool")], Some(&brew), true, &|_, _, _| {});
        assert!(r[0].0.ok, "{}", r[0].0.message);
        let log = std::fs::read_to_string(dir.join("log")).unwrap();
        assert_eq!(log, "upgrade --formula --dry-run tool cleanup=1\nupgrade --formula --yes tool cleanup=1\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_runs_when_a_database_would_come_along() {
        let (brew, dir) = fake_brew("hold", "icu4c 1 -> 2\\npostgresql@18 18.7 -> 18.7_1\\ntool 1.0 -> 1.1\\n", 0);
        let r = install(vec![formula("tool")], Some(&brew), true, &|_, _, _| {});
        assert!(!r[0].0.ok && r[0].0.message.contains("postgresql@18"), "{}", r[0].0.message);
        assert_eq!(std::fs::read_to_string(dir.join("log")).unwrap().lines().count(), 1, "only the preview ran");
        assert_eq!(sentence(&[&r[0].0]), None, "waiting is not worth a notice");
        // the user, who has seen the list, may
        assert!(install(vec![formula("tool")], Some(&brew), false, &|_, _, _| {})[0].0.ok);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_preview_stops_the_update_and_a_failure_does_not_stop_the_rest() {
        let (brew, dir) = fake_brew("odd", "something else entirely\\n", 0);
        assert!(!install(vec![formula("tool")], Some(&brew), true, &|_, _, _| {})[0].0.ok);
        let _ = std::fs::remove_dir_all(&dir);
        let (brew, dir) = fake_brew("fail", "a 1.0 -> 1.1\\nb 1.0 -> 1.1\\n", 1);
        let r = install(vec![formula("a"), formula("b")], Some(&brew), true, &|_, _, _| {});
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].0.message, "Error: broken");
        assert!(sentence(&r.iter().map(|x| &x.0).collect::<Vec<_>>()).unwrap().contains("2 did not work"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_came_along_with_another_update_is_not_a_failure() {
        let (brew, dir) = fake_brew("along", "", 0);
        let run = || install(vec![formula("tool")], Some(&brew), true, &|_, _, _| {});
        assert!(!run()[0].0.ok, "gone and not installed is still worth telling");
        std::fs::create_dir_all(dir.join("Cellar/tool/1.1")).unwrap();
        assert!(run()[0].0.ok);
        assert!(!std::fs::read_to_string(dir.join("log")).unwrap().contains("--yes"), "nothing was installed twice");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_in_use_or_forbidden_is_held() {
        let t = |name: &str, busy: Option<&str>| Touched { name: name.into(), from: "1".into(), to: "2".into(), busy: busy.map(Into::into), server: false };
        let none = Default::default();
        let f = formula("tool");
        assert!(hold(&[t("tool", None), t("xz", None)], &f, &none).is_none());
        assert!(hold(&[t("tool", None), t("xz", Some("node is using it right now"))], &f, &none).is_some());
        let rules = [("formula:xz".to_string(), "never".to_string())].into();
        assert!(hold(&[t("tool", None), t("xz", None)], &f, &rules).is_some());
    }

    #[test]
    fn a_failed_update_is_not_tried_again_by_itself() {
        let f = Found { name: "cmake".into(), title: "cmake".into(), ..formula("cmake") };
        let failed = Done { at: 1, title: "cmake".into(), from: "1.0".into(), to: "1.1".into(), ok: false, by_itself: true, message: "Error: broken".into() };
        let state = |f: Found, d: &[Done]| row(f, &Settings::default(), &InUse::default(), d).decision.state;
        assert_eq!(state(f.clone(), &[]), "auto");
        assert_eq!(state(f.clone(), &[failed.clone()]), "you");
        assert_eq!(state(Found { to: "1.2".into(), ..f }, &[failed]), "auto", "a newer version gets its chance");
    }

    #[test]
    fn apps_and_macos_are_never_installed_here() {
        let f = Found { source: "macos".into(), ..formula("macOS") };
        assert!(!install(vec![f], None, false, &|_, _, _| {})[0].0.ok);
    }

    /// Prints what this Mac would be told. Installs nothing.
    #[test]
    #[ignore]
    fn updates_of_this_mac() {
        let casks = Catalogue::read();
        let brew = Brew::find().expect("Homebrew");
        let mut list = sources::homebrew(&brew, &casks).unwrap();
        list.extend(sources::other_apps(&casks));
        list.extend(["npm", "pnpm"].iter().filter_map(|m| sources::node_tools(m)).flat_map(|r| r.unwrap_or_default()));
        list.extend(sources::app_store().and_then(|r| r.ok()).unwrap_or_default());
        let (cfg, seen) = (Settings::default(), in_use::look());
        let mut rows: Vec<Row> = list.into_iter().map(|f| row(f, &cfg, &seen, &[])).collect();
        rows.sort_by(|a, b| a.decision.state.cmp(&b.decision.state));
        for r in rows {
            println!("{:<9} {:<8} {:<34} {} -> {}  | {}", r.decision.state, r.found.source, r.found.title, r.found.from, r.found.to, r.decision.why);
        }
    }
}
