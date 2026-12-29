use crate::errors::AppResult;
use crate::models::LogEntry;
use crate::paths;
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Maximum size of one log file before rotation (5 MB).
pub const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// Number of rotated files kept per profile.
pub const MAX_ROTATED_FILES: usize = 3;
/// Default retention in days (configurable via settings).
pub const DEFAULT_RETENTION_DAYS: u64 = 14;
/// In-memory ring buffer size per profile (so the UI never needs unbounded memory).
pub const RING_BUFFER_LINES: usize = 5000;

pub type LogListener = Arc<dyn Fn(&str, &LogEntry) + Send + Sync>;

/// Manages streaming logs for a single running profile plus historical log files.
pub struct LogBuffer {
    entries: Mutex<VecDeque<LogEntry>>,
    seq: AtomicU64,
    listener: Option<LogListener>,
}

impl LogBuffer {
    pub fn new(listener: Option<LogListener>) -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(256)),
            seq: AtomicU64::new(0),
            listener,
        }
    }

    pub fn push(&self, profile_id: &str, stream: &str, line: &str) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let entry = LogEntry {
            seq,
            timestamp: chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
            stream: stream.to_string(),
            level: classify_level(line),
            line: line.to_string(),
        };
        {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            guard.push_back(entry.clone());
            while guard.len() > RING_BUFFER_LINES {
                guard.pop_front();
            }
        }
        if let Some(listener) = &self.listener {
            listener(profile_id, &entry);
        }
    }

    pub fn snapshot(&self) -> Vec<LogEntry> {
        let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.iter().cloned().collect()
    }

    pub fn clear_view(&self) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.clear();
    }

    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }
}

/// Heuristic log level classification for the UI filter.
pub fn classify_level(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    if lower.contains("error") || lower.contains("fatal") || lower.contains("panic") {
        "error".into()
    } else if lower.contains("warn") {
        "warn".into()
    } else if lower.contains("debug") {
        "debug".into()
    } else {
        "info".into()
    }
}

/// Redact sensitive values from a log line before it is shown or stored.
/// `secrets` contains the profile's actual credentials so any accidental echo
/// is replaced with `***`.
pub fn redact_line(line: &str, secrets: &[String]) -> String {
    let mut out = line.to_string();
    for secret in secrets {
        if !secret.is_empty() && out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "***");
        }
    }
    // Generic key=value patterns for credential-ish keys.
    let patterns = [
        "MINIO_ROOT_PASSWORD=",
        "MINIO_SECRET_KEY=",
        "--secret-key=",
        "--secret-key ",
        "secret_key=",
        "password=",
    ];
    for pat in patterns {
        out = redact_after(&out, pat);
    }
    out
}

fn redact_after(line: &str, needle: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(idx) = rest.find(needle) {
        let (before, after) = rest.split_at(idx);
        out.push_str(before);
        out.push_str(needle);
        let after_needle = &after[needle.len()..];
        let end = after_needle
            .find(|c: char| c.is_whitespace() || c == ',' || c == ')' || c == '"')
            .unwrap_or(after_needle.len());
        out.push_str("***");
        rest = &after_needle[end..];
    }
    out.push_str(rest);
    out
}

/// Append a line to the profile's redacted history log with rotation + size limits.
pub fn append_to_log_file(data_dir: &Path, profile_id: &str, line: &str) -> AppResult<()> {
    let dir = paths::logs_dir_for(data_dir, profile_id);
    std::fs::create_dir_all(&dir)?;
    let log_path = dir.join("server.log");
    rotate_if_needed(&log_path, MAX_LOG_FILE_BYTES, MAX_ROTATED_FILES)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    writeln!(file, "{line}")?;
    Ok(())
}

/// Rotate `server.log` by renaming (safe because our process opens/closes the
/// file per write). Used for the app-owned combined history file.
fn rotate_if_needed(path: &Path, max_bytes: u64, keep: usize) -> AppResult<()> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(());
    };
    if meta.len() < max_bytes {
        return Ok(());
    }
    for i in (1..keep).rev() {
        let from = path.with_file_name(format!("server.log.{i}"));
        let to = path.with_file_name(format!("server.log.{}", i + 1));
        if from.exists() {
            let _ = std::fs::rename(&from, &to);
        }
    }
    let _ = std::fs::rename(path, path.with_file_name("server.log.1"));
    Ok(())
}

/// Rotate a raw log file held open by the child process (O_APPEND). We copy
/// its contents to `.1` and truncate in place so the child's fd keeps working.
fn rotate_raw_in_place(path: &Path, max_bytes: u64, keep: usize) -> std::io::Result<bool> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return Ok(false),
    };
    if meta.len() < max_bytes {
        return Ok(false);
    }
    let Some(dir) = path.parent() else {
        return Ok(false);
    };
    let stem = path.file_name().and_then(|s| s.to_str()).unwrap_or("log");
    for i in (1..keep).rev() {
        let from = dir.join(format!("{stem}.{i}"));
        let to = dir.join(format!("{stem}.{}", i + 1));
        if from.exists() {
            let _ = std::fs::rename(&from, &to);
        }
    }
    let _ = std::fs::copy(path, dir.join(format!("{stem}.1")));
    // Truncate in place (child keeps writing to the same inode).
    let f = std::fs::OpenOptions::new().write(true).open(path)?;
    f.set_len(0)?;
    Ok(true)
}

/// Parse a stored log line (`YYYY-MM-DD HH:MM:SS.mmm [stream] message`) back
/// into a `LogEntry` for the historical viewer.
pub fn parse_log_line(seq: u64, raw: &str) -> LogEntry {
    if raw.len() > 24 && &raw[4..5] == "-" && &raw[7..8] == "-" {
        let timestamp = raw[..23].to_string();
        let rest = &raw[24..];
        if let Some(rest) = rest.strip_prefix('[') {
            if let Some(end) = rest.find("] ") {
                let stream = &rest[..end];
                let line = &rest[end + 2..];
                return LogEntry {
                    seq,
                    timestamp,
                    stream: stream.to_string(),
                    level: classify_level(line),
                    line: line.to_string(),
                };
            }
        }
    }
    LogEntry {
        seq,
        timestamp: String::new(),
        stream: "stdout".into(),
        level: classify_level(raw),
        line: raw.to_string(),
    }
}

/// Read the tail of the profile's historical log file (bounded so large logs
/// never load fully into memory).
pub fn read_log_tail(data_dir: &Path, profile_id: &str, max_lines: usize) -> AppResult<Vec<LogEntry>> {
    let log_path = paths::logs_dir_for(data_dir, profile_id).join("server.log");
    if !log_path.exists() {
        return Ok(Vec::new());
    }
    let content = read_file_tail(&log_path, 2 * 1024 * 1024)?;
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    Ok(lines[start..]
        .iter()
        .enumerate()
        .map(|(i, l)| parse_log_line(i as u64 + 1, l))
        .collect())
}

fn read_file_tail(path: &Path, max_bytes: u64) -> AppResult<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len > max_bytes {
        file.seek(SeekFrom::Start(len - max_bytes))?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

/// Clean up log files/dirs older than `retention_days`.
pub fn cleanup_old_logs(data_dir: &Path, retention_days: u64) -> AppResult<usize> {
    let logs_root = paths::logs_dir(data_dir);
    if !logs_root.exists() {
        return Ok(0);
    }
    let cutoff = std::time::SystemTime::now()
        - std::time::Duration::from_secs(retention_days.saturating_mul(24 * 3600));
    let mut removed = 0;
    if let Ok(profiles) = std::fs::read_dir(&logs_root) {
        for p in profiles.flatten() {
            if let Ok(files) = std::fs::read_dir(p.path()) {
                for f in files.flatten() {
                    if let Ok(meta) = f.metadata() {
                        if let Ok(modified) = meta.modified() {
                            if modified < cutoff && std::fs::remove_file(f.path()).is_ok() {
                                removed += 1;
                            }
                        }
                    }
                }
            }
            // Remove now-empty profile log dirs.
            let _ = std::fs::remove_dir(p.path());
        }
    }
    Ok(removed)
}

/// Raw paths where the MinIO child writes stdout/stderr directly (file
/// redirection avoids pipe buffer exhaustion entirely and lets the server
/// survive app exit).
pub fn raw_stdout_path(data_dir: &Path, profile_id: &str) -> PathBuf {
    paths::logs_dir_for(data_dir, profile_id).join("stdout.raw.log")
}

pub fn raw_stderr_path(data_dir: &Path, profile_id: &str) -> PathBuf {
    paths::logs_dir_for(data_dir, profile_id).join("stderr.raw.log")
}

/// Incrementally tails the child's raw stdout/stderr files. Never loads a
/// whole file into memory; partial lines are buffered across polls.
pub struct LogTailer {
    files: [(PathBuf, u64, String); 2],
    stream_names: [&'static str; 2],
}

impl LogTailer {
    /// Create a tailer positioned at the current end of both raw files.
    pub fn new(data_dir: &Path, profile_id: &str) -> Self {
        let paths = [
            raw_stdout_path(data_dir, profile_id),
            raw_stderr_path(data_dir, profile_id),
        ];
        let files = paths.map(|p| {
            let offset = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            (p, offset, String::new())
        });
        Self {
            files,
            stream_names: ["stdout", "stderr"],
        }
    }

    /// Read newly appended complete lines, rotating raw files when needed.
    /// Returns the lines with their stream name for callers that want to scan
    /// them (e.g. start-up diagnostics).
    pub fn poll(
        &mut self,
        logs: &LogManager,
        profile_id: &str,
        secrets: &[String],
    ) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for idx in 0..2 {
            let stream = self.stream_names[idx];
            let (path, offset, partial) = &mut self.files[idx];
            // Rotate raw file in place first (also resets our offset).
            if rotate_raw_in_place(path, MAX_LOG_FILE_BYTES, MAX_ROTATED_FILES).unwrap_or(false) {
                *offset = 0;
                partial.clear();
            }
            let Ok(meta) = std::fs::metadata(&*path) else {
                continue;
            };
            let size = meta.len();
            if size < *offset {
                // Truncated externally
                *offset = 0;
                partial.clear();
            }
            if size == *offset {
                continue;
            }
            use std::io::{Read, Seek, SeekFrom};
            let Ok(mut file) = std::fs::File::open(&*path) else {
                continue;
            };
            if file.seek(SeekFrom::Start(*offset)).is_err() {
                continue;
            }
            // Cap per-poll read to keep latency low on huge bursts.
            let to_read = (size - *offset).min(256 * 1024) as usize;
            let mut buf = vec![0u8; to_read];
            let n = match file.read(&mut buf) {
                Ok(n) => n,
                Err(_) => continue,
            };
            *offset += n as u64;
            let text = String::from_utf8_lossy(&buf[..n]).to_string();
            let mut combined = std::mem::take(partial);
            combined.push_str(&text);
            let mut lines: Vec<String> = Vec::new();
            let mut start = 0;
            for (i, ch) in combined.char_indices() {
                if ch == '\n' {
                    let line = combined[start..i].trim_end_matches('\r').to_string();
                    lines.push(line);
                    start = i + 1;
                }
            }
            *partial = combined[start..].to_string();
            for line in lines {
                let redacted = redact_line(&line, secrets);
                logs.ingest(profile_id, stream, &line, secrets);
                out.push((stream.to_string(), redacted));
            }
        }
        out
    }
}

/// Registry of live `LogBuffer`s keyed by profile id, plus the data dir.
/// Cheaply cloneable; clones share buffers and the listener.
#[derive(Clone)]
pub struct LogManager {
    inner: Arc<LogManagerInner>,
}

struct LogManagerInner {
    data_dir: PathBuf,
    buffers: Mutex<HashMap<String, Arc<LogBuffer>>>,
    listener: Option<LogListener>,
}

impl LogManager {
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_optional_listener(data_dir, None)
    }

    pub fn with_listener(data_dir: PathBuf, listener: LogListener) -> Self {
        Self::with_optional_listener(data_dir, Some(listener))
    }

    fn with_optional_listener(data_dir: PathBuf, listener: Option<LogListener>) -> Self {
        Self {
            inner: Arc::new(LogManagerInner {
                data_dir,
                buffers: Mutex::new(HashMap::new()),
                listener,
            }),
        }
    }

    pub fn buffer_for(&self, profile_id: &str) -> Arc<LogBuffer> {
        let mut guard = self
            .inner
            .buffers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .entry(profile_id.to_string())
            .or_insert_with(|| Arc::new(LogBuffer::new(self.inner.listener.clone())))
            .clone()
    }

    /// Append one line: redact, write to history file, push to live buffer.
    pub fn ingest(&self, profile_id: &str, stream: &str, raw_line: &str, secrets: &[String]) {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let line = redact_line(raw_line, secrets);
        let stored = format!("{now} [{stream}] {line}");
        if let Err(e) = append_to_log_file(&self.inner.data_dir, profile_id, &stored) {
            log::warn!("failed to append log file: {e}");
        }
        self.buffer_for(profile_id).push(profile_id, stream, &line);
    }

    pub fn snapshot(&self, profile_id: &str) -> Vec<LogEntry> {
        self.buffer_for(profile_id).snapshot()
    }

    pub fn clear_view(&self, profile_id: &str) {
        self.buffer_for(profile_id).clear_view();
    }

    pub fn history(&self, profile_id: &str, max_lines: usize) -> Vec<LogEntry> {
        read_log_tail(&self.inner.data_dir, profile_id, max_lines).unwrap_or_default()
    }

    pub fn data_dir(&self) -> &Path {
        &self.inner.data_dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn classifies_levels() {
        assert_eq!(classify_level("ERROR: something broke"), "error");
        assert_eq!(classify_level("WARN: license"), "warn");
        assert_eq!(classify_level("INFO: started"), "info");
        assert_eq!(classify_level("DEBUG: x"), "debug");
    }

    #[test]
    fn redacts_known_secret_values_and_patterns() {
        let secrets = vec!["super-secret-pw".to_string(), "minioadmin".to_string()];
        let line = "MINIO_ROOT_USER=minioadmin MINIO_ROOT_PASSWORD=super-secret-pw";
        let out = redact_line(line, &secrets);
        assert!(!out.contains("super-secret-pw"));
        assert!(!out.contains("minioadmin"));
        assert!(out.contains("***"));
    }

    #[test]
    fn redacts_key_value_patterns_without_secret_list() {
        let out = redact_line("connecting with password=abc123 --secret-key xyz", &[]);
        assert!(!out.contains("abc123"));
        assert!(!out.contains("xyz"));
    }

    #[test]
    fn ring_buffer_bounded_to_5000() {
        let buf = LogBuffer::new(None);
        for i in 0..(RING_BUFFER_LINES + 500) {
            buf.push("p1", "stdout", &format!("line {i}"));
        }
        let snap = buf.snapshot();
        assert_eq!(snap.len(), RING_BUFFER_LINES);
        assert!(snap.first().unwrap().line.ends_with("500"));
        assert!(snap.last().unwrap().line.ends_with("5499"));
        assert_eq!(snap.last().unwrap().seq, (RING_BUFFER_LINES + 500) as u64);
    }

    #[test]
    fn clear_view_clears_buffer_not_file() {
        let dir = tempdir().unwrap();
        let mgr = LogManager::new(dir.path().to_path_buf());
        mgr.ingest("p1", "stdout", "hello", &[]);
        mgr.clear_view("p1");
        assert!(mgr.snapshot("p1").is_empty());
        // historical file still has the line
        let history = mgr.history("p1", 100);
        assert_eq!(history.len(), 1);
        assert!(history[0].line.contains("hello"));
    }

    #[test]
    fn history_is_redacted_and_parsed() {
        let dir = tempdir().unwrap();
        let mgr = LogManager::new(dir.path().to_path_buf());
        mgr.ingest(
            "p1",
            "stderr",
            "ERROR secret=topsecret123 failed",
            &["topsecret123".to_string()],
        );
        let history = mgr.history("p1", 100);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].stream, "stderr");
        assert_eq!(history[0].level, "error");
        assert!(!history[0].line.contains("topsecret123"));
    }

    #[test]
    fn rotation_caps_file_count_and_size() {
        let dir = tempdir().unwrap();
        let log_path = dir.path().join("server.log");
        std::fs::write(&log_path, vec![b'x'; 100]).unwrap();
        rotate_if_needed(&log_path, 50, 3).unwrap();
        assert!(!log_path.exists());
        assert!(dir.path().join("server.log.1").exists());
        std::fs::write(&log_path, vec![b'y'; 100]).unwrap();
        rotate_if_needed(&log_path, 50, 3).unwrap();
        assert!(dir.path().join("server.log.1").exists());
        assert!(dir.path().join("server.log.2").exists());
        let content = std::fs::read(dir.path().join("server.log.2")).unwrap();
        assert_eq!(content[0], b'x');
    }

    #[test]
    fn raw_rotation_truncates_in_place() {
        let dir = tempdir().unwrap();
        let raw = dir.path().join("stdout.raw.log");
        std::fs::write(&raw, vec![b'a'; 200]).unwrap();
        let rotated = rotate_raw_in_place(&raw, 100, 3).unwrap();
        assert!(rotated);
        assert_eq!(std::fs::metadata(&raw).unwrap().len(), 0);
        assert_eq!(std::fs::metadata(dir.path().join("stdout.raw.log.1")).unwrap().len(), 200);
    }

    #[test]
    fn tailer_reads_appended_lines_and_handles_partial() {
        let dir = tempdir().unwrap();
        let mgr = LogManager::new(dir.path().to_path_buf());
        let stdout = raw_stdout_path(dir.path(), "p1");
        let _stderr = raw_stderr_path(dir.path(), "p1");
        std::fs::create_dir_all(stdout.parent().unwrap()).unwrap();
        std::fs::write(&stdout, b"first line\nsecond par").unwrap();
        // Tailer positioned at offset 0 (raw files just created for a run)
        let mut tailer = LogTailer {
            files: [
                (stdout.clone(), 0, String::new()),
                (_stderr.clone(), 0, String::new()),
            ],
            stream_names: ["stdout", "stderr"],
        };
        std::fs::write(&stdout, b"line one\nline two").unwrap();
        let got = tailer.poll(&mgr, "p1", &[]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, "line one");
        // append the rest of line two + line three
        let mut f = std::fs::OpenOptions::new().append(true).open(&stdout).unwrap();
        f.write_all(b" rest\nline three\n").unwrap();
        let got = tailer.poll(&mgr, "p1", &[]);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].1, "line two rest");
        assert_eq!(got[1].1, "line three");
        let snap = mgr.snapshot("p1");
        assert_eq!(snap.len(), 3);
    }

    #[test]
    fn cleanup_removes_old_files() {
        let dir = tempdir().unwrap();
        let profile_logs = paths::logs_dir_for(dir.path(), "p1");
        std::fs::create_dir_all(&profile_logs).unwrap();
        let old = profile_logs.join("server.log.1");
        std::fs::write(&old, "old").unwrap();
        let thirty_days_ago =
            std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 24 * 3600);
        let times = std::fs::FileTimes::new().set_modified(thirty_days_ago);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_times(times)
            .unwrap();
        let fresh = profile_logs.join("server.log");
        std::fs::write(&fresh, "fresh").unwrap();
        let removed = cleanup_old_logs(dir.path(), 14).unwrap();
        assert_eq!(removed, 1);
        assert!(!old.exists());
        assert!(fresh.exists());
    }

    #[test]
    fn cloned_manager_shares_buffers() {
        let dir = tempdir().unwrap();
        let mgr = LogManager::new(dir.path().to_path_buf());
        mgr.ingest("p1", "stdout", "one", &[]);
        let cloned = mgr.clone();
        assert_eq!(cloned.snapshot("p1").len(), 1);
        cloned.ingest("p1", "stdout", "two", &[]);
        assert_eq!(mgr.snapshot("p1").len(), 2);
        assert_eq!(cloned.history("p1", 10).len(), 2);
    }
}
