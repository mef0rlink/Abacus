use abacus_core::application::{AutoLockInterval, BackupFrequency, SecuritySettings, ThemeMode};
use abacus_core::{codes, CoreError};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::DataError;
use crate::storage::queries::THEME_SETTING_KEY;
use crate::storage::store::SqlCipherLedgerStore;

pub const SECURITY_SETTINGS_KEY: &str = "p6.security";
pub const APPLE_REFERENCE_EPOCH_OFFSET: i64 = 978_307_200;

/// Wire-compatible JSON shape aligned with macOS & Android `p6.security`.
/// Uses integer timestamps (zero floats) via serde_json::Value normalization on read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SecuritySettingsWire {
    #[serde(default = "default_true")]
    require_authentication_at_launch: bool,
    #[serde(default = "default_auto_lock_minutes")]
    auto_lock: i32,
    #[serde(default)]
    windows_hello_enabled: bool,
    #[serde(default)]
    automatic_backup: bool,
    #[serde(default = "default_daily")]
    backup_frequency: String,
    #[serde(default = "default_backup_hour")]
    backup_hour: u8,
    #[serde(default)]
    backup_minute: u8,
    #[serde(default)]
    backup_directory: Option<String>,
    #[serde(default)]
    last_backup_at: Option<serde_json::Value>,
    #[serde(default)]
    automatic_backup_enabled_at: Option<serde_json::Value>,
    #[serde(default = "default_theme")]
    appearance_theme: String,
    #[serde(default)]
    daily_reminder_enabled: bool,
    #[serde(default)]
    empty_day_reminder_enabled: bool,
    #[serde(default = "default_reminder_hour")]
    reminder_hour: u8,
    #[serde(default)]
    reminder_minute: u8,
    #[serde(default = "default_true")]
    global_hotkey_enabled: bool,
    #[serde(default)]
    minimize_to_tray_on_close: bool,
}

fn default_true() -> bool {
    true
}
fn default_auto_lock_minutes() -> i32 {
    5
}
fn default_daily() -> String {
    "daily".to_owned()
}
fn default_backup_hour() -> u8 {
    22
}
fn default_theme() -> String {
    "systemNative".to_owned()
}
fn default_reminder_hour() -> u8 {
    21
}

/// Parses an integer or decimal-string JSON number into `i64` without floating-point types.
pub(crate) fn json_number_to_i64(val: &serde_json::Value) -> Option<i64> {
    match val {
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Some(i);
            }
            let raw = n.to_string();
            let int_part = raw.split('.').next().unwrap_or(&raw);
            int_part.parse::<i64>().ok()
        }
        serde_json::Value::String(s) => {
            let int_part = s.trim().split('.').next().unwrap_or("");
            int_part.parse::<i64>().ok()
        }
        _ => None,
    }
}

fn theme_to_wire(theme: ThemeMode) -> &'static str {
    match theme {
        ThemeMode::System => "systemNative",
        ThemeMode::Warm => "warmLedger",
        ThemeMode::Dark => "darkPanel",
    }
}

fn theme_from_wire(raw: &str) -> ThemeMode {
    match raw {
        "warmLedger" | "warm" => ThemeMode::Warm,
        "darkPanel" | "dark" => ThemeMode::Dark,
        _ => ThemeMode::System,
    }
}

impl SecuritySettingsWire {
    fn into_domain(self) -> Result<SecuritySettings, DataError> {
        let auto_lock = AutoLockInterval::from_minutes(self.auto_lock).ok_or_else(|| {
            DataError::Core(CoreError::validation(
                codes::INVALID_DATE,
                format!("unsupported auto_lock interval: {}", self.auto_lock),
            ))
        })?;
        let backup_frequency = BackupFrequency::parse(&self.backup_frequency)?;
        let last_backup_at = self
            .last_backup_at
            .as_ref()
            .and_then(json_number_to_i64)
            .and_then(|v| v.checked_add(APPLE_REFERENCE_EPOCH_OFFSET));
        let automatic_backup_enabled_at = self
            .automatic_backup_enabled_at
            .as_ref()
            .and_then(json_number_to_i64)
            .and_then(|v| v.checked_add(APPLE_REFERENCE_EPOCH_OFFSET));
        let settings = SecuritySettings {
            require_authentication_at_launch: self.require_authentication_at_launch,
            auto_lock,
            windows_hello_enabled: self.windows_hello_enabled,
            automatic_backup: self.automatic_backup,
            backup_frequency,
            backup_hour: self.backup_hour,
            backup_minute: self.backup_minute,
            backup_directory: self
                .backup_directory
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            last_backup_at,
            automatic_backup_enabled_at,
            appearance_theme: theme_from_wire(&self.appearance_theme),
            daily_reminder_enabled: self.daily_reminder_enabled,
            empty_day_reminder_enabled: self.empty_day_reminder_enabled,
            reminder_hour: self.reminder_hour,
            reminder_minute: self.reminder_minute,
            global_hotkey_enabled: self.global_hotkey_enabled,
            minimize_to_tray_on_close: self.minimize_to_tray_on_close,
        };
        settings.validate()?;
        Ok(settings)
    }

    fn from_domain(s: &SecuritySettings) -> Self {
        Self {
            require_authentication_at_launch: s.require_authentication_at_launch,
            auto_lock: s.auto_lock.minutes(),
            windows_hello_enabled: s.windows_hello_enabled,
            automatic_backup: s.automatic_backup,
            backup_frequency: s.backup_frequency.as_str().to_owned(),
            backup_hour: s.backup_hour,
            backup_minute: s.backup_minute,
            backup_directory: s.backup_directory.clone(),
            last_backup_at: s
                .last_backup_at
                .map(|ts| serde_json::Value::from(ts.saturating_sub(APPLE_REFERENCE_EPOCH_OFFSET))),
            automatic_backup_enabled_at: s
                .automatic_backup_enabled_at
                .map(|ts| serde_json::Value::from(ts.saturating_sub(APPLE_REFERENCE_EPOCH_OFFSET))),
            appearance_theme: theme_to_wire(s.appearance_theme).to_owned(),
            daily_reminder_enabled: s.daily_reminder_enabled,
            empty_day_reminder_enabled: s.empty_day_reminder_enabled,
            reminder_hour: s.reminder_hour,
            reminder_minute: s.reminder_minute,
            global_hotkey_enabled: s.global_hotkey_enabled,
            minimize_to_tray_on_close: s.minimize_to_tray_on_close,
        }
    }
}

pub struct SecuritySettingsStore;

impl SecuritySettingsStore {
    pub fn load_from_conn(conn: &Connection) -> Result<SecuritySettings, DataError> {
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![SECURITY_SETTINGS_KEY],
                |r| r.get(0),
            )
            .optional()?;
        let Some(text) = raw else {
            return Ok(SecuritySettings::default());
        };
        let wire: SecuritySettingsWire = serde_json::from_str(&text).map_err(|e| {
            DataError::Core(CoreError::validation(
                codes::INVALID_BACKUP,
                format!("invalid p6.security settings JSON: {e}"),
            ))
        })?;
        wire.into_domain()
    }

    pub fn save_to_conn(
        conn: &Connection,
        settings: &SecuritySettings,
        now_unix: i64,
    ) -> Result<(), DataError> {
        settings.validate()?;
        let wire = SecuritySettingsWire::from_domain(settings);
        let encoded = serde_json::to_string(&wire).map_err(|e| {
            DataError::Core(CoreError::validation(
                codes::STORAGE_ERROR,
                format!("serialize p6.security failed: {e}"),
            ))
        })?;
        conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![SECURITY_SETTINGS_KEY, encoded, now_unix],
        )?;
        conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![THEME_SETTING_KEY, settings.appearance_theme.as_str(), now_unix],
        )?;
        Ok(())
    }

    pub fn load(store: &SqlCipherLedgerStore) -> Result<SecuritySettings, DataError> {
        Self::load_from_conn(store.database().connection())
    }

    pub fn save(
        store: &SqlCipherLedgerStore,
        settings: &SecuritySettings,
        now_unix: i64,
    ) -> Result<(), DataError> {
        Self::save_to_conn(store.database().connection(), settings, now_unix)
    }

    pub fn decode_wire_json(raw: &str) -> Result<SecuritySettings, DataError> {
        let wire: SecuritySettingsWire = serde_json::from_str(raw).map_err(|e| {
            DataError::Core(CoreError::validation(
                codes::INVALID_BACKUP,
                format!("invalid p6.security settings JSON: {e}"),
            ))
        })?;
        wire.into_domain()
    }

    pub fn encode_wire_json(settings: &SecuritySettings) -> Result<String, DataError> {
        settings.validate()?;
        serde_json::to_string(&SecuritySettingsWire::from_domain(settings)).map_err(|e| {
            DataError::Core(CoreError::validation(
                codes::STORAGE_ERROR,
                format!("serialize p6.security failed: {e}"),
            ))
        })
    }
}
