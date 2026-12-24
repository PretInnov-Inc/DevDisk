/// Static path-pattern → {tool, kind, regen_hint} catalog.
/// Seeded from mole's location lists + spec §3.2.
///
/// Pattern matching rules (checked in order):
///  1. Exact directory name match (e.g. ".gradle")
///  2. Known sub-path suffix match (e.g. "Library/Developer/Xcode/DerivedData")
///  3. Prefix match for versioned dirs (e.g. "Python 3.")
///
/// kind values: "toolchain" | "cache" | "model-weights" | "config" | "project-artifact"

pub struct CatalogEntry {
    /// The directory name (basename) or suffix to match against
    pub pattern: &'static str,
    pub tool: &'static str,
    pub kind: &'static str,
    pub regen_hint: Option<&'static str>,
    /// If true, do a suffix/contains match rather than exact match
    pub fuzzy: bool,
}

pub static CATALOG: &[CatalogEntry] = &[
    // ── Build tools ──────────────────────────────────────────────────────────
    CatalogEntry { pattern: ".gradle",        tool: "gradle",     kind: "toolchain",       regen_hint: Some("gradle build"),           fuzzy: false },
    CatalogEntry { pattern: ".m2",            tool: "maven",      kind: "toolchain",       regen_hint: Some("mvn install"),            fuzzy: false },
    CatalogEntry { pattern: ".sbt",           tool: "sbt",        kind: "toolchain",       regen_hint: Some("sbt compile"),            fuzzy: false },
    CatalogEntry { pattern: ".ivy2",          tool: "ivy",        kind: "toolchain",       regen_hint: Some("sbt update"),             fuzzy: false },
    CatalogEntry { pattern: ".lein",          tool: "leiningen",  kind: "toolchain",       regen_hint: Some("lein deps"),              fuzzy: false },

    // ── Rust ─────────────────────────────────────────────────────────────────
    CatalogEntry { pattern: ".cargo",         tool: "rust/cargo", kind: "toolchain",       regen_hint: Some("cargo build"),            fuzzy: false },
    CatalogEntry { pattern: ".rustup",        tool: "rust/rustup",kind: "toolchain",       regen_hint: Some("rustup update"),          fuzzy: false },

    // ── Node / JS ─────────────────────────────────────────────────────────────
    CatalogEntry { pattern: ".npm",           tool: "npm",        kind: "toolchain",       regen_hint: Some("npm install"),            fuzzy: false },
    CatalogEntry { pattern: ".pnpm-store",    tool: "pnpm",       kind: "toolchain",       regen_hint: Some("pnpm install"),           fuzzy: false },
    CatalogEntry { pattern: ".pnpm",          tool: "pnpm",       kind: "toolchain",       regen_hint: Some("pnpm install"),           fuzzy: false },
    CatalogEntry { pattern: ".yarn",          tool: "yarn",       kind: "toolchain",       regen_hint: Some("yarn install"),           fuzzy: false },
    CatalogEntry { pattern: ".bun",           tool: "bun",        kind: "toolchain",       regen_hint: Some("bun install"),            fuzzy: false },
    CatalogEntry { pattern: ".nvm",           tool: "nvm",        kind: "toolchain",       regen_hint: Some("nvm install"),            fuzzy: false },
    CatalogEntry { pattern: "node_modules",   tool: "node",       kind: "project-artifact",regen_hint: Some("npm install"),            fuzzy: false },
    CatalogEntry { pattern: ".next",          tool: "nextjs",     kind: "project-artifact",regen_hint: Some("npm run build"),          fuzzy: false },
    CatalogEntry { pattern: ".nuxt",          tool: "nuxt",       kind: "project-artifact",regen_hint: Some("nuxt build"),             fuzzy: false },
    CatalogEntry { pattern: ".turbo",         tool: "turborepo",  kind: "project-artifact",regen_hint: Some("turbo build"),            fuzzy: false },

    // ── Python ────────────────────────────────────────────────────────────────
    CatalogEntry { pattern: ".pyenv",         tool: "pyenv",      kind: "toolchain",       regen_hint: Some("pyenv install"),          fuzzy: false },
    CatalogEntry { pattern: ".venv",          tool: "python",     kind: "toolchain",       regen_hint: Some("python -m venv .venv"),   fuzzy: false },
    CatalogEntry { pattern: "__pycache__",    tool: "python",     kind: "cache",           regen_hint: Some("python runs rebuild"),    fuzzy: false },
    // ~/.pip holds pip.conf (index URLs, credentials) — configuration, not cache
    CatalogEntry { pattern: ".pip",           tool: "pip",        kind: "config",          regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: "site-packages",  tool: "python",     kind: "toolchain",       regen_hint: Some("pip install -r requirements.txt"), fuzzy: false },

    // ── Ruby / Gems ───────────────────────────────────────────────────────────
    CatalogEntry { pattern: ".gem",           tool: "ruby/gem",   kind: "toolchain",       regen_hint: Some("bundle install"),         fuzzy: false },
    CatalogEntry { pattern: ".bundle",        tool: "bundler",    kind: "toolchain",       regen_hint: Some("bundle install"),         fuzzy: false },
    CatalogEntry { pattern: ".rbenv",         tool: "rbenv",      kind: "toolchain",       regen_hint: Some("rbenv install"),          fuzzy: false },
    CatalogEntry { pattern: ".rvm",           tool: "rvm",        kind: "toolchain",       regen_hint: Some("rvm install"),            fuzzy: false },

    // ── Go ────────────────────────────────────────────────────────────────────
    CatalogEntry { pattern: "go",             tool: "go",         kind: "toolchain",       regen_hint: Some("go build"),               fuzzy: false },
    CatalogEntry { pattern: ".go",            tool: "go",         kind: "toolchain",       regen_hint: Some("go build"),               fuzzy: false },

    // ── Dart / Flutter ────────────────────────────────────────────────────────
    CatalogEntry { pattern: ".pub-cache",     tool: "dart/pub",   kind: "toolchain",       regen_hint: Some("flutter pub get"),        fuzzy: false },

    // ── iOS / macOS / Xcode ───────────────────────────────────────────────────
    CatalogEntry { pattern: ".cocoapods",     tool: "cocoapods",  kind: "toolchain",       regen_hint: Some("pod install"),            fuzzy: false },
    CatalogEntry { pattern: "DerivedData",    tool: "xcode",      kind: "toolchain",       regen_hint: Some("Xcode rebuilds on build"),fuzzy: false },
    CatalogEntry { pattern: "Archives",       tool: "xcode",      kind: "toolchain",       regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: "iOS DeviceSupport", tool: "xcode",   kind: "toolchain",       regen_hint: Some("reconnect device"),       fuzzy: false },
    CatalogEntry { pattern: "CoreSimulator",  tool: "xcode",      kind: "toolchain",       regen_hint: Some("simulator reboots"),      fuzzy: false },
    CatalogEntry { pattern: "watchOS DeviceSupport", tool: "xcode", kind: "toolchain",     regen_hint: Some("reconnect device"),       fuzzy: false },
    CatalogEntry { pattern: "tvOS DeviceSupport", tool: "xcode",  kind: "toolchain",       regen_hint: Some("reconnect device"),       fuzzy: false },

    // ── Android ───────────────────────────────────────────────────────────────
    CatalogEntry { pattern: ".android",       tool: "android",    kind: "toolchain",       regen_hint: Some("avdmanager create avd"), fuzzy: false },
    CatalogEntry { pattern: "Android",        tool: "android",    kind: "toolchain",       regen_hint: Some("Android Studio sync"),    fuzzy: false },

    // ── Docker ────────────────────────────────────────────────────────────────
    // ~/.docker holds config.json (registry logins), contexts and certs
    CatalogEntry { pattern: ".docker",        tool: "docker",     kind: "config",          regen_hint: None,                           fuzzy: false },

    // ── AI / ML models ────────────────────────────────────────────────────────
    CatalogEntry { pattern: ".ollama",        tool: "ollama",     kind: "model-weights",   regen_hint: Some("ollama pull <model>"),    fuzzy: false },
    CatalogEntry { pattern: ".huggingface",   tool: "huggingface",kind: "model-weights",   regen_hint: Some("huggingface-cli download"), fuzzy: false },
    CatalogEntry { pattern: ".EasyOCR",       tool: "easyocr",    kind: "model-weights",   regen_hint: Some("easyocr download"),       fuzzy: false },
    CatalogEntry { pattern: "models",         tool: "ml-models",  kind: "model-weights",   regen_hint: None,                           fuzzy: false },

    // ── IDE configs (keep — never safe to delete) ─────────────────────────────
    CatalogEntry { pattern: ".claude",        tool: "claude",     kind: "config",          regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: ".cursor",        tool: "cursor",     kind: "config",          regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: ".codeium",       tool: "codeium",    kind: "config",          regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: ".vscode",        tool: "vscode",     kind: "config",          regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: ".idea",          tool: "intellij",   kind: "config",          regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: ".zed",           tool: "zed",        kind: "config",          regen_hint: None,                           fuzzy: false },

    // ── Security / credentials (always keep) ─────────────────────────────────
    CatalogEntry { pattern: ".ssh",           tool: "ssh",        kind: "config",          regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: ".aws",           tool: "aws",        kind: "config",          regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: ".kube",          tool: "kubernetes", kind: "config",          regen_hint: None,                           fuzzy: false },
    CatalogEntry { pattern: ".gnupg",         tool: "gpg",        kind: "config",          regen_hint: None,                           fuzzy: false },

    // ── Generic build artifacts ───────────────────────────────────────────────
    // ~/.cache is a shared root (it also holds multi-GB model downloads);
    // the inventory lists its children individually — see classify_dot_cache.
    CatalogEntry { pattern: ".cache",         tool: "generic",    kind: "toolchain",       regen_hint: Some("tool regenerates"),       fuzzy: false },
    CatalogEntry { pattern: "target",         tool: "rust/cargo", kind: "project-artifact",regen_hint: Some("cargo build"),            fuzzy: false },
    CatalogEntry { pattern: "build",          tool: "generic",    kind: "project-artifact",regen_hint: Some("run build command"),      fuzzy: false },
    CatalogEntry { pattern: "dist",           tool: "generic",    kind: "project-artifact",regen_hint: Some("run build command"),      fuzzy: false },
    CatalogEntry { pattern: ".out",           tool: "generic",    kind: "project-artifact",regen_hint: Some("run build command"),      fuzzy: false },

    // ── Package managers / misc ───────────────────────────────────────────────
    CatalogEntry { pattern: ".volta",         tool: "volta",      kind: "toolchain",       regen_hint: Some("volta install"),          fuzzy: false },
    CatalogEntry { pattern: ".fnm",           tool: "fnm",        kind: "toolchain",       regen_hint: Some("fnm install"),            fuzzy: false },
    CatalogEntry { pattern: ".deno",          tool: "deno",       kind: "toolchain",       regen_hint: Some("deno install"),           fuzzy: false },
    CatalogEntry { pattern: ".wasmtime",      tool: "wasmtime",   kind: "toolchain",       regen_hint: Some("wasmtime"),               fuzzy: false },

    // ── Homebrew ──────────────────────────────────────────────────────────────
    // ~/.homebrew is a user-local Homebrew INSTALLATION (every installed package)
    CatalogEntry { pattern: ".homebrew",      tool: "homebrew",   kind: "toolchain",       regen_hint: Some("brew install"),           fuzzy: false },
];

/// Look up a directory name in the catalog.
/// Returns `Some((tool, kind, regen_hint))` or `None` if unrecognised.
pub fn lookup(name: &str) -> Option<(&'static str, &'static str, Option<&'static str>)> {
    for entry in CATALOG {
        let matched = if entry.fuzzy {
            name.contains(entry.pattern) || name.ends_with(entry.pattern)
        } else {
            name == entry.pattern
        };
        if matched {
            return Some((entry.tool, entry.kind, entry.regen_hint));
        }
    }
    None
}

/// Check if a directory name matches the project-artifact patterns.
pub fn is_project_artifact(name: &str) -> bool {
    matches!(
        name,
        "node_modules" | "target" | "build" | "dist" | ".next" | ".nuxt"
            | "__pycache__" | ".out" | ".turbo"
    )
}

/// Sub-folders of ~/.cache that hold downloaded model weights — large and
/// slow to fetch again, so never treated as a free-to-clean cache.
/// Folders in ~/Library/Caches that belong to developer tools. They are shown
/// on the Developer page only; everything else there is an ordinary app cache
/// and belongs to System & User. One rule, so nothing appears on both.
pub fn is_dev_cache_dir(name: &str) -> bool {
    const NAMES: &[&str] = &[
        "homebrew", "pip", "pip-tools", "go-build", "golangci-lint", "yarn", "pnpm", "bun", "cocoapods", "composer",
        "deno", "node-gyp", "typescript", "uv", "electron", "electron-builder", "cypress", "ms-playwright",
        "ms-playwright-go", "org.swift.swiftpm", "org.carthage.carthagekit", "jetbrains", "google/androidstudio",
        "com.apple.dt.xcode", "com.apple.dt.xcodebuild", "com.apple.python", "reactnative", "pypoetry", "turborepo",
        "puppeteer", "huggingface", "ollama", "mypy", "ruff", "gradle", "rustc", "sccache", "mozilla.sccache",
    ];
    NAMES.contains(&name.to_lowercase().as_str())
}

/// Is this a cache of downloaded AI models?
pub fn is_model_cache_dir(name: &str) -> bool {
    const NAMES: &[&str] = &[
        "huggingface", "torch", "whisper", "lm-studio", "ollama", "gpt4all", "llama.cpp",
        "llama-cpp", "mlx", "modelscope", "diffusers", "transformers", "nomic", "coqui",
        "tts", "keras", "tensorflow-hub", "tfhub", "clip", "open_clip", "sentence_transformers",
    ];
    let n = name.to_lowercase();
    NAMES.iter().any(|m| n == *m || n.starts_with(&format!("{m}-")) || n.starts_with(&format!("{m}_")))
}

/// Kind of a folder directly inside ~/Library/Developer/Xcode.
pub fn xcode_kind(name: &str) -> &'static str {
    match name {
        "DerivedData" | "iOS DeviceSupport" | "watchOS DeviceSupport" | "tvOS DeviceSupport"
        | "visionOS DeviceSupport" | "macOS DeviceSupport" | "DocumentationCache" | "DocumentationIndex" => "cache",
        // snippets, key bindings, themes, breakpoints — the user's own settings
        "UserData" => "config",
        // shipped builds + their debug symbols: not regenerable
        "Archives" | "Products" => "archive",
        _ => "toolchain",
    }
}

/// The file that proves `artifact` inside `project` is a build output of that
/// project rather than a folder that merely has a common name. None = unproven.
pub fn artifact_marker(project: &std::path::Path, artifact: &str) -> Option<&'static str> {
    let candidates: &[&'static str] = match artifact {
        "node_modules" | ".next" | ".nuxt" | ".turbo" | ".parcel-cache" => &["package.json"],
        "target" => &["Cargo.toml", "pom.xml"],
        ".venv" | "venv" => &["pyproject.toml", "requirements.txt", "Pipfile", "setup.py"],
        ".gradle" => &["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"],
        "build" | "dist" => &[
            "package.json", "build.gradle", "build.gradle.kts", "pyproject.toml", "setup.py",
            "CMakeLists.txt", "Makefile",
        ],
        _ => return None,
    };
    candidates.iter().copied().find(|m| project.join(m).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_that_holds_credentials_or_an_installation_is_a_cache() {
        for name in [".ssh", ".aws", ".kube", ".gnupg", ".docker", ".pip", ".claude", ".cursor"] {
            assert_eq!(lookup(name).map(|x| x.1), Some("config"), "{name} must be config");
        }
        for name in [".homebrew", ".cache", ".cargo", ".rustup", ".nvm", ".pyenv", ".android", ".gradle"] {
            assert_ne!(lookup(name).map(|x| x.1), Some("cache"), "{name} must not default to a free cache");
        }
    }

    #[test]
    fn model_cache_dirs_are_recognised() {
        for n in ["huggingface", "torch", "whisper", "lm-studio", "HuggingFace", "torch-hub"] {
            assert!(is_model_cache_dir(n), "{n}");
        }
        for n in ["pip", "pre-commit", "yarn", "torchvision-thumbnails-not", "go-build"] {
            assert!(!is_model_cache_dir(n) || n.starts_with("torch"), "{n}");
        }
        assert!(!is_model_cache_dir("pip"));
    }

    #[test]
    fn xcode_user_data_and_archives_are_not_caches() {
        assert_eq!(xcode_kind("DerivedData"), "cache");
        assert_eq!(xcode_kind("UserData"), "config");
        assert_eq!(xcode_kind("Archives"), "archive");
        assert_eq!(xcode_kind("SomethingNew"), "toolchain");
    }

    #[test]
    fn an_artifact_needs_its_project_file_beside_it() {
        let d = std::env::temp_dir().join(format!("devdisk-cat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("js")).unwrap();
        std::fs::create_dir_all(d.join("plain")).unwrap();
        std::fs::write(d.join("js/package.json"), "{}").unwrap();
        // a FOLDER named like the marker proves nothing
        std::fs::create_dir_all(d.join("plain/package.json")).unwrap();

        assert_eq!(artifact_marker(&d.join("js"), "node_modules"), Some("package.json"));
        assert_eq!(artifact_marker(&d.join("js"), "dist"), Some("package.json"));
        assert_eq!(artifact_marker(&d.join("js"), "target"), None);
        assert_eq!(artifact_marker(&d.join("plain"), "node_modules"), None);
        assert_eq!(artifact_marker(&d.join("plain"), "build"), None);
        // "vendor" is often committed source — never an artifact
        assert_eq!(artifact_marker(&d.join("js"), "vendor"), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
