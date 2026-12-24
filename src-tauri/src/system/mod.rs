/// System stats — memory, CPU, volume info via macOS CLI tools.
/// Maps to "Dashboard" / "Menu bar" features in requirement §1 (Disk Diag).

pub mod admin;
pub mod permissions;
pub mod startup;
pub mod sensors;
pub mod smc_fan;
pub mod tool_flush;

use anyhow::{Context, Result};
use std::process::Command;
use std::time::Duration;
use crate::inventory::artifacts;
use crate::types::{HealthInfo, MemoryInfo, SystemStats, VolumeInfo};

/// System health snapshot from `mo status --json` (health score, swap, trash).
pub fn get_health() -> Result<HealthInfo> {
    let status = crate::mole::run_status()?;
    Ok(HealthInfo {
        health_score: status.health_score,
        health_msg: status.health_score_msg.unwrap_or_default(),
        uptime: status.uptime.unwrap_or_default(),
        // every drive's Trash, as Empty Trash will empty them all
        trash_size: trash_size_bytes().max(status.trash_size.unwrap_or(0)),
        swap_used: status.memory.as_ref().map(|m| m.swap_used).unwrap_or(0),
        swap_total: status.memory.as_ref().map(|m| m.swap_total).unwrap_or(0),
    })
}

/// stdout of a quick, read-only macOS tool; None if it fails or hangs.
fn quick(bin: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args).env("LC_ALL", "C");
    let out = crate::proc::run_with_timeout(cmd, Duration::from_secs(15)).ok()?;
    (!out.timed_out).then_some(out.stdout)
}

// ── Public API ────────────────────────────────────────────────────────────────

pub fn get_system_stats() -> Result<SystemStats> {
    let memory = get_memory_info().unwrap_or_else(|_| MemoryInfo {
        total: 0,
        used: 0,
        free: 0,
        available: 0,
        used_percent: 0.0,
    });
    let cpu_usage = get_cpu_usage().unwrap_or(0.0);
    let volumes = get_volumes();
    Ok(SystemStats {
        memory,
        cpu_usage,
        volumes,
    })
}

/// Empty the macOS Trash via Finder — PERMANENT, and it empties everything
/// in the Trash on every volume, not just what DevDisk put there. Callers
/// must have the user's explicit confirmation. Returns the bytes that
/// actually left the Trash (measured before and after).
pub fn empty_trash() -> Result<u64> {
    let before = trash_size_bytes();

    let script = r#"tell application "Finder"
        if (count of items of trash) > 0 then empty trash
    end tell"#;
    let mut cmd = Command::new("osascript");
    cmd.args(["-e", script]);
    let out = crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(10 * 60))?;
    if !out.success() {
        let err = out.stderr.trim().to_string();
        if err.contains("-1743") {
            anyhow::bail!("macOS has not allowed DevDisk to control Finder (System Settings → Privacy & Security → Automation)");
        }
        anyhow::bail!("Finder could not empty the Trash: {err}");
    }
    Ok(before.saturating_sub(trash_size_bytes()))
}

/// Ask for confirmation with a native dialog (for callers with no window,
/// i.e. the menu-bar item). Returns true only on an explicit "Empty Trash".
pub fn confirm_empty_trash_dialog() -> bool {
    let size = trash_size_bytes();
    let detail = if size > 0 {
        format!(" (about {:.1} GB)", size as f64 / 1e9)
    } else {
        String::new()
    };
    let script = format!(
        "display dialog {} with title \"DevDisk\" buttons {{\"Cancel\", \"Empty Trash\"}} default button \"Cancel\" cancel button \"Cancel\" with icon caution",
        applescript_quote(&format!(
            "Permanently erase everything in the Trash{detail}? This cannot be undone."
        ))
    );
    let mut cmd = Command::new("osascript");
    cmd.args(["-e", &script]);
    match crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(120)) {
        Ok(out) => out.success() && out.stdout.contains("Empty Trash"),
        Err(_) => false,
    }
}

/// Disk space used by this user's Trash on every drive — the same set Finder
/// empties. A drive macOS does not let us look into counts as 0.
pub fn trash_size_bytes() -> u64 {
    get_volumes().iter().map(|v| trash_size_on(&v.mount)).sum()
}

/// This user's Trash on one drive: ~/.Trash on the startup disk,
/// `<drive>/.Trashes/<uid>` elsewhere.
pub fn trash_size_on(mount: &str) -> u64 {
    let Some(home) = dirs::home_dir() else { return 0 };
    let dir = if mount == "/" {
        home.join(".Trash")
    } else {
        use std::os::unix::fs::MetadataExt;
        let Ok(meta) = std::fs::metadata(&home) else { return 0 };
        std::path::Path::new(mount).join(".Trashes").join(meta.uid().to_string())
    };
    if dir.is_dir() { crate::inventory::utils::dir_size(&dir) } else { 0 }
}

// ── Maintenance / optimize actions (native equivalents of `mo optimize`) ──────

/// Run a discrete, well-understood maintenance task. Each is safe, reversible
/// or self-healing. Those that need root show the administrator prompt.
pub fn run_maintenance(task: &str) -> Result<String> {
    match task {
        "quicklook" => {
            run_ok("qlmanage", &["-r", "cache"])?;
            Ok("Quick Look thumbnail cache reset — thumbnails rebuild automatically.".into())
        }
        "launchservices" => {
            run_ok(
                "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister",
                // `-kill` no longer exists; -f re-registers every app, -gc
                // drops entries of apps that are gone
                &["-gc", "-r", "-f", "-apps", "system,local,user"],
            )?;
            Ok("Launch Services database rebuilt — fixes wrong 'Open With' app associations.".into())
        }
        "dock" => {
            run_ok("killall", &["Dock"])?;
            Ok("Dock restarted.".into())
        }
        "finder" => {
            run_ok("killall", &["Finder"])?;
            Ok("Finder restarted.".into())
        }
        // Both need root, so they go through the administrator prompt.
        "dns" => as_admin("dns", "DNS cache reset."),
        "purge" => as_admin("memory", "Disk cache in memory purged."),
        other => anyhow::bail!("Unknown maintenance task: {other}"),
    }
}

fn as_admin(task: &str, done: &str) -> Result<String> {
    let report = admin::run(&[task.to_string()], false)?;
    match report.results.iter().find(|r| r.status == "failed") {
        Some(r) => anyhow::bail!("{}: {}", r.path, r.message),
        None => Ok(done.to_string()),
    }
}

fn run_ok(bin: &str, args: &[&str]) -> Result<()> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    let out = crate::proc::run_with_timeout(cmd, Duration::from_secs(180))?;
    if out.timed_out {
        anyhow::bail!("{bin} did not finish in time and was stopped");
    }
    if !out.success() {
        anyhow::bail!("{bin} failed: {}", out.stderr.trim());
    }
    Ok(())
}

/// Drop the file cache macOS keeps in memory. `purge` needs root, so this
/// shows the administrator prompt.
pub fn purge_memory() -> Result<()> {
    run_maintenance("purge").map(|_| ())
}

// ── Memory ────────────────────────────────────────────────────────────────────

fn get_memory_info() -> Result<MemoryInfo> {
    // Total RAM from sysctl
    let total: u64 =
        quick("sysctl", &["-n", "hw.memsize"]).and_then(|t| t.trim().parse().ok()).unwrap_or(0);

    // Page statistics from vm_stat
    let vm_str = quick("vm_stat", &[]).context("vm_stat gave no answer")?;

    // Determine the actual page size from the vm_stat header
    // "Mach Virtual Memory Statistics: (page size of 4096 bytes)"
    let page_size: u64 = vm_str
        .lines()
        .next()
        .and_then(|l| {
            let i = l.find("page size of")?;
            l[i..].split_whitespace().nth(3)?.parse().ok()
        })
        .unwrap_or(4096);

    let mut free_pages: u64 = 0;
    let mut active_pages: u64 = 0;
    let mut inactive_pages: u64 = 0;
    let mut wired_pages: u64 = 0;
    let mut speculative_pages: u64 = 0;
    let mut compressed_pages: u64 = 0;

    for line in vm_str.lines() {
        let mut parts = line.splitn(2, ':');
        let key = parts.next().unwrap_or("").trim();
        let val: u64 = parts
            .next()
            .unwrap_or("")
            .trim()
            .trim_end_matches('.')
            .parse()
            .unwrap_or(0);
        match key {
            "Pages free" => free_pages = val,
            "Pages active" => active_pages = val,
            "Pages inactive" => inactive_pages = val,
            "Pages wired down" => wired_pages = val,
            "Pages speculative" => speculative_pages = val,
            "Pages occupied by compressor" => compressed_pages = val,
            _ => {}
        }
    }

    let used = (active_pages + wired_pages + compressed_pages) * page_size;
    let free = (free_pages + speculative_pages) * page_size;
    let available = (free_pages + inactive_pages + speculative_pages) * page_size;
    let used_percent = if total > 0 {
        (used as f64 / total as f64) * 100.0
    } else {
        0.0
    };

    Ok(MemoryInfo {
        total,
        used,
        free,
        available,
        used_percent,
    })
}

// ── CPU ───────────────────────────────────────────────────────────────────────

fn get_cpu_usage() -> Result<f32> {
    // `top -l 2` — two samples; the FIRST sample is the since-boot average
    // (useless), only the second reflects current load. `-s 1` = 1s interval.
    let text = quick("top", &["-l", "2", "-s", "1", "-n", "0"]).context("top gave no answer")?;

    // Iterate in reverse so we hit the second (current) sample first
    for line in text.lines().rev() {
        if line.contains("CPU usage") || line.contains("CPU:") {
            // "CPU usage: X.XX% user, Y.YY% sys, Z.ZZ% idle"
            if let Some(idle_str) = line.split(',').find(|p| p.contains("idle")) {
                if let Some(pct) = idle_str
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.trim_end_matches('%').parse::<f32>().ok())
                {
                    return Ok((100.0 - pct).max(0.0).min(100.0));
                }
            }
        }
    }
    Ok(0.0)
}

// ── Full status (mole-style dashboard) ────────────────────────────────────────

/// Parse the rich `mo status --json` payload into the FullStatus contract.
/// Every field is optional-tolerant — mole's schema evolves between versions.
pub fn get_full_status() -> Result<crate::types::FullStatus> {
    use crate::types::*;
    let v = crate::mole::run_status_raw()?;

    let f = |x: &serde_json::Value| x.as_f64().unwrap_or(0.0);
    let u = |x: &serde_json::Value| x.as_u64().unwrap_or(0);
    let s = |x: &serde_json::Value| x.as_str().unwrap_or("").to_string();

    let hw = &v["hardware"];
    let cpu = &v["cpu"];
    let mem = &v["memory"];
    let th = &v["thermal"];

    // Volumes come from df (reliable, sees all external mounts), not mole —
    // mo status silently drops externally-mounted APFS volumes.
    let disks: Vec<VolumeInfo> = get_volumes();

    let network: Vec<NetInterface> = v["network"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|n| NetInterface {
                    name: s(&n["name"]),
                    rx_rate_mbs: f(&n["rx_rate_mbs"]),
                    tx_rate_mbs: f(&n["tx_rate_mbs"]),
                })
                .collect()
        })
        .unwrap_or_default();

    let top_processes: Vec<ProcInfo> = v["top_processes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .take(15)
                .map(|p| ProcInfo {
                    pid: u(&p["pid"]),
                    name: s(&p["name"]),
                    cpu: f(&p["cpu"]),
                    memory_bytes: u(&p["memory_bytes"]),
                })
                .collect()
        })
        .unwrap_or_default();

    let gpu = v["gpu"].as_array().and_then(|a| a.first().cloned()).unwrap_or_default();

    // ── Fallbacks: mole leaves these empty without sudo; we can do better ────
    // GPU utilization via IOAccelerator (no sudo needed on Apple Silicon)
    let mut gpu_usage = gpu["usage"].as_f64().unwrap_or(-1.0);
    if gpu_usage < 0.0 {
        gpu_usage = gpu_usage_ioreg().unwrap_or(-1.0);
    }

    // Memory pressure via sysctl when mole reports none
    let mut pressure = s(&mem["pressure"]);
    if pressure.is_empty() {
        pressure = memory_pressure_sysctl();
    }

    // Network rates via 2-sample netstat when mole reports all-zero
    let mut network = network;
    if network.iter().all(|n| n.rx_rate_mbs + n.tx_rate_mbs < 0.01) {
        if let Some((name, rx_rate_mbs, tx_rate_mbs)) = network_rates_netstat() {
            network = vec![NetInterface { name, rx_rate_mbs, tx_rate_mbs }];
        }
    }

    // Purgeable space: Finder-reported free (includes purgeable) − df free
    let purgeable = purgeable_bytes().unwrap_or(0);

    // Hardware sensors (sudoless): macmon temps/power + SMC fan
    let sens = sensors::read_sensors();

    Ok(FullStatus {
        health_score: v["health_score"].as_i64().unwrap_or(0) as i32,
        health_msg: s(&v["health_score_msg"]),
        uptime: s(&v["uptime"]),
        procs: u(&v["procs"]),
        hardware: HardwareInfo {
            model: s(&hw["model"]),
            cpu_model: s(&hw["cpu_model"]),
            total_ram: s(&hw["total_ram"]),
            os_version: s(&hw["os_version"]),
        },
        cpu: CpuStatus {
            usage: f(&cpu["usage"]),
            per_core: cpu["per_core"]
                .as_array()
                .map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect())
                .unwrap_or_default(),
            load1: f(&cpu["load1"]),
            core_count: u(&cpu["core_count"]),
        },
        gpu_name: s(&gpu["name"]),
        gpu_usage,
        memory: MemStatus {
            used: u(&mem["used"]),
            total: u(&mem["total"]),
            used_percent: f(&mem["used_percent"]),
            swap_used: u(&mem["swap_used"]),
            swap_total: u(&mem["swap_total"]),
            pressure,
        },
        thermal: ThermalStatus {
            // Prefer mole's values when present, else our sudoless sensors
            cpu_temp: if f(&th["cpu_temp"]) > 0.0 { f(&th["cpu_temp"]) } else { sens.cpu_temp.max(0.0) },
            gpu_temp: if f(&th["gpu_temp"]) > 0.0 { f(&th["gpu_temp"]) } else { sens.gpu_temp.max(0.0) },
            fan_speed: if f(&th["fan_speed"]) > 0.0 { f(&th["fan_speed"]) } else { sens.fan_rpm.max(0.0) },
            fan_count: if u(&th["fan_count"]) > 0 { u(&th["fan_count"]) } else { sens.fan_count },
        },
        disks,
        network,
        top_processes,
        trash_size: u(&v["trash_size"]),
        purgeable,
        ane_power_w: sens.ane_power_w,
        cpu_power_w: sens.cpu_power_w,
        gpu_power_w: sens.gpu_power_w,
        sys_power_w: sens.sys_power_w,
        sensors_source: sens.source,
    })
}

/// GPU "Device Utilization %" from IOAccelerator — works without sudo.
fn gpu_usage_ioreg() -> Option<f64> {
    let text = quick("ioreg", &["-r", "-d", "1", "-w", "0", "-c", "IOAccelerator"])?;
    for line in text.lines() {
        if let Some(idx) = line.find("\"Device Utilization %\"=") {
            let rest = &line[idx + "\"Device Utilization %\"=".len()..];
            let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            return num.parse().ok();
        }
    }
    None
}

/// Memory pressure level from the kernel (1=normal, 2=warning, 4=critical).
fn memory_pressure_sysctl() -> String {
    match quick("sysctl", &["-n", "kern.memorystatus_vm_pressure_level"]).as_deref().map(str::trim) {
        Some("1") => "Normal",
        Some("2") => "Warning",
        Some("4") => "Critical",
        _ => "",
    }
    .to_string()
}

/// Network throughput: two netstat samples 500 ms apart on the default-route
/// interface. Returns (iface, rx MB/s, tx MB/s) — the unit mole reports in.
fn network_rates_netstat() -> Option<(String, f64, f64)> {
    let iface = {
        let text = quick("route", &["get", "default"])?;
        text.lines()
            .find_map(|l| l.trim().strip_prefix("interface: ").map(|s| s.to_string()))?
    };

    let sample = |ifname: &str| -> Option<(u64, u64)> {
        let text = quick("netstat", &["-ib"])?;
        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            // Link-level row: Name Mtu <Link#N> [Address] Ipkts Ierrs Ibytes Opkts Oerrs Obytes
            if parts.first() == Some(&ifname) && parts.get(2).map(|s| s.starts_with("<Link")).unwrap_or(false) {
                // MAC address column is optional (e.g. lo0 has none)
                let (ib_idx, ob_idx) = if parts.len() >= 11 { (6, 9) } else { (5, 8) };
                let ib: u64 = parts.get(ib_idx)?.parse().ok()?;
                let ob: u64 = parts.get(ob_idx)?.parse().ok()?;
                return Some((ib, ob));
            }
        }
        None
    };

    let (rx0, tx0) = sample(&iface)?;
    std::thread::sleep(std::time::Duration::from_millis(500));
    let (rx1, tx1) = sample(&iface)?;

    // bytes per 0.5 s → MB/s
    let rate = |a: u64, b: u64| (b.saturating_sub(a) as f64) * 2.0 / 1e6;
    Some((iface, rate(rx0, rx1), rate(tx0, tx1)))
}

/// Purgeable storage = Finder-reported free space (includes purgeable)
/// minus filesystem-reported free space.
pub fn purgeable_bytes() -> Option<u64> {
    let finder = quick("osascript", &["-e", "tell application \"Finder\" to get free space of startup disk"])?;
    let finder_free: f64 = finder.trim().parse().ok()?;

    let text = quick("df", &["-k", "/"])?;
    let df_free: u64 = text
        .lines()
        .nth(1)?
        .split_whitespace()
        .nth(3)?
        .parse::<u64>()
        .ok()?
        * 1024;

    Some((finder_free as u64).saturating_sub(df_free))
}

/// Post a macOS user notification (no special entitlements needed).
pub fn notify(title: &str, body: &str) -> Result<()> {
    let script = format!(
        "display notification {} with title {}",
        applescript_quote(body),
        applescript_quote(title)
    );
    run_ok("osascript", &["-e", &script])
}

fn applescript_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Open the macOS Quick Look preview panel for a path.
pub fn quick_look(path: &str) -> Result<()> {
    // The path comes from the UI: it must be a real absolute path, so it can
    // never be read by qlmanage as an option.
    let p = std::path::Path::new(path);
    if !p.is_absolute() || std::fs::symlink_metadata(p).is_err() {
        anyhow::bail!("No such file: {path}");
    }
    let mut child = Command::new("qlmanage")
        .args(["-p", path])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("Failed to open Quick Look")?;
    // qlmanage runs until the panel closes — reap it so it does not linger
    // as a zombie process.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Functional: GPU utilization fallback must return a sane percentage
    /// on Apple Silicon (IOAccelerator is always present).
    #[test]
    fn gpu_ioreg_fallback_works() {
        let v = gpu_usage_ioreg();
        assert!(v.is_some(), "ioreg IOAccelerator returned nothing");
        let pct = v.unwrap();
        assert!((0.0..=100.0).contains(&pct), "GPU % out of range: {pct}");
    }

    /// Functional: memory pressure sysctl must map to a known label.
    #[test]
    fn memory_pressure_fallback_works() {
        let p = memory_pressure_sysctl();
        assert!(
            ["Normal", "Warning", "Critical", ""].contains(&p.as_str()),
            "unexpected pressure label: {p}"
        );
    }

    /// Functional: network sampling must find the default interface and
    /// return non-negative rates.
    #[test]
    fn network_rates_fallback_works() {
        if let Some((iface, rx, tx)) = network_rates_netstat() {
            assert!(!iface.is_empty());
            assert!(rx >= 0.0 && tx >= 0.0);
        }
        // No default route (offline) is acceptable — just must not panic.
    }

    /// Functional: stats collection end-to-end (memory, cpu parse, volumes).
    #[test]
    fn system_stats_work() {
        let stats = get_system_stats().expect("stats failed");
        assert!(stats.memory.total > 0, "total RAM must be > 0");
        assert!(!stats.volumes.is_empty(), "must find at least the boot volume");
        assert!(stats.volumes.iter().any(|v| v.mount == "/"));
    }
}

// ── Running apps ──────────────────────────────────────────────────────────────

/// Names of currently running .app bundles (GUI apps), derived from process
/// paths like "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".
/// Used to warn before cleaning caches of apps that are open.
pub fn get_running_apps() -> Result<Vec<String>> {
    let text = quick("ps", &["-axo", "comm"]).context("ps gave no answer")?;

    let mut names: Vec<String> = text
        .lines()
        .filter_map(|line| {
            // ".../<Name>.app/Contents/MacOS/<binary>" → "<Name>"
            let idx = line.find(".app/Contents/MacOS/")?;
            let head = &line[..idx];
            let name = head.rsplit('/').next()?;
            // Skip helper bundles nested inside other apps
            if head.matches(".app/").count() > 0 {
                return None;
            }
            Some(name.to_string())
        })
        .collect();

    names.sort();
    names.dedup();
    Ok(names)
}

// ── Volumes ───────────────────────────────────────────────────────────────────

/// Enumerate all real, user-relevant volumes directly from `df -k`.
/// This is the single source of truth — `mo status` misses externally-mounted
/// APFS volumes (e.g. /Volumes/Dev, /Volumes/Backup), so we never rely on it.
pub fn get_volumes() -> Vec<VolumeInfo> {
    let volumes = parse_df(&quick("df", &["-k"]).unwrap_or_default());
    let (mounts, backups) = artifacts::read_mounts();
    // Volumes macOS hides from Finder (Recovery, snapshots) are not places a
    // user keeps files: do not offer them as something to scan or clean.
    let hidden = hidden_mounts(&mounts);
    volumes
        .into_iter()
        .filter(|v| !hidden.contains(&v.mount))
        .map(|mut v| {
            let (role, note) = artifacts::volume_role(&v.mount, &mounts, &backups);
            v.role = role.into();
            v.note = note.into();
            v
        })
        .collect()
}

/// The startup disk alone. Unlike `get_volumes` it opens no other drive, so it
/// never waits for the user to answer a macOS permission pop-up.
pub fn startup_volume() -> Option<VolumeInfo> {
    parse_df(&quick("df", &["-k", "/"])?).into_iter().find(|v| v.mount == "/")
}

/// Mount points flagged `nobrowse` in `mount` output.
pub fn hidden_mount_points(mount_output: &str) -> Vec<String> {
    hidden_mounts(&artifacts::parse_mount(mount_output))
}

fn hidden_mounts(mounts: &[artifacts::Mount]) -> Vec<String> {
    mounts
        .iter()
        .filter(|m| m.point != "/" && m.flags.iter().any(|f| f == "nobrowse"))
        .map(|m| m.point.clone())
        .collect()
}

/// Parse `df -k` output.
///
/// Usage is computed as (total − available) / total, NOT from df's "Used"
/// column: on APFS the row for "/" is the small sealed system volume, whose
/// own "Used" is a few GB even when the disk it shares is completely full.
/// "Available" is the space actually left, shared by every volume in the
/// container, so it is the only honest figure.
pub fn parse_df(text: &str) -> Vec<VolumeInfo> {
    text.lines()
        .skip(1)
        .filter(|l| l.starts_with("/dev/"))
        .filter_map(|l| {
            let parts: Vec<&str> = l.split_whitespace().collect();
            if parts.len() < 9 {
                return None;
            }
            let total_kb: u64 = parts[1].parse().ok()?;
            let free_kb: u64 = parts[3].parse().ok()?;
            if total_kb == 0 {
                return None;
            }
            let free_kb = free_kb.min(total_kb);
            let total = total_kb * 1024;
            let free = free_kb * 1024;
            let used_percent = ((total_kb - free_kb) as f64 / total_kb as f64) * 100.0;
            let mount = parts[8..].join(" "); // mount points can contain spaces
            // Only the boot volume and real user-mounted volumes — hides
            // phantom APFS members like /System/Volumes/{Data,VM,Update,…}
            if mount != "/" && !mount.starts_with("/Volumes/") {
                return None;
            }
            let name = if mount == "/" {
                "Macintosh HD".to_string()
            } else {
                mount.trim_start_matches("/Volumes/").to_string()
            };
            // Skip tiny/system volumes and Time Machine
            if total < 1_000_000_000 || name.contains("com.apple.TimeMachine") {
                return None;
            }
            Some(VolumeInfo { name, mount, total, free, used_percent, role: String::new(), note: String::new() })
        })
        .collect()
}

#[cfg(test)]
mod volume_tests {
    use super::parse_df;

    /// Captured from a real APFS Mac whose disk was ~96% full. df's own
    /// "Used" for "/" is 13.7 GB of 239 GB (≈6%) — the trap this guards.
    const REAL_DF: &str = "\
Filesystem     1024-blocks      Used Available Capacity iused      ifree %iused  Mounted on
/dev/disk3s1s1   239362496  13763692   8376092    63%  486809   83760920    1%   /
devfs                  222       222         0   100%     770          0  100%   /dev
/dev/disk3s6     239362496   3146976   8376092    28%       3   83760920    0%   /System/Volumes/VM
/dev/disk1s2        512000      6164    494124     2%       1    4941240    0%   /System/Volumes/xarts
/dev/disk3s5     239362496 190908068   8376092    96% 3683545   83760920    4%   /System/Volumes/Data
map auto_home            0         0         0   100%       0          0     -   /System/Volumes/Data/home
/dev/disk5s1     500101120 233340140 266602800    47% 2863744 2666028000    0%   /Volumes/Mac
/dev/disk6s1     100000000  10000000  90000000    10%       1          1    0%   /Volumes/My Backup Disk
";

    #[test]
    fn boot_volume_usage_reflects_real_free_space() {
        let v = parse_df(REAL_DF);
        let boot = v.iter().find(|x| x.mount == "/").expect("boot volume");
        assert!(boot.used_percent > 95.0 && boot.used_percent < 98.0, "got {}", boot.used_percent);
        assert_eq!(boot.free, 8376092 * 1024);
        // free + used must add up to the total
        let used = boot.total - boot.free;
        assert!(((used as f64 / boot.total as f64) * 100.0 - boot.used_percent).abs() < 0.001);
    }

    #[test]
    fn the_startup_disk_is_found_without_the_others() {
        let v = super::startup_volume().expect("this Mac has a startup disk");
        assert_eq!(v.mount, "/");
        assert!(v.total > 0 && v.free <= v.total);
        // no role: finding one means opening the drive
        assert!(v.role.is_empty());
    }

    #[test]
    fn only_user_volumes_are_listed_and_spaces_in_names_survive() {
        let v = parse_df(REAL_DF);
        let mounts: Vec<&str> = v.iter().map(|x| x.mount.as_str()).collect();
        assert_eq!(mounts, vec!["/", "/Volumes/Mac", "/Volumes/My Backup Disk"]);
        assert_eq!(v[2].name, "My Backup Disk");
    }

    #[test]
    fn malformed_rows_are_ignored() {
        let junk = "Filesystem 1024-blocks Used Available Capacity iused ifree %iused Mounted on\n\
/dev/x abc def ghi 1% 1 1 1% /\n\
/dev/y 0 0 0 0% 0 0 0% /Volumes/Empty\n\
/dev/z 2000000 1 9999999999 0% 1 1 0% /Volumes/Liar\n\
short line\n";
        let v = parse_df(junk);
        assert_eq!(v.len(), 1);
        // "available" larger than the disk is clamped, never a negative usage
        assert_eq!(v[0].used_percent, 0.0);
        assert!(parse_df("").is_empty());
    }
}
