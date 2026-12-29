use crate::errors::{AppError, AppResult};
use std::path::{Component, Path, PathBuf};

const DATA_DIR_ENV: &str = "MINIO_DESKTOP_DATA_DIR";
const BUNDLED_BIN_ENV: &str = "MINIO_DESKTOP_BUNDLED_BIN_DIR";

/// Root application data directory:
///   ~/Library/Application Support/MinIO Desktop
/// Can be overridden with `MINIO_DESKTOP_DATA_DIR` for tests / CI.
pub fn app_data_dir() -> AppResult<PathBuf> {
    if let Ok(override_dir) = std::env::var(DATA_DIR_ENV) {
        if !override_dir.trim().is_empty() {
            return Ok(PathBuf::from(override_dir));
        }
    }
    let base = dirs::data_dir()
        .ok_or_else(|| AppError::new("no_data_dir", "无法确定应用数据目录"))?;
    Ok(base.join("MinIO Desktop"))
}

pub fn servers_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("servers")
}

pub fn server_install_dir(data_dir: &Path, version: &str, arch: &str) -> PathBuf {
    servers_dir(data_dir).join(format!("{version}-{arch}"))
}

pub fn logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

pub fn logs_dir_for(data_dir: &Path, profile_id: &str) -> PathBuf {
    logs_dir(data_dir).join(profile_id)
}

pub fn runtime_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("runtime")
}

pub fn runtime_file(data_dir: &Path, profile_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{profile_id}.json"))
}

pub fn backups_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("backups")
}

pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("app.db")
}

/// Optional bundled binary directory (the "随安装包预置" delivery strategy).
/// Tests (and builds that ship a binary) can point this at a directory that
/// contains `<version>-<arch>/minio`. The runtime manager treats it exactly
/// like a downloaded install after re-verifying checksum + architecture.
pub fn bundled_bin_dir() -> Option<PathBuf> {
    std::env::var(BUNDLED_BIN_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
}

pub fn ensure_dirs(data_dir: &Path) -> AppResult<()> {
    for dir in [
        data_dir.to_path_buf(),
        servers_dir(data_dir),
        logs_dir(data_dir),
        runtime_dir(data_dir),
        backups_dir(data_dir),
    ] {
        std::fs::create_dir_all(&dir).map_err(|e| {
            AppError::new(
                "data_dir_create_failed",
                format!("无法创建应用目录 {}: {e}", dir.display()),
            )
            .with_suggestion("请检查磁盘空间与目录权限")
        })?;
    }
    Ok(())
}

/// Expand `~`, make absolute (relative to home) and lexically normalize
/// `.` / `..` components without touching the filesystem. This preserves a
/// missing external volume path instead of resolving it to something else.
pub fn normalize_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let expanded: PathBuf = if trimmed == "~" {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("/"))
            .join(rest)
    } else {
        PathBuf::from(trimmed)
    };

    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(expanded)
    };

    let mut out = PathBuf::new();
    for comp in absolute.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("/");
    }
    out
}

/// Returns true for paths like `/Volumes/MyDisk/...` whose mount point
/// `/Volumes/MyDisk` no longer exists (external disk disconnected).
pub fn is_disconnected_external_volume(path: &Path) -> bool {
    let mut components = path.components();
    let first = components.next();
    let second = components.next();
    if let (Some(Component::RootDir), Some(Component::Normal(vol))) = (first, second) {
        if vol.to_string_lossy() == "Volumes" {
            if let Some(Component::Normal(mount)) = components.next() {
                let mount_path = Path::new("/Volumes").join(mount);
                return !mount_path.exists();
            }
        }
    }
    false
}

/// Simple display abbreviation for a data path (used in profile list).
pub fn abbreviate_path(path: &str, max_len: usize) -> String {
    if path.chars().count() <= max_len {
        return path.to_string();
    }
    let home = dirs::home_dir()
        .map(|h| h.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut display = path.to_string();
    if !home.is_empty() && path.starts_with(&home) {
        display = format!("~{}", &path[home.len()..]);
    }
    let chars: Vec<char> = display.chars().collect();
    if chars.len() <= max_len {
        return display;
    }
    let keep_head = max_len.saturating_sub(4) / 2;
    let keep_tail = max_len.saturating_sub(4) - keep_head;
    let head: String = chars[..keep_head].iter().collect();
    let tail: String = chars[chars.len() - keep_tail..].iter().collect();
    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_dot_segments() {
        assert_eq!(normalize_path("/a/b/../c/./d"), PathBuf::from("/a/c/d"));
    }

    #[test]
    fn expands_tilde() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(normalize_path("~/minio-data"), home.join("minio-data"));
    }

    #[test]
    fn relative_becomes_absolute() {
        let p = normalize_path("some/relative/dir");
        assert!(p.is_absolute());
        assert!(p.ends_with("some/relative/dir"));
    }

    #[test]
    fn abbreviates_long_paths() {
        let long = "/Users/someone/Library/Application Support/very/deep/path/to/minio/data";
        let abbr = abbreviate_path(long, 20);
        assert!(abbr.chars().count() <= 20);
        assert!(abbr.contains('…'));
    }

    #[test]
    fn detects_disconnected_volume() {
        assert!(is_disconnected_external_volume(Path::new(
            "/Volumes/__definitely_missing_disk__/data"
        )));
        assert!(!is_disconnected_external_volume(Path::new("/Users/x/data")));
    }
}
