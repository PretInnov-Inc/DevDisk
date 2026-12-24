/// Apple Silicon fan control — minimal self-contained SMC client.
///
/// The `smc` crate's fan helpers use Intel-only keys ("FS! " bitmask), which
/// don't exist on Apple Silicon. AS fans use per-fan keys instead:
///   F{i}Md (ui8)  — 0 = macOS-managed (auto), 1 = forced
///   F{i}Tg (flt)  — target RPM when forced
///   F{i}Ac / F{i}Mn / F{i}Mx (flt) — actual / min / max RPM (read, sudoless)
///   FNum   (ui8)  — fan count
///
/// READS are unprivileged. WRITES require root — performed by re-running this
/// app's own binary (`devdisk fan-set …`) through the native macOS
/// administrator-password prompt (osascript "with administrator privileges").
///
/// SAFETY: only Auto / ≥60% / Max are exposed. Forcing a fan FASTER is always
/// thermally safe (worst case: noise). Forcing it slower is never offered.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::os::raw::c_void;

// ── IOKit FFI (layout mirrors AppleSMC's expected 80-byte struct) ─────────────

type KernReturn = i32;
type MachPort = *mut c_void;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(name: *const u8) -> *mut c_void;
    fn IOServiceGetMatchingService(master: MachPort, matching: *const c_void) -> MachPort;
    fn IOObjectRelease(object: MachPort) -> KernReturn;
    fn IOServiceOpen(service: MachPort, task: MachPort, conn_type: u32, conn: *mut MachPort) -> KernReturn;
    fn IOServiceClose(conn: MachPort) -> KernReturn;
    fn IOConnectCallStructMethod(
        conn: MachPort,
        selector: u32,
        input: *const c_void,
        input_cnt: usize,
        output: *mut c_void,
        output_cnt: *mut usize,
    ) -> KernReturn;
}
extern "C" {
    fn mach_task_self() -> MachPort;
}

const KERNEL_INDEX_SMC: u32 = 2;
const SMC_CMD_READ_KEY: u8 = 5;
const SMC_CMD_WRITE_KEY: u8 = 6;
const SMC_CMD_READ_KEYINFO: u8 = 9;

#[derive(Default, Copy, Clone)]
#[repr(C)]
struct SMCVersion {
    major: u8, minor: u8, build: u8, reserved: u8, release: u16,
}

#[derive(Default, Copy, Clone)]
#[repr(C)]
struct SMCPLimitData {
    version: u16, length: u16, cpu_plimit: u32, gpu_plimit: u32, mem_plimit: u32,
}

#[derive(Default, Copy, Clone)]
#[repr(C)]
struct SMCKeyInfoData {
    data_size: u32, data_type: u32, data_attributes: u8,
}

#[derive(Default, Copy, Clone)]
#[repr(C)]
struct SMCParam {
    key: u32,
    vers: SMCVersion,
    p_limit_data: SMCPLimitData,
    key_info: SMCKeyInfoData,
    result: u8,
    status: u8,
    selector: u8,
    data32: u32,
    bytes: [u8; 32],
}

fn fourcc(key: &str) -> u32 {
    let b = key.as_bytes();
    assert!(b.len() == 4, "SMC keys are 4 chars");
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

struct Smc(MachPort);

impl Smc {
    fn open() -> Result<Self> {
        unsafe {
            let service = IOServiceGetMatchingService(
                std::ptr::null_mut(),
                IOServiceMatching(b"AppleSMC\0".as_ptr()),
            );
            if service.is_null() {
                bail!("AppleSMC service not found");
            }
            let mut conn: MachPort = std::ptr::null_mut();
            let kr = IOServiceOpen(service, mach_task_self(), 0, &mut conn);
            IOObjectRelease(service);
            if kr != 0 {
                bail!("IOServiceOpen failed: {kr:#x}");
            }
            Ok(Smc(conn))
        }
    }

    fn call(&self, input: &SMCParam) -> Result<SMCParam> {
        let mut output = SMCParam::default();
        let mut out_size = std::mem::size_of::<SMCParam>();
        let kr = unsafe {
            IOConnectCallStructMethod(
                self.0,
                KERNEL_INDEX_SMC,
                input as *const _ as *const c_void,
                std::mem::size_of::<SMCParam>(),
                &mut output as *mut _ as *mut c_void,
                &mut out_size,
            )
        };
        if kr != 0 {
            // 0xE00002C1 = kIOReturnNotPrivileged
            if kr as u32 == 0xE000_02C1 {
                bail!("not privileged — SMC writes require administrator access");
            }
            bail!("SMC call failed: kr={kr:#x}");
        }
        if output.result == 132 {
            bail!("SMC key not found");
        }
        if output.result != 0 {
            bail!("SMC error result={}", output.result);
        }
        Ok(output)
    }

    fn key_info(&self, key: u32) -> Result<SMCKeyInfoData> {
        let mut input = SMCParam { key, selector: SMC_CMD_READ_KEYINFO, ..Default::default() };
        input.data32 = 0;
        Ok(self.call(&input)?.key_info)
    }

    fn read_f32(&self, key: &str) -> Result<f32> {
        let key = fourcc(key);
        let info = self.key_info(key)?;
        let input = SMCParam {
            key,
            key_info: SMCKeyInfoData { data_size: info.data_size, ..Default::default() },
            selector: SMC_CMD_READ_KEY,
            ..Default::default()
        };
        let out = self.call(&input)?;
        Ok(f32::from_le_bytes([out.bytes[0], out.bytes[1], out.bytes[2], out.bytes[3]]))
    }

    fn read_u8(&self, key: &str) -> Result<u8> {
        let key = fourcc(key);
        let info = self.key_info(key)?;
        let input = SMCParam {
            key,
            key_info: SMCKeyInfoData { data_size: info.data_size, ..Default::default() },
            selector: SMC_CMD_READ_KEY,
            ..Default::default()
        };
        Ok(self.call(&input)?.bytes[0])
    }

    fn write_f32(&self, key: &str, value: f32) -> Result<()> {
        let key = fourcc(key);
        let info = self.key_info(key)?;
        let mut bytes = [0u8; 32];
        bytes[..4].copy_from_slice(&value.to_le_bytes());
        let input = SMCParam {
            key,
            key_info: SMCKeyInfoData { data_size: info.data_size, ..Default::default() },
            selector: SMC_CMD_WRITE_KEY,
            bytes,
            ..Default::default()
        };
        self.call(&input).map(|_| ())
    }

    fn write_u8(&self, key: &str, value: u8) -> Result<()> {
        let key = fourcc(key);
        let info = self.key_info(key)?;
        let mut bytes = [0u8; 32];
        bytes[0] = value;
        let input = SMCParam {
            key,
            key_info: SMCKeyInfoData { data_size: info.data_size, ..Default::default() },
            selector: SMC_CMD_WRITE_KEY,
            bytes,
            ..Default::default()
        };
        self.call(&input).map(|_| ())
    }
}

impl Drop for Smc {
    fn drop(&mut self) {
        unsafe { IOServiceClose(self.0) };
    }
}

// ── Public API ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct FanState {
    pub count: u64,
    pub actual_rpm: f64,
    pub min_rpm: f64,
    pub max_rpm: f64,
    /// true when F0Md == 1 (forced target), false = macOS-managed
    pub forced: bool,
    /// 0–100, position of actual RPM between min and max
    pub load_percent: f64,
}

/// Sudoless read of full fan state (count, rpm, min/max, mode).
pub fn read_fan_state() -> Result<FanState> {
    let smc = Smc::open()?;
    let count = smc.read_u8("FNum")? as u64;
    if count == 0 {
        bail!("no fans");
    }
    let actual = smc.read_f32("F0Ac")? as f64;
    let min = smc.read_f32("F0Mn")? as f64;
    let max = smc.read_f32("F0Mx")? as f64;
    let forced = smc.read_u8("F0Md").map(|m| m != 0).unwrap_or(false);
    let load = if max > min {
        (((actual - min) / (max - min)) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    Ok(FanState {
        count,
        actual_rpm: actual,
        min_rpm: min,
        max_rpm: max,
        forced,
        load_percent: load,
    })
}

/// Root-only: apply a fan mode to ALL fans.
/// `percent` None = auto (macOS managed); Some(p) = force p% between min..max.
/// Refuses anything below 60% — forcing fans SLOWER is never safe.
pub fn apply_fan_mode(percent: Option<f64>) -> Result<String> {
    let smc = Smc::open()?;
    // SMC keys are 4 characters ("F0Md"…"F9Md"): more than 10 fans cannot be
    // addressed, and no Mac has them.
    let count = (smc.read_u8("FNum")? as u64).min(10);
    if count == 0 {
        bail!("no fans present");
    }

    match percent {
        None => {
            for i in 0..count {
                smc.write_u8(&format!("F{i}Md"), 0)
                    .with_context(|| format!("restore auto on fan {i}"))?;
            }
            Ok(format!("auto restored on {count} fan(s)"))
        }
        Some(p) => {
            if !(60.0..=100.0).contains(&p) {
                bail!("refusing to force fans below 60% — that could overheat the machine");
            }
            let mut msgs = Vec::new();
            for i in 0..count {
                let min = smc.read_f32(&format!("F{i}Mn"))? as f64;
                let max = smc.read_f32(&format!("F{i}Mx"))? as f64;
                let target = min + (max - min) * (p / 100.0);
                smc.write_u8(&format!("F{i}Md"), 1)
                    .with_context(|| format!("force mode on fan {i}"))?;
                smc.write_f32(&format!("F{i}Tg"), target as f32)
                    .with_context(|| format!("set target on fan {i}"))?;
                msgs.push(format!("fan {i} → {:.0} RPM", target));
            }
            Ok(msgs.join(", "))
        }
    }
}

/// Marker so we can restore Auto if the app exits while fans are forced.
pub fn forced_marker_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(".devdisk/fan-forced"))
}

/// Unprivileged side: request a fan mode change by re-running our own binary
/// as root through the native macOS administrator-password prompt.
/// mode: "auto" | "cool" (60%) | "max" (100%).
pub fn request_fan_mode(mode: &str) -> Result<String> {
    let arg = match mode {
        "auto" => "auto".to_string(),
        "cool" => "60".to_string(),
        "max" => "100".to_string(),
        other => bail!("unknown fan mode: {other}"),
    };

    let out = run_self_as_admin(
        &["fan-set", &arg],
        "DevDisk needs administrator access to change the fan speed. Auto mode will be restored when you switch back or quit.",
    )?;

    // Track forced state for auto-restore on exit
    if let Some(marker) = forced_marker_path() {
        if mode == "auto" {
            let _ = std::fs::remove_file(&marker);
        } else {
            if let Some(dir) = marker.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&marker, mode);
        }
    }

    Ok(out.trim().to_string())
}

/// Run this same program as root through macOS's administrator prompt and
/// return what it printed. The password goes to macOS, never to DevDisk.
pub fn run_self_as_admin(args: &[&str], prompt: &str) -> Result<String> {
    let exe = std::env::current_exe().context("cannot locate own binary")?;
    let exe = exe.canonicalize().context("cannot resolve own binary")?;
    // Whatever is at this path is about to run as root. Refuse if anyone
    // other than this user (or root) could have replaced it.
    if let Some(why) = elevation_risk(&exe, current_uid()) {
        bail!("Not available from this location: {why}. Move DevDisk to the Applications folder and reopen it.");
    }
    let script = admin_script(&exe.to_string_lossy(), args, prompt);
    let mut cmd = std::process::Command::new("/usr/bin/osascript");
    cmd.args(["-e", &script]);
    // generous: the clock also runs while the user types a password
    let out = crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(15 * 60))?;
    if !out.success() {
        if out.stderr.contains("-128") {
            bail!("Authorization cancelled");
        }
        bail!("{} failed: {}", args.first().unwrap_or(&""), out.stderr.trim());
    }
    Ok(out.stdout)
}

fn current_uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    dirs::home_dir()
        .and_then(|h| std::fs::metadata(h).ok())
        .map(|m| m.uid())
        .unwrap_or(u32::MAX)
}

/// Why `exe` must not be run with administrator rights, or None if it may.
///
/// The file and every folder above it must belong to `uid` or root and must
/// not be writable by group or others (a sticky folder such as /tmp is still
/// refused: the file's own owner could be someone else). Otherwise another
/// account on this Mac could swap the program between the check and the
/// password prompt and have its own code run as root.
pub fn elevation_risk(exe: &std::path::Path, uid: u32) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = match std::fs::symlink_metadata(exe) {
        Ok(m) => m,
        Err(_) => return Some("the program file cannot be read".into()),
    };
    if !meta.is_file() {
        return Some("the program path is not a regular file".into());
    }
    let mut node = Some(exe);
    while let Some(p) = node {
        // "/" and the system folders above the app are root-owned by macOS
        if p == std::path::Path::new("/") {
            break;
        }
        let m = match std::fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(_) => return Some(format!("{} cannot be inspected", p.display())),
        };
        if m.uid() != uid && m.uid() != 0 {
            return Some(format!("{} belongs to another account", p.display()));
        }
        // external volumes mounted "noowners" report every file as owned by
        // whoever asks, with whatever mode — nothing there can be trusted
        if m.mode() & 0o022 != 0 {
            // group-writable is normal for /Applications (admin group) and
            // /Volumes; tolerate it only on root-owned folders
            let root_owned_dir = m.is_dir() && m.uid() == 0 && m.mode() & 0o002 == 0;
            if !root_owned_dir {
                return Some(format!("{} can be modified by other accounts", p.display()));
            }
        }
        node = p.parent();
    }
    None
}

/// AppleScript that runs `<exe> <args…>` as root.
///
/// The executable path is passed through AppleScript's `quoted form of`, which
/// produces a single-quoted shell word. Building the shell line by hand would
/// let a path containing `$(…)`, backticks or quotes run arbitrary commands
/// with administrator rights.
fn admin_script(exe: &str, args: &[&str], prompt: &str) -> String {
    // Arguments are fixed words chosen by DevDisk ("fan-set", "60",
    // "system-logs") — still, allow nothing that means anything to a shell.
    let args: Vec<String> = args
        .iter()
        .map(|a| a.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect())
        .collect();
    format!(
        "do shell script (quoted form of {}) & \" {}\" with administrator privileges with prompt {}",
        applescript_string(exe),
        args.join(" "),
        applescript_string(prompt)
    )
}

/// An AppleScript string literal for arbitrary text.
fn applescript_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Best-effort Auto restore (app exit / startup leftover-marker cleanup).
/// Prompts for admin if needed; failures are swallowed — worst case the fan
/// keeps spinning faster than necessary, which is thermally safe.
pub fn restore_auto_if_forced() {
    let Some(marker) = forced_marker_path() else { return };
    if !marker.exists() {
        return;
    }
    let _ = request_fan_mode("auto");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Functional: full sudoless fan state on this Mac mini.
    #[test]
    fn fan_state_reads() {
        let st = read_fan_state().expect("fan state read failed");
        assert!(st.count >= 1);
        assert!(st.actual_rpm > 0.0 && st.actual_rpm < 10_000.0);
        assert!(st.max_rpm > st.min_rpm, "max must exceed min");
        assert!((0.0..=100.0).contains(&st.load_percent));
    }

    /// A hostile install path must reach the shell as ONE literal word.
    /// Runs the same quoting through a real (unprivileged) `do shell script`.
    #[test]
    fn exe_path_cannot_inject_shell_commands() {
        let canary = std::env::temp_dir().join(format!("devdisk-pwn-{}", std::process::id()));
        let _ = std::fs::remove_file(&canary);
        let c = canary.to_string_lossy();
        for evil in [
            format!("/Apps/$(touch {c})/DevDisk"),
            format!("/Apps/`touch {c}`/DevDisk"),
            format!("/Apps/\"; touch {c}; \"/DevDisk"),
            format!("/Apps/'; touch {c}; '/DevDisk"),
            "/Apps/back\\slash \"quote\" it's/DevDisk".to_string(),
        ] {
            // same quoting as admin_script, but echoing instead of executing
            let script = format!("do shell script \"printf %s \" & (quoted form of {})", applescript_string(&evil));
            let out = std::process::Command::new("osascript").args(["-e", &script]).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n'), evil, "path was altered by the shell");
            assert!(!canary.exists(), "INJECTION: the shell executed part of the path {evil}");
        }
        // and the real script is built with that quoting, with a clean argument
        let s = admin_script(
            "/Applications/Dev Disk.app/Contents/MacOS/devdisk",
            &["fan-set", "60; rm -rf /"],
            "say \"why\"",
        );
        assert!(s.contains("quoted form of \"/Applications/Dev Disk.app/Contents/MacOS/devdisk\""));
        assert!(s.contains("\" fan-set 60rm-rf\""), "{s}");
        assert!(!s.contains("rm -rf") && !s.contains(';'));
        assert!(s.ends_with(r#"with prompt "say \"why\"""#), "{s}");
    }

    #[test]
    fn elevation_is_refused_when_someone_else_could_swap_the_program() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = std::env::temp_dir().join(format!("devdisk-elev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app")).unwrap();
        let dir = dir.canonicalize().unwrap();
        let exe = dir.join("app/devdisk");
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        let chmod = |p: &std::path::Path, mode: u32| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        chmod(&exe, 0o755);
        chmod(&dir.join("app"), 0o755);
        chmod(&dir, 0o755);
        let uid = std::fs::metadata(&exe).unwrap().uid();

        // a private, tidy location is fine
        assert_eq!(elevation_risk(&exe, uid), None);
        // world- or group-writable program file
        chmod(&exe, 0o757);
        assert!(elevation_risk(&exe, uid).is_some());
        chmod(&exe, 0o775);
        assert!(elevation_risk(&exe, uid).is_some());
        chmod(&exe, 0o755);
        // a writable folder anywhere above it: the file could be replaced
        chmod(&dir.join("app"), 0o777);
        assert!(elevation_risk(&exe, uid).is_some());
        chmod(&dir.join("app"), 0o755);
        chmod(&dir, 0o775);
        assert!(elevation_risk(&exe, uid).is_some());
        chmod(&dir, 0o755);
        // owned by a different account
        assert!(elevation_risk(&exe, uid + 1).is_some());
        // not a regular file / missing / a symlink to one
        assert!(elevation_risk(&dir.join("app"), uid).is_some());
        assert!(elevation_risk(&dir.join("nope"), uid).is_some());
        std::os::unix::fs::symlink(&exe, dir.join("link")).unwrap();
        assert!(elevation_risk(&dir.join("link"), uid).is_some());
        // a shared scratch folder is never acceptable
        let tmp = std::path::Path::new("/private/tmp/devdisk-elev-probe");
        std::fs::write(tmp, b"x").unwrap();
        assert!(elevation_risk(tmp, uid).is_some(), "/tmp is writable by everyone");
        let _ = std::fs::remove_file(tmp);
        assert_eq!(elevation_risk(&exe, uid), None, "restored to tidy → allowed again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Safety: sub-60% force must be refused even before touching SMC mode.
    #[test]
    fn refuses_slow_force() {
        let err = apply_fan_mode(Some(30.0));
        assert!(err.is_err(), "must refuse forcing fans below 60%");
    }

    /// Safety: unprivileged writes must FAIL (we're not root in tests) —
    /// proves reads don't accidentally have write side-effects.
    #[test]
    fn unprivileged_write_fails() {
        let smc = Smc::open().expect("open");
        let cur = smc.read_u8("F0Md").unwrap_or(0);
        let res = smc.write_u8("F0Md", cur); // write same value — harmless if it lands
        assert!(res.is_err(), "SMC write should require privileges");
    }
}
