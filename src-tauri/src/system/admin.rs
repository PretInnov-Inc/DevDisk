/// Administrator-level cleaning: things that belong to macOS itself and that
/// only root may remove.
///
/// Safety model — the rest of DevDisk depends on it:
///   * There is a fixed list of tasks. Neither the UI nor the AI can name a
///     path or a command; they can only pick task ids from `TASKS`.
///   * What a task covers is worked out from fixed folders and strict file
///     name rules, both for the preview (as the user, no password) and again
///     by the root helper itself. Nothing is passed across except the ids.
///   * The root helper is this same program (`devdisk admin-run <id>…`),
///     started through macOS's own administrator prompt. DevDisk never sees
///     the password.
///   * Only regular files directly inside root-owned folders are touched;
///     links are never followed.

use crate::actions;
use crate::types::{Action, ActionType, ExecReport, ItemResult};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Serialize)]
pub struct AdminTask {
    pub id: String,
    pub name: String,
    pub desc: String,
    /// "clean" removes files for good · "repair" removes nothing
    pub kind: String,
    /// Set when what is removed cannot be made again.
    pub caution: Option<String>,
    pub items: Vec<AdminItem>,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminItem {
    pub path: String,
    /// 0 = macOS does not say (snapshots)
    pub size: u64,
}

struct Task {
    id: &'static str,
    name: &'static str,
    desc: &'static str,
    kind: &'static str,
    caution: Option<&'static str>,
}

const TASKS: &[Task] = &[
    Task {
        id: "system-logs",
        name: "Archived system logs",
        desc: "Rotated, compressed logs macOS keeps in /private/var/log. Current logs stay.",
        kind: "clean",
        caution: None,
    },
    Task {
        id: "crash-reports",
        name: "System crash reports",
        desc: "Reports older than a week about macOS and background services.",
        kind: "clean",
        caution: None,
    },
    Task {
        id: "core-dumps",
        name: "Core dumps",
        desc: "Memory images of crashed programs in /cores. Often several GB each.",
        kind: "clean",
        caution: None,
    },
    Task {
        id: "snapshots",
        name: "Local Time Machine snapshots",
        desc: "Restore points kept on the startup disk. macOS removes them itself when space runs low.",
        kind: "clean",
        caution: Some("You can no longer go back to these points in time, unless they are also on your backup drive."),
    },
    Task {
        id: "dns",
        name: "Reset the DNS cache",
        desc: "Fixes sites that stopped opening after a network or domain change.",
        kind: "repair",
        caution: None,
    },
    Task {
        id: "memory",
        name: "Purge the disk cache in memory",
        desc: "Frees memory macOS uses as a file cache. Files open slower for a moment.",
        kind: "repair",
        caution: None,
    },
];

const WEEK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

fn task(id: &str) -> Option<&'static Task> {
    TASKS.iter().find(|t| t.id == id)
}

// ── What a task covers ────────────────────────────────────────────────────────

/// `system.log.3.gz`, `wifi.log.10.bz2`: closed, compressed, numbered.
fn is_archived_log(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".gz").or_else(|| name.strip_suffix(".bz2")) else { return false };
    let Some((base, number)) = stem.rsplit_once('.') else { return false };
    !base.is_empty() && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())
}

fn is_crash_report(name: &str) -> bool {
    [".ips", ".diag", ".crash", ".panic", ".spin", ".hang", ".core_analytics"].iter().any(|e| name.ends_with(e))
}

fn is_core_dump(name: &str) -> bool {
    name.strip_prefix("core.").map(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).unwrap_or(false)
}

/// Regular files directly in `dir` that `wanted` accepts and that have been
/// left alone for at least `min_age`.
fn files_in(dir: &Path, wanted: fn(&str) -> bool, min_age: Duration, now: SystemTime) -> Vec<AdminItem> {
    // the folder itself must be a real folder, not a link to somewhere else
    if !std::fs::symlink_metadata(dir).map(|m| m.is_dir()).unwrap_or(false) {
        return vec![];
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<AdminItem> = rd
        .flatten()
        .filter(|e| wanted(&e.file_name().to_string_lossy()))
        .filter_map(|e| {
            let m = std::fs::symlink_metadata(e.path()).ok()?;
            let age = now.duration_since(m.modified().ok()?).ok()?;
            (m.is_file() && age >= min_age).then(|| AdminItem {
                path: e.path().to_string_lossy().to_string(),
                size: crate::inventory::utils::allocated_size(&m),
            })
        })
        .collect();
    out.sort_by(|a, b| b.size.cmp(&a.size).then(a.path.cmp(&b.path)));
    out
}

const SNAPSHOT_PREFIX: &str = "com.apple.TimeMachine.";

/// `com.apple.TimeMachine.2026-01-26-182410.local` → `2026-01-26-182410`
fn snapshot_date(line: &str) -> Option<&str> {
    let date = line.trim().strip_prefix(SNAPSHOT_PREFIX)?.strip_suffix(".local")?;
    (date.len() == 17 && date.chars().all(|c| c.is_ascii_digit() || c == '-')).then_some(date)
}

fn items_of(id: &str) -> Vec<AdminItem> {
    let now = SystemTime::now();
    match id {
        "system-logs" => files_in(Path::new("/private/var/log"), is_archived_log, Duration::ZERO, now),
        "crash-reports" => files_in(Path::new("/Library/Logs/DiagnosticReports"), is_crash_report, WEEK, now),
        "core-dumps" => files_in(Path::new("/cores"), is_core_dump, Duration::from_secs(60 * 60), now),
        "snapshots" => {
            let mut cmd = Command::new("/usr/bin/tmutil");
            cmd.args(["listlocalsnapshots", "/"]);
            crate::proc::run_with_timeout(cmd, Duration::from_secs(20))
                .map(|o| o.stdout)
                .unwrap_or_default()
                .lines()
                .filter(|l| snapshot_date(l).is_some())
                .map(|l| AdminItem { path: l.trim().to_string(), size: 0 })
                .collect()
        }
        _ => vec![],
    }
}

/// Everything an administrator could do here, with what it would affect.
/// Needs no password and changes nothing.
pub fn list() -> Vec<AdminTask> {
    TASKS
        .iter()
        .map(|t| {
            let items = items_of(t.id);
            AdminTask {
                id: t.id.into(),
                name: t.name.into(),
                desc: t.desc.into(),
                kind: t.kind.into(),
                caution: t.caution.map(str::to_string),
                size: items.iter().map(|i| i.size).sum(),
                items,
            }
        })
        .collect()
}

// ── Running (unprivileged side) ───────────────────────────────────────────────

fn known(ids: &[String]) -> Result<Vec<&'static Task>> {
    let mut out: Vec<&'static Task> = Vec::new();
    for id in ids {
        let t = task(id).with_context(|| format!("unknown administrator task: {id}"))?;
        if !out.iter().any(|x| x.id == t.id) {
            out.push(t);
        }
    }
    if out.is_empty() {
        bail!("no administrator task selected");
    }
    Ok(out)
}

fn result(path: &str, status: &str, message: &str, size: u64) -> ItemResult {
    ItemResult { id: path.into(), path: path.into(), status: status.into(), message: message.into(), size, trash: None }
}

/// Preview (`dry_run`) or run tasks. A live run shows macOS's own password
/// prompt once for all of them.
pub fn run(ids: &[String], dry_run: bool) -> Result<ExecReport> {
    let tasks = known(ids)?;
    if dry_run {
        let mut results = Vec::new();
        for t in &tasks {
            if t.kind == "repair" {
                results.push(result(t.name, "would_run", t.desc, 0));
            }
            for i in items_of(t.id) {
                results.push(result(&i.path, "would_delete", "would be deleted for good", i.size));
            }
        }
        return Ok(actions::build_report(true, results));
    }

    let args: Vec<&str> = std::iter::once("admin-run").chain(tasks.iter().map(|t| t.id)).collect();
    let started = chrono::Local::now();
    let out = super::smc_fan::run_self_as_admin(
        &args,
        "DevDisk needs administrator access to clean the system files you selected.",
    )?;
    let results: Vec<ItemResult> =
        serde_json::from_str(out.trim()).context("the administrator helper returned an unreadable report")?;
    let mut report = actions::build_report(false, results);
    actions::log_session("system clean (administrator)", started, &mut report);
    Ok(report)
}

// ── Running (root side) ───────────────────────────────────────────────────────

/// Entry point of `devdisk admin-run <id>…`. Runs as root, trusts nothing but
/// the ids, and prints one JSON report.
pub fn helper_main(ids: &[String]) -> Result<String> {
    let mut results = Vec::new();
    for t in known(ids)? {
        match t.id {
            "dns" => {
                let ok = quiet("/usr/bin/dscacheutil", &["-flushcache"]).is_ok()
                    && quiet("/usr/bin/killall", &["-HUP", "mDNSResponder"]).is_ok();
                results.push(outcome(t.name, ok));
            }
            "memory" => results.push(outcome(t.name, quiet("/usr/sbin/purge", &[]).is_ok())),
            "snapshots" => {
                for i in items_of(t.id) {
                    let done = match snapshot_date(&i.path) {
                        Some(date) => quiet("/usr/bin/tmutil", &["deletelocalsnapshots", date]),
                        None => continue,
                    };
                    results.push(match done {
                        Ok(()) => result(&i.path, "deleted", "snapshot removed", 0),
                        Err(e) => result(&i.path, "failed", &e.to_string(), 0),
                    });
                }
            }
            _ => {
                for i in items_of(t.id) {
                    // remove_file never follows a link
                    results.push(match std::fs::remove_file(PathBuf::from(&i.path)) {
                        Ok(()) => result(&i.path, "deleted", "deleted", i.size),
                        Err(e) => result(&i.path, "failed", &e.to_string(), i.size),
                    });
                }
            }
        }
    }
    Ok(serde_json::to_string(&results)?)
}

fn outcome(name: &str, ok: bool) -> ItemResult {
    if ok { result(name, "done", "done", 0) } else { result(name, "failed", "macOS reported an error", 0) }
}

fn quiet(bin: &str, args: &[&str]) -> Result<()> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    let out = crate::proc::run_with_timeout(cmd, Duration::from_secs(120))?;
    if !out.success() {
        bail!("{}", out.combined().trim().chars().take(200).collect::<String>());
    }
    Ok(())
}

/// Record a tool's own clean command in the cleanup history.
pub fn log_tool_clean(name: &str, path: &str, freed: u64, started: chrono::DateTime<chrono::Local>) {
    let action = Action { id: path.into(), path: path.into(), action_type: ActionType::Clean, size: freed };
    let mut report =
        actions::build_report(false, vec![result(&action.path, "deleted", "cleaned by the tool itself", freed)]);
    actions::log_session(name, started, &mut report);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_closed_logs_reports_and_dumps_match() {
        for n in ["system.log.3.gz", "wifi.log.10.bz2"] {
            assert!(is_archived_log(n), "{n}");
        }
        for n in ["system.log", "install.log", "wifi.log.gz", "keybagd.log.0", ".gz", "a.b.gz", "x.log.1.gz.sh"] {
            assert!(!is_archived_log(n), "{n}");
        }
        assert!(is_core_dump("core.123") && !is_core_dump("core.") && !is_core_dump("core.x") && !is_core_dump("notes"));
        assert!(is_crash_report("a.ips") && !is_crash_report("a.txt"));
        assert_eq!(snapshot_date("com.apple.TimeMachine.2026-01-26-182410.local"), Some("2026-01-26-182410"));
        assert_eq!(snapshot_date("com.apple.TimeMachine.; rm -rf /xxxx.local"), None);
        assert_eq!(snapshot_date("Snapshot dates for disk /:"), None);
    }

    #[test]
    fn links_folders_and_recent_files_are_not_listed() {
        let dir = std::env::temp_dir().join(format!("devdisk-admin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("x.log.2.gz")).unwrap();
        std::fs::write(dir.join("x.log.1.gz"), vec![1u8; 9000]).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", dir.join("x.log.3.gz")).unwrap();
        let now = SystemTime::now();
        let names = |age| files_in(&dir, is_archived_log, age, now + Duration::from_secs(5)).len();
        assert_eq!(names(Duration::ZERO), 1);
        assert_eq!(names(WEEK), 0);
        std::os::unix::fs::symlink(&dir, dir.join("link")).unwrap();
        assert!(files_in(&dir.join("link"), is_archived_log, Duration::ZERO, now).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_tasks_are_refused_before_anything_runs() {
        for bad in ["", "rm", "system-logs; rm -rf /", "../x"] {
            assert!(run(&[bad.to_string()], false).is_err(), "{bad}");
            assert!(helper_main(&["system-logs-x".to_string(), bad.to_string()]).is_err());
        }
        assert!(run(&[], false).is_err());
        assert!(known(&["dns".into(), "dns".into()]).unwrap().len() == 1);
    }

    #[test]
    fn a_preview_needs_no_password_and_reports_only_intentions() {
        let ids: Vec<String> = TASKS.iter().map(|t| t.id.to_string()).collect();
        let r = run(&ids, true).unwrap();
        assert!(r.dry_run && r.results.iter().all(|x| x.status.starts_with("would_")));
    }
}
