/// DevDisk without a window: it lives in the menu bar, starts at login, keeps
/// an eye on free space, and looks for junk now and then.
///
/// Cleaning always starts with the user; here it is only measured. The one thing
/// done without asking is installing updates, as far as Settings allow it.
///
/// "High priority" on a Mac means: started by macOS as an interactive program
/// (no throttling), restarted if it crashes, and exempt from App Nap. More
/// than that needs an administrator and would take power from the apps the
/// user is working in.

use crate::settings::Settings;
use crate::types::CleanableEntry;
use crate::{inventory, native, scan_ctl, settings, setup, system, updates};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{ActivationPolicy, AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

pub const LOGIN_LABEL: &str = "com.guptaji.devdisk.background";
/// Passed by the login item: start without opening the window.
pub const HIDDEN_ARG: &str = "--background";
const PANEL: &str = "panel";
const PANEL_SIZE: (f64, f64) = (348.0, 534.0);
const TRAY: &str = "devdisk-tray";

// ── Starting ──────────────────────────────────────────────────────────────────

/// Two copies would mean two menu bar icons. True if this one should leave.
pub fn already_running() -> bool {
    std::env::args().any(|a| a == HIDDEN_ARG) && native::other_copies("com.guptaji.devdisk") > 0
}

pub fn setup(app: &tauri::App) -> tauri::Result<()> {
    let handle = app.handle();
    native::stay_responsive();
    app.set_menu(app_menu(handle)?)?;
    tray(handle)?;
    if std::env::args().any(|a| a == HIDDEN_ARG) {
        let _ = handle.set_activation_policy(ActivationPolicy::Accessory);
    } else {
        show_main(handle, None);
    }
    let cfg = settings::load();
    apply(handle, &cfg);
    let h = handle.clone();
    std::thread::spawn(move || watch(h));
    Ok(())
}

/// Bring settings into effect: the login item and the menu bar text.
/// Runs on the main thread at start, before the window is drawn: nothing here
/// may open another drive, as macOS can hold that until a pop-up is answered.
pub fn apply(app: &AppHandle, cfg: &Settings) {
    if let Err(e) = set_login_item(cfg.open_at_login && cfg.keep_in_menu_bar) {
        eprintln!("[DevDisk] login item: {e:#}");
    }
    refresh_tray(app, cfg);
}

/// Only the installed app looks after itself. Test and development copies
/// must never register themselves to start at login.
fn installed_program() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        return None;
    }
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let mine = dirs::home_dir()?.join("Applications");
    (exe.starts_with("/Applications") || exe.starts_with(mine)).then_some(exe)
}

fn login_plist(program: &Path) -> plist::Value {
    let mut keep = plist::Dictionary::new();
    keep.insert("SuccessfulExit".into(), false.into());
    let mut d = plist::Dictionary::new();
    d.insert("Label".into(), LOGIN_LABEL.into());
    d.insert("ProgramArguments".into(), vec![plist::Value::from(program.to_string_lossy().to_string()), HIDDEN_ARG.into()].into());
    d.insert("RunAtLoad".into(), true.into());
    // back after a crash, but not after the user quit it
    d.insert("KeepAlive".into(), keep.into());
    d.insert("ProcessType".into(), "Interactive".into());
    d.insert("LimitLoadToSessionType".into(), "Aqua".into());
    d.insert("AssociatedBundleIdentifiers".into(), "com.guptaji.devdisk".into());
    d.into()
}

/// Takes effect at the next login: this copy is already running.
fn set_login_item(on: bool) -> Result<()> {
    let Some(program) = installed_program() else { return Ok(()) };
    let file = login_file().context("no home folder")?;
    if !on {
        return if file.exists() { std::fs::remove_file(&file).context("cannot remove the login item") } else { Ok(()) };
    }
    let want = login_plist(&program);
    if plist::Value::from_file(&file).ok().as_ref() == Some(&want) {
        return Ok(());
    }
    std::fs::create_dir_all(file.parent().context("no folder")?)?;
    let tmp = file.with_extension("plist.tmp");
    plist::to_file_xml(&tmp, &want)?;
    std::fs::rename(&tmp, &file)?;
    Ok(())
}

// ── Windows ───────────────────────────────────────────────────────────────────

pub fn show_main(app: &AppHandle, page: Option<&str>) {
    let _ = app.set_activation_policy(ActivationPolicy::Regular);
    if let Some(p) = app.get_webview_window(PANEL) {
        let _ = p.hide();
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        if let Some(page) = page {
            let _ = w.emit("open-page", page);
        }
    }
}

/// Close the window. DevDisk goes on in the menu bar if the user wants that.
fn close_main(app: &AppHandle) {
    if !settings::load().keep_in_menu_bar {
        quit(app);
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    // no Dock icon while there is no window
    let _ = app.set_activation_policy(ActivationPolicy::Accessory);
}

/// When the panel last disappeared: a click on the menu bar icon first takes
/// the focus from the open panel, and must not open it again.
static PANEL_HIDDEN: Mutex<Option<Instant>> = Mutex::new(None);

pub fn on_window_event(window: &tauri::Window, event: &WindowEvent) {
    match (window.label(), event) {
        ("main", WindowEvent::CloseRequested { api, .. }) => {
            api.prevent_close();
            close_main(window.app_handle());
        }
        (PANEL, WindowEvent::Focused(false)) => {
            let _ = window.hide();
            *PANEL_HIDDEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        }
        (PANEL, WindowEvent::CloseRequested { api, .. }) => {
            api.prevent_close();
            let _ = window.hide();
        }
        _ => {}
    }
}

pub(crate) fn toggle_panel(app: &AppHandle, icon: tauri::Rect) -> tauri::Result<()> {
    let panel = match app.get_webview_window(PANEL) {
        Some(p) => p,
        None => WebviewWindowBuilder::new(app, PANEL, WebviewUrl::App("index.html".into()))
            .title("DevDisk")
            .inner_size(PANEL_SIZE.0, PANEL_SIZE.1)
            .decorations(false)
            .transparent(true)
            .shadow(true)
            .resizable(false)
            .always_on_top(true)
            .visible_on_all_workspaces(true)
            .skip_taskbar(true)
            .visible(false)
            .build()?,
    };
    let just_hidden = PANEL_HIDDEN.lock().unwrap_or_else(|e| e.into_inner()).map(|t| t.elapsed() < Duration::from_millis(350)).unwrap_or(false);
    if panel.is_visible()? || just_hidden {
        return panel.hide();
    }
    let at = icon.position.to_physical::<f64>(1.0);
    let size = icon.size.to_physical::<f64>(1.0);
    let screen = app.available_monitors()?.into_iter().find(|m| {
        let (p, s) = (m.position(), m.size());
        at.x >= p.x as f64 && at.x < p.x as f64 + s.width as f64
    });
    let scale = screen.as_ref().map(|m| m.scale_factor()).unwrap_or(2.0);
    let width = PANEL_SIZE.0 * scale;
    let mut x = at.x + size.width / 2.0 - width / 2.0;
    if let Some(m) = &screen {
        let left = m.position().x as f64;
        x = x.clamp(left + 8.0 * scale, left + m.size().width as f64 - width - 8.0 * scale);
    }
    panel.set_position(tauri::PhysicalPosition::new(x, at.y + size.height + 4.0 * scale))?;
    panel.show()?;
    panel.set_focus()?;
    panel.emit("panel-opened", ())
}

// ── Menus ─────────────────────────────────────────────────────────────────────

/// ⌘Q closes the window and leaves DevDisk watching; ⌥⌘Q ends it.
fn app_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let close = MenuItemBuilder::with_id("close", "Close Window").accelerator("Cmd+W").build(app)?;
    let leave = MenuItemBuilder::with_id("leave", "Close and Keep Watching").accelerator("Cmd+Q").build(app)?;
    let quit = MenuItemBuilder::with_id("quit", "Quit DevDisk Completely").accelerator("Cmd+Alt+Q").build(app)?;
    let settings = MenuItemBuilder::with_id("settings", "Settings…").accelerator("Cmd+,").build(app)?;
    let own = SubmenuBuilder::new(app, "DevDisk")
        .item(&PredefinedMenuItem::about(app, None, None)?)
        .separator()
        .item(&settings)
        .separator()
        .item(&PredefinedMenuItem::hide(app, None)?)
        .item(&PredefinedMenuItem::hide_others(app, None)?)
        .separator()
        .item(&leave)
        .item(&quit)
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit").undo().redo().separator().cut().copy().paste().select_all().build()?;
    let window = SubmenuBuilder::new(app, "Window").minimize().item(&close).build()?;
    MenuBuilder::new(app).items(&[&own, &edit, &window]).build()
}

/// Items of the app menu and of the menu bar icon's right-click menu.
pub fn on_menu_event(app: &AppHandle, id: &str) {
    match id {
        "open" => show_main(app, None),
        "settings" => show_main(app, Some("settings")),
        "updates" => show_main(app, Some("updates")),
        "close" | "leave" => close_main(app),
        "quit" => quit(app),
        "check" => {
            let app = app.clone();
            std::thread::spawn(move || {
                let text = match check(&app) {
                    Ok(c) => found(c.bytes),
                    Err(e) => format!("The check did not finish: {e:#}"),
                };
                let _ = system::notify("DevDisk", &text);
            });
        }
        "trash" => {
            // Emptying the Trash is permanent — a stray click in the menu
            // bar must not be enough. Ask first.
            std::thread::spawn(|| {
                if system::confirm_empty_trash_dialog() {
                    let text = match system::empty_trash() {
                        Ok(_) => "Trash emptied".to_string(),
                        Err(e) => format!("The Trash was not emptied: {e}"),
                    };
                    let _ = system::notify("DevDisk", &text);
                }
            });
        }
        _ => {}
    }
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItemBuilder::with_id(id, text).build(app);
    let menu = MenuBuilder::new(app)
        .item(&item("open", "Open DevDisk")?)
        .item(&item("check", "Check for Junk Now")?)
        .item(&item("updates", "Updates…")?)
        .item(&item("trash", "Empty Trash…")?)
        .separator()
        .item(&item("settings", "Settings…")?)
        .item(&item("quit", "Quit DevDisk Completely")?)
        .build()?;
    TrayIconBuilder::with_id(TRAY)
        .icon(level_icon(0.5))
        .icon_as_template(true)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, rect, .. } = event {
                if let Err(e) = toggle_panel(tray.app_handle(), rect) {
                    eprintln!("[DevDisk] menu bar panel: {e}");
                    show_main(tray.app_handle(), None);
                }
            }
        })
        .build(app)?;
    Ok(())
}

fn refresh_tray(app: &AppHandle, cfg: &Settings) {
    let Some(tray): Option<TrayIcon> = app.tray_by_id(TRAY) else { return };
    let Some(v) = system::startup_volume() else { return };
    let _ = tray.set_icon_with_as_template(Some(level_icon(v.used_percent / 100.0)), true);
    let text = format!("{:.0} GB", v.free as f64 / 1e9);
    let _ = tray.set_title(if cfg.menu_bar_text == "free" { Some(text.as_str()) } else { None });
    let _ = tray.set_tooltip(Some(format!("{} free on {}", text, v.name)));
}

/// The menu bar icon: a container filled as far as the startup disk is.
/// Black with transparency, so macOS can tint it for light and dark bars.
fn level_icon(used: f64) -> tauri::image::Image<'static> {
    const SIDE: usize = 44;
    const FINE: usize = 4;
    let used = used.clamp(0.0, 1.0);
    // distance to a rounded rectangle; negative is inside
    let edge = |x: f64, y: f64, inset: f64, r: f64| {
        let (cx, cy, hw, hh) = (22.0, 22.0, 14.0 - inset, 17.0 - inset);
        let r = (r - inset).max(1.0);
        let (dx, dy) = ((x - cx).abs() - hw + r, (y - cy).abs() - hh + r);
        dx.max(dy).min(0.0) + dx.max(0.0).hypot(dy.max(0.0)) - r
    };
    let top = 38.0 - 5.0 - used * 24.0;
    let mut rgba = Vec::with_capacity(SIDE * SIDE * 4);
    for py in 0..SIDE {
        for px in 0..SIDE {
            let mut hits = 0;
            for s in 0..FINE * FINE {
                let x = px as f64 + ((s % FINE) as f64 + 0.5) / FINE as f64;
                let y = py as f64 + ((s / FINE) as f64 + 0.5) / FINE as f64;
                let wall = edge(x, y, 0.0, 8.0) <= 0.0 && edge(x, y, 3.0, 8.0) > 0.0;
                let wave = top + 1.4 * ((x - 22.0) * 0.32).sin();
                let level = edge(x, y, 6.0, 8.0) <= 0.0 && y >= wave;
                hits += (wall || level) as usize;
            }
            rgba.extend_from_slice(&[0, 0, 0, (hits * 255 / (FINE * FINE)) as u8]);
        }
    }
    tauri::image::Image::new_owned(rgba, SIDE as u32, SIDE as u32)
}

// ── Watching ──────────────────────────────────────────────────────────────────

fn watch(app: AppHandle) {
    let began = Instant::now();
    let installed = installed_program().is_some();
    let mut warned: Vec<String> = Vec::new();
    loop {
        let cfg = settings::load();
        refresh_tray(&app, &cfg);
        for text in low_space(&system::get_volumes(), cfg.disk_alert_percent, &mut warned) {
            if installed {
                let _ = system::notify("Disk almost full", &text);
            }
        }
        // not while the Mac is still busy starting up
        if installed && began.elapsed() > Duration::from_secs(600) && time_for(&cfg.background_check, last_check().map(|c| c.at), now()) {
            if let Ok(c) = check(&app) {
                if c.bytes >= cfg.junk_alert_gb * 1_000_000_000 {
                    let _ = system::notify("DevDisk", &found(c.bytes));
                }
            }
        }
        // on battery it is put off, not skipped: it runs once the Mac is plugged in
        if installed && began.elapsed() > Duration::from_secs(600) && time_for(&cfg.update_check, updates::last_check(), now()) && !updates::on_battery() {
            match updates::by_itself(&update_steps(&app)) {
                Ok(Some(text)) => {
                    let _ = system::notify("Updates", &text);
                }
                Ok(None) => {}
                Err(e) => eprintln!("[DevDisk] updates: {e:#}"),
            }
            let _ = app.emit("updates-changed", ());
        }
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// End DevDisk, after an update that is being installed.
fn quit(app: &AppHandle) {
    if !updates::installing() {
        app.exit(0);
        return;
    }
    let _ = system::notify("Updates", "An update is being installed. DevDisk quits when it is done.");
    let app = app.clone();
    std::thread::spawn(move || {
        while updates::installing() {
            std::thread::sleep(Duration::from_secs(1));
        }
        app.exit(0);
    });
}

/// Tells the window how far each update is.
pub fn update_steps(app: &AppHandle) -> impl Fn(&str, &str, &str) {
    let app = app.clone();
    move |id, state, text| {
        let _ = app.emit("update-step", serde_json::json!({ "id": id, "state": state, "text": text }));
    }
}

/// What DevDisk itself has been allowed, for Settings.
#[derive(Debug, Clone, Serialize)]
pub struct Access {
    /// Runs from an Applications folder; only then can it start at login.
    pub installed: bool,
    pub login_item: bool,
    pub full_disk_access: bool,
}

pub fn access() -> Access {
    Access {
        installed: installed_program().is_some(),
        login_item: login_file().map(|f| f.exists()).unwrap_or(false),
        full_disk_access: setup::check_full_disk_access(),
    }
}

fn login_file() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join(format!("Library/LaunchAgents/{LOGIN_LABEL}.plist")))
}

/// One warning per drive, and again only after it had recovered.
fn low_space(volumes: &[crate::types::VolumeInfo], limit: f64, warned: &mut Vec<String>) -> Vec<String> {
    if limit <= 0.0 {
        return vec![];
    }
    let mut out = Vec::new();
    for v in volumes.iter().filter(|v| v.role == "startup" || v.role == "data") {
        let known = warned.contains(&v.mount);
        if v.used_percent >= limit && !known {
            warned.push(v.mount.clone());
            out.push(format!("{} is {:.0}% full, {:.0} GB left.", v.name, v.used_percent, v.free as f64 / 1e9));
        } else if v.used_percent < limit - 2.0 && known {
            warned.retain(|m| *m != v.mount);
        }
    }
    out
}

fn found(bytes: u64) -> String {
    format!("{:.1} GB of junk can be cleaned. Nothing was removed.", bytes as f64 / 1e9)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    /// Unix seconds.
    pub at: i64,
    pub bytes: u64,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn check_file() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join(".devdisk/last-check.json"))
}

pub fn last_check() -> Option<Check> {
    serde_json::from_str(&std::fs::read_to_string(check_file()?).ok()?).ok()
}

fn time_for(how_often: &str, last: Option<i64>, now: i64) -> bool {
    let every = match how_often {
        "daily" => 86_400,
        "weekly" => 7 * 86_400,
        _ => return false,
    };
    // a clock that was set back must not switch the checks off
    last.map(|at| now - at >= every || at > now + 86_400).unwrap_or(true)
}

static CHECKING: AtomicBool = AtomicBool::new(false);

pub fn checking() -> bool {
    CHECKING.load(Ordering::SeqCst)
}

/// Measure what is safe to clean. Reads only.
pub fn check(app: &AppHandle) -> Result<Check> {
    if CHECKING.swap(true, Ordering::SeqCst) {
        bail!("a check is already running");
    }
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            CHECKING.store(false, Ordering::SeqCst);
        }
    }
    let _done = Done;
    // a job of its own: it never cancels a scan the user started
    let bytes = scan_ctl::run("background", None, || {
        let mut all = Vec::new();
        if let Ok(s) = inventory::system_scan::scan() {
            all.extend([s.crash_reports, s.system_logs, s.app_caches, s.temp_files].into_iter().flatten());
        }
        if let Ok(u) = inventory::user_scan::scan() {
            all.extend([u.browser_caches, u.mail_downloads, u.ios_photo_cache].into_iter().flatten());
        }
        if let Ok(d) = inventory::volume_scan::scan() {
            all.extend(d.drives.into_iter().flat_map(|d| [d.caches, d.partial_downloads, d.temp_files]).flatten());
        }
        let mut safe = safe_items(all);
        if let Ok(tools) = system::tool_flush::list_tool_caches() {
            safe.extend(tools.into_iter().filter(|t| t.caution.is_none() && t.in_use.is_none() && !t.cache_path.is_empty()).map(|t| (t.cache_path, t.cache_size)));
        }
        Ok(once(safe))
    })?;
    let c = Check { at: now(), bytes };
    if let Some(f) = check_file() {
        let _ = settings::write_private(&f, &serde_json::to_string(&c)?);
    }
    let _ = app.emit("background-check", &c);
    Ok(c)
}

fn safe_items(all: Vec<CleanableEntry>) -> Vec<(String, u64)> {
    all.into_iter().filter(|e| e.caution.is_none() && e.in_use.is_none()).map(|e| (e.path, e.size)).collect()
}

/// Two scans may list the same folder, or one inside the other.
fn once(mut items: Vec<(String, u64)>) -> u64 {
    items.sort();
    let mut kept: Vec<(String, u64)> = Vec::new();
    for (path, size) in items {
        if !kept.iter().any(|(k, _)| Path::new(&path).starts_with(k)) {
            kept.push((path, size));
        }
    }
    kept.iter().map(|(_, s)| s).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_drive_is_mentioned_once() {
        let v = |p: f64, role: &str| crate::types::VolumeInfo {
            name: "Dev".into(), mount: "/Volumes/Dev".into(), total: 100, free: 1, used_percent: p, role: role.into(), note: String::new(),
        };
        let mut warned = vec![];
        assert_eq!(low_space(&[v(95.0, "data")], 90.0, &mut warned).len(), 1);
        assert!(low_space(&[v(96.0, "data")], 90.0, &mut warned).is_empty());
        assert!(low_space(&[v(89.0, "data")], 90.0, &mut warned).is_empty());
        assert!(low_space(&[v(91.0, "data")], 90.0, &mut warned).is_empty(), "hovering around the limit");
        low_space(&[v(80.0, "data")], 90.0, &mut warned);
        assert_eq!(low_space(&[v(95.0, "data")], 90.0, &mut warned).len(), 1);
        assert!(low_space(&[v(99.0, "backup")], 90.0, &mut vec![]).is_empty());
        assert!(low_space(&[v(99.0, "data")], 0.0, &mut vec![]).is_empty(), "0 switches it off");
    }

    #[test]
    fn checks_come_as_often_as_chosen() {
        let c = 1_000_000;
        assert!(time_for("daily", None, 5));
        assert!(!time_for("off", None, 5));
        assert!(!time_for("daily", Some(c), 1_000_000 + 3_600));
        assert!(time_for("daily", Some(c), 1_000_000 + 90_000));
        assert!(!time_for("weekly", Some(c), 1_000_000 + 90_000));
        assert!(time_for("daily", Some(c), 0), "clock set back");
    }

    #[test]
    fn nothing_is_counted_twice() {
        let list = |v: &[(&str, u64)]| v.iter().map(|(p, s)| (p.to_string(), *s)).collect::<Vec<_>>();
        assert_eq!(once(list(&[("/a/b", 5), ("/a", 10), ("/a", 10), ("/ab", 3)])), 13);
    }

    #[test]
    fn a_test_copy_never_starts_itself_at_login() {
        assert!(installed_program().is_none());
        let text = {
            let mut out = Vec::new();
            login_plist(Path::new("/Applications/DevDisk.app/Contents/MacOS/devdisk")).to_writer_xml(&mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert!(text.contains(HIDDEN_ARG) && text.contains("Interactive") && text.contains(LOGIN_LABEL));
    }

    #[test]
    fn the_menu_bar_icon_fills_with_the_disk() {
        let ink = |u: f64| level_icon(u).rgba().chunks(4).map(|p| p[3] as u64).sum::<u64>();
        assert!(ink(0.1) < ink(0.5) && ink(0.5) < ink(0.95));
    }
}
