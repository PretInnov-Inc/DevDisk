/// What DevDisk may update without asking, and why everything else waits.
///
/// An update that breaks something at night is worse than one that comes a day
/// later. So this says yes only where a new version is unlikely to change how
/// things work, and always says why.

use super::Found;
use serde::Serialize;

/// Programs that keep data in files of their own version, or serve others.
const SERVERS: &[&str] = &[
    "postgresql", "pgvector", "postgis", "mysql", "mariadb", "percona-server", "mongodb-community", "mongodb-enterprise", "redis", "valkey",
    "memcached", "rabbitmq", "kafka", "elasticsearch", "opensearch", "influxdb", "neo4j", "cassandra", "minio", "etcd", "nginx", "httpd",
    "caddy", "traefik", "dnsmasq", "docker", "docker-desktop", "colima", "podman", "orbstack", "supabase",
];

/// Projects are tied to a version of these.
const LANGUAGES: &[&str] = &[
    "python", "node", "ruby", "php", "openjdk", "temurin", "go", "rust", "llvm", "gcc", "deno", "bun", "perl", "erlang", "elixir", "dotnet",
    "dotnet-sdk", "kotlin", "scala", "swift", "lua", "julia", "r", "gradle", "maven", "pnpm", "yarn", "npm", "cocoapods", "android-studio",
];

/// What stands between this Mac and the network, or reads files from strangers.
const PROTECTS: &[&str] = &[
    "ca-certificates", "certifi", "openssl", "gnutls", "libressl", "nss", "krb5", "gnupg", "gpgme", "libgcrypt", "libssh", "libssh2", "openssh",
    "curl", "wget", "git", "sqlite", "libarchive", "xz", "libxml2", "expat", "libpng", "jpeg-turbo", "libtiff", "webp", "libnghttp2", "sudo",
    "wireguard-tools", "google-chrome", "firefox", "brave-browser", "microsoft-edge", "arc", "vivaldi", "opera", "1password", "bitwarden",
    "keepassxc", "tailscale", "thunderbird", "signal",
];

/// `mongodb/brew/mongodb-community@8.0` → `mongodb-community`
fn plain(name: &str) -> &str {
    let last = name.rsplit('/').next().unwrap_or(name);
    last.split('@').next().filter(|s| !s.is_empty()).unwrap_or(last)
}

fn listed(list: &[&str], name: &str) -> bool {
    list.contains(&plain(name))
}

/// From Homebrew itself. Anyone can call a package "git" in a list of their own.
fn official(name: &str) -> bool {
    !name.contains('/') || name.starts_with("homebrew/")
}

pub fn is_server(name: &str) -> bool {
    listed(SERVERS, name)
}

// ── Versions ──────────────────────────────────────────────────────────────────

/// The numbers of a version: `7.1.9 (88375)` → 7, 1, 9 and `4.1.1_2` → 4, 1, 1, 2.
fn numbers(v: &str) -> Vec<u64> {
    let first = v.trim().split([' ', ',', '+']).next().unwrap_or_default();
    first.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect()
}

/// Is `to` surely newer? "2.5.0" does not follow "2026.1.14", even if a
/// registry calls it the latest. Unclear counts as no.
pub fn is_newer(from: &str, to: &str) -> bool {
    let (a, b) = (numbers(from), numbers(to));
    a.iter().zip(&b).find(|(x, y)| x != y).map(|(x, y)| y > x).unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Jump {
    Small,
    Medium,
    Big,
}

pub fn jump(from: &str, to: &str) -> Jump {
    let (a, b) = (numbers(from), numbers(to));
    // a year in front says nothing about how much changed
    let dated = |v: &[u64]| v.first().map(|n| (2000..2100).contains(n)).unwrap_or(false);
    match a.iter().zip(&b).position(|(x, y)| x != y) {
        Some(0) if dated(&a) && dated(&b) => Jump::Medium,
        Some(0) => Jump::Big,
        Some(1) => Jump::Medium,
        Some(_) => Jump::Small,
        // nothing to compare, or only a rebuild of the same version
        None if a.is_empty() || b.is_empty() => Jump::Big,
        None => Jump::Small,
    }
}

// ── The decision ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Decision {
    /// auto · waits (auto, but not at this moment) · you · never · elsewhere
    pub state: String,
    pub why: String,
}

fn say(state: &str, why: impl Into<String>) -> Decision {
    Decision { state: state.into(), why: why.into() }
}

/// `mode`: off · security · matters. `rule`: the user's own choice for this
/// one ("always", "never"). `busy`: what is using it right now.
pub fn decide(f: &Found, mode: &str, rule: Option<&str>, busy: Option<&str>) -> Decision {
    if rule == Some("never") {
        return say("never", "You told DevDisk to leave it alone.");
    }
    match f.source.as_str() {
        "appstore" => return say("elsewhere", "Only the App Store can install it."),
        "macos" => return say("elsewhere", "Installed by macOS, in Software Update."),
        "app" if f.updates_itself => return say("elsewhere", "It updates itself. Opening it is usually enough."),
        "app" => return say("elsewhere", "Not installed with Homebrew. Get the new version from its maker."),
        _ => {}
    }
    if f.pinned {
        return say("you", "Pinned in Homebrew, so it stays at this version.");
    }
    if f.admin {
        return say("you", "Its installer asks for an administrator password.");
    }
    let now = |why: &str| match busy {
        Some(b) => say("waits", format!("{b}. It is updated once that has ended.")),
        None => say("auto", why),
    };
    if rule == Some("always") {
        return now("You chose to have it updated by itself.");
    }
    if mode == "off" {
        return say("you", "Updating by itself is switched off.");
    }
    if let Some(why) = matters(f, mode) {
        return now(why);
    }
    say("you", waits_for_you(f, mode))
}

/// The heart of it: is this worth doing by itself, and safe enough? Returns
/// the reason, or None to leave it to the user.
fn matters(f: &Found, mode: &str) -> Option<&'static str> {
    let size = jump(&f.from, &f.to);
    if !matches!(f.source.as_str(), "formula" | "cask") || is_server(&f.name) || size == Jump::Big {
        return None;
    }
    if listed(LANGUAGES, &f.name) {
        return (mode == "matters" && size == Jump::Small && f.asked_for).then_some("Only fixes, within the version your projects use.");
    }
    if official(&f.name) && listed(PROTECTS, &f.name) {
        return Some("Protects this Mac.");
    }
    (mode == "matters" && f.asked_for).then_some("You installed it yourself.")
}

fn waits_for_you(f: &Found, mode: &str) -> &'static str {
    if is_server(&f.name) {
        "Holds data or serves other programs. Choose a quiet moment."
    } else if matches!(f.source.as_str(), "npm" | "pnpm") {
        "Comes from a public registry nobody checks beforehand."
    } else if listed(LANGUAGES, &f.name) {
        "Projects can depend on the version you have."
    } else if jump(&f.from, &f.to) == Jump::Big {
        "A big step. It may work differently afterwards."
    } else if !f.asked_for {
        "Part of other programs. It comes along when they need it."
    } else if mode == "security" {
        "Not about security."
    } else {
        "Your decision."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(source: &str, name: &str, from: &str, to: &str) -> Found {
        Found { id: format!("{source}:{name}"), source: source.into(), name: name.into(), from: from.into(), to: to.into(), asked_for: true, ..Default::default() }
    }
    fn state(f: &Found, mode: &str) -> String {
        decide(f, mode, None, None).state
    }

    #[test]
    fn a_lower_number_is_never_an_update() {
        assert!(!is_newer("2026.1.14", "2.5.0"));
        assert!(is_newer("7.1.9 (88375)", "7.3.0.93366"));
        assert!(is_newer("3.0.23", "3.0.24"));
        assert!(!is_newer("2026.2", "2026.2.3.7"), "the app only shows less of its version");
        assert!(!is_newer("1.10.0", "1.10.0b") && !is_newer("", "2.0") && !is_newer("x", "y"));
    }

    #[test]
    fn steps_are_measured_by_the_first_number_that_changed() {
        assert_eq!(jump("4.5.0", "4.5.2"), Jump::Small);
        assert_eq!(jump("8.10.3", "8.12.2"), Jump::Medium);
        assert_eq!(jump("24.1", "26.0"), Jump::Big);
        assert_eq!(jump("2026.11.0", "2027.1.0"), Jump::Medium);
        assert_eq!(jump("2026-11-05", "2026-12-03"), Jump::Medium);
        assert_eq!(jump("1.4.4", "1.4.4_1"), Jump::Small);
        assert_eq!(jump("abc", "def"), Jump::Big, "unknown is treated as risky");
    }

    #[test]
    fn what_matters_goes_by_itself() {
        assert_eq!(state(&found("formula", "cmake", "4.5.0", "4.5.2"), "matters"), "auto");
        assert_eq!(state(&found("formula", "openssl@4", "4.1.0", "4.1.1"), "security"), "auto");
        assert_eq!(state(&found("formula", "cmake", "4.5.0", "4.5.2"), "security"), "you");
        assert_eq!(state(&found("formula", "python@3.15", "3.15.2", "3.15.3"), "matters"), "auto");
        let part = Found { asked_for: false, ..found("formula", "x265", "4.1", "4.2") };
        assert_eq!(state(&part, "matters"), "you");
    }

    #[test]
    fn a_borrowed_name_does_not_count_as_protection() {
        let of = |n: &str| Found { asked_for: false, ..found("formula", n, "2.9.0", "2.9.1") };
        assert_eq!(state(&of("git"), "security"), "auto");
        assert_eq!(state(&of("homebrew/core/git"), "security"), "auto");
        assert_eq!(state(&of("someone/tools/git"), "security"), "you");
        assert_eq!(state(&of("someone/tools/git"), "matters"), "you");
    }

    #[test]
    fn risky_updates_wait_for_the_user() {
        for (n, a, b) in [("mongodb/brew/mongodb-community@8.0", "8.0.1", "8.0.2"), ("postgresql@18", "18.7", "18.8"), ("redis", "8.10.3", "8.10.4"),
            ("node", "26.1.0", "26.2.0"), ("cmake", "4.5.0", "5.0.0"), ("git", "2.9", "3.0")] {
            assert_eq!(state(&found("formula", n, a, b), "matters"), "you", "{n}");
        }
        assert_eq!(state(&found("npm", "some-tool", "1.0.0", "1.0.1"), "matters"), "you");
        let f = found("formula", "cmake", "4.5.0", "4.5.2");
        assert_eq!(state(&Found { pinned: true, ..f.clone() }, "matters"), "you");
        assert_eq!(state(&Found { admin: true, ..f.clone() }, "matters"), "you");
        assert_eq!(state(&f, "off"), "you");
        assert_eq!(decide(&f, "matters", None, Some("make is using it")).state, "waits");
    }

    #[test]
    fn the_users_own_rule_comes_first() {
        let f = found("npm", "some-tool", "1.0.0", "2.0.0");
        assert_eq!(decide(&f, "off", Some("always"), None).state, "auto");
        assert_eq!(decide(&f, "matters", Some("never"), None).state, "never");
        let pkg = Found { admin: true, ..found("cask", "zoom", "7.1", "7.3") };
        assert_eq!(decide(&pkg, "matters", Some("always"), None).state, "you", "nobody is there to type a password at night");
        assert_eq!(decide(&found("appstore", "1", "1", "2"), "matters", Some("always"), None).state, "elsewhere");
    }
}
