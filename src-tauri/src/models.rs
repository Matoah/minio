use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A saved MinIO Server launch profile (one row in `profiles`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub server_version: String,
    pub data_path: String,
    pub api_address: String,
    pub api_port: u16,
    pub console_address: String,
    pub console_port: u16,
    pub root_user: String,
    pub root_password_ref: String,
    pub extra_args: Vec<String>,
    pub env_vars: BTreeMap<String, String>,
    pub auto_start: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Payload used to create or update a profile from the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub server_version: String,
    pub data_path: String,
    pub api_address: String,
    pub api_port: u16,
    pub console_address: String,
    pub console_port: u16,
    pub root_user: String,
    /// Only present when the user entered/changed the password. Never persisted
    /// to SQLite; written straight into macOS Keychain.
    #[serde(default)]
    pub root_password: Option<String>,
    #[serde(default)]
    pub extra_args: Vec<String>,
    #[serde(default)]
    pub env_vars: BTreeMap<String, String>,
    #[serde(default)]
    pub auto_start: bool,
}

/// Server version installed under the managed runtime directory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledServer {
    pub id: String,
    pub version: String,
    pub architecture: String,
    pub binary_path: String,
    pub source: String,
    pub checksum: String,
    pub verified: bool,
    pub installed_at: String,
}

/// Entry in the built-in server version manifest (`resources/versions.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestVersion {
    pub version: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub urls: BTreeMap<String, String>,
    #[serde(default)]
    pub checksum_urls: BTreeMap<String, String>,
    #[serde(default)]
    pub pinned_sha256: BTreeMap<String, String>,
    #[serde(default)]
    pub verified: bool,
    /// Retired entries are kept only so the app can recognise old installs and
    /// guide the user to a working version; they are not downloadable.
    #[serde(default)]
    pub retired: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionManifest {
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub source_name: String,
    #[serde(default)]
    pub license_note: String,
    pub versions: Vec<ManifestVersion>,
}

/// Aggregated view of a catalog version for the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub version: String,
    pub label: String,
    pub source: String,
    pub license: String,
    pub notes: String,
    pub verified: bool,
    pub installed: bool,
    pub architecture: String,
    pub download_size_approx_bytes: Option<u64>,
    pub supported: bool,
    pub binary_url: Option<String>,
    pub sha256: Option<String>,
    /// True for versions that are no longer usable (e.g. AIStor builds that
    /// require a paid license). The UI shows an upgrade hint instead of a
    /// download button.
    pub retired: bool,
}

/// Runtime state of the managed MinIO Server process.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ServiceState {
    NotInstalled,
    Stopped,
    Starting,
    Running,
    Stopping,
    Abnormal,
    ConfigError,
}

/// Detailed service view sent to the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub profile_id: String,
    pub state: ServiceState,
    pub pid: Option<u32>,
    pub started_at: Option<String>,
    pub message: Option<String>,
    pub suggestion: Option<String>,
    pub server_version: Option<String>,
    pub api_endpoint: String,
    pub console_url: String,
    pub healthy: bool,
    /// True when another profile is currently the active running instance.
    pub other_running_profile_id: Option<String>,
    pub last_exit_at: Option<String>,
}

/// Result for one pre-flight / diagnostic check item.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckItem {
    pub id: String,
    pub label: String,
    pub ok: bool,
    pub severity: String,
    pub message: String,
    pub suggestion: Option<String>,
}

/// Full validation result for a profile (used before saving and before start).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationReport {
    pub ok: bool,
    pub checks: Vec<CheckItem>,
    /// Set when the data directory does not exist yet and the user can confirm creation.
    pub can_create_data_dir: bool,
}

/// Progress event for a server download / install.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub version: String,
    pub architecture: String,
    pub phase: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<f64>,
    pub message: String,
}

/// Log entry returned to the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub seq: u64,
    pub timestamp: String,
    pub stream: String,
    pub level: String,
    pub line: String,
}

/// A single launch template offered by the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub api_address: String,
    pub api_port: u16,
    pub console_address: String,
    pub console_port: u16,
    pub warning: Option<String>,
}

pub fn profile_templates() -> Vec<ProfileTemplate> {
    vec![
        ProfileTemplate {
            id: "local-dev".into(),
            name: "本地开发".into(),
            description: "个人开发，默认端口，仅本机访问".into(),
            api_address: "127.0.0.1".into(),
            api_port: 9000,
            console_address: "127.0.0.1".into(),
            console_port: 9001,
            warning: None,
        },
        ProfileTemplate {
            id: "local-test".into(),
            name: "本地测试".into(),
            description: "测试环境，独立端口，仅本机访问".into(),
            api_address: "127.0.0.1".into(),
            api_port: 9100,
            console_address: "127.0.0.1".into(),
            console_port: 9101,
            warning: None,
        },
        ProfileTemplate {
            id: "lan-share".into(),
            name: "局域网共享".into(),
            description: "监听所有网卡，局域网内其他设备可访问".into(),
            api_address: "0.0.0.0".into(),
            api_port: 9000,
            console_address: "0.0.0.0".into(),
            console_port: 9001,
            warning: Some("将监听 0.0.0.0，局域网内其他设备可访问该服务，请确保使用强密码。".into()),
        },
    ]
}
