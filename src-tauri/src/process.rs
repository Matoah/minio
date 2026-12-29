use crate::errors::{AppError, AppResult};
use crate::events::EventSink;
use crate::logs::{LogManager, LogTailer};
use crate::models::{CheckItem, Profile, ServiceState, ServiceStatus};
use crate::paths;
use crate::runtime::ServerRuntimeManager;
use crate::validation;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(25);
const STOP_TIMEOUT: Duration = Duration::from_secs(8);
const HEALTH_CHECK_INTERVAL: Duration = Duration::from_millis(400);

/// Persisted runtime metadata for a managed process (used only to recover
/// state after an app restart — never the single source of truth).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeRecord {
    pub profile_id: String,
    pub pid: u32,
    pub process_start_unix: u64,
    pub server_version: String,
    pub binary_path: String,
    pub started_at: String,
    pub api_endpoint: String,
    pub console_url: String,
    pub args_summary: Vec<String>,
}

/// In-memory handle of a child we spawned directly.
struct LiveProcess {
    profile_id: String,
    pid: u32,
    child: Option<Child>,
    started_at: String,
    server_version: String,
    _stdin: Option<ChildStdin>,
    stop_tailer: Arc<AtomicBool>,
}

/// Status snapshot kept in memory (and used after recovery from disk).
#[derive(Debug, Clone)]
struct StatusRecord {
    state: ServiceState,
    pid: Option<u32>,
    started_at: Option<String>,
    server_version: Option<String>,
    message: Option<String>,
    suggestion: Option<String>,
    last_exit_at: Option<String>,
    healthy: bool,
}

/// Manages the single active MinIO Server process (MVP single-instance mode),
/// health checks, log tailing and state recovery across app restarts.
pub struct ProcessManager {
    data_dir: PathBuf,
    logs: LogManager,
    sink: Arc<dyn EventSink>,
    runtime: Arc<ServerRuntimeManager>,
    live: Mutex<Option<LiveProcess>>,
    status: Mutex<HashMap<String, StatusRecord>>,
    monitor_running: AtomicBool,
}

impl ProcessManager {
    pub fn new(
        data_dir: PathBuf,
        logs: LogManager,
        sink: Arc<dyn EventSink>,
        runtime: Arc<ServerRuntimeManager>,
    ) -> Self {
        Self {
            data_dir,
            logs,
            sink,
            runtime,
            live: Mutex::new(None),
            status: Mutex::new(HashMap::new()),
            monitor_running: AtomicBool::new(false),
        }
    }

    pub fn logs(&self) -> &LogManager {
        &self.logs
    }

    pub fn runtime(&self) -> &Arc<ServerRuntimeManager> {
        &self.runtime
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn running_profile_id(&self) -> Option<String> {
        self.live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|l| l.profile_id.clone())
    }

    pub fn live_pid(&self) -> Option<u32> {
        self.live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|l| l.pid)
    }

    // ------------------------------------------------------------ status API

    /// Compute the current status of a profile, combining our live process,
    /// runtime metadata on disk (after app restart) and the profile metadata.
    pub fn status_for(&self, profile: &Profile) -> ServiceStatus {
        let other_running = self
            .running_profile_id()
            .filter(|id| id != &profile.id);

        // Live handle for this profile?
        {
            let guard = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(live) = guard.as_ref().filter(|l| l.profile_id == profile.id) {
                let rec = self.status_record(&profile.id);
                let (state, healthy, message, suggestion, last_exit_at) = match rec {
                    Some(r) => (
                        r.state,
                        r.healthy,
                        r.message,
                        r.suggestion,
                        r.last_exit_at,
                    ),
                    None => (ServiceState::Running, true, None, None, None),
                };
                return ServiceStatus {
                    profile_id: profile.id.clone(),
                    state,
                    pid: Some(live.pid),
                    started_at: Some(live.started_at.clone()),
                    message,
                    suggestion,
                    server_version: Some(live.server_version.clone()),
                    api_endpoint: api_endpoint(profile),
                    console_url: console_url(profile),
                    healthy,
                    other_running_profile_id: None,
                    last_exit_at,
                };
            }
        }

        // No live handle: could be a recovered process from a previous app run.
        let rec = self.status_record(&profile.id);
        if let Some(r) = &rec {
            if let Some(pid) = r.pid {
                if matches!(r.state, ServiceState::Running | ServiceState::Starting) {
                    let expected = read_runtime_record(&self.data_dir, &profile.id)
                        .ok()
                        .flatten()
                        .map(|rec| rec.binary_path)
                        .unwrap_or_else(|| {
                            self.runtime
                                .resolve_binary(
                                    &profile.server_version,
                                    self.runtime.architecture(),
                                )
                                .map(|p| p.to_string_lossy().to_string())
                                .unwrap_or_default()
                        });
                    if verify_process_identity(pid, &expected) {
                        return ServiceStatus {
                            profile_id: profile.id.clone(),
                            state: r.state,
                            pid: Some(pid),
                            started_at: r.started_at.clone(),
                            message: r.message.clone(),
                            suggestion: r.suggestion.clone(),
                            server_version: Some(profile.server_version.clone()),
                            api_endpoint: api_endpoint(profile),
                            console_url: console_url(profile),
                            healthy: r.healthy,
                            other_running_profile_id: other_running.clone(),
                            last_exit_at: r.last_exit_at.clone(),
                        };
                    }
                }
            }
        }

        // Is the server binary installed + valid for this profile?
        let binary_ok = self
            .runtime
            .resolve_binary(&profile.server_version, self.runtime.architecture())
            .ok()
            .map(|p| {
                self.runtime
                    .verify_binary(&p, self.runtime.architecture())
                    .is_ok()
            })
            .unwrap_or(false);

        if !binary_ok {
            return ServiceStatus {
                profile_id: profile.id.clone(),
                state: ServiceState::NotInstalled,
                pid: None,
                started_at: None,
                message: Some(format!(
                    "尚未安装 Server 版本 {}",
                    profile.server_version
                )),
                suggestion: Some("请在「Server 版本」页面下载并安装该版本".into()),
                server_version: Some(profile.server_version.clone()),
                api_endpoint: api_endpoint(profile),
                console_url: console_url(profile),
                healthy: false,
                other_running_profile_id: other_running,
                last_exit_at: rec.as_ref().and_then(|r| r.last_exit_at.clone()),
            };
        }

        if let Some(r) = &rec {
            if r.state == ServiceState::Abnormal {
                return ServiceStatus {
                    profile_id: profile.id.clone(),
                    state: ServiceState::Abnormal,
                    pid: None,
                    started_at: r.started_at.clone(),
                    message: r.message.clone(),
                    suggestion: r.suggestion.clone(),
                    server_version: Some(profile.server_version.clone()),
                    api_endpoint: api_endpoint(profile),
                    console_url: console_url(profile),
                    healthy: false,
                    other_running_profile_id: other_running,
                    last_exit_at: r.last_exit_at.clone(),
                };
            }
        }

        ServiceStatus {
            profile_id: profile.id.clone(),
            state: ServiceState::Stopped,
            pid: None,
            started_at: None,
            message: None,
            suggestion: None,
            server_version: Some(profile.server_version.clone()),
            api_endpoint: api_endpoint(profile),
            console_url: console_url(profile),
            healthy: false,
            other_running_profile_id: other_running,
            last_exit_at: rec.and_then(|r| r.last_exit_at),
        }
    }

    fn status_record(&self, profile_id: &str) -> Option<StatusRecord> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(profile_id)
            .cloned()
    }

    fn set_status(&self, profile_id: &str, rec: StatusRecord) {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(profile_id.to_string(), rec);
    }

    pub fn emit_status(&self, profile: &Profile) {
        self.sink.status(&self.status_for(profile));
    }

    // ------------------------------------------------------------ start flow

    /// Validate everything before start. Returns the list of checks on success,
    /// or a structured error describing the first blocking problem.
    pub fn preflight(
        &self,
        profile: &Profile,
        other_profiles: &[Profile],
        secret_present: bool,
        allow_create_data_dir: bool,
    ) -> AppResult<Vec<CheckItem>> {
        let mut checks = validation::validate_profile_fields(profile);

        // Binary present + verified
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

        // A retired AIStor build cannot serve requests without a paid license.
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

        // Credentials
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

        // Data path (conflict + existence + permissions)
        let normalized = paths::normalize_path(&profile.data_path);
        let conflict_owner = other_profiles
            .iter()
            .find(|p| p.id != profile.id && paths::normalize_path(&p.data_path) == normalized)
            .map(|p| p.name.clone());
        let (data_checks, can_create) = validation::check_data_path(
            &profile.data_path,
            conflict_owner.as_deref(),
            allow_create_data_dir,
        );
        let data_path_creatable = can_create
            && data_checks
                .iter()
                .any(|c| c.id == "data_path" && c.ok && c.message.contains("已自动创建"));
        checks.extend(data_checks);

        // Old AIStor data directories use .minio.sys/format.bin which the
        // community binary cannot read — block start with an actionable hint.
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

        // Port availability (skipped when this profile itself is the running
        // instance, e.g. during a restart where the socket is briefly bound).
        let own_running = self.running_profile_id().as_deref() == Some(profile.id.as_str());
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
        }

        // Single-instance rule: another profile is running right now.
        if let Some(other) = other_profiles
            .iter()
            .find(|p| self.running_profile_id().as_deref() == Some(p.id.as_str()))
        {
            checks.push(CheckItem {
                id: "single_instance".into(),
                label: "单实例模式".into(),
                ok: false,
                severity: "error".into(),
                message: format!("配置「{}」当前正在运行，MVP 仅支持单实例运行", other.name),
                suggestion: Some("请先停止正在运行的实例，再启动本配置".into()),
            });
        }

        let _ = data_path_creatable;
        let report = validation::report_from_checks(checks, can_create);
        if report.ok {
            Ok(report.checks)
        } else {
            let first_error = report
                .checks
                .iter()
                .find(|c| !c.ok && c.severity == "error")
                .cloned();
            let (message, suggestion) = match first_error {
                Some(c) => (format!("{}：{}", c.label, c.message), c.suggestion.clone()),
                None => ("启动前检查未通过".into(), None),
            };
            let mut err = AppError::new("preflight_failed", message);
            if let Some(s) = suggestion {
                err = err.with_suggestion(s);
            }
            Err(err)
        }
    }

    /// Start the server for `profile`. `password` is held in memory only and
    /// never logged/persisted. `allow_create_data_dir` must come from an
    /// explicit user confirmation.
    pub async fn start(
        self: &Arc<Self>,
        profile: Profile,
        other_profiles: Vec<Profile>,
        password: String,
        allow_create_data_dir: bool,
    ) -> AppResult<ServiceStatus> {
        if let Some(running) = self.running_profile_id() {
            if running == profile.id {
                return Err(AppError::new(
                    "already_running",
                    "该配置对应的服务已经在运行中",
                ));
            }
            return Err(AppError::new(
                "another_instance_running",
                "已有其他配置的实例正在运行，请先停止后再启动",
            ));
        }

        // Pre-flight checks
        self.preflight(&profile, &other_profiles, !password.is_empty(), allow_create_data_dir)?;

        // Create data dir if the user confirmed and it is missing.
        let data_path = paths::normalize_path(&profile.data_path);
        if !data_path.exists() {
            if !allow_create_data_dir {
                return Err(AppError::new(
                    "data_dir_missing",
                    format!("数据目录不存在：{}", data_path.display()),
                )
                .with_suggestion("确认后创建数据目录，或选择已存在的目录"));
            }
            std::fs::create_dir_all(&data_path).map_err(|e| {
                AppError::new("data_dir_create_failed", format!("无法创建数据目录：{e}"))
            })?;
        }

        let bin = self
            .runtime
            .resolve_binary(&profile.server_version, self.runtime.architecture())?;

        let started_at = chrono::Utc::now().to_rfc3339();
        self.set_status(
            &profile.id,
            StatusRecord {
                state: ServiceState::Starting,
                pid: None,
                started_at: Some(started_at.clone()),
                server_version: Some(profile.server_version.clone()),
                message: Some("正在启动 MinIO Server…".into()),
                suggestion: None,
                last_exit_at: None,
                healthy: false,
            },
        );

        // Prepare raw log files (fresh per run; combined history is kept).
        let log_dir = paths::logs_dir_for(&self.data_dir, &profile.id);
        std::fs::create_dir_all(&log_dir)?;
        let stdout_path = crate::logs::raw_stdout_path(&self.data_dir, &profile.id);
        let stderr_path = crate::logs::raw_stderr_path(&self.data_dir, &profile.id);
        let stdout_file = std::fs::File::create(&stdout_path)?;
        let stderr_file = std::fs::File::create(&stderr_path)?;

        // Build argv (array, no shell).
        let mut args: Vec<String> = vec![
            "server".into(),
            data_path.to_string_lossy().to_string(),
            "--address".into(),
            format!("{}:{}", profile.api_address, profile.api_port),
            "--console-address".into(),
            format!("{}:{}", profile.console_address, profile.console_port),
        ];
        args.extend(profile.extra_args.iter().cloned());

        let mut cmd = Command::new(&bin);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file))
            .env_clear()
            .env("HOME", std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("LANG", "en_US.UTF-8")
            .env("MINIO_ROOT_USER", &profile.root_user)
            .env("MINIO_ROOT_PASSWORD", &password);
        for (k, v) in &profile.env_vars {
            if k.to_ascii_uppercase().starts_with("MINIO_") {
                cmd.env(k, v);
            }
        }
        cmd.current_dir(&data_path);

        let secrets = vec![password.clone(), profile.root_user.clone()];

        let mut child = cmd.spawn().map_err(|e| {
            let (code, msg, sugg) = if e.kind() == std::io::ErrorKind::PermissionDenied {
                (
                    "spawn_permission_denied",
                    format!("无法执行 Server 二进制：{e}"),
                    Some("请重新安装该 Server 版本，或检查文件权限".to_string()),
                )
            } else {
                (
                    "spawn_failed",
                    format!("启动 Server 进程失败：{e}"),
                    Some("请确认二进制文件完整并重新安装该版本".to_string()),
                )
            };
            self.set_status(
                &profile.id,
                StatusRecord {
                    state: ServiceState::Abnormal,
                    pid: None,
                    started_at: Some(started_at.clone()),
                    server_version: Some(profile.server_version.clone()),
                    message: Some(msg.clone()),
                    suggestion: sugg.clone(),
                    last_exit_at: None,
                    healthy: false,
                },
            );
            let mut err = AppError::new(code, msg);
            if let Some(s) = sugg {
                err = err.with_suggestion(s);
            }
            err
        })?;
        let pid = child.id();
        let stdin = child.stdin.take();

        // Record PID + start time immediately.
        let start_unix = process_start_time(pid).unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        });
        let record = RuntimeRecord {
            profile_id: profile.id.clone(),
            pid,
            process_start_unix: start_unix,
            server_version: profile.server_version.clone(),
            binary_path: bin.to_string_lossy().to_string(),
            started_at: started_at.clone(),
            api_endpoint: api_endpoint(&profile),
            console_url: console_url(&profile),
            args_summary: summary_args(&profile),
        };
        persist_runtime_record(&self.data_dir, &record);

        self.set_status(
            &profile.id,
            StatusRecord {
                state: ServiceState::Starting,
                pid: Some(pid),
                started_at: Some(started_at.clone()),
                server_version: Some(profile.server_version.clone()),
                message: Some("进程已启动，等待健康检查…".into()),
                suggestion: None,
                last_exit_at: None,
                healthy: false,
            },
        );
        self.sink.status(&self.status_for(&profile));

        // Tail raw stdout/stderr files into the live buffer + redacted history.
        let stop_tailer = Arc::new(AtomicBool::new(false));
        {
            let logs = self.logs.clone();
            let profile_id = profile.id.clone();
            let stop = stop_tailer.clone();
            let mut tailer = LogTailer::new(&self.data_dir, &profile.id);
            let secrets_clone = secrets.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    tailer.poll(&logs, &profile_id, &secrets_clone);
                    std::thread::sleep(Duration::from_millis(250));
                }
                tailer.poll(&logs, &profile_id, &secrets_clone);
            });
        }

        {
            let mut guard = self.live.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(LiveProcess {
                profile_id: profile.id.clone(),
                pid,
                child: Some(child),
                started_at: started_at.clone(),
                server_version: profile.server_version.clone(),
                _stdin: stdin,
                stop_tailer,
            });
        }

        // Monitor the child for unexpected exit (also covers post-start crash).
        self.spawn_monitor(profile.clone());

        // Wait for health check to pass, or fail fast on exit / timeout.
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        loop {
            if let Some(exit_desc) = self.check_exited(&profile.id) {
                let suggestion = self.diagnose_startup_failure(&profile, &secrets);
                let msg = format!("MinIO Server 启动后立即退出：{exit_desc}");
                self.set_status(
                    &profile.id,
                    StatusRecord {
                        state: ServiceState::Abnormal,
                        pid: None,
                        started_at: Some(started_at.clone()),
                        server_version: Some(profile.server_version.clone()),
                        message: Some(msg.clone()),
                        suggestion: suggestion.clone(),
                        last_exit_at: Some(chrono::Utc::now().to_rfc3339()),
                        healthy: false,
                    },
                );
                self.sink.status(&self.status_for(&profile));
                self.sink.notify("MinIO 启动失败", &msg);
                let mut err = AppError::new("startup_exited", msg);
                if let Some(s) = suggestion {
                    err = err.with_suggestion(s);
                }
                return Err(err);
            }

            if self.health_check(&profile).await {
                self.set_status(
                    &profile.id,
                    StatusRecord {
                        state: ServiceState::Running,
                        pid: Some(pid),
                        started_at: Some(started_at.clone()),
                        server_version: Some(profile.server_version.clone()),
                        message: None,
                        suggestion: None,
                        last_exit_at: None,
                        healthy: true,
                    },
                );
                self.sink.status(&self.status_for(&profile));
                self.sink.notify(
                    "MinIO 已启动",
                    &format!("{} 正在运行", api_endpoint(&profile)),
                );
                return Ok(self.status_for(&profile));
            }

            if Instant::now() >= deadline {
                let msg = "启动超时：MinIO Server 在限定时间内未通过健康检查";
                self.set_status(
                    &profile.id,
                    StatusRecord {
                        state: ServiceState::Abnormal,
                        pid: self.live_pid(),
                        started_at: Some(started_at.clone()),
                        server_version: Some(profile.server_version.clone()),
                        message: Some(msg.into()),
                        suggestion: Some(
                            "请查看「运行日志」排查端口、数据目录或参数配置问题".into(),
                        ),
                        last_exit_at: None,
                        healthy: false,
                    },
                );
                let _ = self.signal_and_wait(&profile.id, Duration::from_secs(3));
                self.sink.status(&self.status_for(&profile));
                self.sink.notify("MinIO 启动失败", msg);
                return Err(AppError::new("start_timeout", msg)
                    .with_suggestion("请查看「运行日志」排查端口、数据目录或参数配置问题"));
            }
            tokio::time::sleep(HEALTH_CHECK_INTERVAL).await;
        }
    }

    async fn health_check(&self, profile: &Profile) -> bool {
        let host = if profile.api_address == "0.0.0.0" || profile.api_address == "::" {
            "127.0.0.1"
        } else if profile.api_address == "::1" {
            "[::1]"
        } else {
            profile.api_address.as_str()
        };
        let url = if host.contains(':') && !host.starts_with('[') {
            format!("http://[{host}]:{}/minio/health/live", profile.api_port)
        } else {
            format!("http://{host}:{}/minio/health/live", profile.api_port)
        };
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_millis(1500))
            .build()
        {
            Ok(c) => c,
            Err(_) => return false,
        };
        matches!(client.get(&url).send().await, Ok(resp) if resp.status().is_success())
    }

    fn spawn_monitor(self: &Arc<Self>, profile: Profile) {
        if self.monitor_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                if mgr.running_profile_id().as_deref() != Some(profile.id.as_str()) {
                    break;
                }
                if let Some(exit_desc) = mgr.check_exited(&profile.id) {
                    let rec = mgr.status_record(&profile.id);
                    let was_running = rec
                        .as_ref()
                        .map(|r| r.state == ServiceState::Running)
                        .unwrap_or(false);
                    if was_running {
                        let msg = format!("MinIO Server 异常退出：{exit_desc}");
                        mgr.set_status(
                            &profile.id,
                            StatusRecord {
                                state: ServiceState::Abnormal,
                                pid: None,
                                started_at: rec.as_ref().and_then(|r| r.started_at.clone()),
                                server_version: Some(profile.server_version.clone()),
                                message: Some(msg.clone()),
                                suggestion: Some(
                                    "请查看「运行日志」查看退出原因；可尝试重新启动".into(),
                                ),
                                last_exit_at: Some(chrono::Utc::now().to_rfc3339()),
                                healthy: false,
                            },
                        );
                        mgr.sink.status(&mgr.status_for(&profile));
                        mgr.sink.notify("MinIO 异常退出", &msg);
                    }
                    break;
                }
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
            mgr.monitor_running.store(false, Ordering::SeqCst);
        });
    }

    /// If the managed child has exited, take it out of the live slot and
    /// return a human description of the exit status.
    fn check_exited(&self, profile_id: &str) -> Option<String> {
        let mut guard = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let live = guard.as_mut()?;
        if live.profile_id != profile_id {
            return None;
        }
        let child = live.child.as_mut()?;
        let status = child
            .try_wait()
            .map_err(|e| log::warn!("try_wait failed: {e}"))
            .ok()??;
        live.stop_tailer.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_file(paths::runtime_file(&self.data_dir, profile_id));
        let desc = match status.code() {
            Some(code) => format!("退出码 {code}"),
            None => "被信号终止".to_string(),
        };
        *guard = None;
        Some(desc)
    }

    // ------------------------------------------------------------- stop flow

    /// Stop the running server for `profile_id`. Prefers SIGTERM, waits up to
    /// `timeout`; returns `stop_timeout` if still alive (caller may then use
    /// `force_kill` after explicit confirmation).
    pub fn stop(&self, profile_id: &str, timeout: Option<Duration>) -> AppResult<()> {
        if self.live_pid().is_none() {
            // Possibly a recovered external process.
            let had_recovered = self.stop_recovered_process(profile_id, timeout)?;
            if !had_recovered {
                return Err(AppError::new(
                    "not_running",
                    "当前配置没有正在运行的受管实例",
                ));
            }
            self.clear_status_and_record(profile_id, ServiceState::Stopped, None, None);
            return Ok(());
        }
        if self.running_profile_id().as_deref() != Some(profile_id) {
            return Err(AppError::new(
                "not_running",
                "当前配置没有正在运行的受管实例",
            ));
        }
        let prev = self.status_record(profile_id);
        let pid = self.live_pid();
        self.set_status(
            profile_id,
            StatusRecord {
                state: ServiceState::Stopping,
                pid,
                started_at: prev.as_ref().and_then(|r| r.started_at.clone()),
                server_version: prev.as_ref().and_then(|r| r.server_version.clone()),
                message: Some("正在停止 MinIO Server…".into()),
                suggestion: None,
                last_exit_at: None,
                healthy: false,
            },
        );
        let timeout = timeout.unwrap_or(STOP_TIMEOUT);
        let stopped = self.signal_and_wait(profile_id, timeout);
        if stopped {
            self.clear_status_and_record(profile_id, ServiceState::Stopped, None, None);
            Ok(())
        } else {
            self.set_status(
                profile_id,
                StatusRecord {
                    state: ServiceState::Stopping,
                    pid,
                    started_at: prev.as_ref().and_then(|r| r.started_at.clone()),
                    server_version: prev.as_ref().and_then(|r| r.server_version.clone()),
                    message: Some("停止超时：进程未在限定时间内退出".into()),
                    suggestion: Some("可在确认后使用「强制结束」终止该进程".into()),
                    last_exit_at: None,
                    healthy: false,
                },
            );
            Err(AppError::new(
                "stop_timeout",
                "停止超时：MinIO Server 进程未在限定时间内退出",
            )
            .with_suggestion("可在确认后使用「强制结束」"))
        }
    }

    fn clear_status_and_record(
        &self,
        profile_id: &str,
        state: ServiceState,
        message: Option<String>,
        suggestion: Option<String>,
    ) {
        let prev = self.status_record(profile_id);
        self.set_status(
            profile_id,
            StatusRecord {
                state,
                pid: None,
                started_at: None,
                server_version: prev.as_ref().and_then(|r| r.server_version.clone()),
                message,
                suggestion,
                last_exit_at: Some(chrono::Utc::now().to_rfc3339()),
                healthy: false,
            },
        );
        let _ = std::fs::remove_file(paths::runtime_file(&self.data_dir, profile_id));
    }

    /// Send SIGTERM to the verified live child and wait for exit.
    fn signal_and_wait(&self, profile_id: &str, timeout: Duration) -> bool {
        let Some(pid) = self.live_pid() else {
            return true;
        };
        let expected_path = read_runtime_record(&self.data_dir, profile_id)
            .ok()
            .flatten()
            .map(|r| r.binary_path)
            .unwrap_or_default();
        if !verify_process_identity(pid, &expected_path) {
            // Already gone or PID reused by something else; reap.
            self.try_reap(profile_id);
            return true;
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if self.try_reap(profile_id) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }

    fn try_reap(&self, profile_id: &str) -> bool {
        let mut guard = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let Some(live) = guard.as_mut() else {
            return true;
        };
        if live.profile_id != profile_id {
            *guard = None;
            return true;
        }
        if let Some(child) = live.child.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {
                    live.stop_tailer.store(true, Ordering::SeqCst);
                    *guard = None;
                    let _ = std::fs::remove_file(paths::runtime_file(&self.data_dir, profile_id));
                    return true;
                }
                Ok(None) => return false,
                Err(_) => return false,
            }
        }
        true
    }

    /// Force kill after explicit user confirmation (SIGKILL). Only operates on
    /// a PID whose identity we verified.
    pub fn force_kill(&self, profile_id: &str) -> AppResult<()> {
        let live_pid = self.live_pid();
        let record = read_runtime_record(&self.data_dir, profile_id).ok().flatten();
        let pid = live_pid.or_else(|| record.as_ref().map(|r| r.pid));
        let Some(pid) = pid else {
            return Err(AppError::new("not_running", "当前没有运行中的进程可结束"));
        };
        let expected_path = record
            .as_ref()
            .map(|r| r.binary_path.clone())
            .unwrap_or_default();
        // If there is no runtime record (live process just spawned), resolve
        // the binary path from the status.
        let expected_path = if expected_path.is_empty() {
            self.status_record(profile_id)
                .and_then(|r| r.server_version)
                .and_then(|v| self.runtime.resolve_binary(&v, self.runtime.architecture()).ok())
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default()
        } else {
            expected_path
        };
        if !verify_process_identity(pid, &expected_path) {
            self.try_reap(profile_id);
            self.clear_status_and_record(profile_id, ServiceState::Stopped, None, None);
            return Err(AppError::new(
                "pid_identity_mismatch",
                "PID 已不属于受管的 MinIO 进程，拒绝执行强制结束",
            )
            .with_suggestion("服务可能已退出；请刷新状态"));
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if live_pid.is_some() && self.try_reap(profile_id) {
                break;
            }
            if live_pid.is_none() && !process_alive(pid) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if live_pid.is_none() {
            // Recovered external process: just clean state.
            let mut guard = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if guard.as_ref().map(|l| l.pid == pid).unwrap_or(false) {
                *guard = None;
            }
        }
        self.clear_status_and_record(
            profile_id,
            ServiceState::Stopped,
            Some("已强制结束 MinIO Server 进程".into()),
            None,
        );
        Ok(())
    }

    /// Stop a recovered process from a previous app run (no live handle).
    /// Returns true when a verified recovered process was found and signalled.
    fn stop_recovered_process(
        &self,
        profile_id: &str,
        timeout: Option<Duration>,
    ) -> AppResult<bool> {
        let Some(record) = read_runtime_record(&self.data_dir, profile_id).ok().flatten() else {
            return Ok(false);
        };
        if !verify_process_identity(record.pid, &record.binary_path) {
            let _ = std::fs::remove_file(paths::runtime_file(&self.data_dir, profile_id));
            return Ok(false);
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(record.pid as libc::pid_t, libc::SIGTERM);
        }
        let deadline = Instant::now() + timeout.unwrap_or(STOP_TIMEOUT);
        while Instant::now() < deadline {
            if !verify_process_identity(record.pid, &record.binary_path) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(true)
    }

    // ------------------------------------------------------------ recovery

    /// Probe runtime records on startup and reconstruct the status of managed
    /// processes that are still alive (after an app crash/restart).
    pub fn recover_on_startup(&self) {
        let dir = paths::runtime_dir(&self.data_dir);
        let Ok(entries) = std::fs::read_dir(&dir) else {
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
            let Ok(record) = serde_json::from_str::<RuntimeRecord>(&raw) else {
                let _ = std::fs::remove_file(&path);
                continue;
            };
            if verify_process_identity(record.pid, &record.binary_path) {
                self.set_status(
                    &record.profile_id,
                    StatusRecord {
                        state: ServiceState::Running,
                        pid: Some(record.pid),
                        started_at: Some(record.started_at.clone()),
                        server_version: Some(record.server_version.clone()),
                        message: Some("已从上次运行恢复进程状态".into()),
                        suggestion: None,
                        last_exit_at: None,
                        healthy: true,
                    },
                );
            } else {
                self.set_status(
                    &record.profile_id,
                    StatusRecord {
                        state: ServiceState::Abnormal,
                        pid: None,
                        started_at: Some(record.started_at.clone()),
                        server_version: Some(record.server_version.clone()),
                        message: Some("上次运行期间进程已退出（应用未在运行时检测到）".into()),
                        suggestion: Some("请查看「运行日志」了解原因后重新启动".into()),
                        last_exit_at: None,
                        healthy: false,
                    },
                );
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    /// Called when exiting the app: stop the running server or leave it alive
    /// (keeping runtime metadata so it can be recovered).
    pub fn shutdown(&self, stop_server: bool) {
        let Some(pid) = self.live_pid() else {
            return;
        };
        if stop_server {
            if let Some(profile_id) = self.running_profile_id() {
                let _ = self.signal_and_wait(&profile_id, Duration::from_secs(5));
            }
        } else {
            let mut guard = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(live) = guard.as_mut() {
                live.stop_tailer.store(true, Ordering::SeqCst);
                // Dropping std::process::Child does NOT kill the process.
                live.child.take();
            }
            *guard = None;
            log::info!("leaving MinIO Server pid {pid} running after app exit");
        }
    }

    /// Active health probe used by the UI's manual refresh.
    pub async fn probe_health(&self, profile: &Profile) -> bool {
        if let Some(pid) = self.live_pid() {
            if !process_alive(pid) {
                return false;
            }
        } else {
            let Some(rec) = self.status_record(&profile.id) else {
                return false;
            };
            let Some(pid) = rec.pid else {
                return false;
            };
            let expected = read_runtime_record(&self.data_dir, &profile.id)
                .ok()
                .flatten()
                .map(|r| r.binary_path)
                .unwrap_or_default();
            if !verify_process_identity(pid, &expected) {
                return false;
            }
        }
        self.health_check(profile).await
    }

    /// Refresh state of a profile after an external change (manual refresh).
    pub async fn refresh_status(&self, profile: &Profile) -> ServiceStatus {
        if let Some(rec) = self.status_record(&profile.id) {
            if let Some(pid) = rec.pid {
                if matches!(rec.state, ServiceState::Running | ServiceState::Starting) {
                    let expected = read_runtime_record(&self.data_dir, &profile.id)
                        .ok()
                        .flatten()
                        .map(|r| r.binary_path)
                        .unwrap_or_default();
                    if !verify_process_identity(pid, &expected) {
                        self.set_status(
                            &profile.id,
                            StatusRecord {
                                state: ServiceState::Abnormal,
                                pid: None,
                                started_at: rec.started_at.clone(),
                                server_version: rec.server_version.clone(),
                                message: Some("受管进程已不存在".into()),
                                suggestion: Some("请查看日志后重新启动".into()),
                                last_exit_at: Some(chrono::Utc::now().to_rfc3339()),
                                healthy: false,
                            },
                        );
                    } else {
                        let healthy = self.health_check(profile).await;
                        self.set_status(
                            &profile.id,
                            StatusRecord {
                                state: if healthy {
                                    ServiceState::Running
                                } else {
                                    ServiceState::Starting
                                },
                                pid: Some(pid),
                                started_at: rec.started_at.clone(),
                                server_version: rec.server_version.clone(),
                                message: if healthy {
                                    rec.message.clone()
                                } else {
                                    Some("进程存在但健康检查未通过".into())
                                },
                                suggestion: if healthy {
                                    None
                                } else {
                                    Some("请稍候重试，或查看运行日志".into())
                                },
                                last_exit_at: rec.last_exit_at.clone(),
                                healthy,
                            },
                        );
                    }
                }
            }
        }
        self.status_for(profile)
    }

    fn diagnose_startup_failure(&self, profile: &Profile, secrets: &[String]) -> Option<String> {
        let stderr = std::fs::read_to_string(crate::logs::raw_stderr_path(
            &self.data_dir,
            &profile.id,
        ))
        .unwrap_or_default();
        let stdout = std::fs::read_to_string(crate::logs::raw_stdout_path(
            &self.data_dir,
            &profile.id,
        ))
        .unwrap_or_default();
        let combined = format!("{stdout}\n{stderr}");
        let lower = crate::logs::redact_line(&combined, secrets).to_ascii_lowercase();

        if lower.contains("address already in use") {
            Some("端口已被其他进程占用：请修改 API/Console 端口后重试".into())
        } else if lower.contains("permission denied") {
            Some("数据目录或二进制文件权限不足：请检查数据目录读写权限".into())
        } else if lower.contains("exec format") || lower.contains("cannot execute") {
            Some("Server 二进制无法在当前架构运行：请重新下载匹配架构的版本".into())
        } else if lower.contains("access denied") || lower.contains("invalid credentials") {
            Some("访问凭证或数据目录访问被拒绝：请检查 Root 用户名与密码".into())
        } else if lower.contains("no such file or directory") {
            Some("数据目录或路径不存在：请检查数据目录设置".into())
        } else if lower.contains("is not a directory") {
            Some("数据目录不是文件夹：请选择一个有效目录".into())
        } else {
            None
        }
    }
}

// ------------------------------------------------------- process identity

/// Check whether `pid` is alive at all.
pub fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    unsafe {
        if libc::kill(pid as libc::pid_t, 0) == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Return the executable path of `pid` on macOS via `proc_pidpath`.
pub fn process_path(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = vec![0u8; 4096];
        let ret = unsafe {
            libc::proc_pidpath(
                pid as libc::c_int,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len() as u32,
            )
        };
        if ret <= 0 {
            return None;
        }
        buf.truncate(ret as usize);
        Some(PathBuf::from(String::from_utf8_lossy(&buf).to_string()))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}

/// Process start time (epoch seconds) via `proc_pidinfo(PROC_PIDTBSDINFO)`.
pub fn process_start_time(pid: u32) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let ret = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDTBSDINFO,
                0,
                &mut info as *mut _ as *mut libc::c_void,
                size,
            )
        };
        if ret == size {
            Some(info.pbi_start_tvsec)
        } else {
            None
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}

/// Verify that `pid` is the MinIO binary we manage. When `expected_binary`
/// looks like an absolute path, compare exactly; otherwise require the process
/// executable to live inside a managed `servers/` directory and be named
/// `minio`. This prevents killing unrelated processes that happen to have the
/// same PID or binary name.
pub fn verify_process_identity(pid: u32, expected_binary: &str) -> bool {
    if !process_alive(pid) {
        return false;
    }
    let Some(actual_path) = process_path(pid) else {
        return false;
    };
    let file_name = actual_path
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or("");
    if file_name != "minio" {
        return false;
    }
    let actual_str = actual_path.to_string_lossy();
    if expected_binary.starts_with('/') {
        // proc_pidpath returns the canonical path (e.g. /private/var/... on
        // macOS for /var/...), so compare canonicalized paths.
        if actual_str == expected_binary {
            return true;
        }
        let canon_actual = std::fs::canonicalize(&actual_path).ok();
        let canon_expected = std::fs::canonicalize(expected_binary).ok();
        matches!((canon_actual, canon_expected), (Some(a), Some(b)) if a == b)
    } else {
        actual_str.contains("/servers/")
            || actual_str.contains("/MinIO/")
            || actual_str.contains("/MinIO Desktop/")
    }
}

// --------------------------------------------------------- runtime metadata

pub fn api_endpoint(profile: &Profile) -> String {
    format!(
        "http://{}:{}",
        display_host(&profile.api_address),
        profile.api_port
    )
}

pub fn console_url(profile: &Profile) -> String {
    format!(
        "http://{}:{}",
        display_host(&profile.console_address),
        profile.console_port
    )
}

fn display_host(addr: &str) -> String {
    if addr.contains(':') && !addr.starts_with('[') {
        format!("[{addr}]")
    } else {
        addr.to_string()
    }
}

fn summary_args(profile: &Profile) -> Vec<String> {
    let mut args = vec![
        "server".into(),
        format!(
            "{}:{}/{}:{}",
            profile.api_address,
            profile.api_port,
            profile.console_address,
            profile.console_port
        ),
    ];
    args.extend(profile.extra_args.clone());
    args
}

pub fn persist_runtime_record(data_dir: &Path, record: &RuntimeRecord) {
    let path = paths::runtime_file(data_dir, &record.profile_id);
    if let Ok(json) = serde_json::to_string_pretty(record) {
        let _ = crate::runtime::write_file_atomic(&path, json.as_bytes());
    }
}

pub fn read_runtime_record(data_dir: &Path, profile_id: &str) -> AppResult<Option<RuntimeRecord>> {
    let path = paths::runtime_file(data_dir, profile_id);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    let rec = serde_json::from_str::<RuntimeRecord>(&raw)
        .map_err(|e| AppError::new("runtime_record_corrupt", e.to_string()))?;
    Ok(Some(rec))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::NoopEventSink;
    use std::collections::BTreeMap;
    use tempfile::tempdir;

    fn test_profile(data_path: PathBuf) -> Profile {
        Profile {
            id: "p1".into(),
            name: "测试配置".into(),
            description: String::new(),
            server_version: "v-test".into(),
            data_path: data_path.to_string_lossy().to_string(),
            api_address: "127.0.0.1".into(),
            api_port: 0,
            console_address: "127.0.0.1".into(),
            console_port: 0,
            root_user: "minioadmin".into(),
            root_password_ref: "keychain:com.matoah.minio-desktop:profile:p1".into(),
            extra_args: vec![],
            env_vars: BTreeMap::new(),
            auto_start: false,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn mgr_for(dir: &Path) -> Arc<ProcessManager> {
        let runtime = Arc::new(ServerRuntimeManager::new(dir.to_path_buf()).unwrap());
        let logs = LogManager::new(dir.to_path_buf());
        Arc::new(ProcessManager::new(
            dir.to_path_buf(),
            logs,
            Arc::new(NoopEventSink),
            runtime,
        ))
    }

    #[test]
    fn process_alive_detects_self() {
        assert!(process_alive(std::process::id()));
        assert!(!process_alive(4_000_000));
    }

    #[test]
    fn process_path_returns_self_path() {
        let p = process_path(std::process::id()).unwrap();
        assert!(p.is_absolute());
        assert!(process_start_time(std::process::id()).is_some());
    }

    #[test]
    fn identity_rejects_unrelated_pid() {
        assert!(!verify_process_identity(std::process::id(), ""));
        assert!(!verify_process_identity(4_000_000, ""));
        assert!(!verify_process_identity(std::process::id(), "/some/path/minio"));
    }

    #[test]
    fn status_without_installed_server_is_not_installed() {
        let dir = tempdir().unwrap();
        let mgr = mgr_for(dir.path());
        let profile = test_profile(dir.path().join("data"));
        let status = mgr.status_for(&profile);
        assert_eq!(status.state, ServiceState::NotInstalled);
        assert_eq!(status.api_endpoint, "http://127.0.0.1:0");
        assert_eq!(status.console_url, "http://127.0.0.1:0");
    }

    #[test]
    fn preflight_fails_without_binary_or_password() {
        let dir = tempdir().unwrap();
        let mgr = mgr_for(dir.path());
        let profile = test_profile(dir.path().join("data"));
        let err = mgr.preflight(&profile, &[], false, false).unwrap_err();
        assert_eq!(err.code, "preflight_failed");
        assert!(err.suggestion.is_some());
    }

    #[tokio::test]
    async fn start_refuses_without_password() {
        let dir = tempdir().unwrap();
        let mgr = mgr_for(dir.path());
        let profile = test_profile(dir.path().join("data"));
        let err = mgr
            .start(profile, vec![], String::new(), false)
            .await
            .unwrap_err();
        assert_eq!(err.code, "preflight_failed");
    }

    #[test]
    fn stop_without_process_is_not_running() {
        let dir = tempdir().unwrap();
        let mgr = mgr_for(dir.path());
        let err = mgr.stop("p1", None).unwrap_err();
        assert_eq!(err.code, "not_running");
    }

    #[test]
    fn runtime_record_roundtrip() {
        let dir = tempdir().unwrap();
        let rec = RuntimeRecord {
            profile_id: "p1".into(),
            pid: 1234,
            process_start_unix: 100,
            server_version: "v1".into(),
            binary_path: "/x/minio".into(),
            started_at: "2026-01-01T00:00:00Z".into(),
            api_endpoint: "http://127.0.0.1:9000".into(),
            console_url: "http://127.0.0.1:9001".into(),
            args_summary: vec!["server".into()],
        };
        persist_runtime_record(dir.path(), &rec);
        let loaded = read_runtime_record(dir.path(), "p1").unwrap().unwrap();
        assert_eq!(loaded.pid, 1234);
        assert_eq!(loaded.server_version, "v1");
        assert!(read_runtime_record(dir.path(), "missing").unwrap().is_none());
    }

    #[test]
    fn recover_marks_stale_record_abnormal_and_removes_file() {
        let dir = tempdir().unwrap();
        let mgr = mgr_for(dir.path());
        let rec = RuntimeRecord {
            profile_id: "p1".into(),
            pid: 4_000_000,
            process_start_unix: 100,
            server_version: "v1".into(),
            binary_path: "/nope/minio".into(),
            started_at: "2026-01-01T00:00:00Z".into(),
            api_endpoint: String::new(),
            console_url: String::new(),
            args_summary: vec![],
        };
        persist_runtime_record(dir.path(), &rec);
        mgr.recover_on_startup();
        assert!(!paths::runtime_file(dir.path(), "p1").exists());
        let profile = test_profile(dir.path().join("data"));
        let status = mgr.status_for(&profile);
        assert_eq!(status.state, ServiceState::NotInstalled);
    }

    #[test]
    fn endpoint_formatting_handles_ipv6() {
        let mut profile = test_profile(PathBuf::from("/tmp/x"));
        profile.api_address = "::1".into();
        profile.api_port = 9000;
        assert_eq!(api_endpoint(&profile), "http://[::1]:9000");
        profile.api_address = "127.0.0.1".into();
        assert_eq!(api_endpoint(&profile), "http://127.0.0.1:9000");
    }
}
