use crate::models::{DownloadProgress, LogEntry, ServiceStatus};
use tauri::{AppHandle, Emitter};

/// Abstraction over how the backend pushes events to the UI. The Tauri
/// implementation emits real events; tests use a capturing implementation.
pub trait EventSink: Send + Sync {
    fn status(&self, status: &ServiceStatus);
    fn logs(&self, profile_id: &str, entry: &LogEntry);
    fn download(&self, progress: &DownloadProgress);
    fn notify(&self, title: &str, body: &str);
    fn exit_confirm(&self, profile_id: Option<&str>);
    fn as_any(&self) -> &dyn std::any::Any;
}

/// No-op sink used in tests and headless contexts.
pub struct NoopEventSink;

impl EventSink for NoopEventSink {
    fn status(&self, _status: &ServiceStatus) {}
    fn logs(&self, _profile_id: &str, _entry: &LogEntry) {}
    fn download(&self, _progress: &DownloadProgress) {}
    fn notify(&self, _title: &str, _body: &str) {}
    fn exit_confirm(&self, _profile_id: Option<&str>) {}
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Event names shared with the frontend.
pub const EVENT_STATUS: &str = "service-status";
pub const EVENT_LOG: &str = "service-log";
pub const EVENT_DOWNLOAD: &str = "download-progress";
pub const EVENT_NOTIFY: &str = "app-notify";
pub const EVENT_EXIT_CONFIRM: &str = "exit-confirm";

/// Tauri event sink emitting to all webview windows.
pub struct TauriEventSink {
    app: AppHandle,
    notifications_enabled: std::sync::atomic::AtomicBool,
}

impl TauriEventSink {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            notifications_enabled: std::sync::atomic::AtomicBool::new(true),
        }
    }

    pub fn set_notifications_enabled(&self, enabled: bool) {
        self.notifications_enabled
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
    }
}

impl EventSink for TauriEventSink {
    fn status(&self, status: &ServiceStatus) {
        let _ = self.app.emit(EVENT_STATUS, status);
    }

    fn logs(&self, profile_id: &str, entry: &LogEntry) {
        let payload = serde_json::json!({
            "profileId": profile_id,
            "entry": entry,
        });
        let _ = self.app.emit(EVENT_LOG, payload);
    }

    fn download(&self, progress: &DownloadProgress) {
        let _ = self.app.emit(EVENT_DOWNLOAD, progress);
    }

    fn notify(&self, title: &str, body: &str) {
        let _ = self.app.emit(
            EVENT_NOTIFY,
            serde_json::json!({ "title": title, "body": body }),
        );
        if self
            .notifications_enabled
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            crate::app::send_macos_notification(title, body);
        }
    }

    fn exit_confirm(&self, profile_id: Option<&str>) {
        let _ = self.app.emit(
            EVENT_EXIT_CONFIRM,
            serde_json::json!({ "profileId": profile_id }),
        );
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
