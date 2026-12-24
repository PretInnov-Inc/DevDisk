/// User settings — persisted at ~/.devdisk/settings.json.
/// Read on demand (cheap) so blocking and async code can both call `load()`.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // ── AI engine ─────────────────────────────────────────────────────────────
    /// Verdicts below this confidence are left for the user to decide.
    pub confidence_threshold: f32,
    pub assistant_uses_ai: bool,
    /// off · managed (LiteLLM run by DevDisk) · remote (a LiteLLM server)
    pub ai_mode: String,
    pub litellm_url: String,
    /// As LiteLLM names it: `provider/model`.
    pub ai_model: String,

    // ── Cleaning behaviour ────────────────────────────────────────────────────
    /// After a successful live clean, also empty the macOS Trash so the
    /// space is reclaimed immediately (opt-in; Trash-only is the safe default).
    pub empty_trash_after_clean: bool,

    // ── Scanning defaults ─────────────────────────────────────────────────────
    pub large_file_min_mb: u64,
    pub scan_root: String,

    // ── Alerts ────────────────────────────────────────────────────────────────
    /// Notify when the boot volume usage exceeds this percentage (0 = off).
    pub disk_alert_percent: f64,

    // ── Background ────────────────────────────────────────────────────────────
    /// Closing the window keeps DevDisk in the menu bar.
    pub keep_in_menu_bar: bool,
    pub open_at_login: bool,
    /// What the menu bar shows next to the icon: free · none
    pub menu_bar_text: String,
    /// Look for junk by itself (reads only) and say when it is worth cleaning:
    /// off · daily · weekly
    pub background_check: String,
    /// Tell the user from this many GB of junk on.
    pub junk_alert_gb: u64,

    // ── Updates ───────────────────────────────────────────────────────────────
    /// Ask for new versions by itself: off · daily · weekly
    pub update_check: String,
    /// What is then installed without asking: off · security · matters
    pub auto_update: String,
    /// The user's own choice per program: update id → always · never
    pub update_rules: BTreeMap<String, String>,

    // ── Look ──────────────────────────────────────────────────────────────────
    /// auto · light · dark
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            confidence_threshold: 0.8,
            assistant_uses_ai: false,
            ai_mode: "off".into(),
            litellm_url: String::new(),
            ai_model: String::new(),
            empty_trash_after_clean: false,
            large_file_min_mb: 100,
            scan_root: "~".into(),
            disk_alert_percent: 90.0,
            keep_in_menu_bar: true,
            open_at_login: true,
            menu_bar_text: "free".into(),
            background_check: "daily".into(),
            junk_alert_gb: 10,
            update_check: "daily".into(),
            auto_update: "matters".into(),
            update_rules: BTreeMap::new(),
            theme: "auto".into(),
        }
    }
}

fn settings_path() -> Result<PathBuf> {
    let home = dirs::home_dir().context("Cannot locate home dir")?;
    let dir = home.join(".devdisk");
    std::fs::create_dir_all(&dir).context("Cannot create ~/.devdisk")?;
    // The folder holds provider keys and the cleanup history — owner only.
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir.join("settings.json"))
}

/// Load settings; missing file or parse errors fall back to defaults
/// (never blocks app startup on a corrupt file).
pub fn load() -> Settings {
    let Ok(path) = settings_path() else { return Settings::default() };
    let Ok(content) = std::fs::read_to_string(&path) else { return Settings::default() };
    serde_json::from_str::<Settings>(&content).map(sanitize).unwrap_or_default()
}

/// Bring every value into its valid range. Settings arrive from the UI and
/// from a hand-editable file, so nothing here is assumed to be sensible.
pub fn sanitize(mut s: Settings) -> Settings {
    let d = Settings::default();
    s.confidence_threshold = if s.confidence_threshold.is_finite() {
        s.confidence_threshold.clamp(0.5, 1.0)
    } else {
        d.confidence_threshold
    };
    let one_of = |v: &mut String, allowed: &[&str], other: &str| {
        if !allowed.contains(&v.as_str()) {
            *v = other.into();
        }
    };
    one_of(&mut s.ai_mode, &["off", "managed", "remote"], "off");
    one_of(&mut s.menu_bar_text, &["free", "none"], "free");
    one_of(&mut s.background_check, &["off", "daily", "weekly"], "daily");
    one_of(&mut s.update_check, &["off", "daily", "weekly"], "daily");
    // an unreadable value must not switch installing on
    one_of(&mut s.auto_update, &["off", "security", "matters"], "off");
    s.update_rules.retain(|id, r| id.len() <= 400 && matches!(r.as_str(), "always" | "never"));
    one_of(&mut s.theme, &["auto", "light", "dark"], "auto");
    s.ai_model = s.ai_model.trim().chars().filter(|c| !c.is_control()).take(200).collect();
    s.litellm_url = s.litellm_url.trim().trim_end_matches('/').to_string();
    s.junk_alert_gb = s.junk_alert_gb.clamp(1, 1000);
    s.large_file_min_mb = s.large_file_min_mb.clamp(1, 1_000_000);
    s.disk_alert_percent = if s.disk_alert_percent.is_finite() {
        s.disk_alert_percent.clamp(0.0, 99.0)
    } else {
        d.disk_alert_percent
    };
    if s.scan_root.trim().is_empty() {
        s.scan_root = d.scan_root;
    }
    s
}

pub fn save(s: &Settings) -> Result<()> {
    save_to(&settings_path()?, s)
}

pub fn save_to(path: &std::path::Path, s: &Settings) -> Result<()> {
    write_private(path, &serde_json::to_string_pretty(&sanitize(s.clone())).context("Serialize settings")?)
}

/// Write atomically and privately: a temp file created 0600, then renamed
/// over the target — so a crash never leaves half a file, and what is in it
/// is never readable by other accounts, not even for an instant.
pub fn write_private(path: &std::path::Path, text: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("Create {}", tmp.display()))?;
    f.write_all(text.as_bytes())?;
    f.sync_all().ok();
    drop(f);
    std::fs::rename(&tmp, path).with_context(|| format!("Replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn saved_settings_are_private_and_round_trip() {
        let dir = std::env::temp_dir().join(format!("devdisk-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        // a pre-existing world-readable file must not stay that way
        std::fs::write(&file, "{}").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let mut s = Settings::default();
        s.ai_model = "chatgpt/x".into();
        save_to(&file, &s).unwrap();

        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let back: Settings = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(back.ai_model, "chatgpt/x");
        // no temp file left behind
        let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(leftovers.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn out_of_range_values_are_pulled_back() {
        let mut s = Settings::default();
        s.confidence_threshold = 0.0;       // would let every verdict through
        s.ai_mode = "evil".into();
        s.large_file_min_mb = 0;
        s.disk_alert_percent = f64::NAN;
        s.scan_root = "  ".into();
        s.auto_update = "everything".into();
        s.update_rules = [("a".to_string(), "never".to_string()), ("b".to_string(), "rm".to_string())].into();
        let s = sanitize(s);
        assert_eq!(s.confidence_threshold, 0.5);
        assert_eq!(s.ai_mode, "off");
        assert_eq!(s.large_file_min_mb, 1);
        assert_eq!(s.disk_alert_percent, 90.0);
        assert_eq!(s.scan_root, "~");
        assert_eq!((s.auto_update.as_str(), s.update_rules.len()), ("off", 1));
        assert_eq!(sanitize(Settings { confidence_threshold: f32::NAN, ..Settings::default() }).confidence_threshold, 0.8);
    }

    #[test]
    fn settings_of_older_versions_still_load() {
        let old = r#"{"confidence_threshold":0.7,"escalation_enabled":true,"escalation_provider":"codex","codex_model":"x","openai_api_key":"","large_file_min_mb":50}"#;
        let s = sanitize(serde_json::from_str(old).unwrap());
        assert_eq!((s.ai_mode.as_str(), s.large_file_min_mb, s.confidence_threshold), ("off", 50, 0.7));
        assert!(!serde_json::to_string(&s).unwrap().contains("codex"));
    }
}
