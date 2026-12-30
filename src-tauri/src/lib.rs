pub mod app;
pub mod autostart;
pub mod commands;
pub mod credentials;
pub mod db;
pub mod errors;
pub mod events;
pub mod logs;
pub mod macos_exit;
pub mod models;
pub mod paths;
pub mod process;
pub mod runtime;
pub mod settings;
pub mod tray;
pub mod validation;

use crate::app::{AppService, LaunchMode};
use crate::commands::SharedService;
use crate::events::TauriEventSink;
use crate::settings::{CloseWindowBehavior, ExitBehavior};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Manager, RunEvent, WindowEvent};

/// Global exit gate: once the user's exit decision has been applied, the
/// RunEvent handler lets the app exit without asking again.
static EXIT_ALLOWED: AtomicBool = AtomicBool::new(false);

/// Mark exit as authorized (called after the user decided what to do with the
/// running server, before calling `app.exit(0)`).
pub fn mark_exit_allowed() {
    EXIT_ALLOWED.store(true, Ordering::SeqCst);
}

/// True once the user's exit decision has been applied.
pub fn exit_allowed() -> bool {
    EXIT_ALLOWED.load(Ordering::SeqCst)
}

/// Exit flow state shared between the RunEvent handler and window handler.
pub struct ExitGate {
    /// True while the frontend is being asked how to handle a running server.
    pub asking_user: AtomicBool,
}

impl ExitGate {
    fn new() -> Self {
        Self {
            asking_user: AtomicBool::new(false),
        }
    }
}

fn build_service(app: &tauri::AppHandle) -> Result<Arc<AppService>, String> {
    let data_dir = paths::app_data_dir().map_err(|e| e.message)?;
    let sink = Arc::new(TauriEventSink::new(app.clone()));
    let service = AppService::new(data_dir, sink)
        .map_err(|e| format!("初始化应用失败：{}", e.message))?;
    if let Some(tauri_sink) = service
        .sink()
        .as_any()
        .downcast_ref::<TauriEventSink>()
    {
        tauri_sink.set_notifications_enabled(service.settings().notifications_enabled);
    }
    Ok(service)
}

pub fn run() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();

    let exit_gate = Arc::new(ExitGate::new());
    let gate_for_setup = exit_gate.clone();
    let gate_for_run = exit_gate.clone();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            let service = build_service(&handle).map_err(|e| e.to_string())?;
            app.manage(service.clone());
            macos_exit::install(handle.clone());

            if let Ok(menu) = tauri::menu::Menu::default(&handle) {
                let _ = app.set_menu(menu);
            }

            // Window close behavior: hide vs quit (default hide on macOS).
            if let Some(window) = app.get_webview_window("main") {
                let service_for_close = service.clone();
                let gate_for_close = gate_for_setup.clone();
                let window_for_event = window.clone();
                let handle_for_close = handle.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        let settings = service_for_close.settings();
                        match settings.close_window_behavior {
                            CloseWindowBehavior::Hide => {
                                api.prevent_close();
                                let _ = window_for_event.hide();
                            }
                            CloseWindowBehavior::HideWithTray => {
                                api.prevent_close();
                                crate::tray::hide_window_to_tray(&handle_for_close);
                            }
                            CloseWindowBehavior::Quit => {
                                let has_running = service_for_close.has_any_running_server();
                                if has_running
                                    && settings.exit_behavior == ExitBehavior::Ask
                                    && !EXIT_ALLOWED.load(Ordering::SeqCst)
                                {
                                    api.prevent_close();
                                    gate_for_close.asking_user.store(true, Ordering::SeqCst);
                                    let _ = service_for_close.emit_exit_confirm();
                                }
                            }
                        }
                    }
                });
            } else {
                log::warn!("main window not found during setup");
            }

            // Decide the launch presentation before the window is shown.
            // `tauri.conf.json` creates the main window hidden so tray-only
            // launches never flash the UI.
            let tray_only = match service.launch_mode() {
                LaunchMode::TrayOnly { profile_id } => {
                    if crate::tray::enter_tray_mode(&handle) {
                        let service_auto = service.clone();
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                            service_auto.run_tray_startup(&profile_id).await;
                        });
                        true
                    } else {
                        log::warn!("tray mode unavailable, falling back to main window");
                        false
                    }
                }
                LaunchMode::Window => false,
            };
            if !tray_only {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
                // The menu bar icon stays visible while `hideWithTray` is
                // selected, including while the main window is open.
                crate::tray::sync_for_settings(&handle, service.settings().close_window_behavior);
                // Auto-start the configured profile once the app is ready.
                let service_auto = service.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                    service_auto.run_auto_start().await;
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_environment_info,
            commands::list_profiles,
            commands::get_profile,
            commands::validate_profile_input,
            commands::create_profile,
            commands::update_profile,
            commands::duplicate_profile,
            commands::delete_profile,
            commands::set_selected_profile,
            commands::set_default_profile,
            commands::list_templates,
            commands::list_catalog,
            commands::list_installed_servers,
            commands::install_server,
            commands::cancel_install,
            commands::remove_server,
            commands::audit_servers,
            commands::get_settings,
            commands::update_settings,
            commands::check_profile_start,
            commands::start_profile,
            commands::stop_profile,
            commands::restart_profile,
            commands::force_kill_profile,
            commands::refresh_profile_status,
            commands::get_service_status,
            commands::get_live_logs,
            commands::get_history_logs,
            commands::clear_live_logs,
            commands::export_logs,
            commands::get_connection_info,
            commands::open_console,
            commands::open_external,
            commands::get_available_space,
            commands::complete_onboarding,
            commands::run_auto_start,
            commands::get_any_running_profile,
            commands::get_version,
            commands::finish_exit,
        ]);

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(move |app_handle, event| {
        match event {
            // Dock icon click / reopening the app while the window is hidden
            // (and possibly in tray-only mode) brings the window back.
            RunEvent::Reopen {
                has_visible_windows,
                ..
            } => {
                if !has_visible_windows {
                    crate::tray::show_main_window(app_handle);
                }
            }
            RunEvent::ExitRequested { api, .. } => {
                if EXIT_ALLOWED.load(Ordering::SeqCst) {
                    return;
                }
                let Some(service) = app_handle.try_state::<SharedService>() else {
                    return;
                };
                if !service.has_any_running_server() {
                    return;
                }
                match service.settings().exit_behavior {
                    ExitBehavior::Stop => {
                        service.proc.shutdown(true);
                        EXIT_ALLOWED.store(true, Ordering::SeqCst);
                    }
                    ExitBehavior::Keep => {
                        service.proc.shutdown(false);
                        EXIT_ALLOWED.store(true, Ordering::SeqCst);
                    }
                    ExitBehavior::Ask => {
                        api.prevent_exit();
                        gate_for_run.asking_user.store(true, Ordering::SeqCst);
                        // The quit may come from the menu bar icon while the
                        // window is hidden: reveal the window so the dialog is
                        // visible.
                        crate::tray::show_main_window(app_handle);
                        let _ = service.emit_exit_confirm();
                    }
                }
            }
            _ => {}
        }
    });
}
