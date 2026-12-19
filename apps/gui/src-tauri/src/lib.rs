//! `ufo-gui`: unprivileged desktop interface of ufo, built with Tauri.
//!
//! The Rust side only bridges D-Bus and the web view: ufod validates and authorizes every
//! change. The web view gets no shell or filesystem access; its only extra permissions are its
//! own theme and a file dialog to pick the daemon package when the AppImage runs without the daemon.

pub mod bridge;
pub mod commands;
pub mod notify;
pub mod packagekit;
pub mod system;
pub mod tray;

use std::process::ExitCode;
use std::sync::Arc;

use bridge::Bridge;
use tauri::{Manager, RunEvent, WindowEvent};

pub fn run(webkit_workaround: bool) -> ExitCode {
    let session = std::env::var_os("UFO_GUI_SESSION").is_some();
    let bridge = Arc::new(Bridge::new(session));
    let app = tauri::Builder::default()
        // First, as it must stop a second instance before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .manage(Arc::clone(&bridge))
        .manage(commands::Workaround(webkit_workaround))
        .manage(tray::Tray::default())
        .setup(move |app| {
            tray::create(app.handle());
            tauri::async_runtime::spawn(bridge::supervise(app.handle().clone(), bridge));
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let app = window.app_handle().clone();
                tauri::async_runtime::spawn(async move { tray::close_window(&app).await });
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::daemon_status,
            commands::system_info,
            commands::get_state,
            commands::get_capabilities,
            commands::get_limits,
            commands::get_fan_estimates,
            commands::get_fan_scales,
            commands::get_fan_curves,
            commands::set_fan_curve,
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
            commands::get_g_key,
            commands::set_g_key,
            commands::recent,
            commands::query,
            commands::events,
            commands::install_daemon_package,
            tray::configure_tray,
        ])
        .build(tauri::generate_context!());
    match app {
        Ok(app) => {
            app.run(|app, event| {
                if let RunEvent::ExitRequested {
                    api, code: None, ..
                } = event
                    && app.state::<tray::Tray>().in_background()
                {
                    api.prevent_exit();
                }
            });
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("ufo-gui: {error}");
            ExitCode::FAILURE
        }
    }
}
