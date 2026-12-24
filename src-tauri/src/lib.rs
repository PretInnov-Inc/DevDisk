// DevDisk — keeps a developer's Mac clean
// Tauri 2.x lib entry point

pub mod actions;
pub mod ai;
pub mod background;
pub mod commands;
pub mod e2e;
pub mod inventory;
pub mod mole;
pub mod native;
pub mod proc;
pub mod scan_ctl;
pub mod settings;
pub mod setup;
pub mod system;
pub mod types;
pub mod uninstall;
pub mod updates;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if background::already_running() {
        return;
    }
    // Resolve + cache the mo binary path before the Tauri event loop starts
    mole::init_mo_path(setup::resolve_mo_path());

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            if let Err(e) = background::setup(app) {
                eprintln!("[DevDisk] Menu bar setup failed: {e}");
                background::show_main(app.handle(), None);
            }
            e2e::start(app.handle());
            Ok(())
        })
        .on_window_event(background::on_window_event)
        .on_menu_event(|app, event| background::on_menu_event(app, event.id().as_ref()))
        .invoke_handler(tauri::generate_handler![
            commands::scan,
            commands::categorize,
            commands::list_apps,
            commands::app_icon,
            commands::plan_uninstall,
            commands::uninstall_app,
            commands::put_back,
            commands::execute,
            commands::remove_duplicates,
            commands::cancel_scan,
            e2e::e2e_result,
            commands::read_restore_log,
            // new feature commands
            commands::scan_system,
            commands::scan_user,
            commands::scan_drives,
            commands::list_admin_tasks,
            commands::run_admin_tasks,
            commands::assistant_interpret,
            commands::scan_large_files,
            commands::scan_duplicates,
            commands::get_disk_tree,
            commands::get_system_stats,
            commands::get_running_apps,
            commands::purge_memory,
            commands::open_in_finder,
            commands::quick_look,
            commands::notify,
            // settings + health + maintenance
            commands::get_settings,
            commands::save_settings,
            commands::empty_trash,
            commands::get_health,
            commands::background_state,
            commands::background_check,
            commands::show_main,
            commands::quit_app,
            commands::ai_status,
            commands::ai_connect,
            commands::ai_disconnect,
            commands::ai_sign_in,
            commands::ai_install,
            commands::ai_uninstall,
            commands::ai_test,
            commands::ai_models,
            commands::get_full_status,
            commands::run_maintenance,
            commands::list_tool_caches,
            commands::flush_tool_cache,
            commands::authorize_sensors,
            commands::install_macmon,
            commands::get_fan_state,
            commands::set_fan_mode,
            commands::optimize_preview,
            commands::optimize_run,
            commands::list_startup,
            commands::switch_startup,
            commands::remove_startup,
            commands::add_login_item,
            commands::save_startup_job,
            commands::list_permissions,
            commands::reset_permission,
            commands::open_settings_pane,
            commands::access_state,
            commands::updates_state,
            commands::check_updates,
            commands::preview_update,
            commands::install_updates,
            commands::open_update,
            // setup
            commands::check_setup,
            commands::open_full_disk_access_settings,
            commands::install_mole,
        ])
        .build(tauri::generate_context!())
        .expect("error while building DevDisk")
        .run(|app, event| match event {
            // clicking the Dock icon, or opening the app again
            tauri::RunEvent::Reopen { .. } => background::show_main(app, None),
            tauri::RunEvent::Exit => {
                ai::litellm::stop();
                // give the fan back to macOS if a fixed speed is set
                system::smc_fan::restore_auto_if_forced();
            }
            _ => {}
        });
}
