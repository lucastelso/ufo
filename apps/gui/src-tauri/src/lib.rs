//! `ufo-gui`: unprivileged desktop interface of ufo, built with Tauri.
//!
//! The Rust side only bridges D-Bus and the web view: ufod validates and authorizes every
//! change. The web view gets no shell or filesystem access; its single extra permission is a
//! file dialog to pick the daemon package when the AppImage runs without the daemon.

pub mod bridge;
pub mod commands;
pub mod packagekit;
pub mod system;

use std::process::ExitCode;
use std::sync::Arc;

use bridge::Bridge;

pub fn run(webkit_workaround: bool) -> ExitCode {
    let session = std::env::var_os("UFO_GUI_SESSION").is_some();
    let bridge = Arc::new(Bridge::new(session));
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Arc::clone(&bridge))
        .manage(commands::Workaround(webkit_workaround))
        .setup(move |app| {
            tauri::async_runtime::spawn(bridge::supervise(app.handle().clone(), bridge));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::daemon_status,
            commands::system_info,
            commands::get_state,
            commands::get_capabilities,
            commands::get_limits,
            commands::get_fan_estimates,
            commands::list_profiles,
            commands::apply_profile,
            commands::toggle_gmode,
            commands::restore_defaults,
            commands::start_experiment,
            commands::set_manual,
            commands::try_profile,
            commands::confirm_experiment,
            commands::revert_experiment,
            commands::save_profile,
            commands::delete_profile,
            commands::set_boot_validated,
            commands::get_remember_mode,
            commands::set_remember_mode,
            commands::recent,
            commands::query,
            commands::events,
            commands::install_daemon_package,
        ])
        .run(tauri::generate_context!());
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ufo-gui: {error}");
            ExitCode::FAILURE
        }
    }
}
