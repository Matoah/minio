use crate::autostart;
use crate::credentials::{password_ref_for, CredentialStore};
use crate::db::Database;
use crate::errors::{AppError, AppResult};
use crate::events::EventSink;
use crate::logs::{cleanup_old_logs, LogManager};
use crate::models::{
    profile_templates, CatalogEntry, CheckItem, DownloadProgress, InstalledServer, LogEntry,
    Profile, ProfileInput, ProfileTemplate, ServiceState, ServiceStatus, ValidationReport,
};
use crate::paths;
use crate::process::{api_endpoint, console_url, ProcessManager};
use crate::runtime::{detect_architecture, ServerRuntimeManager};
use crate::settings::{AppSettings, CloseWindowBehavior};
use crate::validation;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Environment summary shown in the onboarding / settings pages.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentInfo {
    pub os_version: String,
    pub os_supported: bool,
    pub architecture: String,
    pub app_data_dir: String,
    pub app_data_dir_writable: bool,
    pub credential_backend: String,
    pub login_start_registered: bool,
    pub minimum_macos: String,
    pub first_run: bool,
}

/// The result of `install_server`: either already installed or freshly done.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallOutcome {
    pub installed: InstalledServer,
    pub from_bundled: bool,
}

/// How the app presents itself when it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchMode {
    /// Show the main window (normal launch).
    Window,
    /// Open silently in the menu bar: start the default profile, keep the main
    /// window hidden and hide the Dock icon.
    TrayOnly { profile_id: String },
}

/// Central application service. Owns the database, credential store, runtime
/// manager, log manager and process manager. All Tauri commands delegate here
/// so the business logic is unit/integration testable without a webview.
pub struct AppService {
    pub data_dir: PathBuf,
    pub db: Arc<Database>,
    pub creds: CredentialStore,
    pub runtime: Arc<ServerRuntimeManager>,
    pub logs: LogManager,
    pub proc: Arc<ProcessManager>,
    settings: Mutex<AppSettings>,
    downloads: Mutex<HashMap<String, Arc<AtomicBool>>>,
    sink: Arc<dyn EventSink>,
}

/// Rewrite absolute paths persisted by the previous "MinIO Desktop" build
/// (installed-server `binary_path` rows and runtime recovery records) so that
/// they point at the renamed `MinIO` data directory after the one-time move.
fn migrate_legacy_stored_paths(data_dir: &Path, db: &Database) {
    if let Ok(servers) = db.list_server_versions() {
        for s in servers {
            if let Some(new_path) = paths::remap_legacy_path(&s.binary_path, data_dir) {
                let _ = db.update_server_binary_path(&s.version, &s.architecture, &new_path);
            }
        }
    }
    let runtime_dir = paths::runtime_dir(data_dir);
    let Ok(entries) = std::fs::read_dir(&runtime_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(mut record) = serde_json::from_str::<crate::process::RuntimeRecord>(&raw) else {
            continue;
        };
        if let Some(new_path) = paths::remap_legacy_path(&record.binary_path, data_dir) {
            record.binary_path = new_path;
            if let Ok(json) = serde_json::to_string_pretty(&record) {
                let _ = crate::runtime::write_file_atomic(&path, json.as_bytes());
            }
        }
    }
}

impl AppService {
    pub fn new(data_dir: PathBuf, sink: Arc<dyn EventSink>) -> AppResult<Arc<Self>> {
        Self::new_with_creds(data_dir, sink, CredentialStore::new())
    }

    /// Constructor with an explicit credential store (used by tests).
    pub fn new_with_creds(
        data_dir: PathBuf,
        sink: Arc<dyn EventSink>,
        creds: CredentialStore,
    ) -> AppResult<Arc<Self>> {
        paths::ensure_dirs(&data_dir)?;
        let db = Arc::new(Database::open(
            &paths::db_path(&data_dir),
            &paths::backups_dir(&data_dir),
        )?);
        migrate_legacy_stored_paths(&data_dir, &db);
        let runtime = Arc::new(ServerRuntimeManager::new(data_dir.clone())?);
        // Wire log listener -> sink.
        let sink_for_logs: Arc<dyn EventSink> = sink.clone();
        let logs = LogManager::with_listener(
            data_dir.clone(),
            Arc::new(move |profile_id: &str, entry: &LogEntry| {
                sink_for_logs.logs(profile_id, entry);
            }),
        );

        let proc = Arc::new(ProcessManager::new(
            data_dir.clone(),
            logs.clone(),
            sink.clone(),
            runtime.clone(),
        ));
        proc.recover_on_startup();

        let mut settings = AppSettings::load(&db)?;
        // Clean up empty strings from settings representation.
        if settings.selected_profile_id.as_deref() == Some("") {
            settings.selected_profile_id = None;
        }
        if settings.default_profile_id.as_deref() == Some("") {
            settings.default_profile_id = None;
        }

        let service = Arc::new(Self {
            data_dir,
            db,
            creds,
            runtime,
            logs,
            proc,
            settings: Mutex::new(settings),
            downloads: Mutex::new(HashMap::new()),
            sink,
        });

        // Best-effort old log cleanup at startup.
        let days = service.settings().log_retention_days;
        let _ = cleanup_old_logs(&service.data_dir, days);
        Ok(service)
    }

    pub fn sink(&self) -> &Arc<dyn EventSink> {
        &self.sink
    }

    /// True when a managed server process is currently alive (live handle or
    /// recovered external process).
    pub fn has_any_running_server(&self) -> bool {
        if self.proc.running_profile_id().is_some() {
            return true;
        }
        self.db
            .list_profiles()
            .map(|ps| ps.iter().any(|p| self.status_for(p).pid.is_some()))
            .unwrap_or(false)
    }

    /// Ask the frontend to show the "exit while server is running" dialog.
    pub fn emit_exit_confirm(&self) -> AppResult<()> {
        let profile_id = self.proc.running_profile_id();
        self.sink.exit_confirm(profile_id.as_deref());
        Ok(())
    }

    pub fn settings(&self) -> AppSettings {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn update_settings(&self, new_settings: AppSettings) -> AppResult<AppSettings> {
        new_settings.validate()?;
        // Reject references to non-existent profiles.
        for (label, id) in [
            ("默认配置", &new_settings.default_profile_id),
            ("当前配置", &new_settings.selected_profile_id),
        ] {
            if let Some(id) = id {
                if !id.is_empty() && self.db.get_profile(id)?.is_none() {
                    return Err(AppError::new(
                        "settings_invalid",
                        format!("{label}引用的配置不存在"),
                    ));
                }
            }
        }
        new_settings.save(&self.db)?;
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = new_settings.clone();
        if self.settings().login_start != autostart::is_login_start_registered() {
            let _ = autostart::apply_login_start(new_settings.login_start);
        } else if new_settings.login_start {
            let _ = autostart::apply_login_start(true);
        }
        Ok(new_settings)
    }

    pub fn environment_info(&self) -> EnvironmentInfo {
        let (os_version, os_supported) = detect_macos_support();
        let writable = validation::directory_rw_status(&self.data_dir).is_ok();
        let first_run = self.db.list_profiles().unwrap_or_default().is_empty();
        EnvironmentInfo {
            os_version,
            os_supported,
            architecture: detect_architecture(),
            app_data_dir: self.data_dir.to_string_lossy().to_string(),
            app_data_dir_writable: writable,
            credential_backend: self.creds.backend_name().to_string(),
            login_start_registered: autostart::is_login_start_registered(),
            minimum_macos: "12.0".into(),
            first_run,
        }
    }

    // ------------------------------------------------------------- profiles

    pub fn list_profiles(&self) -> AppResult<Vec<Profile>> {
        self.db.list_profiles()
    }

    pub fn get_profile(&self, id: &str) -> AppResult<Profile> {
        self.db
            .get_profile(id)?
            .ok_or_else(|| AppError::new("profile_not_found", "配置不存在"))
    }

    pub fn profiles_with_status(&self) -> AppResult<Vec<(Profile, ServiceStatus)>> {
        let profiles = self.db.list_profiles()?;
        Ok(profiles
            .into_iter()
            .map(|p| {
                let status = self.proc.status_for(&p);
                (p, status)
            })
            .collect())
    }

    fn build_profile_from_input(
        &self,
        id: String,
        input: &ProfileInput,
        created_at: String,
        updated_at: String,
    ) -> Profile {
        let data_path = paths::normalize_path(&input.data_path);
        Profile {
            id,
            name: input.name.trim().to_string(),
            description: input.description.trim().to_string(),
            server_version: input.server_version.trim().to_string(),
            data_path: data_path.to_string_lossy().to_string(),
            api_address: input.api_address.trim().to_string(),
            api_port: input.api_port,
            console_address: input.console_address.trim().to_string(),
            console_port: input.console_port,
            root_user: input.root_user.trim().to_string(),
            root_password_ref: String::new(), // set by caller
            extra_args: input
                .extra_args
                .iter()
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty())
                .collect(),
            env_vars: input
                .env_vars
                .iter()
                .map(|(k, v)| (k.trim().to_string(), v.clone()))
                .filter(|(k, _)| !k.is_empty())
                .collect(),
            auto_start: input.auto_start,
            created_at,
            updated_at,
        }
    }

    /// Validate a profile input (used by the edit form and create flow).
    /// `profile_id` is None for create, Some(id) for edit.
    pub fn validate_input(
        &self,
        input: &ProfileInput,
        profile_id: Option<&str>,
        check_availability: bool,
    ) -> ValidationReport {
        let id = profile_id.unwrap_or("__new__").to_string();
        let now = String::new();
        let mut profile = self.build_profile_from_input(id, input, now.clone(), now);
        let existing = profile_id.and_then(|pid| self.db.get_profile(pid).ok().flatten());
        profile.root_password_ref = existing
            .as_ref()
            .map(|p| p.root_password_ref.clone())
            .unwrap_or_else(|| password_ref_for(profile_id.unwrap_or("__new__")));

        let mut checks = validation::validate_profile_fields(&profile);

        // Name duplicate check
        match self.db.find_profile_by_name(&profile.name, profile_id) {
            Ok(Some(other)) => checks.push(CheckItem {
                id: "name_duplicate".into(),
                label: "配置名称唯一性".into(),
                ok: false,
                severity: "error".into(),
                message: format!("已存在同名配置「{}」，请更换名称", other.name),
                suggestion: Some("配置名称必须唯一（不区分大小写）".into()),
            }),
            Ok(None) => {}
            Err(e) => checks.push(CheckItem {
                id: "name_duplicate".into(),
                label: "配置名称唯一性".into(),
                ok: false,
                severity: "error".into(),
                message: e.message,
                suggestion: None,
            }),
        }

        // Server version installed?
        let installed = self
            .db
            .get_server_version(&profile.server_version, self.runtime.architecture())
            .ok()
            .flatten();
        let catalog_entry = self
            .runtime
            .manifest()
            .versions
            .iter()
            .find(|v| v.version == profile.server_version);
        if catalog_entry.map(|v| v.retired).unwrap_or(false) {
            // Old AIStor builds require a paid license and cannot login
            // without one; guide the user to the community release.
            let latest = self
                .runtime
                .latest_supported_version()
                .unwrap_or_default();
            checks.push(CheckItem {
                id: "server_version".into(),
                label: "Server 版本".into(),
                ok: false,
                severity: "error".into(),
                message: format!(
                    "Server {} 为商业 AIStor 版：未安装许可证时无法登录 Console，S3 操作也会被拒绝",
                    profile.server_version
                ),
                suggestion: Some(format!(
                    "请改用社区版 {latest}（无需许可证）：在「Server 版本」页面下载并安装后，编辑配置切换到新版本"
                )),
            });
        } else {
            match (installed, catalog_entry) {
                (Some(_), _) => checks.push(CheckItem {
                    id: "server_version".into(),
                    label: "Server 版本".into(),
                    ok: true,
                    severity: "ok".into(),
                    message: format!("已安装 Server {}", profile.server_version),
                    suggestion: None,
                }),
                (None, Some(_)) => checks.push(CheckItem {
                    id: "server_version".into(),
                    label: "Server 版本".into(),
                    ok: true,
                    severity: "warning".into(),
                    message: format!(
                        "Server {} 尚未安装，保存后需先在「Server 版本」页面下载",
                        profile.server_version
                    ),
                    suggestion: Some("可在「Server 版本」页面下载并安装该版本".into()),
                }),
                (None, None) => checks.push(CheckItem {
                    id: "server_version".into(),
                    label: "Server 版本".into(),
                    ok: false,
                    severity: "error".into(),
                    message: format!("Server 版本 {} 不在受支持清单中", profile.server_version),
                    suggestion: Some("请选择一个受支持的 Server 版本".into()),
                }),
            }
        }

        // Data directory written by the old AIStor build is unreadable by the
        // community binary; never silently reuse it.
        let normalized_data_path = paths::normalize_path(&input.data_path);
        if validation::is_legacy_aistor_data_dir(&normalized_data_path) {
            checks.push(CheckItem {
                id: "data_path_legacy".into(),
                label: "数据目录兼容性".into(),
                ok: false,
                severity: "error".into(),
                message: format!(
                    "该目录由旧版 AIStor 创建（.minio.sys/format.bin），社区版无法读取：{}",
                    normalized_data_path.display()
                ),
                suggestion: Some(
                    "请更换到一个新的数据目录（或在确认备份后清空旧目录），不要直接复用"
                        .into(),
                ),
            });
        }

        // Password presence: for create must be provided; for edit either a new
        // password is provided or the existing credential still exists.
        let has_password = input
            .root_password
            .as_ref()
            .map(|p| !p.is_empty())
            .unwrap_or(false)
            || existing
                .as_ref()
                .map(|p| self.creds.has_password(&p.root_password_ref))
                .unwrap_or(false);
        checks.push(CheckItem {
            id: "root_password".into(),
            label: "Root 密码".into(),
            ok: has_password,
            severity: if has_password { "ok" } else { "error" }.into(),
            message: if has_password {
                if input.root_password.as_ref().map(|p| !p.is_empty()).unwrap_or(false) {
                    "已填写 Root 密码，将保存到安全存储".into()
                } else {
                    "Root 密码已保存在安全存储中".into()
                }
            } else {
                "尚未设置 Root 密码".into()
            },
            suggestion: if has_password {
                None
            } else {
                Some("请设置 Root 密码（至少 8 位，建议包含字母和数字）".into())
            },
        });
        if let Some(pw) = &input.root_password {
            if !pw.is_empty() && pw.chars().count() < 8 {
                checks.push(CheckItem {
                    id: "root_password_strength".into(),
                    label: "密码强度".into(),
                    ok: true,
                    severity: "warning".into(),
                    message: "Root 密码少于 8 位，安全性较弱".into(),
                    suggestion: Some("建议使用至少 8 位、包含字母和数字的强密码".into()),
                });
            }
        }

        // Data path checks (including conflict with other profiles)
        let normalized = paths::normalize_path(&input.data_path);
        let conflict = self
            .db
            .list_profiles()
            .unwrap_or_default()
            .into_iter()
            .find(|p| {
                Some(p.id.as_str()) != profile_id
                    && paths::normalize_path(&p.data_path) == normalized
            });
        // Saving a profile never requires the data dir to already exist: a
        // missing (but creatable) dir is a warning; creation is confirmed
        // later at start time (PRD 8: ask before creating).
        let (data_checks, can_create) = validation::check_data_path(
            &input.data_path,
            conflict.as_ref().map(|p| p.name.as_str()),
            true,
        );
        let _ = check_availability;
        let can_create_data_dir = can_create;
        checks.extend(data_checks);

        // Port checks (only when requested; skip when this profile is running
        // on the same ports).
        if check_availability {
            let running_profile_id = self.proc.running_profile_id();
            let own_running = running_profile_id.as_deref() == profile_id;
            for (id, label, addr, port, same_as_current) in [
                (
                    "api_port",
                    "API 端口",
                    profile.api_address.as_str(),
                    profile.api_port,
                    own_running
                        && existing.as_ref().map(|p| p.api_port == profile.api_port).unwrap_or(false),
                ),
                (
                    "console_port",
                    "Console 端口",
                    profile.console_address.as_str(),
                    profile.console_port,
                    own_running
                        && existing
                            .as_ref()
                            .map(|p| p.console_port == profile.console_port)
                            .unwrap_or(false),
                ),
            ] {
                if same_as_current {
                    checks.push(CheckItem {
                        id: id.into(),
                        label: label.into(),
                        ok: true,
                        severity: "ok".into(),
                        message: format!("{label} {addr}:{port} 由当前运行实例占用"),
                        suggestion: None,
                    });
                    continue;
                }
                match validation::port_available(addr, port) {
                    Ok(true) => checks.push(CheckItem {
                        id: id.into(),
                        label: label.into(),
                        ok: true,
                        severity: "ok".into(),
                        message: format!("{label} {addr}:{port} 可用"),
                        suggestion: None,
                    }),
                    Ok(false) => {
                        let alt = validation::suggest_alternative_port(addr, port)
                            .map(|p| format!("，建议改用端口 {p}"))
                            .unwrap_or_default();
                        checks.push(CheckItem {
                            id: id.into(),
                            label: label.into(),
                            ok: true,
                            severity: "warning".into(),
                            message: format!("{label} {addr}:{port} 当前已被占用，保存后将无法启动"),
                            suggestion: Some(format!("请修改监听端口{alt}，或先释放该端口")),
                        });
                    }
                    Err(e) => checks.push(CheckItem {
                        id: id.into(),
                        label: label.into(),
                        ok: false,
                        severity: "error".into(),
                        message: e,
                        suggestion: Some("请检查监听地址设置".into()),
                    }),
                }
            }
        }

        validation::report_from_checks(checks, can_create_data_dir)
    }

    pub fn create_profile(&self, input: ProfileInput) -> AppResult<Profile> {
        let report = self.validate_input(&input, None, false);
        self.ensure_valid(&report)?;
        let password = input
            .root_password
            .clone()
            .filter(|p| !p.is_empty())
            .ok_or_else(|| AppError::new("password_required", "新建配置必须设置 Root 密码"))?;

        let id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let mut profile = self.build_profile_from_input(id.clone(), &input, now.clone(), now);
        profile.root_password_ref = password_ref_for(&id);

        // Store secret first; if DB insert fails, roll back the secret.
        self.creds.set_password(&profile.root_password_ref, &password)?;
        if let Err(e) = self.db.insert_profile(&profile) {
            let _ = self.creds.delete_password(&profile.root_password_ref);
            return Err(e);
        }
        // First profile becomes selected by default.
        let mut settings = self.settings();
        if settings.selected_profile_id.is_none() {
            settings.selected_profile_id = Some(profile.id.clone());
            let _ = settings.save(&self.db);
            *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings;
        }
        Ok(profile)
    }

    pub fn update_profile(&self, id: &str, input: ProfileInput) -> AppResult<Profile> {
        let existing = self.get_profile(id)?;
        // Refuse silent data-path changes while the instance is running.
        let new_data_path = paths::normalize_path(&input.data_path)
            .to_string_lossy()
            .to_string();
        if self.proc.running_profile_id().as_deref() == Some(id)
            && existing.data_path != new_data_path
        {
            return Err(AppError::new(
                "running_data_path_change",
                "服务运行中不能修改数据目录",
            )
            .with_suggestion("请先停止服务，修改数据目录后重新启动"));
        }

        let report = self.validate_input(&input, Some(id), false);
        self.ensure_valid(&report)?;

        let now = chrono::Utc::now().to_rfc3339();
        let mut updated =
            self.build_profile_from_input(id.to_string(), &input, existing.created_at.clone(), now);
        updated.root_password_ref = existing.root_password_ref.clone();
        if existing.root_password_ref.is_empty() {
            updated.root_password_ref = password_ref_for(id);
        }

        if let Some(pw) = input.root_password.as_ref().filter(|p| !p.is_empty()) {
            self.creds.set_password(&updated.root_password_ref, pw)?;
        }
        self.db.update_profile(&updated)?;
        Ok(updated)
    }

    pub fn duplicate_profile(&self, id: &str, new_name: Option<String>) -> AppResult<Profile> {
        let source = self.get_profile(id)?;
        let password = self
            .creds
            .get_password(&source.root_password_ref)?
            .ok_or_else(|| {
                AppError::new("credential_missing", "源配置的 Root 密码缺失，无法复制")
            })?;
        let base_name = new_name.unwrap_or_else(|| format!("{} 副本", source.name));
        let name = self.unique_copy_name(&base_name)?;
        let new_id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let mut copy = source.clone();
        copy.id = new_id.clone();
        copy.name = name;
        copy.root_password_ref = password_ref_for(&new_id);
        copy.created_at = now.clone();
        copy.updated_at = now;
        // Data path stays the same only if user wants; default duplicate must
        // not share the data dir -> point at a sibling path "<data_path>-copy"
        // so configs never share a data directory by accident.
        copy.data_path = format!("{}-副本", source.data_path);

        self.creds.set_password(&copy.root_password_ref, &password)?;
        if let Err(e) = self.db.insert_profile(&copy) {
            let _ = self.creds.delete_password(&copy.root_password_ref);
            return Err(e);
        }
        Ok(copy)
    }

    fn unique_copy_name(&self, base: &str) -> AppResult<String> {
        for i in 0..100 {
            let candidate = if i == 0 {
                base.to_string()
            } else {
                format!("{base} {i}")
            };
            if self.db.find_profile_by_name(&candidate, None)?.is_none() {
                return Ok(candidate);
            }
        }
        Err(AppError::new("name_exhausted", "无法生成唯一的配置名称"))
    }

    /// Delete only the configuration metadata + its Keychain secret. Never
    /// touches the data directory or Server binaries (PRD 4.2.2 / 9).
    pub fn delete_profile(&self, id: &str) -> AppResult<()> {
        if self.proc.running_profile_id().as_deref() == Some(id) {
            return Err(AppError::new(
                "profile_running",
                "服务正在运行，不能删除该配置",
            )
            .with_suggestion("请先停止服务，再删除配置"));
        }
        let profile = self.get_profile(id)?;
        self.db.delete_profile(id)?;
        let _ = self.creds.delete_password(&profile.root_password_ref);
        // Clear settings references.
        let mut settings = self.settings();
        let mut changed = false;
        if settings.selected_profile_id.as_deref() == Some(id) {
            settings.selected_profile_id = self
                .db
                .list_profiles()?
                .first()
                .map(|p| p.id.clone());
            changed = true;
        }
        if settings.default_profile_id.as_deref() == Some(id) {
            settings.default_profile_id = None;
            changed = true;
        }
        if changed {
            let _ = settings.save(&self.db);
            *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings;
        }
        Ok(())
    }

    pub fn set_selected_profile(&self, id: &str) -> AppResult<()> {
        self.get_profile(id)?;
        let mut settings = self.settings();
        settings.selected_profile_id = Some(id.to_string());
        settings.save(&self.db)?;
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings;
        Ok(())
    }

    pub fn set_default_profile(&self, id: Option<&str>) -> AppResult<()> {
        if let Some(id) = id {
            self.get_profile(id)?;
        }
        let mut settings = self.settings();
        settings.default_profile_id = id.map(|s| s.to_string());
        settings.save(&self.db)?;
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings;
        Ok(())
    }

    pub fn credential_present(&self, profile: &Profile) -> bool {
        self.creds.has_password(&profile.root_password_ref)
    }

    fn ensure_valid(&self, report: &ValidationReport) -> AppResult<()> {
        if report.ok {
            return Ok(());
        }
        let first = report
            .checks
            .iter()
            .find(|c| !c.ok && c.severity == "error")
            .cloned();
        let (message, suggestion) = match first {
            Some(c) => (format!("{}：{}", c.label, c.message), c.suggestion),
            None => ("配置校验未通过".to_string(), None),
        };
        let mut err = AppError::new("validation_failed", message);
        if let Some(s) = suggestion {
            err = err.with_suggestion(s);
        }
        Err(err)
    }

    // ------------------------------------------------------------ templates

    pub fn templates(&self) -> Vec<ProfileTemplate> {
        profile_templates()
    }

    // -------------------------------------------------------- server catalog

    pub fn installed_servers(&self) -> AppResult<Vec<InstalledServer>> {
        self.db.list_server_versions()
    }

    pub fn catalog(&self) -> AppResult<Vec<CatalogEntry>> {
        let installed = self.db.list_server_versions()?;
        Ok(self.runtime.catalog(&installed))
    }

    /// Install a catalog version: prefers a verified bundled binary when
    /// available, otherwise downloads from the trusted source with progress
    /// events. Returns immediately with a task handle; completion emits
    /// `server-installed` and progress phases.
    pub fn install_server(self: &Arc<Self>, version: String) -> AppResult<()> {
        let entry = self.runtime.find_manifest_version(&version).cloned().ok_or_else(|| {
            AppError::new(
                "version_not_in_manifest",
                format!("版本 {version} 不在受支持的版本清单中"),
            )
        })?;
        if entry.retired {
            return Err(AppError::new(
                "version_retired",
                "该版本为商业 AIStor 版：未安装许可证时无法登录 Console",
            )
            .with_suggestion("请安装并选用社区版（无需许可证）"));
        }
        if !entry.verified {
            return Err(AppError::new(
                "version_unverified",
                "该版本未经校验，不允许安装",
            ));
        }
        if self
            .db
            .get_server_version(&version, self.runtime.architecture())?
            .is_some()
        {
            return Err(AppError::new("already_installed", "该版本已安装"));
        }
        {
            let downloads = self.downloads.lock().unwrap_or_else(|e| e.into_inner());
            if downloads.contains_key(&version) {
                return Err(AppError::new("download_in_progress", "该版本正在安装中"));
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(version.clone(), cancel.clone());

        let service = Arc::clone(self);
        tokio::spawn(async move {
            let result = service.install_server_inner(&version, cancel.clone()).await;
            service
                .downloads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&version);
            match result {
                Ok(outcome) => {
                    service.sink.download(&DownloadProgress {
                        version: version.clone(),
                        architecture: service.runtime.architecture().to_string(),
                        phase: "done".into(),
                        downloaded_bytes: 0,
                        total_bytes: None,
                        percent: Some(100.0),
                        message: if outcome.from_bundled {
                            format!("已从随应用预置的二进制安装 {version}")
                        } else {
                            format!("MinIO Server {version} 安装完成，SHA-256 校验通过")
                        },
                    });
                    service.sink.notify("MinIO Server 已安装", &format!("版本 {version} 校验通过"));
                }
                Err(e) => {
                    if e.code != "download_cancelled" {
                        service.sink.download(&DownloadProgress {
                            version: version.clone(),
                            architecture: service.runtime.architecture().to_string(),
                            phase: "error".into(),
                            downloaded_bytes: 0,
                            total_bytes: None,
                            percent: None,
                            message: e.message.clone(),
                        });
                    }
                }
            }
        });
        Ok(())
    }

    async fn install_server_inner(
        &self,
        version: &str,
        cancel: Arc<AtomicBool>,
    ) -> AppResult<InstallOutcome> {
        // 1) Try bundled (verified the same way as downloaded).
        if let Some(installed) = self.runtime.try_install_from_bundled(version)? {
            self.db.upsert_server_version(&installed)?;
            return Ok(InstallOutcome {
                installed,
                from_bundled: true,
            });
        }
        // 2) Download from manifest source.
        let sink = self.sink.clone();
        let version_owned = version.to_string();
        let progress: crate::runtime::ProgressFn = Arc::new(move |p| {
            let _ = &version_owned;
            sink.download(&p);
        });
        let installed = self
            .runtime
            .download_and_install(version, progress, cancel)
            .await?;
        self.db.upsert_server_version(&installed)?;
        Ok(InstallOutcome {
            installed,
            from_bundled: false,
        })
    }

    pub fn cancel_install(&self, version: &str) {
        if let Some(flag) = self
            .downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(version)
        {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// Remove an installed server version from the managed directory + DB.
    /// Refuses when profiles still reference it unless `force` is true.
    pub fn remove_server(&self, version: &str, force: bool) -> AppResult<()> {
        let arch = self.runtime.architecture().to_string();
        if !force {
            let using: Vec<String> = self
                .db
                .list_profiles()?
                .into_iter()
                .filter(|p| p.server_version == version)
                .map(|p| p.name)
                .collect();
            if !using.is_empty() {
                return Err(AppError::new(
                    "version_in_use",
                    format!("以下配置正在使用该版本：{}", using.join("、")),
                )
                .with_suggestion("请先修改这些配置绑定的 Server 版本，或保留该版本"));
            }
        }
        if self.proc.running_profile_id().is_some() {
            if let Some(p) = self
                .db
                .list_profiles()?
                .into_iter()
                .find(|p| self.proc.running_profile_id().as_deref() == Some(p.id.as_str()))
            {
                if p.server_version == version {
                    return Err(AppError::new(
                        "version_running",
                        "该版本对应的服务正在运行，请先停止服务",
                    ));
                }
            }
        }
        let dir = paths::server_install_dir(&self.data_dir, version, &arch);
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        self.db.delete_server_version(version, &arch)?;
        Ok(())
    }

    /// Re-verify all installed binaries (existence, exec bit, architecture).
    pub fn audit_servers(&self) -> AppResult<HashMap<String, String>> {
        let installed = self.db.list_server_versions()?;
        Ok(self.runtime.audit_installed(&installed))
    }

    // --------------------------------------------------------- service flow

    pub fn status_for(&self, profile: &Profile) -> ServiceStatus {
        self.proc.status_for(profile)
    }

    pub fn check_profile_start(
        &self,
        profile_id: &str,
        allow_create_data_dir: bool,
    ) -> AppResult<ValidationReport> {
        let profile = self.get_profile(profile_id)?;
        let others = self.db.list_profiles()?;
        let secret = self.credential_present(&profile);
        Ok(self.soft_validation(&profile, &others, secret, allow_create_data_dir))
    }

    fn soft_validation(
        &self,
        profile: &Profile,
        others: &[Profile],
        secret_present: bool,
        allow_create_data_dir: bool,
    ) -> ValidationReport {
        let mut checks = validation::validate_profile_fields(profile);
        // Binary
        match self
            .runtime
            .resolve_binary(&profile.server_version, self.runtime.architecture())
        {
            Ok(bin) => match self
                .runtime
                .verify_binary(&bin, self.runtime.architecture())
            {
                Ok(()) => checks.push(CheckItem {
                    id: "server_binary".into(),
                    label: "Server 二进制".into(),
                    ok: true,
                    severity: "ok".into(),
                    message: format!("Server 二进制可用：{}", bin.display()),
                    suggestion: None,
                }),
                Err(e) => checks.push(CheckItem {
                    id: "server_binary".into(),
                    label: "Server 二进制".into(),
                    ok: false,
                    severity: "error".into(),
                    message: e.message,
                    suggestion: e.suggestion,
                }),
            },
            Err(e) => checks.push(CheckItem {
                id: "server_binary".into(),
                label: "Server 二进制".into(),
                ok: false,
                severity: "error".into(),
                message: e.message,
                suggestion: e.suggestion,
            }),
        }
        if self.runtime.is_retired_version(&profile.server_version) {
            let latest = self
                .runtime
                .latest_supported_version()
                .unwrap_or_default();
            checks.push(CheckItem {
                id: "server_license".into(),
                label: "Server 许可证".into(),
                ok: false,
                severity: "error".into(),
                message: format!(
                    "Server {} 为商业 AIStor 版：未安装许可证时 Console 登录报 invalid Login，S3 操作被拒绝",
                    profile.server_version
                ),
                suggestion: Some(format!(
                    "请改用社区版 {latest}（无需许可证）：在「Server 版本」页面下载并安装，然后编辑配置切换版本"
                )),
            });
        }
        checks.push(CheckItem {
            id: "credentials".into(),
            label: "访问凭证".into(),
            ok: secret_present,
            severity: if secret_present { "ok" } else { "error" }.into(),
            message: if secret_present {
                "Root 凭证已保存在安全存储中".into()
            } else {
                "缺少 Root 密码（安全存储中未找到该配置的凭证）".into()
            },
            suggestion: if secret_present {
                None
            } else {
                Some("请编辑配置并重新设置 Root 密码".into())
            },
        });
        let normalized = paths::normalize_path(&profile.data_path);
        let conflict = others
            .iter()
            .find(|p| p.id != profile.id && paths::normalize_path(&p.data_path) == normalized)
            .map(|p| p.name.clone());
        let (data_checks, can_create) = validation::check_data_path(
            &profile.data_path,
            conflict.as_deref(),
            allow_create_data_dir || true,
        );
        checks.extend(data_checks);

        if validation::is_legacy_aistor_data_dir(&normalized) {
            checks.push(CheckItem {
                id: "data_path_legacy".into(),
                label: "数据目录兼容性".into(),
                ok: false,
                severity: "error".into(),
                message: format!(
                    "该数据目录由旧版 AIStor 创建（.minio.sys/format.bin），社区版 Server 无法读取：{}",
                    normalized.display()
                ),
                suggestion: Some(
                    "请改用一个新的数据目录（旧目录可保留备份），不要直接复用".into(),
                ),
            });
        }

        let own_running = self.proc.running_profile_id().as_deref() == Some(profile.id.as_str());
        if !own_running {
            for (id, label, addr, port) in [
                ("api_port", "API 端口", profile.api_address.as_str(), profile.api_port),
                (
                    "console_port",
                    "Console 端口",
                    profile.console_address.as_str(),
                    profile.console_port,
                ),
            ] {
                match validation::port_available(addr, port) {
                    Ok(true) => checks.push(CheckItem {
                        id: id.into(),
                        label: label.into(),
                        ok: true,
                        severity: "ok".into(),
                        message: format!("{label} {addr}:{port} 可用"),
                        suggestion: None,
                    }),
                    Ok(false) => {
                        let alt = validation::suggest_alternative_port(addr, port)
                            .map(|p| format!("，建议改用端口 {p}"))
                            .unwrap_or_default();
                        checks.push(CheckItem {
                            id: id.into(),
                            label: label.into(),
                            ok: false,
                            severity: "error".into(),
                            message: format!("{label} {addr}:{port} 已被占用"),
                            suggestion: Some(format!(
                                "请修改监听端口{alt}（不会自动结束占用进程）"
                            )),
                        });
                    }
                    Err(e) => checks.push(CheckItem {
                        id: id.into(),
                        label: label.into(),
                        ok: false,
                        severity: "error".into(),
                        message: e,
                        suggestion: Some("请检查监听地址设置".into()),
                    }),
                }
            }
        } else {
            checks.push(CheckItem {
                id: "api_port".into(),
                label: "API 端口".into(),
                ok: true,
                severity: "ok".into(),
                message: format!("API 端口 {}:{} 由当前运行实例占用", profile.api_address, profile.api_port),
                suggestion: None,
            });
            checks.push(CheckItem {
                id: "console_port".into(),
                label: "Console 端口".into(),
                ok: true,
                severity: "ok".into(),
                message: format!("Console 端口 {}:{} 由当前运行实例占用", profile.console_address, profile.console_port),
                suggestion: None,
            });
        }

        if let Some(other) = others
            .iter()
            .find(|p| self.proc.running_profile_id().as_deref() == Some(p.id.as_str()))
        {
            if other.id != profile.id {
                checks.push(CheckItem {
                    id: "single_instance".into(),
                    label: "单实例模式".into(),
                    ok: false,
                    severity: "error".into(),
                    message: format!("配置「{}」当前正在运行，MVP 仅支持单实例运行", other.name),
                    suggestion: Some("请先停止正在运行的实例，再启动本配置".into()),
                });
            }
        }
        let mut report = validation::report_from_checks(checks, can_create);
        // When the data dir does not exist, ok must be false until the user
        // confirms creation (allow_create_data_dir).
        let missing_dir_check = report
            .checks
            .iter()
            .find(|c| c.id == "data_path" && c.message.contains("尚不存在"));
        if missing_dir_check.is_some() && !allow_create_data_dir {
            let normalized = paths::normalize_path(&profile.data_path);
            let parent_writable = validation::nearest_existing_ancestor(&normalized)
                .map(|a| validation::directory_rw_status(&a).is_ok())
                .unwrap_or(false);
            if parent_writable {
                report.can_create_data_dir = true;
                report.ok = false;
            }
        }
        report
    }

    pub async fn start_profile(
        self: &Arc<Self>,
        profile_id: &str,
        allow_create_data_dir: bool,
    ) -> AppResult<ServiceStatus> {
        let profile = self.get_profile(profile_id)?;
        let password = self
            .creds
            .get_password(&profile.root_password_ref)?
            .ok_or_else(|| {
                AppError::new("credential_missing", "未找到该配置的 Root 密码")
                    .with_suggestion("请编辑配置并重新设置 Root 密码")
            })?;
        let others = self.db.list_profiles()?;
        let status = self
            .proc
            .start(profile.clone(), others, password, allow_create_data_dir)
            .await?;
        Ok(status)
    }

    pub fn stop_profile(&self, profile_id: &str) -> AppResult<ServiceStatus> {
        let profile = self.get_profile(profile_id)?;
        self.proc.stop(profile_id, None)?;
        Ok(self.proc.status_for(&profile))
    }

    pub async fn restart_profile(
        self: &Arc<Self>,
        profile_id: &str,
        allow_create_data_dir: bool,
    ) -> AppResult<ServiceStatus> {
        let profile = self.get_profile(profile_id)?;
        // Stop first if running (error if stop times out).
        if self.proc.running_profile_id().as_deref() == Some(profile_id)
            || self.proc.status_for(&profile).state == ServiceState::Running
        {
            self.proc.stop(profile_id, None)?;
        }
        self.start_profile(profile_id, allow_create_data_dir).await
    }

    pub fn force_kill_profile(&self, profile_id: &str) -> AppResult<ServiceStatus> {
        let profile = self.get_profile(profile_id)?;
        self.proc.force_kill(profile_id)?;
        Ok(self.proc.status_for(&profile))
    }

    pub async fn refresh_profile_status(&self, profile_id: &str) -> AppResult<ServiceStatus> {
        let profile = self.get_profile(profile_id)?;
        Ok(self.proc.refresh_status(&profile).await)
    }

    /// Decide how the app should present itself at launch. When the user has
    /// chosen "hide window and show menu bar icon" and a valid default profile
    /// exists, the app opens silently in the menu bar and starts that profile
    /// instead of showing the main window.
    pub fn launch_mode(&self) -> LaunchMode {
        let settings = self.settings();
        if !settings.onboarding_completed
            || settings.close_window_behavior != CloseWindowBehavior::HideWithTray
        {
            return LaunchMode::Window;
        }
        let Some(profile_id) = settings.default_profile_id.clone() else {
            return LaunchMode::Window;
        };
        match self.db.get_profile(&profile_id) {
            Ok(Some(_)) => LaunchMode::TrayOnly { profile_id },
            _ => LaunchMode::Window,
        }
    }

    /// Start the default profile for a tray-only launch. Skips when any
    /// managed server is already running (e.g. recovered after an app
    /// restart); failures are logged and reported via the normal failure
    /// notification path.
    pub async fn run_tray_startup(self: &Arc<Self>, profile_id: &str) -> Option<String> {
        if self.has_any_running_server() {
            return None;
        }
        match self.start_profile(profile_id, true).await {
            Ok(_) => Some(profile_id.to_string()),
            Err(e) => {
                log::warn!("tray auto start failed: {e}");
                None
            }
        }
    }

    /// React to app launch: if a profile has auto_start (and settings allow),
    /// start it. Called after the UI is ready.
    pub async fn run_auto_start(self: &Arc<Self>) -> Option<String> {
        let settings = self.settings();
        let target = settings
            .default_profile_id
            .clone()
            .or_else(|| settings.selected_profile_id.clone());
        let profiles = self.db.list_profiles().ok()?;
        let auto = profiles
            .iter()
            .find(|p| p.auto_start && Some(&p.id) == target.as_ref())
            .or_else(|| profiles.iter().find(|p| p.auto_start))?;
        if self.proc.running_profile_id().is_some() {
            return None;
        }
        match self.start_profile(&auto.id, true).await {
            Ok(_) => Some(auto.id.clone()),
            Err(e) => {
                log::warn!("auto start failed: {e}");
                None
            }
        }
    }

    // ------------------------------------------------------------------ logs

    pub fn live_logs(&self, profile_id: &str) -> Vec<LogEntry> {
        self.logs.snapshot(profile_id)
    }

    pub fn history_logs(&self, profile_id: &str, max_lines: usize) -> Vec<LogEntry> {
        self.logs.history(profile_id, max_lines)
    }

    pub fn clear_live_logs(&self, profile_id: &str) {
        self.logs.clear_view(profile_id);
    }

    /// Export history log (already redacted) to a user-chosen destination.
    pub fn export_logs(&self, profile_id: &str, destination: &str) -> AppResult<String> {
        let dest = PathBuf::from(destination.trim());
        if dest.as_os_str().is_empty() {
            return Err(AppError::new("export_path_empty", "导出路径不能为空"));
        }
        let history = self.logs.history(profile_id, usize::MAX);
        let mut out = String::new();
        out.push_str("# MinIO 导出日志\n");
        out.push_str("# 说明：日志已做敏感信息脱敏；导出前请自行确认无敏感内容。\n");
        out.push_str(&format!("# 配置 ID：{profile_id}\n"));
        out.push_str(&format!(
            "# 导出时间：{}\n\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        ));
        for e in history {
            out.push_str(&format!("{} [{}] {}\n", e.timestamp, e.stream, e.line));
        }
        crate::runtime::write_file_atomic(&dest, out.as_bytes())?;
        Ok(dest.to_string_lossy().to_string())
    }

    // ------------------------------------------------------------ misc info

    pub fn available_space_bytes(&self, path: &str) -> Option<u64> {
        available_space_bytes(Path::new(path))
    }

    pub fn endpoint_info(&self, profile: &Profile) -> (String, String) {
        (api_endpoint(profile), console_url(profile))
    }
}

/// Use `statvfs` to get free bytes for a directory (None when unavailable).
pub fn available_space_bytes(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let ret = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
        if ret == 0 {
            Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
        } else {
            None
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Detect macOS version via `sw_vers` and check the >= 12.0 requirement.
pub fn detect_macos_support() -> (String, bool) {
    let output = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output();
    let version = output
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    let supported = version
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .map(|major| major >= 12)
        .unwrap_or(false);
    (version, supported)
}

/// Open a URL in the default browser (only http/https). Used for "打开 Console".
pub fn open_url_external(url: &str) -> AppResult<()> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(AppError::new("invalid_url", "仅支持打开 http/https 地址"));
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(url)
            .status()
            .map_err(|e| AppError::new("open_failed", format!("无法打开浏览器：{e}")))?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = url;
        Err(AppError::new("unsupported_os", "仅支持 macOS"))
    }
}

/// Best-effort macOS notification via osascript (no extra permissions needed).
pub fn send_macos_notification(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            esc(body),
            esc(title)
        );
        let _ = std::process::Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(script)
            .output();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (title, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::NoopEventSink;
    use crate::settings::CloseWindowBehavior;
    use tempfile::tempdir;

    fn service_with_defaults(
        close: CloseWindowBehavior,
        default_profile: Option<&str>,
    ) -> (tempfile::TempDir, Arc<AppService>, Option<String>) {
        let dir = tempdir().unwrap();
        let creds = CredentialStore::from_test_file(dir.path().join("keychain.json"));
        let service = AppService::new_with_creds(
            dir.path().join("app"),
            Arc::new(NoopEventSink),
            creds,
        )
        .unwrap();
        let profile_id = if let Some(name) = default_profile {
            let data = dir.path().join(format!("data-{name}"));
            std::fs::create_dir_all(&data).unwrap();
            let profile = service
                .create_profile(ProfileInput {
                    name: name.to_string(),
                    description: String::new(),
                    server_version: "RELEASE.2025-09-07T16-13-09Z".into(),
                    data_path: data.to_string_lossy().to_string(),
                    api_address: "127.0.0.1".into(),
                    api_port: 19000,
                    console_address: "127.0.0.1".into(),
                    console_port: 19001,
                    root_user: "minioadmin".into(),
                    root_password: Some("StrongPass123".into()),
                    extra_args: vec![],
                    env_vars: Default::default(),
                    auto_start: false,
                })
                .unwrap();
            Some(profile.id)
        } else {
            None
        };
        let mut settings = service.settings();
        settings.close_window_behavior = close;
        settings.default_profile_id = profile_id.clone();
        settings.onboarding_completed = true;
        service.update_settings(settings).unwrap();
        (dir, service, profile_id)
    }

    #[test]
    fn launch_mode_is_window_for_non_tray_close_behaviors() {
        for close in [
            CloseWindowBehavior::Hide,
            CloseWindowBehavior::Quit,
            CloseWindowBehavior::HideWithTray,
        ] {
            let (_dir, service, _) = service_with_defaults(close, Some("本地开发"));
            let expected_tray = close == CloseWindowBehavior::HideWithTray;
            assert_eq!(
                matches!(service.launch_mode(), LaunchMode::TrayOnly { .. }),
                expected_tray
            );
        }
    }

    #[test]
    fn launch_mode_is_window_before_onboarding_completes() {
        let (_dir, service, _) =
            service_with_defaults(CloseWindowBehavior::HideWithTray, Some("本地开发"));
        let mut settings = service.settings();
        settings.onboarding_completed = false;
        service.update_settings(settings).unwrap();
        assert_eq!(service.launch_mode(), LaunchMode::Window);
    }

    #[test]
    fn launch_mode_tray_only_uses_valid_default_profile() {
        let (_dir, service, profile_id) =
            service_with_defaults(CloseWindowBehavior::HideWithTray, Some("本地开发"));
        let id = profile_id.unwrap();
        assert_eq!(
            service.launch_mode(),
            LaunchMode::TrayOnly { profile_id: id }
        );
    }

    #[test]
    fn launch_mode_falls_back_to_window_without_default_profile() {
        let (_dir, service, _) =
            service_with_defaults(CloseWindowBehavior::HideWithTray, None);
        assert_eq!(service.launch_mode(), LaunchMode::Window);
    }

    #[test]
    fn launch_mode_falls_back_when_default_profile_is_missing() {
        let (_dir, service, _) =
            service_with_defaults(CloseWindowBehavior::HideWithTray, Some("本地开发"));
        let mut settings = service.settings();
        settings.default_profile_id = Some("missing-profile".into());
        // Bypass reference validation to simulate a stale/imported setting.
        settings
            .save(&service.db)
            .unwrap();
        *service.settings.lock().unwrap() = settings;
        assert_eq!(service.launch_mode(), LaunchMode::Window);
    }

    #[tokio::test]
    async fn tray_startup_without_installed_server_does_not_panic() {
        let (_dir, service, profile_id) =
            service_with_defaults(CloseWindowBehavior::HideWithTray, Some("本地开发"));
        assert!(service
            .run_tray_startup(&profile_id.unwrap())
            .await
            .is_none());
    }

    #[test]
    fn validation_blocks_retired_aistor_version_with_license_hint() {
        let dir = tempdir().unwrap();
        let service = service_with_defaults(CloseWindowBehavior::Hide, None).1;
        let data = dir.path().join("retired-data");
        std::fs::create_dir_all(&data).unwrap();
        let input = ProfileInput {
            name: "旧版配置".into(),
            description: String::new(),
            server_version: "RELEASE.2026-09-19T17-05-25Z".into(),
            data_path: data.to_string_lossy().to_string(),
            api_address: "127.0.0.1".into(),
            api_port: 19010,
            console_address: "127.0.0.1".into(),
            console_port: 19011,
            root_user: "minioadmin".into(),
            root_password: Some("StrongPass123".into()),
            extra_args: vec![],
            env_vars: Default::default(),
            auto_start: false,
        };
        let report = service.validate_input(&input, None, false);
        assert!(!report.ok, "retired AIStor version must block save");
        let check = report
            .checks
            .iter()
            .find(|c| c.id == "server_version")
            .unwrap();
        assert_eq!(check.severity, "error");
        assert!(check.message.contains("AIStor"), "{}", check.message);
        assert!(check
            .suggestion
            .as_deref()
            .unwrap_or_default()
            .contains("RELEASE.2025-09-07T16-13-09Z"));
    }

    #[test]
    fn validation_blocks_legacy_aistor_data_dir() {
        let dir = tempdir().unwrap();
        let service = service_with_defaults(CloseWindowBehavior::Hide, None).1;
        let data = dir.path().join("legacy-data");
        let sys = data.join(".minio.sys");
        std::fs::create_dir_all(&sys).unwrap();
        std::fs::write(sys.join("format.bin"), b"x").unwrap();
        let input = ProfileInput {
            name: "旧数据目录".into(),
            description: String::new(),
            server_version: "RELEASE.2025-09-07T16-13-09Z".into(),
            data_path: data.to_string_lossy().to_string(),
            api_address: "127.0.0.1".into(),
            api_port: 19012,
            console_address: "127.0.0.1".into(),
            console_port: 19013,
            root_user: "minioadmin".into(),
            root_password: Some("StrongPass123".into()),
            extra_args: vec![],
            env_vars: Default::default(),
            auto_start: false,
        };
        let report = service.validate_input(&input, None, false);
        assert!(!report.ok, "legacy AIStor data dir must block save");
        let check = report
            .checks
            .iter()
            .find(|c| c.id == "data_path_legacy")
            .unwrap();
        assert_eq!(check.severity, "error");
        assert!(check.message.contains("format.bin"));
    }
}
