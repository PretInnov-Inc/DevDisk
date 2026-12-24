/// Dev-tool cache flush center — runs each tool's OFFICIAL cache-clean
/// command (npm cache clean, pip cache purge, brew cleanup, …) instead of
/// blindly deleting directories. Tools whose caches are plain dirs with no
/// clean command (nvm, gradle, cargo registry, …) are moved to Trash.

use anyhow::{Context, Result};
use serde::Serialize;
use std::path::PathBuf;

// ── Public types ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct ToolCache {
    pub id: String,
    pub name: String,
    pub icon: String,
    /// Tool binary found (for command-based flushes) or cache dir exists.
    pub installed: bool,
    pub cache_path: String,
    pub cache_size: u64,
    /// "command" = official CLI clean · "trash" = move cache dir to Trash
    pub method: String,
    /// Human-readable description of what flushing runs/does.
    pub action_label: String,
    /// Set when the flush removes more than a rebuildable cache. Such tools
    /// are never part of "Flush All" and need their own confirmation.
    pub caution: Option<String>,
    /// Why this should wait: the tool or its app is running right now.
    pub in_use: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FlushResult {
    pub id: String,
    pub ok: bool,
    pub dry_run: bool,
    /// Space really freed. None = the tool did not say and cannot be measured.
    pub freed_bytes: Option<u64>,
    /// Moved to the Trash: freed only once the Trash is emptied.
    pub trashed_bytes: u64,
    pub output: String,
}

// ── Tool table ────────────────────────────────────────────────────────────────

enum Flush {
    /// Run `bin args…` (official clean command)
    Cmd(&'static str, &'static [&'static str]),
    /// Move the cache dir to Trash (no official clean command exists)
    TrashDir,
}

struct Tool {
    id: &'static str,
    name: &'static str,
    icon: &'static str,
    /// Binary that must exist for Cmd flushes (also used for detection)
    bin: &'static str,
    /// Cache dir relative to $HOME (for sizing + TrashDir flushes)
    cache_rel: &'static str,
    flush: Flush,
    /// Some(..) = not a pure cache clean; excluded from Flush All.
    caution: Option<&'static str>,
}

const FLUSH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

static TOOLS: &[Tool] = &[
    // ── JS / Node ────────────────────────────────────────────────────────────
    Tool { id: "npm",     name: "npm",            icon: "📦", bin: "npm",
           cache_rel: ".npm/_cacache",            flush: Flush::Cmd("npm", &["cache", "clean", "--force"]), caution: None },
    Tool { id: "yarn",    name: "Yarn",           icon: "🧶", bin: "yarn",
           cache_rel: "Library/Caches/Yarn",      flush: Flush::Cmd("yarn", &["cache", "clean"]), caution: None },
    Tool { id: "pnpm",    name: "pnpm",           icon: "📦", bin: "pnpm",
           cache_rel: "Library/pnpm/store",       flush: Flush::Cmd("pnpm", &["store", "prune"]), caution: None },
    Tool { id: "bun",     name: "Bun",            icon: "🥟", bin: "bun",
           cache_rel: ".bun/install/cache",       flush: Flush::Cmd("bun", &["pm", "cache", "rm"]), caution: None },
    Tool { id: "nvm",     name: "nvm",            icon: "🟩", bin: "",
           cache_rel: ".nvm/.cache",              flush: Flush::TrashDir, caution: None },
    Tool { id: "deno",    name: "Deno",           icon: "🦕", bin: "",
           cache_rel: "Library/Caches/deno",      flush: Flush::TrashDir, caution: None },
    Tool { id: "node-gyp", name: "node-gyp",      icon: "🔧", bin: "",
           cache_rel: "Library/Caches/node-gyp",  flush: Flush::TrashDir, caution: None },

    // ── Python ───────────────────────────────────────────────────────────────
    Tool { id: "pip",     name: "pip (PyPI)",     icon: "🐍", bin: "pip3",
           cache_rel: "Library/Caches/pip",       flush: Flush::Cmd("pip3", &["cache", "purge"]), caution: None },
    Tool { id: "uv",      name: "uv",             icon: "⚡", bin: "uv",
           cache_rel: "Library/Caches/uv",        flush: Flush::Cmd("uv", &["cache", "clean"]), caution: None },
    Tool { id: "conda",   name: "Conda",          icon: "🅒", bin: "conda",
           cache_rel: "",                         flush: Flush::Cmd("conda", &["clean", "-a", "-y"]), caution: None },

    // ── Rust / Go / JVM ──────────────────────────────────────────────────────
    Tool { id: "cargo",   name: "Cargo registry", icon: "🦀", bin: "",
           cache_rel: ".cargo/registry/cache",    flush: Flush::TrashDir, caution: None },
    Tool { id: "go",      name: "Go build cache", icon: "🐹", bin: "go",
           cache_rel: "Library/Caches/go-build",  flush: Flush::Cmd("go", &["clean", "-cache", "-testcache"]), caution: None },
    Tool { id: "gradle",  name: "Gradle",         icon: "🐘", bin: "",
           cache_rel: ".gradle/caches",           flush: Flush::TrashDir, caution: None },
    Tool { id: "maven",   name: "Maven (.m2)",    icon: "🪶", bin: "",
           cache_rel: ".m2/repository/.cache",    flush: Flush::TrashDir, caution: None },

    // ── Ruby / PHP / iOS ─────────────────────────────────────────────────────
    // `gem cleanup` UNINSTALLS old gem versions — not a cache. ~/.gem also
    // holds installed gems and credentials, so it is not sized as "cache".
    Tool { id: "gem",     name: "RubyGems (old versions)", icon: "💎", bin: "gem",
           cache_rel: "",                         flush: Flush::Cmd("gem", &["cleanup"]),
           caution: Some("Uninstalls older versions of your installed gems. A project pinned to an older version will need `bundle install` again.") },
    Tool { id: "pods",    name: "CocoaPods",      icon: "🍫", bin: "pod",
           cache_rel: "Library/Caches/CocoaPods", flush: Flush::Cmd("pod", &["cache", "clean", "--all"]), caution: None },
    Tool { id: "composer", name: "Composer",      icon: "🎼", bin: "composer",
           cache_rel: "Library/Caches/composer",  flush: Flush::Cmd("composer", &["clear-cache"]), caution: None },

    // ── System / platform ────────────────────────────────────────────────────
    Tool { id: "brew",    name: "Homebrew",       icon: "🍺", bin: "brew",
           cache_rel: "Library/Caches/Homebrew",  flush: Flush::Cmd("brew", &["cleanup", "-s", "--prune=all"]), caution: None },
    // Build cache only. (`docker system prune` would also delete stopped
    // containers — which can hold data — so it is deliberately not used.)
    Tool { id: "docker",  name: "Docker build cache", icon: "🐳", bin: "docker",
           cache_rel: "",                         flush: Flush::Cmd("docker", &["builder", "prune", "-f"]), caution: None },
    Tool { id: "deriveddata", name: "Xcode DerivedData", icon: "🔨", bin: "",
           cache_rel: "Library/Developer/Xcode/DerivedData", flush: Flush::TrashDir, caution: None },
    Tool { id: "simulators", name: "Unavailable Simulators", icon: "📱", bin: "xcrun",
           cache_rel: "",                         flush: Flush::Cmd("xcrun", &["simctl", "delete", "unavailable"]),
           caution: Some("Deletes every simulator Xcode marks as unavailable, including the apps and data inside them.") },
    Tool { id: "tsc",     name: "TypeScript",     icon: "🔷", bin: "",
           cache_rel: "Library/Caches/typescript", flush: Flush::TrashDir, caution: None },
];

/// Tools that can say where their cache really is. Users move these to other
/// drives, so the table above is only the fall-back.
/// (tool id, arguments, sub-folder of the answer that is the cache)
const ASK_WHERE: &[(&str, &[&str], &str)] = &[
    ("npm", &["config", "get", "cache"], "_cacache"),
    ("pnpm", &["store", "path"], ""),
    ("yarn", &["cache", "dir"], ""),
    ("pip", &["cache", "dir"], ""),
    ("uv", &["cache", "dir"], ""),
    ("go", &["env", "GOCACHE"], ""),
    ("brew", &["--cache"], ""),
];

/// Where this tool's cache is on this Mac ("" = it has no single folder).
fn cache_location(tool: &Tool, home: &std::path::Path) -> PathBuf {
    if let Some((_, args, sub)) = ASK_WHERE.iter().find(|(id, ..)| *id == tool.id) {
        if let Some(bin) = find_bin(tool.bin) {
            let mut cmd = std::process::Command::new(bin);
            cmd.args(*args).env("PATH", child_path_env()).current_dir(home);
            let answer = crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(10))
                .ok()
                .filter(|o| o.success())
                .and_then(|o| parse_location(&o.stdout, sub));
            if let Some(dir) = answer {
                return dir;
            }
        }
    }
    if tool.cache_rel.is_empty() { PathBuf::new() } else { home.join(tool.cache_rel) }
}

/// The last line that is an absolute path; tools may print notices first.
fn parse_location(stdout: &str, sub: &str) -> Option<PathBuf> {
    let line = stdout.lines().rev().map(str::trim).find(|l| l.starts_with('/') && l.len() > 1)?;
    Some(if sub.is_empty() { PathBuf::from(line) } else { PathBuf::from(line).join(sub) })
}

/// What a tool says it freed: "Total reclaimed space: 1.2GB" (docker),
/// "freed approximately 340.5MB" (brew), "Total:  0B" (docker buildx).
fn reported_bytes(output: &str) -> Option<u64> {
    let lower = output.to_lowercase();
    ["reclaimed space:", "freed approximately", "total:"].iter().find_map(|marker| {
        let rest = lower[lower.rfind(marker)? + marker.len()..].trim_start();
        let digits = rest.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let n: f64 = rest[..digits].parse().ok()?;
        let scale = match rest[digits..].trim_start().chars().next()? {
            'k' => 1e3,
            'm' => 1e6,
            'g' => 1e9,
            't' => 1e12,
            'b' => 1.0,
            _ => return None,
        };
        Some((n * scale) as u64)
    })
}

fn size_of(path: &std::path::Path) -> u64 {
    if path.as_os_str().is_empty() || !path.exists() { 0 } else { crate::inventory::utils::dir_size(path) }
}

// ── Binary discovery (GUI apps don't inherit the shell PATH) ──────────────────

fn bin_dirs() -> Vec<PathBuf> {
    let mut dirs_v = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ];
    if let Some(home) = dirs::home_dir() {
        dirs_v.push(home.join(".cargo/bin"));
        dirs_v.push(home.join(".bun/bin"));
        dirs_v.push(home.join(".local/bin"));
        dirs_v.push(home.join(".deno/bin"));
        dirs_v.push(home.join("go/bin"));
        dirs_v.push(home.join("miniconda3/bin"));
        dirs_v.push(home.join("anaconda3/bin"));
        // nvm-managed node bins (highest version first)
        let nvm = home.join(".nvm/versions/node");
        if let Ok(rd) = std::fs::read_dir(&nvm) {
            let mut versions: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("bin")).collect();
            versions.sort();
            versions.reverse();
            dirs_v.extend(versions);
        }
    }
    dirs_v
}

pub fn find_bin(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    bin_dirs().into_iter().map(|d| d.join(name)).find(|p| p.exists())
}

/// PATH for child commands — tools like npm need `node` resolvable too.
/// Public: codex (a Node launcher script) needs this as well.
pub fn child_path_env() -> String {
    let mut parts: Vec<String> = bin_dirs()
        .into_iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    if let Ok(existing) = std::env::var("PATH") {
        parts.push(existing);
    }
    parts.join(":")
}

// ── Public API ────────────────────────────────────────────────────────────────

/// List all known tool caches with detection + sizes.
/// Only returns entries that are installed or have a non-empty cache.
/// Sizing runs in parallel — caches can be many GB and walkdir is IO-bound.
pub fn list_tool_caches() -> Result<Vec<ToolCache>> {
    let home = dirs::home_dir().context("No home dir")?;

    let busy = &*crate::inventory::in_use::snapshot();
    let results: Vec<Option<ToolCache>> = std::thread::scope(|scope| {
        let handles: Vec<_> = TOOLS
            .iter()
            .map(|t| {
                let home = home.clone();
                scope.spawn(move || {
                    let cache_path = cache_location(t, &home);
                    let cache_size = size_of(&cache_path);

                    let bin_found = find_bin(t.bin).is_some();
                    let installed = match t.flush {
                        Flush::Cmd(..) => bin_found,
                        Flush::TrashDir => cache_path.exists(),
                    };

                    // Hide tools neither installed nor having cache on disk
                    if !installed && cache_size == 0 {
                        return None;
                    }

                    let (method, action_label) = match &t.flush {
                        Flush::Cmd(bin, args) => {
                            ("command".to_string(), format!("{bin} {}", args.join(" ")))
                        }
                        Flush::TrashDir => {
                            ("trash".to_string(), format!("Move ~/{} to the Trash", t.cache_rel))
                        }
                    };

                    Some(ToolCache {
                        id: t.id.to_string(),
                        name: t.name.to_string(),
                        icon: t.icon.to_string(),
                        installed,
                        cache_path: cache_path.to_string_lossy().to_string(),
                        cache_size,
                        method,
                        action_label,
                        caution: t.caution.map(str::to_string),
                        in_use: in_use(t, busy),
                    })
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or(None)).collect()
    });

    let mut out: Vec<ToolCache> = results.into_iter().flatten().collect();
    // Biggest caches first
    out.sort_by(|a, b| b.cache_size.cmp(&a.cache_size));
    Ok(out)
}

/// A tool at work may be reading or filling its cache.
fn in_use(tool: &Tool, busy: &crate::inventory::in_use::InUse) -> Option<String> {
    if tool.id == "deriveddata" {
        return busy.app_owning("com.apple.dt.Xcode").map(|a| format!("{a} is open"));
    }
    // Docker only prunes build cache nothing uses, and must run to do so
    if tool.id == "docker" || tool.id == "simulators" {
        return None;
    }
    let program = if tool.bin.is_empty() { tool.id } else { tool.bin };
    busy.running(program).then(|| format!("{program} is running"))
}

/// Clean one tool's cache, or (`dry_run`) say what that would do.
pub fn flush_tool_cache(id: &str, dry_run: bool) -> Result<FlushResult> {
    let home = dirs::home_dir().context("No home dir")?;
    let tool = TOOLS
        .iter()
        .find(|t| t.id == id)
        .ok_or_else(|| anyhow::anyhow!("Unknown tool: {id}"))?;
    let cache_path = cache_location(tool, &home);
    let before = size_of(&cache_path);
    let started = chrono::Local::now();
    let done = |ok: bool, freed_bytes: Option<u64>, trashed_bytes: u64, output: &str| FlushResult {
        id: id.to_string(),
        ok,
        dry_run,
        freed_bytes,
        trashed_bytes,
        output: output.trim().chars().take(600).collect(),
    };

    match &tool.flush {
        Flush::Cmd(bin, args) => {
            let line = format!("{bin} {}", args.join(" "));
            let bin_path = find_bin(bin).ok_or_else(|| anyhow::anyhow!("{bin} not found — is it installed?"))?;
            if let Some(why) = in_use(tool, &crate::inventory::in_use::look()) {
                return Ok(done(false, None, 0, &format!("Not cleaned: {why}. Try again when it has finished.")));
            }
            if dry_run {
                let known = (!cache_path.as_os_str().is_empty()).then_some(before);
                return Ok(done(true, known, 0, &format!("Would run `{line}`.")));
            }
            let mut cmd = std::process::Command::new(&bin_path);
            cmd.args(*args).env("PATH", child_path_env());
            // stdin is closed and there is a deadline: a tool that prompts or
            // hangs (docker with no daemon, a stuck network call) cannot freeze us.
            let out = crate::proc::run_with_timeout(cmd, FLUSH_TIMEOUT)
                .with_context(|| format!("Failed to run {bin}"))?;
            let combined = out.combined();
            if out.timed_out {
                let mins = FLUSH_TIMEOUT.as_secs() / 60;
                return Ok(done(false, None, 0, &format!("{bin} did not finish within {mins} minutes and was stopped")));
            }
            if !out.success() {
                return Ok(done(false, None, 0, &combined));
            }
            let freed = if cache_path.as_os_str().is_empty() {
                reported_bytes(&combined)
            } else {
                Some(before.saturating_sub(size_of(&cache_path)))
            };
            super::admin::log_tool_clean(&line, &cache_path.to_string_lossy(), freed.unwrap_or(0), started);
            Ok(done(true, freed, 0, &combined))
        }
        Flush::TrashDir => {
            if std::fs::symlink_metadata(&cache_path).is_err() {
                anyhow::bail!("Cache directory not found: {}", cache_path.display());
            }
            // Same guarded, verified, logged pipeline as every other removal.
            let path = cache_path.to_string_lossy().to_string();
            let report = crate::actions::clean_and_log(
                &format!("clean {} cache", tool.name),
                &[crate::types::Action {
                    id: path.clone(),
                    path,
                    action_type: crate::types::ActionType::Clean,
                    size: before,
                }],
                dry_run,
            );
            let shown = cache_path.display();
            match report.results.first() {
                Some(r) if r.status == "trashed" => Ok(done(true, Some(0), before, &format!("Moved {shown} to the Trash"))),
                Some(r) if r.status == "would_trash" => {
                    Ok(done(true, Some(0), before, &format!("Would move {shown} to the Trash")))
                }
                Some(r) => Ok(done(false, None, 0, &r.message)),
                None => anyhow::bail!("no result for {shown}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Functional: detection must find at least npm/brew-class tools on a dev
    /// machine and report sane sizes.
    #[test]
    fn tool_cache_listing_works() {
        let list = list_tool_caches().expect("listing failed");
        assert!(!list.is_empty(), "no tools detected on a dev machine?");
        for t in &list {
            assert!(!t.id.is_empty() && !t.name.is_empty());
            assert!(t.method == "command" || t.method == "trash");
        }
    }

    /// The flush table is a list of commands run with one click. Pin the
    /// dangerous ones so a future edit cannot quietly reintroduce them.
    #[test]
    fn no_tool_runs_a_data_destroying_command_uncautioned() {
        for t in TOOLS {
            if let Flush::Cmd(bin, args) = &t.flush {
                let line = format!("{bin} {}", args.join(" "));
                assert!(!line.contains("system prune"), "{}: docker system prune deletes stopped containers", t.id);
                assert!(!line.contains("volume"), "{}: must never touch docker volumes", t.id);
                assert!(!line.contains("rm -rf") && !line.contains("sudo"), "{}: `{line}`", t.id);
            }
        }
        let cautioned: Vec<&str> = TOOLS.iter().filter(|t| t.caution.is_some()).map(|t| t.id).collect();
        assert!(cautioned.contains(&"gem"), "gem cleanup uninstalls gems");
        assert!(cautioned.contains(&"simulators"), "simctl delete removes simulator data");
    }

    /// Every directory a TrashDir flush would move must be acceptable to the
    /// guard, and must be a cache location — never a tool's root.
    #[test]
    fn trash_flush_targets_are_cache_dirs_the_guard_allows() {
        let home = std::path::Path::new("/Users/alice");
        for t in TOOLS {
            if matches!(t.flush, Flush::TrashDir) {
                assert!(!t.cache_rel.is_empty(), "{}: TrashDir needs a path", t.id);
                let p = home.join(t.cache_rel);
                assert!(
                    crate::actions::guard::deny_reason(&p, home).is_none(),
                    "{}: guard refuses {}", t.id, p.display()
                );
                let depth = std::path::Path::new(t.cache_rel).components().count();
                assert!(depth >= 2, "{}: `{}` is a tool root, not a cache dir", t.id, t.cache_rel);
            }
        }
    }

    #[test]
    fn a_tools_own_answer_and_report_are_understood() {
        assert_eq!(parse_location("npm notice x\n/Volumes/Dev/.npm\n", "_cacache"), Some("/Volumes/Dev/.npm/_cacache".into()));
        assert_eq!(parse_location("WARNING: disabled\n", ""), None);
        assert_eq!(parse_location("/\n", ""), None);
        assert_eq!(reported_bytes("abc\nTotal reclaimed space: 1.5GB\n"), Some(1_500_000_000));
        assert_eq!(reported_bytes("==> This operation has freed approximately 340.5MB of disk space."), Some(340_500_000));
        assert_eq!(reported_bytes("Total:\t0B"), Some(0));
        assert_eq!(reported_bytes("all done"), None);
    }

    /// A preview must not run the tool or move anything.
    #[test]
    fn a_preview_changes_nothing() {
        let r = flush_tool_cache("brew", true).unwrap();
        assert!(r.ok && r.dry_run && r.output.starts_with("Would run `brew cleanup"), "{r:?}");
        assert_eq!(r.trashed_bytes, 0);
    }

    #[test]
    fn find_bin_locates_common_tools() {
        // brew is a prerequisite of this whole app
        assert!(find_bin("brew").is_some(), "brew should be discoverable");
    }
}
