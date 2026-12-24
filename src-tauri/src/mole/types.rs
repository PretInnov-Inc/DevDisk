/// Raw types for mole JSON output — kept separate from the inventory contract.
/// These are deserialization targets; the inventory module normalises them.

use serde::{Deserialize, Serialize};

// ── mo analyze --json ─────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct MoleEntry {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
}

#[derive(Debug, Deserialize)]
pub struct MoleLargeFile {
    pub name: String,
    pub path: String,
    pub size: u64,
}

/// Only `entries` is essential. Everything else is defaulted so a mole
/// release that renames or drops a summary field cannot break scanning.
#[derive(Debug, Deserialize)]
pub struct MoleAnalyzeResult {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub entries: Vec<MoleEntry>,
    #[serde(default)]
    pub large_files: Vec<MoleLargeFile>,
    #[serde(default)]
    pub total_size: u64,
    #[serde(default)]
    pub total_files: u64,
}

// ── mo status --json ──────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct MoleStatus {
    #[serde(default)]
    pub collected_at: String,
    #[serde(default)]
    pub disks: Vec<MoleDisk>,
    #[serde(default)]
    pub health_score: i32,
    #[serde(default)]
    pub health_score_msg: Option<String>,
    #[serde(default)]
    pub uptime: Option<String>,
    #[serde(default)]
    pub trash_size: Option<u64>,
    #[serde(default)]
    pub memory: Option<MoleMemory>,
}

#[derive(Debug, Deserialize)]
pub struct MoleMemory {
    #[serde(default)]
    pub swap_used: u64,
    #[serde(default)]
    pub swap_total: u64,
}

#[derive(Debug, Deserialize)]
pub struct MoleDisk {
    #[serde(default)]
    pub mount: String,
    #[serde(default)]
    pub used: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub used_percent: f64,
    #[serde(default)]
    pub fstype: String,
    #[serde(default)]
    pub external: bool,
}

// ── mo history --json ─────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct MoleHistory {
    #[serde(default)]
    pub sessions: Vec<MoleSession>,
    #[serde(default)]
    pub deletions: Vec<serde_json::Value>,
}

/// Timestamps are LOCAL time without an offset ("2026-11-13 00:39:44").
#[derive(Debug, Deserialize, Serialize)]
pub struct MoleSession {
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub ended_at: String,
    #[serde(default)]
    pub items: u32,
    #[serde(default)]
    pub size: String,
    #[serde(default)]
    pub operation_count: u32,
    #[serde(default)]
    pub actions: MoleSessionActions,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct MoleSessionActions {
    #[serde(default)]
    pub removed: u32,
    #[serde(default)]
    pub trashed: u32,
    #[serde(default)]
    pub skipped: u32,
    #[serde(default)]
    pub failed: u32,
    #[serde(default)]
    pub rebuilt: u32,
    #[serde(default)]
    pub other: u32,
}
