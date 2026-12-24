/// Everything the window can ask for. Each command checks its own input.

use crate::actions;
use crate::ai::litellm;
use crate::background;
use crate::actions::restore_log;
use crate::inventory;
use crate::setup::{self, SetupStatus};
use crate::system;
use crate::scan_ctl;
use crate::types::*;
use crate::uninstall;
use crate::updates;
use tauri::Emitter;

/// Run slow work away from the window's thread; errors become text for the UI.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|e| format!("Task join error: {e}"))?.map_err(|e| format!("{e:#}"))
}

/// Progress listener that forwards to the window as `scan-progress` events.
fn progress_sink(app: &tauri::AppHandle) -> Option<scan_ctl::Sink> {
    let app = app.clone();
    Some(Box::new(move |p| {
        let _ = app.emit("scan-progress", p);
    }))
}

/// Stop the running scan of `kind`. Its command then fails with
/// "Scan cancelled" and no partial result is returned.
#[tauri::command]
pub async fn cancel_scan(kind: String) -> Result<bool, String> {
    Ok(scan_ctl::cancel(&kind))
}

/// Scan: shells `mo analyze --json` across §3.1 roots, normalises, enriches,
/// returns the §3.4 inventory contract.
#[tauri::command]
pub async fn scan(app: tauri::AppHandle) -> Result<Inventory, String> {
    let sink = progress_sink(&app);
    tokio::task::spawn_blocking(move || scan_ctl::run("inventory", sink, inventory::build_inventory))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Scan error: {e}"))
}

/// Ask the configured model for its opinion on the scan. Advice only.
#[tauri::command]
pub async fn categorize(inv: Inventory) -> Result<Vec<Verdict>, String> {
    crate::ai::categorize(&inv)
        .await
        .map_err(|e| e.to_string())
}

/// Installed apps for the uninstaller — quick, no full scan needed.
#[tauri::command]
pub async fn list_apps() -> Result<Vec<uninstall::AppRow>, String> {
    blocking(uninstall::list).await
}

/// An app's icon as a data URL, or nothing if the path is not an app.
#[tauri::command]
pub async fn app_icon(path: String) -> Result<Option<String>, String> {
    use base64::Engine;
    blocking(move || {
        let is_app = path.ends_with(".app") && std::path::Path::new(&path).is_dir();
        let png = if is_app { crate::native::icon_png(std::path::Path::new(&path), 64.0) } else { None };
        Ok(png.map(|p| format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(p))))
    })
    .await
}

/// Everything that belongs to the app at `path`, with the evidence for each
/// item. Changes nothing.
#[tauri::command]
pub async fn plan_uninstall(path: String) -> Result<uninstall::Plan, String> {
    blocking(move || uninstall::plan(&path)).await
}

/// Uninstall an app and the chosen items of its plan. Each step is reported
/// as an `uninstall-step` event.
#[tauri::command]
pub async fn uninstall_app(
    app: tauri::AppHandle,
    path: String,
    items: Vec<String>,
    dry_run: bool,
    force: bool,
) -> Result<ExecReport, String> {
    blocking(move || {
        uninstall::remove::run(&path, &items, dry_run, force, &|step| {
            let _ = app.emit("uninstall-step", step);
        })
    })
    .await
}

/// Put one item of a past cleanup back where it was.
#[tauri::command]
pub async fn put_back(started_at: String, path: String) -> Result<(), String> {
    blocking(move || actions::put_back(&started_at, &path).map_err(anyhow::Error::msg)).await
}

/// Execute: moves selected Clean paths to Trash, drives mo uninstall for
/// Uninstall actions via PTY.
#[tauri::command]
pub async fn execute(actions_list: Vec<Action>, dry_run: bool) -> Result<ExecReport, String> {
    tokio::task::spawn_blocking(move || actions::execute(actions_list, dry_run))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Execute error: {e}"))
}

/// Remove duplicate files. Each group names the copies to keep and to remove;
/// the backend re-verifies byte-for-byte that a kept copy survives.
#[tauri::command]
pub async fn remove_duplicates(groups: Vec<DupRemoval>, dry_run: bool) -> Result<ExecReport, String> {
    tokio::task::spawn_blocking(move || actions::remove_duplicates(groups, dry_run))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Duplicate removal error: {e}"))
}

/// Read restore log: sourced from `mo history --json` (mole v1.42+).
#[tauri::command]
pub async fn read_restore_log() -> Result<Vec<RestoreEntry>, String> {
    tokio::task::spawn_blocking(|| restore_log::read_restore_log(100))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Restore log error: {e}"))
}

// ── New feature commands ───────────────────────────────────────────────────────

/// Scan system junk — crash reports, Xcode data, iOS backups, temp files.
#[tauri::command]
pub async fn scan_system(app: tauri::AppHandle) -> Result<SystemScanResult, String> {
    let sink = progress_sink(&app);
    tokio::task::spawn_blocking(move || scan_ctl::run("system", sink, inventory::system_scan::scan))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("System scan error: {e}"))
}

/// Scan user files — Downloads, browser caches, Mail, iOS photo cache, Trash.
#[tauri::command]
pub async fn scan_user(app: tauri::AppHandle) -> Result<UserScanResult, String> {
    let sink = progress_sink(&app);
    tokio::task::spawn_blocking(move || scan_ctl::run("user", sink, inventory::user_scan::scan))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("User scan error: {e}"))
}

/// Junk on every connected drive, with a reason for each drive left alone.
#[tauri::command]
pub async fn scan_drives(app: tauri::AppHandle) -> Result<DrivesScanResult, String> {
    let sink = progress_sink(&app);
    tokio::task::spawn_blocking(move || scan_ctl::run("drives", sink, inventory::volume_scan::scan))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Drive scan error: {e}"))
}

/// Administrator-level tasks and what each would affect. Changes nothing.
#[tauri::command]
pub async fn list_admin_tasks() -> Result<Vec<system::admin::AdminTask>, String> {
    tokio::task::spawn_blocking(system::admin::list)
        .await
        .map_err(|e| format!("Task join error: {e}"))
}

/// Preview or run administrator tasks, by id only. A live run shows macOS's
/// own password prompt.
#[tauri::command]
pub async fn run_admin_tasks(ids: Vec<String>, dry_run: bool) -> Result<ExecReport, String> {
    tokio::task::spawn_blocking(move || system::admin::run(&ids, dry_run))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("{e}"))
}

/// Which of the assistant's fixed abilities a free-text message asks for.
/// Returns an ability id or "unknown"; it can start nothing by itself.
#[tauri::command]
pub async fn assistant_interpret(message: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || crate::ai::assistant::interpret(&message))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("{e}"))
}

/// Scan for large files above `min_size_mb` megabytes under `root`.
#[tauri::command]
pub async fn scan_large_files(
    root: String,
    min_size_mb: u64,
    app: tauri::AppHandle,
) -> Result<LargeFilesScanResult, String> {
    let sink = progress_sink(&app);
    tokio::task::spawn_blocking(move || {
        scan_ctl::run("large", sink, || inventory::large_files::scan(&root, min_size_mb))
    })
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Large files scan error: {e}"))
}

/// Find duplicate files under `root` using MD5 content hashing.
#[tauri::command]
pub async fn scan_duplicates(root: String, app: tauri::AppHandle) -> Result<DuplicateScanResult, String> {
    let sink = progress_sink(&app);
    tokio::task::spawn_blocking(move || scan_ctl::run("duplicates", sink, || inventory::duplicates::scan(&root)))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Duplicates scan error: {e}"))
}

/// Build a disk space tree for visualization up to `depth` levels deep.
#[tauri::command]
pub async fn get_disk_tree(root: String, depth: u8, app: tauri::AppHandle) -> Result<DiskTreeNode, String> {
    let sink = progress_sink(&app);
    tokio::task::spawn_blocking(move || scan_ctl::run("tree", sink, || inventory::disk_tree::scan(&root, depth)))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Disk tree error: {e}"))
}

/// Live system stats — memory (total/used/free/%), CPU usage %, volumes.
#[tauri::command]
pub async fn get_system_stats() -> Result<SystemStats, String> {
    tokio::task::spawn_blocking(system::get_system_stats)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("System stats error: {e}"))
}

/// Names of currently running GUI apps — used to warn before cleaning
/// caches that an open app may be actively writing to.
#[tauri::command]
pub async fn get_running_apps() -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(system::get_running_apps)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Running apps error: {e}"))
}

/// Flush inactive memory pages back to the OS (calls `purge`).
#[tauri::command]
pub async fn purge_memory() -> Result<(), String> {
    tokio::task::spawn_blocking(system::purge_memory)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Purge error: {e}"))
}

/// Open the macOS Quick Look preview panel for a file.
#[tauri::command]
pub async fn quick_look(path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || system::quick_look(&path))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Quick Look error: {e}"))
}

/// Post a macOS user notification.
#[tauri::command]
pub async fn notify(title: String, body: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || system::notify(&title, &body))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Notify error: {e}"))
}

/// Open a path in macOS Finder (reveal in Finder).
#[tauri::command]
pub async fn open_in_finder(path: String, app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|e| format!("Finder open error: {e}"))
}

// ── Settings ──────────────────────────────────────────────────────────────────

#[tauri::command]
pub async fn get_settings() -> Result<crate::settings::Settings, String> {
    Ok(crate::settings::load())
}

#[tauri::command]
pub async fn save_settings(settings: crate::settings::Settings, app: tauri::AppHandle) -> Result<(), String> {
    blocking(move || {
        crate::settings::save(&settings)?;
        background::apply(&app, &crate::settings::load());
        Ok(())
    })
    .await
}

// ── Menu bar ──────────────────────────────────────────────────────────────────

#[derive(serde::Serialize)]
pub struct BackgroundState {
    last: Option<background::Check>,
    checking: bool,
}

#[tauri::command]
pub async fn background_state() -> Result<BackgroundState, String> {
    blocking(|| Ok(BackgroundState { last: background::last_check(), checking: background::checking() })).await
}

/// Measure what is safe to clean. Reads only.
#[tauri::command]
pub async fn background_check(app: tauri::AppHandle) -> Result<background::Check, String> {
    blocking(move || background::check(&app)).await
}

/// Open the window, on a page if one is named.
#[tauri::command]
pub async fn show_main(page: Option<String>, app: tauri::AppHandle) -> Result<(), String> {
    let handle = app.clone();
    app.run_on_main_thread(move || background::show_main(&handle, page.as_deref())).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn quit_app(app: tauri::AppHandle) -> Result<(), String> {
    app.exit(0);
    Ok(())
}

// ── AI through LiteLLM ────────────────────────────────────────────────────────

#[tauri::command]
pub async fn ai_status() -> Result<litellm::Status, String> {
    blocking(|| Ok(litellm::status())).await
}

/// Store a provider's key and address. Keys are never sent back.
#[tauri::command]
pub async fn ai_connect(provider: String, key: String, base: String) -> Result<(), String> {
    blocking(move || litellm::set_access(&provider, &key, &base)).await
}

#[tauri::command]
pub async fn ai_disconnect(provider: String) -> Result<(), String> {
    blocking(move || litellm::forget_access(&provider)).await
}

/// Sign in with an account; the address and code arrive as `ai-log` events.
#[tauri::command]
pub async fn ai_sign_in(provider: String, app: tauri::AppHandle) -> Result<(), String> {
    blocking(move || litellm::sign_in(&provider, &|line| { let _ = app.emit("ai-log", line); })).await
}

#[tauri::command]
pub async fn ai_install(app: tauri::AppHandle) -> Result<(), String> {
    if system::tool_flush::find_bin("uv").is_none() {
        setup::brew_install(&app, "uv").await.map_err(|e| e.to_string())?;
    }
    blocking(move || litellm::install(&|line| { let _ = app.emit("ai-log", line); })).await
}

#[tauri::command]
pub async fn ai_uninstall() -> Result<(), String> {
    blocking(litellm::uninstall).await
}

#[tauri::command]
pub async fn ai_test() -> Result<litellm::TestResult, String> {
    blocking(|| Ok(litellm::test(&crate::settings::load()))).await
}

#[tauri::command]
pub async fn ai_models() -> Result<Vec<String>, String> {
    blocking(|| litellm::models(&crate::settings::load())).await
}

/// Full system status (mole-style status dashboard) — health, CPU per-core,
/// GPU, memory pressure, thermal, network, top processes.
#[tauri::command]
pub async fn get_full_status() -> Result<FullStatus, String> {
    tokio::task::spawn_blocking(system::get_full_status)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Status error: {e}"))
}

// ── Trash / health / maintenance ──────────────────────────────────────────────

/// Empty the macOS Trash via Finder. Returns bytes freed (approximate).
#[tauri::command]
pub async fn empty_trash() -> Result<u64, String> {
    tokio::task::spawn_blocking(system::empty_trash)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Empty trash error: {e}"))
}

/// System health snapshot — score, message, uptime, trash size, swap.
#[tauri::command]
pub async fn get_health() -> Result<HealthInfo, String> {
    tokio::task::spawn_blocking(system::get_health)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Health error: {e}"))
}

/// Full fan state (count, RPM, min/max, forced mode, load %) — sudoless read.
#[tauri::command]
pub async fn get_fan_state() -> Result<system::smc_fan::FanState, String> {
    tokio::task::spawn_blocking(system::smc_fan::read_fan_state)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("{e}"))
}

/// Change fan mode (auto | cool | max) — triggers the macOS administrator
/// password prompt; the privileged write runs via our own `fan-set` helper.
#[tauri::command]
pub async fn set_fan_mode(mode: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || system::smc_fan::request_fan_mode(&mode))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("{e}"))
}

/// One-time admin-authorized sensor sample (powermetrics): native macOS
/// password prompt → ANE/CPU/GPU power + fan. Fallback when macmon is absent.
#[tauri::command]
pub async fn authorize_sensors() -> Result<system::sensors::SensorPatch, String> {
    tokio::task::spawn_blocking(system::sensors::read_powermetrics_admin)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("{e}"))
}

/// Install the macmon sensor helper via Homebrew (streams install-log events).
#[tauri::command]
pub async fn install_macmon(app: tauri::AppHandle) -> Result<(), String> {
    setup::brew_install(&app, "macmon")
        .await
        .map_err(|e| e.to_string())
}

/// List dev-tool caches (npm, pip, brew, gradle, …) with detection + sizes.
#[tauri::command]
pub async fn list_tool_caches() -> Result<Vec<system::tool_flush::ToolCache>, String> {
    tokio::task::spawn_blocking(system::tool_flush::list_tool_caches)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Tool cache list error: {e}"))
}

/// Flush one tool's cache via its official clean command (or Trash for
/// plain cache dirs). Returns output + bytes freed.
#[tauri::command]
pub async fn flush_tool_cache(id: String, dry_run: bool) -> Result<system::tool_flush::FlushResult, String> {
    tokio::task::spawn_blocking(move || system::tool_flush::flush_tool_cache(&id, dry_run))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Flush error: {e}"))
}

/// Run a discrete maintenance task (quicklook | launchservices | dns | dock |
/// finder | purge). Returns a human-readable result message.
#[tauri::command]
pub async fn run_maintenance(task: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || system::run_maintenance(&task))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Maintenance error: {e}"))
}

/// Preview what `mo optimize` would do (non-destructive dry-run).
#[tauri::command]
pub async fn optimize_preview() -> Result<String, String> {
    tokio::task::spawn_blocking(crate::mole::run_optimize_preview)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Optimize preview error: {e}"))
}

/// Run the full `mo optimize` pipeline (auto-confirms prompts over PTY).
#[tauri::command]
pub async fn optimize_run() -> Result<String, String> {
    tokio::task::spawn_blocking(crate::mole::run_optimize)
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map_err(|e| format!("Optimize error: {e}"))
}

/// Open System Settings at Privacy & Security → Full Disk Access.
#[tauri::command]
pub async fn open_full_disk_access_settings() -> Result<(), String> {
    let mut cmd = std::process::Command::new("/usr/bin/open");
    cmd.arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles");
    crate::proc::run_with_timeout(cmd, std::time::Duration::from_secs(15))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

// ── Startup items and app permissions ─────────────────────────────────────────

#[tauri::command]
pub async fn list_startup(ask: bool) -> Result<system::startup::StartupList, String> {
    blocking(move || system::startup::list(ask)).await
}

#[tauri::command]
pub async fn switch_startup(id: String, on: bool) -> Result<(), String> {
    blocking(move || system::startup::switch(&id, on)).await
}

#[tauri::command]
pub async fn remove_startup(id: String) -> Result<(), String> {
    blocking(move || system::startup::remove(&id)).await
}

#[tauri::command]
pub async fn add_login_item(app_path: String) -> Result<(), String> {
    blocking(move || system::startup::add_login_item(&app_path)).await
}

#[tauri::command]
pub async fn save_startup_job(job: system::startup::Job) -> Result<(), String> {
    blocking(move || system::startup::save_job(job)).await
}

#[tauri::command]
pub async fn list_permissions() -> Result<system::permissions::PermissionList, String> {
    blocking(system::permissions::list).await
}

#[tauri::command]
pub async fn reset_permission(service: String, bundle_id: String) -> Result<(), String> {
    blocking(move || system::permissions::reset(&service, &bundle_id)).await
}

/// Open System Settings at a permission, or at "login-items".
#[tauri::command]
pub async fn open_settings_pane(pane: String) -> Result<(), String> {
    blocking(move || system::permissions::open_pane(&pane)).await
}

/// What DevDisk itself has been allowed.
#[tauri::command]
pub async fn access_state() -> Result<background::Access, String> {
    blocking(|| Ok(background::access())).await
}

// ── Updates ───────────────────────────────────────────────────────────────────

#[tauri::command]
pub async fn updates_state() -> Result<updates::State, String> {
    blocking(|| Ok(updates::state())).await
}

#[tauri::command]
pub async fn check_updates(app: tauri::AppHandle) -> Result<updates::State, String> {
    let r = blocking(updates::check).await;
    let _ = app.emit("updates-changed", ());
    r
}

#[tauri::command]
pub async fn preview_update(id: String) -> Result<Vec<updates::Touched>, String> {
    blocking(move || updates::preview(&id)).await
}

#[tauri::command]
pub async fn install_updates(app: tauri::AppHandle, ids: Vec<String>, careful: bool) -> Result<Vec<updates::Done>, String> {
    let sink = app.clone();
    let r = blocking(move || updates::install_chosen(&ids, careful, &background::update_steps(&sink))).await;
    let _ = app.emit("updates-changed", ());
    r
}

#[tauri::command]
pub async fn open_update(id: String) -> Result<(), String> {
    blocking(move || updates::open(&id)).await
}

// ── Setup / first-launch commands ─────────────────────────────────────────────

#[tauri::command]
pub async fn check_setup() -> Result<SetupStatus, String> {
    tokio::task::spawn_blocking(setup::check_setup)
        .await
        .map_err(|e| format!("Task join error: {e}"))
}

#[tauri::command]
pub async fn install_mole(app: tauri::AppHandle) -> Result<(), String> {
    setup::brew_install(&app, "mole")
        .await
        .map_err(|e| e.to_string())
}

