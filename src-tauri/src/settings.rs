use crate::db::Database;
use crate::errors::{AppError, AppResult};
use serde::{Deserialize, Serialize};

/// What to do with a running MinIO Server when the user quits the app.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ExitBehavior {
    /// Ask the user every time.
    Ask,
    /// Stop the server before quitting.
    Stop,
    /// Keep the server running in the background.
    Keep,
}

/// What closing the main window does.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CloseWindowBehavior {
    /// Hide the window and keep the app (and server) running in the Dock.
    Hide,
    /// Hide the window, hide the Dock icon, and show a menu bar (tray) icon
    /// with "Open" / "Quit" actions.
    HideWithTray,
    /// Quit the app (subject to exit behavior).
    Quit,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub selected_profile_id: Option<String>,
    pub default_profile_id: Option<String>,
    pub exit_behavior: ExitBehavior,
    pub close_window_behavior: CloseWindowBehavior,
    /// Launch the desktop app at login (LaunchAgent). Independent from
    /// profile-level `auto_start`, which starts a MinIO instance with the app.
    pub login_start: bool,
    /// Days to keep historical log files (1-365).
    pub log_retention_days: u64,
    /// Background status check interval in seconds (5-60).
    pub status_check_interval_secs: u64,
    pub onboarding_completed: bool,
    pub notifications_enabled: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            selected_profile_id: None,
            default_profile_id: None,
            exit_behavior: ExitBehavior::Ask,
            close_window_behavior: CloseWindowBehavior::Hide,
            login_start: false,
            log_retention_days: 14,
            status_check_interval_secs: 8,
            onboarding_completed: false,
            notifications_enabled: true,
        }
    }
}

impl AppSettings {
    pub fn validate(&self) -> AppResult<()> {
        if !(1..=365).contains(&self.log_retention_days) {
            return Err(AppError::new(
                "settings_invalid",
                "日志保留天数必须在 1 - 365 之间",
            ));
        }
        if !(5..=60).contains(&self.status_check_interval_secs) {
            return Err(AppError::new(
                "settings_invalid",
                "状态检测间隔必须在 5 - 60 秒之间",
            ));
        }
        Ok(())
    }

    pub fn load(db: &Database) -> AppResult<Self> {
        let map = db.all_settings()?;
        let mut settings = AppSettings::default();
        if let Some(v) = map.get("selected_profile_id") {
            settings.selected_profile_id = Some(v.clone());
        }
        if let Some(v) = map.get("default_profile_id") {
            settings.default_profile_id = Some(v.clone());
        }
        if let Some(v) = map.get("exit_behavior") {
            settings.exit_behavior = match v.as_str() {
                "stop" => ExitBehavior::Stop,
                "keep" => ExitBehavior::Keep,
                _ => ExitBehavior::Ask,
            };
        }
        if let Some(v) = map.get("close_window_behavior") {
            settings.close_window_behavior = match v.as_str() {
                "hideWithTray" => CloseWindowBehavior::HideWithTray,
                "quit" => CloseWindowBehavior::Quit,
                _ => CloseWindowBehavior::Hide,
            };
        }
        if let Some(v) = map.get("login_start") {
            settings.login_start = v == "true";
        }
        if let Some(v) = map.get("log_retention_days").and_then(|v| v.parse().ok()) {
            settings.log_retention_days = v;
        }
        if let Some(v) = map
            .get("status_check_interval_secs")
            .and_then(|v| v.parse().ok())
        {
            settings.status_check_interval_secs = v;
        }
        if let Some(v) = map.get("onboarding_completed") {
            settings.onboarding_completed = v == "true";
        }
        if let Some(v) = map.get("notifications_enabled") {
            settings.notifications_enabled = v == "true";
        }
        Ok(settings)
    }

    pub fn save(&self, db: &Database) -> AppResult<()> {
        self.validate()?;
        db.set_setting(
            "selected_profile_id",
            self.selected_profile_id.as_deref().unwrap_or(""),
        )?;
        db.set_setting(
            "default_profile_id",
            self.default_profile_id.as_deref().unwrap_or(""),
        )?;
        db.set_setting(
            "exit_behavior",
            match self.exit_behavior {
                ExitBehavior::Ask => "ask",
                ExitBehavior::Stop => "stop",
                ExitBehavior::Keep => "keep",
            },
        )?;
        db.set_setting(
            "close_window_behavior",
            match self.close_window_behavior {
                CloseWindowBehavior::Hide => "hide",
                CloseWindowBehavior::HideWithTray => "hideWithTray",
                CloseWindowBehavior::Quit => "quit",
            },
        )?;
        db.set_setting("login_start", if self.login_start { "true" } else { "false" })?;
        db.set_setting("log_retention_days", &self.log_retention_days.to_string())?;
        db.set_setting(
            "status_check_interval_secs",
            &self.status_check_interval_secs.to_string(),
        )?;
        db.set_setting(
            "onboarding_completed",
            if self.onboarding_completed { "true" } else { "false" },
        )?;
        db.set_setting(
            "notifications_enabled",
            if self.notifications_enabled { "true" } else { "false" },
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_safe() {
        let s = AppSettings::default();
        assert_eq!(s.exit_behavior, ExitBehavior::Ask);
        assert_eq!(s.close_window_behavior, CloseWindowBehavior::Hide);
        assert_eq!(s.log_retention_days, 14);
        assert_eq!(s.status_check_interval_secs, 8);
        assert!(!s.login_start);
        assert!(!s.onboarding_completed);
        s.validate().unwrap();
    }

    #[test]
    fn roundtrip_through_database() {
        let db = Database::open_in_memory().unwrap();
        let s = AppSettings {
            selected_profile_id: Some("p1".into()),
            default_profile_id: Some("p2".into()),
            exit_behavior: ExitBehavior::Keep,
            close_window_behavior: CloseWindowBehavior::Quit,
            login_start: true,
            log_retention_days: 30,
            status_check_interval_secs: 20,
            onboarding_completed: true,
            notifications_enabled: false,
        };
        s.save(&db).unwrap();
        let loaded = AppSettings::load(&db).unwrap();
        assert_eq!(loaded, s);
    }

    #[test]
    fn hide_with_tray_roundtrips_through_database() {
        let db = Database::open_in_memory().unwrap();
        let s = AppSettings {
            close_window_behavior: CloseWindowBehavior::HideWithTray,
            ..Default::default()
        };
        s.save(&db).unwrap();
        let loaded = AppSettings::load(&db).unwrap();
        assert_eq!(loaded.close_window_behavior, CloseWindowBehavior::HideWithTray);
    }

    #[test]
    fn rejects_out_of_range_values() {
        let too_few_days = AppSettings {
            log_retention_days: 0,
            ..Default::default()
        };
        assert_eq!(too_few_days.validate().unwrap_err().code, "settings_invalid");
        let too_many_days = AppSettings {
            log_retention_days: 366,
            ..Default::default()
        };
        assert!(too_many_days.validate().is_err());
        let too_short_interval = AppSettings {
            status_check_interval_secs: 1,
            ..Default::default()
        };
        assert!(too_short_interval.validate().is_err());
        let too_long_interval = AppSettings {
            status_check_interval_secs: 61,
            ..Default::default()
        };
        assert!(too_long_interval.validate().is_err());
    }

    #[test]
    fn corrupt_values_fall_back_to_defaults() {
        let db = Database::open_in_memory().unwrap();
        db.set_setting("exit_behavior", "garbage").unwrap();
        db.set_setting("log_retention_days", "not-a-number").unwrap();
        db.set_setting("status_check_interval_secs", "5").unwrap();
        let s = AppSettings::load(&db).unwrap();
        assert_eq!(s.exit_behavior, ExitBehavior::Ask);
        assert_eq!(s.log_retention_days, 14);
        assert_eq!(s.status_check_interval_secs, 5);
    }
}
