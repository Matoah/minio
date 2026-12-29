use crate::models::{CheckItem, Profile, ValidationReport};
use crate::paths::{is_disconnected_external_volume, normalize_path};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::Path;

/// Returns true when `addr` is a wildcard / LAN-reachable listen address.
pub fn is_non_loopback_address(addr: &str) -> bool {
    match addr.parse::<IpAddr>() {
        Ok(ip) => !ip.is_loopback(),
        Err(_) => true,
    }
}

pub fn is_valid_listen_address(addr: &str) -> bool {
    addr.parse::<IpAddr>().is_ok()
}

/// Validate the user-editable fields of a profile that do not require I/O.
pub fn validate_profile_fields(profile: &Profile) -> Vec<CheckItem> {
    let mut checks = Vec::new();

    let name_ok = !profile.name.trim().is_empty() && profile.name.chars().count() <= 80;
    checks.push(CheckItem {
        id: "name".into(),
        label: "配置名称".into(),
        ok: name_ok,
        severity: if name_ok { "ok" } else { "error" }.into(),
        message: if name_ok {
            "配置名称有效".into()
        } else {
            "配置名称不能为空，且不超过 80 个字符".into()
        },
        suggestion: if name_ok {
            None
        } else {
            Some("填写一个便于识别的配置名称，例如「本地开发」".into())
        },
    });

    let user_ok = !profile.root_user.trim().is_empty();
    checks.push(CheckItem {
        id: "root_user".into(),
        label: "Root 用户名".into(),
        ok: user_ok,
        severity: if user_ok { "ok" } else { "error" }.into(),
        message: if user_ok {
            "Root 用户名已填写".into()
        } else {
            "Root 用户名不能为空".into()
        },
        suggestion: if user_ok {
            None
        } else {
            Some("填写 MinIO 管理员用户名，例如 minioadmin".into())
        },
    });

    for (id, label, addr, port, peer) in [
        (
            "api_address",
            "API 监听地址",
            profile.api_address.as_str(),
            profile.api_port,
            profile.console_port,
        ),
        (
            "console_address",
            "Console 监听地址",
            profile.console_address.as_str(),
            profile.console_port,
            profile.api_port,
        ),
    ] {
        let addr_ok = is_valid_listen_address(addr);
        let port_ok = port >= 1 && peer >= 1;
        let diff_ok = profile.api_port != profile.console_port;
        let ok = addr_ok && port_ok && diff_ok;
        let msg = if !addr_ok {
            format!("{label}「{addr}」不是合法的 IPv4/IPv6 地址")
        } else if !port_ok {
            "端口必须在 1 - 65535 之间".into()
        } else if !diff_ok {
            "API 端口与 Console 端口不能相同".into()
        } else if is_non_loopback_address(addr) {
            format!("{label} 为 {}，将对本机以外的设备开放访问", addr)
        } else {
            format!("{label} 有效（仅本机可访问）")
        };
        checks.push(CheckItem {
            id: id.into(),
            label: label.into(),
            ok,
            severity: if !ok {
                "error".into()
            } else if is_non_loopback_address(addr) {
                "warning".into()
            } else {
                "ok".into()
            },
            message: msg,
            suggestion: if !ok {
                Some("请修改为合法地址与端口，例如 127.0.0.1:9000 与 127.0.0.1:9001".into())
            } else if is_non_loopback_address(addr) {
                Some("确认局域网可信，并使用强密码；如需仅本机访问请改为 127.0.0.1".into())
            } else {
                None
            },
        });
    }

    // Extra args: passed as argv array (no shell). Reject empty / NUL values.
    let mut args_ok = true;
    let mut args_msg = "额外启动参数格式有效".to_string();
    for arg in &profile.extra_args {
        if arg.is_empty() || arg.contains('\0') {
            args_ok = false;
            args_msg = "额外启动参数不能包含空字符串或非法字符".into();
            break;
        }
    }
    checks.push(CheckItem {
        id: "extra_args".into(),
        label: "额外启动参数".into(),
        ok: args_ok,
        severity: if args_ok { "ok" } else { "error" }.into(),
        message: args_msg,
        suggestion: if args_ok {
            None
        } else {
            Some("移除空参数或控制字符后重试".into())
        },
    });

    // Env vars: only MINIO_* keys are allowed so a profile can never inject
    // LD_PRELOAD / PATH / DYLD_* into the server process.
    let mut env_ok = true;
    let mut bad_key = String::new();
    for key in profile.env_vars.keys() {
        let upper = key.to_ascii_uppercase();
        if !upper.starts_with("MINIO_") {
            env_ok = false;
            bad_key = key.clone();
            break;
        }
    }
    checks.push(CheckItem {
        id: "env_vars".into(),
        label: "环境变量".into(),
        ok: env_ok,
        severity: if env_ok { "ok" } else { "error" }.into(),
        message: if env_ok {
            if profile.env_vars.is_empty() {
                "未设置额外环境变量".into()
            } else {
                "环境变量格式有效".into()
            }
        } else {
            format!("环境变量 {bad_key} 不被允许")
        },
        suggestion: if env_ok {
            None
        } else {
            Some("仅支持 MINIO_ 开头的环境变量（例如 MINIO_BROWSER）".into())
        },
    });

    checks
}

/// Check whether a TCP port is currently free to bind on `addr`. If
/// `allow_pid_owned` is true, an already-running managed instance listening on
/// that exact socket (same profile) is treated as free (used during restart).
pub fn port_available(addr: &str, port: u16) -> Result<bool, String> {
    let ip: IpAddr = addr
        .parse()
        .map_err(|_| format!("监听地址「{addr}」无效"))?;
    let socket = SocketAddr::new(ip, port);
    match TcpListener::bind(socket) {
        Ok(listener) => {
            drop(listener);
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(format!("没有权限监听 {socket}（端口可能被系统保留）"))
        }
        Err(e) => Err(format!("无法检测 {socket}: {e}")),
    }
}

/// Suggest a free alternative port near `preferred` (scanning upward, then a
/// short fallback range). Never kills any process.
pub fn suggest_alternative_port(addr: &str, preferred: u16) -> Option<u16> {
    for delta in 1..=200u16 {
        let candidate = preferred.saturating_add(delta);
        if candidate == 0 || candidate > 65000 {
            break;
        }
        if matches!(port_available(addr, candidate), Ok(true)) {
            return Some(candidate);
        }
    }
    for candidate in 18000..18500u16 {
        if matches!(port_available(addr, candidate), Ok(true)) {
            return Some(candidate);
        }
    }
    None
}

/// Check the data directory state. `other_profile_uses_dir` triggers a conflict
/// violation (two profiles must not share a data directory).
pub fn check_data_path(
    raw_path: &str,
    other_profile_uses_dir: Option<&str>,
    auto_create_is_allowed: bool,
) -> (Vec<CheckItem>, bool) {
    let mut checks = Vec::new();
    let mut can_create = false;
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        checks.push(CheckItem {
            id: "data_path".into(),
            label: "数据目录".into(),
            ok: false,
            severity: "error".into(),
            message: "数据目录不能为空".into(),
            suggestion: Some("选择一个用于存储对象数据的本地目录".into()),
        });
        return (checks, false);
    }
    let normalized = normalize_path(trimmed);
    let normalized_str = normalized.to_string_lossy().to_string();

    if let Some(other) = other_profile_uses_dir {
        checks.push(CheckItem {
            id: "data_path_conflict".into(),
            label: "数据目录冲突".into(),
            ok: false,
            severity: "error".into(),
            message: format!("该数据目录已被配置「{other}」使用：{normalized_str}"),
            suggestion: Some("不同配置应使用不同的数据目录，请选择其他目录".into()),
        });
    }

    if is_disconnected_external_volume(&normalized) {
        checks.push(CheckItem {
            id: "data_path".into(),
            label: "数据目录".into(),
            ok: false,
            severity: "error".into(),
            message: format!(
                "外接磁盘似乎已断开：{}。不会自动创建同名目录替代原目录",
                normalized.display()
            ),
            suggestion: Some("重新连接外接磁盘，或选择其他可用的数据目录".into()),
        });
        return (checks, false);
    }

    if normalized.exists() {
        if !normalized.is_dir() {
            checks.push(CheckItem {
                id: "data_path".into(),
                label: "数据目录".into(),
                ok: false,
                severity: "error".into(),
                message: format!("路径不是目录：{}", normalized.display()),
                suggestion: Some("选择一个文件夹作为数据目录".into()),
            });
            return (checks, false);
        }
        match directory_rw_status(&normalized) {
            Ok(()) => checks.push(CheckItem {
                id: "data_path".into(),
                label: "数据目录".into(),
                ok: true,
                severity: "ok".into(),
                message: format!("数据目录存在且可读写：{}", normalized.display()),
                suggestion: None,
            }),
            Err(reason) => checks.push(CheckItem {
                id: "data_path".into(),
                label: "数据目录".into(),
                ok: false,
                severity: "error".into(),
                message: format!("数据目录不可读写：{}（{reason}）", normalized.display()),
                suggestion: Some("请检查目录权限，或选择其他可写目录".into()),
            }),
        }
    } else {
        can_create = true;
        // The directory (and possibly missing ancestors) can be created when
        // the nearest existing ancestor is writable.
        let parent_writable = nearest_existing_ancestor(&normalized)
            .map(|ancestor| directory_rw_status(&ancestor).is_ok())
            .unwrap_or(false);
        checks.push(CheckItem {
            id: "data_path".into(),
            label: "数据目录".into(),
            ok: false,
            severity: if parent_writable && auto_create_is_allowed {
                "warning".into()
            } else {
                "error".into()
            },
            message: if parent_writable {
                format!(
                    "数据目录尚不存在：{}，可在确认后创建",
                    normalized.display()
                )
            } else {
                format!(
                    "数据目录尚不存在，且上级目录不可写：{}",
                    normalized.display()
                )
            },
            suggestion: if parent_writable {
                Some("保存或启动时确认后将自动创建该目录".into())
            } else {
                Some("请选择可写位置下的目录，或先创建上级目录".into())
            },
        });
    }
    (checks, can_create)
}

/// Probe read+write permission by creating and removing a temp file.
pub fn directory_rw_status(dir: &Path) -> Result<(), String> {
    let probe = dir.join(format!(".minio-desktop-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            // Also attempt a read of the directory itself.
            if std::fs::read_dir(dir).is_err() {
                return Err("无法读取目录内容".into());
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Err("没有写入权限".into()),
        Err(e) if e.raw_os_error() == Some(libc::EROFS) => Err("文件系统为只读".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Walk up from `path` until an existing directory is found (used to decide
/// whether a missing data directory can be created after user confirmation).
pub fn nearest_existing_ancestor(path: &Path) -> Option<std::path::PathBuf> {
    let mut current = path.parent();
    while let Some(p) = current {
        if p.is_dir() {
            return Some(p.to_path_buf());
        }
        current = p.parent();
    }
    None
}

/// True when `dir` contains a MinIO data directory written by the commercial
/// AIStor build (`.minio.sys/format.bin` + `.minio.sys/api-version`), which
/// the community AGPL build cannot read (it expects `format.json`).
/// An empty / unrelated directory is NOT flagged.
pub fn is_legacy_aistor_data_dir(dir: &Path) -> bool {
    let sys = dir.join(".minio.sys");
    sys.is_dir()
        && sys.join("format.bin").is_file()
        && !sys.join("format.json").is_file()
}

/// Build a `ValidationReport` from a list of checks.
pub fn report_from_checks(checks: Vec<CheckItem>, can_create_data_dir: bool) -> ValidationReport {
    // Warnings (e.g. a data dir that can be created after confirmation, or a
    // listen address that exposes the service to the LAN) do not block saving.
    let ok = !checks.iter().any(|c| c.severity == "error");
    ValidationReport {
        ok,
        checks,
        can_create_data_dir,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tempfile::tempdir;

    fn base_profile(data_path: String) -> Profile {
        Profile {
            id: "p1".into(),
            name: "本地开发".into(),
            description: String::new(),
            server_version: "RELEASE.2025-09-07T16-13-09Z".into(),
            data_path,
            api_address: "127.0.0.1".into(),
            api_port: 9000,
            console_address: "127.0.0.1".into(),
            console_port: 9001,
            root_user: "minioadmin".into(),
            root_password_ref: "keychain:com.matoah.minio-desktop:profile:p1".into(),
            extra_args: vec![],
            env_vars: BTreeMap::new(),
            auto_start: false,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn valid_fields_pass() {
        let checks = validate_profile_fields(&base_profile("/tmp/x".into()));
        assert!(checks.iter().all(|c| c.ok), "{checks:?}");
    }

    #[test]
    fn rejects_empty_name_user_and_bad_address() {
        let mut p = base_profile("/tmp/x".into());
        p.name = "  ".into();
        p.root_user = "".into();
        p.api_address = "not-an-ip".into();
        let checks = validate_profile_fields(&p);
        let failed: Vec<_> = checks.iter().filter(|c| !c.ok).map(|c| c.id.as_str()).collect();
        assert!(failed.contains(&"name"));
        assert!(failed.contains(&"root_user"));
        assert!(failed.contains(&"api_address"));
    }

    #[test]
    fn rejects_same_api_console_port() {
        let mut p = base_profile("/tmp/x".into());
        p.api_port = 9000;
        p.console_port = 9000;
        let checks = validate_profile_fields(&p);
        assert!(checks.iter().any(|c| c.id == "api_address" && !c.ok));
        assert!(checks.iter().any(|c| c.id == "console_address" && !c.ok));
    }

    #[test]
    fn non_loopback_address_warns() {
        let mut p = base_profile("/tmp/x".into());
        p.api_address = "0.0.0.0".into();
        let checks = validate_profile_fields(&p);
        let api = checks.iter().find(|c| c.id == "api_address").unwrap();
        assert!(api.ok);
        assert_eq!(api.severity, "warning");
    }

    #[test]
    fn env_vars_must_be_minio_prefixed() {
        let mut p = base_profile("/tmp/x".into());
        p.env_vars.insert("PATH".into(), "/evil".into());
        let checks = validate_profile_fields(&p);
        assert!(checks.iter().any(|c| c.id == "env_vars" && !c.ok));
        p.env_vars.clear();
        p.env_vars.insert("MINIO_BROWSER".into(), "off".into());
        let checks = validate_profile_fields(&p);
        assert!(checks.iter().any(|c| c.id == "env_vars" && c.ok));
    }

    #[test]
    fn extra_args_reject_empty_string() {
        let mut p = base_profile("/tmp/x".into());
        p.extra_args = vec!["--quiet".into(), "".into()];
        let checks = validate_profile_fields(&p);
        assert!(checks.iter().any(|c| c.id == "extra_args" && !c.ok));
    }

    #[test]
    fn existing_writable_dir_is_ok() {
        let dir = tempdir().unwrap();
        let (checks, can_create) = check_data_path(
            dir.path().to_str().unwrap(),
            None,
            true,
        );
        assert!(!can_create);
        assert!(checks.iter().all(|c| c.ok), "{checks:?}");
    }

    #[test]
    fn missing_dir_offers_creation() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("data");
        let (checks, can_create) = check_data_path(missing.to_str().unwrap(), None, true);
        assert!(can_create);
        let c = checks.iter().find(|c| c.id == "data_path").unwrap();
        assert_eq!(c.severity, "warning");
        assert!(c.suggestion.is_some());
        // Warnings do not block saving
        let report = report_from_checks(checks, true);
        assert!(report.ok);
        assert!(report.can_create_data_dir);
    }

    #[test]
    fn missing_nested_dir_is_creatable_when_ancestor_writable() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("a").join("b").join("data");
        let (checks, can_create) = check_data_path(missing.to_str().unwrap(), None, true);
        assert!(can_create);
        let c = checks.iter().find(|c| c.id == "data_path").unwrap();
        assert_eq!(c.severity, "warning");
        assert!(c.message.contains("尚不存在"));
        assert_eq!(nearest_existing_ancestor(&missing), Some(dir.path().to_path_buf()));
    }

    #[test]
    fn conflict_with_other_profile_reported() {
        let dir = tempdir().unwrap();
        let (checks, _) = check_data_path(dir.path().to_str().unwrap(), Some("另一个配置"), true);
        let conflict = checks.iter().find(|c| c.id == "data_path_conflict").unwrap();
        assert!(!conflict.ok);
        assert!(conflict.message.contains("另一个配置"));
    }

    #[test]
    fn disconnected_volume_is_rejected() {
        let (checks, can_create) = check_data_path("/Volumes/__missing_disk__/data", None, true);
        assert!(!can_create);
        let c = checks.iter().find(|c| c.id == "data_path").unwrap();
        assert!(!c.ok);
        assert!(c.message.contains("外接磁盘"));
    }

    #[test]
    fn file_instead_of_dir_rejected() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("a-file");
        std::fs::write(&file, "x").unwrap();
        let (checks, _) = check_data_path(file.to_str().unwrap(), None, true);
        assert!(checks.iter().any(|c| c.id == "data_path" && !c.ok));
    }

    #[test]
    fn port_availability_detects_occupied_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_eq!(port_available("127.0.0.1", port), Ok(false));
        drop(listener);
        assert_eq!(port_available("127.0.0.1", port), Ok(true));
    }

    #[test]
    fn suggests_free_alternative_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let suggested = suggest_alternative_port("127.0.0.1", port).unwrap();
        assert_ne!(suggested, port);
        assert_eq!(port_available("127.0.0.1", suggested), Ok(true));
    }

    #[test]
    fn invalid_address_is_error() {
        assert!(port_available("nope", 9000).is_err());
    }

    #[test]
    fn detects_legacy_aistor_data_dir() {
        let dir = tempdir().unwrap();
        assert!(!is_legacy_aistor_data_dir(dir.path()));

        // AIStor layout: format.bin + api-version, no format.json
        let sys = dir.path().join(".minio.sys");
        std::fs::create_dir_all(&sys).unwrap();
        std::fs::write(sys.join("format.bin"), b"x").unwrap();
        std::fs::write(sys.join("api-version"), b"{}").unwrap();
        assert!(is_legacy_aistor_data_dir(dir.path()));

        // Community layout: format.json
        std::fs::write(sys.join("format.json"), b"{}").unwrap();
        assert!(!is_legacy_aistor_data_dir(dir.path()));
    }
}
