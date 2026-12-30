use crate::app::{AppService, EnvironmentInfo};
use crate::errors::AppResult;
use crate::models::{
    CatalogEntry, InstalledServer, LogEntry, Profile, ProfileInput, ProfileTemplate,
    ServiceStatus, ValidationReport,
};
use crate::settings::AppSettings;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::State;

pub type SharedService = Arc<AppService>;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileWithStatus {
    pub profile: Profile,
    pub status: ServiceStatus,
    pub has_credential: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub api_endpoint: String,
    pub console_url: String,
    pub root_user: String,
    pub root_password: Option<String>,
    pub api_address: String,
    pub api_port: u16,
    pub console_address: String,
    pub console_port: u16,
    pub server_version: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveInputResult {
    pub report: ValidationReport,
    pub profile: Option<Profile>,
}

// ------------------------------------------------------------ environment

#[tauri::command]
pub async fn get_environment_info(service: State<'_, SharedService>) -> AppResult<EnvironmentInfo> {
    Ok(service.environment_info())
}

// --------------------------------------------------------------- profiles

#[tauri::command]
pub async fn list_profiles(
    service: State<'_, SharedService>,
) -> AppResult<Vec<ProfileWithStatus>> {
    let profiles = service.list_profiles()?;
    Ok(profiles
        .into_iter()
        .map(|p| {
            let status = service.status_for(&p);
            let has_credential = service.credential_present(&p);
            ProfileWithStatus {
                profile: p,
                status,
                has_credential,
            }
        })
        .collect())
}

#[tauri::command]
pub async fn get_profile(service: State<'_, SharedService>, id: String) -> AppResult<Profile> {
    service.get_profile(&id)
}

#[tauri::command]
pub async fn validate_profile_input(
    service: State<'_, SharedService>,
    input: ProfileInput,
    profile_id: Option<String>,
) -> AppResult<ValidationReport> {
    Ok(service.validate_input(&input, profile_id.as_deref(), true))
}

#[tauri::command]
pub async fn create_profile(
    service: State<'_, SharedService>,
    input: ProfileInput,
) -> AppResult<Profile> {
    service.create_profile(input)
}

#[tauri::command]
pub async fn update_profile(
    service: State<'_, SharedService>,
    id: String,
    input: ProfileInput,
) -> AppResult<Profile> {
    service.update_profile(&id, input)
}

#[tauri::command]
pub async fn duplicate_profile(
    service: State<'_, SharedService>,
    id: String,
    new_name: Option<String>,
) -> AppResult<Profile> {
    service.duplicate_profile(&id, new_name)
}

#[tauri::command]
pub async fn delete_profile(service: State<'_, SharedService>, id: String) -> AppResult<()> {
    service.delete_profile(&id)
}

#[tauri::command]
pub async fn set_selected_profile(
    service: State<'_, SharedService>,
    id: String,
) -> AppResult<()> {
    service.set_selected_profile(&id)
}

#[tauri::command]
pub async fn set_default_profile(
    service: State<'_, SharedService>,
    id: Option<String>,
) -> AppResult<()> {
    service.set_default_profile(id.as_deref())
}

#[tauri::command]
pub async fn list_templates(
    service: State<'_, SharedService>,
) -> AppResult<Vec<ProfileTemplate>> {
    Ok(service.templates())
}

// --------------------------------------------------------- server catalog

#[tauri::command]
pub async fn list_catalog(service: State<'_, SharedService>) -> AppResult<Vec<CatalogEntry>> {
    service.catalog()
}

#[tauri::command]
pub async fn list_installed_servers(
    service: State<'_, SharedService>,
) -> AppResult<Vec<InstalledServer>> {
    service.installed_servers()
}

#[tauri::command]
pub async fn install_server(
    service: State<'_, SharedService>,
    version: String,
) -> AppResult<()> {
    service.inner().clone().install_server(version)
}

#[tauri::command]
pub async fn cancel_install(service: State<'_, SharedService>, version: String) -> AppResult<()> {
    service.cancel_install(&version);
    Ok(())
}

#[tauri::command]
pub async fn remove_server(
    service: State<'_, SharedService>,
    version: String,
    force: bool,
) -> AppResult<()> {
    service.remove_server(&version, force)
}

#[tauri::command]
pub async fn audit_servers(service: State<'_, SharedService>) -> AppResult<HashMap<String, String>> {
    service.audit_servers()
}

// --------------------------------------------------------------- settings

#[tauri::command]
pub async fn get_settings(service: State<'_, SharedService>) -> AppResult<AppSettings> {
    Ok(service.settings())
}

#[tauri::command]
pub async fn update_settings(
    app: tauri::AppHandle,
    service: State<'_, SharedService>,
    settings: AppSettings,
) -> AppResult<AppSettings> {
    let enabled = settings.notifications_enabled;
    let updated = service.update_settings(settings)?;
    if let Some(tauri_sink) = service.sink().as_any().downcast_ref::<crate::events::TauriEventSink>() {
        tauri_sink.set_notifications_enabled(enabled);
    }
    crate::tray::sync_for_settings(&app, updated.close_window_behavior);
    Ok(updated)
}

// ----------------------------------------------------------- service flow

#[tauri::command]
pub async fn check_profile_start(
    service: State<'_, SharedService>,
    profile_id: String,
    allow_create_data_dir: bool,
) -> AppResult<ValidationReport> {
    service.check_profile_start(&profile_id, allow_create_data_dir)
}

#[tauri::command]
pub async fn start_profile(
    service: State<'_, SharedService>,
    profile_id: String,
    allow_create_data_dir: bool,
) -> AppResult<ServiceStatus> {
    service.inner().clone().start_profile(&profile_id, allow_create_data_dir).await
}

#[tauri::command]
pub async fn stop_profile(
    service: State<'_, SharedService>,
    profile_id: String,
) -> AppResult<ServiceStatus> {
    service.stop_profile(&profile_id)
}

#[tauri::command]
pub async fn restart_profile(
    service: State<'_, SharedService>,
    profile_id: String,
    allow_create_data_dir: bool,
) -> AppResult<ServiceStatus> {
    service
        .inner()
        .clone()
        .restart_profile(&profile_id, allow_create_data_dir)
        .await
}

#[tauri::command]
pub async fn force_kill_profile(
    service: State<'_, SharedService>,
    profile_id: String,
) -> AppResult<ServiceStatus> {
    service.force_kill_profile(&profile_id)
}

#[tauri::command]
pub async fn refresh_profile_status(
    service: State<'_, SharedService>,
    profile_id: String,
) -> AppResult<ServiceStatus> {
    service.refresh_profile_status(&profile_id).await
}

#[tauri::command]
pub async fn get_service_status(
    service: State<'_, SharedService>,
    profile_id: String,
) -> AppResult<ServiceStatus> {
    let profile = service.get_profile(&profile_id)?;
    Ok(service.status_for(&profile))
}

// ------------------------------------------------------------------- logs

#[tauri::command]
pub async fn get_live_logs(
    service: State<'_, SharedService>,
    profile_id: String,
) -> AppResult<Vec<LogEntry>> {
    Ok(service.live_logs(&profile_id))
}

#[tauri::command]
pub async fn get_history_logs(
    service: State<'_, SharedService>,
    profile_id: String,
    max_lines: Option<usize>,
) -> AppResult<Vec<LogEntry>> {
    Ok(service.history_logs(&profile_id, max_lines.unwrap_or(2000)))
}

#[tauri::command]
pub async fn clear_live_logs(
    service: State<'_, SharedService>,
    profile_id: String,
) -> AppResult<()> {
    service.clear_live_logs(&profile_id);
    Ok(())
}

#[tauri::command]
pub async fn export_logs(
    service: State<'_, SharedService>,
    profile_id: String,
    destination: String,
) -> AppResult<String> {
    service.export_logs(&profile_id, &destination)
}

// ------------------------------------------------------------ misc / info

#[tauri::command]
pub async fn get_connection_info(
    service: State<'_, SharedService>,
    profile_id: String,
) -> AppResult<ConnectionInfo> {
    let profile = service.get_profile(&profile_id)?;
    let (api_endpoint, console_url) = service.endpoint_info(&profile);
    let password = service
        .creds
        .get_password(&profile.root_password_ref)
        .ok()
        .flatten();
    Ok(ConnectionInfo {
        api_endpoint,
        console_url,
        root_user: profile.root_user.clone(),
        root_password: password,
        api_address: profile.api_address,
        api_port: profile.api_port,
        console_address: profile.console_address,
        console_port: profile.console_port,
        server_version: profile.server_version,
    })
}

#[tauri::command]
pub async fn open_console(
    service: State<'_, SharedService>,
    profile_id: String,
) -> AppResult<String> {
    let profile = service.get_profile(&profile_id)?;
    let (_, console_url) = service.endpoint_info(&profile);
    crate::app::open_url_external(&console_url)?;
    Ok(console_url)
}

#[tauri::command]
pub async fn open_external(url: String) -> AppResult<()> {
    crate::app::open_url_external(&url)
}

#[tauri::command]
pub async fn get_available_space(path: String) -> AppResult<Option<u64>> {
    Ok(crate::app::available_space_bytes(std::path::Path::new(&path)))
}

#[tauri::command]
pub async fn complete_onboarding(
    app: tauri::AppHandle,
    service: State<'_, SharedService>,
    completed: bool,
) -> AppResult<AppSettings> {
    let mut settings = service.settings();
    settings.onboarding_completed = completed;
    let updated = service.update_settings(settings)?;
    crate::tray::sync_for_settings(&app, updated.close_window_behavior);
    Ok(updated)
}

#[tauri::command]
pub async fn run_auto_start(service: State<'_, SharedService>) -> AppResult<Option<String>> {
    Ok(service.inner().clone().run_auto_start().await)
}

#[tauri::command]
pub async fn get_any_running_profile(
    service: State<'_, SharedService>,
) -> AppResult<Option<Profile>> {
    let Some(id) = service.proc.running_profile_id() else {
        return Ok(None);
    };
    service.db.get_profile(&id)
}

#[tauri::command]
pub async fn get_version() -> AppResult<String> {
    Ok(env!("CARGO_PKG_VERSION").to_string())
}

/// Finish the exit flow after the user chose how to handle a running server.
/// `stop_server = true` stops the managed server first; `false` leaves it
/// running in the background (runtime metadata stays for recovery). After this
/// call the app exits cleanly.
#[tauri::command]
pub async fn finish_exit(
    app: tauri::AppHandle,
    service: State<'_, SharedService>,
    stop_server: bool,
) -> AppResult<()> {
    service.proc.shutdown(stop_server);
    crate::mark_exit_allowed();
    app.exit(0);
    Ok(())
}

