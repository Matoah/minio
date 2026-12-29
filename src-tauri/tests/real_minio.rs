//! Integration tests against a real MinIO Server binary.
//!
//! The binary is expected in `/tmp/minio-cache/minio.RELEASE.2025-09-07T16-13-09Z`
//! (the version pinned in `resources/versions.json`). Tests are skipped when the
//! binary is absent so `cargo test` works on machines without it.

use minio_desktop_lib::app::AppService;
use minio_desktop_lib::credentials::CredentialStore;
use minio_desktop_lib::events::NoopEventSink;
use minio_desktop_lib::models::{ProfileInput, ServiceState};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::tempdir;

const VERSION: &str = "RELEASE.2025-09-07T16-13-09Z";

fn real_binary() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from(format!("/tmp/minio-cache/minio.{VERSION}")),
        PathBuf::from(format!(
            "{}/Library/Application Support/MinIO/servers/{VERSION}-arm64/minio",
            std::env::var("HOME").unwrap_or_default()
        )),
        PathBuf::from(format!(
            "{}/Library/Application Support/MinIO Desktop/servers/{VERSION}-arm64/minio",
            std::env::var("HOME").unwrap_or_default()
        )),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn test_env() -> Option<(tempfile::TempDir, Arc<AppService>)> {
    let bin = real_binary()?;
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app");
    let servers = data_dir.join("servers").join(format!("{VERSION}-arm64"));
    std::fs::create_dir_all(&servers).unwrap();
    let target = servers.join("minio");
    std::fs::copy(&bin, &target).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Pre-populate installed row the way install_verified_file would.
    std::fs::create_dir_all(&data_dir).unwrap();
    let creds = CredentialStore::from_test_file(dir.path().join("keychain.json"));
    let service = AppService::new_with_creds(
        data_dir.clone(),
        Arc::new(NoopEventSink),
        creds,
    )
    .unwrap();
    let checksum = minio_desktop_lib::runtime::sha256_file(&target).unwrap();
    service
        .db
        .upsert_server_version(&minio_desktop_lib::models::InstalledServer {
            id: "installed".into(),
            version: VERSION.into(),
            architecture: "arm64".into(),
            binary_path: target.to_string_lossy().to_string(),
            source: "integration-test".into(),
            checksum,
            verified: true,
            installed_at: chrono::Utc::now().to_rfc3339(),
        })
        .unwrap();
    Some((dir, service))
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

fn input_for(data_path: &Path, name: &str, api_port: u16, console_port: u16) -> ProfileInput {
    ProfileInput {
        name: name.into(),
        description: "集成测试".into(),
        server_version: VERSION.into(),
        data_path: data_path.to_string_lossy().to_string(),
        api_address: "127.0.0.1".into(),
        api_port,
        console_address: "127.0.0.1".into(),
        console_port,
        root_user: "minioadmin".into(),
        root_password: Some("TestPass12345".into()),
        extra_args: vec![],
        env_vars: BTreeMap::new(),
        auto_start: false,
    }
}

#[tokio::test]
async fn start_health_stop_real_minio() {
    let Some((dir, service)) = test_env() else {
        eprintln!("skipping: real minio binary not available");
        return;
    };
    let data_path = dir.path().join("data1");
    std::fs::create_dir_all(&data_path).unwrap();
    let api_port = free_port();
    let console_port = free_port();
    let profile = service
        .create_profile(input_for(&data_path, "集成测试", api_port, console_port))
        .unwrap();

    // Status initially stopped
    let status = service.status_for(&profile);
    assert_eq!(status.state, ServiceState::Stopped, "{status:?}");

    // Start
    let status = service.start_profile(&profile.id, true).await.unwrap();
    assert_eq!(status.state, ServiceState::Running, "{status:?}");
    assert!(status.pid.is_some());
    assert!(status.healthy);

    // Health endpoint is actually reachable
    let resp = reqwest::get(format!(
        "http://127.0.0.1:{api_port}/minio/health/live"
    ))
    .await
    .unwrap();
    assert_eq!(resp.status(), 200);

    // Live logs captured from the real server
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    let logs = service.live_logs(&profile.id);
    assert!(!logs.is_empty(), "expected live logs from server");
    let joined = logs
        .iter()
        .map(|l| l.line.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !joined.contains("TestPass12345"),
        "password must never appear in logs: {joined}"
    );

    // Stop
    let status = service.stop_profile(&profile.id).unwrap();
    assert_eq!(status.state, ServiceState::Stopped, "{status:?}");
    assert!(status.pid.is_none());
    // Port is free again
    assert!(std::net::TcpListener::bind(("127.0.0.1", api_port)).is_ok());
}

#[tokio::test]
async fn start_detects_port_conflict_before_spawning() {
    let Some((dir, service)) = test_env() else {
        eprintln!("skipping: real minio binary not available");
        return;
    };
    let data_path = dir.path().join("data2");
    std::fs::create_dir_all(&data_path).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let occupied = listener.local_addr().unwrap().port();
    let profile = service
        .create_profile(input_for(&data_path, "端口冲突", occupied, free_port()))
        .unwrap();
    let err = service.start_profile(&profile.id, true).await.unwrap_err();
    assert_eq!(err.code, "preflight_failed");
    assert!(err.message.contains("已被占用"), "{}", err.message);
    assert!(err.suggestion.unwrap().contains("建议改用端口"));
    drop(listener);
}

#[tokio::test]
async fn restart_profile_works() {
    let Some((dir, service)) = test_env() else {
        eprintln!("skipping: real minio binary not available");
        return;
    };
    let data_path = dir.path().join("data3");
    std::fs::create_dir_all(&data_path).unwrap();
    let profile = service
        .create_profile(input_for(&data_path, "重启测试", free_port(), free_port()))
        .unwrap();
    let first = service.start_profile(&profile.id, true).await.unwrap();
    let first_pid = first.pid.unwrap();
    let restarted = service.restart_profile(&profile.id, true).await.unwrap();
    assert_eq!(restarted.state, ServiceState::Running);
    assert!(restarted.pid.is_some());
    assert_ne!(restarted.pid.unwrap(), first_pid);
    let _ = service.stop_profile(&profile.id);
}

#[tokio::test]
async fn deleting_profile_does_not_delete_data_dir() {
    let Some((dir, service)) = test_env() else {
        eprintln!("skipping: real minio binary not available");
        return;
    };
    let data_path = dir.path().join("data4");
    std::fs::create_dir_all(&data_path).unwrap();
    std::fs::write(data_path.join("object.dat"), b"important user data").unwrap();
    let profile = service
        .create_profile(input_for(&data_path, "删除测试", free_port(), free_port()))
        .unwrap();
    service.delete_profile(&profile.id).unwrap();
    assert!(data_path.join("object.dat").is_file());
    assert!(service.get_profile(&profile.id).is_err());
}

#[tokio::test]
async fn duplicate_profile_uses_separate_data_path() {
    let Some((dir, service)) = test_env() else {
        eprintln!("skipping: real minio binary not available");
        return;
    };
    let data_path = dir.path().join("data5");
    std::fs::create_dir_all(&data_path).unwrap();
    let profile = service
        .create_profile(input_for(&data_path, "源配置", free_port(), free_port()))
        .unwrap();
    let copy = service.duplicate_profile(&profile.id, None).unwrap();
    assert_ne!(copy.id, profile.id);
    assert_ne!(copy.data_path, profile.data_path);
    assert_eq!(copy.root_password_ref, format!(
        "keychain:com.matoah.minio-desktop:profile:{}",
        copy.id
    ));
    // Copy can start using the same password from Keychain
    assert!(service.credential_present(&copy));
    service.delete_profile(&profile.id).unwrap();
    service.delete_profile(&copy.id).unwrap();
}
