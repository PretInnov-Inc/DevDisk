/// First-launch setup — checks and installs all prerequisites.
///
/// Dependency chain:
///   Homebrew  →  mole (mo)
///
/// All install functions stream output line-by-line via a Tauri AppHandle event
/// so the frontend can show a live progress log.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

// ── Status struct returned to the frontend ────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetupStatus {
    pub homebrew_installed: bool,
    pub homebrew_path: String,
    pub mole_installed: bool,
    pub mole_path: String,
    pub mole_version: String,
    pub full_disk_access: bool,
    pub all_ready: bool,
}

// ── Binary discovery ──────────────────────────────────────────────────────────

/// Homebrew prefix on Apple Silicon is /opt/homebrew; Intel is /usr/local.
pub fn find_brew() -> Option<PathBuf> {
    for candidate in &[
        "/opt/homebrew/bin/brew",
        "/usr/local/bin/brew",
    ] {
        let p = Path::new(candidate);
        if p.exists() {
            return Some(p.to_path_buf());
        }
    }
    None
}

/// Long enough for a cold start, short enough not to hang the first screen.
const ASK: std::time::Duration = std::time::Duration::from_secs(10);

/// Find `mo` — check known Homebrew paths first, then PATH.
pub fn find_mo() -> Option<PathBuf> {
    for candidate in &[
        "/opt/homebrew/bin/mo",
        "/usr/local/bin/mo",
    ] {
        let p = Path::new(candidate);
        if p.exists() {
            return Some(p.to_path_buf());
        }
    }
    // Also check PATH via `which`
    let mut which = std::process::Command::new("which");
    which.arg("mo");
    if let Ok(out) = crate::proc::run_with_timeout(which, ASK) {
        let s = out.stdout.trim().to_string();
        // only a real, absolute file — never a bare name left to PATH lookup
        let p = PathBuf::from(&s);
        if p.is_absolute() && p.is_file() {
            return Some(p);
        }
    }
    None
}

// ── Check everything ──────────────────────────────────────────────────────────

pub fn check_setup() -> SetupStatus {
    let brew = find_brew();
    let mo = find_mo();

    let mole_version = mo.as_ref()
        .and_then(|p| {
            let mut cmd = std::process::Command::new(p);
            cmd.arg("--version");
            crate::proc::run_with_timeout(cmd, ASK)
                .ok()
                .map(|o| {
                    o.stdout
                        .lines()
                        // `mo --version` starts with a blank line
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .unwrap_or("")
                        .trim_start_matches("Mole version ")
                        .to_string()
                })
        })
        .unwrap_or_default();

    let full_disk_access = check_full_disk_access();

    let all_ready = mo.is_some() && full_disk_access;

    SetupStatus {
        homebrew_installed: brew.is_some(),
        homebrew_path: brew.map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
        mole_installed: mo.is_some(),
        mole_path: mo.map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
        mole_version,
        full_disk_access,
        all_ready,
    }
}

/// Full Disk Access check. ~/Library/Application Support is readable WITHOUT
/// FDA, so probing it gives false positives. The reliable probes are the
/// TCC-protected dirs: ~/Library/Safari, ~/Library/Mail, Time Machine prefs.
/// Reading ANY of them succeeding ⇒ FDA granted.
pub fn check_full_disk_access() -> bool {
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => return false,
    };
    // The privacy database itself is the canonical probe: it exists on every
    // Mac and is readable only with Full Disk Access.
    if std::fs::File::open("/Library/Application Support/com.apple.TCC/TCC.db").is_ok() {
        return true;
    }
    let probes = [
        home.join("Library/Safari"),
        home.join("Library/Mail"),
        home.join("Library/Cookies"),
    ];
    probes.iter().any(|p| {
        // Only count an existing dir we can actually enumerate
        p.exists() && std::fs::read_dir(p).is_ok()
    })
}

// ── Streaming installers ──────────────────────────────────────────────────────

/// Install a Homebrew formula, streaming each line to the "install-log" event.
pub async fn brew_install(app: &AppHandle, formula: &str) -> Result<()> {
    let brew = find_brew()
        .ok_or_else(|| anyhow::anyhow!("Homebrew not found — install it from https://brew.sh"))?;

    emit_log(app, &format!("→ Running: brew install {formula}"));

    let mut child = Command::new(&brew)
        .args(["install", formula])
        // installing something must not clean up after everything else
        .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
        .env("HOMEBREW_NO_ASK", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Failed to spawn brew install {formula}"))?;

    // Stream stdout and stderr TOGETHER. Reading one to the end first would
    // dead-lock as soon as brew fills the other pipe's buffer.
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let pump_out = async {
        if let Some(out) = stdout {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                emit_log(app, &line);
            }
        }
    };
    let pump_err = async {
        if let Some(err) = stderr {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                emit_log(app, &line);
            }
        }
    };
    tokio::join!(pump_out, pump_err);

    let status = child.wait().await.context("brew install did not complete")?;
    if !status.success() {
        anyhow::bail!("brew install {formula} failed (exit {})", status);
    }

    emit_log(app, &format!("✓ {formula} installed"));
    Ok(())
}

fn emit_log(app: &AppHandle, msg: &str) {
    let _ = app.emit("install-log", msg.to_string());
}

// ── Mo binary path for mole runner ───────────────────────────────────────────

/// Resolve the `mo` binary path at runtime, preferring brew locations.
/// Called once at startup and cached in MO_PATH.
pub fn resolve_mo_path() -> String {
    find_mo()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "mo".to_string())
}
