use crate::errors::{AppError, AppResult};
use crate::models::{CatalogEntry, DownloadProgress, InstalledServer, VersionManifest};
use crate::paths;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const EMBEDDED_MANIFEST: &str = include_str!("../resources/versions.json");
const DOWNLOAD_TIMEOUT_SECS: u64 = 1800;

/// Current machine architecture in MinIO's naming (`arm64` / `x86_64`).
pub fn detect_architecture() -> String {
    match std::env::consts::ARCH {
        "aarch64" => "arm64".to_string(),
        "x86_64" => "x86_64".to_string(),
        other => other.to_string(),
    }
}

/// Mach-O CPU type constants.
const CPU_TYPE_X86_64: u32 = 0x0100_0007;
const CPU_TYPE_ARM64: u32 = 0x0100_000c;
const FAT_MAGIC: u32 = 0xcafe_babe;
const FAT_CIGAM: u32 = 0xbeba_feca;
const MH_MAGIC_64: u32 = 0xfeed_facf;

/// Inspect a Mach-O binary and return the architectures it contains
/// (`arm64`, `x86_64`). Returns an error for non-Mach-O files.
pub fn binary_architectures(path: &Path) -> AppResult<Vec<String>> {
    let mut file = std::fs::File::open(path)?;
    let mut header = [0u8; 32];
    use std::io::Read;
    let n = file.read(&mut header)?;
    if n < 8 {
        return Err(AppError::new(
            "binary_invalid",
            "文件不是有效的可执行二进制（过短）",
        ));
    }
    let be = |off: usize| -> u32 {
        u32::from_be_bytes([
            header[off],
            header[off + 1],
            header[off + 2],
            header[off + 3],
        ])
    };
    let le = |off: usize| -> u32 {
        u32::from_le_bytes([
            header[off],
            header[off + 1],
            header[off + 2],
            header[off + 3],
        ])
    };
    let magic_be = be(0);
    let magic_le = le(0);

    let mut archs = Vec::new();
    let push_cpu = |cpu: u32, out: &mut Vec<String>| match cpu {
        CPU_TYPE_ARM64 => out.push("arm64".to_string()),
        CPU_TYPE_X86_64 => out.push("x86_64".to_string()),
        _ => {}
    };

    if magic_le == MH_MAGIC_64 {
        push_cpu(le(4), &mut archs);
    } else if magic_be == MH_MAGIC_64 {
        push_cpu(be(4), &mut archs);
    } else if magic_be == FAT_MAGIC || magic_be == FAT_CIGAM {
        // fat_header: magic(4) nfat_arch(4, big-endian by spec)
        let nfat = be(4).min(8) as usize;
        for i in 0..nfat {
            let off = 8 + i * 20 + 4; // skip cputype at +0, read cpusubtype? no: cputype at +0
            let cputype_off = 8 + i * 20;
            if cputype_off + 4 <= n {
                let _ = off;
                push_cpu(be(cputype_off), &mut archs);
            }
        }
    } else if magic_le == FAT_MAGIC || magic_le == FAT_CIGAM {
        // little-endian fat header variant
        let nfat = le(4).min(8) as usize;
        for i in 0..nfat {
            let cputype_off = 8 + i * 20;
            if cputype_off + 4 <= n {
                push_cpu(le(cputype_off), &mut archs);
            }
        }
    } else {
        return Err(AppError::new(
            "binary_invalid",
            "文件不是 macOS 可执行文件（Mach-O 格式无效）",
        ));
    }

    archs.sort();
    archs.dedup();
    if archs.is_empty() {
        return Err(AppError::new(
            "binary_invalid",
            "无法识别二进制文件的 CPU 架构",
        ));
    }
    Ok(archs)
}

/// Compute SHA-256 of a file streamingly.
pub fn sha256_file(path: &Path) -> AppResult<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

/// Parse a `sha256sum`-style line: `<64-hex>  <filename>`.
pub fn parse_sha256sum(content: &str) -> Option<String> {
    let line = content.lines().find(|l| !l.trim().is_empty())?;
    let token = line.split_whitespace().next()?;
    if token.len() == 64 && token.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(token.to_ascii_lowercase())
    } else {
        None
    }
}

/// Progress callback used by the download flow.
pub type ProgressFn = Arc<dyn Fn(DownloadProgress) + Send + Sync>;

/// Manages the MinIO Server binaries: manifest catalog, download, checksum
/// verification, architecture check and installation into the app-owned
/// `servers/<version>-<arch>/minio` directory.
pub struct ServerRuntimeManager {
    data_dir: PathBuf,
    arch: String,
    manifest: VersionManifest,
}

impl ServerRuntimeManager {
    pub fn new(data_dir: PathBuf) -> AppResult<Self> {
        let manifest: VersionManifest = serde_json::from_str(EMBEDDED_MANIFEST).map_err(|e| {
            AppError::new(
                "manifest_invalid",
                format!("内置 Server 版本清单解析失败: {e}"),
            )
        })?;
        Ok(Self {
            data_dir,
            arch: detect_architecture(),
            manifest,
        })
    }

    pub fn architecture(&self) -> &str {
        &self.arch
    }

    pub fn manifest(&self) -> &VersionManifest {
        &self.manifest
    }

    pub fn find_manifest_version(&self, version: &str) -> Option<&crate::models::ManifestVersion> {
        self.manifest.versions.iter().find(|v| v.version == version)
    }

    /// Build the catalog for the UI, checking installed status on disk.
    pub fn catalog(&self, installed: &[InstalledServer]) -> Vec<CatalogEntry> {
        let mut out = Vec::new();
        for v in &self.manifest.versions {
            let is_installed = installed
                .iter()
                .any(|i| i.version == v.version && i.architecture == self.arch);
            let binary_url = v.urls.get(&self.arch).cloned();
            let sha = self.pinned_sha(v);
            out.push(CatalogEntry {
                version: v.version.clone(),
                label: if v.label.is_empty() {
                    v.version.clone()
                } else {
                    v.label.clone()
                },
                source: v.source.clone(),
                license: v.license.clone(),
                notes: v.notes.clone(),
                verified: v.verified && sha.is_some() && binary_url.is_some(),
                installed: is_installed,
                architecture: self.arch.clone(),
                download_size_approx_bytes: None,
                supported: !v.retired && binary_url.is_some(),
                binary_url,
                sha256: sha,
                retired: v.retired,
            });
        }
        out
    }

    fn pinned_sha(&self, v: &crate::models::ManifestVersion) -> Option<String> {
        v.pinned_sha256
            .get(&self.arch)
            .cloned()
            .or_else(|| v.checksum_urls.get(&self.arch).map(|_| String::new()))
            .filter(|s| !s.is_empty())
    }

    /// Resolve the absolute binary path for an installed server, and verify it
    /// still exists and matches the expected architecture.
    pub fn resolve_binary(&self, version: &str, arch: &str) -> AppResult<PathBuf> {
        let dir = paths::server_install_dir(&self.data_dir, version, arch);
        let bin = dir.join("minio");
        if !bin.is_file() {
            return Err(AppError::new(
                "server_not_installed",
                format!("未找到已安装的 Server 版本 {version} ({arch})"),
            )
            .with_suggestion("请在「Server 版本」页面下载并安装该版本"));
        }
        Ok(bin)
    }

    /// Check an installed binary: exists, executable, architecture compatible.
    pub fn verify_binary(&self, path: &Path, expected_arch: &str) -> Result<(), AppError> {
        if !path.is_file() {
            return Err(AppError::new(
                "binary_missing",
                format!("Server 二进制不存在：{}", path.display()),
            )
            .with_suggestion("请在「Server 版本」页面重新下载该版本"));
        }
        // Check the executable bit with metadata.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path)?.permissions().mode();
            if mode & 0o111 == 0 {
                return Err(AppError::new(
                    "binary_not_executable",
                    format!("Server 二进制不可执行：{}", path.display()),
                )
                .with_suggestion("请重新安装该 Server 版本"));
            }
        }
        let archs = binary_architectures(path).map_err(|e| {
            AppError::new(
                "binary_invalid",
                format!("Server 二进制损坏或格式无效：{}（{}）", path.display(), e.message),
            )
            .with_suggestion("请重新下载该版本")
        })?;
        let host = detect_architecture();
        if !archs.iter().any(|a| a == expected_arch)
            || !archs.iter().any(|a| a == &host)
        {
            return Err(AppError::new(
                "binary_arch_mismatch",
                format!(
                    "Server 二进制架构（{}）与当前设备架构（{}）不兼容",
                    archs.join("/"),
                    host
                ),
            )
            .with_suggestion(format!("请下载 {host} 架构的 Server 版本")));
        }
        Ok(())
    }

    /// Validate a downloaded temp file, then atomically install it into the
    /// servers directory. Returns the installed metadata.
    pub fn install_verified_file(
        &self,
        version: &str,
        arch: &str,
        source: &str,
        temp_file: &Path,
        expected_sha256: &str,
    ) -> AppResult<InstalledServer> {
        let actual = sha256_file(temp_file)?;
        if !expected_sha256.is_empty() && actual != expected_sha256.to_ascii_lowercase() {
            let _ = std::fs::remove_file(temp_file);
            return Err(AppError::new(
                "checksum_mismatch",
                format!(
                    "下载文件校验失败：期望 {expected_sha256}，实际 {actual}。文件可能已损坏或被篡改"
                ),
            )
            .with_suggestion("请重试下载；若持续失败，请检查网络环境或稍后再试"));
        }
        // Architecture verification before touching the final location.
        let archs = binary_architectures(temp_file).map_err(|e| {
            let _ = std::fs::remove_file(temp_file);
            AppError::new(
                "binary_invalid",
                format!("下载的文件不是有效的 macOS 可执行文件：{}", e.message),
            )
            .with_suggestion("请重试下载")
        })?;
        if !archs.iter().any(|a| a == arch) {
            let _ = std::fs::remove_file(temp_file);
            return Err(AppError::new(
                "binary_arch_mismatch",
                format!(
                    "下载文件的架构（{}）与期望架构（{arch}）不一致",
                    archs.join("/")
                ),
            )
            .with_suggestion("请确认网络代理未替换下载内容后重试"));
        }

        let install_dir = paths::server_install_dir(&self.data_dir, version, arch);
        std::fs::create_dir_all(&install_dir)?;
        let final_bin = install_dir.join("minio");
        let staging = install_dir.join("minio.staging");
        std::fs::copy(temp_file, &staging)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&staging, &final_bin)?;
        // Write a small metadata file for auditing download provenance.
        let meta = serde_json::json!({
            "version": version,
            "architecture": arch,
            "source": source,
            "checksum": actual,
            "installedAt": chrono::Utc::now().to_rfc3339(),
        });
        let _ = std::fs::write(
            install_dir.join("metadata.json"),
            serde_json::to_string_pretty(&meta).unwrap_or_default(),
        );
        let _ = std::fs::remove_file(temp_file);

        Ok(InstalledServer {
            id: uuid::Uuid::new_v4().to_string(),
            version: version.to_string(),
            architecture: arch.to_string(),
            binary_path: final_bin.to_string_lossy().to_string(),
            source: source.to_string(),
            checksum: actual,
            verified: true,
            installed_at: chrono::Utc::now().to_rfc3339(),
        })
    }

    /// Download and install a catalog version. Supports cancellation via the
    /// returned `Arc<AtomicBool>` (shared with the caller) and reports progress
    /// through `progress`.
    ///
    /// Steps: resolve manifest entry -> download to `.part` -> verify sha256
    /// (pinned value, or fetched `.sha256sum`) -> verify Mach-O arch -> atomic
    /// install. Any failure cleans up the `.part` file (no half-installed state).
    pub async fn download_and_install(
        &self,
        version: &str,
        progress: ProgressFn,
        cancel: Arc<AtomicBool>,
    ) -> AppResult<InstalledServer> {
        let entry = self.find_manifest_version(version).ok_or_else(|| {
            AppError::new(
                "version_not_in_manifest",
                format!("版本 {version} 不在受支持的版本清单中"),
            )
        })?;
        let arch = self.arch.clone();
        let url = entry.urls.get(&arch).cloned().ok_or_else(|| {
            AppError::new(
                "unsupported_architecture",
                format!("版本 {version} 暂不支持当前架构 {arch}"),
            )
        })?;
        let expected_sha = self.pinned_sha(entry);

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
            .connect_timeout(Duration::from_secs(20))
            .user_agent("MinIO-Desktop/1.0")
            .build()?;

        // Resolve checksum: prefer pinned, otherwise fetch upstream .sha256sum.
        let expected_sha = match expected_sha {
            Some(s) if !s.is_empty() => s,
            _ => {
                let sha_url = entry.checksum_urls.get(&arch).cloned().ok_or_else(|| {
                    AppError::new("checksum_unavailable", "该版本缺少校验和来源，无法验证完整性")
                })?;
                let resp = client.get(&sha_url).send().await.map_err(|e| {
                    AppError::new(
                        "checksum_fetch_failed",
                        format!("无法获取校验和文件：{e}"),
                    )
                    .with_suggestion("请检查网络连接后重试")
                })?;
                if !resp.status().is_success() {
                    return Err(AppError::new(
                        "checksum_fetch_failed",
                        format!("获取校验和失败：HTTP {}", resp.status()),
                    ));
                }
                let text = resp.text().await?;
                parse_sha256sum(&text).ok_or_else(|| {
                    AppError::new("checksum_invalid", "校验和文件格式无法识别")
                })?
            }
        };

        let servers_dir = paths::servers_dir(&self.data_dir);
        std::fs::create_dir_all(&servers_dir)?;
        let part_path = servers_dir.join(format!(
            ".{version}-{arch}-{}.part",
            uuid::Uuid::new_v4().simple()
        ));

        progress(DownloadProgress {
            version: version.to_string(),
            architecture: arch.clone(),
            phase: "downloading".into(),
            downloaded_bytes: 0,
            total_bytes: None,
            percent: None,
            message: format!("正在从 {} 下载 MinIO Server…", entry.source),
        });

        let result = self
            .stream_download_to_file(&client, &url, &part_path, version, &arch, &expected_sha, progress.clone(), cancel.clone())
            .await;

        match result {
            Ok(()) => {
                progress(DownloadProgress {
                    version: version.to_string(),
                    architecture: arch.clone(),
                    phase: "verifying".into(),
                    downloaded_bytes: 0,
                    total_bytes: None,
                    percent: Some(100.0),
                    message: "正在校验文件完整性与架构…".into(),
                });
                match self.install_verified_file(version, &arch, &entry.source, &part_path, &expected_sha) {
                    Ok(installed) => {
                        progress(DownloadProgress {
                            version: version.to_string(),
                            architecture: arch.clone(),
                            phase: "done".into(),
                            downloaded_bytes: 0,
                            total_bytes: None,
                            percent: Some(100.0),
                            message: format!("MinIO Server {version} 安装完成，SHA-256 校验通过"),
                        });
                        Ok(installed)
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&part_path);
                        Err(e)
                    }
                }
            }
            Err(e) => {
                let _ = std::fs::remove_file(&part_path);
                Err(e)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn stream_download_to_file(
        &self,
        client: &reqwest::Client,
        url: &str,
        part_path: &Path,
        version: &str,
        arch: &str,
        expected_sha: &str,
        progress: ProgressFn,
        cancel: Arc<AtomicBool>,
    ) -> AppResult<()> {
        let resp = client.get(url).send().await.map_err(|e| {
            AppError::new("download_failed", format!("连接下载源失败：{e}"))
                .with_suggestion("请检查网络连接，或稍后重试")
        })?;
        if !resp.status().is_success() {
            return Err(AppError::new(
                "download_failed",
                format!("下载源返回 HTTP {}", resp.status()),
            )
            .with_suggestion("请稍后重试，或确认当前网络可访问 dl.min.io"));
        }
        let total = resp.content_length();
        let mut file = tokio::fs::File::create(part_path).await?;
        let mut stream = resp.bytes_stream();
        let mut downloaded: u64 = 0;
        let mut hasher = Sha256::new();
        let mut last_reported: u64 = 0;

        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::SeqCst) {
                let _ = file.flush().await;
                return Err(AppError::new("download_cancelled", "下载已取消"));
            }
            let chunk = chunk.map_err(|e| {
                AppError::new("download_failed", format!("下载中断：{e}"))
                    .with_suggestion("请检查网络连接后重试")
            })?;
            file.write_all(&chunk).await?;
            hasher.update(&chunk);
            downloaded += chunk.len() as u64;
            if downloaded - last_reported >= 512 * 1024 || downloaded == total.unwrap_or(0) {
                last_reported = downloaded;
                let percent = total
                    .filter(|t| *t > 0)
                    .map(|t| (downloaded as f64 / t as f64) * 100.0);
                progress(DownloadProgress {
                    version: version.to_string(),
                    architecture: arch.to_string(),
                    phase: "downloading".into(),
                    downloaded_bytes: downloaded,
                    total_bytes: total,
                    percent,
                    message: format!(
                        "正在下载 MinIO Server… {:.1} MB{}",
                        downloaded as f64 / 1_048_576.0,
                        total
                            .map(|t| format!(" / {:.1} MB", t as f64 / 1_048_576.0))
                            .unwrap_or_default()
                    ),
                });
            }
        }
        file.flush().await?;
        file.sync_all().await?;
        drop(file);

        // Early checksum check on the streamed bytes before returning.
        let streamed_hash = hex::encode(hasher.finalize());
        if streamed_hash != expected_sha.to_ascii_lowercase() {
            return Err(AppError::new(
                "checksum_mismatch",
                format!(
                    "下载文件校验失败：期望 {expected_sha}，实际 {streamed_hash}。文件可能已损坏或被篡改"
                ),
            )
            .with_suggestion("请重试下载；若持续失败，请检查网络环境"));
        }
        Ok(())
    }

    /// Optional bundled-binary delivery: if `MINIO_DESKTOP_BUNDLED_BIN_DIR`
    /// points at a directory with `<version>-<arch>/minio`, verify it the same
    /// way as a downloaded install and copy it into the managed directory.
    pub fn try_install_from_bundled(&self, version: &str) -> AppResult<Option<InstalledServer>> {
        let Some(bundled_root) = paths::bundled_bin_dir() else {
            return Ok(None);
        };
        let arch = &self.arch;
        let candidate = bundled_root
            .join(format!("{version}-{arch}"))
            .join("minio");
        if !candidate.is_file() {
            return Ok(None);
        }
        let expected_sha = self
            .find_manifest_version(version)
            .and_then(|v| v.pinned_sha256.get(arch).cloned())
            .ok_or_else(|| {
                AppError::new(
                    "checksum_unavailable",
                    "预置二进制对应的版本缺少校验和，无法验证",
                )
            })?;
        let tmp = paths::servers_dir(&self.data_dir)
            .join(format!(".bundled-{}-{}.part", version, arch));
        std::fs::copy(&candidate, &tmp)?;
        let entry_source = format!("随应用预置（{version}-{arch}/minio）");
        self.install_verified_file(version, arch, &entry_source, &tmp, &expected_sha)
            .map(Some)
    }

    /// Inspect every installed server row on disk, returning a map of
    /// version -> verification error (empty when all good).
    pub fn audit_installed(&self, installed: &[InstalledServer]) -> HashMap<String, String> {
        let mut problems = HashMap::new();
        for s in installed {
            let path = Path::new(&s.binary_path);
            match self.verify_binary(path, &s.architecture) {
                Ok(()) => {}
                Err(e) => {
                    problems.insert(s.version.clone(), e.message);
                }
            }
        }
        problems
    }

    /// True when the given version exists only as a retired entry (e.g. an
    /// AIStor build that refuses to work without a paid license).
    pub fn is_retired_version(&self, version: &str) -> bool {
        self.find_manifest_version(version)
            .map(|v| v.retired)
            .unwrap_or(false)
    }

    /// Latest supported (non-retired) version in the manifest.
    pub fn latest_supported_version(&self) -> Option<String> {
        self.manifest
            .versions
            .iter()
            .find(|v| !v.retired && v.verified)
            .map(|v| v.version.clone())
    }
}

/// Write bytes to `path` atomically (temp file + rename), creating parents.
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("")
    ));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_sha256sum_lines() {
        let h = "7c3b3039b76e55a1b80935848ed83998d5e8d317374f87851f46a019ff5c0aa4";
        assert_eq!(
            parse_sha256sum(&format!("{h}  minio\n")).as_deref(),
            Some(h)
        );
        assert_eq!(
            parse_sha256sum(&format!("{}  minio\n", h.to_uppercase())).as_deref(),
            Some(h)
        );
        assert_eq!(parse_sha256sum("not-a-hash  minio"), None);
        assert_eq!(parse_sha256sum(""), None);
    }

    #[test]
    fn embeds_manifest() {
        let dir = tempdir().unwrap();
        let mgr = ServerRuntimeManager::new(dir.path().to_path_buf()).unwrap();
        assert!(!mgr.manifest().versions.is_empty());
        let catalog = mgr.catalog(&[]);
        // Retired entries stay in the manifest for upgrade guidance only.
        let active: Vec<_> = catalog.iter().filter(|c| !c.retired).collect();
        assert!(!active.is_empty());
        assert!(active.iter().all(|c| c.supported));
        assert!(active.iter().all(|c| !c.installed));
        assert!(active
            .iter()
            .all(|c| c.sha256.as_deref().map(|s| s.len()) == Some(64)));
        assert!(catalog.iter().filter(|c| c.retired).all(|c| !c.supported));
        assert_eq!(
            mgr.latest_supported_version().as_deref(),
            Some("RELEASE.2025-09-07T16-13-09Z")
        );
        assert!(!mgr.is_retired_version("RELEASE.2025-09-07T16-13-09Z"));
        assert!(mgr.is_retired_version("RELEASE.2026-09-19T17-05-25Z"));
    }

    #[test]
    fn detects_host_arch() {
        let a = detect_architecture();
        assert!(a == "arm64" || a == "x86_64");
    }

    #[test]
    fn rejects_non_macho_file() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("fake");
        std::fs::write(&f, b"#!/bin/sh\necho hi\n").unwrap();
        assert!(binary_architectures(&f).is_err());
        std::fs::write(&f, b"").unwrap();
        assert!(binary_architectures(&f).is_err());
    }

    #[test]
    fn reads_macho_64_arch() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("macho");
        // MH_MAGIC_64 (LE) + CPU_TYPE_ARM64
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
        bytes.extend_from_slice(&CPU_TYPE_ARM64.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 24]);
        std::fs::write(&f, bytes).unwrap();
        assert_eq!(binary_architectures(&f).unwrap(), vec!["arm64".to_string()]);

        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
        bytes.extend_from_slice(&CPU_TYPE_X86_64.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 24]);
        std::fs::write(&f, bytes).unwrap();
        assert_eq!(
            binary_architectures(&f).unwrap(),
            vec!["x86_64".to_string()]
        );
    }

    #[test]
    fn reads_fat_binary_archs() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("fat");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&FAT_MAGIC.to_be_bytes());
        bytes.extend_from_slice(&2u32.to_be_bytes());
        // arch 1: x86_64
        bytes.extend_from_slice(&CPU_TYPE_X86_64.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        // arch 2: arm64
        bytes.extend_from_slice(&CPU_TYPE_ARM64.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        std::fs::write(&f, bytes).unwrap();
        let archs = binary_architectures(&f).unwrap();
        assert_eq!(archs, vec!["arm64".to_string(), "x86_64".to_string()]);
    }

    #[test]
    fn install_rejects_checksum_mismatch_and_cleans_up() {
        let dir = tempdir().unwrap();
        let mgr = ServerRuntimeManager::new(dir.path().to_path_buf()).unwrap();
        let tmp = dir.path().join("download.part");
        // Valid arm64 Mach-O stub
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
        bytes.extend_from_slice(&CPU_TYPE_ARM64.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 24]);
        std::fs::write(&tmp, &bytes).unwrap();
        let err = mgr
            .install_verified_file("v1", "arm64", "test", &tmp, &"0".repeat(64))
            .unwrap_err();
        assert_eq!(err.code, "checksum_mismatch");
        assert!(!tmp.exists(), "temp file cleaned up on failure");
        assert!(!paths::server_install_dir(dir.path(), "v1", "arm64").join("minio").exists());
    }

    #[test]
    fn install_succeeds_with_matching_checksum_and_arch() {
        let dir = tempdir().unwrap();
        let mgr = ServerRuntimeManager::new(dir.path().to_path_buf()).unwrap();
        let tmp = dir.path().join("download.part");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
        bytes.extend_from_slice(&CPU_TYPE_ARM64.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 24]);
        std::fs::write(&tmp, &bytes).unwrap();
        let sha = sha256_file(&tmp).unwrap();
        let installed = mgr
            .install_verified_file("v1", "arm64", "unit-test", &tmp, &sha)
            .unwrap();
        assert!(installed.verified);
        assert_eq!(installed.checksum, sha);
        assert!(Path::new(&installed.binary_path).is_file());
        assert!(!tmp.exists());
        // Binary is executable
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&installed.binary_path)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
        }
    }

    #[test]
    fn install_rejects_wrong_architecture() {
        let dir = tempdir().unwrap();
        let mgr = ServerRuntimeManager::new(dir.path().to_path_buf()).unwrap();
        let tmp = dir.path().join("download.part");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
        bytes.extend_from_slice(&CPU_TYPE_X86_64.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 24]);
        std::fs::write(&tmp, &bytes).unwrap();
        let sha = sha256_file(&tmp).unwrap();
        let err = mgr
            .install_verified_file("v1", "arm64", "test", &tmp, &sha)
            .unwrap_err();
        assert_eq!(err.code, "binary_arch_mismatch");
    }

    #[test]
    fn resolve_binary_missing_gives_guidance() {
        let dir = tempdir().unwrap();
        let mgr = ServerRuntimeManager::new(dir.path().to_path_buf()).unwrap();
        let err = mgr.resolve_binary("nope", "arm64").unwrap_err();
        assert_eq!(err.code, "server_not_installed");
        assert!(err.suggestion.is_some());
    }
}
