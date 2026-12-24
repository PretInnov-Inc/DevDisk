/// Trash guard — the single authority on whether a path may be moved to the
/// Trash. Every destructive code path (clean, duplicates, tool-cache flush)
/// must go through `resolve_for_trash`; nothing else may call the trash API.
///
/// Design:
///   * The frontend (and the LLM behind it) is untrusted input. A bad verdict
///     id, a stale scan or a UI bug must never be able to remove user data
///     roots, credentials, system files or the inside of an app/photo library.
///   * Paths are resolved through the filesystem (parent canonicalised) before
///     they are judged, so `..`, symlinked parents and `/tmp`-style aliases
///     cannot smuggle a protected location past the rules.
///   * Comparison is case-insensitive: the default macOS volume format is, so
///     `~/documents` IS `~/Documents`.
///   * The rules themselves are a pure function (`deny_reason`) so they can be
///     attacked in unit tests without touching a real file.

use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// Why a path was refused, split so callers can report "blocked" (policy)
/// separately from "missing" (nothing to do).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Policy says this must never be trashed.
    Blocked(String),
    /// The path does not exist (already gone, or never did).
    Missing,
}

impl Refusal {
    pub fn message(&self) -> String {
        match self {
            Refusal::Blocked(why) => why.clone(),
            Refusal::Missing => "not found (already removed?)".to_string(),
        }
    }
}

// ── Rule tables (all lowercase, compared component-wise) ──────────────────────

/// Under $HOME: the entry itself AND everything inside it is off-limits.
const HOME_TREE_DENY: &[&[&str]] = &[
    // credentials / keys
    &[".ssh"],
    &[".gnupg"],
    &[".aws"],
    &[".kube"],
    &[".azure"],
    &[".password-store"],
    &[".config", "gcloud"],
    &[".config", "gh"],
    &[".config", "op"],
    // DevDisk's own settings + restore log
    &[".devdisk"],
    // personal data stores inside ~/Library
    &["library", "keychains"],
    &["library", "mobile documents"], // iCloud Drive — deletions sync to every device
    &["library", "cloudstorage"],
    &["library", "mail"],
    &["library", "messages"],
    &["library", "accounts"],
    &["library", "calendars"],
    &["library", "safari"],
    &["library", "cookies"],
    &["library", "photos"],
    &["library", "passes"],
    &["library", "preferences"],
    &["library", "launchagents"],
    &["library", "application support", "addressbook"],
    &["library", "application support", "com.apple.tcc"],
    &["library", "application support", "clouddocs"],
    &["library", "developer", "xcode", "userdata"],
];

/// Under $HOME: the entry itself is off-limits; its children are judged on
/// their own.
const HOME_EXACT_DENY: &[&[&str]] = &[
    &["desktop"],
    &["documents"],
    &["downloads"],
    &["movies"],
    &["music"],
    &["pictures"],
    &["public"],
    &["sites"],
    &["applications"],
    &["library"],
    &[".trash"],
    &[".config"],
    &[".local"],
    &[".docker"],
    // shell / tool configuration files
    &[".zshrc"],
    &[".zprofile"],
    &[".zshenv"],
    &[".zsh_history"],
    &[".bashrc"],
    &[".bash_profile"],
    &[".bash_history"],
    &[".profile"],
    &[".gitconfig"],
    &[".git-credentials"],
    &[".netrc"],
    &[".npmrc"],
    &[".pypirc"],
    // structural folders that features clean *inside of*, never whole
    &["library", "application support", "mobilesync"],
    &["library", "application support", "mobilesync", "backup"],
    &["library", "developer", "xcode"],
    &["library", "developer", "coresimulator"],
    // default media libraries
    &["pictures", "photos library.photoslibrary"],
    &["music", "music"],
    &["movies", "tv"],
];

/// Direct children of ~/Library are structural. Only these may go whole.
const LIBRARY_CHILD_ALLOW: &[&str] = &["saved application state"];

/// Inside an Apple app container only these sub-areas are disposable.
const APPLE_CONTAINER_DISPOSABLE: &[&str] = &["caches", "logs", "tmp", "mail downloads"];

/// Package extensions whose *contents* must never be removed piecemeal —
/// taking one file out corrupts the app, library, disk image or VM.
const SEALED_PACKAGE_EXTS: &[&str] = &[
    ".app",
    ".photoslibrary",
    ".musiclibrary",
    ".tvlibrary",
    ".imovielibrary",
    ".aplibrary",
    ".fcpbundle",
    ".sparsebundle",
    ".backupbundle",
    ".vmwarevm",
    ".pvm",
    ".utm",
];

/// Top-level names on a volume root that are filesystem bookkeeping.
const VOLUME_SYSTEM_DIRS: &[&str] = &[
    ".trashes",
    ".spotlight-v100",
    ".fseventsd",
    ".documentrevisions-v100",
    ".temporaryitems",
    "system volume information",
    "$recycle.bin",
];

/// Credential folders people also keep at the root of another drive.
const VOLUME_SECRET_DIRS: &[&str] =
    &[".secrets", ".ssh", ".gnupg", ".aws", ".kube", ".azure", ".password-store", ".devdisk"];

// ── Pure policy ───────────────────────────────────────────────────────────────

/// Lexically normalise an absolute path into lowercase components.
/// Returns None for relative paths and for `..` that climbs above the root.
fn lower_components(path: &Path) -> Option<Vec<String>> {
    if !path.is_absolute() {
        return None;
    }
    let mut out: Vec<String> = Vec::new();
    for c in path.components() {
        match c {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                out.pop()?;
            }
            Component::Normal(s) => out.push(s.to_string_lossy().to_lowercase()),
            Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

fn starts_with(haystack: &[String], prefix: &[&str]) -> bool {
    haystack.len() >= prefix.len() && haystack.iter().zip(prefix).all(|(a, b)| a == b)
}

fn equals(haystack: &[String], other: &[&str]) -> bool {
    haystack.len() == other.len() && starts_with(haystack, other)
}

fn has_sealed_ext(name: &str) -> bool {
    SEALED_PACKAGE_EXTS.iter().any(|ext| name.ends_with(ext))
}

/// True if a folder with this name is a sealed package (app, photo library,
/// VM, disk-image bundle…). Scanners use it to avoid offering its insides.
pub fn is_sealed_package_name(name: &str) -> bool {
    has_sealed_ext(&name.to_lowercase())
}

/// The reason `path` must not be trashed, or None if policy allows it.
/// Pure: looks at nothing but the two paths. `home` must be absolute.
pub fn deny_reason(path: &Path, home: &Path) -> Option<String> {
    let Some(comps) = lower_components(path) else {
        return Some("not an absolute, well-formed path".into());
    };
    let Some(home_comps) = lower_components(home) else {
        return Some("cannot determine the home folder — refusing".into());
    };
    if home_comps.is_empty() {
        return Some("home folder resolves to the disk root — refusing".into());
    }
    if comps.is_empty() {
        return Some("the disk root can never be removed".into());
    }
    if comps.iter().any(|c| c.contains('\0')) {
        return Some("path contains an invalid character".into());
    }

    // Removing an ancestor of the home folder would take the home with it.
    if comps.len() <= home_comps.len() && home_comps[..comps.len()] == comps[..] {
        return Some("this is your home folder (or contains it)".into());
    }

    // Never reach inside a sealed package, wherever it lives.
    if let Some(pkg) = comps[..comps.len() - 1].iter().find(|c| has_sealed_ext(c)) {
        return Some(format!(
            "inside the package \"{pkg}\" — removing part of it would corrupt it; remove the whole item instead"
        ));
    }

    if comps.len() > home_comps.len() && comps[..home_comps.len()] == home_comps[..] {
        return deny_reason_in_home(&comps[home_comps.len()..]);
    }
    deny_reason_outside_home(&comps)
}

/// A single third-party preference file directly in ~/Library/Preferences,
/// e.g. `com.vendor.app.plist` — what an uninstalled app leaves behind.
/// Apple's own (`com.apple.*`), global (`.GlobalPreferences*`), anything in
/// a sub-folder (ByHost, …) and anything that is not a `.plist` stay locked.
fn is_third_party_pref_file(rel: &[String]) -> bool {
    if rel.len() != 3 || rel[0] != "library" || rel[1] != "preferences" {
        return false;
    }
    let name = rel[2].as_str();
    name.ends_with(".plist")
        && name.len() > ".plist".len()
        && !name.starts_with('.')
        && !name.starts_with("com.apple.")
        && !name.starts_with("apple")
        && !matches!(name, "loginwindow.plist" | "pbs.plist" | "mobilemeaccounts.plist")
}

fn deny_reason_in_home(rel: &[String]) -> Option<String> {
    if is_third_party_pref_file(rel) {
        return None;
    }
    for tree in HOME_TREE_DENY {
        if starts_with(rel, tree) {
            return Some(format!("protected personal data (~/{})", tree.join("/")));
        }
    }
    for exact in HOME_EXACT_DENY {
        if equals(rel, exact) {
            return Some(format!(
                "~/{} is a protected folder — choose items inside it instead",
                exact.join("/")
            ));
        }
    }

    if rel[0] == "library" {
        if rel.len() == 2 && !LIBRARY_CHILD_ALLOW.contains(&rel[1].as_str()) {
            return Some(format!(
                "~/Library/{} is a system-managed folder — choose items inside it instead",
                rel[1]
            ));
        }
        // Apple app containers hold Mail, Notes, Messages… data.
        let in_containers = rel.len() >= 3
            && (rel[1] == "containers" || rel[1] == "group containers")
            && rel[2].contains("com.apple.");
        if in_containers {
            let disposable = rel[3..]
                .iter()
                .any(|c| APPLE_CONTAINER_DISPOSABLE.contains(&c.as_str()));
            if !disposable {
                return Some(format!("data of a built-in Apple app ({})", rel[2]));
            }
        }
    }

    // An installed app must go through the uninstaller, not a raw trash.
    if rel.len() == 2 && rel[0] == "applications" && rel[1].ends_with(".app") {
        return Some("installed app — use Applications → Uninstall so its leftovers are handled".into());
    }
    None
}

fn deny_reason_outside_home(comps: &[String]) -> Option<String> {
    let system = |what: &str| Some(format!("{what} is part of macOS or shared system software"));
    match comps[0].as_str() {
        "users" => {
            if comps.len() <= 2 {
                return Some("a user account folder can never be removed".into());
            }
            if comps[1] == "shared" {
                return None;
            }
            Some("belongs to another user account".into())
        }
        "volumes" => {
            if comps.len() <= 2 {
                return Some("a whole volume can never be removed".into());
            }
            if VOLUME_SYSTEM_DIRS.contains(&comps[2].as_str()) {
                return Some("volume bookkeeping data managed by macOS".into());
            }
            if VOLUME_SECRET_DIRS.contains(&comps[2].as_str()) {
                return Some("keys and passwords are never removed by DevDisk".into());
            }
            None
        }
        "applications" => Some(
            "installed apps are removed with Applications → Uninstall so their leftovers are handled".into(),
        ),
        "library" => {
            let ok = comps.len() >= 3 && (comps[1] == "caches" || comps[1] == "logs");
            if ok { None } else { system("/Library") }
        }
        "private" => {
            if is_disposable_private(&comps[1..]) { None } else { system("/private") }
        }
        // Un-resolved aliases of /private/* — judged like their real location.
        "tmp" => {
            if comps.len() >= 2 { None } else { system("/tmp") }
        }
        "var" => {
            if is_disposable_private(comps) { None } else { system("/var") }
        }
        "opt" => {
            if comps.len() <= 2 || (comps[1] == "homebrew" && comps.len() == 3) {
                return system("/opt");
            }
            None
        }
        "usr" => {
            let ok = comps.len() >= 4 && comps[1] == "local";
            if ok { None } else { system("/usr") }
        }
        "system" | "bin" | "sbin" | "etc" | "dev" | "cores" | "network" | "nix" | ".vol" => {
            system(&format!("/{}", comps[0]))
        }
        name if VOLUME_SYSTEM_DIRS.contains(&name) => {
            Some("volume bookkeeping data managed by macOS".into())
        }
        _ => {
            if comps.len() == 1 {
                Some("a top-level folder of the startup disk".into())
            } else {
                None
            }
        }
    }
}

/// `rest` is the path below /private (or the whole path for /var aliases):
/// tmp/<x>…, var/tmp/<x>…, var/folders/<a>/<b>/<T|C>/<x>…
fn is_disposable_private(rest: &[String]) -> bool {
    match rest.first().map(String::as_str) {
        Some("tmp") => rest.len() >= 2,
        Some("var") => match rest.get(1).map(String::as_str) {
            Some("tmp") => rest.len() >= 3,
            // per-user temp (T) and cache (C) dirs only, and only their contents
            Some("folders") => {
                rest.len() >= 6 && matches!(rest[4].as_str(), "t" | "c")
            }
            _ => false,
        },
        _ => false,
    }
}

/// Folders whose entries are each named after one app. An uninstall may remove
/// single entries here that a normal clean may not touch.
const APP_ITEM_PARENTS_HOME: &[&[&str]] = &[
    &["library", "preferences"],
    &["library", "preferences", "byhost"],
    &["library", "syncedpreferences"],
    &["library", "launchagents"],
    &["library", "cookies"],
    &["library", "internet plug-ins"],
    &["library", "quicklook"],
    &["library", "preferencepanes"],
    &["library", "screen savers"],
    &["library", "input methods"],
    &["library", "services"],
    &["library", "spotlight"],
];
const APP_ITEM_PARENTS_SYSTEM: &[&[&str]] = &[
    &["library", "application support"],
    &["library", "preferences"],
    &["library", "launchagents"],
    &["library", "launchdaemons"],
    &["library", "privilegedhelpertools"],
    &["library", "audio", "plug-ins", "hal"],
    &["library", "audio", "plug-ins", "components"],
    &["library", "coremediaio", "plug-ins", "dal"],
    &["library", "extensions"],
    &["library", "internet plug-ins"],
    &["library", "quicklook"],
    &["library", "preferencepanes"],
    &["library", "screen savers"],
    &["library", "input methods"],
    &["library", "services"],
    &["library", "spotlight"],
];

/// The rules for one file or folder of an app that is being uninstalled:
/// `deny_reason`, plus single entries of the folders above. Never macOS's
/// own, never the folders themselves, never anything deeper inside them.
pub fn deny_app_item(path: &Path, home: &Path) -> Option<String> {
    let (Some(comps), Some(home_comps)) = (lower_components(path), lower_components(home)) else {
        return Some("not an absolute, well-formed path".into());
    };
    let Some((name, parent)) = comps.split_last() else { return deny_reason(path, home) };
    let bare = name.strip_prefix("group.").unwrap_or(name);
    if bare == "apple" || bare == "com.apple" || bare.starts_with("com.apple.") {
        return Some("belongs to macOS".into());
    }
    let single_entry = match parent.strip_prefix(home_comps.as_slice()) {
        Some(rel) if !home_comps.is_empty() => APP_ITEM_PARENTS_HOME.iter().any(|p| equals(rel, p)) && name.contains('.'),
        _ => APP_ITEM_PARENTS_SYSTEM.iter().any(|p| equals(parent, p)),
    };
    if single_entry && !name.starts_with('.') { None } else { deny_reason(path, home) }
}

/// An app may be removed from an Applications folder (or one plain folder
/// inside it), and only as a whole.
pub fn deny_app_bundle(path: &Path, home: &Path) -> Option<String> {
    let (Some(comps), Some(home_comps)) = (lower_components(path), lower_components(home)) else {
        return Some("not an absolute, well-formed path".into());
    };
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Some("not a well-formed path".into());
    }
    let inside: &[String] = match comps.as_slice() {
        [a, rest @ ..] if a == "applications" => rest,
        [v, _, a, rest @ ..] if v == "volumes" && a == "applications" => rest,
        all => match all.strip_prefix(home_comps.as_slice()) {
            Some([a, rest @ ..]) if a == "applications" && !home_comps.is_empty() => rest,
            _ => return Some("not in an Applications folder".into()),
        },
    };
    let Some((name, folders)) = inside.split_last() else { return Some("this is the Applications folder itself".into()) };
    if !name.ends_with(".app") || name == ".app" || folders.len() > 2 || folders.iter().any(|f| f.contains('.') && has_sealed_ext(f)) {
        return Some("not a whole app".into());
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if !m.is_dir() => Some("this is a link, not the app itself".into()),
        _ => None,
    }
}

// ── Filesystem-aware entry point ──────────────────────────────────────────────

/// The canonical home folder, or None if it cannot be determined.
pub fn canonical_home() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    Some(home.canonicalize().unwrap_or(home))
}

/// Validate `raw` and return the exact path that should be handed to the
/// trash API. Does not follow a symlink in the final component — if the item
/// is a link, the link itself is what gets moved.
pub fn resolve_for_trash(raw: &str) -> Result<PathBuf, Refusal> {
    let Some(home) = canonical_home() else {
        return Err(Refusal::Blocked("cannot determine the home folder — refusing".into()));
    };
    resolve_for_trash_with_home(raw, &home)
}

pub fn resolve_for_trash_with_home(raw: &str, home: &Path) -> Result<PathBuf, Refusal> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(Refusal::Blocked("empty or malformed path".into()));
    }
    let raw_path = Path::new(raw);
    if !raw_path.is_absolute() {
        return Err(Refusal::Blocked("only absolute paths can be removed".into()));
    }
    // Judge the path as written first: cheapest, and catches the obvious.
    if let Some(why) = deny_reason(raw_path, home) {
        return Err(Refusal::Blocked(why));
    }

    let (Some(parent), Some(name)) = (raw_path.parent(), raw_path.file_name()) else {
        return Err(Refusal::Blocked("path has no file name".into()));
    };
    // A missing parent means the item cannot exist either.
    let Ok(real_parent) = parent.canonicalize() else {
        return Err(Refusal::Missing);
    };
    let resolved = real_parent.join(name);

    let Ok(meta) = std::fs::symlink_metadata(&resolved) else {
        return Err(Refusal::Missing);
    };

    // Judge where it REALLY is — this is the decision that counts.
    if let Some(why) = deny_reason(&resolved, home) {
        return Err(Refusal::Blocked(why));
    }

    // macOS treats some different letters as the same name (".ſſh" opens
    // ".ssh"), so the name as it is stored has to pass as well.
    match stored_path(&real_parent, &resolved, &meta) {
        Some(stored) => {
            if let Some(why) = deny_reason(&stored, home) {
                return Err(Refusal::Blocked(why));
            }
        }
        None => return Err(Refusal::Blocked("its real name cannot be determined".into())),
    }

    if meta.is_dir() && is_mount_point(&resolved) {
        return Err(Refusal::Blocked("this is a mounted volume, not a folder".into()));
    }
    Ok(resolved)
}

/// `item` with its last name spelled the way the disk has it.
fn stored_path(real_parent: &Path, item: &Path, meta: &std::fs::Metadata) -> Option<PathBuf> {
    if !meta.file_type().is_symlink() {
        return item.canonicalize().ok();
    }
    // canonicalize would follow the link, so look the link itself up
    let name = item.file_name()?;
    let mut other = None;
    for e in std::fs::read_dir(real_parent).ok()?.flatten() {
        if e.file_name() == name {
            return Some(item.to_path_buf());
        }
        if std::os::unix::fs::DirEntryExt::ino(&e) == meta.ino() {
            other = Some(e.path());
        }
    }
    other
}

/// A directory that lives on a different device than its parent is where a
/// volume is mounted. Independent of the path rules: catches volumes mounted
/// somewhere other than /Volumes.
pub fn is_mount_point(dir: &Path) -> bool {
    let Some(parent) = dir.parent() else { return true }; // "/" itself
    match (std::fs::symlink_metadata(dir), std::fs::metadata(parent)) {
        (Ok(me), Ok(up)) => me.is_dir() && me.dev() != up.dev(),
        _ => false,
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/alice";

    fn denied(p: &str) -> bool {
        deny_reason(Path::new(p), Path::new(HOME)).is_some()
    }
    fn assert_denied(p: &str) {
        assert!(denied(p), "MUST be blocked but was allowed: {p}");
    }
    fn assert_allowed(p: &str) {
        let why = deny_reason(Path::new(p), Path::new(HOME));
        assert!(why.is_none(), "should be allowed but was blocked ({why:?}): {p}");
    }

    #[test]
    fn a_protected_folder_is_recognised_under_a_look_alike_name() {
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("devdisk-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join("ſcratch")).unwrap();
        std::fs::create_dir_all(home.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(home.join("elsewhere"), home.join(".aws")).unwrap();
        std::os::unix::fs::symlink(home.join("elsewhere"), home.join("link")).unwrap();
        let ask = |n: &str| resolve_for_trash_with_home(&home.join(n).to_string_lossy(), &home);

        for n in [".ssh", ".SSH", ".aws", ".AWS"] {
            assert!(matches!(ask(n), Err(Refusal::Blocked(_))), "{n}");
        }
        // only where the disk really takes these for the same name
        for n in [".ſſh", ".awſ"] {
            assert!(home.join(n).symlink_metadata().is_err() || matches!(ask(n), Err(Refusal::Blocked(_))), "{n}");
        }
        for n in ["ſcratch", "elsewhere", "link"] {
            assert_eq!(ask(n).ok(), Some(home.join(n)), "{n}");
        }
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn roots_and_system_are_blocked() {
        for p in [
            "/", "/System", "/System/Library/Frameworks", "/Library", "/Applications",
            "/Users", "/Volumes", "/private", "/usr", "/bin", "/sbin", "/etc", "/var",
            "/opt", "/dev", "/cores", "/usr/bin/python3", "/usr/lib/dyld", "/etc/hosts",
            "/private/etc/hosts", "/private/var/db/receipts", "/private/var",
            "/Library/Preferences", "/Library/Application Support/Foo",
            "/Library/LaunchDaemons/com.foo.plist", "/Library/Caches", "/Library/Logs",
            "/opt/homebrew", "/opt/homebrew/Cellar", "/opt/homebrew/bin",
            "/usr/local", "/usr/local/bin", "/usr/local/lib",
            "/Applications/Xcode.app", "/Applications/Safari.app/Contents/Info.plist",
            "/Applications/Utilities/Terminal.app",
        ] {
            assert_denied(p);
        }
    }

    #[test]
    fn uninstalling_reaches_single_app_entries_and_nothing_else() {
        let deny = |p: &str| deny_app_item(Path::new(p), Path::new(HOME)).is_some();
        for ok in [
            "/Users/alice/Library/LaunchAgents/com.v.app.plist", "/Users/alice/Library/Preferences/com.v.app.plist",
            "/Users/alice/Library/Preferences/ByHost/com.v.app.1234.plist", "/Library/LaunchDaemons/com.v.app.plist",
            "/Library/PrivilegedHelperTools/com.v.helper", "/Library/Application Support/Vendor",
            "/Users/alice/Library/Containers/com.v.app", "/Users/alice/.vscode",
        ] {
            assert!(!deny(ok), "{ok}");
        }
        for bad in [
            "/Library/LaunchDaemons", "/Library/LaunchDaemons/com.apple.x.plist", "/Library/LaunchDaemons/a/b",
            "/Library/Application Support/Apple", "/Library/Application Support/com.apple.TCC", "/Library/Fonts/x.ttf",
            "/Users/alice/Library/LaunchAgents", "/Users/alice/Library/Preferences/ByHost", "/Users/alice/Library/Cookies",
            "/Users/alice/Library/Preferences/.GlobalPreferences.plist", "/Users/alice/Library/Keychains/x.db",
            "/Users/alice/.ssh", "/Users/alice/Documents", "/System/Library/LaunchDaemons/x.plist", "/", "/Users/bob/Library/Caches/x",
            "/Users/alice/Library/Containers/com.apple.Notes", "/Users/alice/Library/Preferences/../../.ssh",
        ] {
            assert!(deny(bad), "{bad}");
        }
    }

    #[test]
    fn apps_are_removed_whole_and_only_from_applications_folders() {
        let deny = |p: &str| deny_app_bundle(Path::new(p), Path::new(HOME)).is_some();
        for ok in ["/Applications/X.app", "/Applications/Utilities/X.app", "/Users/alice/Applications/X.app", "/Volumes/D/Applications/X.app"] {
            assert!(!deny(ok), "{ok}");
        }
        for bad in [
            "/Applications", "/Applications/X", "/Applications/.app", "/Applications/X.app/Contents/Y.app", "/System/Applications/Mail.app",
            "/Applications/../System/Applications/Mail.app", "/Users/bob/Applications/X.app", "/Users/alice/Documents/X.app", "/Applications/X.app/Contents",
        ] {
            assert!(deny(bad), "{bad}");
        }
    }

    #[test]
    fn home_and_its_ancestors_are_blocked() {
        assert_denied(HOME);
        assert_denied("/Users/alice/");
        assert_denied("/Users");
        // other accounts
        assert_denied("/Users/bob");
        assert_denied("/Users/bob/Documents/report.pdf");
        assert_denied("/Users/Shared");
    }

    #[test]
    fn home_ancestor_rule_holds_for_nested_homes() {
        // A home that is not directly under /Users (network / external homes).
        let home = Path::new("/Volumes/Data/homes/alice");
        for p in ["/Volumes/Data/homes", "/Volumes/Data", "/Volumes/Data/homes/alice"] {
            assert!(deny_reason(Path::new(p), home).is_some(), "must block {p}");
        }
        assert!(deny_reason(Path::new("/Volumes/Data/homes/alice/Documents"), home).is_some());
        assert!(deny_reason(Path::new("/Volumes/Data/homes/alice/Downloads/x.zip"), home).is_none());
    }

    #[test]
    fn user_data_roots_are_blocked_but_children_allowed() {
        for d in ["Desktop", "Documents", "Downloads", "Movies", "Music", "Pictures", "Public",
                  "Library", "Applications", ".Trash", ".config", ".local"] {
            assert_denied(&format!("{HOME}/{d}"));
        }
        assert_allowed("/Users/alice/Downloads/big-file.zip");
        assert_allowed("/Users/alice/Documents/old/report.pdf");
        assert_allowed("/Users/alice/Movies/clip.mov");
    }

    #[test]
    fn credentials_are_blocked_with_everything_inside() {
        for p in [
            ".ssh", ".ssh/id_ed25519", ".ssh/known_hosts", ".gnupg/private-keys-v1.d/x.key",
            ".aws/credentials", ".kube/config", ".azure/accessTokens.json",
            ".config/gcloud/credentials.db", ".config/gh/hosts.yml",
            ".netrc", ".npmrc", ".pypirc", ".git-credentials", ".gitconfig", ".zshrc",
            ".zsh_history", ".docker",
            "Library/Keychains", "Library/Keychains/login.keychain-db",
        ] {
            assert_denied(&format!("{HOME}/{p}"));
        }
    }

    #[test]
    fn personal_stores_in_library_are_blocked() {
        for p in [
            "Library/Mail", "Library/Mail/V10/x.mbox", "Library/Messages/chat.db",
            "Library/Mobile Documents", "Library/Mobile Documents/com~apple~CloudDocs/a.txt",
            "Library/CloudStorage/Dropbox/a.txt", "Library/Safari/History.db",
            "Library/Safari/LocalStorage", "Library/Cookies/Cookies.binarycookies",
            "Library/Calendars", "Library/Accounts", "Library/Photos",
            "Library/Preferences", "Library/Preferences/com.apple.finder.plist",
            "Library/LaunchAgents/com.foo.plist",
            "Library/Application Support/AddressBook/AddressBook-v22.abcddb",
            "Library/Developer/Xcode/UserData/CodeSnippets/x.codesnippet",
        ] {
            assert_denied(&format!("{HOME}/{p}"));
        }
    }

    #[test]
    fn structural_library_folders_are_blocked_whole() {
        for p in [
            "Library/Application Support", "Library/Caches", "Library/Containers",
            "Library/Group Containers", "Library/Developer", "Library/Logs",
            "Library/Developer/Xcode", "Library/Developer/CoreSimulator",
            "Library/Application Support/MobileSync",
            "Library/Application Support/MobileSync/Backup",
            "Library/WebKit", "Library/HTTPStorages", "Library/Fonts",
        ] {
            assert_denied(&format!("{HOME}/{p}"));
        }
    }

    #[test]
    fn the_things_the_app_actually_cleans_stay_allowed() {
        for p in [
            "Library/Caches/com.example.app",
            "Library/Caches/Homebrew",
            "Library/Caches/com.apple.Safari",
            "Library/Logs/DiagnosticReports/foo.crash",
            "Library/Logs/SomeApp",
            "Library/Saved Application State",
            "Library/Developer/Xcode/DerivedData",
            "Library/Developer/Xcode/Archives",
            "Library/Developer/Xcode/iOS DeviceSupport",
            "Library/Developer/CoreSimulator/Caches",
            "Library/Developer/CoreSimulator/Devices",
            "Library/Application Support/MobileSync/Backup/00008030-ABCDEF",
            "Library/Application Support/Postman",
            "Library/Containers/com.thirdparty.app",
            "Library/Containers/com.apple.mail/Data/Library/Mail Downloads",
            "Library/Containers/com.apple.mail/Data/Library/Logs",
            ".gradle/caches", ".npm/_cacache", ".cargo/registry/cache", ".nvm/.cache",
            ".m2/repository/.cache", ".cache/pip",
            "dev/project/node_modules", "dev/project/target",
        ] {
            assert_allowed(&format!("{HOME}/{p}"));
        }
        assert_allowed("/Volumes/Dev/project/node_modules");
        assert_allowed("/Library/Caches/com.example.helper");
        assert_allowed("/private/tmp/some-old-file");
        assert_allowed("/private/var/folders/ab/cdef/T/scratch");
        assert_allowed("/Users/Shared/old-installer.dmg");
    }

    #[test]
    fn apple_app_containers_are_blocked_except_disposable_parts() {
        for p in [
            "Library/Containers/com.apple.mail",
            "Library/Containers/com.apple.mail/Data",
            "Library/Containers/com.apple.mail/Data/Library/Mail",
            "Library/Containers/com.apple.Notes/Data/Library/Notes/NotesV7.storedata",
            "Library/Group Containers/group.com.apple.notes",
            "Library/Group Containers/group.com.apple.notes/NoteStore.sqlite",
        ] {
            assert_denied(&format!("{HOME}/{p}"));
        }
    }

    #[test]
    fn dot_dot_cannot_escape_into_protected_areas() {
        assert_denied("/Users/alice/Library/Caches/../../Documents");
        assert_denied("/Users/alice/Library/Caches/../..");
        assert_denied("/Users/alice/Downloads/../.ssh/id_rsa");
        assert_denied("/Users/alice/Downloads/../../bob/secret");
        assert_denied("/Volumes/Dev/../../System/Library");
        assert_denied("/private/tmp/../etc/hosts");
        assert_denied("/private/tmp/../../..");
        // climbing above the root is malformed, not "the root"
        assert_denied("/../../etc/passwd");
        // harmless dots still resolve to an allowed place
        assert_allowed("/Users/alice/Downloads/./a/../b.zip");
    }

    #[test]
    fn case_variants_are_the_same_folder() {
        assert_denied("/users/ALICE/documents");
        assert_denied("/Users/alice/DOCUMENTS");
        assert_denied("/Users/alice/.SSH/id_rsa");
        assert_denied("/SYSTEM/Library");
        assert_denied("/users/alice/library/KEYCHAINS/login.keychain-db");
        assert_denied("/APPLICATIONS/Xcode.app");
    }

    #[test]
    fn relative_and_malformed_paths_are_blocked() {
        for p in ["", "Documents", "./x", "../x", "~", "~/Downloads/x", "Users/alice/Downloads/x"] {
            assert_denied(p);
        }
    }

    #[test]
    fn volumes_roots_and_bookkeeping_are_blocked() {
        assert_denied("/Volumes/Backup");
        assert_denied("/Volumes/Backup/");
        assert_denied("/Volumes/Backup/.Trashes");
        assert_denied("/Volumes/Backup/.Spotlight-V100");
        assert_denied("/Volumes/Backup/.fseventsd/000001");
        assert_denied("/Volumes/Dev/.secrets");
        assert_denied("/Volumes/Dev/.ssh/id_ed25519");
        assert_allowed("/Volumes/Backup/old-project");
    }

    #[test]
    fn inside_sealed_packages_is_blocked_everywhere() {
        for p in [
            "/Users/alice/Pictures/Photos Library.photoslibrary/originals/0/a.heic",
            "/Users/alice/Pictures/Old.photoslibrary/database/Photos.sqlite",
            "/Users/alice/Downloads/Foo.app/Contents/MacOS/Foo",
            "/Volumes/Dev/vms/Ubuntu.utm/Data/disk.qcow2",
            "/Users/alice/Backups/disk.sparsebundle/bands/1a",
            "/Users/alice/Virtual Machines/Win.vmwarevm/disk.vmdk",
        ] {
            assert_denied(p);
        }
        // …but a whole non-default package the user picked is their call
        assert_allowed("/Users/alice/Pictures/Old.photoslibrary");
        assert_allowed("/Users/alice/Downloads/Foo.app");
        assert_allowed("/Volumes/Dev/vms/Ubuntu.utm");
        // the default library and installed apps are not
        assert_denied("/Users/alice/Pictures/Photos Library.photoslibrary");
        assert_denied("/Users/alice/Applications/Foo.app");
    }

    #[test]
    fn unresolved_private_aliases_follow_the_same_rules() {
        assert_denied("/tmp");
        assert_denied("/var");
        assert_denied("/var/db/receipts/x.bom");
        assert_denied("/var/folders");
        assert_denied("/var/folders/ab/cdef/T");
        assert_denied("/private/var/folders/ab/cdef/0/com.apple.x");
        assert_allowed("/tmp/foo");
        assert_allowed("/var/tmp/foo");
        assert_allowed("/var/folders/ab/cdef/C/com.example.cache");
    }

    #[test]
    fn broken_home_refuses_everything() {
        assert!(deny_reason(Path::new("/Users/alice/Downloads/x"), Path::new("/")).is_some());
        assert!(deny_reason(Path::new("/Users/alice/Downloads/x"), Path::new("relative")).is_some());
    }

    // ── Filesystem-backed checks (real temp dirs, nothing is ever trashed) ────

    /// A scratch tree under the system temp dir, removed on drop.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "devdisk-guard-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir.canonicalize().unwrap())
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_paths_report_missing_not_blocked() {
        let s = Scratch::new("missing");
        let home = s.0.join("home");
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        let gone = home.join("Downloads/nope.zip");
        assert_eq!(
            resolve_for_trash_with_home(gone.to_str().unwrap(), &home),
            Err(Refusal::Missing)
        );
        let no_parent = home.join("Nowhere/deep/x");
        assert_eq!(
            resolve_for_trash_with_home(no_parent.to_str().unwrap(), &home),
            Err(Refusal::Missing)
        );
    }

    #[test]
    fn symlinked_parent_cannot_smuggle_a_protected_target() {
        let s = Scratch::new("symlink");
        let home = s.0.join("home");
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(home.join(".ssh/id_rsa"), b"secret").unwrap();
        std::fs::create_dir_all(home.join("Downloads")).unwrap();

        // ~/Downloads/shortcut -> ~   so  ~/Downloads/shortcut/Documents == ~/Documents
        std::os::unix::fs::symlink(&home, home.join("Downloads/shortcut")).unwrap();

        let via_link = home.join("Downloads/shortcut/Documents");
        let r = resolve_for_trash_with_home(via_link.to_str().unwrap(), &home);
        assert!(matches!(r, Err(Refusal::Blocked(_))), "must block, got {r:?}");

        let key_via_link = home.join("Downloads/shortcut/.ssh/id_rsa");
        let r = resolve_for_trash_with_home(key_via_link.to_str().unwrap(), &home);
        assert!(matches!(r, Err(Refusal::Blocked(_))), "must block, got {r:?}");

        // The link ITSELF is just a link in Downloads — removing it is safe,
        // and the resolved path must be the link, never its target.
        let link = home.join("Downloads/shortcut");
        let resolved = resolve_for_trash_with_home(link.to_str().unwrap(), &home).unwrap();
        assert_eq!(resolved, link);
        assert!(std::fs::symlink_metadata(&resolved).unwrap().file_type().is_symlink());
    }

    #[test]
    fn dangling_symlink_is_still_found() {
        let s = Scratch::new("dangling");
        let home = s.0.join("home");
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        let link = home.join("Downloads/dead-link");
        std::os::unix::fs::symlink("/nonexistent/target", &link).unwrap();
        // `exists()` would say false here; the guard must still see the link.
        assert_eq!(
            resolve_for_trash_with_home(link.to_str().unwrap(), &home),
            Ok(link)
        );
    }

    #[test]
    fn real_home_is_protected_end_to_end() {
        let home = canonical_home().expect("home");
        for rel in ["", "Documents", "Desktop", "Library", ".ssh"] {
            let p = if rel.is_empty() { home.clone() } else { home.join(rel) };
            let r = resolve_for_trash(p.to_str().unwrap());
            assert!(
                !r.is_ok(),
                "real path {} must never resolve as trashable",
                p.display()
            );
        }
        for p in ["/", "/System", "/Applications", "/Users", "/Volumes", "/tmp", "/etc"] {
            assert!(matches!(resolve_for_trash(p), Err(Refusal::Blocked(_))), "{p}");
        }
    }

    #[test]
    fn device_check_recognises_real_mount_points() {
        // /dev is always a separate filesystem from /, and "/" has no parent.
        assert!(is_mount_point(Path::new("/dev")));
        assert!(is_mount_point(Path::new("/")));
        // An ordinary directory is not a mount point.
        let s = Scratch::new("mount");
        let plain = s.0.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(!is_mount_point(&plain));
        assert!(!is_mount_point(&s.0.join("does-not-exist")));
    }

    #[test]
    fn every_real_volume_is_refused_end_to_end() {
        assert!(matches!(resolve_for_trash("/dev"), Err(Refusal::Blocked(_))));
        if let Ok(rd) = std::fs::read_dir("/Volumes") {
            for e in rd.flatten() {
                let p = e.path();
                let r = resolve_for_trash(p.to_str().unwrap());
                assert!(matches!(r, Err(Refusal::Blocked(_))), "{} -> {r:?}", p.display());
            }
        }
    }

    #[test]
    fn only_a_third_party_apps_own_preference_file_may_leave_preferences() {
        let home = Path::new("/Users/alice");
        let p = |rel: &str| deny_reason(&home.join(rel), home);
        // an uninstalled app's leftover
        assert_eq!(p("Library/Preferences/com.vendor.app.plist"), None);
        assert_eq!(p("Library/Preferences/org.videolan.vlc.plist"), None);
        assert_eq!(p("library/preferences/COM.Vendor.App.PLIST"), None, "case-insensitive volume");
        // everything else in there stays locked
        for rel in [
            "Library/Preferences",
            "Library/Preferences/",
            "Library/Preferences/com.apple.finder.plist",
            "Library/Preferences/com.apple.dock.plist",
            "Library/Preferences/COM.APPLE.Safari.plist",
            "Library/Preferences/.GlobalPreferences.plist",
            "Library/Preferences/.plist",
            "Library/Preferences/apple.awt.plist",
            "Library/Preferences/loginwindow.plist",
            "Library/Preferences/ByHost",
            "Library/Preferences/ByHost/com.vendor.app.ABC.plist",
            "Library/Preferences/com.vendor.app",
            "Library/Preferences/com.vendor.app.plist.lockfile",
            "Library/Preferences/com.vendor.app.plist/inner",
            "Library/Preferences/Adobe/settings.plist",
            "Library/Preferences/../Preferences/com.apple.finder.plist",
            "Library/Preferences/com.vendor.app.plist/../com.apple.finder.plist",
        ] {
            assert!(p(rel).is_some(), "{rel} must stay protected");
        }
        // the exception is only for THIS user's Preferences folder
        assert!(deny_reason(Path::new("/Users/bob/Library/Preferences/com.vendor.app.plist"), home).is_some());
        assert!(deny_reason(Path::new("/Library/Preferences/com.vendor.app.plist"), home).is_some());
        // and it does not open anything else that was protected
        assert!(p("Library/Keychains/com.vendor.app.plist").is_some());
        assert!(p("Library/Mail/com.vendor.app.plist").is_some());
    }
}
