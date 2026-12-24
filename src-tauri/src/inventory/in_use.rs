/// What is running right now — so a scan never pre-selects, and a clean never
/// takes, something a live process depends on.
///
/// Two facts are collected, both without special privileges:
///   * every file and working folder this user's processes hold open
///     (`lsof`): a dev server's project, the environment a Python service
///     loaded its libraries from, a browser's cache;
///   * the running applications and their bundle ids (`lsappinfo`).
///
/// Failing to collect them yields an empty snapshot. Callers therefore treat
/// it as an extra reason to hold back, never as proof that nothing is running.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(20);
/// Scans that run side by side share one look.
const FRESH: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
struct Held {
    program: String,
    path: PathBuf,
    /// The process works in this folder (as opposed to having a file open).
    cwd: bool,
}

#[derive(Debug, Clone, Default)]
pub struct InUse {
    held: Vec<Held>,
    /// (display name, bundle id)
    apps: Vec<(String, String)>,
}

static LAST: Mutex<Option<(Instant, Arc<InUse>)>> = Mutex::new(None);

/// A look that is at most a few seconds old. For scans.
pub fn snapshot() -> Arc<InUse> {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, seen)) = last.as_ref() {
        if at.elapsed() < FRESH {
            return seen.clone();
        }
    }
    let seen = Arc::new(look());
    *last = Some((Instant::now(), seen.clone()));
    seen
}

/// Look right now. For the moment before something is removed.
pub fn look() -> InUse {
    let uid = dirs::home_dir()
        .and_then(|h| std::fs::metadata(h).ok())
        .map(|m| std::os::unix::fs::MetadataExt::uid(&m));
    let mut lsof = Command::new("/usr/sbin/lsof");
    lsof.args(["-w", "-Fcfn"]);
    if let Some(uid) = uid {
        lsof.args(["-u", &uid.to_string()]);
    }
    let mut info = Command::new("/usr/bin/lsappinfo");
    info.arg("list");
    let text = |cmd| crate::proc::run_with_timeout(cmd, TIMEOUT).map(|o| o.stdout).unwrap_or_default();
    InUse { held: parse_lsof(&text(lsof)), apps: parse_lsappinfo(&text(info)) }
}

/// `lsof -Fcfn`: one field per line — p<pid>, c<command>, f<descriptor>, n<name>.
/// Files of macOS itself are left out; nothing there can be cleaned anyway.
fn parse_lsof(text: &str) -> Vec<Held> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let (mut program, mut cwd) = (String::new(), false);
    for line in text.lines() {
        if let Some(c) = line.strip_prefix('c') {
            program = c.to_string();
        } else if let Some(f) = line.strip_prefix('f') {
            cwd = f == "cwd";
        } else if let Some(n) = line.strip_prefix('n') {
            let system = ["/System/", "/usr/", "/dev/", "/private/var/db/"].iter().any(|s| n.starts_with(s));
            if n.starts_with('/') && !system && seen.insert((program.clone(), n.to_string(), cwd)) {
                out.push(Held { program: program.clone(), path: PathBuf::from(n), cwd });
            }
        }
    }
    out
}

/// `lsappinfo list`: ` 7) "Finder" ASN:…` followed by `bundleID="com.apple.finder"`.
fn parse_lsappinfo(text: &str) -> Vec<(String, String)> {
    let quoted = |s: &str| s.split('"').nth(1).map(str::to_string);
    let mut out = Vec::new();
    let mut name = String::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.contains(" ASN:") && t.contains(") \"") {
            name = quoted(t).unwrap_or_default();
        } else if let Some(rest) = t.strip_prefix("bundleID=") {
            if let Some(id) = quoted(rest) {
                out.push((name.clone(), id));
            }
        }
    }
    out
}

impl InUse {
    /// Is a program of this name running (as this user)?
    pub fn running(&self, program: &str) -> bool {
        self.held.iter().any(|h| h.program == program)
    }

    /// The program that works in `folder`, or has something inside it open.
    pub fn holder(&self, folder: &Path) -> Option<&str> {
        self.held
            .iter()
            .find(|h| h.path != Path::new("/") && h.path.starts_with(folder))
            .map(|h| h.program.as_str())
    }

    /// The running app a cache or data folder of this name belongs to.
    pub fn app_owning(&self, folder_name: &str) -> Option<&str> {
        let plain = folder_name.to_lowercase();
        self.apps
            .iter()
            .find(|(name, id)| {
                crate::actions::named_after_bundle(folder_name, id)
                    || (!name.is_empty() && name.to_lowercase() == plain)
            })
            .map(|(name, id)| if name.is_empty() { id.as_str() } else { name.as_str() })
    }

    /// One sentence for the UI when `path` should be left alone for now.
    pub fn reason(&self, path: &Path) -> Option<String> {
        if let Some(program) = self.holder(path) {
            return Some(format!("{program} is using it right now"));
        }
        let name = path.file_name()?.to_string_lossy().to_string();
        self.app_owning(&name).map(|app| format!("{app} is open"))
    }

    /// Same, for build output: a process at work in the project around it
    /// counts too, even if it has no build file open this very moment.
    pub fn project_reason(&self, artifact: &Path) -> Option<String> {
        if let Some(program) = self.holder(artifact) {
            return Some(format!("{program} is using it right now"));
        }
        let project = artifact.parent()?;
        self.held
            .iter()
            .find(|h| h.cwd && h.path.starts_with(project))
            .map(|h| format!("{} is running in this project", h.program))
    }

    #[cfg(test)]
    pub fn fake(cwds: &[(&str, &str)], apps: &[(&str, &str)]) -> Self {
        InUse {
            held: cwds
                .iter()
                .map(|(c, p)| Held { program: c.to_string(), path: PathBuf::from(p), cwd: true })
                .collect(),
            apps: apps.iter().map(|(n, i)| (n.to_string(), i.to_string())).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_output_is_parsed() {
        let held = parse_lsof(
            "p11\ncnode\nfcwd\nn/Volumes/Mac/shop\nftxt\nn/usr/lib/dyld\np12\ncpython3\nfcwd\nn/\nf9\nn/v/lib.so\np13\ncnode\nfcwd\nn/Volumes/Mac/shop\n",
        );
        let short: Vec<_> = held.iter().map(|h| (h.program.as_str(), h.path.to_str().unwrap(), h.cwd)).collect();
        assert_eq!(short, vec![("node", "/Volumes/Mac/shop", true), ("python3", "/", true), ("python3", "/v/lib.so", false)]);
        let apps = parse_lsappinfo(
            " 1) \"Google Chrome\" ASN:0x0-0x1b01b: \n    bundleID=\"com.google.Chrome\"\n    bundle path=\"/Applications/Google Chrome.app\"\n 2) \"x\" ASN:0x0-0x2:\n    bundleID=[ NULL ] \n",
        );
        assert_eq!(apps, vec![("Google Chrome".to_string(), "com.google.Chrome".to_string())]);
        assert!(parse_lsof("").is_empty() && parse_lsappinfo("garbage").is_empty());
    }

    #[test]
    fn folders_are_matched_by_whole_components_and_exact_ids() {
        assert!(InUse::fake(&[("cfprefsd", "/")], &[]).holder(Path::new("/")).is_none(), "\"/\" says nothing");
        let u = InUse::fake(&[("node", "/v/shop/api")], &[("Chrome", "com.google.Chrome")]);
        assert_eq!(u.holder(Path::new("/v/shop")), Some("node"));
        assert_eq!(u.holder(Path::new("/v/sho")), None);
        assert_eq!(u.holder(Path::new("/v/shop/api/node_modules")), None);
        assert!(u.project_reason(Path::new("/v/shop/api/node_modules")).is_some());
        assert!(u.project_reason(Path::new("/v/blog/node_modules")).is_none());
        assert!(u.reason(Path::new("/h/Library/Caches/com.google.Chrome")).is_some());
        assert!(u.reason(Path::new("/h/Library/Caches/com.google.Chrome.canary2")).is_some());
        assert!(u.reason(Path::new("/h/Library/Caches/com.google.Chromecast")).is_none());
    }

    /// A service that loaded libraries from an environment is using it, even
    /// if it was started somewhere else.
    #[test]
    fn an_open_file_marks_the_environment_but_not_the_project_next_door() {
        let u = InUse { held: parse_lsof("cpython3\nfcwd\nn/\nf7\nn/v/shop/venv/lib/x.so\n"), apps: vec![] };
        assert!(u.project_reason(Path::new("/v/shop/venv")).is_some());
        assert!(u.project_reason(Path::new("/v/shop/dist")).is_none());
    }

    #[test]
    fn a_live_snapshot_sees_this_very_test() {
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert!(snapshot().holder(&here).is_some());
    }
}
