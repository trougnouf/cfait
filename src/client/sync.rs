// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/client/sync.rs
//! Journal synchronization logic for the CalDAV client.
//! This module contains the implementation for processing the offline action queue.
use crate::client::core::{HttpsClient, RustyClient, strip_host};
use crate::journal::{Action, Journal};
use crate::model::merge::three_way_merge;
use crate::model::{CalendarListEntry, IcsAdapter, PENDING_REFRESH_ETAG, Task};
use crate::storage::{LocalCalendarRegistry, LocalStorage};

use http::{Request, StatusCode};
use libdav::caldav::CalDavClient;
use libdav::dav::WebDavError;
use libdav::dav::{Delete, PutResource};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use tokio::sync::Mutex as AsyncMutex;

#[cfg(any(test, feature = "test_hooks"))]
use crate::client::core::test_hooks::TEST_FORCE_SYNC_ERROR;

static SYNC_LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();

pub fn get_sync_lock() -> &'static AsyncMutex<()> {
    SYNC_LOCK.get_or_init(|| AsyncMutex::new(()))
}

// This set encodes spaces and unsafe characters, but leaves '.' and other safe symbols alone.
const PATH_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

// --- Internal Sync Outcome Types ---
enum StepOutcome {
    Success {
        etag: Option<String>,
        href: Option<String>,
        refresh_path: Option<String>,
    },
    RetryWith(Box<Action>),
    ReplaceWith(Vec<Action>),
    Discard,
    RecoveryNeeded(String),
    ServerWins(Box<Task>),
}

struct StepResult {
    outcome: StepOutcome,
    warnings: Vec<String>,
}

/// Outcome of attempting to resolve a 412 Precondition Failed on an update.
enum ConflictResolution {
    /// A merged/normalized task was produced; retry the sync loop with this action.
    Resolved(Box<Action>, String),
    /// The 412 is spurious: the server etag still matches ours (after normalization), so
    /// the server state is unchanged and the If-Match failed only on an etag-format
    /// mismatch. The caller retries the PUT with `If-Match: *`.
    Spurious,
    /// A hard conflict that cannot be auto-resolved; create a "Conflict Copy".
    HardConflict,
    /// A transient failure (e.g., could not fetch the server version). The action stays
    /// queued so the next sync retries, instead of duplicating the task.
    RetryLater(String),
}

impl StepResult {
    fn new(outcome: StepOutcome) -> Self {
        Self {
            outcome,
            warnings: Vec::new(),
        }
    }

    fn with_warning(mut self, w: String) -> Self {
        self.warnings.push(w);
        self
    }
}

fn actions_match_identity(a: &Action, b: &Action) -> bool {
    match (a, b) {
        (Action::Create(t1), Action::Create(t2)) => t1.uid == t2.uid,
        (Action::Update(t1), Action::Update(t2)) => t1.uid == t2.uid && t1.sequence == t2.sequence,
        (Action::Delete(t1), Action::Delete(t2)) => t1.uid == t2.uid,
        (Action::Move(t1, d1), Action::Move(t2, d2)) => t1.uid == t2.uid && d1 == d2,
        _ => false,
    }
}

/// A 4xx answer means the server processed the request and rejected it
/// deterministically: replaying the same request later cannot succeed, so
/// the action is rescued (or, for deletes, discarded) instead of parking at
/// the head of the queue forever.
///
/// Excluded: 401 (credentials — retry once they change), 408/429 (the
/// server explicitly asked to retry later), 412 (conflict — resolved by
/// its own arm), 413 (payload too large — discarded). 404 only reaches this
/// classification in `handle_create` (missing calendar), where it is a
/// deterministic rejection; the update/delete handlers intercept it first.
///
/// Transient failures (network, timeouts, 5xx) are deliberately NOT
/// classified here: they keep the action queued so an offline server never
/// loses or rescues pending changes, however long the outage lasts.
fn is_deterministic_rejection(status: &StatusCode) -> bool {
    let code = status.as_u16();
    (400..=499).contains(&code)
        && code != 401
        && code != 408
        && code != 412
        && code != 413
        && code != 429
}

/// Build the `If-Match` value for conditional requests.
///
/// RFC 9110 compares `If-Match` entity-tags with the strong comparison
/// function, so a `W/`-marked etag can never match — even against itself.
/// Some servers (GMX, mail.com and the rest of the United Internet CalDAV
/// stack) hand out weak etags in PUT responses and REPORT `getetag`s while
/// rejecting the weak form in `If-Match`, which turns every conditional
/// update into a spurious 412 and, through the conflict resolution, into a
/// "Conflict Copy". Strip the weakness marker and add the quotes that are
/// part of the entity-tag syntax (RFC 9110 section 8.8.3); `*` passes
/// through untouched.
fn strong_etag(etag: &str) -> String {
    let trimmed = etag.trim();
    let bare = trimmed.strip_prefix("W/").unwrap_or(trimmed);
    if bare.is_empty() || bare == "*" || bare.starts_with('"') {
        return bare.to_string();
    }
    format!("\"{}\"", bare)
}

/// Drop the given uids from the per-calendar disk caches.
///
/// A Delete popped from the journal (successfully pushed, or discarded because
/// the server returned 404) means the task is gone from that calendar. Until
/// the next full fetch rewrites the cache, every cache-backed store rebuild
/// (GUI refresh, external-change reload, fetch-timeout fallback) would
/// otherwise resurrect the task, and edits to the resurrected copy produce
/// spurious "(Conflict Copy)" tasks when the stale etag hits the server.
fn prune_caches(
    ctx: &dyn crate::context::AppContext,
    deleted_uids_by_cal: &HashMap<String, HashSet<String>>,
) {
    for (cal_href, uids) in deleted_uids_by_cal {
        if cal_href.starts_with("local://") {
            continue;
        }
        if let Ok((tasks, token)) = crate::cache::Cache::load(ctx, cal_href)
            && tasks.iter().any(|t| uids.contains(&t.uid))
        {
            let kept: Vec<Task> = tasks
                .into_iter()
                .filter(|t| !uids.contains(&t.uid))
                .collect();
            let _ = crate::cache::Cache::save(ctx, cal_href, &kept, token);
        }
    }
}

// --- Sync Logic as RustyClient methods ---
fn fix_and_encode_path(
    client: &libdav::caldav::CalDavClient<crate::client::core::HttpsClient>,
    raw_href: &str,
    filename: Option<&str>,
) -> String {
    let mut path = crate::client::core::strip_host(raw_href);
    if let Some(idx) = path.find('?') {
        path.truncate(idx);
    }

    let base_path = client.base_url().path();

    // Best Practice Proxy Fixup: Dynamic Overlap Detection
    if !path.starts_with(base_path) && base_path != "/" {
        let mut best_overlap = "";

        // Safely iterate over valid UTF-8 boundaries to avoid panics
        for (i, _) in base_path.char_indices() {
            let suffix = &base_path[i..];
            if path.starts_with(suffix) {
                best_overlap = suffix;
                break;
            }
        }

        // --- APPLIED FIX: IGNORE MEANINGLESS "/" OVERLAPS ---
        // If the overlap is just "/", it means the paths share no directories
        // (e.g., "/dav/" and "/calendars/"). In this case, they are disjoint,
        // and we must trust the absolute path provided by the server.
        if !best_overlap.is_empty() && best_overlap != "/" {
            let mut fixed = base_path[..base_path.len() - best_overlap.len()].to_string();

            // Prevent double slashes
            if fixed.ends_with('/') && path.starts_with('/') {
                fixed.pop();
            } else if !fixed.ends_with('/') && !path.starts_with('/') {
                fixed.push('/');
            }

            fixed.push_str(&path);
            path = fixed;
        }
        // ------------------------------------------------------------------
    }

    if let Some(fname) = filename {
        if !path.ends_with('/') {
            path.push('/');
        }
        path.push_str(fname);
    }

    // Robust encoding that preserves folder structures and prevents double-encoding
    path.split('/')
        .map(|segment| utf8_percent_encode(segment, PATH_ENCODE_SET).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

impl RustyClient {
    /// Resolve a 412 conflict on the settings carrier with last-write-wins on
    /// the payload's `updated_at`: the newer side wins. The carrier is an
    /// internal object, not a user task: it never spawns conflict copies and
    /// is never rescued into the recovery calendar (rescue appends error
    /// text into its JSON payload and corrupts it).
    async fn resolve_carrier_conflict(
        &self,
        client: &CalDavClient<HttpsClient>,
        task: &Task,
        path: &str,
    ) -> Result<StepResult, String> {
        let rev = |t: &Task| {
            crate::controller::parse_settings_payload(&t.description)
                .map(|p| p.updated_at)
                .unwrap_or(i64::MIN)
        };
        match self.fetch_remote_task(path).await {
            Ok(Some(server)) => {
                if rev(&server) > rev(task) {
                    Ok(
                        StepResult::new(StepOutcome::ServerWins(Box::new(server))).with_warning(
                            "Settings conflict resolved by adopting the server version (newer settings)."
                                .to_string(),
                        ),
                    )
                } else {
                    // Local is at least as new: re-PUT over the server copy.
                    // We just fetched it, so the wildcard precondition holds.
                    let ics_string = IcsAdapter::to_ics(task)?;
                    match client
                        .request(PutResource::new(path).update(
                            ics_string,
                            "text/calendar; charset=utf-8",
                            "*",
                        ))
                        .await
                    {
                        Ok(resp) => Ok(StepResult::new(StepOutcome::Success {
                            etag: resp.etag,
                            href: None,
                            refresh_path: Some(path.to_string()),
                        })),
                        Err(e) => Err(format!("settings carrier re-PUT failed: {:?}", e)),
                    }
                }
            }
            Ok(None) => Ok(StepResult::new(StepOutcome::RetryWith(Box::new(
                Action::Create(task.clone()),
            )))),
            Err(msg) => Err(msg),
        }
    }

    async fn handle_create(
        &self,
        client: &CalDavClient<HttpsClient>,
        task: &Task,
    ) -> Result<StepResult, String> {
        // Write policy: never overwrite a server copy we could not reproduce.
        if let Err(reason) =
            crate::write_policy::check_write(task, &crate::write_policy::WritePolicy::default())
        {
            return Err(format!("task {} not saved: {reason}", task.uid));
        }

        let path = fix_and_encode_path(
            client,
            &task.calendar_href,
            Some(&format!("{}.ics", task.uid)),
        );
        let ics_string = IcsAdapter::to_ics(task)?;

        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let events_enabled = config.create_events_for_tasks;
        let delete_on_completion = config.delete_events_on_completion;

        match client
            .request(PutResource::new(&path).create(ics_string, "text/calendar; charset=utf-8"))
            .await
        {
            Ok(resp) => {
                // Sync companion event AFTER the main task succeeds
                self.sync_companion_event(task, events_enabled, delete_on_completion, false, true)
                    .await;

                let href = if task.calendar_href.ends_with('/') {
                    format!("{}{}.ics", task.calendar_href, task.uid)
                } else {
                    format!("{}/{}.ics", task.calendar_href, task.uid)
                };

                let outcome = StepOutcome::Success {
                    etag: resp.etag,
                    href: Some(href),
                    refresh_path: Some(path),
                };
                Ok(StepResult::new(outcome))
            }
            Err(WebDavError::BadStatusCode(StatusCode::PRECONDITION_FAILED))
            | Err(WebDavError::PreconditionFailed(_)) => {
                // A 412 on a create (If-None-Match: *) normally means the
                // object already exists on the server. But servers such as
                // Nextcloud also answer 412 when the calendar rejects the
                // component type outright; treating that as "already exists"
                // would pop the action and leave an unsynced ghost whose
                // later updates can never succeed (empty If-Match -> 412
                // forever). Verify which case this is.
                match self.fetch_etag(&path).await {
                    Some(etag) => {
                        let href = if task.calendar_href.ends_with('/') {
                            format!("{}{}.ics", task.calendar_href, task.uid)
                        } else {
                            format!("{}/{}.ics", task.calendar_href, task.uid)
                        };
                        Ok(StepResult::new(StepOutcome::Success {
                            etag: Some(etag),
                            href: Some(href),
                            refresh_path: Some(path),
                        })
                        .with_warning(
                            rust_i18n::t!("sync_conflict_creation", summary = task.summary.clone())
                                .to_string(),
                        ))
                    }
                    None => {
                        let msg = format!(
                            "Server answered 412 to the creation of {} but the object does not exist on the server\nTarget Path: {}",
                            task.uid, path
                        );
                        if task.uid == crate::config::SETTINGS_UID {
                            return Err(msg);
                        }
                        Ok(StepResult::new(StepOutcome::RecoveryNeeded(msg)))
                    }
                }
            }
            Err(e) => {
                let msg = format!("{:?}", e);
                let is_fatal = match &e {
                    WebDavError::BadStatusCode(status) => is_deterministic_rejection(status),
                    _ => {
                        msg.contains("NotFound")
                            || msg.contains("Conflict")
                            || msg.contains("InvalidInput")
                            || msg.contains("invalid uri character")
                    }
                };

                if is_fatal {
                    let detailed_msg = format!("{}\nTarget Path: {}", msg, path);
                    if task.uid == crate::config::SETTINGS_UID {
                        // Rescuing the carrier would append the error text
                        // into its JSON payload and corrupt it; fail instead
                        // so the journal drops it (it self-heals on the next
                        // settings cycle).
                        return Err(detailed_msg);
                    }
                    return Ok(StepResult::new(StepOutcome::RecoveryNeeded(detailed_msg)));
                }

                if let WebDavError::BadStatusCode(status) = &e {
                    let code = status.as_u16();
                    if code == 413 {
                        return Ok(StepResult::new(StepOutcome::Discard).with_warning(msg));
                    } else if code == 401 || code == 403 {
                        return Err(rust_i18n::t!("error_auth_failed").to_string());
                    }
                } else if msg.contains("413") {
                    return Ok(StepResult::new(StepOutcome::Discard).with_warning(msg));
                } else if msg.contains("401")
                    || msg.contains("403")
                    || msg.contains("Unauthorized")
                    || msg.contains("Forbidden")
                {
                    return Err(rust_i18n::t!("error_auth_failed").to_string());
                }

                Err(msg)
            }
        }
    }

    async fn handle_update(
        &self,
        client: &CalDavClient<HttpsClient>,
        task: &Task,
    ) -> Result<StepResult, String> {
        // Write policy: never overwrite a server copy we could not reproduce.
        if let Err(reason) =
            crate::write_policy::check_write(task, &crate::write_policy::WritePolicy::default())
        {
            return Err(format!("task {} not saved: {reason}", task.uid));
        }

        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let events_enabled = config.create_events_for_tasks;
        let delete_on_completion = config.delete_events_on_completion;

        let path = if task.href.is_empty() {
            fix_and_encode_path(
                client,
                &task.calendar_href,
                Some(&format!("{}.ics", task.uid)),
            )
        } else {
            fix_and_encode_path(client, &task.href, None)
        };

        let ics_string = IcsAdapter::to_ics(task)?;
        // A pending-refresh or missing etag means the server resource exists
        // but its version is unknown: match any current representation (`*`)
        // instead of sending a malformed empty If-Match header. Otherwise
        // send the strong form of the etag; weak etags can never satisfy
        // If-Match's strong comparison and some servers emit them anyway.
        let etag_val = if task.etag.is_empty() || task.etag == PENDING_REFRESH_ETAG {
            "*".to_string()
        } else {
            strong_etag(&task.etag)
        };

        match client
            .request(PutResource::new(&path).update(
                ics_string,
                "text/calendar; charset=utf-8",
                &etag_val,
            ))
            .await
        {
            Ok(resp) => {
                // Sync companion event AFTER the main task succeeds
                self.sync_companion_event(task, events_enabled, delete_on_completion, false, false)
                    .await;

                let new_href = if task.href.is_empty() {
                    if task.calendar_href.ends_with('/') {
                        Some(format!("{}{}.ics", task.calendar_href, task.uid))
                    } else {
                        Some(format!("{}/{}.ics", task.calendar_href, task.uid))
                    }
                } else {
                    None
                };

                Ok(StepResult::new(StepOutcome::Success {
                    etag: resp.etag,
                    href: new_href,
                    refresh_path: Some(path),
                }))
            }
            Err(WebDavError::BadStatusCode(StatusCode::PRECONDITION_FAILED))
            | Err(WebDavError::PreconditionFailed(_)) => {
                if task.uid == crate::config::SETTINGS_UID {
                    return self.resolve_carrier_conflict(client, task, &path).await;
                }

                // Ghost update: the entry never reached the server (no href),
                // so there is no server version to merge with and the empty
                // If-Match can never be met. Retry it as a creation; if the
                // server rejects that too, the creation handler rescues it.
                if task.href.is_empty() {
                    return Ok(StepResult::new(StepOutcome::RetryWith(Box::new(
                        Action::Create(task.clone()),
                    ))));
                }

                match self.attempt_conflict_resolution(task).await {
                    ConflictResolution::Resolved(resolution, msg) => {
                        Ok(StepResult::new(StepOutcome::RetryWith(resolution)).with_warning(msg))
                    }
                    ConflictResolution::Spurious => {
                        // The server is unchanged, so retry the PUT with `If-Match: *`,
                        // which matches any existing representation. We just fetched the
                        // resource, so it exists and the precondition cannot fail again.
                        let ics_string = IcsAdapter::to_ics(task)?;
                        match client
                            .request(PutResource::new(&path).update(
                                ics_string,
                                "text/calendar; charset=utf-8",
                                "*",
                            ))
                            .await
                        {
                            Ok(resp) => {
                                self.sync_companion_event(
                                    task,
                                    events_enabled,
                                    delete_on_completion,
                                    false,
                                    false,
                                )
                                .await;
                                Ok(StepResult::new(StepOutcome::Success {
                                    etag: resp.etag,
                                    href: None,
                                    refresh_path: Some(path),
                                }))
                            }
                            Err(e) => {
                                // Even the wildcard retry failed (transient network/5xx).
                                // Leave the action queued so the next sync retries,
                                // instead of duplicating the task.
                                Err(format!("spurious-412 wildcard retry failed: {:?}", e))
                            }
                        }
                    }
                    ConflictResolution::RetryLater(msg) => {
                        // Transient failure (e.g., could not fetch the server version). Leave the
                        // action queued so the next sync retries, instead of duplicating the task.
                        Err(msg)
                    }
                    ConflictResolution::HardConflict => {
                        let mut conflict_copy = task.clone();
                        conflict_copy.uid = uuid::Uuid::new_v4().to_string();
                        conflict_copy.summary = format!("{} (Conflict Copy)", task.summary);
                        conflict_copy.href = String::new();
                        conflict_copy.etag = String::new();
                        Ok(
                            StepResult::new(StepOutcome::RetryWith(Box::new(Action::Create(
                                conflict_copy,
                            ))))
                            .with_warning(
                                rust_i18n::t!("sync_conflict_412", summary = task.summary.clone())
                                    .to_string(),
                            ),
                        )
                    }
                }
            }
            Err(WebDavError::BadStatusCode(StatusCode::NOT_FOUND)) => Ok(StepResult::new(
                StepOutcome::RetryWith(Box::new(Action::Create(task.clone()))),
            )),
            Err(e) => {
                let msg = format!("{:?}", e);

                let is_conflict = match &e {
                    WebDavError::BadStatusCode(status) => status.as_u16() == 412,
                    _ => msg.contains("412") || msg.contains("PreconditionFailed"),
                };

                if is_conflict {
                    if task.uid == crate::config::SETTINGS_UID {
                        return self.resolve_carrier_conflict(client, task, &path).await;
                    }
                    let mut conflict_copy = task.clone();
                    conflict_copy.uid = uuid::Uuid::new_v4().to_string();
                    conflict_copy.summary = format!("{} (Conflict Copy)", task.summary);
                    conflict_copy.href = String::new();
                    conflict_copy.etag = String::new();
                    Ok(
                        StepResult::new(StepOutcome::RetryWith(Box::new(Action::Create(
                            conflict_copy,
                        ))))
                        .with_warning(
                            rust_i18n::t!(
                                "sync_conflict_412_fallback",
                                summary = task.summary.clone()
                            )
                            .to_string(),
                        ),
                    )
                } else {
                    let is_fatal = match &e {
                        WebDavError::BadStatusCode(status) => is_deterministic_rejection(status),
                        _ => {
                            msg.contains("Conflict")
                                || msg.contains("InvalidInput")
                                || msg.contains("invalid uri character")
                        }
                    };

                    if is_fatal {
                        let detailed_msg = format!("{}\nTarget Path: {}", msg, path);
                        if task.uid == crate::config::SETTINGS_UID {
                            // Rescuing the carrier would append the error text
                            // into its JSON payload and corrupt it; fail
                            // instead so the journal drops it (it self-heals
                            // on the next settings cycle).
                            Err(detailed_msg)
                        } else {
                            Ok(StepResult::new(StepOutcome::RecoveryNeeded(detailed_msg)))
                        }
                    } else if let WebDavError::BadStatusCode(status) = &e {
                        let code = status.as_u16();
                        if code == 413 {
                            Ok(StepResult::new(StepOutcome::Discard).with_warning(msg))
                        } else if code == 401 || code == 403 {
                            Err(rust_i18n::t!("error_auth_failed").to_string())
                        } else {
                            Err(msg)
                        }
                    } else if msg.contains("413") {
                        Ok(StepResult::new(StepOutcome::Discard).with_warning(msg))
                    } else if msg.contains("401")
                        || msg.contains("403")
                        || msg.contains("Unauthorized")
                        || msg.contains("Forbidden")
                    {
                        Err(rust_i18n::t!("error_auth_failed").to_string())
                    } else {
                        Err(msg)
                    }
                }
            }
        }
    }

    async fn handle_delete(
        &self,
        client: &CalDavClient<HttpsClient>,
        task: &Task,
    ) -> Result<StepResult, String> {
        // Write policy: never overwrite a server copy we could not reproduce.
        if let Err(reason) =
            crate::write_policy::check_write(task, &crate::write_policy::WritePolicy::default())
        {
            return Err(format!("task {} not saved: {reason}", task.uid));
        }

        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let events_enabled = config.create_events_for_tasks;
        let delete_on_completion = config.delete_events_on_completion;

        if task.href.is_empty() {
            return Ok(StepResult::new(StepOutcome::Discard));
        }
        let path = fix_and_encode_path(client, &task.href, None);

        let resp = if !task.etag.is_empty() && task.etag != PENDING_REFRESH_ETAG {
            client
                .request(Delete::new(&path).with_etag(strong_etag(&task.etag)))
                .await
        } else {
            client.request(Delete::new(&path).force()).await
        };

        match resp {
            Ok(_) => {
                // Sync companion event AFTER the main task succeeds
                self.sync_companion_event(task, events_enabled, delete_on_completion, true, false)
                    .await;

                Ok(StepResult::new(StepOutcome::Success {
                    etag: None,
                    href: None,
                    refresh_path: None,
                }))
            }
            Err(WebDavError::BadStatusCode(StatusCode::NOT_FOUND)) => {
                Ok(StepResult::new(StepOutcome::Discard))
            }
            Err(WebDavError::BadStatusCode(StatusCode::PRECONDITION_FAILED))
            | Err(WebDavError::PreconditionFailed(_)) => {
                let mut retry_task = task.clone();
                retry_task.etag = String::new(); // clear etag to force delete on next attempt
                Ok(
                    StepResult::new(StepOutcome::RetryWith(Box::new(Action::Delete(retry_task))))
                        .with_warning(
                            rust_i18n::t!("sync_conflict_delete", summary = task.summary.clone())
                                .to_string(),
                        ),
                )
            }
            Err(e) => {
                let msg = format!("{:?}", e);
                let is_fatal = match &e {
                    WebDavError::BadStatusCode(status) => is_deterministic_rejection(status),
                    _ => {
                        msg.contains("Conflict")
                            || msg.contains("InvalidInput")
                            || msg.contains("invalid uri character")
                    }
                };

                if is_fatal {
                    Ok(StepResult::new(StepOutcome::Discard).with_warning(msg))
                } else if let WebDavError::BadStatusCode(status) = &e {
                    let code = status.as_u16();
                    if code == 401 || code == 403 {
                        Err(rust_i18n::t!("error_auth_failed").to_string())
                    } else {
                        Err(msg)
                    }
                } else if msg.contains("401")
                    || msg.contains("403")
                    || msg.contains("Unauthorized")
                    || msg.contains("Forbidden")
                {
                    Err(rust_i18n::t!("error_auth_failed").to_string())
                } else {
                    Err(msg)
                }
            }
        }
    }

    async fn handle_move(&self, task: &Task, new_cal: &str) -> Result<StepResult, String> {
        // Write policy: never overwrite a server copy we could not reproduce.
        if let Err(reason) =
            crate::write_policy::check_write(task, &crate::write_policy::WritePolicy::default())
        {
            return Err(format!("task {} not saved: {reason}", task.uid));
        }

        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let events_enabled = config.create_events_for_tasks;
        let delete_on_completion = config.delete_events_on_completion;

        let mut move_res = self.execute_move(task, new_cal, false).await;

        // Retry with Overwrite: T when the destination is already occupied.
        // RFC 4918 servers answer that with 409 Conflict; some (non-standard)
        // servers answer 412. Without the retry, the Create+Delete fallback
        // below re-PUTs to the same occupied destination and can spawn a
        // spurious "Conflict Copy".
        if let Err(ref e) = move_res
            && (e.contains("412") || e.contains("409") || e.contains("PreconditionFailed"))
        {
            move_res = self.execute_move(task, new_cal, true).await;
        }

        match move_res {
            Ok(_) => {
                // Sync companion event for the original task (delete)
                let _ = self
                    .sync_companion_event(task, events_enabled, delete_on_completion, true, false)
                    .await;

                let filename = format!("{}.ics", task.uid);
                let new_href = if new_cal.ends_with('/') {
                    format!("{}{}", new_cal, filename)
                } else {
                    format!("{}/{}", new_cal, filename)
                };

                // Sync companion event for the moved task (create)
                if events_enabled || task.create_event.is_some() {
                    let mut moved_task = task.clone();
                    moved_task.calendar_href = new_cal.to_string();
                    moved_task.href = new_href.clone();
                    let _ = self
                        .sync_companion_event(
                            &moved_task,
                            events_enabled,
                            delete_on_completion,
                            false,
                            true,
                        )
                        .await;
                }

                Ok(StepResult::new(StepOutcome::Success {
                    etag: None,
                    href: Some(new_href.clone()),
                    refresh_path: Some(strip_host(&new_href)),
                }))
            }
            Err(e) => {
                let mut moved = task.clone();
                moved.calendar_href = new_cal.to_string();
                moved.href = String::new();
                moved.etag = String::new();

                // CREATE first, then DELETE the original. This prevents data loss.
                Ok(StepResult::new(StepOutcome::ReplaceWith(vec![
                    Action::Create(moved),
                    Action::Delete(task.clone()),
                ]))
                .with_warning(
                    rust_i18n::t!("sync_move_failed_fallback", error = e.to_string()).to_string(),
                ))
            }
        }
    }

    /// How long to wait for another process to finish syncing before giving
    /// up the cross-process lock and proceeding anyway. A stuck process
    /// (e.g. hung on a slow network call) must not block our syncs forever.
    #[cfg(not(target_os = "android"))]
    const CROSS_PROCESS_SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

    pub async fn sync_journal(&self) -> Result<(Vec<String>, Vec<Task>), String> {
        // 1. Serialize sync loops process-wide to protect the physical journal file
        let lock = get_sync_lock();
        let _guard = lock.lock().await;

        // 2. Serialize across processes so two instances (e.g. TUI + GUI)
        //    cannot peek and apply the same journal action to the server
        //    twice. Best-effort: if the lock is held by a stuck process we
        //    proceed without it after the timeout (double-applied actions are
        //    still handled gracefully via 412/404).
        #[cfg(not(target_os = "android"))]
        let _cross_process_guard =
            crate::storage::SyncLock::acquire(self.ctx.as_ref(), Self::CROSS_PROCESS_SYNC_TIMEOUT)
                .await;

        let client = self.client.as_ref().ok_or("Offline")?;
        let mut warnings = Vec::new();
        let mut synced_tasks: Vec<Task> = Vec::new();
        // Tasks removed from their (source) calendar this cycle, by calendar
        // href. These must be pruned from the disk caches before returning:
        // the journal no longer holds their Delete, so cache-backed store
        // rebuilds would otherwise resurrect them until the next full fetch.
        let mut deleted_uids_by_cal: HashMap<String, HashSet<String>> = HashMap::new();

        let mut recovery_cal_created_this_cycle = false;

        // 2. Compact the journal once up front. New actions pushed during the
        //    sync loop are already compacted by their callers (persist_changes
        //    compacts the full queue on every push), so recompacting inside the
        //    loop is redundant and turns an O(n) sync into O(n^2) for large
        //    batches (e.g. deleting a big task tree).
        Journal::modify(self.ctx.as_ref(), |journal| {
            let mut tmp_j = Journal {
                queue: std::mem::take(&mut journal.queue),
                ..Default::default()
            };
            tmp_j.compact();
            journal.queue = tmp_j.queue;
        })
        .map_err(|e| e.to_string())?;

        // 3. Transactional processing loop
        loop {
            // Peek the front of the queue. Read-only: this must not rewrite the
            // journal, or a large batch would fsync the whole queue per action.
            let next_action_opt = Journal::peek(self.ctx.as_ref());

            let next_action = match next_action_opt {
                Some(a) => a,
                None => break, // Queue is empty, we are done!
            };

            let mut conflict_resolved_action: Option<Action> = None;
            let mut replaced_actions: Option<Vec<Action>> = None;
            let mut new_etag_to_propagate: Option<String> = None;
            let mut new_href_to_propagate: Option<(String, String)> = None;
            let mut path_for_refresh: Option<String> = None;
            let mut synced_task: Option<Task> = None;

            let test_forced_err: Option<anyhow::Error> = {
                #[cfg(any(test, feature = "test_hooks"))]
                {
                    if let Some(h) = TEST_FORCE_SYNC_ERROR.get() {
                        if let Some(cb) = &*h.lock().unwrap() {
                            cb(&next_action)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                #[cfg(not(any(test, feature = "test_hooks")))]
                {
                    None
                }
            };

            let step_result = if let Some(err) = test_forced_err {
                let err_msg = err.to_string();
                if err_msg.contains("400")
                    || err_msg.contains("403")
                    || err_msg.contains("404")
                    || err_msg.contains("405")
                    || err_msg.contains("409")
                    || err_msg.contains("415")
                    || err_msg.contains("Forbidden")
                {
                    Ok(StepResult::new(StepOutcome::RecoveryNeeded(err_msg)))
                } else if err_msg.contains("413") {
                    Ok(StepResult::new(StepOutcome::Discard).with_warning(err_msg))
                } else if err_msg.contains("401") || err_msg.contains("Unauthorized") {
                    Err(rust_i18n::t!("error_auth_failed").to_string())
                } else {
                    Err(err_msg)
                }
            } else {
                match &next_action {
                    Action::Create(t) => self.handle_create(client, t).await,
                    Action::Update(t) => self.handle_update(client, t).await,
                    Action::Delete(t) => self.handle_delete(client, t).await,
                    Action::Move(t, new_cal) => self.handle_move(t, new_cal).await,
                }
            };

            match step_result {
                Ok(res) => {
                    warnings.extend(res.warnings);

                    match res.outcome {
                        StepOutcome::Success {
                            etag,
                            href,
                            refresh_path,
                        } => {
                            new_etag_to_propagate = etag;
                            path_for_refresh = refresh_path;
                            if let Some(h) = href {
                                let old = match &next_action {
                                    Action::Create(t) => t.href.clone(),
                                    Action::Move(t, _) => t.href.clone(),
                                    Action::Update(t) => t.href.clone(),
                                    _ => String::new(),
                                };
                                new_href_to_propagate = Some((old, h));
                            }
                            match &next_action {
                                Action::Delete(t) => {
                                    deleted_uids_by_cal
                                        .entry(t.calendar_href.clone())
                                        .or_default()
                                        .insert(t.uid.clone());
                                }
                                Action::Move(t, _) if !t.calendar_href.starts_with("local://") => {
                                    deleted_uids_by_cal
                                        .entry(t.calendar_href.clone())
                                        .or_default()
                                        .insert(t.uid.clone());
                                }
                                _ => {}
                            }
                        }
                        StepOutcome::RetryWith(act) => {
                            conflict_resolved_action = Some(*act);
                        }
                        StepOutcome::ReplaceWith(acts) => {
                            replaced_actions = Some(acts);
                        }
                        StepOutcome::Discard => {
                            // A discarded Delete (404, never-synced ghost) means
                            // the server does not hold the task either.
                            if let Action::Delete(t) = &next_action {
                                deleted_uids_by_cal
                                    .entry(t.calendar_href.clone())
                                    .or_default()
                                    .insert(t.uid.clone());
                            }
                        }
                        StepOutcome::ServerWins(t) => {
                            new_etag_to_propagate = Some(t.etag.clone());
                            synced_task = Some(*t);
                        }
                        StepOutcome::RecoveryNeeded(msg) => {
                            let recovered_task = match &next_action {
                                Action::Create(t) => Some(t.clone()),
                                Action::Update(t) => Some(t.clone()),
                                Action::Move(t, _) => Some(t.clone()),
                                Action::Delete(_) => None,
                            };

                            if let Some(mut task) = recovered_task {
                                let recovery_href = crate::storage::LOCAL_RECOVERY_HREF;

                                if !recovery_cal_created_this_cycle {
                                    if let Ok(mut locals) =
                                        LocalCalendarRegistry::load(self.ctx.as_ref())
                                        && !locals.iter().any(|c| c.href == recovery_href)
                                    {
                                        locals.push(CalendarListEntry {
                                            name: "Local (Recovery)".to_string(),
                                            href: recovery_href.to_string(),
                                            color: Some("#DB4437".to_string()),
                                            supports_vjournal: Some(true),
                                            supports_vevent: Some(true),
                                        });
                                        let _ =
                                            LocalCalendarRegistry::save(self.ctx.as_ref(), &locals);
                                    }
                                    recovery_cal_created_this_cycle = true;
                                }

                                task.calendar_href = recovery_href.to_string();
                                task.href = String::new();
                                task.etag = String::new();
                                task.description
                                    .push_str(&format!("\n\n[Sync Error]: {}", msg));

                                let task_clone = task.clone();
                                let _ = LocalStorage::modify_for_href(
                                    self.ctx.as_ref(),
                                    recovery_href,
                                    |existing| {
                                        existing.push(task_clone);
                                    },
                                );
                                warnings
                                    .push(rust_i18n::t!("sync_fatal_error_recovery").to_string());
                            }
                        }
                    }

                    if new_etag_to_propagate.is_none()
                        && let Some(path) = path_for_refresh
                        && let Some(fetched) = self.fetch_etag(&path).await
                    {
                        new_etag_to_propagate = Some(fetched);
                    }

                    if synced_task.is_none() {
                        synced_task = match &next_action {
                            Action::Create(t) | Action::Update(t) | Action::Move(t, _) => {
                                Some(t.clone())
                            }
                            Action::Delete(_) => None,
                        };
                    }

                    // 3. Pop the item from the disk queue and propagate metadata
                    Journal::modify(self.ctx.as_ref(), |journal| {
                        let should_remove = if let Some(head) = journal.queue.first() {
                            actions_match_identity(head, &next_action)
                        } else {
                            false
                        };

                        // ALWAYS propagate ETags so rapid toggles don't cause 412s on future retries.
                        if let Some(etag) = &new_etag_to_propagate {
                            let (target_uid, target_cal_href) = match &next_action {
                                Action::Create(t) | Action::Update(t) => {
                                    (t.uid.clone(), t.calendar_href.clone())
                                }
                                Action::Move(t, target) => (t.uid.clone(), target.clone()),
                                _ => (String::new(), String::new()),
                            };
                            if !target_uid.is_empty() {
                                for item in journal.queue.iter_mut() {
                                    match item {
                                        Action::Update(t) | Action::Delete(t)
                                            if t.uid == target_uid
                                                && t.calendar_href == target_cal_href =>
                                        {
                                            t.etag = etag.clone();
                                        }
                                        Action::Move(t, _)
                                            if t.uid == target_uid
                                                && t.calendar_href == target_cal_href =>
                                        {
                                            t.etag = etag.clone();
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }

                        if let Some((old_href, new_href)) = &new_href_to_propagate {
                            let (target_uid, target_cal_href) = match &next_action {
                                Action::Move(t, target) => (t.uid.clone(), target.clone()),
                                Action::Create(t) => (t.uid.clone(), t.calendar_href.clone()),
                                Action::Update(t) => (t.uid.clone(), t.calendar_href.clone()),
                                _ => (String::new(), String::new()),
                            };
                            for item in journal.queue.iter_mut() {
                                match item {
                                    Action::Update(t) | Action::Delete(t)
                                        if (t.uid == target_uid
                                            && t.calendar_href == target_cal_href)
                                            || (!old_href.is_empty() && &t.href == old_href) =>
                                    {
                                        t.href = new_href.clone();
                                        if let Some(last_slash) = new_href.rfind('/') {
                                            t.calendar_href = new_href[..=last_slash].to_string();
                                        }
                                    }
                                    Action::Move(t, _)
                                        if t.uid == target_uid
                                            && t.calendar_href == target_cal_href =>
                                    {
                                        t.href = new_href.clone();
                                    }
                                    _ => {}
                                }
                            }
                        }

                        if should_remove {
                            journal.queue.remove(0);

                            if let Some(act) = conflict_resolved_action {
                                journal.queue.insert(0, act);
                            }
                            if let Some(acts) = replaced_actions {
                                for act in acts.into_iter().rev() {
                                    journal.queue.insert(0, act);
                                }
                            }

                            // Record the last server-agreed state: the action
                            // was accepted, so this is the exact version any
                            // edit queued against it forked from. The 412
                            // resolution etag-matches queued actions against
                            // these records; without a fresh etag (unknown
                            // server agreement) there is nothing to match.
                            match &next_action {
                                Action::Create(t) | Action::Update(t) | Action::Move(t, _) => {
                                    if let Some(etag) = &new_etag_to_propagate {
                                        let mut base = t.clone();
                                        base.etag = etag.clone();
                                        if let Some((_, new_href)) = &new_href_to_propagate {
                                            base.href = new_href.clone();
                                            if let Some(last_slash) = new_href.rfind('/') {
                                                base.calendar_href =
                                                    new_href[..=last_slash].to_string();
                                            }
                                        }
                                        journal.set_base(&t.uid, base);
                                    }
                                }
                                Action::Delete(t) => journal.remove_base(&t.uid),
                            }
                        }
                    })
                    .map_err(|e| e.to_string())?;

                    if let Some(ref mut t) = synced_task {
                        if let Some(ref e) = new_etag_to_propagate {
                            t.etag = e.clone();
                        }
                        if let Some((_, ref new_href)) = new_href_to_propagate {
                            t.href = new_href.clone();
                        }
                        // Only add to synced_tasks if it got a valid etag (successfully uploaded)
                        // If it failed and is being retried, we shouldn't consider it "synced"
                        if new_etag_to_propagate.is_some() {
                            synced_tasks.push(t.clone());
                        }
                    }
                }
                Err(msg) => {
                    // The settings carrier is an internal object, not a user
                    // task: a failure on it must not block the queue. Drop it
                    // and keep syncing; the next settings cycle re-journals a
                    // fresh carrier.
                    let is_carrier = match &next_action {
                        Action::Create(t) | Action::Update(t) | Action::Move(t, _) => {
                            t.uid == crate::config::SETTINGS_UID
                        }
                        Action::Delete(t) => t.uid == crate::config::SETTINGS_UID,
                    };
                    if is_carrier {
                        log::warn!(
                            "sync_journal: settings carrier failed, dropping it: {}",
                            msg
                        );
                        Journal::modify(self.ctx.as_ref(), |journal| {
                            let should_remove = if let Some(head) = journal.queue.first() {
                                actions_match_identity(head, &next_action)
                            } else {
                                false
                            };
                            if should_remove {
                                journal.queue.remove(0);
                            }
                        })
                        .map_err(|e| e.to_string())?;
                        warnings.push(rust_i18n::t!("sync_settings_carrier_failed").to_string());
                        continue;
                    }

                    // Stop processing on network error.
                    // The action safely remains at the front of the disk queue.
                    log::error!("sync_journal step failed: {}", msg);
                    // Persist the reason next to the queue so users and UIs can
                    // see why the head action is not syncing.
                    let (uid, summary) = match &next_action {
                        Action::Create(t)
                        | Action::Update(t)
                        | Action::Delete(t)
                        | Action::Move(t, _) => (t.uid.clone(), t.summary.clone()),
                    };
                    let _ = Journal::record_error(self.ctx.as_ref(), &uid, &summary, &msg);
                    prune_caches(self.ctx.as_ref(), &deleted_uids_by_cal);
                    return Err(msg);
                }
            }
        }

        prune_caches(self.ctx.as_ref(), &deleted_uids_by_cal);
        Ok((warnings, synced_tasks))
    }

    async fn attempt_conflict_resolution(&self, local_task: &Task) -> ConflictResolution {
        // Fetch the current server state first. If we cannot retrieve it (network blip,
        // slow server, 5xx), we must not duplicate the task: leave the action queued so the
        // next sync attempt can retry the merge. This avoids spurious "Conflict Copy" tasks
        // when the server is merely slow or temporarily unreachable.
        let server_task = match self.fetch_remote_task(&local_task.href).await {
            Ok(Some(t)) => t,
            Ok(None) => {
                // The task is gone from the server (404 / empty REPORT). Preserve the local
                // edits as a conflict copy rather than silently dropping them.
                return ConflictResolution::HardConflict;
            }
            Err(msg) => {
                // A deterministic 4xx from the fetch (e.g. a 405 when the
                // server refuses the REPORT on the target path) fails on
                // every retry; parking the action forever would stick the
                // queue. Keep the local edits as a conflict copy instead.
                // Only transient failures (network, 5xx) stay queued for a
                // later retry. 404 is already mapped to `Ok(None)` upstream.
                if msg.contains("BadStatusCode(4") {
                    return ConflictResolution::HardConflict;
                }
                return ConflictResolution::RetryLater(
                    rust_i18n::t!(
                        "sync_conflict_fetch_failed",
                        summary = local_task.summary.clone(),
                        error = msg
                    )
                    .to_string(),
                );
            }
        };

        let clean_etag = |e: &str| e.trim_start_matches("W/").trim_matches('"').to_string();

        // If the server's current etag matches the one we sent (after normalization), the
        // server state is unchanged since our last fetch: the 412 is spurious, caused only
        // by an etag-format mismatch (weak/strong marker, quoting) in the If-Match header.
        // The caller retries the PUT with `If-Match: *`, which matches any existing
        // representation and therefore cannot fail the precondition again.
        if !server_task.etag.is_empty()
            && clean_etag(&server_task.etag) == clean_etag(&local_task.etag)
        {
            return ConflictResolution::Spurious;
        }

        // Merge base: prefer the recorded server-agreed state for the exact
        // version this action forked from. The queued action carries the etag
        // its edit was applied to, so an etag match proves the record is the
        // action's true parent — the on-disk cache can be older or newer than
        // that (sibling frontends share it, and a fetch in flight during a
        // push can rewrite it), which silently reverts or hard-conflicts the
        // merge. Fall back to the cache for legacy entries without a record.
        let journal = Journal::load(self.ctx.as_ref());
        let recorded_base = journal
            .base_for(&local_task.uid)
            .filter(|b| clean_etag(&b.etag) == clean_etag(&local_task.etag));

        let cached_tasks;
        let base_task: &Task = if let Some(base) = recorded_base {
            base
        } else {
            cached_tasks =
                match crate::cache::Cache::load(self.ctx.as_ref(), &local_task.calendar_href) {
                    Ok((tasks, _)) => tasks,
                    Err(_) => return ConflictResolution::HardConflict,
                };
            let Some(base) = cached_tasks.iter().find(|t| t.uid == local_task.uid) else {
                return ConflictResolution::HardConflict;
            };
            base
        };

        if let Some(merged) = three_way_merge(base_task, local_task, &server_task) {
            let msg = rust_i18n::t!(
                "sync_conflict_resolved",
                summary = local_task.summary.clone()
            )
            .to_string();
            ConflictResolution::Resolved(Box::new(Action::Update(merged)), msg)
        } else if local_task.sequence > server_task.sequence {
            // The merge is unresolvable, but the queued edit's SEQUENCE is
            // strictly higher than the server's: the server holds an earlier
            // link of our own edit chain, not a foreign edit. This is the
            // common same-machine race — a sibling frontend sharing the
            // journal pushed the previous link (e.g. the "done" of a rapid
            // done/undo) while our queued action still carried the older
            // etag. The newer edit wins instead of duplicating the task,
            // mirroring the re-parent rule; a tie falls through to the
            // conflict copy so genuinely concurrent cross-device edits are
            // still preserved on both sides.
            let mut resolved = local_task.clone();
            resolved.etag = server_task.etag.clone();
            resolved.href = server_task.href.clone();
            ConflictResolution::Resolved(
                Box::new(Action::Update(resolved)),
                rust_i18n::t!(
                    "sync_conflict_resolved",
                    summary = local_task.summary.clone()
                )
                .to_string(),
            )
        } else {
            ConflictResolution::HardConflict
        }
    }

    async fn execute_move(
        &self,
        task: &Task,
        new_calendar_href: &str,
        overwrite: bool,
    ) -> Result<(), String> {
        let client = self.client.as_ref().ok_or("Offline")?;

        let source_path = fix_and_encode_path(client, &task.href, None);
        let source_uri = client
            .webdav_client
            .relative_uri(&source_path)
            .map_err(|e| format!("Invalid source URI: {}", e))?;

        let dest_path = fix_and_encode_path(
            client,
            new_calendar_href,
            Some(&format!("{}.ics", task.uid)),
        );

        let base = client.webdav_client.base_url();
        let scheme = base.scheme_str().unwrap_or("https");
        let authority = base.authority().map(|a| a.as_str()).unwrap_or("");

        let clean_dest_path = if dest_path.starts_with('/') {
            dest_path
        } else {
            format!("/{}", dest_path)
        };
        let absolute_destination = format!("{}://{}{}", scheme, authority, clean_dest_path);

        let req = Request::builder()
            .method("MOVE")
            .uri(source_uri)
            .header("Destination", absolute_destination)
            .header("Overwrite", if overwrite { "T" } else { "F" })
            .body(String::new())
            .map_err(|e| e.to_string())?;

        let (parts, _) = client
            .webdav_client
            .request_raw(req)
            .await
            .map_err(|e| format!("{:?}", e))?;

        if parts.status.is_success() {
            Ok(())
        } else {
            Err(format!("MOVE failed: {}", parts.status))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::strong_etag;

    #[test]
    fn strong_etag_strips_weakness_marker() {
        // The United Internet CalDAV stack (GMX, mail.com) emits weak etags in
        // PUT responses and REPORT getetags but rejects them in If-Match.
        assert_eq!(
            strong_etag("W/\"G8FPiVebEYI3Zv4RJxxrUWF7EXQ=\""),
            "\"G8FPiVebEYI3Zv4RJxxrUWF7EXQ=\""
        );
    }

    #[test]
    fn strong_etag_keeps_valid_forms_untouched() {
        assert_eq!(strong_etag("\"abc123\""), "\"abc123\"");
        assert_eq!(strong_etag("*"), "*");
        assert_eq!(strong_etag(""), "");
        // leading whitespace tolerance
        assert_eq!(strong_etag(" \"abc\" "), "\"abc\"");
    }

    #[test]
    fn strong_etag_quotes_bare_values() {
        // Some servers (Yandex et al.) return getetags without quotes; the
        // quotes are part of the entity-tag, not decoration around it.
        assert_eq!(strong_etag("abc123"), "\"abc123\"");
        assert_eq!(strong_etag("W/abc123"), "\"abc123\"");
    }
}
