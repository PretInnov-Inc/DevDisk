/// End-to-end test hook — DEBUG BUILDS ONLY, and only when the app is started
/// with `DEVDISK_E2E_DIR=<folder>`.
///
/// A test driver drops JavaScript into `<folder>/cmd-<id>.js`; it is run in
/// the real window (an async function body — `return` a JSON-able value) and
/// the outcome is written to `<folder>/result-<id>.json`. This drives the
/// actual UI and the actual backend, with no mocks.
///
/// Release builds compile none of the polling code, and the `e2e_result`
/// command refuses to do anything.

#[cfg(debug_assertions)]
pub fn start(app: &tauri::AppHandle) {
    use tauri::Manager;
    let Some(dir) = std::env::var_os("DEVDISK_E2E_DIR").map(std::path::PathBuf::from) else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    eprintln!("[DevDisk] E2E hook active in {}", dir.display());
    let app = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(150));
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Some(id) = name.strip_prefix("cmd-").and_then(|n| n.strip_suffix(".js")) else { continue };
            if !id.chars().all(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            let Ok(body) = std::fs::read_to_string(e.path()) else { continue };
            let _ = std::fs::remove_file(e.path());
            let Some(win) = app.get_webview_window("main") else { continue };
            // a driver that wants a screenshot asks for the window to come forward
            if body.starts_with("//focus") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
            if body.starts_with("//close") {
                let _ = win.close();
            }
            // the menu bar icon cannot be clicked from a script
            let win = if body.starts_with("//panel") {
                if !app.get_webview_window("panel").is_some_and(|p| p.is_visible().unwrap_or(false)) {
                    let at = tauri::Rect { position: tauri::PhysicalPosition::new(1500, 0).into(), size: tauri::PhysicalSize::new(60, 48).into() };
                    let app2 = app.clone();
                    let _ = app.run_on_main_thread(move || { let _ = crate::background::toggle_panel(&app2, at); });
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                }
                app.get_webview_window("panel").unwrap_or(win)
            } else {
                win
            };
            let script = format!(
                "(async () => {{ let out; try {{ out = {{ ok: true, value: await (async () => {{ {body}\n }})() }}; }} \
                 catch (err) {{ out = {{ ok: false, error: String(err && err.stack || err) }}; }} \
                 let text; try {{ text = JSON.stringify(out); }} catch (e) {{ text = JSON.stringify({{ ok: false, error: 'unserialisable result' }}); }} \
                 window.__TAURI_INTERNALS__.invoke('e2e_result', {{ id: '{id}', value: text === undefined ? 'null' : text }}); }})();"
            );
            let _ = win.eval(&script);
        }
    });
}

#[cfg(not(debug_assertions))]
pub fn start(_app: &tauri::AppHandle) {}

#[tauri::command]
pub async fn e2e_result(id: String, value: String) -> Result<(), String> {
    #[cfg(debug_assertions)]
    {
        if let Some(dir) = std::env::var_os("DEVDISK_E2E_DIR").map(std::path::PathBuf::from) {
            if id.chars().all(|c| c.is_ascii_alphanumeric()) && !id.is_empty() {
                let tmp = dir.join(format!("result-{id}.tmp"));
                std::fs::write(&tmp, value).map_err(|e| e.to_string())?;
                std::fs::rename(&tmp, dir.join(format!("result-{id}.json"))).map_err(|e| e.to_string())?;
                return Ok(());
            }
        }
    }
    let _ = (id, value);
    Err("not available".into())
}
