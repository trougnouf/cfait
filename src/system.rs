// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/system.rs
// Background system actor for handling alarms and notifications.
use crate::alarm_index::ALARM_FIRE_GRACE_SECS;
use crate::config::Config; // Import Config
use crate::context::{AppContext, StandardContext}; // Import AppContext trait
use crate::model::{Alarm, AlarmTrigger, Task};
use chrono::{NaiveTime, Utc}; // Import Time helpers
#[cfg(not(target_os = "android"))]
use notify_rust::Notification;
use simplelog::*;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::sync::OnceLock;
use tokio::sync::mpsc;

pub static KEYRING_WARNING: OnceLock<Option<String>> = OnceLock::new();
use tokio::time::{Duration, Instant, sleep_until};

#[derive(Debug, Clone)]
pub enum AlarmMessage {
    Fire(String, String), // TaskUID, AlarmUID
    FocusTask(String),    // TaskUID
    TriggerSync,          // Tells the UI to initiate a background sync
}

// New enum to control the actor
#[derive(Debug, Clone)]
pub enum SystemEvent {
    UpdateTasks(Vec<Task>),
    EnableAlarms,
}

/// Reconfigures the global maximum log level.
/// This can be called after init_logging to change the log level at runtime.
pub fn set_log_level(level: log::LevelFilter) {
    log::set_max_level(level);
}

/// Initializes logging for the application.
///
/// Args:
///   ctx: Application context for determining cache directory
///   enable_stderr: Whether to enable stderr logging (safe for CLI/GUI, unsafe for interactive TUI)
///   level: The log level to use for both file and terminal logging
pub fn init_logging(ctx: &dyn AppContext, enable_stderr: bool, level: Option<log::LevelFilter>) {
    let cache_dir = ctx.get_cache_dir().unwrap_or_else(|_| std::env::temp_dir());
    let log_path = cache_dir.join("cfait.log");
    let old_log_path = cache_dir.join("cfait.old.log");

    // ROTATE LOGS: Preserve the previous session's log in case of a crash
    if log_path.exists() {
        let _ = std::fs::rename(&log_path, &old_log_path);
    }

    // Use Warn as default if no level specified (matches Config default)
    let level = level.unwrap_or(log::LevelFilter::Warn);

    // Silence noisy third-party crates (like iced logging raw icon pixels)
    // Mute the noisy UI crates, but DO NOT mute rustls (needed for TLS debugging)
    let log_config = simplelog::ConfigBuilder::new()
        .add_filter_ignore_str("iced_winit")
        .add_filter_ignore_str("zbus")
        .build();

    // File logger: creates a fresh cfait.log for this session.
    // If the log file cannot be created (e.g. a read-only cache directory),
    // continue without file logging instead of panicking.
    let file_logger = match File::create(&log_path) {
        Ok(file) => Some(WriteLogger::new(level, log_config.clone(), file)),
        Err(err) if enable_stderr => {
            eprintln!("Warning: could not create log file {:?}: {err}", log_path);
            None
        }
        Err(_) => None,
    };
    let has_file_logging = file_logger.is_some();

    #[cfg(target_os = "android")]
    {
        // On Android, we create a custom logger that splits output between
        // the log file and Android's native Logcat.
        let android_logger = android_logger::AndroidLogger::new(
            android_logger::Config::default()
                .with_max_level(level)
                .with_tag("CfaitRust"),
        );

        struct DualLogger {
            file: Box<dyn log::Log>,
            android: android_logger::AndroidLogger,
        }

        impl log::Log for DualLogger {
            fn enabled(&self, metadata: &log::Metadata) -> bool {
                self.file.enabled(metadata) || self.android.enabled(metadata)
            }

            fn log(&self, record: &log::Record) {
                if self.file.enabled(record.metadata()) {
                    self.file.log(record);
                }
                if self.android.enabled(record.metadata()) {
                    self.android.log(record);
                }
            }

            fn flush(&self) {
                self.file.flush();
                self.android.flush();
            }
        }

        let logger: Box<dyn log::Log> = match file_logger {
            Some(file) => Box::new(DualLogger {
                file,
                android: android_logger,
            }),
            None => Box::new(android_logger),
        };

        let _ = log::set_boxed_logger(logger);
        log::set_max_level(level);
        if has_file_logging {
            log::info!(
                "Cfait logging initialized on Android. Log file at: {:?}",
                log_path
            );
        } else {
            log::info!("Cfait logging initialized on Android (logcat only, log file unavailable).");
        }
    }

    #[cfg(not(target_os = "android"))]
    {
        let mut loggers: Vec<Box<dyn SharedLogger>> = Vec::new();

        if let Some(file) = file_logger {
            loggers.push(file);
        }

        // Terminal logger: only enabled when safe to do so (GUI / CLI)
        if enable_stderr {
            let term_logger = TermLogger::new(
                level,
                log_config.clone(),
                TerminalMode::Stderr,
                ColorChoice::Auto,
            );
            loggers.push(term_logger);
        }

        if !loggers.is_empty() {
            let _ = CombinedLogger::init(loggers);
        }
        log::set_max_level(level);
        if has_file_logging {
            log::info!("Cfait logging initialized. Log file at: {:?}", log_path);
        } else {
            log::info!("Cfait logging initialized (terminal only, log file unavailable).");
        }
    }
}

#[allow(unused_variables)] // `url` is unused on android, where this is a no-op
pub fn open_url(url: &str) {
    #[cfg(not(target_os = "android"))]
    {
        let target_url = url.to_string();
        std::thread::spawn(move || {
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new("xdg-open")
                .arg(target_url)
                .spawn();
            #[cfg(target_os = "windows")]
            let _ = std::process::Command::new("explorer")
                .arg(target_url)
                .spawn();
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg(target_url).spawn();
        });
    }
}

pub fn init_keyring() {
    use keyring_core::set_default_store;

    #[cfg(target_os = "windows")]
    {
        if let Ok(store) = windows_native_keyring_store::Store::new() {
            set_default_store(store);
            log::info!("Initialized Windows Credential Manager.");
        }
        let _ = KEYRING_WARNING.set(None);
    }

    #[cfg(target_os = "macos")]
    {
        // MacOS apps not running in a sandbox without an Apple provisioning profile must use the "keychain" store
        // rather than the iOS-style "protected" store.
        if let Ok(store) = apple_native_keyring_store::keychain::Store::new() {
            set_default_store(store);
            log::info!("Initialized macOS Keychain.");
        }
        let _ = KEYRING_WARNING.set(None);
    }

    #[cfg(target_os = "linux")]
    {
        // 1. Check if we have D-Bus / Portal access
        let is_flatpak = std::path::Path::new("/.flatpak-info").exists();

        let oo7_works = if is_flatpak {
            true // Keyutils is blocked by Flatpak seccomp. Force Portal.
        } else {
            block_on_async(async { get_keyring().await.is_ok() })
        };

        // 2. Set the store dynamically based on the environment
        if oo7_works {
            set_default_store(Oo7Store::new());
            log::info!("Initialized Linux Secret Portal (oo7 wrapper).");
            let _ = KEYRING_WARNING.set(None);
        } else {
            log::warn!("oo7 initialization failed");
            if let Ok(store) = linux_keyutils_keyring_store::Store::new() {
                set_default_store(store);
                log::warn!("Initialized Linux Keyutils (headless fallback).");
                let _ = KEYRING_WARNING.set(Some(
                    "Warning: Using memory-only kernel keyring. Passwords will be lost on reboot. Install a Secret Service provider (e.g. gnome-keyring, kwallet) to save credentials permanently.".to_string(),
                ));
            } else {
                log::warn!("Failed to initialize any Linux keyring backend.");
                let _ = KEYRING_WARNING.set(Some(
                    "Warning: No keyring backend available. Passwords cannot be saved securely."
                        .to_string(),
                ));
            }
        }
    }

    #[cfg(target_os = "android")]
    {
        if let Ok(store) = android_native_keyring_store::Store::new() {
            set_default_store(store);
            log::info!("Initialized Android Native Keystore.");
        }
        let _ = KEYRING_WARNING.set(None);
    }
}

// --- LINUX OO7 WRAPPER & ASYNC HELPER ---

#[cfg(target_os = "linux")]
async fn get_keyring() -> Result<std::sync::Arc<oo7::Keyring>, Box<oo7::Error>> {
    // Generate a fresh D-Bus connection per request. This avoids carrying
    // stale connection states across dropped temporary Tokio executors.
    Ok(std::sync::Arc::new(oo7::Keyring::new().await?))
}

#[cfg(target_os = "linux")]
fn block_on_async<F: std::future::Future>(future: F) -> F::Output
where
    F::Output: Send,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        // We are inside a Tokio runtime (e.g., Iced UI or TUI), safely block in place
        tokio::task::block_in_place(|| handle.block_on(future))
    } else {
        // No runtime exists yet (e.g., CLI command), spin up a temporary one
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }
}

#[cfg(target_os = "linux")]
struct Oo7Store;

#[cfg(target_os = "linux")]
impl Oo7Store {
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Oo7Store)
    }
}

#[cfg(target_os = "linux")]
impl keyring_core::api::CredentialStoreApi for Oo7Store {
    fn vendor(&self) -> String {
        "oo7 Secret Portal store".to_string()
    }

    fn id(&self) -> String {
        "oo7-portal".to_string()
    }

    fn build(
        &self,
        service: &str,
        user: &str,
        _modifiers: Option<&std::collections::HashMap<&str, &str>>,
    ) -> keyring_core::Result<keyring_core::Entry> {
        // Create the credential backend for this specific entry
        let cred = Oo7Cred::new(service.to_string(), user.to_string());
        // Return a keyring Entry wrapped around our custom credential API
        Ok(keyring_core::Entry::new_with_credential(cred))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(target_os = "linux")]
struct Oo7Cred {
    service: String,
    user: String,
}

#[cfg(target_os = "linux")]
impl Oo7Cred {
    fn new(service: String, user: String) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Oo7Cred { service, user })
    }
}

#[cfg(target_os = "linux")]
impl keyring_core::api::CredentialApi for Oo7Cred {
    fn set_secret(&self, secret: &[u8]) -> keyring_core::Result<()> {
        let service = self.service.clone();
        let user = self.user.clone();
        let secret = secret.to_vec();

        block_on_async(async move {
            let keyring = get_keyring().await.map_err(|e| {
                keyring_core::Error::PlatformFailure(format!("oo7 init: {}", e).into())
            })?;

            log::info!(
                "Waiting for Linux Secret Portal keyring to unlock... (check for OS prompts)"
            );
            let _ = keyring.unlock().await;
            log::info!(
                "Unlocked Linux Secret Portal keyring for {}/{}",
                service,
                user
            );

            keyring
                .create_item(
                    &format!("{} ({})", service, user),
                    &std::collections::HashMap::from([
                        ("service", service.as_str()),
                        ("user", user.as_str()),
                    ]),
                    &secret,
                    true,
                )
                .await
                .map_err(|e| {
                    keyring_core::Error::PlatformFailure(format!("oo7 create: {}", e).into())
                })?;

            Ok(())
        })
    }

    fn get_secret(&self) -> keyring_core::Result<Vec<u8>> {
        let service = self.service.clone();
        let user = self.user.clone();

        block_on_async(async move {
            let keyring = get_keyring().await.map_err(|e| {
                keyring_core::Error::PlatformFailure(format!("oo7 init: {}", e).into())
            })?;

            log::info!(
                "Waiting for Linux Secret Portal keyring to unlock... (check for OS prompts)"
            );
            let _ = keyring.unlock().await;
            log::info!(
                "Unlocked Linux Secret Portal keyring for {}/{}",
                service,
                user
            );

            let items = keyring
                .search_items(&std::collections::HashMap::from([
                    ("service", service.as_str()),
                    ("user", user.as_str()),
                ]))
                .await
                .map_err(|e| {
                    keyring_core::Error::PlatformFailure(format!("oo7 search: {}", e).into())
                })?;

            if let Some(item) = items.first() {
                // Some Secret Service providers (e.g. KeePassXC) authorize
                // access per item: it stays locked, even in an unlocked
                // collection, until the client unlocks it explicitly, which
                // triggers the confirmation prompt.
                if let Err(e) = item.unlock().await {
                    log::warn!(
                        "Failed to unlock keyring item for {}/{}: {}",
                        service,
                        user,
                        e
                    );
                }

                let secret = item.secret().await.map_err(|e| {
                    keyring_core::Error::PlatformFailure(format!("oo7 secret: {}", e).into())
                })?;
                Ok(secret.as_bytes().to_vec())
            } else {
                Err(keyring_core::Error::NoEntry)
            }
        })
    }

    fn delete_credential(&self) -> keyring_core::Result<()> {
        let service = self.service.clone();
        let user = self.user.clone();

        block_on_async(async move {
            let keyring = get_keyring().await.map_err(|e| {
                keyring_core::Error::PlatformFailure(format!("oo7 init: {}", e).into())
            })?;

            let _ = keyring.unlock().await;

            let items = keyring
                .search_items(&std::collections::HashMap::from([
                    ("service", service.as_str()),
                    ("user", user.as_str()),
                ]))
                .await
                .map_err(|e| {
                    keyring_core::Error::PlatformFailure(format!("oo7 search: {}", e).into())
                })?;

            for item in items {
                item.delete().await.map_err(|e| {
                    keyring_core::Error::PlatformFailure(format!("oo7 delete: {}", e).into())
                })?;
            }
            Ok(())
        })
    }

    fn get_credential(
        &self,
    ) -> keyring_core::Result<Option<std::sync::Arc<keyring_core::Credential>>> {
        // Return None to signal that we don't have a pre-cached full credential object.
        // The keyring crate will then fall back to calling `get_secret()`.
        Ok(None)
    }

    fn get_specifiers(&self) -> Option<(String, String)> {
        Some((self.service.clone(), self.user.clone()))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// File name (inside the data directory) of the persisted alarm fire history.
const ALARM_HISTORY_FILE: &str = "alarm_history.json";

/// How long a fired-alarm record is kept. Must stay >= [`ALARM_FIRE_GRACE_SECS`]
/// so an alarm cannot re-fire inside its grace window after its record expired.
const ALARM_HISTORY_RETENTION_SECS: i64 = 86400;

/// How often the desktop alarm actor re-evaluates location reminders
/// against the device position (seconds).
const LOCATION_EVAL_INTERVAL_SECS: i64 = 60;

/// Loads the persisted alarm fire history so alarms do not re-fire after a
/// restart. Entries outside the retention window are dropped. This warms the
/// actor's in-memory fast path; the file remains the authoritative,
/// cross-process source of truth (see [`claim_alarm_keys`]).
fn load_alarm_history(ctx: &dyn AppContext) -> HashMap<String, i64> {
    let path = match ctx.get_data_dir() {
        Ok(dir) => dir.join(ALARM_HISTORY_FILE),
        Err(_) => return HashMap::new(),
    };
    let Ok(content) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let mut history: HashMap<String, i64> = serde_json::from_str(&content).unwrap_or_default();
    let cutoff = Utc::now().timestamp() - ALARM_HISTORY_RETENTION_SECS;
    history.retain(|_, ts| *ts >= cutoff);
    history
}

/// Persists the alarm fire history so a restarted app does not re-notify for
/// alarms that already fired.
fn save_alarm_history(ctx: &dyn AppContext, history: &HashMap<String, i64>) {
    let Ok(dir) = ctx.get_data_dir() else {
        return;
    };
    let path = dir.join(ALARM_HISTORY_FILE);
    let Ok(json) = serde_json::to_string(history) else {
        return;
    };
    if let Err(e) = crate::storage::LocalStorage::atomic_write(&path, json) {
        log::warn!("Failed to persist alarm history: {}", e);
    }
}

/// Atomically claim alarm keys in the shared fire-history file, returning the
/// keys this process won (were not already recorded).
///
/// Two cfait processes on the same machine (e.g. GUI + TUI) evaluate the same
/// shared task state, so without an atomic claim both would fire the same
/// alarm and the user would get duplicate notifications. The read-check-write
/// runs under the file lock, so exactly one process wins each key. On any
/// lock/IO failure every key is claimed (fire anyway — a possible duplicate
/// is better than a silently missed reminder).
fn claim_alarm_keys(ctx: &dyn AppContext, keys: &[String]) -> HashSet<String> {
    let mut claimed = HashSet::new();
    let Ok(dir) = ctx.get_data_dir() else {
        return keys.iter().cloned().collect();
    };
    let path = dir.join(ALARM_HISTORY_FILE);
    let now = Utc::now().timestamp();
    let result = crate::storage::LocalStorage::with_lock(&path, || {
        let mut history: HashMap<String, i64> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|c| serde_json::from_str(&c).ok())
            .unwrap_or_default();
        history.retain(|_, ts| *ts >= now - ALARM_HISTORY_RETENTION_SECS);
        for key in keys {
            if !history.contains_key(key) {
                history.insert(key.clone(), now);
                claimed.insert(key.clone());
            }
        }
        save_alarm_history(ctx, &history);
        Ok(())
    });
    if result.is_err() {
        log::warn!("Alarm history claim failed; firing without cross-process claim");
        claimed = keys.iter().cloned().collect();
    }
    claimed
}

/// Decides which alarms in `entries` (sorted by trigger time) actually fire.
///
/// Alarms of the same task whose triggers fall within 60s of each other — or
/// of the task's previous fire — count as one moment: the earliest fires, the
/// rest are suppressed. Returns one bool per entry, in order.
fn select_fires(entries: &[(String, i64)], last_fire_ts: &HashMap<String, i64>) -> Vec<bool> {
    let mut kept: HashMap<String, i64> = last_fire_ts.clone();
    entries
        .iter()
        .map(|(task_uid, ts)| {
            let fire = kept
                .get(task_uid)
                .is_none_or(|last| (*ts - last).abs() >= 60);
            if fire {
                kept.insert(task_uid.clone(), *ts);
            }
            fire
        })
        .collect()
}

/// Shows an OS notification for a fired alarm (desktop only; Android
/// notifies through its own workers). On Linux the notification's default
/// action focuses the task in the UI.
#[cfg(not(target_os = "android"))]
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(unused_variables))]
fn send_os_notification(
    summary: String,
    body: String,
    task_uid: String,
    ui_sender: &Option<mpsc::Sender<AlarmMessage>>,
) {
    #[cfg(all(unix, not(target_os = "macos")))]
    let ui_tx_clone = ui_sender.clone();
    #[cfg(all(unix, not(target_os = "macos")))]
    let task_uid_clone = task_uid.clone();

    std::thread::spawn(move || {
        let mut n = Notification::new();
        n.summary(&summary)
            .body(&body)
            .appname("Cfait")
            .action("default", "Open");

        #[cfg(all(unix, not(target_os = "macos")))]
        match n.show() {
            Ok(handle) => {
                handle.wait_for_action(move |action| {
                    if action == "default"
                        && let Some(tx) = &ui_tx_clone
                    {
                        let _ = tx.try_send(AlarmMessage::FocusTask(task_uid_clone.clone()));
                    }
                });
            }
            Err(e) => log::error!("Failed to show system notification: {}", e),
        }

        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            if let Err(e) = n.show() {
                log::error!("Failed to show system notification: {}", e);
            }
        }
    });
}

/// Spawns the background alarm manager.
/// returns: Sender to update the task list or change state.
pub fn spawn_alarm_actor(
    ui_sender: Option<mpsc::Sender<AlarmMessage>>,
) -> mpsc::Sender<SystemEvent> {
    let (tx, mut rx) = mpsc::channel(1000);

    // Load config once at startup using a fresh standard context (no global state)
    let ctx = StandardContext::new(None);
    let config = Config::load(&ctx).unwrap_or_default();

    // Parse default time (e.g., "08:00")
    let default_time = NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M")
        .unwrap_or_else(|_| NaiveTime::from_hms_opt(9, 0, 0).unwrap());

    tokio::spawn(async move {
        let mut tasks: Vec<Task> = Vec::new();
        let mut fired_history: HashMap<String, i64> = load_alarm_history(&ctx);
        // Trigger timestamp of the last fired alarm per task, used to suppress
        // sibling alarms that come due at the same moment.
        let mut last_fire_ts: HashMap<String, i64> = HashMap::new();
        // Start muted
        let mut alarms_enabled = false;
        let mut last_sync_request = Instant::now() - Duration::from_secs(60);

        loop {
            let now = Utc::now();
            let mut next_wake_ts: Option<i64> = None;
            let mut active_alarm_keys = HashSet::new();
            let mut ready_to_fire = Vec::new();
            // Set when location reminders exist, so the actor wakes
            // periodically to evaluate them against the device position.
            let mut has_location_alarms = false;

            // Only check for alarms if enabled
            if alarms_enabled {
                for task in &tasks {
                    if task.status.is_done() || task.status == crate::model::TaskStatus::InProcess {
                        continue;
                    }
                    if crate::storage::is_system_calendar(&task.calendar_href) {
                        continue;
                    }

                    // Skip tasks whose current stored occurrence was completed
                    // (a done history snapshot exists) — e.g. marked done on
                    // another device while this machine slept. History
                    // snapshots sync as new uids, so they are present even
                    // when the master task itself has not advanced locally.
                    let occurrence_ts = task
                        .due
                        .as_ref()
                        .map(|d| d.to_utc_with_default_time(default_time))
                        .or_else(|| {
                            task.dtstart
                                .as_ref()
                                .map(|d| d.to_utc_with_default_time(default_time))
                        });
                    if let Some(ts) = occurrence_ts
                        && tasks
                            .iter()
                            .any(|t| t.is_history_of_occurrence_at(&task.uid, ts, default_time))
                    {
                        continue;
                    }

                    // Collect explicit alarms + Implicit alarms (if enabled and no explicit exist)
                    let mut check_list = Vec::new();

                    // 1. Explicit Alarms
                    for alarm in &task.alarms {
                        // Snoozed alarms are active alarms that need to fire.
                        if alarm.acknowledged.is_none() {
                            check_list.push((alarm.clone(), false));
                        }
                    }

                    // 2. Implicit Alarms (Auto-Reminders)
                    // Only if enabled AND the task doesn't already have an alarm covering this specific moment.
                    if config.auto_reminders && !task.is_journal {
                        let triggers = [
                            (task.due.as_ref(), "due", "alarm_due_now"),
                            (task.dtstart.as_ref(), "start", "alarm_task_starting"),
                        ];
                        for (date_opt, type_key, desc_key) in triggers {
                            if let Some(d) = date_opt {
                                let trigger_dt = d.to_utc_with_default_time(default_time);

                                // Don't fire if ANY alarm (even acknowledged/dismissed) exists for this exact time.
                                // This prevents firing on restart after dismissal.
                                if !task.has_alarm_at(trigger_dt, default_time) {
                                    // Encode the timestamp into the UID so the UI knows exactly what time to write back
                                    let ts_str = trigger_dt.to_rfc3339();
                                    let implicit_alarm = Alarm {
                                        uid: format!(
                                            "implicit_{}:|{}|{}",
                                            type_key, ts_str, task.uid
                                        ),
                                        action: "DISPLAY".to_string(),
                                        trigger: AlarmTrigger::Absolute(trigger_dt),
                                        description: Some(rust_i18n::t!(desc_key).to_string()),
                                        acknowledged: None,
                                        related_to_uid: None,
                                        relation_type: None,
                                    };
                                    check_list.push((implicit_alarm, true));
                                }
                            }
                        }
                    }

                    // Process collected alarms
                    for (alarm, is_implicit) in check_list {
                        // Use synthetic UID for implicit history key
                        let history_key = if is_implicit {
                            alarm.uid.clone()
                        } else {
                            format!("{}:{}", task.uid, alarm.uid)
                        };

                        active_alarm_keys.insert(history_key.clone());

                        let trigger_dt = match alarm.trigger {
                            AlarmTrigger::Absolute(dt) => dt,
                            AlarmTrigger::Relative(mins) => {
                                let Some(anchor) = task.relative_alarm_anchor(default_time) else {
                                    continue;
                                };
                                anchor + chrono::Duration::minutes(mins as i64)
                            }
                            // Location reminders have no wall-clock trigger;
                            // they are evaluated separately below against the
                            // device position.
                            AlarmTrigger::Location { .. } => continue,
                        };

                        let timestamp = trigger_dt.timestamp();

                        if timestamp <= now.timestamp() {
                            if (now.timestamp() - timestamp) < ALARM_FIRE_GRACE_SECS
                                && !fired_history.contains_key(&history_key)
                            {
                                ready_to_fire.push((
                                    task.clone(),
                                    alarm.clone(),
                                    is_implicit,
                                    history_key.clone(),
                                    timestamp,
                                ));
                            }
                        } else {
                            match next_wake_ts {
                                None => next_wake_ts = Some(timestamp),
                                Some(t) if timestamp < t => next_wake_ts = Some(timestamp),
                                _ => {}
                            }
                        }
                    }
                }

                fired_history.retain(|k, _| active_alarm_keys.contains(k));

                // Location reminders: evaluate against the device position
                // (the current-location pointer, SPECS 2.6). The config is
                // reloaded each pass (cached) so pointer changes take effect
                // without restarting the actor.
                let location_cfg = Config::load(&ctx).unwrap_or_default();
                let entries = crate::alarm_index::location_entries_from_slice(
                    &tasks,
                    &location_cfg.disabled_calendars,
                );
                has_location_alarms = !entries.is_empty();
                if has_location_alarms {
                    let position = crate::model::resolve_current_position(
                        location_cfg.current_location.as_deref(),
                        &location_cfg.tag_aliases,
                    );
                    if let Some((lat, lon)) = position {
                        let coords = crate::model::parser::location_coords_from_aliases(
                            &location_cfg.tag_aliases,
                        );
                        let eval = crate::alarm_index::LocationEval {
                            coords: &coords,
                            default_radius_m: location_cfg.default_location_radius_m,
                            now,
                        };
                        let mut state = crate::alarm_index::load_location_state(&ctx);
                        let before = state.clone();
                        let fired = crate::alarm_index::evaluate_location_alarms(
                            &entries, &eval, lat, lon, &mut state,
                        );
                        if state != before {
                            crate::alarm_index::save_location_state(&ctx, &state);
                        }
                        if !fired.is_empty() {
                            // Cross-process claim, like time-based alarms:
                            // exactly one cfait process notifies per transition.
                            let keys: Vec<String> = fired
                                .iter()
                                .map(|e| format!("{}:{}", e.task_uid, e.alarm_uid))
                                .collect();
                            let claimed = claim_alarm_keys(&ctx, &keys);
                            for entry in fired {
                                let key = format!("{}:{}", entry.task_uid, entry.alarm_uid);
                                if !claimed.contains(&key) {
                                    continue;
                                }
                                if let Some(ui_tx) = &ui_sender {
                                    let _ = ui_tx
                                        .send(AlarmMessage::Fire(
                                            entry.task_uid.clone(),
                                            entry.alarm_uid.clone(),
                                        ))
                                        .await;
                                }
                                #[cfg(not(target_os = "android"))]
                                {
                                    // Inline `geo:lat,lon` pseudo-locations
                                    // display as bare coordinates (mobile parity).
                                    let locs = entry
                                        .locations
                                        .iter()
                                        .map(|l| l.strip_prefix("geo:").unwrap_or(l))
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    let body = if entry.event == "leave" {
                                        rust_i18n::t!("alarm_leaving_location", location = locs)
                                            .to_string()
                                    } else {
                                        rust_i18n::t!("alarm_at_location", location = locs)
                                            .to_string()
                                    };
                                    send_os_notification(
                                        entry.task_title.clone(),
                                        body,
                                        entry.task_uid.clone(),
                                        &ui_sender,
                                    );
                                }
                            }
                            continue; // Re-evaluate after firing
                        }
                    }
                }
            }

            if !ready_to_fire.is_empty() {
                // Try to sync before firing
                if last_sync_request.elapsed() > Duration::from_secs(15) {
                    if let Some(ui_tx) = &ui_sender {
                        let _ = ui_tx.send(AlarmMessage::TriggerSync).await;
                    }
                    last_sync_request = Instant::now();

                    // Wait up to 3 seconds for an UpdateTasks event
                    let timeout_deadline = Instant::now() + Duration::from_secs(3);
                    tokio::select! {
                        msg = rx.recv() => {
                            match msg {
                                Some(SystemEvent::UpdateTasks(new_list)) => { tasks = new_list; }
                                Some(SystemEvent::EnableAlarms) => { alarms_enabled = true; }
                                None => break,
                            }
                            continue; // Re-evaluate ready_to_fire with updated tasks
                        }
                        _ = sleep_until(timeout_deadline) => {
                            // Timeout reached, proceed to fire
                        }
                    }
                }

                // One notification per task per moment: alarms of the same task
                // that trigger within 60s of each other (an explicit reminder
                // plus the implicit "due now", or two snooze chains of the same
                // reminder) count as one. The earliest fires; the rest are
                // marked as fired so they cannot re-fire, and die naturally
                // once their trigger ages out of the firing window.
                ready_to_fire.sort_by_key(|entry| entry.4);
                let fire_flags = select_fires(
                    &ready_to_fire
                        .iter()
                        .map(|(task, _alarm, _implicit, _key, ts)| (task.uid.clone(), *ts))
                        .collect::<Vec<_>>(),
                    &last_fire_ts,
                );
                // Cross-process claim: alarm_history.json is the shared source
                // of truth, so two cfait processes on this machine (e.g. GUI +
                // TUI) evaluating the same shared task state cannot both fire
                // the same alarm. The read-check-write is atomic under the
                // file lock; only claimed keys may fire.
                let claim_keys: Vec<String> =
                    ready_to_fire.iter().map(|entry| entry.3.clone()).collect();
                let claimed = claim_alarm_keys(&ctx, &claim_keys);
                for ((task, alarm, _is_implicit, history_key, timestamp), fire) in
                    ready_to_fire.into_iter().zip(fire_flags)
                {
                    // Suppressed and already-claimed alarms are recorded as
                    // fired so they cannot re-fire later in the window.
                    fired_history.insert(history_key.clone(), now.timestamp());
                    if !fire {
                        log::debug!(
                            "Suppressed alarm {} of task {}: triggered within 60s of a recent fire",
                            alarm.uid,
                            task.uid
                        );
                        continue;
                    }
                    if !claimed.contains(&history_key) {
                        log::debug!(
                            "Alarm {} of task {} was already fired by another process",
                            alarm.uid,
                            task.uid
                        );
                        continue;
                    }
                    last_fire_ts.insert(task.uid.clone(), timestamp);

                    // In-app notifications are per-window and always sent, for
                    // both explicit and implicit (auto-reminder) alarms.
                    if let Some(ui_tx) = &ui_sender {
                        let _ = ui_tx
                            .send(AlarmMessage::Fire(task.uid.clone(), alarm.uid.clone()))
                            .await;
                    }

                    #[cfg(not(target_os = "android"))]
                    send_os_notification(
                        task.summary.clone(),
                        alarm
                            .description
                            .clone()
                            .unwrap_or_else(|| rust_i18n::t!("reminder").to_string()),
                        task.uid.clone(),
                        &ui_sender,
                    );
                }
                // claim_alarm_keys already persisted the history under the
                // file lock; rewriting the in-memory map here could drop
                // entries another process claimed since our startup load.
                continue; // Re-evaluate after firing to get next_wake_ts correct
            }

            // Location reminders need periodic re-evaluation (the device
            // position can change at any time), so cap the sleep at the
            // evaluation interval when any exist. A capped wake is not a
            // time-alarm wake: it must not trigger the pre-fire sync.
            let mut wake_is_time_alarm = next_wake_ts.is_some();
            if alarms_enabled && has_location_alarms {
                let periodic = now.timestamp() + LOCATION_EVAL_INTERVAL_SECS;
                if next_wake_ts.is_none_or(|t| t > periodic) {
                    next_wake_ts = Some(periodic);
                    wake_is_time_alarm = false;
                }
            }

            if let Some(target_ts) = next_wake_ts {
                if !alarms_enabled {
                    match rx.recv().await {
                        Some(SystemEvent::UpdateTasks(new_list)) => {
                            tasks = new_list;
                        }
                        Some(SystemEvent::EnableAlarms) => {
                            alarms_enabled = true;
                        }
                        None => break,
                    }
                } else {
                    let seconds_until = target_ts - now.timestamp();

                    if seconds_until > 15 {
                        // Only real time-alarm wakes pre-sync; periodic
                        // location-evaluation wakes sleep out the full interval.
                        let sync_ts = if wake_is_time_alarm {
                            target_ts - 15
                        } else {
                            target_ts
                        };
                        let duration =
                            Duration::from_secs((sync_ts - now.timestamp()).max(0) as u64);
                        let deadline = Instant::now() + duration;

                        tokio::select! {
                            _ = sleep_until(deadline) => {
                                if wake_is_time_alarm
                                    && last_sync_request.elapsed() > Duration::from_secs(15)
                                {
                                    if let Some(ui_tx) = &ui_sender {
                                        let _ = ui_tx.send(AlarmMessage::TriggerSync).await;
                                    }
                                    last_sync_request = Instant::now();
                                }
                            }
                            msg = rx.recv() => {
                                match msg {
                                    Some(SystemEvent::UpdateTasks(new_list)) => { tasks = new_list; }
                                    Some(SystemEvent::EnableAlarms) => { alarms_enabled = true; }
                                    None => break,
                                }
                            }
                        }
                    } else {
                        let duration = Duration::from_secs(seconds_until.max(0) as u64);
                        let deadline = Instant::now() + duration;

                        tokio::select! {
                            _ = sleep_until(deadline) => {}
                            msg = rx.recv() => {
                                match msg {
                                    Some(SystemEvent::UpdateTasks(new_list)) => { tasks = new_list; }
                                    Some(SystemEvent::EnableAlarms) => { alarms_enabled = true; }
                                    None => break,
                                }
                            }
                        }
                    }
                }
            } else {
                match rx.recv().await {
                    Some(SystemEvent::UpdateTasks(new_list)) => {
                        tasks = new_list;
                    }
                    Some(SystemEvent::EnableAlarms) => {
                        alarms_enabled = true;
                    }
                    None => break,
                }
            }
        }
    });

    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::TestContext;

    #[test]
    fn fire_grace_window_is_unified_and_retention_covers_it() {
        // The whole point of the shared constant: every client uses it, and
        // history retention must outlive it so an alarm cannot re-fire inside
        // its own grace window after its record expired.
        assert_eq!(ALARM_FIRE_GRACE_SECS, 2 * 60 * 60);
        const { assert!(ALARM_HISTORY_RETENTION_SECS >= ALARM_FIRE_GRACE_SECS) };
    }

    #[test]
    fn claim_alarm_keys_is_atomic_across_processes() {
        let ctx = TestContext::new();
        let keys = vec!["task-1:alarm-1".to_string(), "task-2:alarm-1".to_string()];

        // First process claims both keys.
        let first = claim_alarm_keys(&ctx, &keys);
        assert_eq!(first.len(), 2, "first claim wins every fresh key");

        // A second process (fresh in-memory state, same shared file) wins
        // nothing — this is what prevents GUI+TUI double-firing.
        let second = claim_alarm_keys(&ctx, &keys);
        assert!(
            second.is_empty(),
            "an already-claimed key must not be claimable by another process"
        );

        // The claims persisted to the shared file.
        let history = load_alarm_history(&ctx);
        assert_eq!(history.len(), 2);
    }

    #[test]
    fn claim_alarm_keys_ignores_expired_records() {
        let ctx = TestContext::new();
        let key = "task-1:alarm-1".to_string();

        // Seed an expired record directly in the file.
        let mut history = HashMap::new();
        history.insert(
            key.clone(),
            Utc::now().timestamp() - ALARM_HISTORY_RETENTION_SECS - 60,
        );
        save_alarm_history(&ctx, &history);

        let claimed = claim_alarm_keys(&ctx, std::slice::from_ref(&key));
        assert!(
            claimed.contains(&key),
            "a record older than the retention window must not block a fresh claim"
        );
    }

    #[test]
    fn alarm_history_roundtrip() {
        let ctx = TestContext::new();
        assert!(load_alarm_history(&ctx).is_empty());

        let mut history = HashMap::new();
        history.insert(
            "implicit_due:|2026-09-30T08:00:00+00:00|task-1".to_string(),
            Utc::now().timestamp(),
        );
        save_alarm_history(&ctx, &history);

        let loaded = load_alarm_history(&ctx);
        assert_eq!(loaded.len(), 1);
        assert!(loaded.contains_key("implicit_due:|2026-09-30T08:00:00+00:00|task-1"));
    }

    #[test]
    fn alarm_history_prunes_stale_entries() {
        let ctx = TestContext::new();
        let now = Utc::now().timestamp();
        let mut history = HashMap::new();
        history.insert("fresh".to_string(), now);
        history.insert("stale".to_string(), now - 90_000); // > 24h
        save_alarm_history(&ctx, &history);

        let loaded = load_alarm_history(&ctx);
        assert!(loaded.contains_key("fresh"));
        assert!(!loaded.contains_key("stale"));
    }

    #[test]
    fn alarm_history_tolerates_corrupt_file() {
        let ctx = TestContext::new();
        let dir = ctx.get_data_dir().unwrap();
        std::fs::write(dir.join(ALARM_HISTORY_FILE), "not json").unwrap();
        assert!(load_alarm_history(&ctx).is_empty());
    }

    #[test]
    fn select_fires_suppresses_same_moment_siblings() {
        let t = 1_700_000_000;
        let entries = vec![
            ("task-a".to_string(), t),
            ("task-a".to_string(), t + 6),
            ("task-b".to_string(), t + 3),
        ];
        let flags = select_fires(&entries, &HashMap::new());
        assert_eq!(flags, vec![true, false, true]);
    }

    #[test]
    fn select_fires_allows_distinct_moments() {
        let t = 1_700_000_000;
        let entries = vec![("task-a".to_string(), t), ("task-a".to_string(), t + 120)];
        let flags = select_fires(&entries, &HashMap::new());
        assert_eq!(flags, vec![true, true]);
    }

    #[test]
    fn select_fires_considers_previous_cycle_fires() {
        let t = 1_700_000_000;
        let mut last = HashMap::new();
        last.insert("task-a".to_string(), t);
        let entries = vec![("task-a".to_string(), t + 6)];
        let flags = select_fires(&entries, &last);
        assert_eq!(flags, vec![false]);
    }
}
