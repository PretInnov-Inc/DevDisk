/// Thin wrappers around the `mo` (mole) CLI.
/// All functions are synchronous — callers wrap in spawn_blocking when an
/// async context is needed. Every call has a hard deadline.

pub mod types;

use crate::proc::{run_with_timeout, CmdOutput};
use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use types::{MoleAnalyzeResult, MoleHistory, MoleStatus};

const ANALYZE_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const QUICK_TIMEOUT: Duration = Duration::from_secs(90);
const OPTIMIZE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

// ── Locating the binary ───────────────────────────────────────────────────────

/// Last known-good path to `mo`. Re-resolved whenever it stops existing, so
/// installing mole from the setup screen works without restarting the app.
static MO_PATH: Mutex<Option<String>> = Mutex::new(None);

/// Seed the cached path (optional — it is resolved lazily otherwise).
pub fn init_mo_path(path: String) {
    if let Ok(mut guard) = MO_PATH.lock() {
        *guard = Some(path);
    }
}

fn mo_path() -> String {
    let mut guard = MO_PATH.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = guard.as_ref() {
        if Path::new(p).is_file() {
            return p.clone();
        }
    }
    let resolved = crate::setup::resolve_mo_path();
    *guard = Some(resolved.clone());
    resolved
}

fn mo() -> Command {
    Command::new(mo_path())
}

/// Build a Command for `mo <args…>`.
pub fn mo_command(args: &[&str]) -> Command {
    let mut cmd = mo();
    cmd.args(args);
    cmd
}

fn run_mo(args: &[&str], timeout: Duration) -> Result<CmdOutput> {
    let label = format!("mo {}", args.join(" "));
    let out = run_with_timeout(mo_command(args), timeout)
        .with_context(|| format!("Could not run `{label}` — is mole installed?"))?;
    if out.timed_out {
        bail!("`{label}` did not finish within {} s", timeout.as_secs());
    }
    Ok(out)
}

fn parse_json<T: serde::de::DeserializeOwned>(out: &CmdOutput, label: &str) -> Result<T> {
    if out.stdout.trim().is_empty() {
        let err = strip_ansi(&out.stderr);
        bail!(
            "`{label}` produced no output (exit {:?}){}",
            out.code,
            if err.trim().is_empty() { String::new() } else { format!(": {}", err.trim()) }
        );
    }
    serde_json::from_str(&out.stdout)
        .with_context(|| format!("`{label}` returned output DevDisk could not understand"))
}

// ── Read-only commands ────────────────────────────────────────────────────────

/// `mo analyze --json <path>`.
pub fn run_analyze(path: &Path) -> Result<MoleAnalyzeResult> {
    let path_str = path.to_string_lossy();
    let out = run_mo(&["analyze", "--json", &path_str], ANALYZE_TIMEOUT)?;
    if !out.success() {
        bail!("mo analyze failed for {path_str}: {}", strip_ansi(&out.stderr).trim());
    }
    parse_json(&out, &format!("mo analyze --json {path_str}"))
}

/// `mo status --json`, typed (health, swap, trash).
pub fn run_status() -> Result<MoleStatus> {
    let out = run_mo(&["status", "--json"], QUICK_TIMEOUT)?;
    parse_json(&out, "mo status --json")
}

/// `mo status --json` as raw JSON — the status dashboard reads many
/// optional/evolving fields.
pub fn run_status_raw() -> Result<serde_json::Value> {
    let out = run_mo(&["status", "--json"], QUICK_TIMEOUT)?;
    parse_json(&out, "mo status --json")
}

/// `mo history --json --limit N` (mole accepts 1–200).
pub fn run_history(limit: u32) -> Result<MoleHistory> {
    let limit_str = limit.clamp(1, 200).to_string();
    let out = run_mo(&["history", "--json", "--limit", &limit_str], QUICK_TIMEOUT)?;
    parse_json(&out, "mo history --json")
}

// ── Optimize ──────────────────────────────────────────────────────────────────

/// `mo optimize --dry-run` — a diagnosis + preview, changes nothing.
pub fn run_optimize_preview() -> Result<String> {
    let out = run_mo(&["optimize", "--dry-run"], OPTIMIZE_TIMEOUT)?;
    Ok(strip_ansi(&out.combined()))
}

/// `mo optimize` for real.
///
/// Deliberately NOT driven through a pseudo-terminal: mole has no y/N prompts
/// here, only an administrator-password request. With no terminal attached it
/// shows its own native password dialog (and skips the admin-only tasks if
/// that is cancelled). A PTY would instead put that password prompt where an
/// automated keystroke could land in it.
pub fn run_optimize() -> Result<String> {
    let out = run_mo(&["optimize"], OPTIMIZE_TIMEOUT)?;
    let text = strip_ansi(&out.combined());
    if !out.success() {
        bail!("mo optimize exited with {:?}\n{}", out.code, text.trim());
    }
    Ok(text)
}

// ── Output cleaning ───────────────────────────────────────────────────────────

/// Turn terminal output into plain text: drops ANSI/OSC escape sequences and
/// applies carriage returns (so a spinner that redraws one line 200 times
/// leaves just its final state).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek().copied() {
                // CSI: ESC [ params… final-byte(0x40–0x7E)
                Some('[') => {
                    chars.next();
                    for c2 in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c2) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] … (BEL | ESC \)
                Some(']') => {
                    chars.next();
                    while let Some(c2) = chars.next() {
                        if c2 == '\u{07}' {
                            break;
                        }
                        if c2 == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                // charset selection: ESC ( X / ESC ) X
                Some('(') | Some(')') => {
                    chars.next();
                    chars.next();
                }
                // any other two-character escape
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    // carriage return without newline: the line is redrawn
                    let line_start = out.rfind('\n').map(|i| i + 1).unwrap_or(0);
                    out.truncate(line_start);
                }
            }
            // other control characters (bell, backspace…) carry no text
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_ansi_removes_escapes_and_applies_carriage_returns() {
        assert_eq!(strip_ansi("\u{1b}[0;32mEnter\u{1b}[0m confirm"), "Enter confirm");
        assert_eq!(strip_ansi("\u{1b}[?25l\u{1b}[2Khello"), "hello");
        assert_eq!(strip_ansi("\u{1b}]0;window title\u{07}text"), "text");
        assert_eq!(strip_ansi("\u{1b}]8;;http://x\u{1b}\\link"), "link");
        // spinner redraws collapse to the final frame
        assert_eq!(strip_ansi("one\n| scanning\r/ scanning\rdone\nnext"), "one\ndone\nnext");
        // CRLF is a normal line ending
        assert_eq!(strip_ansi("a\r\nb\r\n"), "a\nb\n");
        assert_eq!(strip_ansi("bell\u{07} back\u{08}"), "bell back");
        assert_eq!(strip_ansi("dangling\u{1b}"), "dangling");
    }
}
