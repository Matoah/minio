use crate::errors::{AppError, AppResult};
use crate::models::{InstalledServer, Profile};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

const SCHEMA_VERSION: i64 = 1;

/// SQLite metadata store. All profile / server-version / settings data lives
/// here; passwords never do (`root_password_ref` points into Keychain).
pub struct Database {
    conn: Mutex<Connection>,
    /// Live DB path + backup destination for post-write snapshots (None for in-memory).
    backup: Option<(std::path::PathBuf, std::path::PathBuf)>,
}

impl Database {
    /// Open (or create) the database at `path`, applying migrations. If the
    /// existing file is corrupt, it is preserved for diagnostics and the latest
    /// backup is restored when available.
    pub fn open(path: &Path, backups_dir: &Path) -> AppResult<Self> {
        let backup_path = backups_dir.join("app.db.bak");
        std::fs::create_dir_all(backups_dir).ok();

        if path.exists() {
            match Self::try_open_and_integrity(path) {
                Ok(conn) => {
                    let db = Self::from_conn(conn)?.with_backup(path, &backup_path);
                    db.back_up();
                    return Ok(db);
                }
                Err(first_err) => {
                    // Preserve the damaged file for diagnosis, never overwrite it.
                    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
                    let corrupt_path = backups_dir.join(format!("app.db.corrupt-{stamp}"));
                    if std::fs::rename(path, &corrupt_path).is_ok()
                        && backup_path.exists()
                        && std::fs::copy(&backup_path, path).is_ok()
                    {
                        if let Ok(conn) = Self::try_open_and_integrity(path) {
                            if let Ok(db) = Self::from_conn(conn) {
                                let db = db.with_backup(path, &backup_path);
                                log::warn!(
                                    "database was corrupt ({first_err}); restored from backup. Damaged copy kept at {}",
                                    corrupt_path.display()
                                );
                                return Ok(db);
                            }
                        }
                    }
                    // Could not restore: start with a fresh database, keeping the
                    // damaged copy safely under backups/.
                    let conn = Connection::open(path).map_err(|e| {
                        AppError::new(
                            "db_open_failed",
                            format!("无法打开数据库 {}: {e}", path.display()),
                        )
                    })?;
                    let db = Self::from_conn(conn)?.with_backup(path, &backup_path);
                    db.back_up();
                    return Ok(db);
                }
            }
        }

        let conn = Connection::open(path).map_err(|e| {
            AppError::new(
                "db_open_failed",
                format!("无法创建数据库 {}: {e}", path.display()),
            )
            .with_suggestion("请检查应用数据目录的写入权限")
        })?;
        let db = Self::from_conn(conn)?.with_backup(path, &backup_path);
        db.back_up();
        Ok(db)
    }

    /// Snapshot the database (with WAL checkpointed) to the backup file.
    fn back_up(&self) {
        let Some((db_path, backup_path)) = &self.backup else {
            return;
        };
        let Ok(conn) = self.conn.lock() else { return };
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        back_up_database(db_path, backup_path);
    }

    #[cfg(test)]
    pub fn open_in_memory() -> AppResult<Self> {
        let conn = Connection::open_in_memory()?;
        Self::from_conn(conn)
    }

    fn try_open_and_integrity(path: &Path) -> AppResult<Connection> {
        let conn = Connection::open(path)?;
        let status: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .map_err(|e| AppError::new("db_corrupt", e.to_string()))?;
        if status.to_lowercase() != "ok" {
            return Err(AppError::new(
                "db_corrupt",
                format!("数据库完整性检查失败: {status}"),
            ));
        }
        Ok(conn)
    }

    fn from_conn(conn: Connection) -> AppResult<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;

        let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if current > SCHEMA_VERSION {
            return Err(AppError::new(
                "db_schema_too_new",
                format!(
                    "数据库版本 {current} 高于当前应用支持的版本 {SCHEMA_VERSION}，请升级应用"
                ),
            ));
        }
        if current < 1 {
            conn.execute_batch(
                r#"
                BEGIN;
                CREATE TABLE IF NOT EXISTS profiles (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    description TEXT NOT NULL DEFAULT '',
                    server_version TEXT NOT NULL,
                    data_path TEXT NOT NULL,
                    api_address TEXT NOT NULL DEFAULT '127.0.0.1',
                    api_port INTEGER NOT NULL DEFAULT 9000,
                    console_address TEXT NOT NULL DEFAULT '127.0.0.1',
                    console_port INTEGER NOT NULL DEFAULT 9001,
                    root_user TEXT NOT NULL,
                    root_password_ref TEXT NOT NULL,
                    extra_args_json TEXT NOT NULL DEFAULT '[]',
                    env_vars_json TEXT NOT NULL DEFAULT '{}',
                    auto_start INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE UNIQUE INDEX IF NOT EXISTS idx_profiles_name_unique
                    ON profiles(name COLLATE NOCASE);
                CREATE INDEX IF NOT EXISTS idx_profiles_updated_at ON profiles(updated_at);

                CREATE TABLE IF NOT EXISTS server_versions (
                    id TEXT PRIMARY KEY,
                    version TEXT NOT NULL,
                    architecture TEXT NOT NULL,
                    binary_path TEXT NOT NULL,
                    source TEXT NOT NULL DEFAULT '',
                    checksum TEXT NOT NULL DEFAULT '',
                    verified INTEGER NOT NULL DEFAULT 0,
                    installed_at TEXT NOT NULL,
                    UNIQUE(version, architecture)
                );
                CREATE INDEX IF NOT EXISTS idx_server_versions_version
                    ON server_versions(version);

                CREATE TABLE IF NOT EXISTS settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );
                PRAGMA user_version = 1;
                COMMIT;
                "#,
            )?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
            backup: None,
        })
    }

    fn with_backup(mut self, db_path: &Path, backup_path: &Path) -> Self {
        self.backup = Some((db_path.to_path_buf(), backup_path.to_path_buf()));
        self
    }

    fn lock(&self) -> AppResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| AppError::internal("数据库连接锁已损坏"))
    }

    // ---------------------------------------------------------------- profiles

    pub fn list_profiles(&self) -> AppResult<Vec<Profile>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, description, server_version, data_path, api_address, api_port,
                    console_address, console_port, root_user, root_password_ref,
                    extra_args_json, env_vars_json, auto_start, created_at, updated_at
             FROM profiles ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], map_profile_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_profile(&self, id: &str) -> AppResult<Option<Profile>> {
        let conn = self.lock()?;
        let p = conn
            .query_row(
                "SELECT id, name, description, server_version, data_path, api_address, api_port,
                        console_address, console_port, root_user, root_password_ref,
                        extra_args_json, env_vars_json, auto_start, created_at, updated_at
                 FROM profiles WHERE id = ?1",
                params![id],
                map_profile_row,
            )
            .optional()?;
        Ok(p)
    }

    pub fn find_profile_by_name(&self, name: &str, exclude_id: Option<&str>) -> AppResult<Option<Profile>> {
        let conn = self.lock()?;
        let p = conn
            .query_row(
                "SELECT id, name, description, server_version, data_path, api_address, api_port,
                        console_address, console_port, root_user, root_password_ref,
                        extra_args_json, env_vars_json, auto_start, created_at, updated_at
                 FROM profiles WHERE name = ?1 COLLATE NOCASE AND id <> ?2",
                params![name, exclude_id.unwrap_or("")],
                map_profile_row,
            )
            .optional()?;
        Ok(p)
    }

    pub fn insert_profile(&self, p: &Profile) -> AppResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO profiles (id, name, description, server_version, data_path, api_address,
                api_port, console_address, console_port, root_user, root_password_ref,
                extra_args_json, env_vars_json, auto_start, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                p.id,
                p.name,
                p.description,
                p.server_version,
                p.data_path,
                p.api_address,
                p.api_port as i64,
                p.console_address,
                p.console_port as i64,
                p.root_user,
                p.root_password_ref,
                serde_json::to_string(&p.extra_args)?,
                serde_json::to_string(&p.env_vars)?,
                if p.auto_start { 1i64 } else { 0i64 },
                p.created_at,
                p.updated_at,
            ],
        )
        .map_err(map_constraint_error)?;
        drop(conn);
        self.back_up();
        Ok(())
    }

    pub fn update_profile(&self, p: &Profile) -> AppResult<()> {
        let conn = self.lock()?;
        let changed = conn
            .execute(
                "UPDATE profiles SET name=?2, description=?3, server_version=?4, data_path=?5,
                    api_address=?6, api_port=?7, console_address=?8, console_port=?9,
                    root_user=?10, root_password_ref=?11, extra_args_json=?12, env_vars_json=?13,
                    auto_start=?14, updated_at=?15
                 WHERE id=?1",
                params![
                    p.id,
                    p.name,
                    p.description,
                    p.server_version,
                    p.data_path,
                    p.api_address,
                    p.api_port as i64,
                    p.console_address,
                    p.console_port as i64,
                    p.root_user,
                    p.root_password_ref,
                    serde_json::to_string(&p.extra_args)?,
                    serde_json::to_string(&p.env_vars)?,
                    if p.auto_start { 1i64 } else { 0i64 },
                    p.updated_at,
                ],
            )
            .map_err(map_constraint_error)?;
        if changed == 0 {
            return Err(AppError::new("profile_not_found", "配置不存在"));
        }
        drop(conn);
        self.back_up();
        Ok(())
    }

    pub fn delete_profile(&self, id: &str) -> AppResult<bool> {
        let conn = self.lock()?;
        let changed = conn.execute("DELETE FROM profiles WHERE id = ?1", params![id])?;
        drop(conn);
        if changed > 0 {
            self.back_up();
        }
        Ok(changed > 0)
    }

    // -------------------------------------------------------- server versions

    pub fn list_server_versions(&self) -> AppResult<Vec<InstalledServer>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, version, architecture, binary_path, source, checksum, verified, installed_at
             FROM server_versions ORDER BY installed_at DESC",
        )?;
        let rows = stmt.query_map([], map_server_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_server_version(
        &self,
        version: &str,
        architecture: &str,
    ) -> AppResult<Option<InstalledServer>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, version, architecture, binary_path, source, checksum, verified, installed_at
                 FROM server_versions WHERE version=?1 AND architecture=?2",
                params![version, architecture],
                map_server_row,
            )
            .optional()?;
        Ok(row)
    }

    pub fn upsert_server_version(&self, s: &InstalledServer) -> AppResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO server_versions (id, version, architecture, binary_path, source, checksum,
                verified, installed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(version, architecture) DO UPDATE SET
                binary_path=excluded.binary_path,
                source=excluded.source,
                checksum=excluded.checksum,
                verified=excluded.verified,
                installed_at=excluded.installed_at",
            params![
                s.id,
                s.version,
                s.architecture,
                s.binary_path,
                s.source,
                s.checksum,
                if s.verified { 1i64 } else { 0i64 },
                s.installed_at,
            ],
        )?;
        drop(conn);
        self.back_up();
        Ok(())
    }

    pub fn update_server_binary_path(
        &self,
        version: &str,
        architecture: &str,
        binary_path: &str,
    ) -> AppResult<bool> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "UPDATE server_versions SET binary_path=?3 WHERE version=?1 AND architecture=?2",
            params![version, architecture, binary_path],
        )?;
        drop(conn);
        if changed > 0 {
            self.back_up();
        }
        Ok(changed > 0)
    }

    pub fn delete_server_version(&self, version: &str, architecture: &str) -> AppResult<bool> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "DELETE FROM server_versions WHERE version=?1 AND architecture=?2",
            params![version, architecture],
        )?;
        drop(conn);
        if changed > 0 {
            self.back_up();
        }
        Ok(changed > 0)
    }

    pub fn update_server_verified(
        &self,
        version: &str,
        architecture: &str,
        verified: bool,
        checksum: &str,
    ) -> AppResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE server_versions SET verified=?3, checksum=?4 WHERE version=?1 AND architecture=?2",
            params![version, architecture, if verified { 1i64 } else { 0i64 }, checksum],
        )?;
        drop(conn);
        self.back_up();
        Ok(())
    }

    // ---------------------------------------------------------------- settings

    pub fn get_setting(&self, key: &str) -> AppResult<Option<String>> {
        let conn = self.lock()?;
        let v = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(v)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> AppResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        drop(conn);
        self.back_up();
        Ok(())
    }

    pub fn all_settings(&self) -> AppResult<BTreeMap<String, String>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = BTreeMap::new();
        for r in rows {
            let (k, v) = r?;
            out.insert(k, v);
        }
        Ok(out)
    }
}

fn back_up_database(path: &Path, backup_path: &Path) {
    let tmp = backup_path.with_extension("bak.tmp");
    if std::fs::copy(path, &tmp).is_ok() {
        let _ = std::fs::rename(&tmp, backup_path);
    }
}

fn map_profile_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Profile> {
    let extra_args_json: String = row.get(11)?;
    let env_vars_json: String = row.get(12)?;
    let extra_args: Vec<String> = serde_json::from_str(&extra_args_json).unwrap_or_default();
    let env_vars: BTreeMap<String, String> =
        serde_json::from_str(&env_vars_json).unwrap_or_default();
    Ok(Profile {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        server_version: row.get(3)?,
        data_path: row.get(4)?,
        api_address: row.get(5)?,
        api_port: row.get::<_, i64>(6)? as u16,
        console_address: row.get(7)?,
        console_port: row.get::<_, i64>(8)? as u16,
        root_user: row.get(9)?,
        root_password_ref: row.get(10)?,
        extra_args,
        env_vars,
        auto_start: row.get::<_, i64>(13)? != 0,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

fn map_server_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<InstalledServer> {
    Ok(InstalledServer {
        id: row.get(0)?,
        version: row.get(1)?,
        architecture: row.get(2)?,
        binary_path: row.get(3)?,
        source: row.get(4)?,
        checksum: row.get(5)?,
        verified: row.get::<_, i64>(6)? != 0,
        installed_at: row.get(7)?,
    })
}

fn map_constraint_error(e: rusqlite::Error) -> AppError {
    let msg = e.to_string();
    if msg.contains("UNIQUE constraint failed: profiles.name")
        || msg.contains("idx_profiles_name_unique")
    {
        return AppError::new("profile_name_exists", "已存在同名配置，请使用其他名称");
    }
    AppError::new("db_error", msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_profile(id: &str, name: &str) -> Profile {
        Profile {
            id: id.into(),
            name: name.into(),
            description: "desc".into(),
            server_version: "RELEASE.2026-09-19T17-05-25Z".into(),
            data_path: "/tmp/minio-data".into(),
            api_address: "127.0.0.1".into(),
            api_port: 9000,
            console_address: "127.0.0.1".into(),
            console_port: 9001,
            root_user: "minioadmin".into(),
            root_password_ref: "keychain:com.matoah.minio-desktop:profile:id".into(),
            extra_args: vec!["--quiet".into()],
            env_vars: BTreeMap::from([("MINIO_API_REQUESTS_MAX".to_string(), "100".to_string())]),
            auto_start: true,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn profile_crud_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.list_profiles().unwrap().is_empty());

        let p = sample_profile("p1", "本地开发");
        db.insert_profile(&p).unwrap();
        let loaded = db.get_profile("p1").unwrap().unwrap();
        assert_eq!(loaded, p);
        assert_eq!(db.list_profiles().unwrap().len(), 1);

        let mut updated = loaded.clone();
        updated.name = "开发环境".into();
        updated.api_port = 9100;
        updated.updated_at = "2026-01-02T00:00:00Z".into();
        db.update_profile(&updated).unwrap();
        let reloaded = db.get_profile("p1").unwrap().unwrap();
        assert_eq!(reloaded.name, "开发环境");
        assert_eq!(reloaded.api_port, 9100);

        assert!(db.delete_profile("p1").unwrap());
        assert!(db.get_profile("p1").unwrap().is_none());
        assert!(!db.delete_profile("p1").unwrap());
    }

    #[test]
    fn duplicate_name_rejected_case_insensitively() {
        let db = Database::open_in_memory().unwrap();
        db.insert_profile(&sample_profile("p1", "Dev")).unwrap();
        let err = db.insert_profile(&sample_profile("p2", "dev")).unwrap_err();
        assert_eq!(err.code, "profile_name_exists");
        // updating another profile to a duplicate name also fails
        let mut p2 = sample_profile("p3", "Other");
        db.insert_profile(&p2).unwrap();
        p2.name = "DEV".into();
        let err = db.update_profile(&p2).unwrap_err();
        assert_eq!(err.code, "profile_name_exists");
        // same profile keeps its own name
        let mut p1 = db.get_profile("p1").unwrap().unwrap();
        p1.description = "changed".into();
        db.update_profile(&p1).unwrap();
    }

    #[test]
    fn update_missing_profile_errors() {
        let db = Database::open_in_memory().unwrap();
        let err = db.update_profile(&sample_profile("ghost", "Ghost")).unwrap_err();
        assert_eq!(err.code, "profile_not_found");
    }

    #[test]
    fn server_versions_upsert_and_list() {
        let db = Database::open_in_memory().unwrap();
        let s = InstalledServer {
            id: "s1".into(),
            version: "RELEASE.2026-09-19T17-05-25Z".into(),
            architecture: "arm64".into(),
            binary_path: "/tmp/servers/x/minio".into(),
            source: "test".into(),
            checksum: "abc".into(),
            verified: true,
            installed_at: "2026-01-01T00:00:00Z".into(),
        };
        db.upsert_server_version(&s).unwrap();
        assert_eq!(db.list_server_versions().unwrap(), vec![s.clone()]);
        assert_eq!(
            db.get_server_version(&s.version, "arm64").unwrap().unwrap(),
            s
        );
        assert!(db.get_server_version(&s.version, "x86_64").unwrap().is_none());

        let mut s2 = s.clone();
        s2.checksum = "def".into();
        s2.verified = false;
        db.upsert_server_version(&s2).unwrap();
        assert_eq!(db.list_server_versions().unwrap(), vec![s2.clone()]);
        assert!(db.delete_server_version(&s.version, "arm64").unwrap());
    }

    #[test]
    fn updates_server_binary_path() {
        let db = Database::open_in_memory().unwrap();
        let s = InstalledServer {
            id: "s1".into(),
            version: "RELEASE.2026-09-19T17-05-25Z".into(),
            architecture: "arm64".into(),
            binary_path: "/old/servers/x/minio".into(),
            source: "test".into(),
            checksum: "abc".into(),
            verified: true,
            installed_at: "2026-01-01T00:00:00Z".into(),
        };
        db.upsert_server_version(&s).unwrap();
        assert!(db
            .update_server_binary_path(&s.version, "arm64", "/new/servers/x/minio")
            .unwrap());
        let loaded = db.get_server_version(&s.version, "arm64").unwrap().unwrap();
        assert_eq!(loaded.binary_path, "/new/servers/x/minio");
        // Missing row is a no-op.
        assert!(!db
            .update_server_binary_path("missing", "arm64", "/x")
            .unwrap());
    }

    #[test]
    fn settings_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(db.get_setting("k").unwrap(), None);
        db.set_setting("k", "v1").unwrap();
        db.set_setting("k", "v2").unwrap();
        assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v2"));
        db.set_setting("other", "x").unwrap();
        let all = db.all_settings().unwrap();
        assert_eq!(all.get("k").map(String::as_str), Some("v2"));
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn reopens_existing_file_preserving_data() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.db");
        let backups = dir.path().join("backups");
        {
            let db = Database::open(&db_path, &backups).unwrap();
            db.insert_profile(&sample_profile("p1", "持久化")).unwrap();
        }
        {
            let db = Database::open(&db_path, &backups).unwrap();
            assert_eq!(db.list_profiles().unwrap().len(), 1);
        }
        assert!(backups.join("app.db.bak").exists());
    }

    #[test]
    fn corrupt_database_restored_from_backup() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.db");
        let backups = dir.path().join("backups");
        {
            let db = Database::open(&db_path, &backups).unwrap();
            db.insert_profile(&sample_profile("p1", "备份恢复")).unwrap();
        }
        // Corrupt the live file (also drop WAL/SHM so SQLite cannot recover from them)
        let _ = std::fs::remove_file(dir.path().join("app.db-wal"));
        let _ = std::fs::remove_file(dir.path().join("app.db-shm"));
        let garbage = vec![0u8; 4096];
        std::fs::write(&db_path, garbage).unwrap();
        let db = Database::open(&db_path, &backups).unwrap();
        assert_eq!(db.list_profiles().unwrap().len(), 1);
        // Damaged copy preserved
        let corrupt_files: Vec<_> = std::fs::read_dir(&backups)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
            .collect();
        assert_eq!(corrupt_files.len(), 1);
    }
}
