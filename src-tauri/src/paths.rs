use crate::errors::{AppError, AppResult};
use std::path::{Component, Path, PathBuf};

const DATA_DIR_ENV: &str = "MINIO_DESKTOP_DATA_DIR";
const BUNDLED_BIN_ENV: &str = "MINIO_DESKTOP_BUNDLED_BIN_DIR";

const APP_DIR_NAME: &str = "MinIO";
const LEGACY_APP_DIR_NAME: &str = "MinIO Desktop";

/// Root application data directory:
///   ~/Library/Application Support/MinIO
/// Can be overridden with `MINIO_DESKTOP_DATA_DIR` for tests / CI.
///
/// Users upgrading from the previous "MinIO Desktop" build keep their data:
/// the legacy directory is moved to the new name the first time it is found
/// (and if the move fails, the legacy directory keeps being used).
pub fn app_data_dir() -> AppResult<PathBuf> {
    if let Ok(override_dir) = std::env::var(DATA_DIR_ENV) {
        if !override_dir.trim().is_empty() {
            return Ok(PathBuf::from(override_dir));
        }
    }
    let base = dirs::data_dir()
        .ok_or_else(|| AppError::new("no_data_dir", "无法确定应用数据目录"))?;
    Ok(resolve_app_data_dir(&base))
}

/// Rewrite an absolute path persisted before the app rename. Stored paths
/// that point inside the legacy `MinIO Desktop` data directory are mapped to
/// the equivalent location under `data_dir` (which is the new `MinIO` dir).
/// Returns `None` when no rewrite is needed.
pub fn remap_legacy_path(stored: &str, data_dir: &Path) -> Option<String> {
    if data_dir.file_name()?.to_str()? != APP_DIR_NAME {
        return None;
    }
    let legacy_root = data_dir.parent()?.join(LEGACY_APP_DIR_NAME);
    let legacy_prefix = legacy_root.to_string_lossy();
    let rest = stored.strip_prefix(legacy_prefix.as_ref())?;
    if !rest.starts_with('/') {
        return None;
    }
    Some(format!("{}{}", data_dir.to_string_lossy(), rest))
}

fn resolve_app_data_dir(base: &Path) -> PathBuf {
    let target = base.join(APP_DIR_NAME);
    if target.exists() {
        return target;
    }
    let legacy = base.join(LEGACY_APP_DIR_NAME);
    if legacy.is_dir() {
        if std::fs::rename(&legacy, &target).is_ok() {
            return target;
        }
        return legacy;
    }
    target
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
    fn migrates_legacy_data_dir_to_new_name() {
        let base = tempfile::tempdir().unwrap();
        let legacy = base.path().join(LEGACY_APP_DIR_NAME);
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("app.db"), b"legacy").unwrap();

        let resolved = resolve_app_data_dir(base.path());
        assert_eq!(resolved, base.path().join(APP_DIR_NAME));
        assert!(resolved.join("app.db").is_file());
        assert!(!legacy.exists());
    }

    #[test]
    fn keeps_existing_new_data_dir() {
        let base = tempfile::tempdir().unwrap();
        let target = base.path().join(APP_DIR_NAME);
        let legacy = base.path().join(LEGACY_APP_DIR_NAME);
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&legacy).unwrap();

        assert_eq!(resolve_app_data_dir(base.path()), target);
        assert!(legacy.exists());
    }

    #[test]
    fn defaults_to_new_data_dir_when_none_exists() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve_app_data_dir(base.path()),
            base.path().join(APP_DIR_NAME)
        );
    }

    #[test]
    fn remaps_paths_from_legacy_data_dir() {
        let new_dir = Path::new("/Users/x/Library/Application Support/MinIO");
        let stored =
            "/Users/x/Library/Application Support/MinIO Desktop/servers/v1-arm64/minio";
        assert_eq!(
            remap_legacy_path(stored, new_dir).as_deref(),
            Some(
                "/Users/x/Library/Application Support/MinIO/servers/v1-arm64/minio"
            )
        );
        // Already-new paths and unrelated paths are left untouched.
        assert_eq!(
            remap_legacy_path(
                "/Users/x/Library/Application Support/MinIO/servers/v1-arm64/minio",
                new_dir
            ),
            None
        );
        assert_eq!(remap_legacy_path("/tmp/other/minio", new_dir), None);
        // Custom overridden data dirs are never rewritten.
        assert_eq!(
            remap_legacy_path(stored, Path::new("/tmp/test-data")),
            None
        );
    }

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
