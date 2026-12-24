/// When an app was last opened, asked from Spotlight.

use std::path::Path;

/// "YYYY-MM-DD" of the last use, or of the bundle's own date if Spotlight
/// does not know. `mdls -raw` prints "YYYY-MM-DD HH:MM:SS +0000" or "(null)".
pub fn last_opened(app_path: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new("mdls");
    cmd.args(["-name", "kMDItemLastUsedDate", "-raw"]).arg(app_path);
    let raw = crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(5)).map(|o| o.stdout).unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.starts_with(|c: char| c.is_ascii_digit()) {
        return trimmed.get(..10).map(str::to_string);
    }
    super::utils::fmt_mtime(app_path)
}
