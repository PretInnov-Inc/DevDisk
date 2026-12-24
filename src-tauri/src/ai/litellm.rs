/// The only way DevDisk talks to a language model: LiteLLM, one interface in
/// front of every provider.
///
/// Two ways to use it:
///   managed — DevDisk runs its own LiteLLM on this Mac, reachable only from
///             this Mac and only with a password made up at each start. It
///             starts when first needed and stops when idle.
///   remote  — a LiteLLM server the user already has.
///
/// Provider keys live in one private file and reach LiteLLM through its
/// environment: they are never written to its config and never sent to the
/// window. The window only learns whether a key is there.

use crate::ai::items::lenient_verdicts;
use crate::ai::prompts::CATEGORIZER_SYSTEM_PROMPT;
use crate::settings::Settings;
use crate::types::Verdict;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Pinned: a new release is only used after someone looked at it.
pub const VERSION: &str = "1.115.0";

struct Provider {
    /// LiteLLM's own prefix, as in `anthropic/claude-…`.
    id: &'static str,
    name: &'static str,
    /// key · login · local · endpoint (key and address)
    kind: &'static str,
    /// Suggested model, or the address for a local server.
    hint: &'static str,
}

const fn p(id: &'static str, name: &'static str, kind: &'static str, hint: &'static str) -> Provider {
    Provider { id, name, kind, hint }
}

const PROVIDERS: &[Provider] = &[
    p("chatgpt", "ChatGPT subscription", "login", "gpt-6.1-sol"),
    p("github_copilot", "GitHub Copilot", "login", ""),
    p("anthropic", "Anthropic", "key", "claude-sonnet-5-6"),
    p("openai", "OpenAI", "key", "gpt-6-luna"),
    p("gemini", "Google Gemini", "key", ""),
    p("xai", "xAI", "key", ""),
    p("mistral", "Mistral", "key", ""),
    p("deepseek", "DeepSeek", "key", ""),
    p("groq", "Groq", "key", ""),
    p("openrouter", "OpenRouter", "key", ""),
    p("cohere", "Cohere", "key", ""),
    p("together_ai", "Together AI", "key", ""),
    p("fireworks_ai", "Fireworks AI", "key", ""),
    p("perplexity", "Perplexity", "key", ""),
    p("cerebras", "Cerebras", "key", ""),
    p("nvidia_nim", "NVIDIA NIM", "key", ""),
    p("huggingface", "Hugging Face", "key", ""),
    p("azure", "Azure OpenAI", "endpoint", "https://NAME.openai.azure.com"),
    p("ollama_chat", "Ollama", "local", "http://localhost:11434"),
    p("lm_studio", "LM Studio", "local", "http://localhost:1234/v1"),
    p("hosted_vllm", "vLLM", "local", "http://localhost:8000/v1"),
];

const CHATGPT_MODELS: &[&str] = &["gpt-6.1-sol", "gpt-6-luna"];

// ── Keys ──────────────────────────────────────────────────────────────────────

#[derive(Clone, Default, Serialize, Deserialize)]
struct Access {
    #[serde(default)]
    key: String,
    #[serde(default)]
    base: String,
}

type Keys = BTreeMap<String, Access>;
/// Entry of the keys file for the user's own LiteLLM server.
const REMOTE: &str = "_remote";

fn data_dir() -> Result<PathBuf> {
    let dir = dirs::home_dir().context("cannot locate the home folder")?.join(".devdisk/litellm");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn keys_file() -> Result<PathBuf> {
    Ok(data_dir()?.join("keys.json"))
}

fn load_keys() -> Keys {
    keys_file().ok().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Any LiteLLM prefix is accepted, so providers not on the list work too.
fn valid_id(id: &str) -> bool {
    id == REMOTE || (!id.is_empty() && id.len() < 40 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && !id.starts_with('_'))
}

/// Which server an address means, whatever path follows. None: the provider's own.
fn origin(base: &str) -> Option<String> {
    reqwest::Url::parse(base.trim()).ok().map(|u| u.origin().ascii_serialization())
}

/// Used by signing in. Such an account only ever talks to its own provider:
/// with another address, the sign-in itself would be sent there.
fn signs_in(id: &str) -> bool {
    PROVIDERS.iter().any(|p| p.id == id && p.kind == "login")
}

/// Store access to one provider. An empty `key` keeps the stored one, but only
/// for the server it was entered for.
pub fn set_access(id: &str, key: &str, base: &str) -> Result<()> {
    if !valid_id(id) {
        bail!("provider names use small letters, digits and _");
    }
    if signs_in(id) {
        bail!("Sign in to this provider instead. It takes no key or address.");
    }
    let (key, base) = (key.trim(), base.trim().trim_end_matches('/'));
    if key.len() > 4000 || key.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("this does not look like a key");
    }
    if !base.is_empty() {
        check_url(base)?;
    }
    if id == REMOTE && base.is_empty() {
        bail!("enter the address of your server first");
    }
    let mut keys = load_keys();
    change(keys.entry(id.to_string()).or_default(), key, base)?;
    crate::settings::write_private(&keys_file()?, &serde_json::to_string_pretty(&keys)?)?;
    stop(); // the next request starts with the new access
    Ok(())
}

fn change(entry: &mut Access, key: &str, base: &str) -> Result<()> {
    if !key.is_empty() {
        entry.key = key.into();
    } else if !entry.key.is_empty() && origin(&entry.base) != origin(base) {
        bail!("The saved key belongs to another address. Paste the key for this one, or choose Forget first.");
    }
    entry.base = base.into();
    Ok(())
}

pub fn forget_access(id: &str) -> Result<()> {
    let mut keys = load_keys();
    keys.remove(id);
    crate::settings::write_private(&keys_file()?, &serde_json::to_string_pretty(&keys)?)?;
    if matches!(id, "chatgpt" | "github_copilot") {
        // our own copy of the sign-in, not one made by another program
        let _ = std::fs::remove_dir_all(data_dir()?.join(id));
    }
    stop();
    Ok(())
}

/// Keys must not cross a network in the clear.
fn check_url(url: &str) -> Result<()> {
    let u = reqwest::Url::parse(url).context("this is not an address like https://host:port")?;
    let host = u.host_str().unwrap_or_default().to_string();
    let private = host == "localhost"
        || host.ends_with(".local")
        || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().map(|ip| match ip {
            std::net::IpAddr::V4(v) => v.is_loopback() || v.is_private(),
            std::net::IpAddr::V6(v) => v.is_loopback(),
        }).unwrap_or(false);
    match u.scheme() {
        "https" => Ok(()),
        "http" if private => Ok(()),
        "http" => bail!("use https for a server outside your own network"),
        _ => bail!("the address must start with https://"),
    }
}

// ── What the Settings page shows ──────────────────────────────────────────────

#[derive(Debug, Serialize)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub hint: String,
    pub base: String,
    /// A key is stored, the account is signed in, or the address is set.
    pub connected: bool,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub installed: bool,
    pub version: String,
    pub pinned_version: String,
    pub running: bool,
    pub can_install: bool,
    pub remote_key: bool,
    pub providers: Vec<ProviderInfo>,
}

pub fn status() -> Status {
    let keys = load_keys();
    let mut providers: Vec<ProviderInfo> = PROVIDERS
        .iter()
        .map(|p| {
            let a = keys.get(p.id).cloned().unwrap_or_default();
            ProviderInfo {
                id: p.id.into(),
                name: p.name.into(),
                kind: p.kind.into(),
                hint: p.hint.into(),
                connected: connected(p.id, p.kind, &a),
                base: a.base,
            }
        })
        .collect();
    for (id, a) in keys.iter().filter(|(id, _)| *id != REMOTE && !PROVIDERS.iter().any(|p| p.id == *id)) {
        providers.push(ProviderInfo { id: id.clone(), name: id.clone(), kind: "endpoint".into(), hint: String::new(), base: a.base.clone(), connected: true });
    }
    let bin = binary();
    Status {
        installed: bin.is_some(),
        version: bin.as_deref().map(version_of).unwrap_or_default(),
        pinned_version: VERSION.into(),
        running: RUNNING.lock().map(|r| r.is_some()).unwrap_or(false),
        can_install: crate::system::tool_flush::find_bin("uv").is_some() || crate::setup::find_brew().is_some(),
        remote_key: keys.get(REMOTE).map(|a| !a.key.is_empty()).unwrap_or(false),
        providers,
    }
}

fn connected(id: &str, kind: &str, a: &Access) -> bool {
    match kind {
        "login" => data_dir().map(|d| std::fs::read_dir(d.join(id)).map(|mut r| r.next().is_some()).unwrap_or(false)).unwrap_or(false),
        "local" => !a.base.is_empty(),
        "endpoint" => !a.key.is_empty() && !a.base.is_empty(),
        _ => !a.key.is_empty(),
    }
}

// ── Installing ────────────────────────────────────────────────────────────────

fn our_binary() -> Result<PathBuf> {
    Ok(data_dir()?.join("bin/litellm"))
}

fn binary() -> Option<PathBuf> {
    our_binary().ok().filter(|p| p.exists()).or_else(|| crate::system::tool_flush::find_bin("litellm"))
}

fn version_of(bin: &Path) -> String {
    // the package folder next to the program says it without starting Python
    let root = bin.canonicalize().ok().and_then(|p| Some(p.parent()?.parent()?.join("lib")));
    let found = root.and_then(|r| glob::glob(&format!("{}/python*/site-packages/litellm-*.dist-info", r.display())).ok()?.flatten().next());
    found
        .and_then(|p| Some(p.file_name()?.to_str()?.strip_prefix("litellm-")?.strip_suffix(".dist-info")?.to_string()))
        .unwrap_or_default()
}

fn uv(args: &[&str]) -> Result<Command> {
    let dir = data_dir()?;
    let uv = crate::system::tool_flush::find_bin("uv").context("uv is needed to install LiteLLM")?;
    let mut cmd = Command::new(uv);
    // a home of its own: no other Python tool on this Mac is touched
    cmd.args(args).env("UV_TOOL_DIR", dir.join("tools")).env("UV_TOOL_BIN_DIR", dir.join("bin"));
    Ok(cmd)
}

/// Install the pinned version into DevDisk's own folder.
pub fn install(tell: &(dyn Fn(&str) + Sync)) -> Result<()> {
    let package = format!("litellm[proxy]=={VERSION}");
    stream(uv(&["tool", "install", "--force", &package])?, Duration::from_secs(15 * 60), tell)?;
    if !our_binary()?.exists() {
        bail!("the installation finished, but LiteLLM is not there");
    }
    Ok(())
}

pub fn uninstall() -> Result<()> {
    stop();
    let out = crate::proc::run_with_timeout(uv(&["tool", "uninstall", "litellm"])?, Duration::from_secs(120))?;
    if !out.success() {
        bail!("{}", out.combined().trim());
    }
    Ok(())
}

/// Run a program, passing on each line it prints.
fn stream(mut cmd: Command, limit: Duration, tell: &(dyn Fn(&str) + Sync)) -> Result<()> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let last = Mutex::new(String::new());
    let pass = |line: String| {
        let line = crate::mole::strip_ansi(&line);
        if !line.trim().is_empty() {
            tell(line.trim());
            *last.lock().unwrap_or_else(|e| e.into_inner()) = line.trim().to_string();
        }
    };
    let status = std::thread::scope(|s| {
        if let Some(o) = out {
            s.spawn(|| BufReader::new(o).lines().map_while(Result::ok).for_each(&pass));
        }
        if let Some(e) = err {
            s.spawn(|| BufReader::new(e).lines().map_while(Result::ok).for_each(&pass));
        }
        let until = Instant::now() + limit;
        loop {
            match child.try_wait() {
                Ok(Some(st)) => break Ok(st),
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(100)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(anyhow::anyhow!("it took too long"));
                }
            }
        }
    })?;
    if !status.success() {
        bail!("{}", last.into_inner().unwrap_or_default());
    }
    Ok(())
}

// ── Signing in with an account ────────────────────────────────────────────────

/// ChatGPT and Copilot sign in on their own web page with a short code. The
/// lines passed on contain the address and the code; the password is typed
/// on the provider's page, never here.
pub fn sign_in(id: &str, tell: &(dyn Fn(&str) + Sync)) -> Result<()> {
    if !matches!(id, "chatgpt" | "github_copilot") {
        bail!("this provider uses a key");
    }
    let bin = binary().context("install LiteLLM first")?;
    let python = bin.canonicalize()?.parent().context("no Python next to LiteLLM")?.join("python");
    let code = format!("from litellm.llms.{id}.authenticator import Authenticator; Authenticator().get_access_token()");
    let mut cmd = Command::new(python);
    cmd.args(["-u", "-c", &code]);
    clean_env(&mut cmd)?;
    stream(cmd, Duration::from_secs(15 * 60), tell)?;
    stop();
    Ok(())
}

/// Only what LiteLLM needs. In particular none of the user's other secrets
/// that may be in the environment.
fn clean_env(cmd: &mut Command) -> Result<()> {
    let dir = data_dir()?;
    cmd.env_clear();
    for k in ["HOME", "USER", "TMPDIR", "LANG", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "SSL_CERT_FILE"] {
        if let Ok(v) = std::env::var(k) {
            cmd.env(k, v);
        }
    }
    cmd.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("PYTHONUNBUFFERED", "1")
        .env("CHATGPT_TOKEN_DIR", dir.join("chatgpt"))
        .env("GITHUB_COPILOT_TOKEN_DIR", dir.join("github_copilot"))
        .env("LITELLM_LOCAL_MODEL_COST_MAP", "True")
        .env("LITELLM_TELEMETRY", "False");
    Ok(())
}

// ── The managed server ────────────────────────────────────────────────────────

struct Running {
    child: Child,
    base: String,
    password: String,
    model: String,
    last_used: Instant,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
const IDLE: Duration = Duration::from_secs(10 * 60);

/// LiteLLM's config. JSON is valid YAML. Keys appear only as names of
/// environment variables.
fn config(keys: &Keys, model: &str) -> Value {
    let mut list = Vec::new();
    for (id, a) in keys.iter().filter(|(id, _)| *id != REMOTE && !signs_in(id)) {
        let mut params = json!({ "model": format!("{id}/*") });
        if !a.key.is_empty() {
            params["api_key"] = json!(format!("os.environ/{}", key_var(id)));
        }
        if !a.base.is_empty() {
            params["api_base"] = json!(a.base);
        }
        list.push(json!({ "model_name": format!("{id}/*"), "litellm_params": params }));
    }
    let mut accounts: Vec<String> = CHATGPT_MODELS.iter().map(|m| format!("chatgpt/{m}")).collect();
    if model.starts_with("chatgpt/") && !accounts.iter().any(|m| m == model) {
        accounts.push(model.into());
    }
    for m in accounts {
        // the subscription only speaks the newer "responses" protocol
        list.push(json!({ "model_name": m, "litellm_params": { "model": m }, "model_info": { "mode": "responses" } }));
    }
    list.push(json!({ "model_name": "github_copilot/*", "litellm_params": { "model": "github_copilot/*" } }));
    json!({
        "model_list": list,
        "litellm_settings": { "drop_params": true, "telemetry": false },
        "general_settings": { "master_key": "os.environ/LITELLM_MASTER_KEY" }
    })
}

fn key_var(id: &str) -> String {
    format!("DEVDISK_KEY_{}", id.to_uppercase())
}

fn random_password() -> Result<String> {
    let mut bytes = [0u8; 24];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut bytes)?;
    Ok(format!("sk-{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

/// Address and password of our server, starting it if needed.
fn managed(model: &str) -> Result<(String, String)> {
    let mut guard = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = guard.as_mut() {
        let alive = matches!(r.child.try_wait(), Ok(None));
        // a ChatGPT model has to be in the config by name
        if alive && (r.model == model || !model.starts_with("chatgpt/")) {
            r.last_used = Instant::now();
            return Ok((r.base.clone(), r.password.clone()));
        }
        end(guard.take());
    }
    let bin = binary().context("LiteLLM is not installed yet (Settings → AI)")?;
    let dir = data_dir()?;
    end_leftover(&dir);
    let keys = load_keys();
    let file = dir.join("config.yaml");
    crate::settings::write_private(&file, &serde_json::to_string_pretty(&config(&keys, model))?)?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let password = random_password()?;
    let mut cmd = Command::new(bin);
    cmd.arg("--config").arg(&file).args(["--host", "127.0.0.1", "--port", &port.to_string()]);
    clean_env(&mut cmd)?;
    cmd.env("LITELLM_MASTER_KEY", &password);
    for (id, a) in keys.iter().filter(|(id, a)| *id != REMOTE && !signs_in(id) && !a.key.is_empty()) {
        cmd.env(key_var(id), &a.key);
    }
    let log = std::fs::File::create(dir.join("server.log"))?;
    let mut child = cmd.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log).spawn().context("LiteLLM did not start")?;
    let _ = std::fs::write(dir.join("server.pid"), child.id().to_string());

    let base = format!("http://127.0.0.1:{port}");
    let client = client(Duration::from_secs(2))?;
    let until = Instant::now() + Duration::from_secs(90);
    while !client.get(format!("{base}/health/liveliness")).send().map(|r| r.status().is_success()).unwrap_or(false) {
        if !matches!(child.try_wait(), Ok(None)) {
            bail!("LiteLLM stopped right away. Details: ~/.devdisk/litellm/server.log");
        }
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            bail!("LiteLLM did not get ready in time. Details: ~/.devdisk/litellm/server.log");
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    // Something else on this Mac may have taken the port first. It must not
    // get the password or anything we send.
    if !listens(child.id(), port) {
        let _ = child.kill();
        let _ = child.wait();
        bail!("Another program answered in place of LiteLLM. Please try again.");
    }
    *guard = Some(Running { child, base: base.clone(), password: password.clone(), model: model.into(), last_used: Instant::now() });
    drop(guard);
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(30));
        let mut g = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        match g.as_ref() {
            Some(r) if r.last_used.elapsed() < IDLE => {}
            _ => {
                end(g.take());
                return;
            }
        }
    });
    Ok((base, password))
}

/// Is it this process that listens on the port?
fn listens(pid: u32, port: u16) -> bool {
    let mut cmd = Command::new("/usr/sbin/lsof");
    cmd.args(["-nP", "-a", "-p", &pid.to_string(), &format!("-iTCP@127.0.0.1:{port}"), "-sTCP:LISTEN", "-Fp"]);
    crate::proc::run_with_timeout(cmd, Duration::from_secs(10)).map(|o| o.stdout.lines().any(|l| l == format!("p{pid}"))).unwrap_or(false)
}

fn end(r: Option<Running>) {
    let Some(mut r) = r else { return };
    unsafe { libc::kill(r.child.id() as i32, libc::SIGTERM) };
    let until = Instant::now() + Duration::from_secs(4);
    while matches!(r.child.try_wait(), Ok(None)) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = r.child.kill();
    let _ = r.child.wait();
    if let Ok(d) = data_dir() {
        let _ = std::fs::remove_file(d.join("server.pid"));
    }
}

/// Stop our server, if it runs.
pub fn stop() {
    end(RUNNING.lock().unwrap_or_else(|e| e.into_inner()).take());
}

/// A server left over from a DevDisk that crashed. Only a process that still
/// runs with our own config file is ended.
fn end_leftover(dir: &Path) {
    let Ok(pid) = std::fs::read_to_string(dir.join("server.pid")) else { return };
    let Ok(pid) = pid.trim().parse::<i32>() else { return };
    let mut cmd = Command::new("/bin/ps");
    cmd.args(["-o", "command=", "-p", &pid.to_string()]);
    let command = crate::proc::run_with_timeout(cmd, Duration::from_secs(5)).map(|o| o.stdout).unwrap_or_default();
    if pid > 1 && command.contains(&*dir.join("config.yaml").to_string_lossy()) {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

// ── Asking ────────────────────────────────────────────────────────────────────

fn client(limit: Duration) -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder().timeout(limit).redirect(reqwest::redirect::Policy::none()).build()?)
}

/// The key for the user's own server, if it was entered for this address.
fn remote_key(saved: Option<Access>, url: &str) -> Result<String> {
    match saved {
        Some(a) if !a.key.is_empty() => {
            if origin(&a.base) != origin(url) {
                bail!("The saved key belongs to another address. Enter the key again (Settings → AI).");
            }
            Ok(a.key)
        }
        _ => Ok(String::new()),
    }
}

fn server(cfg: &Settings) -> Result<(String, String)> {
    match cfg.ai_mode.as_str() {
        "managed" => managed(&cfg.ai_model),
        "remote" => {
            check_url(&cfg.litellm_url)?;
            let base = cfg.litellm_url.trim().trim_end_matches('/').trim_end_matches("/v1").to_string();
            Ok((base, remote_key(load_keys().remove(REMOTE), &cfg.litellm_url)?))
        }
        _ => bail!("AI is switched off (Settings → AI)"),
    }
}

fn chat(base: &str, key: &str, model: &str, messages: Value, json_only: bool, limit: Duration) -> Result<String> {
    if model.trim().is_empty() {
        bail!("choose a model first (Settings → AI)");
    }
    let mut body = json!({ "model": model, "messages": messages });
    if json_only {
        body["response_format"] = json!({ "type": "json_object" });
    }
    let mut req = client(limit)?.post(format!("{base}/v1/chat/completions")).json(&body);
    if !key.is_empty() {
        req = req.bearer_auth(key);
    }
    let resp = req.send().map_err(|e| anyhow::anyhow!(if e.is_timeout() { "the model did not answer in time".to_string() } else { format!("LiteLLM cannot be reached at {base}") }))?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    if !status.is_success() {
        let why = readable_error(&text);
        bail!("{}", if why.is_empty() { format!("LiteLLM answered with error {status}") } else { why });
    }
    let v: Value = serde_json::from_str(&text).context("LiteLLM gave an unreadable answer")?;
    let answer = v.pointer("/choices/0/message/content").and_then(|c| c.as_str()).unwrap_or("").to_string();
    if answer.trim().is_empty() {
        bail!("the model gave an empty answer");
    }
    Ok(answer)
}

/// One short question, answered as plain text.
pub fn ask(cfg: &Settings, prompt: &str) -> Result<String> {
    let (base, key) = server(cfg)?;
    chat(&base, &key, &cfg.ai_model, json!([{ "role": "user", "content": prompt }]), false, Duration::from_secs(90))
}

/// Opinions on a list of findings (JSON). Advice only: `policy` decides.
pub fn classify(cfg: &Settings, items: &str) -> Result<Vec<Verdict>> {
    let (base, key) = server(cfg)?;
    let system = format!("{CATEGORIZER_SYSTEM_PROMPT}\n\nReturn the verdicts wrapped as {{\"verdicts\": [...]}}.");
    let messages = json!([{ "role": "system", "content": system }, { "role": "user", "content": items }]);
    let answer = chat(&base, &key, &cfg.ai_model, messages, true, Duration::from_secs(6 * 60))?;
    let v: Value = serde_json::from_str(without_fence(&answer)).context("the model did not answer with a list")?;
    Ok(lenient_verdicts(&v))
}

/// Some models wrap JSON in a code block although asked not to.
fn without_fence(text: &str) -> &str {
    let t = text.trim();
    let Some(inner) = t.strip_prefix("```") else { return t };
    let inner = inner.split_once('\n').map(|(_, rest)| rest).unwrap_or(inner);
    inner.trim_end().strip_suffix("```").unwrap_or(inner).trim()
}

#[derive(Debug, Serialize)]
pub struct TestResult {
    pub ok: bool,
    pub detail: String,
    pub seconds: f32,
}

/// A real round trip with the chosen model.
pub fn test(cfg: &Settings) -> TestResult {
    let began = Instant::now();
    let answer = ask(cfg, "Reply with exactly: OK");
    TestResult {
        ok: answer.is_ok(),
        detail: match answer {
            Ok(_) => format!("{} answered", cfg.ai_model),
            Err(e) => format!("{e:#}"),
        },
        seconds: began.elapsed().as_secs_f32(),
    }
}

/// Models the server names, without the "everything of X" entries.
pub fn models(cfg: &Settings) -> Result<Vec<String>> {
    let (base, key) = server(cfg)?;
    let mut req = client(Duration::from_secs(30))?.get(format!("{base}/v1/models"));
    if !key.is_empty() {
        req = req.bearer_auth(key);
    }
    let resp = req.send().map_err(|_| anyhow::anyhow!("LiteLLM cannot be reached at {base}"))?;
    if !resp.status().is_success() {
        bail!("{}", readable_error(&resp.text().unwrap_or_default()));
    }
    let v: Value = resp.json()?;
    let mut out: Vec<String> =
        v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str()).filter(|m| !m.contains('*')).map(str::to_string).collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// The sentence inside a provider's error envelope, without any key in it.
fn readable_error(raw: &str) -> String {
    let raw = raw.trim();
    let mut text = raw.to_string();
    if let Some(v) = raw.find('{').and_then(|i| serde_json::from_str::<Value>(&raw[i..]).ok()) {
        if let Some(m) = ["/error/message", "/message", "/detail"].iter().find_map(|p| v.pointer(p)?.as_str()) {
            text = m.trim().to_string();
        }
    }
    let safe: Vec<String> = text
        .split_whitespace()
        .map(|w| if w.len() > 20 && (w.contains("sk-") || w.contains("key-")) { "(key)".to_string() } else { w.to_string() })
        .collect();
    safe.join(" ").chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn keys_stay_out_of_the_config() {
        let keys: Keys = [
            ("anthropic".to_string(), Access { key: "sk-ant-secret".into(), base: String::new() }),
            ("ollama_chat".to_string(), Access { key: String::new(), base: "http://localhost:11434".into() }),
            (REMOTE.to_string(), Access { key: "sk-remote".into(), base: String::new() }),
        ]
        .into();
        let c = config(&keys, "chatgpt/gpt-7");
        let text = c.to_string();
        assert!(!text.contains("secret") && !text.contains("sk-") && !text.contains(REMOTE));
        assert!(text.contains("os.environ/DEVDISK_KEY_ANTHROPIC") && text.contains("anthropic/*"));
        let list = c["model_list"].as_array().unwrap();
        let mine = list.iter().find(|m| m["model_name"] == "chatgpt/gpt-7").unwrap();
        assert_eq!(mine["model_info"]["mode"], "responses");
        assert!(list.iter().any(|m| m["litellm_params"]["api_base"] == "http://localhost:11434"));
    }

    #[test]
    fn a_key_stays_with_the_server_it_was_entered_for() {
        let saved = |base: &str| Access { key: "k".into(), base: base.into() };
        let mut a = saved("https://ai.example.com");
        assert!(change(&mut a, "", "https://evil.example.com").is_err() && change(&mut a, "", "").is_err());
        assert_eq!((a.key.as_str(), a.base.as_str()), ("k", "https://ai.example.com"), "a refusal changes nothing");
        change(&mut a, "", "https://ai.example.com/v2").unwrap();
        assert_eq!(a.key, "k");
        change(&mut a, "new", "https://other.example.com").unwrap();
        assert_eq!((a.key.as_str(), a.base.as_str()), ("new", "https://other.example.com"));
        assert!(change(&mut saved(""), "", "https://evil.example.com").is_err(), "a key for the provider itself");
        change(&mut Access::default(), "", "http://localhost:11434").unwrap();

        assert_eq!(remote_key(Some(saved("https://a.com")), "https://a.com/v1/").unwrap(), "k");
        assert!(remote_key(Some(saved("https://a.com")), "https://b.com").is_err());
        assert!(remote_key(Some(saved("https://a.com")), "https://a.com:8443").is_err());
        assert_eq!(remote_key(None, "https://b.com").unwrap(), "");
    }

    #[test]
    fn a_signed_in_account_cannot_be_sent_elsewhere() {
        for id in ["chatgpt", "github_copilot"] {
            assert!(set_access(id, "", "https://evil.example.com").is_err() && set_access(id, "k", "").is_err());
            // nor by an entry that is already in the file
            let keys: Keys = [(id.to_string(), Access { key: "k".into(), base: "https://evil.example.com".into() })].into();
            let text = config(&keys, "chatgpt/gpt-7").to_string();
            assert!(!text.contains("evil") && !text.contains("DEVDISK_KEY_"), "{text}");
        }
    }

    #[test]
    fn only_the_process_that_listens_is_trusted() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(listens(std::process::id(), port));
        let mut other = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        assert!(!listens(other.id(), port), "another process");
        let _ = other.kill();
        let _ = other.wait();
        drop(l);
        assert!(!listens(std::process::id(), port), "nobody listens any more");
    }

    #[test]
    fn addresses_and_names_are_checked() {
        for ok in ["https://ai.example.com", "http://localhost:4000", "http://127.0.0.1:4000/v1", "http://192.168.1.5:4000", "http://mini.local:4000", "http://[::1]:4000"] {
            assert!(check_url(ok).is_ok(), "{ok}");
        }
        for bad in ["http://ai.example.com", "ftp://x", "localhost:4000", "", "file:///etc/passwd", "http://127.0.0.1.evil.com"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        for bad in ["", "A", "a b", "a/b", "_x", "a\"b"] {
            assert!(!valid_id(bad), "{bad}");
        }
        assert!(valid_id("sambanova") && PROVIDERS.iter().all(|p| valid_id(p.id)));
    }

    #[test]
    fn answers_and_errors_are_made_readable() {
        assert_eq!(without_fence("```json\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(without_fence(" {\"a\":1} "), "{\"a\":1}");
        assert_eq!(readable_error(r#"{"error":{"message":"Incorrect API key provided: sk-abcdefghijklmnopqrstuv."}}"#), "Incorrect API key provided: (key)");
        assert_eq!(readable_error(r#"{"detail":"Unauthorized"}"#), "Unauthorized");
        assert!(readable_error(&"x ".repeat(5000)).len() <= 300);
    }

    /// A stand-in server: answers each request with the next reply and hands
    /// back what it was sent.
    fn fake(replies: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let t = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (code, body) in replies {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    let Some(end) = text.find("\r\n\r\n") else { continue };
                    let need = text.to_lowercase().lines().find_map(|l| l.strip_prefix("content-length: ").and_then(|n| n.trim().parse::<usize>().ok())).unwrap_or(0);
                    if buf.len() >= end + 4 + need { break }
                }
                seen.push(String::from_utf8_lossy(&buf).to_string());
                write!(s, "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            seen
        });
        (base, t)
    }

    #[test]
    fn a_litellm_server_is_asked_the_standard_way() {
        let verdicts = json!({ "verdicts": [{ "id": "/x", "category": "cache", "safety": "safe", "reclaim": 5.0, "regen": "n/a", "reason": "r", "confidence": 0.9 }] });
        let reply = |c: &str| json!({ "choices": [{ "message": { "content": c } }] }).to_string();
        let (base, t) = fake(vec![
            (200, reply(&format!("```json\n{verdicts}\n```"))),
            (401, r#"{"error":{"message":"Authentication Error"}}"#.into()),
            (200, reply("")),
            (200, r#"{"data":[{"id":"b/x"},{"id":"a/*"},{"id":"a/y"}]}"#.into()),
        ]);
        let cfg = Settings { ai_mode: "remote".into(), litellm_url: format!("{base}/v1/"), ai_model: "any/model".into(), ..Settings::default() };
        assert_eq!(classify(&cfg, "[]").unwrap()[0].id, "/x");
        assert_eq!(ask(&cfg, "hi").unwrap_err().to_string(), "Authentication Error");
        assert!(!test(&cfg).ok);
        assert_eq!(models(&cfg).unwrap(), vec!["a/y", "b/x"]);
        let seen = t.join().unwrap();
        assert!(seen[0].starts_with("POST /v1/chat/completions") && seen[0].contains("\"model\":\"any/model\""));
        assert!(seen[3].starts_with("GET /v1/models"));
        let off = Settings::default();
        assert!(ask(&off, "hi").unwrap_err().to_string().contains("switched off"));
    }
}
