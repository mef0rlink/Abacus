use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use abacus_core::application::view_state::ReminderScheduleStatusDto;
use abacus_core::application::{
    compute_next_reminder, due_reminders_now, ScheduledReminder, SecuritySettings,
};
use abacus_core::domain::LedgerDate;

pub const TEST_REMINDER_TITLE: &str = "Abacus 测试提醒";
pub const TEST_REMINDER_BODY: &str = "这是一条本地测试提醒，Abacus 通知不包含任何具体金额。";

pub trait ToastNotifier: Send + Sync {
    fn send_toast(&self, title: &str, body: &str) -> Result<(), String>;
}

/// Platform default notifier: native Windows Toast on Windows, silent no-op on dev hosts.
pub struct DefaultToastNotifier;

impl ToastNotifier for DefaultToastNotifier {
    fn send_toast(&self, title: &str, body: &str) -> Result<(), String> {
        #[cfg(target_os = "windows")]
        {
            send_windows_toast(title, body)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (title, body);
            Ok(())
        }
    }
}

#[cfg(target_os = "windows")]
fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "windows")]
fn send_windows_toast(title: &str, body: &str) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        escape_xml(title),
        escape_xml(body)
    );
    let doc = XmlDocument::new().map_err(|e| e.to_string())?;
    doc.LoadXml(&HSTRING::from(xml))
        .map_err(|e| e.to_string())?;
    let toast = ToastNotification::CreateToastNotification(&doc).map_err(|e| e.to_string())?;
    let app_id = HSTRING::from("com.abacus.desktop");
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&app_id)
        .or_else(|_| ToastNotificationManager::CreateToastNotifier())
        .map_err(|e| e.to_string())?;
    notifier.Show(&toast).map_err(|e| e.to_string())
}

/// Test helper recording dispatched notifications without touching OS notification centers.
#[derive(Default)]
pub struct RecordingToastNotifier {
    events: Mutex<Vec<(String, String)>>,
}

impl RecordingToastNotifier {
    pub fn events(&self) -> Vec<(String, String)> {
        self.events.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl ToastNotifier for RecordingToastNotifier {
    fn send_toast(&self, title: &str, body: &str) -> Result<(), String> {
        if let Ok(mut g) = self.events.lock() {
            g.push((title.to_owned(), body.to_owned()));
        }
        Ok(())
    }
}

#[derive(Default)]
struct ReminderRuntimeState {
    settings: SecuritySettings,
    has_record_today: bool,
    /// R18: Tracks which Shanghai ledger date `has_record_today` belongs to so crossing
    /// midnight while locked never suppresses the next day's empty-day reminder.
    has_record_date: Option<LedgerDate>,
    last_fired_daily_date: Option<LedgerDate>,
    last_fired_empty_date: Option<LedgerDate>,
    stopped: bool,
}

impl ReminderRuntimeState {
    fn effective_has_record_on(&self, today: LedgerDate) -> bool {
        self.has_record_today && self.has_record_date == Some(today)
    }
}

pub type ReminderClockFn = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Pure in-memory reminder scheduler that never reads the encrypted database on fire.
pub struct ReminderScheduler {
    shared: Arc<(Mutex<ReminderRuntimeState>, Condvar)>,
    notifier: Arc<dyn ToastNotifier>,
    clock: ReminderClockFn,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl ReminderScheduler {
    pub fn new(notifier: Arc<dyn ToastNotifier>, clock: ReminderClockFn) -> Self {
        Self {
            shared: Arc::new((Mutex::new(ReminderRuntimeState::default()), Condvar::new())),
            notifier,
            clock,
            worker: Mutex::new(None),
        }
    }

    pub fn sync_from_ledger(&self, settings: SecuritySettings, has_record_today: bool) {
        let now = (self.clock)();
        let today = LedgerDate::from_unix_timestamp_shanghai(now).ok();
        self.sync_from_ledger_for_date(settings, has_record_today, today);
    }

    pub fn sync_from_ledger_for_date(
        &self,
        settings: SecuritySettings,
        has_record_today: bool,
        today: Option<LedgerDate>,
    ) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            st.settings = settings;
            st.has_record_today = has_record_today;
            st.has_record_date = if has_record_today { today } else { None };
            cvar.notify_all();
        }
    }

    pub fn status(&self) -> ReminderScheduleStatusDto {
        let now = (self.clock)();
        let today = LedgerDate::from_unix_timestamp_shanghai(now).ok();
        let (lock, _) = &*self.shared;
        let st = match lock.lock() {
            Ok(g) => g,
            Err(_) => {
                return ReminderScheduleStatusDto {
                    daily_reminder_enabled: false,
                    empty_day_reminder_enabled: false,
                    reminder_hour: 21,
                    reminder_minute: 0,
                    has_record_today: false,
                    next_fire_at_unix: None,
                    next_fire_kind: None,
                    next_fire_preview_body: None,
                };
            }
        };
        let effective_has_record = today.is_some_and(|d| st.effective_has_record_on(d));
        let next = compute_next_reminder(
            &st.settings,
            now,
            effective_has_record,
            st.last_fired_daily_date,
            st.last_fired_empty_date,
        )
        .ok()
        .flatten();
        ReminderScheduleStatusDto {
            daily_reminder_enabled: st.settings.daily_reminder_enabled,
            empty_day_reminder_enabled: st.settings.empty_day_reminder_enabled,
            reminder_hour: st.settings.reminder_hour,
            reminder_minute: st.settings.reminder_minute,
            has_record_today: effective_has_record,
            next_fire_at_unix: next.as_ref().map(|n| n.fire_at_unix),
            next_fire_kind: next.as_ref().map(|n| n.kind),
            next_fire_preview_body: next.map(|n| n.body),
        }
    }

    /// Evaluates due reminders against the cached in-memory snapshot only (zero DB access).
    pub fn evaluate_due_now(&self) -> Vec<ScheduledReminder> {
        let now = (self.clock)();
        let today = LedgerDate::from_unix_timestamp_shanghai(now).ok();
        let due = {
            let (lock, _) = &*self.shared;
            let Ok(mut st) = lock.lock() else {
                return Vec::new();
            };
            let effective_has_record = today.is_some_and(|d| st.effective_has_record_on(d));
            let list = match due_reminders_now(
                &st.settings,
                now,
                effective_has_record,
                st.last_fired_daily_date,
                st.last_fired_empty_date,
            ) {
                Ok(v) => v,
                Err(_) => return Vec::new(),
            };
            for item in &list {
                match item.kind {
                    abacus_core::application::ReminderKind::DailyFixed => {
                        st.last_fired_daily_date = Some(item.target_date);
                    }
                    abacus_core::application::ReminderKind::EmptyDayOnly => {
                        st.last_fired_empty_date = Some(item.target_date);
                    }
                }
            }
            list
        };
        for item in &due {
            let _ = self.notifier.send_toast(&item.title, &item.body);
        }
        due
    }

    pub fn send_test_reminder(&self) -> Result<(), String> {
        self.notifier
            .send_toast(TEST_REMINDER_TITLE, TEST_REMINDER_BODY)
    }

    /// Starts a single condvar-sleeping background thread (0% idle CPU, zero polling).
    pub fn start_background_worker(&self) {
        let Ok(mut handle_guard) = self.worker.lock() else {
            return;
        };
        if handle_guard.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let notifier = Arc::clone(&self.notifier);
        let clock = Arc::clone(&self.clock);
        let spawned = std::thread::Builder::new()
            .name("abacus-reminder-scheduler".to_owned())
            .spawn(move || {
                let (lock, cvar) = &*shared;
                loop {
                    let now = (clock)();
                    let (due_items, wait_dur) = {
                        let Ok(mut st) = lock.lock() else {
                            break;
                        };
                        if st.stopped {
                            break;
                        }
                        let today = LedgerDate::from_unix_timestamp_shanghai(now).ok();
                        let effective_has_record =
                            today.is_some_and(|d| st.effective_has_record_on(d));
                        let due = due_reminders_now(
                            &st.settings,
                            now,
                            effective_has_record,
                            st.last_fired_daily_date,
                            st.last_fired_empty_date,
                        )
                        .unwrap_or_default();
                        for item in &due {
                            match item.kind {
                                abacus_core::application::ReminderKind::DailyFixed => {
                                    st.last_fired_daily_date = Some(item.target_date);
                                }
                                abacus_core::application::ReminderKind::EmptyDayOnly => {
                                    st.last_fired_empty_date = Some(item.target_date);
                                }
                            }
                        }
                        let next = compute_next_reminder(
                            &st.settings,
                            now,
                            effective_has_record,
                            st.last_fired_daily_date,
                            st.last_fired_empty_date,
                        )
                        .ok()
                        .flatten();
                        let dur = match next {
                            Some(n) if n.fire_at_unix > now => {
                                let secs = u64::try_from(n.fire_at_unix - now).unwrap_or(60);
                                Some(Duration::from_secs(secs.min(3_600)))
                            }
                            Some(_) => Some(Duration::from_secs(1)),
                            None => None,
                        };
                        (due, dur)
                    };

                    for item in due_items {
                        let _ = notifier.send_toast(&item.title, &item.body);
                    }

                    let Ok(guard) = lock.lock() else {
                        break;
                    };
                    if guard.stopped {
                        break;
                    }
                    match wait_dur {
                        Some(d) => {
                            let _ = cvar.wait_timeout(guard, d);
                        }
                        None => {
                            drop(cvar.wait(guard));
                        }
                    }
                }
            });
        if let Ok(handle) = spawned {
            *handle_guard = Some(handle);
        }
    }

    pub fn stop(&self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            st.stopped = true;
            cvar.notify_all();
        }
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for ReminderScheduler {
    fn drop(&mut self) {
        self.stop();
    }
}
