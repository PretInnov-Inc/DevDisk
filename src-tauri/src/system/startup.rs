/// Everything that starts by itself on this Mac, and the changes macOS lets
/// an app make to it.
///
/// Read from four places, because no single one is complete:
///   * the launch item files (what is installed),
///   * launchd (what is switched off, what runs now),
///   * macOS's background item records (`sfltool dumpbtm`: who made it, what
///     the user allowed in System Settings),
///   * the crontab and the list of system extensions.
///
/// Changing: launch items can be added, switched and removed; login items can
/// be added and removed; cron lines can be switched and removed. What an app
/// registers through macOS itself can only be switched in System Settings,
/// so those rows are read-only and say so. Nothing of Apple's is listed.

use crate::proc::run_with_timeout;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Mutex;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
pub struct StartupItem {
    /// Names the item in later requests; looked up again before any change.
    pub id: String,
    pub name: String,
    pub maker: String,
    /// login · agent · daemon · app_part · cron · extension
    pub kind: String,
    pub on: bool,
    pub running: bool,
    /// "you" · "everyone"
    pub scope: String,
    /// The file or app that defines it.
    pub path: String,
    /// What it starts.
    pub program: String,
    /// "At login" · "Every 30 minutes" · "Always kept running" …
    pub when: String,
    /// The app it belongs to, for its icon.
    pub app: Option<String>,
    pub can_switch: bool,
    pub can_remove: bool,
    pub needs_admin: bool,
    /// Made here, so its details can be edited here.
    pub job: Option<Job>,
    /// Something worth knowing, such as a program that no longer exists.
    pub problem: Option<String>,
    /// Why it cannot be changed here.
    pub locked: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StartupList {
    pub items: Vec<StartupItem>,
    pub warnings: Vec<String>,
    /// Whether macOS's own records are in it: apps opened at login, and what
    /// apps registered themselves.
    pub complete: bool,
}

const OURS: &str = "com.guptaji.devdisk.job.";
const OFF_MARK: &str = "#devdisk-off# ";

fn output(bin: &str, args: &[&str], secs: u64) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    run_with_timeout(cmd, Duration::from_secs(secs)).ok().filter(|o| !o.timed_out).map(|o| o.stdout)
}

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

fn home() -> Result<PathBuf> {
    crate::actions::guard::canonical_home().context("cannot determine the home folder")
}

// ── macOS's own records ───────────────────────────────────────────────────────

/// macOS shows an administrator prompt each time these are read, so they are
/// read only when the user asks, and kept until DevDisk quits.
static RECORDS: Mutex<Option<Vec<Record>>> = Mutex::new(None);

fn records() -> std::sync::MutexGuard<'static, Option<Vec<Record>>> {
    RECORDS.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Record {
    uid: i64,
    name: String,
    maker: String,
    kind: u32,
    enabled: bool,
    allowed: bool,
    identifier: String,
    url: String,
    parent: String,
}

fn parse_btm(text: &str, home: &str) -> Vec<Record> {
    let mut out: Vec<Record> = Vec::new();
    let mut section = i64::MIN;
    let mut current: Option<Record> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Records for UID ") {
            out.extend(current.take());
            section = rest.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(i64::MIN);
            continue;
        }
        if t.len() > 2 && t.starts_with('#') && t.ends_with(':') && t[1..t.len() - 1].chars().all(|c| c.is_ascii_digit()) {
            out.extend(current.take());
            current = Some(Record { uid: section, ..Default::default() });
            continue;
        }
        let (Some(r), Some((key, value))) = (current.as_mut(), t.split_once(": ")) else { continue };
        let value = value.trim();
        match key {
            "Name" => r.name = value.into(),
            "Developer Name" if !matches!(value, "(null)" | "Unknown Developer") => r.maker = value.into(),
            "Type" => {
                let hex = value.rsplit("(0x").next().unwrap_or("").trim_end_matches(')');
                r.kind = u32::from_str_radix(hex, 16).unwrap_or(0);
            }
            "Disposition" => {
                r.enabled = value.starts_with("[enabled");
                r.allowed = value.contains(", allowed");
            }
            // "8.com.vendor.agent": a number for the kind, then the id
            "Identifier" => r.identifier = after_number(value),
            "Parent Identifier" => r.parent = after_number(value),
            "URL" if value != "(null)" => {
                let plain = value.strip_prefix("file://").unwrap_or(value).trim_end_matches('/');
                r.url = match plain.strip_prefix(&format!("/Users/{section}/")) {
                    Some(rest) => format!("{home}/{rest}"),
                    None => plain.into(),
                };
            }
            _ => {}
        }
    }
    out.extend(current);
    out
}

fn after_number(id: &str) -> String {
    match id.split_once('.') {
        Some((n, rest)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => rest.into(),
        _ => id.into(),
    }
}

/// `"label" => disabled` lines of `launchctl print-disabled`.
fn parse_disabled(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(|l| {
            let (label, state) = l.trim().split_once(" => ")?;
            matches!(state.trim(), "disabled" | "true").then(|| label.trim_matches('"').to_string())
        })
        .collect()
}

/// Labels with a process id, from `launchctl list`.
fn parse_running(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let pid = f.next()?;
            f.next()?;
            pid.parse::<u32>().ok().filter(|p| *p > 0).and_then(|_| f.next()).map(str::to_string)
        })
        .collect()
}

// ── Reading ───────────────────────────────────────────────────────────────────

/// `ask`: also read macOS's own records, which brings up its password prompt.
pub fn list(ask: bool) -> Result<StartupList> {
    let home = home()?;
    let gui = format!("gui/{}", uid());
    let mut warnings = Vec::new();
    let (off_user, off_system, run_user, run_system, cron, extensions) = std::thread::scope(|s| {
        let a = s.spawn(|| output("/bin/launchctl", &["print-disabled", &gui], 10));
        let b = s.spawn(|| output("/bin/launchctl", &["print-disabled", "system"], 10));
        let c = s.spawn(|| output("/bin/launchctl", &["list"], 10));
        let d = s.spawn(|| output("/bin/launchctl", &["print", "system"], 10));
        let e = s.spawn(|| output("/usr/bin/crontab", &["-l"], 10));
        let f = s.spawn(|| output("/usr/bin/systemextensionsctl", &["list"], 10));
        let get = |h: std::thread::ScopedJoinHandle<Option<String>>| h.join().ok().flatten();
        (get(a), get(b), get(c), get(d), get(e), get(f))
    });
    if ask {
        // the time it takes someone to type a password
        let text = output("/usr/bin/sfltool", &["dumpbtm"], 120).unwrap_or_default();
        let found = parse_btm(&text, &home.to_string_lossy());
        if found.is_empty() {
            warnings.push("macOS did not share its own records, so apps that open at login are still missing here.".into());
        } else {
            *records() = Some(found);
        }
    }
    let known_records = records().clone();
    let complete = known_records.is_some();
    let records = known_records.unwrap_or_default();
    let off_user = parse_disabled(off_user.as_deref().unwrap_or(""));
    let off_system = parse_disabled(off_system.as_deref().unwrap_or(""));
    let run_user = parse_running(run_user.as_deref().unwrap_or(""));
    let run_system = parse_running(run_system.as_deref().unwrap_or(""));

    let mut items = Vec::new();
    for (dir, daemon, admin) in launch_folders(&home) {
        for file in plists_in(&dir) {
            let (off, run) = if daemon { (&off_system, &run_system) } else { (&off_user, &run_user) };
            if let Some(i) = launch_item(&file, daemon, admin, off, run, &records) {
                items.push(i);
            }
        }
    }
    let known: HashSet<String> = items.iter().map(|i| i.path.clone()).collect();
    items.extend(registered(&records, &known));
    items.extend(cron_items(cron.as_deref().unwrap_or("")));
    items.extend(extension_items(extensions.as_deref().unwrap_or("")));
    items.sort_by(|a, b| b.on.cmp(&a.on).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())).then(a.id.cmp(&b.id)));
    items.dedup_by(|a, b| a.id == b.id);
    Ok(StartupList { items, warnings, complete })
}

/// (folder, started by the system itself?, needs an administrator to change?)
fn launch_folders(home: &Path) -> [(PathBuf, bool, bool); 3] {
    [
        (home.join("Library/LaunchAgents"), false, false),
        ("/Library/LaunchAgents".into(), false, true),
        ("/Library/LaunchDaemons".into(), true, true),
    ]
}

fn plists_in(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e == "plist").unwrap_or(false))
        .filter(|p| !is_apples(&p.file_name().unwrap_or_default().to_string_lossy()))
        .collect()
}

fn is_apples(label: &str) -> bool {
    label.to_lowercase().starts_with("com.apple.")
}

/// The .app a program sits in.
fn app_around(program: &str) -> Option<String> {
    let end = program.find(".app/")? + 4;
    Some(program[..end].to_string()).filter(|p| Path::new(p).is_dir())
}

fn launch_item(
    file: &Path,
    daemon: bool,
    admin: bool,
    off: &HashSet<String>,
    running: &HashSet<String>,
    records: &[Record],
) -> Option<StartupItem> {
    let path = file.to_string_lossy().to_string();
    let record = records.iter().find(|r| r.url == path && (r.uid == uid() as i64 || daemon)).or_else(|| records.iter().find(|r| r.url == path));
    let (label, program, args) = crate::uninstall::owner::launch_program(file).unwrap_or_default();
    if is_apples(&label) {
        return None;
    }
    let program = program.to_string_lossy().to_string();
    let bundle_program = plist::Value::from_file(file)
        .ok()
        .and_then(|v| v.into_dictionary()?.get("BundleProgram")?.as_string().map(str::to_string));
    let missing = program.starts_with('/') && !Path::new(&program).exists();
    // `sh -c "…"` or `node /x/y.js`: the script is what may be gone
    let runs_scripts = ["sh", "bash", "zsh", "node", "ruby", "perl"].contains(&program.rsplit('/').next().unwrap_or(""))
        || program.contains("python");
    let script = args.get(1).filter(|_| runs_scripts).filter(|a| a.starts_with('/') && !a.contains(' ')).filter(|a| !Path::new(a).exists());
    let allowed = record.map(|r| r.allowed).unwrap_or(true);
    let switched_off = off.contains(&label);
    let problem = match () {
        _ if label.is_empty() => Some("This file is damaged or has no name, so macOS ignores it.".to_string()),
        _ if missing => Some(format!("It starts a program that no longer exists: {program}. Probably left by a removed app.")),
        _ if script.is_some() => Some(format!("It uses a file that no longer exists: {}", script.unwrap())),
        _ => None,
    };
    let ours = !daemon && !admin && label.starts_with(OURS);
    let name = match record {
        _ if ours => plist_text(file, "DevDiskName").unwrap_or_else(|| label.clone()),
        Some(r) if !r.name.is_empty() && !r.name.eq_ignore_ascii_case("sh") && r.name != label => r.name.clone(),
        _ => label.clone(),
    };
    // what the edit form starts from, without the shell around the command
    let job = ours.then(|| {
        let v = plist::Value::from_file(file).ok()?;
        let d = v.as_dictionary()?;
        Some(Job {
            id: Some(format!("file:{path}")),
            name: name.clone(),
            command: args.get(2)?.clone(),
            every_minutes: d.get("StartInterval").and_then(|v| v.as_unsigned_integer()).unwrap_or(0) as u32 / 60,
            at_login: d.get("RunAtLoad").and_then(|v| v.as_boolean()).unwrap_or(false),
        })
    }).flatten();
    Some(StartupItem {
        id: format!("file:{path}"),
        name: if name.is_empty() { file.file_stem()?.to_string_lossy().into() } else { name },
        maker: record.map(|r| r.maker.clone()).unwrap_or_default(),
        kind: if daemon { "daemon" } else { "agent" }.into(),
        on: !label.is_empty() && !switched_off && allowed,
        running: running.contains(&label),
        scope: if admin { "everyone" } else { "you" }.into(),
        when: schedule_of(file, if daemon { "At startup" } else { "At login" }),
        app: app_around(&program),
        program: job.as_ref().map(|j| j.command.clone()).or(bundle_program).unwrap_or(if args.len() > 1 { args.join(" ") } else { program }),
        path,
        can_switch: !label.is_empty() && allowed,
        can_remove: true,
        needs_admin: admin,
        job,
        problem,
        locked: (!allowed).then(|| "Switched off in System Settings. It can only be allowed again there.".to_string()),
    })
}

fn plist_text(file: &Path, key: &str) -> Option<String> {
    plist::Value::from_file(file).ok()?.as_dictionary()?.get(key)?.as_string().map(str::to_string)
}

fn schedule_of(file: &Path, start: &str) -> String {
    let Ok(v) = plist::Value::from_file(file) else { return String::new() };
    let Some(d) = v.as_dictionary() else { return String::new() };
    let yes = |k: &str| d.get(k).map(|v| v.as_boolean().unwrap_or(true)).unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    if yes("KeepAlive") {
        parts.push("Kept running".into());
    } else if yes("RunAtLoad") {
        parts.push(start.into());
    }
    if let Some(s) = d.get("StartInterval").and_then(|v| v.as_unsigned_integer()) {
        parts.push(match s {
            s if s % 86_400 == 0 && s > 0 => if s == 86_400 { "every day".into() } else { format!("every {} days", s / 86_400) },
            s if s % 3_600 == 0 && s > 0 => if s == 3_600 { "every hour".into() } else { format!("every {} hours", s / 3_600) },
            s if s >= 60 => format!("every {} minutes", s / 60),
            s => format!("every {s} seconds"),
        });
    }
    if d.contains_key("StartCalendarInterval") {
        parts.push("at set times".into());
    }
    if d.contains_key("WatchPaths") || d.contains_key("QueueDirectories") {
        parts.push("when certain files change".into());
    }
    if parts.is_empty() {
        return "When something asks for it".into();
    }
    let text = parts.join(", ");
    text[..1].to_uppercase() + &text[1..]
}

/// What apps registered through macOS itself, and apps opened at login.
fn registered(records: &[Record], known: &HashSet<String>) -> Vec<StartupItem> {
    let mine: Vec<&Record> = records.iter().filter(|r| r.uid == uid() as i64).collect();
    let app_of = |id: &str| mine.iter().find(|r| r.kind == 0x2 && r.identifier == id).copied();
    let mut out = Vec::new();
    for r in &mine {
        if is_apples(&r.identifier) || is_apples(&r.parent) || known.contains(&r.url) {
            continue;
        }
        let what = match r.kind {
            // an "app" record that is not enabled only holds the app's parts
            0x2 if r.enabled => "",
            0x4 => "Helper that opens at login",
            0x8 => "Background service",
            0x10 => "System service",
            0x2000 => "May run tasks in the background",
            _ => continue,
        };
        let owner = app_of(&r.parent);
        let app = if r.kind == 0x2 { r.url.clone() } else { owner.map(|o| o.url.clone()).unwrap_or_default() };
        let gone = !app.is_empty() && !Path::new(&app).exists();
        let login = r.kind == 0x2;
        out.push(StartupItem {
            id: format!("{}:{}", if login { "login" } else { "part" }, r.identifier),
            name: r.name.trim_end_matches(" - background tasks").to_string(),
            maker: if r.maker.is_empty() { owner.map(|o| o.maker.clone()).unwrap_or_default() } else { r.maker.clone() },
            kind: if login { "login" } else { "app_part" }.into(),
            on: r.enabled && r.allowed,
            running: false,
            scope: "you".into(),
            program: if login { app.clone() } else { what.into() },
            path: app.clone(),
            when: if r.kind == 0x2000 { "When macOS schedules it".into() } else { "At login".into() },
            app: Some(app).filter(|a| Path::new(a).is_dir()),
            can_switch: false,
            can_remove: login,
            needs_admin: false,
            job: None,
            problem: gone.then(|| "The app it belongs to is no longer there.".to_string()),
            locked: Some(if login {
                "Remove it here, or switch it in System Settings.".into()
            } else {
                "The app registered this with macOS. Only System Settings can switch it.".into()
            }),
        });
    }
    out
}

fn cron_items(text: &str) -> Vec<StartupItem> {
    text.lines()
        .filter_map(|line| {
            let (on, body) = match line.strip_prefix(OFF_MARK) {
                Some(rest) => (false, rest),
                None => (true, line),
            };
            let t = body.trim();
            // comments and settings such as PATH=… are not jobs
            if t.is_empty() || t.starts_with('#') || t.split_whitespace().next()?.contains('=') {
                return None;
            }
            let fields = if t.starts_with('@') { 1 } else { 5 };
            let mut rest = t;
            for _ in 0..fields {
                rest = rest.trim_start().split_once(char::is_whitespace)?.1;
            }
            let when = t[..t.len() - rest.len()].trim().to_string();
            let command = rest.trim().to_string();
            let first = command.split_whitespace().next()?.rsplit('/').next()?.to_string();
            Some(StartupItem {
                id: format!("cron:{t}"),
                name: first,
                maker: String::new(),
                kind: "cron".into(),
                on,
                running: false,
                scope: "you".into(),
                path: "crontab".into(),
                program: command,
                when: format!("Cron schedule {when}"),
                app: None,
                can_switch: true,
                can_remove: true,
                needs_admin: false,
                job: None,
                problem: None,
                locked: None,
            })
        })
        .collect()
}

fn extension_items(text: &str) -> Vec<StartupItem> {
    text.lines()
        .filter(|l| l.contains("[activated"))
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').map(str::trim).collect();
            let (id, _version) = f.get(3)?.split_once(' ').unwrap_or((f.get(3)?, ""));
            Some(StartupItem {
                id: format!("ext:{id}"),
                name: f.get(4)?.to_string(),
                maker: String::new(),
                kind: "extension".into(),
                on: l.contains("enabled]"),
                running: f.get(1) == Some(&"*"),
                scope: "everyone".into(),
                path: id.to_string(),
                program: id.to_string(),
                when: "Kept running by macOS".into(),
                app: None,
                can_switch: false,
                can_remove: false,
                needs_admin: false,
                job: None,
                problem: None,
                locked: Some("A system extension. macOS removes it together with its app.".into()),
            })
        })
        .collect()
}

// ── Changing ──────────────────────────────────────────────────────────────────

/// Switch an item on or off. `id` is only a key: the item is read again.
pub fn switch(id: &str, on: bool) -> Result<()> {
    if let Some(line) = id.strip_prefix("cron:") {
        return edit_cron(line, Some(on));
    }
    let file = launch_file(id)?;
    let (label, ..) = crate::uninstall::owner::launch_program(&file).context("this file cannot be read")?;
    check_label(&label)?;
    if file.starts_with("/Library/LaunchDaemons") {
        admin(&file, if on { "on" } else { "off" }, "change what starts with the system").map(|_| ())
    } else {
        set_state(&format!("gui/{}", uid()), &label, &file, on)
    }
}

/// `launchctl disable` lasts across restarts; bootout/bootstrap act now.
fn set_state(domain: &str, label: &str, file: &Path, on: bool) -> Result<()> {
    let target = format!("{domain}/{label}");
    let run = |args: &[&str]| -> Result<crate::proc::CmdOutput> {
        let mut cmd = Command::new("/bin/launchctl");
        cmd.args(args);
        run_with_timeout(cmd, Duration::from_secs(20))
    };
    let out = run(&[if on { "enable" } else { "disable" }, &target])?;
    if !out.success() {
        bail!("macOS refused: {}", out.combined().trim());
    }
    if on {
        let _ = run(&["bootstrap", domain, &file.to_string_lossy()]);
    } else {
        let _ = run(&["bootout", &target]);
    }
    Ok(())
}

/// Remove an item. Files go to the Trash and are recorded in the history.
pub fn remove(id: &str) -> Result<()> {
    if let Some(line) = id.strip_prefix("cron:") {
        return edit_cron(line, None);
    }
    if let Some(bundle) = id.strip_prefix("login:") {
        return remove_login_item(bundle);
    }
    let file = launch_file(id)?;
    let home = home()?;
    let started = chrono::Local::now();
    let _lock = crate::actions::lock();
    let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    let landed = if file.starts_with("/Library") {
        let at = admin(&file, "remove", "remove a startup item installed for all users")?.context("the helper did not return the file")?;
        crate::actions::trash_handed_over(&at)
    } else {
        if let Some((label, ..)) = crate::uninstall::owner::launch_program(&file) {
            let mut cmd = Command::new("/bin/launchctl");
            cmd.arg("bootout").arg(format!("gui/{}/{label}", uid()));
            let _ = run_with_timeout(cmd, Duration::from_secs(20));
        }
        crate::actions::trash_app_item(&file, &home)
    }
    .map_err(anyhow::Error::msg)?;
    let path = file.to_string_lossy().to_string();
    let mut report = crate::actions::build_report(false, vec![crate::actions::trashed(&path, size, landed)]);
    crate::actions::log_session("startup item", started, &mut report);
    Ok(())
}

/// The launch file an id names: directly inside one of the three folders, a
/// real file, and not Apple's.
fn launch_file(id: &str) -> Result<PathBuf> {
    let path = PathBuf::from(id.strip_prefix("file:").context("this item can only be changed in System Settings")?);
    check_launch_file(&path, &home()?)?;
    Ok(path)
}

fn check_launch_file(path: &Path, home: &Path) -> Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
    let in_place = launch_folders(home).iter().any(|(d, ..)| path.parent() == Some(d.as_path()));
    let plain = path.components().all(|c| !matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir));
    if !in_place || !plain || !name.ends_with(".plist") || is_apples(&name) {
        bail!("not a startup item DevDisk may change");
    }
    let m = std::fs::symlink_metadata(path).context("this item is no longer there")?;
    if m.is_dir() {
        bail!("not a startup item DevDisk may change");
    }
    Ok(())
}

fn check_label(label: &str) -> Result<()> {
    let fine = !label.is_empty() && label.len() < 200 && !label.contains('/') && !label.chars().any(|c| c.is_control() || c.is_whitespace());
    if !fine || is_apples(label) {
        bail!("this item has a name macOS cannot switch");
    }
    Ok(())
}

// ── Administrator part ────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize)]
struct Request {
    file: String,
    op: String,
    uid: u32,
}

fn admin(file: &Path, op: &str, what: &str) -> Result<Option<PathBuf>> {
    let r = Request { file: file.to_string_lossy().into(), op: op.into(), uid: uid() };
    let arg = crate::uninstall::remove::to_hex(&serde_json::to_string(&r)?);
    let out = super::smc_fan::run_self_as_admin(&["startup-item", &arg], &format!("DevDisk needs an administrator to {what}."))?;
    Ok(serde_json::from_str(out.trim())?)
}

/// `devdisk startup-item <hex>`, as root: one of three operations on one file
/// directly inside the two system launch folders.
pub fn helper_main(arg: &str) -> Result<String> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("needs administrator rights");
    }
    let r: Request = serde_json::from_str(&crate::uninstall::remove::from_hex(arg)?)?;
    let file = PathBuf::from(&r.file);
    if !file.starts_with("/Library") || r.uid < 500 {
        bail!("not a startup item DevDisk may change");
    }
    check_launch_file(&file, Path::new("/var/empty"))?;
    let label = crate::uninstall::owner::launch_program(&file).map(|(l, ..)| l).unwrap_or_default();
    let mut landed: Option<PathBuf> = None;
    match r.op.as_str() {
        "on" | "off" if file.starts_with("/Library/LaunchDaemons") => {
            check_label(&label)?;
            set_state("system", &label, &file, r.op == "on")?;
        }
        "remove" => landed = Some(crate::uninstall::remove::hand_over_one(&file, r.uid)?),
        _ => bail!("unknown request"),
    }
    Ok(serde_json::to_string(&landed)?)
}

// ── Login items and jobs of one's own ─────────────────────────────────────────

fn system_events(script: &[&str], args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args(["-e", "on run argv", "-e", "tell application \"System Events\""]);
    for line in script {
        cmd.args(["-e", line]);
    }
    cmd.args(["-e", "end tell", "-e", "end run"]).args(args);
    // includes the time to answer macOS's one-time permission question
    let out = run_with_timeout(cmd, Duration::from_secs(60))?;
    if !out.success() {
        if out.stderr.contains("-1743") {
            bail!("macOS did not allow it. Turn on DevDisk → System Events under Privacy & Security → Automation.");
        }
        bail!("macOS refused: {}", out.stderr.trim());
    }
    Ok(out.stdout)
}

/// Open an app at every login.
pub fn add_login_item(app: &str) -> Result<()> {
    let p = Path::new(app);
    if !p.is_absolute() || p.extension().map(|e| e != "app").unwrap_or(true) || !p.is_dir() {
        bail!("choose an app");
    }
    system_events(&["make login item at end with properties {path:(item 1 of argv), hidden:false}"], &[app])?;
    // so that it shows up without another password prompt
    if let Some(list) = records().as_mut() {
        let identifier = plist_text(&p.join("Contents/Info.plist"), "CFBundleIdentifier").unwrap_or_else(|| app.to_string());
        list.retain(|r| !(r.kind == 0x2 && r.uid == uid() as i64 && r.url == app));
        list.push(Record {
            uid: uid() as i64, kind: 0x2, enabled: true, allowed: true, identifier, url: app.to_string(),
            name: p.file_stem().unwrap_or_default().to_string_lossy().into(), ..Default::default()
        });
    }
    Ok(())
}

fn remove_login_item(bundle: &str) -> Result<()> {
    let mine = |r: &Record| r.kind == 0x2 && r.enabled && r.uid == uid() as i64 && r.identifier == bundle;
    let app = records().iter().flatten().find(|r| mine(r)).map(|r| r.url.clone()).context("this login item is no longer there")?;
    system_events(&["delete (every login item whose path is (item 1 of argv))"], &[&app])?;
    // its other parts keep their record, as macOS does
    records().iter_mut().flatten().filter(|r| mine(r)).for_each(|r| r.enabled = false);
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Job {
    /// Set when an existing job of ours is being changed.
    pub id: Option<String>,
    pub name: String,
    pub command: String,
    /// 0 = at login only
    pub every_minutes: u32,
    pub at_login: bool,
}

/// Create or change a job that runs a command as this user.
pub fn save_job(job: Job) -> Result<()> {
    let home = home()?;
    let dir = home.join("Library/LaunchAgents");
    let file = match &job.id {
        Some(id) => {
            let f = launch_file(id)?;
            if !f.file_name().unwrap_or_default().to_string_lossy().starts_with(OURS) {
                bail!("only jobs made in DevDisk can be edited here");
            }
            f
        }
        None => {
            let slug: String = job.name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            let slug = slug.trim_matches('-').chars().take(40).collect::<String>();
            let stamp = chrono::Local::now().format("%y%m%d%H%M%S");
            dir.join(format!("{OURS}{}{stamp}.plist", if slug.is_empty() { String::new() } else { format!("{slug}-") }))
        }
    };
    let label = file.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let content = job_plist(&job, &label)?;
    std::fs::create_dir_all(&dir)?;
    let domain = format!("gui/{}", uid());
    if job.id.is_some() {
        let _ = output("/bin/launchctl", &["bootout", &format!("{domain}/{label}")], 20);
    }
    content.to_file_xml(&file)?;
    set_state(&domain, &label, &file, true)
}

fn job_plist(job: &Job, label: &str) -> Result<plist::Value> {
    let (name, command) = (job.name.trim(), job.command.trim());
    if name.is_empty() || command.is_empty() {
        bail!("a job needs a name and a command");
    }
    if name.len() > 120 || command.len() > 4000 || job.every_minutes > 60 * 24 * 31 {
        bail!("that is too long");
    }
    if job.every_minutes == 0 && !job.at_login {
        bail!("choose when it should run");
    }
    let mut d = plist::Dictionary::new();
    d.insert("Label".into(), label.into());
    d.insert("DevDiskName".into(), name.into());
    let args = ["/bin/zsh", "-lc", command].map(plist::Value::from).to_vec();
    d.insert("ProgramArguments".into(), plist::Value::Array(args));
    d.insert("RunAtLoad".into(), job.at_login.into());
    if job.every_minutes > 0 {
        d.insert("StartInterval".into(), plist::Value::Integer((job.every_minutes as u64 * 60).into()));
    }
    Ok(plist::Value::Dictionary(d))
}

// ── Cron ──────────────────────────────────────────────────────────────────────

/// `on`: Some = switch, None = remove. Every other line stays as it is.
fn changed_cron(text: &str, job: &str, on: Option<bool>) -> Option<String> {
    let mut hit = false;
    let mut out = String::new();
    for line in text.lines() {
        let body = line.strip_prefix(OFF_MARK).unwrap_or(line);
        if !hit && body.trim() == job && !job.is_empty() {
            hit = true;
            match on {
                Some(true) => out.push_str(body),
                Some(false) => out.push_str(&format!("{OFF_MARK}{body}")),
                None => continue,
            }
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    hit.then_some(out)
}

fn edit_cron(job: &str, on: Option<bool>) -> Result<()> {
    let mut cmd = Command::new("/usr/bin/crontab");
    cmd.arg("-l");
    let now = run_with_timeout(cmd, Duration::from_secs(15))?;
    if !now.success() {
        bail!("the crontab could not be read");
    }
    let new = changed_cron(&now.stdout, job, on).context("this line is no longer in the crontab")?;
    let dir = home()?.join(".devdisk");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("crontab-before-last-change"), &now.stdout)?;
    let file = dir.join("crontab-new");
    std::fs::write(&file, new)?;
    let mut cmd = Command::new("/usr/bin/crontab");
    cmd.arg(&file);
    let out = run_with_timeout(cmd, Duration::from_secs(60))?;
    let _ = std::fs::remove_file(&file);
    if !out.success() {
        bail!("macOS refused the change: {}", out.stderr.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "========================\n Records for UID -2 : FFFF\n========================\n\n Items:\n\n #1:\n                 UUID: 1\n                 Name: svc\n       Developer Name: Vendor GmbH\n                 Type: legacy daemon (0x10010)\n          Disposition: [enabled, disallowed, notified] (0x9)\n           Identifier: 16.com.vendor.svc\n                  URL: /Library/LaunchDaemons/com.vendor.svc.plist\n    Parent Identifier: Vendor GmbH\n\n========================\n Records for UID 501 : AAAA\n========================\n #1:\n                 Name: Editor\n                 Type: app (0x2)\n          Disposition: [disabled, allowed, not notified] (0x2)\n           Identifier: 2.com.v.editor\n                  URL: file:///Applications/Editor.app/\n  Embedded Item Identifiers:\n    #1: 4.com.v.editor.helper\n\n #2:\n                 Name: Editor Helper\n                 Type: login item (0x4)\n          Disposition: [enabled, allowed, notified] (0xb)\n           Identifier: 4.com.v.editor.helper\n                  URL: Contents/Library/LoginItems/Helper.app\n    Parent Identifier: 2.com.v.editor\n\n #3:\n                 Name: up\n                 Type: legacy agent (0x10008)\n          Disposition: [enabled, allowed, notified] (0xb)\n           Identifier: 8.com.v.up\n                  URL: /Users/501/Library/LaunchAgents/com.v.up.plist\n";

    #[test]
    fn macos_records_are_understood() {
        let r = parse_btm(DUMP, "/Users/alice");
        assert_eq!(r.len(), 4);
        assert_eq!((r[0].uid, r[0].kind, r[0].enabled, r[0].allowed), (-2, 0x10010, true, false));
        assert_eq!((r[1].identifier.as_str(), r[1].url.as_str(), r[1].enabled), ("com.v.editor", "/Applications/Editor.app", false));
        assert_eq!((r[2].parent.as_str(), r[2].kind, r[2].allowed), ("com.v.editor", 4, true));
        assert_eq!(r[3].url, "/Users/alice/Library/LaunchAgents/com.v.up.plist");
        assert!(parse_btm("nonsense\n#: \n", "/").is_empty());
    }

    #[test]
    fn launchd_answers_are_understood() {
        let off = parse_disabled("\tdisabled services = {\n\t\t\"a.b\" => enabled\n\t\t\"c.d\" => disabled\n\t\t\"e.f\" => true\n\t}\n");
        assert_eq!(off, ["c.d".to_string(), "e.f".to_string()].into());
        let on = parse_running("PID\tStatus\tLabel\n-\t0\tcom.a\n341\t0\tcom.b\n\t 0 - \tcom.c\n");
        assert_eq!(on, ["com.b".to_string()].into());
    }

    #[test]
    fn cron_lines_are_switched_and_removed_one_at_a_time() {
        let text = "# mine\nPATH=/bin\n0 3 * * * /x/backup.sh --all\n@daily  /x/other\n0 3 * * * /x/backup.sh --all\n";
        let items = cron_items(text);
        assert_eq!(items.len(), 3);
        assert_eq!((items[0].name.as_str(), items[0].program.as_str()), ("backup.sh", "/x/backup.sh --all"));
        assert_eq!(items[1].when, "Cron schedule @daily");
        let job = items[0].id.strip_prefix("cron:").unwrap();
        let off = changed_cron(text, job, Some(false)).unwrap();
        assert_eq!(off.lines().nth(2).unwrap(), "#devdisk-off# 0 3 * * * /x/backup.sh --all");
        assert!(!cron_items(&off)[0].on && cron_items(&off).len() == 3);
        assert_eq!(changed_cron(&off, job, Some(true)).unwrap(), text);
        assert_eq!(changed_cron(text, job, None).unwrap().lines().count(), 4);
        assert!(changed_cron(text, "PATH", None).is_none() && changed_cron(text, "", None).is_none());
    }

    #[test]
    fn only_files_directly_in_the_launch_folders_can_be_changed() {
        let home = home().unwrap();
        for bad in ["/Library/LaunchDaemons/com.apple.x.plist", "/Library/LaunchDaemons/../Preferences/a.plist", "/System/Library/LaunchDaemons/a.plist",
                    "/Library/LaunchDaemons", "/etc/hosts", "/Library/LaunchDaemons/sub/a.plist", "relative.plist"] {
            assert!(check_launch_file(Path::new(bad), &home).is_err(), "{bad}");
        }
        for bad in ["login:x", "part:y", "ext:z", "", "/Library/LaunchDaemons/x.plist"] {
            assert!(switch(bad, false).is_err(), "{bad}");
        }
        for bad in ["", "a b", "x/y", "com.apple.dock", "a\nb"] {
            assert!(check_label(bad).is_err(), "{bad:?}");
        }
        assert!(helper_main(&crate::uninstall::remove::to_hex("{}")).is_err());
    }

    #[test]
    fn a_saved_job_can_be_edited_with_what_was_typed() {
        let dir = std::env::temp_dir().join(format!("devdisk-job-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let label = format!("{OURS}test");
        let file = dir.join(format!("{label}.plist"));
        let mut job = Job { id: None, name: "Say it".into(), command: "echo 'a b' && date".into(), every_minutes: 1440, at_login: true };
        job_plist(&job, &label).unwrap().to_file_xml(&file).unwrap();
        let item = launch_item(&file, false, false, &HashSet::new(), &HashSet::new(), &[]).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        job.id = Some(item.id.clone());
        assert_eq!(item.program, job.command);
        assert_eq!(item.job, Some(job));
        assert!(item.problem.is_none());
    }

    #[test]
    fn jobs_need_a_name_a_command_and_a_time() {
        let job = |name: &str, command: &str, every, at_login| Job { id: None, name: name.into(), command: command.into(), every_minutes: every, at_login };
        for bad in [job("", "ls", 1, true), job("a", " ", 1, true), job("a", "ls", 0, false), job("a", "ls", u32::MAX, true)] {
            assert!(job_plist(&bad, "l").is_err());
        }
        let v = job_plist(&job("Say hi", "echo \"hi\" && ls", 30, false), "l").unwrap();
        let d = v.as_dictionary().unwrap();
        assert_eq!(d["ProgramArguments"].as_array().unwrap()[2].as_string(), Some("echo \"hi\" && ls"));
        assert_eq!(d["StartInterval"].as_unsigned_integer(), Some(1800));
    }

    /// Read-only, on this Mac.
    #[test]
    fn this_macs_items_are_listed_without_apples_own() {
        // never with `ask`: that would put a password prompt on the screen
        let l = list(false).unwrap();
        assert!(l.items.iter().all(|i| !i.name.is_empty() && !is_apples(&i.name) && !i.path.starts_with("/System")));
        if std::env::var("DEVDISK_SHOW").is_ok() {
            for i in &l.items {
                println!("{} {:<9} {:<34} {:<26} {:<30} sw={} rm={} adm={} {:?}", if i.on { "ON " } else { "off" }, i.kind, i.name, i.maker, i.when, i.can_switch, i.can_remove, i.needs_admin, i.problem);
            }
        }
    }
}
