/// Hardware sensors — thermal, fan, NPU (ANE), power. All sudoless:
///
///   1. `macmon` (brew) — CPU/GPU temperature + CPU/GPU/ANE/system power via
///      Apple's private IOReport framework. No root needed.
///   2. SMC direct read — fan count (FNum, ui8) + RPM (F0Ac, flt). SMC *reads*
///      are unprivileged on Apple Silicon; only writes need root.
///   3. `powermetrics` via a one-time macOS administrator prompt — fallback
///      for ANE/CPU/GPU power + thermal pressure when macmon isn't installed.

use anyhow::{Context, Result};
use serde::Serialize;
use std::path::PathBuf;
use std::process::Command;

// ── Public sample type ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Default)]
pub struct SensorPatch {
    /// -1.0 = unavailable for all f64 fields
    pub cpu_temp: f64,
    pub gpu_temp: f64,
    pub fan_count: u64,
    pub fan_rpm: f64,
    pub ane_power_w: f64,
    pub cpu_power_w: f64,
    pub gpu_power_w: f64,
    pub sys_power_w: f64,
    /// "macmon" | "smc" | "macmon+smc" | "powermetrics" | ""
    pub source: String,
}

impl SensorPatch {
    fn empty() -> Self {
        Self {
            cpu_temp: -1.0, gpu_temp: -1.0,
            fan_count: 0, fan_rpm: -1.0,
            ane_power_w: -1.0, cpu_power_w: -1.0, gpu_power_w: -1.0, sys_power_w: -1.0,
            source: String::new(),
        }
    }
}

// ── macmon ────────────────────────────────────────────────────────────────────

pub fn find_macmon() -> Option<PathBuf> {
    for cand in ["/opt/homebrew/bin/macmon", "/usr/local/bin/macmon"] {
        let p = PathBuf::from(cand);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// One macmon sample (~1.1 s). Returns temps + power incl. ANE.
fn read_macmon() -> Option<serde_json::Value> {
    let bin = find_macmon()?;
    let mut cmd = Command::new(&bin);
    cmd.args(["pipe", "-s", "1"]);
    let out = crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(10)).ok()?;
    if !out.success() {
        return None;
    }
    let text = out.stdout;
    let line = text.lines().find(|l| l.trim_start().starts_with('{'))?;
    serde_json::from_str(line).ok()
}

// ── SMC fan read (sudoless) ───────────────────────────────────────────────────

/// Read fan count + first-fan RPM. Wrapped in catch_unwind because the smc
/// crate panics (not errors) on SMC type mismatches across Mac models.
fn read_fan_smc() -> Option<(u64, f64)> {
    std::panic::catch_unwind(|| {
        let s = smc::SMC::new().ok()?;
        let count: u8 = s.read_key("FNum".to_string().into()).ok()?;
        if count == 0 {
            return Some((0, -1.0));
        }
        let rpm: f32 = s.read_key("F0Ac".to_string().into()).ok()?;
        Some((count as u64, rpm as f64))
    })
    .ok()
    .flatten()
}

// ── Combined sudoless read (used by get_full_status) ──────────────────────────

pub fn read_sensors() -> SensorPatch {
    let mut p = SensorPatch::empty();
    let mut sources: Vec<&str> = Vec::new();

    if let Some(m) = read_macmon() {
        let f = |v: &serde_json::Value| v.as_f64().unwrap_or(-1.0);
        p.cpu_temp = f(&m["temp"]["cpu_temp_avg"]);
        p.gpu_temp = f(&m["temp"]["gpu_temp_avg"]);
        p.ane_power_w = f(&m["ane_power"]);
        p.cpu_power_w = f(&m["cpu_power"]);
        p.gpu_power_w = f(&m["gpu_power"]);
        p.sys_power_w = f(&m["sys_power"]);
        sources.push("macmon");
    }

    if let Some((count, rpm)) = read_fan_smc() {
        p.fan_count = count;
        p.fan_rpm = rpm;
        sources.push("smc");
    }

    p.source = sources.join("+");
    p
}

// ── powermetrics with admin authorization prompt ──────────────────────────────

/// Run `powermetrics` once through the native macOS administrator-password
/// dialog. Used when macmon is not installed and the user clicks "Authorize".
pub fn read_powermetrics_admin() -> Result<SensorPatch> {
    let shell_cmd = "/usr/bin/powermetrics -n1 -i500 --samplers cpu_power,gpu_power,ane_power,thermal";
    let script = format!(
        "do shell script \"{shell_cmd}\" with administrator privileges with prompt \"DevDisk needs administrator access to read Neural Engine power and thermal sensors (one-time sample).\""
    );

    let mut cmd = Command::new("osascript");
    cmd.args(["-e", &script]);
    // includes the time the user takes at the password prompt
    let out = crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(5 * 60))
        .context("Failed to run osascript")?;

    if !out.success() {
        let err = &out.stderr;
        if err.contains("-128") {
            anyhow::bail!("Authorization cancelled");
        }
        anyhow::bail!("powermetrics failed: {}", err.trim());
    }

    let text = out.stdout;
    let mut p = SensorPatch::empty();
    p.source = "powermetrics".to_string();

    let parse_mw = |line: &str| -> Option<f64> {
        // "ANE Power: 123 mW" → 0.123 W
        let after = line.split(':').nth(1)?.trim();
        let num: String = after.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        num.parse::<f64>().ok().map(|mw| mw / 1000.0)
    };

    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("ANE Power:") {
            if let Some(w) = parse_mw(l) { p.ane_power_w = w; }
        } else if l.starts_with("CPU Power:") {
            if let Some(w) = parse_mw(l) { p.cpu_power_w = w; }
        } else if l.starts_with("GPU Power:") {
            if let Some(w) = parse_mw(l) { p.gpu_power_w = w; }
        } else if l.starts_with("Combined Power") {
            if let Some(w) = parse_mw(l) { p.sys_power_w = w; }
        }
    }

    // Fan still readable sudoless even on this path
    if let Some((count, rpm)) = read_fan_smc() {
        p.fan_count = count;
        p.fan_rpm = rpm;
    }

    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Functional: SMC fan read must work sudoless on this Mac mini (1 fan).
    #[test]
    fn smc_fan_read_works() {
        let fan = read_fan_smc();
        assert!(fan.is_some(), "SMC fan read failed");
        let (count, rpm) = fan.unwrap();
        assert!(count >= 1, "Mac mini should report ≥1 fan");
        assert!(rpm > 0.0 && rpm < 10_000.0, "implausible RPM: {rpm}");
    }

    /// Functional: full sudoless sensor sweep returns real temps when
    /// macmon is installed (it is on this machine).
    #[test]
    fn sensor_sweep_works() {
        let p = read_sensors();
        assert!(!p.source.is_empty(), "no sensor source available");
        if p.source.contains("macmon") {
            assert!(p.cpu_temp > 10.0 && p.cpu_temp < 120.0, "CPU temp implausible: {}", p.cpu_temp);
            assert!(p.ane_power_w >= 0.0, "ANE power should be ≥ 0");
        }
    }
}
