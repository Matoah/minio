use crate::errors::{AppError, AppResult};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Keychain service identifier used for all MinIO Desktop secrets.
pub const KEYCHAIN_SERVICE: &str = "com.matoah.minio-desktop";
pub const REF_PREFIX: &str = "keychain:com.matoah.minio-desktop:profile:";
const TEST_KEYCHAIN_ENV: &str = "MINIO_DESKTOP_TEST_KEYCHAIN_FILE";

/// Build the opaque credential reference stored in SQLite (`root_password_ref`).
pub fn password_ref_for(profile_id: &str) -> String {
    format!("{REF_PREFIX}{profile_id}")
}

/// Credential store with two backends:
/// - macOS Keychain (production default) via `security-framework`.
/// - A 0600 JSON file selected by `MINIO_DESKTOP_TEST_KEYCHAIN_FILE`, used by
///   unit/integration tests and Playwright so automated runs never trigger
///   Keychain authorization dialogs.
#[derive(Debug, Clone)]
pub struct CredentialStore {
    test_file: Option<PathBuf>,
}

impl CredentialStore {
    pub fn new() -> Self {
        let test_file = std::env::var(TEST_KEYCHAIN_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from);
        Self { test_file }
    }

    pub fn from_test_file(path: PathBuf) -> Self {
        Self {
            test_file: Some(path),
        }
    }

    fn account_for(reference: &str) -> AppResult<&str> {
        reference
            .strip_prefix(REF_PREFIX)
            .ok_or_else(|| AppError::new("invalid_credential_ref", "凭证引用格式无效"))
    }

    pub fn set_password(&self, reference: &str, password: &str) -> AppResult<()> {
        if password.is_empty() {
            return Err(AppError::new("empty_password", "密码不能为空"));
        }
        let account = Self::account_for(reference)?;
        if let Some(file) = &self.test_file {
            let mut map = read_test_file(file)?;
            map.insert(account.to_string(), password.to_string());
            write_test_file(file, &map)?;
            return Ok(());
        }
        security_framework::passwords::set_generic_password(
            KEYCHAIN_SERVICE,
            account,
            password.as_bytes(),
        )
        .map_err(|e| {
            AppError::new("keychain_error", format!("写入 Keychain 失败: {e}"))
                .with_suggestion("请确认已允许应用访问钥匙串，或检查钥匙串是否已锁定")
        })
    }

    pub fn get_password(&self, reference: &str) -> AppResult<Option<String>> {
        let account = Self::account_for(reference)?;
        if let Some(file) = &self.test_file {
            let map = read_test_file(file)?;
            return Ok(map.get(account).cloned());
        }
        match security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, account) {
            Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| {
                AppError::new("keychain_error", "Keychain 中的凭证不是有效的 UTF-8 字符串")
            }),
            Err(err) if err.code() == security_framework_sys::base::errSecItemNotFound => {
                Ok(None)
            }
            Err(err) => Err(AppError::new(
                "keychain_error",
                format!("读取 Keychain 失败: {err}"),
            )
            .with_suggestion("请确认应用有权访问钥匙串")),
        }
    }

    pub fn delete_password(&self, reference: &str) -> AppResult<()> {
        let account = Self::account_for(reference)?;
        if let Some(file) = &self.test_file {
            let mut map = read_test_file(file)?;
            if map.remove(account).is_some() {
                write_test_file(file, &map)?;
            }
            return Ok(());
        }
        match security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, account) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == security_framework_sys::base::errSecItemNotFound => Ok(()),
            Err(err) => Err(AppError::new(
                "keychain_error",
                format!("删除 Keychain 条目失败: {err}"),
            )),
        }
    }

    pub fn has_password(&self, reference: &str) -> bool {
        matches!(self.get_password(reference), Ok(Some(_)))
    }

    /// Backend label for the UI ("macos-keychain" or "test-file").
    pub fn backend_name(&self) -> &'static str {
        if self.test_file.is_some() {
            "test-file"
        } else {
            "macos-keychain"
        }
    }
}

impl Default for CredentialStore {
    fn default() -> Self {
        Self::new()
    }
}

fn read_test_file(path: &Path) -> AppResult<BTreeMap<String, String>> {
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let raw = std::fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| AppError::new("credential_store_corrupt", format!("凭证测试文件损坏: {e}")))?;
    let obj = parsed
        .as_object()
        .ok_or_else(|| AppError::new("credential_store_corrupt", "凭证测试文件格式无效"))?;
    let mut map = BTreeMap::new();
    for (k, v) in obj {
        if let Some(s) = v.as_str() {
            map.insert(k.clone(), s.to_string());
        }
    }
    Ok(map)
}

fn write_test_file(path: &Path, map: &BTreeMap<String, String>) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let content = serde_json::to_string(&json!(*map))?;
    std::fs::write(&tmp, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn password_ref_roundtrip() {
        let r = password_ref_for("abc-123");
        assert!(r.starts_with("keychain:"));
        assert!(r.contains(KEYCHAIN_SERVICE));
        assert_eq!(CredentialStore::account_for(&r).unwrap(), "abc-123");
        assert!(CredentialStore::account_for("bogus").is_err());
    }

    #[test]
    fn test_file_backend_crud() {
        let dir = tempdir().unwrap();
        let store = CredentialStore::from_test_file(dir.path().join("creds.json"));
        let reference = password_ref_for("p1");
        assert_eq!(store.get_password(&reference).unwrap(), None);
        store.set_password(&reference, "s3cret-pass").unwrap();
        assert_eq!(
            store.get_password(&reference).unwrap(),
            Some("s3cret-pass".into())
        );
        assert!(store.has_password(&reference));
        store.set_password(&reference, "new-pass").unwrap();
        assert_eq!(store.get_password(&reference).unwrap(), Some("new-pass".into()));
        store.delete_password(&reference).unwrap();
        assert!(!store.has_password(&reference));
        // deleting again is a no-op
        store.delete_password(&reference).unwrap();
    }

    #[test]
    fn rejects_empty_password() {
        let dir = tempdir().unwrap();
        let store = CredentialStore::from_test_file(dir.path().join("creds.json"));
        assert!(store.set_password(&password_ref_for("x"), "").is_err());
    }

    #[test]
    fn test_file_is_owner_only() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("creds.json");
        let store = CredentialStore::from_test_file(path.clone());
        store.set_password(&password_ref_for("x"), "pw").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
