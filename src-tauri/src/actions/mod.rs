/// Destructive operations — the only module allowed to remove anything.
///
///   clean       — move selected paths to the macOS Trash. Every path passes
///                 `guard` first. Where each item landed is recorded, so
///                 History can put it back.
///   duplicates  — like clean, but each copy is re-verified byte-for-byte
///                 against a surviving copy immediately before it is moved.
///   uninstall   — the single moves; which ones is decided in `crate::uninstall`.
///
/// Rules this module enforces regardless of what the UI or the AI asked for:
///   * nothing is moved without passing the guard
///   * an item counts as "trashed" only if the system said so AND it is
///     verifiably no longer at its location
///   * reports and the restore log describe what happened, not what was asked

pub mod guard;
pub mod restore_log;

use crate::types::{Action, ActionType, DupRemoval, ExecReport, ItemResult};
use anyhow::Result;
use guard::Refusal;
use std::collections::HashSet;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Serialises every destructive operation — two overlapping runs could
/// otherwise race on the same paths.
static EXEC_LOCK: Mutex<()> = Mutex::new(());

// ── Identity ──────────────────────────────────────────────────────────────────

/// (device, inode) — names what an item IS, independent of how its path is
/// spelled, and survives the question "is the thing I trashed still here?"
/// even when an app instantly recreates a folder of the same name.
type Identity = (u64, u64);

fn identity(path: &Path) -> Option<Identity> {
    std::fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

fn is_gone(path: &Path, before: Identity) -> bool {
    identity(path) != Some(before)
}

// ── Trasher ───────────────────────────────────────────────────────────────────

/// The act of moving things to the Trash, abstracted so the safety logic can
/// be tested with a fake that never touches the real Trash.
pub trait Trasher: Send + Sync {
    /// One result per input path, in order: where it is in the Trash now, if
    /// that is known.
    fn trash_all(&self, paths: &[PathBuf]) -> Vec<Result<Landed, String>>;
}

pub type Landed = Option<PathBuf>;

/// The real thing. It asks macOS directly, not Finder: Finder needs its own
/// permission and can leave a request hanging behind a dialog.
pub struct SystemTrasher;

impl Trasher for SystemTrasher {
    fn trash_all(&self, paths: &[PathBuf]) -> Vec<Result<Landed, String>> {
        paths.iter().map(|p| trash_in_time(p).map(Some)).collect()
    }
}

const TRASH_TIME: std::time::Duration = std::time::Duration::from_secs(90);

/// Move one item to the Trash, but never wait for it forever.
fn trash_in_time(path: &Path) -> Result<PathBuf, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let item = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(crate::native::trash(&item));
    });
    rx.recv_timeout(TRASH_TIME)
        .map_err(|_| "macOS did not answer in time".to_string())?
        .map_err(|e| friendly_trash_error(&e))
}

fn friendly_trash_error(err: &str) -> String {
    let lower = err.to_lowercase();
    if lower.contains("-10010") || lower.contains("-1407") || lower.contains("permission")
        || lower.contains("not permitted") || lower.contains("-5000")
    {
        "macOS denied permission (owned by the system or another user, or Full Disk Access is missing)".into()
    } else if lower.contains("in use") || lower.contains("-47") {
        "the item is in use by a running app".into()
    } else {
        // keep it short — the raw AppleScript error is long and noisy
        let first = err.lines().next().unwrap_or(err);
        first.chars().take(220).collect()
    }
}

// ── Clean ─────────────────────────────────────────────────────────────────────

fn item(a: &Action, status: &str, message: impl Into<String>) -> ItemResult {
    ItemResult {
        id: a.id.clone(),
        path: a.path.clone(),
        status: status.to_string(),
        message: message.into(),
        size: a.size,
        trash: None,
    }
}

/// Core of every trash operation. Pure with respect to its inputs: the guard
/// decides with `home`, the moving is done by `trasher`. Does not log.
pub fn run_clean(actions: &[Action], dry_run: bool, trasher: &dyn Trasher, home: &Path) -> ExecReport {
    let n = actions.len();
    let mut results: Vec<Option<ItemResult>> = vec![None; n];
    let mut resolved: Vec<Option<(PathBuf, Identity)>> = vec![None; n];

    // 1. Guard every path.
    for (i, a) in actions.iter().enumerate() {
        match guard::resolve_for_trash_with_home(&a.path, home) {
            Ok(p) => match identity(&p) {
                Some(id) => resolved[i] = Some((p, id)),
                None => results[i] = Some(item(a, "missing", Refusal::Missing.message())),
            },
            Err(Refusal::Blocked(why)) => results[i] = Some(item(a, "blocked", why)),
            Err(Refusal::Missing) => results[i] = Some(item(a, "missing", Refusal::Missing.message())),
        }
    }

    // 2. Drop selections that are the same item twice, or that sit inside
    //    another selected folder (the parent takes them along).
    let nest_key = |p: &Path| format!("{}/", p.to_string_lossy().to_lowercase());
    let keys: Vec<Option<String>> = resolved.iter().map(|r| r.as_ref().map(|(p, _)| nest_key(p))).collect();
    for i in 0..n {
        let Some((_, id_i)) = &resolved[i] else { continue };
        let key_i = keys[i].as_ref().unwrap();
        let mut covered: Option<&'static str> = None;
        for j in 0..n {
            if i == j {
                continue;
            }
            let Some((_, id_j)) = &resolved[j] else { continue };
            let key_j = keys[j].as_ref().unwrap();
            if id_i == id_j {
                if j < i {
                    covered = Some("selected more than once");
                    break;
                }
            } else if key_i.starts_with(key_j.as_str()) {
                covered = Some("inside another selected folder — removed with it");
                break;
            }
        }
        if let Some(why) = covered {
            results[i] = Some(item(&actions[i], "covered", why));
        }
    }
    for i in 0..n {
        if results[i].is_some() {
            resolved[i] = None;
        }
    }

    // 3. Preview or do it.
    let todo: Vec<usize> = (0..n).filter(|i| resolved[*i].is_some()).collect();
    if dry_run {
        for &i in &todo {
            results[i] = Some(item(&actions[i], "would_trash", "would be moved to the Trash"));
        }
    } else if !todo.is_empty() {
        let paths: Vec<PathBuf> = todo.iter().map(|&i| resolved[i].as_ref().unwrap().0.clone()).collect();
        let mut outcomes = trasher.trash_all(&paths);
        outcomes.resize(paths.len(), Err("no result reported".to_string()));
        for (&i, outcome) in todo.iter().zip(outcomes) {
            let (path, id) = resolved[i].as_ref().unwrap();
            let gone = is_gone(path, *id);
            results[i] = Some(match (outcome, gone) {
                (Ok(at), true) => ItemResult {
                    trash: at.map(|p| p.to_string_lossy().into()),
                    ..item(&actions[i], "trashed", "moved to the Trash")
                },
                (Ok(_), false) => item(
                    &actions[i],
                    "failed",
                    "the system reported success but the item is still in place",
                ),
                (Err(e), true) => item(
                    &actions[i],
                    "failed",
                    format!("the item disappeared but the move reported an error — check the Trash ({e})"),
                ),
                (Err(e), false) => item(&actions[i], "failed", e),
            });
        }
    }

    build_report(dry_run, results.into_iter().map(|r| r.expect("every item has a result")).collect())
}

pub fn build_report(dry_run: bool, results: Vec<ItemResult>) -> ExecReport {
    let mut report = ExecReport { dry_run, actions_attempted: results.len(), ..Default::default() };
    let mut lines = Vec::with_capacity(results.len());
    for r in &results {
        match r.status.as_str() {
            "trashed" | "would_trash" => {
                report.trashed += 1;
                report.freed_bytes += r.size;
            }
            "deleted" | "would_delete" => {
                report.removed += 1;
                report.freed_bytes += r.size;
            }
            "missing" | "covered" | "done" | "would_run" => report.skipped += 1,
            "blocked" => {
                report.blocked += 1;
                report.failed += 1;
            }
            _ => report.failed += 1,
        }
        lines.push(format!("{}: {} — {}", r.status, r.path, r.message));
    }
    report.mole_output = lines.join("\n");
    report.results = results;
    report
}

/// `run_clean`, but leaving alone what a running program has open. Taking a
/// file away from a live process can crash it, and frees nothing until the
/// process ends anyway. The scan may be old, so this is asked again here.
pub fn run_clean_unless_busy(
    actions: &[Action],
    dry_run: bool,
    trasher: &dyn Trasher,
    home: &Path,
    busy: &crate::inventory::in_use::InUse,
) -> ExecReport {
    let held: Vec<Option<String>> = actions
        .iter()
        .map(|a| {
            // processes report real paths; the request may go through a link
            let real = Path::new(&a.path).canonicalize().unwrap_or_else(|_| a.path.clone().into());
            busy.holder(&real).map(|p| format!("{p} is using it right now — quit it first"))
        })
        .collect();
    let free: Vec<Action> =
        actions.iter().zip(&held).filter(|(_, h)| h.is_none()).map(|(a, _)| a.clone()).collect();
    let inner = run_clean(&free, dry_run, trasher, home);
    let warnings = inner.warnings;
    let mut done = inner.results.into_iter();
    let results = actions
        .iter()
        .zip(held)
        .map(|(a, h)| match h {
            Some(why) => item(a, "blocked", why),
            None => done.next().unwrap_or_else(|| item(a, "failed", "no result")),
        })
        .collect();
    let mut report = build_report(dry_run, results);
    report.warnings = warnings;
    report
}

/// Clean with the real Trash, under the global lock, and record it.
pub fn clean_and_log(command: &str, actions: &[Action], dry_run: bool) -> ExecReport {
    let _lock = EXEC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clean_and_log_locked(command, actions, dry_run)
}

fn clean_and_log_locked(command: &str, actions: &[Action], dry_run: bool) -> ExecReport {
    let started = chrono::Local::now();
    let mut report = match guard::canonical_home() {
        Some(home) => {
            let busy = crate::inventory::in_use::look();
            run_clean_unless_busy(actions, dry_run, &SystemTrasher, &home, &busy)
        }
        None => build_report(
            dry_run,
            actions
                .iter()
                .map(|a| item(a, "blocked", "cannot determine the home folder — refusing"))
                .collect(),
        ),
    };
    log_session(command, started, &mut report);
    report
}

pub fn log_session(command: &str, started: chrono::DateTime<chrono::Local>, report: &mut ExecReport) {
    if let Err(e) = restore_log::append_session(command, started, report) {
        report
            .warnings
            .push(format!("The cleanup history could not be saved: {e}"));
    }
}

// ── Duplicates ────────────────────────────────────────────────────────────────

/// True only if both are regular files with byte-for-byte identical content.
pub fn files_identical(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) else {
        return false;
    };
    if !ma.is_file() || !mb.is_file() || ma.len() != mb.len() {
        return false;
    }
    let (Ok(mut fa), Ok(mut fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let mut ba = vec![0u8; 1 << 20];
    let mut bb = vec![0u8; 1 << 20];
    loop {
        let Ok(na) = read_full(&mut fa, &mut ba) else { return false };
        let Ok(nb) = read_full(&mut fb, &mut bb) else { return false };
        if na != nb || ba[..na] != bb[..nb] {
            return false;
        }
        if na == 0 {
            return true;
        }
    }
}

/// Fill `buf` as far as possible (a short read is not end-of-file).
fn read_full(f: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match f.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Remove duplicate copies. A scan result is only a claim about the past, so
/// nothing is taken on trust: for each group a surviving copy must exist right
/// now, and each copy to remove must be a different file with identical bytes.
pub fn run_dup_removal(groups: &[DupRemoval], dry_run: bool, trasher: &dyn Trasher, home: &Path) -> ExecReport {
    // Every file slated for removal anywhere in this request.
    let all_removals: HashSet<Identity> = groups
        .iter()
        .flat_map(|g| g.remove.iter())
        .filter_map(|p| identity(Path::new(p)))
        .collect();

    let mut slots: Vec<Option<ItemResult>> = Vec::new();
    let mut verified: Vec<(usize, Action)> = Vec::new();
    let mut keepers: Vec<PathBuf> = Vec::new();

    for g in groups {
        // The copy that stays: a real regular file that is not itself being removed.
        let keeper = g.keep.iter().map(PathBuf::from).find(|k| {
            let is_file = std::fs::symlink_metadata(k).map(|m| m.is_file()).unwrap_or(false);
            is_file && identity(k).map(|id| !all_removals.contains(&id)).unwrap_or(false)
        });

        for r in &g.remove {
            let action = Action { id: r.clone(), path: r.clone(), action_type: ActionType::Clean, size: 0 };
            let rp = Path::new(r);
            let refuse = |why: &str| Some(item(&action, "blocked", why));

            let slot = match (&keeper, std::fs::symlink_metadata(rp)) {
                (None, _) => refuse("no other copy of this file would remain — nothing was removed; rescan"),
                (_, Err(_)) => Some(item(&action, "missing", Refusal::Missing.message())),
                (Some(_), Ok(m)) if !m.is_file() => refuse("not a regular file any more"),
                (Some(k), Ok(m)) => {
                    // The scanner's own lock (inside a package, cloud-synced…)
                    // is re-derived here: the request is not trusted to honour it.
                    let lock = crate::inventory::duplicates::classify(rp, home).locked;
                    if let Some(why) = lock {
                        refuse(&why)
                    } else if identity(k) == Some((m.dev(), m.ino())) {
                        refuse("this is the same file as the copy being kept (a hard link) — removing it frees nothing")
                    } else if !files_identical(k, rp) {
                        refuse("no longer identical to the copy being kept — it changed since the scan")
                    } else {
                        let size = m.len();
                        verified.push((slots.len(), Action { size, ..action.clone() }));
                        None
                    }
                }
            };
            slots.push(slot);
        }
        if let Some(k) = keeper {
            keepers.push(k);
        }
    }

    let actions: Vec<Action> = verified.iter().map(|(_, a)| a.clone()).collect();
    let cleaned = run_clean(&actions, dry_run, trasher, home);
    for ((slot, _), result) in verified.iter().zip(cleaned.results) {
        slots[*slot] = Some(result);
    }

    let mut report = build_report(dry_run, slots.into_iter().map(|s| s.expect("slot filled")).collect());
    if !dry_run {
        for k in keepers {
            if std::fs::symlink_metadata(&k).is_err() {
                report.warnings.push(format!(
                    "The copy that was meant to stay is no longer there: {} — check the Trash and use Put Back.",
                    k.display()
                ));
            }
        }
    }
    report
}

/// Duplicate removal with the real Trash, under the lock, recorded.
pub fn remove_duplicates(groups: Vec<DupRemoval>, dry_run: bool) -> Result<ExecReport> {
    let _lock = EXEC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let started = chrono::Local::now();
    let home = guard::canonical_home().ok_or_else(|| anyhow::anyhow!("cannot determine the home folder"))?;
    let mut report = run_dup_removal(&groups, dry_run, &SystemTrasher, &home);
    log_session("duplicates", started, &mut report);
    Ok(report)
}

// ── App identifiers ───────────────────────────────────────────────────────────

/// True if a file or folder is NAMED after exactly this bundle id:
/// `com.vendor.app`, or `com.vendor.app.<suffix>` (.plist, .savedState, …).
/// `com.vendor.app2` and `com.vendor.application` are different apps.
pub fn named_after_bundle(file_name: &str, bundle_id: &str) -> bool {
    let name = file_name.to_lowercase();
    let id = bundle_id.to_lowercase();
    name == id || name.strip_prefix(&id).map(|rest| rest.starts_with('.')).unwrap_or(false)
}

// ── Parts of an uninstall ─────────────────────────────────────────────────────

/// Held for the length of any operation that removes something.
pub fn lock() -> std::sync::MutexGuard<'static, ()> {
    EXEC_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// One file or folder of an app being uninstalled.
pub fn trash_app_item(path: &Path, home: &Path) -> Result<PathBuf, String> {
    if let Some(why) = guard::deny_app_item(path, home) {
        return Err(why);
    }
    // judge where it really is, too
    let parent = path.parent().and_then(|p| p.canonicalize().ok()).ok_or("no longer there")?;
    let real = parent.join(path.file_name().ok_or("no name")?);
    if let Some(why) = guard::deny_app_item(&real, home) {
        return Err(why);
    }
    if guard::is_mount_point(&real) {
        return Err("this is a mounted volume, not a folder".into());
    }
    trash_and_check(&real)
}

/// The app itself.
pub fn trash_app_bundle(path: &Path, home: &Path) -> Result<PathBuf, String> {
    if let Some(why) = guard::deny_app_bundle(path, home) {
        return Err(why);
    }
    let direct = trash_and_check(path);
    let Err(why) = &direct else { return direct };
    // macOS guards apps against changes by other apps, except Finder
    if !why.starts_with("macOS denied") {
        return direct;
    }
    trash_through_finder(path).map_err(|e| {
        format!("macOS protects apps from being changed by other apps. Allow DevDisk under Privacy & Security → App Management, then try again. ({e})")
    })
}

/// Ask Finder to do it. It may show its own password window, hence the time.
fn trash_through_finder(path: &Path) -> Result<PathBuf, String> {
    let before = identity(path).ok_or("no longer there")?;
    let mut cmd = std::process::Command::new("/usr/bin/osascript");
    // the path is an argument, never part of the script
    cmd.args(["-e", "on run argv", "-e", "tell application \"Finder\" to set gone to delete (POSIX file (item 1 of argv) as alias)",
              "-e", "return POSIX path of (gone as alias)", "-e", "end run"]).arg(path);
    let out = crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(120)).map_err(|e| e.to_string())?;
    if !is_gone(path, before) {
        return Err(if out.timed_out { "Finder did not answer in time".into() } else { friendly_trash_error(out.stderr.trim()) });
    }
    Ok(PathBuf::from(out.stdout.trim().trim_end_matches('/')))
}

/// Something the administrator helper moved aside for us.
pub fn trash_handed_over(path: &Path) -> Result<PathBuf, String> {
    let ours = path.starts_with("/Library/Application Support/DevDisk/Removed")
        && !path.components().any(|c| matches!(c, std::path::Component::ParentDir));
    if !ours {
        return Err("unexpected location".into());
    }
    let landed = trash_and_check(path)?;
    if let Some(slot) = path.parent() {
        let _ = std::fs::remove_dir(slot);
    }
    Ok(landed)
}

/// Move to the Trash and make sure it really left.
fn trash_and_check(path: &Path) -> Result<PathBuf, String> {
    let before = identity(path).ok_or("no longer there")?;
    let landed = trash_in_time(path)?;
    if !is_gone(path, before) {
        return Err("macOS reported success but the item is still there".into());
    }
    Ok(landed)
}

pub fn result(path: &str, status: &str, message: &str, size: u64) -> ItemResult {
    ItemResult { id: path.into(), path: path.into(), status: status.into(), message: message.into(), size, trash: None }
}

pub fn trashed(path: &str, size: u64, at: PathBuf) -> ItemResult {
    ItemResult { trash: Some(at.to_string_lossy().into()), ..result(path, "trashed", "moved to the Trash", size) }
}

/// Prove on THIS installation that the Trash path works and the guard holds:
/// moves one throwaway file DevDisk creates itself to the Trash and asks, in
/// the same request, for ~/Documents — which must be refused. Nothing is
/// written to the history. Returns (passed, human-readable report).
///
/// Run with `DevDisk.app/Contents/MacOS/devdisk selftest <report-file>`; it is
/// how a signed / notarized build is checked for the Finder permission.
pub fn trash_selftest() -> (bool, String) {
    let Some(home) = guard::canonical_home() else {
        return (false, "cannot determine the home folder".into());
    };
    let name = format!("devdisk-selftest-{}.txt", std::process::id());
    let dir = home.join("Library/Caches/com.guptaji.devdisk.selftest");
    let file = dir.join(&name);
    if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, b"DevDisk self-test - safe to delete")).is_err() {
        return (false, format!("could not create the test file {}", file.display()));
    }
    let protected = home.join("Documents");
    let mk = |p: &Path, size: u64| Action {
        id: p.to_string_lossy().to_string(),
        path: p.to_string_lossy().to_string(),
        action_type: ActionType::Clean,
        size,
    };
    let _lock = EXEC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let r = run_clean(&[mk(&file, 34), mk(&protected, 1)], false, &SystemTrasher, &home);
    let statuses: Vec<&str> = r.results.iter().map(|x| x.status.as_str()).collect();
    let in_trash = home.join(".Trash").join(&name);
    let passed = statuses == ["trashed", "blocked"] && !file.exists() && protected.exists();
    let mut report = format!(
        "DevDisk self-test: {}\n  test file      : {} → {}\n  ~/Documents    : {}\n  found in Trash : {}\n",
        if passed { "PASSED" } else { "FAILED" },
        file.display(),
        statuses.first().copied().unwrap_or("?"),
        statuses.get(1).copied().unwrap_or("?"),
        if in_trash.exists() { "yes" } else { "not visible (needs Full Disk Access to look) " },
    );
    for x in &r.results {
        if !x.message.is_empty() {
            report.push_str(&format!("  note: {} — {}\n", x.path, x.message));
        }
    }
    let _ = std::fs::remove_dir(&dir);
    (passed, report)
}

// ── Put Back ──────────────────────────────────────────────────────────────────

/// Put one item back where it was. `started_at` and `path` only select a
/// record in DevDisk's own history; both locations come from that record.
pub fn put_back(started_at: &str, path: &str) -> Result<(), String> {
    let _lock = lock();
    let from = restore_log::trash_location(started_at, path).ok_or("The history does not say where this item is in the Trash.")?;
    move_back(&from, Path::new(path))
}

fn move_back(from: &Path, to: &Path) -> Result<(), String> {
    let in_trash = from.components().any(|c| matches!(c.as_os_str().to_str(), Some(".Trash" | ".Trashes")))
        && !from.components().any(|c| matches!(c, std::path::Component::ParentDir));
    if !in_trash {
        return Err("This item is not in the Trash.".into());
    }
    if identity(to).is_some() {
        return Err("Something with this name is already there. It was not replaced.".into());
    }
    if let Err(e) = std::fs::symlink_metadata(from) {
        if e.kind() == std::io::ErrorKind::NotFound {
            return Err("It is no longer in the Trash.".into());
        }
    }
    let parent = to.parent().ok_or("unusable location")?;
    if std::fs::create_dir_all(parent).is_err() || crate::uninstall::owner::needs_admin(parent) {
        return Err("Its old place belongs to the system. The item is still in the Trash; installing the app again restores it.".into());
    }
    crate::native::move_item(from, to).map_err(|e| {
        format!("{e} If macOS blocked it, allow DevDisk under Privacy & Security → Full Disk Access, or use Put Back in Finder's Trash.")
    })
}

// ── Router ────────────────────────────────────────────────────────────────────

pub fn execute(actions: Vec<Action>, dry_run: bool) -> Result<ExecReport> {
    Ok(clean_and_log("clean", &actions, dry_run))
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    /// Scratch "home" under the temp dir; removed on drop.
    struct Scratch {
        root: PathBuf,
        home: PathBuf,
    }
    impl Scratch {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "devdisk-actions-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
            ));
            std::fs::create_dir_all(root.join("home")).unwrap();
            let root = root.canonicalize().unwrap();
            let home = root.join("home");
            Scratch { root, home }
        }
        fn file(&self, rel: &str, content: &[u8]) -> PathBuf {
            let p = self.home.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, content).unwrap();
            p
        }
        fn dir(&self, rel: &str) -> PathBuf {
            let p = self.home.join(rel);
            std::fs::create_dir_all(&p).unwrap();
            p
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Moves items into a private folder instead of the real Trash and
    /// records everything it was asked to move.
    struct FakeTrash {
        bin: PathBuf,
        calls: StdMutex<Vec<PathBuf>>,
    }
    impl FakeTrash {
        fn new(s: &Scratch) -> Self {
            let bin = s.root.join("fake-trash");
            std::fs::create_dir_all(&bin).unwrap();
            FakeTrash { bin, calls: StdMutex::new(Vec::new()) }
        }
        fn calls(&self) -> Vec<PathBuf> {
            self.calls.lock().unwrap().clone()
        }
    }
    impl Trasher for FakeTrash {
        fn trash_all(&self, paths: &[PathBuf]) -> Vec<Result<Landed, String>> {
            paths
                .iter()
                .map(|p| {
                    let mut calls = self.calls.lock().unwrap();
                    let dest = self.bin.join(format!("{}-{}", calls.len(), p.file_name().unwrap().to_string_lossy()));
                    calls.push(p.clone());
                    std::fs::rename(p, &dest).map(|_| Some(dest)).map_err(|e| e.to_string())
                })
                .collect()
        }
    }

    /// Claims success without doing anything.
    struct LyingTrash;
    impl Trasher for LyingTrash {
        fn trash_all(&self, paths: &[PathBuf]) -> Vec<Result<Landed, String>> {
            paths.iter().map(|_| Ok(None)).collect()
        }
    }

    /// Refuses everything.
    struct BrokenTrash;
    impl Trasher for BrokenTrash {
        fn trash_all(&self, paths: &[PathBuf]) -> Vec<Result<Landed, String>> {
            paths.iter().map(|_| Err("permission denied".to_string())).collect()
        }
    }

    /// Returns fewer results than it was given paths.
    struct ShortTrash;
    impl Trasher for ShortTrash {
        fn trash_all(&self, _paths: &[PathBuf]) -> Vec<Result<Landed, String>> {
            Vec::new()
        }
    }

    /// Must never be reached.
    struct ForbiddenTrash;
    impl Trasher for ForbiddenTrash {
        fn trash_all(&self, paths: &[PathBuf]) -> Vec<Result<Landed, String>> {
            panic!("the trasher was called for {paths:?}");
        }
    }

    fn act(p: &Path, size: u64) -> Action {
        let s = p.to_string_lossy().to_string();
        Action { id: s.clone(), path: s, action_type: ActionType::Clean, size }
    }
    fn statuses(r: &ExecReport) -> Vec<&str> {
        r.results.iter().map(|x| x.status.as_str()).collect()
    }

    /// What a running program holds open stays, whatever the scan said, and
    /// every request still gets its own answer in order.
    #[test]
    fn items_in_use_are_left_alone() {
        let s = Scratch::new("busy");
        let a = s.file("Downloads/a.zip", b"aaaa");
        let venv = s.dir("code/shop/venv");
        let b = s.file("Downloads/b.zip", b"bb");
        let held = venv.canonicalize().unwrap().join("lib/x.so");
        let busy = crate::inventory::in_use::InUse::fake(&[("python3", held.to_str().unwrap())], &[]);
        let t = FakeTrash::new(&s);
        let r = run_clean_unless_busy(&[act(&a, 4), act(&venv, 9), act(&b, 2)], false, &t, &s.home, &busy);
        assert_eq!(statuses(&r), vec!["trashed", "blocked", "trashed"]);
        assert!(r.results[1].message.contains("python3"));
        assert!(venv.exists());
        assert_eq!((r.freed_bytes, r.blocked), (6, 1));
    }

    #[test]
    fn allowed_items_are_moved_and_verified() {
        let s = Scratch::new("ok");
        let a = s.file("Downloads/a.zip", b"aaaa");
        let b = s.dir("Library/Caches/com.example");
        let t = FakeTrash::new(&s);
        let r = run_clean(&[act(&a, 4), act(&b, 100)], false, &t, &s.home);
        assert_eq!(statuses(&r), vec!["trashed", "trashed"]);
        assert_eq!((r.trashed, r.failed, r.skipped, r.freed_bytes), (2, 0, 0, 104));
        assert!(!a.exists() && !b.exists());
        assert_eq!(t.calls().len(), 2);
    }

    #[test]
    fn blocked_items_never_reach_the_trasher() {
        let s = Scratch::new("blocked");
        let docs = s.dir("Documents");
        let key = s.file(".ssh/id_ed25519", b"secret");
        let lib = s.dir("Library/Application Support");
        let ok = s.file("Downloads/ok.zip", b"x");
        let t = FakeTrash::new(&s);
        let r = run_clean(
            &[act(&docs, 1), act(&key, 1), act(&lib, 1), act(&s.home, 1), act(&ok, 7)],
            false,
            &t,
            &s.home,
        );
        assert_eq!(statuses(&r), vec!["blocked", "blocked", "blocked", "blocked", "trashed"]);
        assert_eq!(t.calls(), vec![ok.clone()], "only the allowed item may be passed on");
        assert!(docs.exists() && key.exists() && lib.exists() && s.home.exists());
        assert_eq!((r.trashed, r.failed, r.blocked, r.freed_bytes), (1, 4, 4, 7));
    }

    #[test]
    fn preview_touches_nothing() {
        let s = Scratch::new("dry");
        let a = s.file("Downloads/a.zip", b"aaaa");
        let docs = s.dir("Documents");
        let r = run_clean(&[act(&a, 4), act(&docs, 9)], true, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["would_trash", "blocked"]);
        assert!(r.dry_run && a.exists());
        // a preview must predict the same blocks as the real run
        assert_eq!(r.freed_bytes, 4);
    }

    #[test]
    fn a_lying_trasher_is_caught() {
        let s = Scratch::new("lying");
        let a = s.file("Downloads/a.zip", b"aaaa");
        let r = run_clean(&[act(&a, 4)], false, &LyingTrash, &s.home);
        assert_eq!(statuses(&r), vec!["failed"]);
        assert_eq!((r.trashed, r.freed_bytes), (0, 0));
        assert!(a.exists());
    }

    #[test]
    fn failures_are_failures_and_free_nothing() {
        let s = Scratch::new("broken");
        let a = s.file("Downloads/a.zip", b"aaaa");
        let r = run_clean(&[act(&a, 4)], false, &BrokenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["failed"]);
        assert_eq!(r.freed_bytes, 0);
        assert!(r.results[0].message.contains("permission denied"));
    }

    #[test]
    fn a_trasher_that_returns_too_few_results_is_not_trusted() {
        let s = Scratch::new("short");
        let a = s.file("Downloads/a.zip", b"aaaa");
        let r = run_clean(&[act(&a, 4)], false, &ShortTrash, &s.home);
        assert_eq!(statuses(&r), vec!["failed"]);
    }

    #[test]
    fn missing_items_are_skipped_not_counted() {
        let s = Scratch::new("missing");
        s.dir("Downloads");
        let gone = s.home.join("Downloads/gone.zip");
        let r = run_clean(&[act(&gone, 999)], false, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["missing"]);
        assert_eq!((r.skipped, r.trashed, r.freed_bytes), (1, 0, 0));
    }

    #[test]
    fn nested_and_repeated_selections_are_only_moved_once() {
        let s = Scratch::new("nested");
        let parent = s.dir("dev/proj/node_modules");
        let child = s.file("dev/proj/node_modules/pkg/index.js", b"x");
        let sibling = s.file("dev/proj/node_modules-backup/keep.js", b"x"); // shares a name prefix only
        let t = FakeTrash::new(&s);
        let r = run_clean(
            &[act(&child, 1), act(&parent, 50), act(&parent, 50), act(&sibling, 3)],
            false,
            &t,
            &s.home,
        );
        assert_eq!(statuses(&r), vec!["covered", "trashed", "covered", "trashed"]);
        assert_eq!(r.freed_bytes, 53, "the child and the repeat must not be double counted");
        assert_eq!(t.calls(), vec![parent, sibling]);
    }

    #[test]
    fn same_item_spelled_two_ways_is_one_item() {
        let s = Scratch::new("spelling");
        let real = s.file("Downloads/a.zip", b"aaaa");
        s.dir("Downloads/sub");
        let other = format!("{}/Downloads/sub/../a.zip", s.home.display());
        let t = FakeTrash::new(&s);
        let other_action = Action { id: "2".into(), path: other, action_type: ActionType::Clean, size: 4 };
        let r = run_clean(&[act(&real, 4), other_action], false, &t, &s.home);
        assert_eq!(statuses(&r), vec!["trashed", "covered"]);
        assert_eq!(r.freed_bytes, 4);
    }

    #[test]
    fn an_instantly_recreated_folder_still_counts_as_trashed() {
        // A running app often recreates its cache folder the moment it goes.
        struct Recreating(FakeTrash);
        impl Trasher for Recreating {
            fn trash_all(&self, paths: &[PathBuf]) -> Vec<Result<Landed, String>> {
                let out = self.0.trash_all(paths);
                for p in paths {
                    std::fs::create_dir_all(p).unwrap();
                }
                out
            }
        }
        let s = Scratch::new("recreate");
        let cache = s.dir("Library/Caches/com.example");
        std::fs::write(cache.join("blob"), b"data").unwrap();
        let r = run_clean(&[act(&cache, 4)], false, &Recreating(FakeTrash::new(&s)), &s.home);
        assert_eq!(statuses(&r), vec!["trashed"]);
        assert!(!cache.join("blob").exists());
    }

    #[test]
    fn a_symlink_is_moved_as_a_link_and_its_target_survives() {
        let s = Scratch::new("link");
        let target = s.file("Movies/keep.mov", b"precious");
        s.dir("Downloads");
        let link = s.home.join("Downloads/shortcut.mov");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let t = FakeTrash::new(&s);
        let r = run_clean(&[act(&link, 0)], false, &t, &s.home);
        assert_eq!(statuses(&r), vec!["trashed"]);
        assert_eq!(std::fs::read(&target).unwrap(), b"precious");
        assert_eq!(t.calls(), vec![link]);
    }

    #[test]
    fn untrusted_path_strings_are_refused() {
        let s = Scratch::new("strings");
        s.file("Downloads/a.zip", b"x");
        for bad in ["", "Downloads/a.zip", "~/Downloads/a.zip", "./a.zip", "/", "//", "/.."] {
            let a = Action { id: "x".into(), path: bad.into(), action_type: ActionType::Clean, size: 1 };
            let r = run_clean(&[a], false, &ForbiddenTrash, &s.home);
            assert_eq!(statuses(&r), vec!["blocked"], "{bad:?} must be blocked");
        }
    }

    #[test]
    fn the_report_always_has_one_result_per_request_in_order() {
        let s = Scratch::new("order");
        let a = s.file("Downloads/a", b"1");
        let docs = s.dir("Documents");
        let missing = s.home.join("Downloads/zzz");
        let b = s.file("Downloads/b", b"2");
        let acts = [act(&a, 1), act(&docs, 1), act(&missing, 1), act(&b, 1)];
        let r = run_clean(&acts, false, &FakeTrash::new(&s), &s.home);
        assert_eq!(r.results.len(), acts.len());
        for (res, a) in r.results.iter().zip(&acts) {
            assert_eq!(res.path, a.path);
        }
        assert_eq!(r.trashed + r.skipped + r.failed, acts.len() as u32);
    }

    // ── duplicates ────────────────────────────────────────────────────────────

    fn group(keep: &[&Path], remove: &[&Path]) -> DupRemoval {
        let s = |v: &[&Path]| v.iter().map(|p| p.to_string_lossy().to_string()).collect();
        DupRemoval { keep: s(keep), remove: s(remove) }
    }

    #[test]
    fn identical_copies_are_removed_and_the_keeper_stays() {
        let s = Scratch::new("dup-ok");
        let a = s.file("Downloads/a.bin", b"same bytes");
        let b = s.file("Downloads/b.bin", b"same bytes");
        let c = s.file("Movies/c.bin", b"same bytes");
        let r = run_dup_removal(&[group(&[&a], &[&b, &c])], false, &FakeTrash::new(&s), &s.home);
        assert_eq!(statuses(&r), vec!["trashed", "trashed"]);
        assert!(a.exists() && !b.exists() && !c.exists());
        assert_eq!(r.freed_bytes, 20, "sizes come from the files, not the request");
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn removing_every_copy_is_refused() {
        let s = Scratch::new("dup-all");
        let a = s.file("Downloads/a.bin", b"same");
        let b = s.file("Downloads/b.bin", b"same");
        // no keeper at all
        let r = run_dup_removal(&[group(&[], &[&a, &b])], false, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["blocked", "blocked"]);
        // the "keeper" is also listed for removal
        let r = run_dup_removal(&[group(&[&a], &[&a, &b])], false, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["blocked", "blocked"]);
        assert!(a.exists() && b.exists());
    }

    #[test]
    fn a_keeper_removed_by_another_group_does_not_count() {
        let s = Scratch::new("dup-cross");
        let a = s.file("Downloads/a.bin", b"same");
        let b = s.file("Downloads/b.bin", b"same");
        // group 1 keeps a and removes b; group 2 keeps b and removes a → nothing would survive
        let r = run_dup_removal(&[group(&[&a], &[&b]), group(&[&b], &[&a])], false, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["blocked", "blocked"]);
        assert!(a.exists() && b.exists());
    }

    #[test]
    fn a_copy_that_changed_since_the_scan_is_kept() {
        let s = Scratch::new("dup-changed");
        let a = s.file("Downloads/a.txt", b"original text");
        let same_len = s.file("Downloads/b.txt", b"ORIGINAL text"); // same size, different bytes
        let longer = s.file("Downloads/c.txt", b"original text plus edits");
        let still = s.file("Downloads/d.txt", b"original text");
        let r = run_dup_removal(
            &[group(&[&a], &[&same_len, &longer, &still])],
            false,
            &FakeTrash::new(&s),
            &s.home,
        );
        assert_eq!(statuses(&r), vec!["blocked", "blocked", "trashed"]);
        assert!(same_len.exists() && longer.exists() && !still.exists());
    }

    #[test]
    fn a_missing_keeper_stops_the_whole_group() {
        let s = Scratch::new("dup-nokeeper");
        let b = s.file("Downloads/b.bin", b"same");
        let ghost = s.home.join("Downloads/deleted-since-scan.bin");
        let r = run_dup_removal(&[group(&[&ghost], &[&b])], false, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["blocked"]);
        assert!(b.exists(), "the last real copy must survive");
    }

    #[test]
    fn a_second_keeper_is_used_when_the_first_is_gone() {
        let s = Scratch::new("dup-fallback");
        let k2 = s.file("Downloads/k2.bin", b"same");
        let b = s.file("Downloads/b.bin", b"same");
        let ghost = s.home.join("Downloads/ghost.bin");
        let r = run_dup_removal(&[group(&[&ghost, &k2], &[&b])], false, &FakeTrash::new(&s), &s.home);
        assert_eq!(statuses(&r), vec!["trashed"]);
        assert!(k2.exists());
    }

    #[test]
    fn hard_links_and_symlinks_are_not_duplicates() {
        let s = Scratch::new("dup-links");
        let a = s.file("Downloads/a.bin", b"same");
        let hard = s.home.join("Downloads/hard.bin");
        std::fs::hard_link(&a, &hard).unwrap();
        let sym = s.home.join("Downloads/sym.bin");
        std::os::unix::fs::symlink(&a, &sym).unwrap();
        let dir = s.dir("Downloads/folder");
        let r = run_dup_removal(&[group(&[&a], &[&hard, &sym, &dir])], false, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["blocked", "blocked", "blocked"]);
        // a symlink can't serve as the keeper either
        let b = s.file("Downloads/b.bin", b"same");
        let r = run_dup_removal(&[group(&[&sym], &[&b])], false, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["blocked"]);
    }

    #[test]
    fn duplicates_still_pass_through_the_guard() {
        let s = Scratch::new("dup-guard");
        let a = s.file("Downloads/key", b"secret");
        let protected = s.file(".ssh/id_rsa", b"secret");
        let r = run_dup_removal(&[group(&[&a], &[&protected])], false, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["blocked"]);
        assert!(protected.exists());
    }

    #[test]
    fn copies_the_scanner_locks_cannot_be_removed_even_if_requested() {
        let s = Scratch::new("dup-locked");
        let keep = s.file("Downloads/a.bin", b"same bytes");
        let locked = [
            s.file("Documents/App.xcodeproj/project.bin", b"same bytes"),
            s.file("Documents/Lib.framework/Resources/x.bin", b"same bytes"),
            s.file("Applications/Foo.app/Contents/Resources/x.bin", b"same bytes"),
            s.file("Library/Mobile Documents/com~apple~CloudDocs/x.bin", b"same bytes"),
            s.file("Library/Mail/V10/x.bin", b"same bytes"),
        ];
        let remove: Vec<&Path> = locked.iter().map(|p| p.as_path()).collect();
        let r = run_dup_removal(&[group(&[&keep], &remove)], false, &ForbiddenTrash, &s.home);
        assert_eq!(r.trashed, 0);
        assert_eq!(r.results.len(), locked.len());
        assert!(r.results.iter().all(|x| x.status == "blocked"), "{:#?}", r.results);
        assert!(locked.iter().all(|p| p.exists()));

        // while a flagged-but-removable copy (hidden folder, app cache) still works
        let cache = s.file("Library/Caches/com.example/x.bin", b"same bytes");
        let hidden = s.file(".sometool/x.bin", b"same bytes");
        let r = run_dup_removal(&[group(&[&keep], &[&cache, &hidden])], false, &FakeTrash::new(&s), &s.home);
        assert_eq!(r.trashed, 2, "{:#?}", r.results);
        assert!(keep.exists());
    }

    #[test]
    fn duplicate_preview_removes_nothing() {
        let s = Scratch::new("dup-dry");
        let a = s.file("Downloads/a.bin", b"same");
        let b = s.file("Downloads/b.bin", b"same");
        let r = run_dup_removal(&[group(&[&a], &[&b])], true, &ForbiddenTrash, &s.home);
        assert_eq!(statuses(&r), vec!["would_trash"]);
        assert!(b.exists());
    }

    #[test]
    fn a_vanished_keeper_raises_a_warning() {
        // Trasher that also removes the keeper behind our back.
        struct Greedy(PathBuf, FakeTrash);
        impl Trasher for Greedy {
            fn trash_all(&self, paths: &[PathBuf]) -> Vec<Result<Landed, String>> {
                let _ = std::fs::remove_file(&self.0);
                self.1.trash_all(paths)
            }
        }
        let s = Scratch::new("dup-warn");
        let a = s.file("Downloads/a.bin", b"same");
        let b = s.file("Downloads/b.bin", b"same");
        let r = run_dup_removal(&[group(&[&a], &[&b])], false, &Greedy(a.clone(), FakeTrash::new(&s)), &s.home);
        assert_eq!(r.warnings.len(), 1);
    }

    /// The one test that touches the REAL Trash: a single throwaway file in
    /// the temp folder goes through the production trasher. Proves the
    /// Finder / NSFileManager path works on this machine.
    ///   cargo test --lib actions::tests::real_trash -- --ignored --nocapture
    #[test]
    #[ignore = "moves one throwaway temp file to the real Trash"]
    fn real_trash_round_trip() {
        let home = guard::canonical_home().unwrap();
        let name = format!("devdisk-selftest-{}.txt", std::process::id());
        let file = std::env::temp_dir().canonicalize().unwrap().join(&name);
        std::fs::write(&file, b"DevDisk self-test - safe to delete").unwrap();
        let protected = home.join("Documents");

        let r = run_clean(&[act(&file, 34), act(&protected, 1)], false, &SystemTrasher, &home);
        println!("{}", r.mole_output);
        assert_eq!(statuses(&r), vec!["trashed", "blocked"]);
        assert!(!file.exists(), "the file is still in place");
        assert!(protected.exists(), "Documents must be untouched");
        let in_trash = home.join(".Trash").join(&name);
        println!("in Trash: {} (exists: {})", in_trash.display(), in_trash.exists());
    }

    #[test]
    fn names_are_matched_exactly() {
        const BID: &str = "com.vendor.editor";
        for own in ["com.vendor.editor", "com.vendor.editor.plist", "COM.Vendor.Editor.savedState"] {
            assert!(named_after_bundle(own, BID), "{own}");
        }
        for other in ["com.vendor.editor2", "com.vendor.editorpro.plist", "com.vendor", "Editor", "xcom.vendor.editor", ""] {
            assert!(!named_after_bundle(other, BID), "{other:?} is a different app");
        }
    }

    #[test]
    fn only_the_helpers_own_folder_is_accepted_from_it() {
        for bad in ["/Users/x/Documents/a", "/Library/Application Support/DevDisk/Removed/../../a", "/Library/Application Support/DevDisk"] {
            assert_eq!(trash_handed_over(Path::new(bad)).unwrap_err(), "unexpected location", "{bad}");
        }
    }

    #[test]
    fn an_app_item_reached_through_a_link_is_judged_where_it_really_is() {
        let s = Scratch::new("applink");
        let real = s.file("Documents/thesis/com.v.app", b"work");
        let link = s.home.join("Library/Caches/sub");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(s.home.join("Library/Keychains"), &link).unwrap();
        s.file("Library/Keychains/com.v.app", b"secret");
        assert!(trash_app_item(&link.join("com.v.app"), &s.home).is_err());
        assert!(real.exists() && s.home.join("Library/Keychains/com.v.app").exists());
    }

    #[test]
    fn putting_back_needs_a_recorded_item_and_a_free_place() {
        let s = Scratch::new("back");
        let trash = s.dir(".Trash");
        std::fs::write(trash.join("a.zip"), b"a").unwrap();
        let to = s.home.join("Downloads/a.zip");
        std::fs::create_dir_all(s.home.join("Downloads")).unwrap();
        // only from a Trash folder
        assert!(move_back(&s.file("Documents/x", b"x"), &to).is_err());
        move_back(&trash.join("a.zip"), &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"a");
        // never over something that is there now
        std::fs::write(trash.join("a.zip"), b"b").unwrap();
        assert!(move_back(&trash.join("a.zip"), &to).unwrap_err().contains("already"));
        assert_eq!(std::fs::read(&to).unwrap(), b"a");
    }

    #[test]
    fn files_identical_is_exact() {
        let s = Scratch::new("ident");
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let mut tweaked = big.clone();
        *tweaked.last_mut().unwrap() ^= 1; // differs only in the final byte, past the first 1 MB block
        let a = s.file("x/a", &big);
        let b = s.file("x/b", &big);
        let c = s.file("x/c", &tweaked);
        let empty1 = s.file("x/e1", b"");
        let empty2 = s.file("x/e2", b"");
        assert!(files_identical(&a, &b));
        assert!(!files_identical(&a, &c));
        assert!(files_identical(&empty1, &empty2));
        assert!(!files_identical(&a, &s.home.join("x/missing")));
        assert!(!files_identical(&a, &s.home.join("x")), "a directory is not a file");
    }
}
