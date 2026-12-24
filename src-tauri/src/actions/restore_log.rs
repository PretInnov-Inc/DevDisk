/// Restore log — two sources, merged:
///   1. DevDisk's own append-only JSONL at ~/.devdisk/restore-log.jsonl —
///      one line per live session, listing ONLY what was actually moved to
///      the Trash (never what was merely requested).
///   2. `mo history --json` (mole-driven uninstalls / cleans).
///
/// Entries are merged and sorted newest-first by real time, not by string.

use crate::mole;
use crate::types::{ExecReport, LoggedPath, RestoreActions, RestoreEntry};
use anyhow::{Context, Result};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

// ── DevDisk's own JSONL session record ────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
struct DevDiskSession {
    command: String,
    started_at: String,
    ended_at: String,
    freed_bytes: u64,
    trashed: u32,
    skipped: u32,
    failed: u32,
    /// Items erased without the Trash (never restorable).
    #[serde(default)]
    removed: u32,
    /// What was really moved to the Trash, with sizes.
    #[serde(default)]
    items: Vec<LoggedPath>,
    /// Legacy field (older builds logged every REQUESTED path here, including
    /// ones that failed). Read for display only; never written any more.
    #[serde(default, skip_serializing)]
    paths: Vec<String>,
}

fn log_path() -> Result<PathBuf> {
    let home = dirs::home_dir().context("Cannot locate home dir")?;
    let dir = home.join(".devdisk");
    std::fs::create_dir_all(&dir).context("Cannot create ~/.devdisk")?;
    Ok(dir.join("restore-log.jsonl"))
}

/// Append a finished live session. Sessions that moved nothing are skipped.
pub fn append_session(command: &str, started_at: DateTime<Local>, report: &ExecReport) -> Result<()> {
    append_session_to(&log_path()?, command, started_at, report)
}

pub fn append_session_to(
    file: &Path,
    command: &str,
    started_at: DateTime<Local>,
    report: &ExecReport,
) -> Result<()> {
    if report.dry_run {
        return Ok(());
    }
    let items: Vec<LoggedPath> = report
        .results
        .iter()
        // "deleted" = erased for good (app data after an uninstall)
        .filter(|r| r.status == "trashed" || r.status == "deleted")
        .map(|r| LoggedPath { path: r.path.clone(), size: r.size, trash: r.trash.clone(), restorable: false })
        .collect();
    if items.is_empty() {
        return Ok(());
    }

    let session = DevDiskSession {
        command: command.to_string(),
        started_at: started_at.to_rfc3339(),
        ended_at: Local::now().to_rfc3339(),
        freed_bytes: report.freed_bytes,
        trashed: report.trashed,
        skipped: report.skipped,
        failed: report.failed,
        removed: report.removed,
        items,
        paths: Vec::new(),
    };

    let mut line = serde_json::to_string(&session).context("Serialize restore-log entry")?;
    line.push('\n');
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .context("Open restore-log.jsonl for append")?;
    // One write call per record keeps appended lines whole.
    f.write_all(line.as_bytes()).context("Write restore-log entry")?;
    Ok(())
}

fn read_devdisk_sessions(file: &Path) -> Vec<RestoreEntry> {
    let Ok(content) = std::fs::read_to_string(file) else { return vec![] };
    content
        .lines()
        .filter_map(|l| serde_json::from_str::<DevDiskSession>(l).ok())
        .map(|s| {
            let mut paths = if !s.items.is_empty() {
                s.items
            } else {
                s.paths.into_iter().map(|p| LoggedPath { path: p, size: 0, trash: None, restorable: false }).collect()
            };
            for p in &mut paths {
                p.restorable = can_restore(p);
            }
            RestoreEntry {
                command: format!("devdisk {}", s.command),
                started_at: s.started_at,
                ended_at: s.ended_at,
                size: human_size(s.freed_bytes),
                operation_count: s.trashed + s.skipped + s.failed + s.removed,
                actions: RestoreActions {
                    removed: s.removed,
                    trashed: s.trashed,
                    skipped: s.skipped,
                    failed: s.failed,
                    rebuilt: 0,
                    other: 0,
                },
                source: "devdisk".into(),
                paths,
            }
        })
        .collect()
}

/// Still in the Trash, and its old place is free. A Trash macOS does not let
/// us look into counts as "still there"; putting back then gives the reason.
fn can_restore(item: &LoggedPath) -> bool {
    let Some(at) = &item.trash else { return false };
    let absent = |p: &str| matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    !absent(at) && absent(&item.path)
}

/// Where the history says an item of one session is now.
pub fn trash_location(started_at: &str, path: &str) -> Option<PathBuf> {
    read_devdisk_sessions(&log_path().ok()?)
        .into_iter()
        .filter(|s| s.started_at == started_at)
        .flat_map(|s| s.paths)
        .find(|p| p.path == path)?
        .trash
        .map(PathBuf::from)
}

// ── Time handling ─────────────────────────────────────────────────────────────

/// Normalise a timestamp from either source to RFC 3339 with an offset.
/// mole writes local time without one ("2026-11-13 00:39:44").
pub fn normalize_timestamp(raw: &str) -> String {
    let raw = raw.trim();
    if DateTime::parse_from_rfc3339(raw).is_ok() {
        return raw.to_string();
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(raw, fmt) {
            if let Some(local) = Local.from_local_datetime(&naive).earliest() {
                return local.to_rfc3339();
            }
        }
    }
    raw.to_string()
}

/// Seconds since the epoch for sorting; unparseable sorts as oldest.
fn sort_key(ts: &str) -> i64 {
    DateTime::parse_from_rfc3339(ts).map(|d| d.timestamp()).unwrap_or(i64::MIN)
}

// ── Merged read ───────────────────────────────────────────────────────────────

/// Read up to `limit` past cleanup sessions, newest first.
pub fn read_restore_log(limit: u32) -> Result<Vec<RestoreEntry>> {
    let mut entries: Vec<RestoreEntry> = Vec::new();

    // mole history is best-effort — DevDisk's own log must still show
    match mole::run_history(limit) {
        Ok(history) => {
            entries.extend(
                history
                    .sessions
                    .into_iter()
                    // a session that did nothing, or a dry run, is not history
                    .filter(|s| is_real_session(&s.command, s.operation_count, s.items))
                    .map(|s| RestoreEntry {
                        command: s.command,
                        started_at: normalize_timestamp(&s.started_at),
                        ended_at: normalize_timestamp(&s.ended_at),
                        size: s.size,
                        operation_count: s.operation_count,
                        actions: RestoreActions {
                            removed: s.actions.removed,
                            trashed: s.actions.trashed,
                            skipped: s.actions.skipped,
                            failed: s.actions.failed,
                            rebuilt: s.actions.rebuilt,
                            other: s.actions.other,
                        },
                        source: "mole".into(),
                        paths: Vec::new(),
                    }),
            );
        }
        Err(e) => eprintln!("[DevDisk] mo history unavailable: {e}"),
    }

    if let Ok(file) = log_path() {
        entries.extend(read_devdisk_sessions(&file));
    }

    sort_newest_first(&mut entries);
    entries.truncate(limit as usize);
    Ok(entries)
}

/// A mole session belongs in the history only if it changed something.
/// mole records its previews too ("uninstall-dry-run", "optimize-dry-run"),
/// with the sizes they WOULD have freed — showing those as past cleanups
/// would be a false record.
pub fn is_real_session(command: &str, operation_count: u32, items: u32) -> bool {
    let c = command.to_lowercase();
    !(c.contains("dry-run") || c.contains("dry_run") || c.contains("preview")) && (operation_count > 0 || items > 0)
}

fn sort_newest_first(entries: &mut [RestoreEntry]) {
    entries.sort_by_key(|e| std::cmp::Reverse(sort_key(&e.started_at)));
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else if bytes >= 1_000_000 {
        format!("{:.0} MB", bytes as f64 / 1e6)
    } else if bytes >= 1_000 {
        format!("{} KB", bytes / 1_000)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ItemResult;

    fn result(path: &str, status: &str, size: u64) -> ItemResult {
        ItemResult { id: path.into(), path: path.into(), status: status.into(), message: String::new(), size, trash: None }
    }

    fn temp_file(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "devdisk-log-{tag}-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ))
    }

    #[test]
    fn only_items_really_trashed_are_logged() {
        let file = temp_file("only-trashed");
        let report = ExecReport {
            dry_run: false,
            trashed: 1,
            failed: 2,
            skipped: 1,
            freed_bytes: 500,
            results: vec![
                result("/a/trashed", "trashed", 500),
                result("/a/blocked", "blocked", 9_999),
                result("/a/failed", "failed", 9_999),
                result("/a/missing", "missing", 9_999),
            ],
            ..Default::default()
        };
        append_session_to(&file, "clean", Local::now(), &report).unwrap();
        let entries = read_devdisk_sessions(&file);
        let _ = std::fs::remove_file(&file);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].paths, vec![LoggedPath { path: "/a/trashed".into(), size: 500, trash: None, restorable: false }]);
        assert_eq!(entries[0].source, "devdisk");
    }

    #[test]
    fn previews_and_empty_sessions_write_nothing() {
        let file = temp_file("nothing");
        let preview = ExecReport {
            dry_run: true,
            results: vec![result("/a", "would_trash", 1)],
            ..Default::default()
        };
        append_session_to(&file, "clean", Local::now(), &preview).unwrap();
        let all_failed = ExecReport {
            dry_run: false,
            results: vec![result("/a", "failed", 1), result("/b", "blocked", 1)],
            ..Default::default()
        };
        append_session_to(&file, "clean", Local::now(), &all_failed).unwrap();
        assert!(!file.exists(), "nothing was trashed, so nothing may be logged");
    }

    #[test]
    fn legacy_lines_and_garbage_are_tolerated() {
        let file = temp_file("legacy");
        std::fs::write(
            &file,
            concat!(
                r#"{"command":"clean","started_at":"2026-06-11T10:00:00+00:00","ended_at":"2026-06-11T10:00:00+00:00","freed_bytes":1000,"trashed":1,"skipped":0,"failed":0,"paths":["/old/style"]}"#,
                "\n",
                "this is not json\n",
                "\n",
                r#"{"truncated": "#,
                "\n",
            ),
        )
        .unwrap();
        let entries = read_devdisk_sessions(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].paths[0].path, "/old/style");
    }

    #[test]
    fn previews_recorded_by_mole_are_not_history() {
        assert!(is_real_session("uninstall", 1, 0));
        assert!(is_real_session("clean", 0, 12));
        assert!(!is_real_session("uninstall-dry-run", 1, 1), "a preview removed nothing");
        assert!(!is_real_session("optimize-dry-run", 0, 0));
        assert!(!is_real_session("Uninstall-Dry-Run", 5, 5));
        assert!(!is_real_session("optimize", 0, 0), "nothing happened");
    }

    #[test]
    fn mole_local_time_is_normalised() {
        let n = normalize_timestamp("2026-11-13 00:39:44");
        let parsed = DateTime::parse_from_rfc3339(&n).expect("must become RFC 3339");
        assert_eq!(parsed.naive_local().to_string(), "2026-11-13 00:39:44");
        // already-RFC 3339 passes through untouched
        assert_eq!(normalize_timestamp("2026-11-12T19:09:44+00:00"), "2026-11-12T19:09:44+00:00");
        // garbage is preserved, not invented
        assert_eq!(normalize_timestamp("yesterday"), "yesterday");
    }

    #[test]
    fn sorting_uses_real_time_not_string_order() {
        let entry = |ts: &str| RestoreEntry {
            command: "x".into(),
            started_at: ts.into(),
            ended_at: ts.into(),
            size: String::new(),
            operation_count: 1,
            actions: RestoreActions { removed: 0, trashed: 1, skipped: 0, failed: 0, rebuilt: 0, other: 0 },
            source: String::new(),
            paths: vec![],
        };
        // 23:30 at +05:30 is 18:00 UTC — EARLIER than 19:00 UTC, though the
        // string "2026-11-12T23:30" sorts after "2026-11-12T19:00".
        let mut v = vec![
            entry("2026-11-12T23:30:00+05:30"),
            entry("2026-11-12T19:00:00+00:00"),
            entry("not a date"),
            entry("2026-11-13T00:10:00+05:30"), // 18:40 UTC
        ];
        sort_newest_first(&mut v);
        let order: Vec<&str> = v.iter().map(|e| e.started_at.as_str()).collect();
        assert_eq!(
            order,
            vec![
                "2026-11-12T19:00:00+00:00",
                "2026-11-13T00:10:00+05:30",
                "2026-11-12T23:30:00+05:30",
                "not a date",
            ]
        );
    }
}
