/// Shared inventory and verdict types — the §3.4 contract.
/// All sizes are bytes. All dates are "YYYY-MM-DD" strings.

use serde::{Deserialize, Serialize};

// ── Inventory contract ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inventory {
    pub scanned_at: String,
    pub volumes: Vec<VolumeInfo>,
    pub toolchains: Vec<ToolchainEntry>,
    pub app_caches: Vec<AppCacheEntry>,
    /// Xcode build data, device support files and simulators.
    #[serde(default)]
    pub xcode: Vec<CleanableEntry>,
    pub project_artifacts: Vec<ProjectArtifact>,
    pub orphans: Vec<OrphanEntry>,
    pub unknown: Vec<UnknownEntry>,
    /// Parts of the scan that could not be done, in plain words.
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeInfo {
    pub name: String,
    pub mount: String,
    pub total: u64,
    pub free: u64,
    pub used_percent: f64,
    /// "startup" | "data" | "backup" | "read-only" | "locked"
    #[serde(default)]
    pub role: String,
    /// Why DevDisk leaves this drive alone (empty = it does not).
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolchainEntry {
    pub tool: String,
    pub root: String,
    pub size: u64,
    pub size_source: String, // "mole" | "stat"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
    pub subdirs: Vec<SubdirEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubdirEntry {
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppCacheEntry {
    pub name: String,
    pub root: String,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redownload_cost: Option<String>,
    /// Why this should wait: its app is open, or something works inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_use: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectArtifact {
    pub path: String,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub regen_hint: Option<String>,
    /// Day of the most recent change seen in the PROJECT (not just this folder).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    /// The project was worked on recently. Its build output is still valid
    /// to remove, but it is never pre-selected: the project may be open or
    /// running right now.
    #[serde(default)]
    pub active: bool,
    /// A process is working in this project right now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_use: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrphanEntry {
    pub path: String,
    pub size: u64,
    pub owner_app_present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnknownEntry {
    pub path: String,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
}

// ── AI verdict types ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Verdict {
    pub id: String,
    /// "regenerable" | "rebuildable" | "cache" | "model-weights" | "config" | "risky" | "unknown"
    pub category: String,
    /// "safe" | "confirm" | "keep"
    pub safety: String,
    pub reclaim: u64,
    pub regen: String,
    pub reason: String,
    pub confidence: f32,
    /// What the model itself recommended ("safe" | "confirm" | "keep"),
    /// before DevDisk's safety policy was applied to `safety`.
    #[serde(default)]
    pub ai_safety: String,
    /// The model confidently recommends removing this, but policy holds it
    /// for review. Shown as an "AI suggests" hint — never pre-selected.
    #[serde(default)]
    pub suggested: bool,
}

// ── Actions ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Action {
    pub id: String,
    pub path: String,
    pub action_type: ActionType,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionType {
    Clean,
}

/// What happened to one requested item. The UI must use this — never the
/// request list — to decide what was actually removed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ItemResult {
    pub id: String,
    pub path: String,
    /// "trashed"     — moved to the Trash and verified gone from its location
    /// "would_trash" — preview only, nothing touched
    /// "blocked"     — refused by the safety guard
    /// "missing"     — no longer exists
    /// "covered"     — inside another selected folder (or selected twice)
    /// "failed"      — the system refused or the item is still there
    pub status: String,
    pub message: String,
    pub size: u64,
    /// Where it is in the Trash, for Put Back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExecReport {
    pub dry_run: bool,
    pub actions_attempted: usize,
    /// Kept for compatibility; always 0 for clean actions.
    pub removed: u32,
    /// Items moved to the Trash (or that would be, in a preview).
    pub trashed: u32,
    /// Missing or covered items — nothing needed doing.
    pub skipped: u32,
    /// Blocked by the guard + genuine failures.
    pub failed: u32,
    /// Of `failed`, how many were refused by the safety guard.
    #[serde(default)]
    pub blocked: u32,
    /// Sum of the sizes of the items that were (or would be) moved to the
    /// Trash. Disk space is only reclaimed once the Trash is emptied.
    pub freed_bytes: u64,
    pub mole_output: String,
    /// One entry per requested item, in request order.
    #[serde(default)]
    pub results: Vec<ItemResult>,
    /// Non-fatal problems the user should know about (e.g. log not written).
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// One duplicate group as confirmed by the user: at least one copy to keep,
/// and the copies to remove. The backend re-verifies all of it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DupRemoval {
    pub keep: Vec<String>,
    pub remove: Vec<String>,
}

// ── System scan ───────────────────────────────────────────────────────────────

/// A single cleanable file/directory with a human label.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanableEntry {
    pub id: String,   // unique = path
    pub path: String,
    pub label: String,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    /// Set when removing this is NOT freely reversible (irreplaceable data,
    /// not regenerated automatically). Such entries are never pre-selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caution: Option<String>,
    /// Why this should wait: its app is open, or something works inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_use: Option<String>,
}

/// What was found on one connected drive (or why it was left alone).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveReport {
    pub volume: VolumeInfo,
    pub caches: Vec<CleanableEntry>,
    pub installers: Vec<CleanableEntry>,
    pub partial_downloads: Vec<CleanableEntry>,
    pub temp_files: Vec<CleanableEntry>,
    /// This user's Trash on this drive.
    pub trash_size: u64,
    /// Everything listed above, without the Trash.
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrivesScanResult {
    pub drives: Vec<DriveReport>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemScanResult {
    pub crash_reports: Vec<CleanableEntry>,
    pub system_logs: Vec<CleanableEntry>,
    /// Caches of ordinary apps (browsers and developer tools are elsewhere).
    pub app_caches: Vec<CleanableEntry>,
    pub ios_backups: Vec<CleanableEntry>,
    pub temp_files: Vec<CleanableEntry>,
    pub total: u64,
}

// ── User scan ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LargeFileEntry {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub file_type: String,  // "video"|"image"|"archive"|"document"|"app"|"vm"|"other"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_accessed: Option<String>,
    /// Set when the file belongs to an app's private data — removing it may
    /// break that app or lose data the app manages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caution: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserScanResult {
    pub downloads: Vec<LargeFileEntry>,
    /// Installer files (.dmg/.pkg/.iso/.xip) — mole's `installer` feature.
    #[serde(default)]
    pub installers: Vec<LargeFileEntry>,
    pub browser_caches: Vec<CleanableEntry>,
    pub mail_downloads: Vec<CleanableEntry>,
    pub ios_photo_cache: Vec<CleanableEntry>,
    pub trash_size: u64,
    pub total: u64,
}

// ── Large files scan ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LargeFilesScanResult {
    pub files: Vec<LargeFileEntry>,
    pub total_size: u64,
    pub min_size_mb: u64,
    pub root: String,
}

// ── Duplicates ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub hash: String,
    pub name: String,
    pub size_each: u64,
    pub count: usize,
    /// Space that removing every removable extra copy would free.
    pub total_waste: u64,
    /// Every copy, in the same order as `copies`.
    pub paths: Vec<String>,
    /// Where each copy lives and whether it may be removed.
    #[serde(default)]
    pub copies: Vec<DupCopy>,
}

/// One copy of a duplicated file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DupCopy {
    pub path: String,
    /// "user" | "hidden" | "library" | "package" | "cloud"
    pub area: String,
    /// Some(reason) = shown for reference only; DevDisk will not remove it.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub locked: Option<String>,
    /// Some(note) = removable, but never selected automatically.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub caution: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateScanResult {
    pub groups: Vec<DuplicateGroup>,
    pub total_waste: u64,
    pub files_scanned: u64,
    pub root: String,
    /// Groups whose every copy is in a protected place (inside apps, photo
    /// libraries, iCloud…): found, but nothing in them can be removed.
    #[serde(default)]
    pub protected_only_groups: u64,
}

// ── Disk tree ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskTreeNode {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub children: Vec<DiskTreeNode>,
}

// ── System stats (memory + CPU) ───────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryInfo {
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub available: u64,
    pub used_percent: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemStats {
    pub memory: MemoryInfo,
    pub cpu_usage: f32,
    pub volumes: Vec<VolumeInfo>,
}

/// System health snapshot (sourced from `mo status --json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthInfo {
    pub health_score: i32,
    pub health_msg: String,
    pub uptime: String,
    pub trash_size: u64,
    pub swap_used: u64,
    pub swap_total: u64,
}

// ── Full status (mole-style status dashboard) ─────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullStatus {
    pub health_score: i32,
    pub health_msg: String,
    pub uptime: String,
    pub procs: u64,
    pub hardware: HardwareInfo,
    pub cpu: CpuStatus,
    pub gpu_name: String,
    /// -1 = unavailable
    pub gpu_usage: f64,
    pub memory: MemStatus,
    pub thermal: ThermalStatus,
    pub disks: Vec<VolumeInfo>,
    pub network: Vec<NetInterface>,
    pub top_processes: Vec<ProcInfo>,
    pub trash_size: u64,
    /// Purgeable storage (Finder free − filesystem free), bytes.
    pub purgeable: u64,
    /// Apple Neural Engine power draw in watts (-1 = unavailable).
    pub ane_power_w: f64,
    pub cpu_power_w: f64,
    pub gpu_power_w: f64,
    pub sys_power_w: f64,
    /// Which sensor sources delivered data: "macmon+smc" | "smc" | "" …
    pub sensors_source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HardwareInfo {
    pub model: String,
    pub cpu_model: String,
    pub total_ram: String,
    pub os_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CpuStatus {
    pub usage: f64,
    pub per_core: Vec<f64>,
    pub load1: f64,
    pub core_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MemStatus {
    pub used: u64,
    pub total: u64,
    pub used_percent: f64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub pressure: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ThermalStatus {
    pub cpu_temp: f64,
    pub gpu_temp: f64,
    pub fan_speed: f64,
    pub fan_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetInterface {
    pub name: String,
    pub rx_rate_mbs: f64,
    pub tx_rate_mbs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcInfo {
    pub pid: u64,
    pub name: String,
    pub cpu: f64,
    pub memory_bytes: u64,
}

// ── Restore log ───────────────────────────────────────────────────────────────

/// One past cleanup session — from DevDisk's own log or `mo history --json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreEntry {
    pub command: String,
    /// RFC 3339 with offset, whatever the source wrote.
    pub started_at: String,
    pub ended_at: String,
    pub size: String,
    pub operation_count: u32,
    pub actions: RestoreActions,
    /// "devdisk" | "mole"
    #[serde(default)]
    pub source: String,
    /// What was moved to the Trash (DevDisk sessions only).
    #[serde(default)]
    pub paths: Vec<LoggedPath>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoggedPath {
    pub path: String,
    #[serde(default)]
    pub size: u64,
    /// Where it went in the Trash (not recorded by older versions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash: Option<String>,
    /// Worked out when the history is read: can it be put back now?
    #[serde(default)]
    pub restorable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreActions {
    pub removed: u32,
    pub trashed: u32,
    pub skipped: u32,
    pub failed: u32,
    pub rebuilt: u32,
    pub other: u32,
}
