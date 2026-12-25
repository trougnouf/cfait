// SPDX-License-Identifier: GPL-3.0-or-later
/* File: cfait/src/storage.rs
 *
 * Manages local file storage for tasks and calendars.
 *
 * Refactored to require an explicit `AppContext` for all filesystem operations.
 * This removes hidden global state and makes the module testable and re-entrant.
 */
use crate::context::AppContext;
use crate::model::{CalendarListEntry, IcsAdapter, Task};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "android"))]
use fs2::FileExt;
#[cfg(target_os = "android")]
use std::sync::Arc;

pub const LOCAL_CALENDAR_HREF: &str = "local://default";
pub const LOCAL_CALENDAR_NAME: &str = "Local";
pub const LOCAL_TRASH_HREF: &str = "local://trash";
pub const LOCAL_RECOVERY_HREF: &str = "local://recovery";
pub const LOCAL_REGISTRY_FILENAME: &str = "local_calendars.json";
const LOCAL_STORAGE_VERSION: u32 = 10;

/// System calendars (trash and recovery) are internal bookkeeping collections:
/// they are never user-visible, never synced, and never valid write targets.
pub fn is_system_calendar(href: &str) -> bool {
    href == LOCAL_TRASH_HREF || href == LOCAL_RECOVERY_HREF
}

/// A write target pointing at a system calendar is redirected to the default
/// local calendar, since trash and recovery are managed internally.
pub fn safe_target_href(href: &str) -> &str {
    if is_system_calendar(href) {
        LOCAL_CALENDAR_HREF
    } else {
        href
    }
}

/// Files this process recently wrote via `atomic_write`, with the write time.
/// Used to suppress watcher events caused by our own persistence, so only
/// genuinely external changes trigger a reload.
static RECENT_LOCAL_WRITES: OnceLock<Mutex<HashMap<PathBuf, Instant>>> = OnceLock::new();

/// How long a recorded write suppresses watcher events for its path.
const WRITE_SUPPRESSION_WINDOW: Duration = Duration::from_millis(500);

fn recent_local_writes() -> &'static Mutex<HashMap<PathBuf, Instant>> {
    RECENT_LOCAL_WRITES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn record_local_write(path: &Path) {
    let mut map = recent_local_writes().lock().unwrap();
    // Drop stale entries so the map stays bounded.
    let cutoff = Instant::now()
        .checked_sub(WRITE_SUPPRESSION_WINDOW)
        .unwrap_or(Instant::now());
    map.retain(|_, at| *at > cutoff);
    map.insert(path.to_path_buf(), Instant::now());
}

/// Returns true if `path` was written by this process within the suppression
/// window. The record is NOT consumed: a single `atomic_write` rename makes
/// notify emit several events for the same final path (the rename "to" plus a
/// combined rename event), and every one of them must be suppressed. The
/// window is short, so the only thing this can miss is a genuine external
/// write to the very same file within the window of our own write; the next
/// change is still picked up.
pub fn is_suppressed_local_write(path: &Path) -> bool {
    let map = recent_local_writes().lock().unwrap();
    let fresh_until = Instant::now()
        .checked_sub(WRITE_SUPPRESSION_WINDOW)
        .unwrap_or(Instant::now());
    map.get(path).is_some_and(|at| *at > fresh_until)
}

#[derive(Serialize, Deserialize)]
struct LocalStorageData {
    #[serde(default)]
    version: u32,
    tasks: Vec<Task>,
}

#[cfg(target_os = "android")]
static ANDROID_FILE_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
static LOAD_STATE_MAP: OnceLock<Mutex<HashMap<String, LoadState>>> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadState {
    Uninitialized,
    Success,
    Failed,
}

impl LoadState {
    fn get(href: &str) -> LoadState {
        let map = LOAD_STATE_MAP.get_or_init(|| Mutex::new(HashMap::new()));
        *map.lock()
            .unwrap()
            .get(href)
            .unwrap_or(&LoadState::Uninitialized)
    }

    fn set(href: &str, state: LoadState) {
        let map = LOAD_STATE_MAP.get_or_init(|| Mutex::new(HashMap::new()));
        map.lock().unwrap().insert(href.to_string(), state);
    }
}

pub struct LocalCalendarRegistry;

impl LocalCalendarRegistry {
    fn get_path(ctx: &dyn AppContext) -> Option<PathBuf> {
        ctx.get_data_dir()
            .ok()
            .map(|p| p.join(LOCAL_REGISTRY_FILENAME))
    }

    /// Load all local calendars from the registry using an explicit context.
    pub fn load(ctx: &dyn AppContext) -> Result<Vec<CalendarListEntry>> {
        let mut cals = vec![];

        let default_cal = CalendarListEntry {
            name: LOCAL_CALENDAR_NAME.to_string(),
            href: LOCAL_CALENDAR_HREF.to_string(),
            color: None,
            supports_vjournal: Some(true),
            supports_vevent: Some(true),
        };

        if let Some(path) = Self::get_path(ctx)
            && path.exists()
            && let Ok(content) = LocalStorage::with_lock(&path, || Ok(fs::read_to_string(&path)?))
            && let Ok(registry) = serde_json::from_str::<Vec<CalendarListEntry>>(&content)
        {
            cals = registry;
        }

        if !cals.iter().any(|c| c.href == LOCAL_CALENDAR_HREF) {
            cals.insert(0, default_cal);
        }

        Ok(cals)
    }

    /// Save all local calendars to the registry using an explicit context.
    pub fn save(ctx: &dyn AppContext, calendars: &[CalendarListEntry]) -> Result<()> {
        if let Some(path) = Self::get_path(ctx) {
            LocalStorage::with_lock(&path, || {
                let json = serde_json::to_string(calendars)?;
                LocalStorage::atomic_write(&path, json)?;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Ensures the "Trash" calendar exists in the registry.
    /// Returns true if it was created, false if it already existed.
    pub fn ensure_trash_calendar_exists(ctx: &dyn AppContext) -> Result<bool> {
        let mut locals = Self::load(ctx)?;
        if !locals.iter().any(|c| c.href == LOCAL_TRASH_HREF) {
            locals.push(CalendarListEntry {
                name: "Trash".to_string(),
                href: LOCAL_TRASH_HREF.to_string(),
                // Use a distinctive color (Gray)
                color: Some("#808080".to_string()),
                supports_vjournal: Some(true),
                supports_vevent: Some(true),
            });
            Self::save(ctx, &locals)?;
            return Ok(true);
        }
        Ok(false)
    }
}

pub struct LocalStorage;

impl LocalStorage {
    pub fn get_path_for_href(ctx: &dyn AppContext, href: &str) -> Option<PathBuf> {
        if href == LOCAL_CALENDAR_HREF {
            return ctx.get_local_task_path();
        } else if href.starts_with("local://") {
            let id = href.trim_start_matches("local://");
            let safe_id: String = id
                .chars()
                .filter(|c| c.is_alphanumeric() || *c == '-')
                .collect();
            return ctx
                .get_data_dir()
                .ok()
                .map(|p| p.join(format!("local_{}.json", safe_id)));
        }
        None
    }

    /// Parses tasks from an ICS string without writing to storage.
    /// Returns the parsed tasks with their calendar_href set to the given value.
    pub fn parse_ics(calendar_href: &str, ics_content: &str) -> Result<Vec<Task>> {
        let mut imported_tasks = Vec::new();
        // Normalize line endings to \r\n for consistent parsing
        let normalized_content = ics_content.replace("\r\n", "\n").replace('\n', "\r\n");

        // Split by VTODO and VJOURNAL blocks and parse each. Markers are only
        // matched at the start of a line: a property value may legally contain
        // the marker text (e.g. a description quoting iCalendar syntax), but
        // raw newlines inside values are forbidden by RFC 5545, so a marker at
        // column 0 is always a real component boundary.
        for (begin_marker, end_marker) in [
            ("BEGIN:VTODO", "END:VTODO"),
            ("BEGIN:VJOURNAL", "END:VJOURNAL"),
        ] {
            let begin_sep = format!("\r\n{begin_marker}");
            let end_sep = format!("\r\n{end_marker}");

            let mut components: Vec<&str> = Vec::new();
            if let Some(rest) = normalized_content.strip_prefix(begin_marker) {
                components.push(rest);
            }
            components.extend(normalized_content.split(&begin_sep).skip(1));

            for component in components {
                // Extract just the component content (everything up to and including
                // the end marker, which must sit at the start of a line)
                let comp_end = if let Some(pos) = component.find(&end_sep) {
                    pos + end_sep.len()
                } else if component.ends_with(end_marker) {
                    component.len()
                } else {
                    continue;
                };
                let comp_content = &component[..comp_end];

                // Reconstruct a valid component block
                let comp = format!("{begin_marker}{comp_content}");

                // Always wrap in a proper VCALENDAR for parsing
                let full_ics = format!(
                    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//cfait//cfait//EN\r\n{}\r\nEND:VCALENDAR",
                    comp
                );
                if let Ok(task) = IcsAdapter::from_ics(
                    &full_ics,
                    String::new(),
                    format!("{}.ics", uuid::Uuid::new_v4()),
                    calendar_href.to_string(),
                ) {
                    imported_tasks.push(task);
                }
            }
        }

        if imported_tasks.is_empty() {
            anyhow::bail!("No valid tasks found in ICS file");
        }

        Ok(imported_tasks)
    }

    /// Imports tasks from an ICS string and merges them into the specified calendar.
    /// Returns the number of tasks successfully imported.
    pub fn import_from_ics(
        ctx: &dyn AppContext,
        calendar_href: &str,
        ics_content: &str,
    ) -> Result<usize> {
        Self::import_from_ics_with(ctx, calendar_href, ics_content, false)
    }

    /// Like [`Self::import_from_ics`], but with `with_timestamps` the source
    /// `CREATED` / `LAST-MODIFIED` are backfilled from `DTSTAMP` when missing so
    /// imported created/modified times survive ICS serialization and sync.
    pub fn import_from_ics_with(
        ctx: &dyn AppContext,
        calendar_href: &str,
        ics_content: &str,
        with_timestamps: bool,
    ) -> Result<usize> {
        // Prevent writing to trash or recovery calendars - redirect to default
        let calendar_href = safe_target_href(calendar_href);

        let mut imported_tasks = Self::parse_ics(calendar_href, ics_content)?;
        if with_timestamps {
            for t in &mut imported_tasks {
                t.backfill_timestamps_from_dtstamp();
            }
        }
        let count = imported_tasks.len();

        // Safely upsert tasks using the unified lock
        Self::modify_for_href(ctx, calendar_href, |existing_tasks| {
            for imported in imported_tasks {
                if let Some(idx) = existing_tasks.iter().position(|t| t.uid == imported.uid) {
                    existing_tasks[idx] = imported;
                } else {
                    existing_tasks.push(imported);
                }
            }
        })?;

        Ok(count)
    }

    pub fn to_ics_string(tasks: &[Task]) -> Result<String, String> {
        let mut output =
            String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Cfait//Export//EN\r\n");
        for task in tasks {
            let full_ics = IcsAdapter::to_ics(task)?;
            // Extract VTODO or VJOURNAL component depending on task type
            let (begin_marker, end_marker) = if task.is_journal {
                ("BEGIN:VJOURNAL", "END:VJOURNAL")
            } else {
                ("BEGIN:VTODO", "END:VTODO")
            };
            if let Some(start) = full_ics.find(begin_marker)
                && let Some(end_idx) = full_ics.rfind(end_marker)
                && end_idx >= start
            {
                let component = &full_ics[start..end_idx + end_marker.len()];
                output.push_str(component);
                output.push_str("\r\n");
            }
        }
        output.push_str("END:VCALENDAR");
        Ok(output)
    }

    #[cfg(not(target_os = "android"))]
    fn get_lock_path(file_path: &Path) -> PathBuf {
        let mut lock_path = file_path.to_path_buf();
        if let Some(ext) = lock_path.extension() {
            let mut new_ext = ext.to_os_string();
            new_ext.push(".lock");
            lock_path.set_extension(new_ext);
        } else {
            lock_path.set_extension("lock");
        }
        lock_path
    }

    #[cfg(not(target_os = "android"))]
    pub fn with_lock<F, T>(file_path: &Path, f: F) -> Result<T>
    where
        F: FnOnce() -> Result<T>,
    {
        let lock_path = Self::get_lock_path(file_path);
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        file.lock_exclusive()?;
        let result = f();
        file.unlock()?;
        result
    }

    #[cfg(target_os = "android")]
    pub fn with_lock<F, T>(file_path: &Path, f: F) -> Result<T>
    where
        F: FnOnce() -> Result<T>,
    {
        let map_mutex = ANDROID_FILE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
        let key = file_path.canonicalize().unwrap_or(file_path.to_path_buf());
        let file_mutex = {
            let mut map = map_mutex.lock().unwrap();
            map.entry(key)
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _guard = file_mutex.lock().unwrap();
        f()
    }

    pub fn atomic_write<P: AsRef<Path>, C: AsRef<[u8]>>(path: P, contents: C) -> Result<()> {
        let path = path.as_ref();
        let tmp_path = path.with_extension("tmp");

        // Safely write and flush to physical disk before renaming
        let mut file = fs::File::create(&tmp_path)?;
        use std::io::Write;
        file.write_all(contents.as_ref())?;
        file.sync_all()?;

        // Record the write BEFORE the rename: the rename is what generates the
        // watcher event on the final path, so the suppression must already be in
        // place when that event is delivered. Recording after the rename lets a
        // racing notify thread see the path as unrecorded and treat our own
        // persistence as an external change.
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.ends_with(".json")
            && name != "alarm_index.json"
        {
            record_local_write(path);
        }

        fs::rename(tmp_path, path)?;
        Ok(())
    }

    /// Load tasks from a specific file path (Internal, assumes lock is held)
    fn load_internal(path: &Path, _href: &str) -> Result<(Vec<Task>, bool)> {
        let json = fs::read_to_string(path)?;
        let (mut tasks, mut needs_save) =
            if let Ok(data) = serde_json::from_str::<LocalStorageData>(&json) {
                if data.version == LOCAL_STORAGE_VERSION {
                    (data.tasks, false)
                } else {
                    (Self::migrate_to_current(data.version, &json)?, true)
                }
            } else {
                (Self::migrate_v1_to_v2(&json)?, true)
            };

        // Safely catch corrupted UIDs (e.g. from manual user edits to local.json)
        for t in tasks.iter_mut() {
            if t.uid.trim().is_empty() {
                t.uid = uuid::Uuid::new_v4().to_string();
                needs_save = true;
            }
        }

        // Invariant: journals are never notes. Clean legacy flags on load.
        for t in tasks.iter_mut() {
            if t.is_journal && t.is_note {
                t.is_note = false;
                needs_save = true;
            }
        }

        // DEDUPLICATION FIX
        let len_before = tasks.len();
        let mut uid_to_index = HashMap::new();
        for (i, t) in tasks.iter().enumerate() {
            uid_to_index.insert(t.uid.clone(), i);
        }

        if uid_to_index.len() < len_before {
            let mut indices: Vec<usize> = uid_to_index.into_values().collect();
            indices.sort_unstable();

            let mut deduped = Vec::with_capacity(indices.len());
            for i in indices {
                deduped.push(tasks[i].clone());
            }
            tasks = deduped;
            needs_save = true;
        }

        Ok((tasks, needs_save))
    }

    /// Save tasks to a specific file path (Internal, assumes lock is held)
    fn save_internal(path: &Path, tasks: &[Task]) -> Result<()> {
        let data = LocalStorageData {
            version: LOCAL_STORAGE_VERSION,
            tasks: tasks.to_vec(),
        };
        let json = serde_json::to_string(&data)?;
        Self::atomic_write(path, json)
    }

    /// Load tasks from a specific file path
    fn load_from_path(path: &Path, href: &str) -> Result<Vec<Task>> {
        if !path.exists() {
            LoadState::set(href, LoadState::Success);
            return Ok(vec![]);
        }
        let result = Self::with_lock(path, || {
            let (tasks, needs_save) = Self::load_internal(path, href)?;
            if needs_save {
                Self::save_internal(path, &tasks)?;
            }
            Ok(tasks)
        });
        match &result {
            Ok(_) => LoadState::set(href, LoadState::Success),
            Err(_) => LoadState::set(href, LoadState::Failed),
        }
        result
    }

    fn save_to_path(path: &Path, href: &str, tasks: &[Task]) -> Result<()> {
        if !Self::can_save_href(href) {
            return Err(anyhow::anyhow!(
                "Cannot save {}: previous load failed.",
                href
            ));
        }
        Self::with_lock(path, || Self::save_internal(path, tasks))
    }

    /// Safely modifies a local collection using a Read-Modify-Write pattern under a single file lock.
    /// This prevents multiple concurrent UI instances from clobbering each other's local updates.
    pub fn modify_for_href<F>(ctx: &dyn AppContext, href: &str, f: F) -> Result<()>
    where
        F: FnOnce(&mut Vec<Task>),
    {
        if !Self::can_save_href(href) {
            return Err(anyhow::anyhow!(
                "Cannot modify {}: previous load failed.",
                href
            ));
        }
        if let Some(path) = Self::get_path_for_href(ctx, href) {
            Self::with_lock(&path, || {
                let mut tasks = if path.exists() {
                    let (t, _) = Self::load_internal(&path, href)?;
                    t
                } else {
                    vec![]
                };
                f(&mut tasks);
                Self::save_internal(&path, &tasks)?;
                Ok(())
            })
        } else {
            Err(anyhow::anyhow!("Invalid local href: {}", href))
        }
    }

    pub fn load_for_href(ctx: &dyn AppContext, href: &str) -> Result<Vec<Task>> {
        if let Some(path) = Self::get_path_for_href(ctx, href) {
            Self::load_from_path(&path, href)
        } else {
            Ok(vec![])
        }
    }

    pub fn save_for_href(ctx: &dyn AppContext, href: &str, tasks: &[Task]) -> Result<()> {
        if let Some(path) = Self::get_path_for_href(ctx, href) {
            Self::save_to_path(&path, href, tasks)
        } else {
            Err(anyhow::anyhow!("Invalid local href: {}", href))
        }
    }

    pub fn can_save_href(href: &str) -> bool {
        match LoadState::get(href) {
            LoadState::Uninitialized | LoadState::Success => true,
            LoadState::Failed => false,
        }
    }

    fn migrate_v1_to_v2(json: &str) -> Result<Vec<Task>> {
        serde_json::from_str::<Vec<Task>>(json)
            .map_err(|e| anyhow::anyhow!("Failed to migrate v1 to v2: {}", e))
    }

    fn migrate_to_current(old_version: u32, json: &str) -> Result<Vec<Task>> {
        if old_version > LOCAL_STORAGE_VERSION {
            return Err(anyhow::anyhow!("Local storage version too new"));
        }
        let tasks = match old_version {
            0 | 1 => Self::migrate_v1_to_v2(json)?,
            2..=9 => {
                let data: LocalStorageData = serde_json::from_str(json)?;
                data.tasks
            }
            _ => return Err(anyhow::anyhow!("Unknown version {}", old_version)),
        };
        Ok(tasks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_previous_versions_are_handled() {
        // Ensure every version up to LOCAL_STORAGE_VERSION - 1 is explicitly handled
        // in migrate_to_current and does not hit the "Unknown version" catch-all.
        for v in 0..LOCAL_STORAGE_VERSION {
            // Pass an invalid JSON string to trigger a parse error. The parse error
            // will only be reached if the version is correctly matched.
            let res = LocalStorage::migrate_to_current(v, "invalid_json");

            if let Err(e) = res {
                let err_msg = e.to_string();
                assert!(
                    !err_msg.contains("Unknown version"),
                    "Version {} is not handled by migrate_to_current! Please update the match statement.",
                    v
                );
            } else {
                panic!(
                    "Expected a parse error for version {}, but migration somehow succeeded.",
                    v
                );
            }
        }
    }
}

#[cfg(not(target_os = "android"))]
pub struct DaemonLock {
    _file: std::fs::File,
}

#[cfg(not(target_os = "android"))]
pub struct PresenceLock {
    _file: std::fs::File,
}

#[cfg(not(target_os = "android"))]
impl PresenceLock {
    /// Acquired by UI instances and the daemon to signal they are running and
    /// capable of processing background syncs.
    pub fn acquire_shared(ctx: &dyn AppContext) -> Result<Self> {
        let path = ctx.get_data_dir()?.join("presence.lock");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;

        file.lock_shared()?;
        Ok(Self { _file: file })
    }

    /// Tests if any UI or daemon is currently holding the shared presence lock.
    pub fn is_present(ctx: &dyn AppContext) -> bool {
        let path = match ctx.get_data_dir() {
            Ok(p) => p.join("presence.lock"),
            Err(_) => return false,
        };
        if let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
        {
            match file.try_lock_exclusive() {
                Ok(_) => {
                    let _ = file.unlock();
                    false
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::PermissionDenied =>
                {
                    true
                }
                Err(_) => false,
            }
        } else {
            false
        }
    }
}

#[cfg(not(target_os = "android"))]
impl DaemonLock {
    /// Acquired by UI instances. Multiple UIs can hold this shared lock simultaneously.
    /// If the daemon is currently syncing, this blocks briefly until the daemon finishes.
    pub fn acquire_shared(ctx: &dyn AppContext) -> Result<Self> {
        let path = ctx.get_data_dir()?.join("daemon.lock");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;

        file.lock_shared()?;
        Ok(Self { _file: file })
    }

    /// Acquired by the background daemon.
    /// Returns None immediately if ANY UI instance is currently holding a shared lock.
    pub fn try_acquire_exclusive(ctx: &dyn AppContext) -> Result<Option<Self>> {
        let path = ctx.get_data_dir()?.join("daemon.lock");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;

        match file.try_lock_exclusive() {
            Ok(_) => Ok(Some(Self { _file: file })),
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                Ok(None)
            }
            Err(e) => Err(anyhow::anyhow!("Failed to acquire daemon lock: {}", e)),
        }
    }
}

#[cfg(not(target_os = "android"))]
pub struct SyncLock {
    _file: std::fs::File,
}

#[cfg(not(target_os = "android"))]
impl SyncLock {
    /// Serializes journal syncs across processes.
    ///
    /// `sync_journal` peeks the front of the journal, applies the action to
    /// the server, and only then pops it. Without cross-process serialization,
    /// two instances (e.g. TUI + GUI, or TUI + CLI) can peek the same action
    /// and apply it to the server twice.
    ///
    /// Best-effort: returns `None` if the lock is still held after `timeout`
    /// (e.g. another process is stuck on a slow network call) or cannot be
    /// created, so a sync can still proceed rather than block forever.
    pub async fn acquire(ctx: &dyn AppContext, timeout: Duration) -> Option<Self> {
        let path = match ctx.get_data_dir() {
            Ok(dir) => dir.join("sync.lock"),
            Err(_) => return None,
        };
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) => {
                log::warn!("sync lock: could not open {}: {}", path.display(), e);
                return None;
            }
        };

        let deadline = Instant::now() + timeout;
        loop {
            match file.try_lock_exclusive() {
                Ok(()) => return Some(Self { _file: file }),
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::PermissionDenied =>
                {
                    if Instant::now() >= deadline {
                        log::warn!(
                            "sync lock: still held after {}s, proceeding without it",
                            timeout.as_secs()
                        );
                        return None;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Err(e) => {
                    log::warn!("sync lock: failed to lock {}: {}", path.display(), e);
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
#[cfg(not(target_os = "android"))]
mod lock_tests {
    use super::*;
    use crate::context::TestContext;

    #[test]
    fn test_daemon_locks_shared_vs_exclusive() {
        let ctx = TestContext::new();

        // 1. Multiple shared locks are allowed (TUI & GUI open simultaneously)
        let shared1 = DaemonLock::acquire_shared(&ctx).unwrap();
        let shared2 = DaemonLock::acquire_shared(&ctx).unwrap();

        // 2. Exclusive lock should fail while shared locks are held (Daemon yields)
        let excl1 = DaemonLock::try_acquire_exclusive(&ctx).unwrap();
        assert!(
            excl1.is_none(),
            "Exclusive lock should fail when shared locks exist"
        );

        // 3. Drop all UI shared locks
        drop(shared1);
        drop(shared2);

        // 4. Exclusive lock should now succeed (Daemon syncs)
        let excl2 = DaemonLock::try_acquire_exclusive(&ctx).unwrap();
        assert!(
            excl2.is_some(),
            "Exclusive lock should succeed when no shared locks exist"
        );
    }

    #[tokio::test]
    async fn test_sync_lock_serializes_across_handles() {
        let ctx = TestContext::new();

        // 1. First acquire succeeds
        let first = SyncLock::acquire(&ctx, Duration::from_secs(5)).await;
        assert!(first.is_some(), "First sync lock should be acquired");

        // 2. Second acquire times out while the first is held
        let second = SyncLock::acquire(&ctx, Duration::from_millis(500)).await;
        assert!(second.is_none(), "Second sync lock should time out");

        // 3. After release, the lock is available again
        drop(first);
        let third = SyncLock::acquire(&ctx, Duration::from_secs(5)).await;
        assert!(
            third.is_some(),
            "Sync lock should be reacquirable after release"
        );
    }
}
