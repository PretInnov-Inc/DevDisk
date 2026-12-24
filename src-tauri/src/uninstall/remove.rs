/// Carrying out an uninstall, one visible step at a time.
///
/// Order matters: quit first, then the parts only an administrator may move,
/// then the app, then its files. If a step before the files fails, the files
/// stay, because an app that is still there still needs them. Every step has
/// a time limit, so nothing here can wait forever.

use super::{owner, processes, Plan};
use crate::actions::{self, guard};
use crate::types::{ExecReport, ItemResult};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct Step {
    /// quit · admin · app · files
    pub id: String,
    /// running · done · failed
    pub state: String,
    pub text: String,
}

pub type Tell<'a> = &'a (dyn Fn(Step) + Sync);

fn say(tell: Tell, id: &str, state: &str, text: impl Into<String>) {
    tell(Step { id: id.into(), state: state.into(), text: text.into() });
}

const QUIT_TIME: Duration = Duration::from_secs(12);

/// Uninstall the app at `path` and remove `chosen` of its files (paths from
/// its plan). Everything goes to the Trash. `dry_run` only says what would
/// happen. `force` ends the app even if it does not quit by itself.
pub fn run(path: &str, chosen: &[String], dry_run: bool, force: bool, tell: Tell) -> Result<ExecReport> {
    let plan = super::plan(path)?;
    if let Some(why) = &plan.app.locked {
        bail!("{why}");
    }
    if let Some(why) = &plan.finder_first {
        bail!("{why}");
    }
    // only what the fresh plan offers, whatever was asked for
    let mut results: Vec<ItemResult> = Vec::new();
    let mut wanted: Vec<&owner::Item> = Vec::new();
    for c in chosen {
        match plan.items.iter().find(|i| &i.path == c) {
            Some(i) if wanted.iter().any(|w| w.path == i.path) => {}
            Some(i) => wanted.push(i),
            None if !Path::new(c).exists() => results.push(actions::result(c, "missing", "already gone", 0)),
            None => results.push(actions::result(c, "blocked", "not one of this app's files", 0)),
        }
    }
    if dry_run {
        if !plan.app_gone {
            results.push(actions::result(path, "would_trash", "the app", plan.app.size));
        }
        results.extend(wanted.iter().map(|i| actions::result(&i.path, "would_trash", &i.reason, i.size)));
        return Ok(actions::build_report(true, results));
    }

    let _lock = actions::lock();
    let started = chrono::Local::now();
    let outcome = carry_out(&plan, &wanted, force, tell, &mut results);
    let mut report = actions::build_report(false, results);
    // whatever did move is recorded, also when a later step failed
    actions::log_session(&format!("uninstall {}", plan.app.name), started, &mut report);
    outcome.map(|_| report)
}

fn carry_out(plan: &Plan, wanted: &[&owner::Item], force: bool, tell: Tell, results: &mut Vec<ItemResult>) -> Result<()> {
    let app = Path::new(&plan.app.path);
    let home = guard::canonical_home().context("cannot determine the home folder")?;

    // 1. Nothing may be running from the app while it is taken away.
    if !plan.app_gone {
        say(tell, "quit", "running", format!("Closing {}", plan.app.name));
        if let Err(e) = quit(&plan.app.bundle_id, app, force) {
            say(tell, "quit", "failed", e.to_string());
            return Err(e);
        }
        say(tell, "quit", "done", format!("{} is closed", plan.app.name));
    }
    for i in wanted.iter().filter(|i| i.kind == "launch" && !i.needs_admin) {
        stop_launch_item(Path::new(&i.path), false);
    }

    // 2. What belongs to the system is handed over by the administrator helper.
    let mut admin: Vec<String> = wanted.iter().filter(|i| i.needs_admin).map(|i| i.path.clone()).collect();
    if plan.app_needs_admin && !plan.app_gone {
        admin.insert(0, plan.app.path.clone());
    }
    let mut held: HashMap<String, Handed> = HashMap::new();
    if !admin.is_empty() {
        say(tell, "admin", "running", "Waiting for your password in the macOS window");
        match ask_admin(&plan.app.path, &admin) {
            Ok(h) => held = h.into_iter().map(|h| (h.path.clone(), h)).collect(),
            Err(e) => {
                say(tell, "admin", "failed", e.to_string());
                bail!("Nothing was removed: {e}");
            }
        }
        say(tell, "admin", "done", "macOS allowed the changes");
    }
    let moved = |path: &str, bundle: bool| -> Result<PathBuf, String> {
        match held.get(path) {
            Some(Handed { now_at: Some(at), .. }) => actions::trash_handed_over(Path::new(at)),
            Some(Handed { error, .. }) => Err(error.clone().unwrap_or_else(|| "the administrator helper could not move it".into())),
            None if bundle => actions::trash_app_bundle(Path::new(path), &home),
            None => actions::trash_app_item(Path::new(path), &home),
        }
    };

    // 3. The app itself. If it cannot go, its files stay.
    if !plan.app_gone {
        say(tell, "app", "running", format!("Moving {} to the Trash", plan.app.name));
        match moved(&plan.app.path, true) {
            Ok(at) => results.push(actions::trashed(&plan.app.path, plan.app.size, at)),
            Err(e) => {
                results.push(actions::result(&plan.app.path, "failed", &e, plan.app.size));
                // parts the helper already took are not lost
                for i in wanted.iter().filter(|i| held.get(&i.path).map(|h| h.now_at.is_some()).unwrap_or(false)) {
                    if let Ok(at) = moved(&i.path, false) {
                        results.push(actions::trashed(&i.path, i.size, at));
                    }
                }
                say(tell, "app", "failed", e.clone());
                return Ok(());
            }
        }
        say(tell, "app", "done", format!("{} is in the Trash", plan.app.name));
        forget_app(app);
    }

    // 4. Its files.
    let total = wanted.len();
    for (n, i) in wanted.iter().enumerate() {
        say(tell, "files", "running", format!("Moving its files to the Trash: {} of {total}", n + 1));
        results.push(match moved(&i.path, false) {
            Ok(at) => actions::trashed(&i.path, i.size, at),
            Err(e) => actions::result(&i.path, "failed", &e, i.size),
        });
    }
    let failed = results.iter().filter(|r| r.status == "failed").count();
    if total > 0 {
        let text = if failed == 0 { format!("{total} of its files are in the Trash") } else { format!("{failed} of its files could not be moved") };
        say(tell, "files", if failed == 0 { "done" } else { "failed" }, text);
    }
    Ok(())
}

// ── Closing the app ───────────────────────────────────────────────────────────

fn quit(bundle_id: &str, app: &Path, force: bool) -> Result<()> {
    let from_app = || -> Vec<i32> { processes().into_iter().filter(|(_, p)| p.starts_with(app)).map(|(pid, _)| pid).collect() };
    if from_app().is_empty() {
        return Ok(());
    }
    let wait = |limit: Duration, done: &dyn Fn() -> bool| {
        let until = Instant::now() + limit;
        while !done() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(250));
        }
        done()
    };
    let main_is_open = || crate::native::is_open(bundle_id, app);
    crate::native::ask_to_quit(bundle_id, app);
    if !wait(QUIT_TIME, &|| !main_is_open()) && !force {
        bail!("The app did not close. It may be asking to save something: answer it, then try again. Nothing was removed.");
    }
    // Helpers in the background have no window and nothing to save.
    for signal in [libc::SIGTERM, libc::SIGKILL] {
        for pid in from_app() {
            unsafe { libc::kill(pid, signal) };
        }
        if wait(Duration::from_secs(3), &|| from_app().is_empty()) {
            return Ok(());
        }
    }
    // What is left runs as another user (a system service). The administrator
    // step stops it together with its launch item.
    Ok(())
}

/// Tell launchd to stop and forget a launch item before its file goes.
fn stop_launch_item(plist: &Path, system: bool) {
    let domain = if system { "system".to_string() } else { format!("gui/{}", unsafe { libc::getuid() }) };
    let mut cmd = Command::new("/bin/launchctl");
    cmd.arg("bootout").arg(domain).arg(plist);
    let _ = crate::proc::run_with_timeout(cmd, Duration::from_secs(10));
}

/// Drop the app from "Open with" menus.
fn forget_app(app: &Path) {
    let mut cmd = Command::new("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister");
    cmd.arg("-u").arg(app);
    let _ = crate::proc::run_with_timeout(cmd, Duration::from_secs(10));
}

// ── The administrator's part ──────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
struct Request {
    app: String,
    paths: Vec<String>,
    uid: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct Handed {
    path: String,
    now_at: Option<String>,
    error: Option<String>,
}

pub(crate) fn to_hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn from_hex(hex: &str) -> Result<String> {
    if hex.len() % 2 != 0 || !hex.is_ascii() {
        bail!("unreadable request");
    }
    let bytes: Result<Vec<u8>, _> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16)).collect();
    Ok(String::from_utf8(bytes?)?)
}

fn ask_admin(app: &str, paths: &[String]) -> Result<Vec<Handed>> {
    let request = Request { app: app.into(), paths: paths.to_vec(), uid: unsafe { libc::getuid() } };
    // plain letters and digits: nothing in it can mean anything to a shell
    let arg = to_hex(&serde_json::to_string(&request)?);
    let name = Path::new(app).file_stem().unwrap_or_default().to_string_lossy().to_string();
    let out = crate::system::smc_fan::run_self_as_admin(
        &["app-remove", &arg],
        &format!("DevDisk needs an administrator to remove {name} and the parts it installed for all users."),
    )?;
    serde_json::from_str(out.trim()).context("the administrator helper returned an unreadable answer")
}

/// Where the helper puts things. Only root can write here, so nobody can
/// swap a folder underneath it while it works.
const HANDOVER: &str = "/Library/Application Support/DevDisk/Removed";

/// `devdisk app-remove <hex>`, running as root. It believes nothing in the
/// request: the plan is made again here, and only paths in it are touched.
/// It deletes nothing. It moves the items aside and gives them to the user,
/// who then puts them in the Trash.
pub fn helper_main(arg: &str) -> Result<String> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("needs administrator rights");
    }
    let request: Request = serde_json::from_str(&from_hex(arg)?).context("unreadable request")?;
    if request.uid < 500 {
        bail!("not a user account");
    }
    let (home, gid) = account(request.uid)?;
    let app_path = Path::new(&request.app);
    if let Some(why) = guard::deny_app_bundle(app_path, &home) {
        bail!("{why}");
    }
    let app = super::apps::read(app_path).context("the app is no longer there")?;
    let plan = super::plan_for(&app, false, &home)?;
    if plan.app.locked.is_some() || plan.finder_first.is_some() {
        bail!("this app cannot be uninstalled by DevDisk");
    }

    let place = new_place()?;
    let mut handed = Vec::new();
    for (n, path) in request.paths.iter().enumerate() {
        let listed = *path == plan.app.path || plan.items.iter().any(|i| &i.path == path);
        let done = if listed { hand_over(Path::new(path), &place.join(n.to_string()), request.uid, gid) } else { Err("not one of this app's files".into()) };
        handed.push(match done {
            Ok(at) => Handed { path: path.clone(), now_at: Some(at.to_string_lossy().into()), error: None },
            Err(e) => Handed { path: path.clone(), now_at: None, error: Some(e) },
        });
    }
    for n in 0..request.paths.len() {
        let _ = own(&place.join(n.to_string()), request.uid, gid);
    }
    // last: from here on the user may take the items out
    own(&place, request.uid, gid)?;
    Ok(serde_json::to_string(&handed)?)
}

/// Hand a single system file over to the user, for their Trash.
pub(crate) fn hand_over_one(path: &Path, uid: u32) -> Result<PathBuf> {
    let (_, gid) = account(uid)?;
    let place = new_place()?;
    let at = hand_over(path, &place.join("0"), uid, gid).map_err(anyhow::Error::msg)?;
    own(&place.join("0"), uid, gid)?;
    own(&place, uid, gid)?;
    Ok(at)
}

/// A new folder that only root can look into until it is handed over.
fn new_place() -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::create_dir_all(HANDOVER)?;
    let place = Path::new(HANDOVER).join(format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&place)?;
    Ok(place)
}

fn hand_over(path: &Path, slot: &Path, uid: u32, gid: u32) -> Result<PathBuf, String> {
    if path.starts_with("/Library/LaunchDaemons") {
        stop_launch_item(path, true);
    }
    // its own folder, so the item keeps its name in the Trash
    std::fs::create_dir(slot).map_err(|e| e.to_string())?;
    let to = slot.join(path.file_name().ok_or("no name")?);
    move_without_links(path, &to).map_err(|e| match e.raw_os_error() {
        Some(libc::EPERM) => "macOS refused, even to the administrator. Allow DevDisk in System Settings → Privacy & Security → App Management.".to_string(),
        _ => e.to_string(),
    })?;
    own_tree(&to, uid, gid).map_err(|e| e.to_string())?;
    Ok(to)
}

fn c_path(path: &Path) -> std::io::Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}

fn open_at(dir: libc::c_int, name: &CStr, flags: libc::c_int) -> std::io::Result<OwnedFd> {
    let fd = unsafe { libc::openat(dir, name.as_ptr(), flags | libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK) };
    if fd < 0 { Err(std::io::Error::last_os_error()) } else { Ok(unsafe { OwnedFd::from_raw_fd(fd) }) }
}

/// Rename that refuses if any folder on the way to `from` is a link. The user
/// owns some of those folders and could otherwise point one of them at a
/// system folder after the plan was made.
fn move_without_links(from: &Path, to: &Path) -> std::io::Result<()> {
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
    let parent = open_at(libc::AT_FDCWD, &c_path(from.parent().ok_or_else(bad)?)?, libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)?;
    let name = CString::new(from.file_name().ok_or_else(bad)?.as_bytes())?;
    let to = c_path(to)?;
    if unsafe { libc::renameat(parent.as_raw_fd(), name.as_ptr(), libc::AT_FDCWD, to.as_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Give `top` and everything in it to the user.
///
/// Works on opened files, never on paths: whoever still has one of these
/// folders open can change what a path means, but not what is already open.
/// A file with a second name is left as it is, because the other name may be
/// a system file. The user can still remove it from a folder they own.
fn own_tree(top: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    let fd = open_at(libc::AT_FDCWD, &c_path(top)?, libc::O_SYMLINK)?;
    let device = stat(&fd)?.st_dev;
    own_open(fd, device, uid, gid)
}

fn stat(fd: &OwnedFd) -> std::io::Result<libc::stat> {
    let mut s = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd.as_raw_fd(), s.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { s.assume_init() })
}

fn own_open(fd: OwnedFd, device: libc::dev_t, uid: u32, gid: u32) -> std::io::Result<()> {
    let s = stat(&fd)?;
    if s.st_dev != device {
        return Ok(());
    }
    if s.st_mode & libc::S_IFMT == libc::S_IFDIR {
        for name in names_in(&fd)? {
            // a socket cannot be opened, and something may just have gone
            if let Ok(child) = open_at(fd.as_raw_fd(), &name, libc::O_SYMLINK) {
                own_open(child, device, uid, gid)?;
            }
        }
    } else if s.st_nlink > 1 {
        return Ok(());
    }
    if (s.st_uid, s.st_gid) != (uid, gid) && unsafe { libc::fchown(fd.as_raw_fd(), uid, gid) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// The names in an open folder.
fn names_in(fd: &OwnedFd) -> std::io::Result<Vec<CString>> {
    let dir = unsafe { libc::fdopendir(fd.try_clone()?.into_raw_fd()) };
    if dir.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let mut names = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name != c"." && name != c".." {
            names.push(name.to_owned());
        }
    }
    unsafe { libc::closedir(dir) };
    Ok(names)
}

/// chown that never follows a link.
fn own(path: &Path, uid: u32, gid: u32) -> Result<()> {
    let c = c_path(path)?;
    if unsafe { libc::lchown(c.as_ptr(), uid, gid) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

/// Home folder and group of an account, from the system's own records.
fn account(uid: u32) -> Result<(PathBuf, u32)> {
    let p = unsafe { libc::getpwuid(uid) };
    if p.is_null() {
        bail!("no such account");
    }
    let dir = unsafe { std::ffi::CStr::from_ptr((*p).pw_dir) }.to_str()?;
    Ok((Path::new(dir).canonicalize()?, unsafe { (*p).pw_gid }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_survives_the_trip_and_holds_nothing_a_shell_reads() {
        let text = r#"{"app":"/Applications/It's $(x) `y`.app","paths":["ü"],"uid":501}"#;
        let hex = to_hex(text);
        assert!(hex.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_eq!(from_hex(&hex).unwrap(), text);
        for bad in ["a", "zz", "ü1"] {
            assert!(from_hex(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_helper_does_nothing_without_administrator_rights() {
        assert!(helper_main(&to_hex(r#"{"app":"/Applications/X.app","paths":[],"uid":501}"#)).is_err());
    }

    #[test]
    fn accounts_come_from_the_system() {
        let (home, _) = account(unsafe { libc::getuid() }).unwrap();
        assert_eq!(home, guard::canonical_home().unwrap());
        assert!(account(4_000_000).is_err());
    }

    /// A new empty folder without links in its path.
    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().canonicalize().unwrap().join(format!("devdisk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_folder_swapped_for_a_link_is_not_followed() {
        let d = scratch("links");
        std::fs::create_dir_all(d.join("system")).unwrap();
        std::fs::create_dir_all(d.join("mine")).unwrap();
        std::fs::write(d.join("system/com.v.app"), "x").unwrap();
        std::fs::write(d.join("mine/com.v.app"), "y").unwrap();
        std::os::unix::fs::symlink(d.join("system"), d.join("swapped")).unwrap();

        assert!(move_without_links(&d.join("swapped/com.v.app"), &d.join("out")).is_err());
        assert!(d.join("system/com.v.app").exists() && !d.join("out").exists());
        move_without_links(&d.join("mine/com.v.app"), &d.join("out")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("out")).unwrap(), "y");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Any member of a second group may give their own files to it, so this
    /// shows what is handed over without administrator rights.
    #[test]
    fn a_file_with_a_second_name_is_not_handed_over() {
        use std::os::unix::fs::MetadataExt;
        let d = scratch("own");
        let gid = |p: &str| std::fs::symlink_metadata(d.join(p)).unwrap().gid();
        std::fs::create_dir_all(d.join("App/deep")).unwrap();
        for f in ["outside", "target", "App/one", "App/deep/two"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        std::fs::hard_link(d.join("outside"), d.join("App/deep/second-name")).unwrap();
        std::os::unix::fs::symlink(d.join("target"), d.join("App/link")).unwrap();

        let uid = unsafe { libc::getuid() };
        let before = gid("outside");
        let mut groups = [0; 64];
        let n = unsafe { libc::getgroups(64, groups.as_mut_ptr()) }.max(0) as usize;
        let other = groups[..n].iter().copied().find(|g| *g != before).expect("a second group");
        own_tree(&d.join("App"), uid, other).unwrap();

        for p in ["App", "App/one", "App/deep", "App/deep/two", "App/link"] {
            assert_eq!(gid(p), other, "{p}");
        }
        assert_eq!((gid("outside"), gid("target")), (before, before), "something outside was changed");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The whole way with a real app: made here, opened, uninstalled into the
    /// real Trash, put back, uninstalled again. A second app of the same name
    /// must keep everything. Uses only files it creates itself.
    ///   cargo test --lib a_throwaway_app -- --ignored --nocapture
    #[test]
    #[ignore = "opens, trashes and restores a throwaway app"]
    fn a_throwaway_app_goes_completely_and_comes_back() {
        let home = guard::canonical_home().unwrap();
        let lib = home.join("Library");
        let make = |folder: &str, id: &str| {
            let app = home.join("Applications").join(folder).join("DevDiskTrial.app");
            std::fs::create_dir_all(app.parent().unwrap()).unwrap();
            let ok = Command::new("/usr/bin/osacompile").args(["-s", "-e", "on idle\nreturn 5\nend idle", "-o"]).arg(&app).status().unwrap();
            assert!(ok.success());
            for (k, v) in [("CFBundleIdentifier", id), ("CFBundleName", "DevDiskTrial")] {
                let plist = app.join("Contents/Info.plist");
                Command::new("/usr/bin/plutil").args(["-replace", k, "-string", v]).arg(plist).status().unwrap();
            }
            Command::new("/usr/bin/codesign").args(["-f", "-s", "-"]).arg(&app).output().unwrap();
            app
        };
        let mine = make("DevDisk trial A", "com.devdisk.trial.one");
        let other = make("DevDisk trial B", "com.devdisk.trial.two");
        let put = |rel: &str| {
            let p = lib.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "trial").unwrap();
            p
        };
        let own = [put("Application Support/com.devdisk.trial.one/db"), put("Caches/com.devdisk.trial.one/x"), put("Preferences/com.devdisk.trial.one.plist")];
        // macOS throws away a settings file it cannot read
        let xml = "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>a</key><integer>1</integer></dict></plist>";
        std::fs::write(&own[2], xml).unwrap();
        let foreign = [put("Application Support/com.devdisk.trial.two/db"), put("Application Support/DevDiskTrial/shared")];

        assert!(Command::new("/usr/bin/open").args(["-g", "-n"]).arg(&mine).status().unwrap().success());
        let running = || processes().iter().any(|(_, p)| p.starts_with(&mine));
        for _ in 0..40 {
            if running() { break }
            std::thread::sleep(Duration::from_millis(250));
        }
        assert!(running(), "the trial app did not start");
        std::thread::sleep(Duration::from_secs(1));

        let path = mine.to_string_lossy().to_string();
        let plan = crate::uninstall::plan(&path).unwrap();
        let chosen: Vec<String> = plan.items.iter().map(|i| i.path.clone()).collect();
        println!("offered: {chosen:#?}\nkept: {:#?}", plan.kept);
        let mut ask = chosen.clone();
        ask.push(foreign[0].parent().unwrap().to_string_lossy().into());
        let dry = run(&path, &ask, true, false, &|_| ()).unwrap();
        assert_eq!(dry.blocked, 1);
        assert!(mine.exists() && running(), "a preview changes nothing");

        let began = Instant::now();
        let report = run(&path, &ask, false, false, &|s| println!("{:>6} {:<8} {}", began.elapsed().as_millis(), s.state, s.text)).unwrap();
        println!("{}", report.mole_output);
        assert!(!mine.exists() && !running() && own.iter().all(|p| !p.exists()));
        assert!(other.exists() && foreign.iter().all(|p| p.exists()), "the other app lost something");

        let session = crate::actions::restore_log::read_restore_log(200).unwrap().into_iter().find(|e| e.command.contains("DevDiskTrial")).unwrap();
        for p in &session.paths {
            println!("put back {} -> {:?}", p.path, crate::actions::put_back(&session.started_at, &p.path));
        }
        let restored = mine.exists() && own.iter().all(|p| p.exists());

        // tidy up: only what this test made, and its own line in the history
        for p in session.paths.iter().filter_map(|p| p.trash.as_deref()) {
            if p.contains("rial") { let _ = std::fs::remove_dir_all(p); let _ = std::fs::remove_file(p); }
        }
        for p in [&mine, &other] { let _ = std::fs::remove_dir_all(p.parent().unwrap()); }
        for d in ["Application Support/com.devdisk.trial.one", "Application Support/com.devdisk.trial.two", "Application Support/DevDiskTrial", "Caches/com.devdisk.trial.one"] {
            let _ = std::fs::remove_dir_all(lib.join(d));
        }
        let _ = std::fs::remove_file(&own[2]);
        let log = home.join(".devdisk/restore-log.jsonl");
        let text = std::fs::read_to_string(&log).unwrap();
        std::fs::write(&log, text.lines().filter(|l| !l.contains("uninstall DevDiskTrial")).map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        assert!(restored, "not everything came back");
    }
}
