// SPDX-License-Identifier: GPL-3.0-or-later
use crate::gui::async_ops::*;
use crate::gui::message::Message;
use crate::gui::state::{AppState, GuiApp};
use crate::gui::update::common::{
    load_disk_calendars, load_disk_store_data, refresh_filtered_tasks, scroll_to_selected,
};
use crate::journal::Journal;
use crate::storage::LOCAL_CALENDAR_HREF;
use crate::system::SystemEvent;
use iced::Task;

pub fn handle(app: &mut GuiApp, message: Message) -> Task<Message> {
    match message {
        Message::Refresh => {
            // Coalesce instead of dropping: a refresh requested while a load is
            // in flight is re-dispatched when that load finishes.
            if app.loading {
                app.pending_refresh = true;
                return Task::none();
            }
            app.loading = true;
            app.error_msg = None;

            if app.client.is_some() {
                app.syncing = true;
                let mut cfg = app.core_config.clone();
                cfg.password = app.ob_pass.clone(); // Re-use the securely loaded password
                app.pending_refresh_generation = app.edit_generation;
                Task::perform(connect_and_fetch_wrapper(app.ctx.clone(), cfg), |res| {
                    Message::Loaded(res.map_err(|e| e.to_string()))
                })
            } else {
                let ctx = app.ctx.clone();
                app.pending_refresh_generation = app.edit_generation;
                Task::perform(
                    async move {
                        // All disk I/O is blocking, so run it on the blocking pool
                        // (same as trigger_external_reload).
                        match tokio::task::spawn_blocking(move || {
                            let calendars = load_disk_calendars(ctx.as_ref());
                            let store_data = load_disk_store_data(ctx.as_ref(), &calendars);
                            (calendars, store_data)
                        })
                        .await
                        {
                            Ok((calendars, store_data)) => Ok((calendars, store_data)),
                            Err(e) => Err(format!("local load failed: {}", e)),
                        }
                    },
                    Message::LocalLoaded,
                )
            }
        }
        Message::LocalLoaded(Ok((calendars, store_data))) => {
            app.calendars = calendars;
            app.sort_calendars();

            if app.edit_generation == app.pending_refresh_generation {
                // No user edits during the async load: safe to replace the store
                // with fresh disk data (picks up other instances' changes & deletions)
                app.store.clear();
                app.store.insert_many(store_data);
            } else {
                // Edits happened during the load: skip the store update to avoid
                // wiping in-memory changes. The next refresh will pick up disk changes.
                log::debug!(
                    "Skipping local refresh store update: edit generation changed during load"
                );
            }

            crate::gui::update::common::update_journal_state(app);
            refresh_filtered_tasks(app);
            release_loading(app)
        }
        Message::LocalLoaded(Err(e)) => {
            log::error!("Local load failed: {}", e);
            app.error_msg = Some(e);
            release_loading(app)
        }
        Message::ExternalChangeDetected => {
            // Coalesce instead of dropping: the in-flight load may have read the
            // disk before this change happened, so the reload must run after it
            // finishes (see release_loading).
            if app.loading {
                app.pending_external_reload = true;
                return Task::none();
            }
            trigger_external_reload(app)
        }
        Message::ExternalReloaded(cfg, calendars, store_data) => {
            let config_flash = crate::gui::update::settings::apply_config_to_app(app, &cfg);
            app.calendars = calendars;
            app.sort_calendars();

            if app.edit_generation == app.pending_refresh_generation {
                // No user edits during the async load: safe to replace the store
                // with fresh disk data (picks up other instances' changes & deletions)
                app.store.clear();
                app.store.insert_many(store_data);
            } else {
                log::debug!(
                    "Skipping external reload store update: edit generation changed during load"
                );
            }

            crate::gui::update::common::update_journal_state(app);
            refresh_filtered_tasks(app);
            Task::batch(vec![config_flash, release_loading(app)])
        }
        Message::InitBackgroundWorker(tx) => {
            app.bg_tx = Some(tx.clone());
            if let Some(client) = &app.client {
                let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::UpdateClient(Some(
                    client.clone(),
                )));
            }
            Task::none()
        }
        Message::BackgroundSyncComplete(synced_tasks) => {
            app.last_sync_failed = false;
            crate::gui::update::common::update_journal_state(app);

            // Update ETags in the GUI's main store so subsequent edits don't trigger 412s.
            let mut rebuild_ui = false;
            for sync_task in &synced_tasks {
                if let Some((existing, _)) = app.store.get_task_mut(&sync_task.uid) {
                    if existing.etag != sync_task.etag || existing.href != sync_task.href {
                        existing.etag = sync_task.etag.clone();
                        existing.href = sync_task.href.clone();
                    }
                } else if sync_task.summary.ends_with("(Conflict Copy)") {
                    app.store.add_task(sync_task.clone());
                    rebuild_ui = true;
                }
            }

            // We only need to trigger a heavy UI rebuild if a completely new task
            // was introduced (like a Conflict Copy), otherwise ETags updating in the
            // background are invisible to the user.
            if rebuild_ui {
                crate::gui::update::common::refresh_filtered_tasks(app);
            }

            Task::none()
        }
        Message::BackgroundSyncFailed(e) => {
            app.last_sync_failed = true;
            // Surface the reason next to the red sync icon: a bare failure
            // indicator leaves the user with no way to know what went wrong.
            app.error_msg = Some(rust_i18n::t!("sync_warning", msg = e).to_string());
            crate::gui::update::common::update_journal_state(app);
            Task::none()
        }
        Message::Loaded(Ok((client, cals, mut tasks, active, warning, store_data))) => {
            // A connect submitted from the onboarding/settings form remembers
            // its origin so a failure can return there (see below).
            let form_origin = if app.state == AppState::Loading {
                app.connect_form_origin.take()
            } else {
                None
            };

            app.client = Some(client.clone());

            if let Some(tx) = &app.bg_tx {
                let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::UpdateClient(Some(
                    client.clone(),
                )));
            }

            if let Some(w) = warning {
                app.error_msg = Some(w);
                app.last_sync_failed = true;
            } else {
                app.error_msg = None;
                app.last_sync_failed = false;
            }

            crate::gui::update::common::update_journal_state(app);

            // `cals` already includes the local calendars and `store_data` was
            // loaded from disk on the blocking pool by the wrapper.
            app.calendars = cals.clone();
            app.sort_calendars();

            if app.edit_generation == app.pending_refresh_generation {
                // No user edits during the network fetch: safe to replace the store
                app.store.clear();
                app.store.insert_many(store_data);
            } else {
                // Edits happened during the fetch: skip store clear to preserve them.
                // Remote tasks arriving via RefreshedAll will merge via sequence protection.
                log::debug!("Skipping Loaded store clear: edit generation changed during fetch");
            }

            let net_active = active;

            let mut valid_active = None;
            if let Some(current) = &app.active_cal_href
                && app.calendars.iter().any(|c| c.href == *current)
                && !app.hidden_calendars.contains(current)
                && !app.disabled_calendars.contains(current)
            {
                valid_active = Some(current.clone());
            }

            if valid_active.is_none()
                && let Some(ref net_active_href) = net_active
                && !app.hidden_calendars.contains(net_active_href)
                && !app.disabled_calendars.contains(net_active_href)
            {
                valid_active = Some(net_active_href.clone());
            }

            if valid_active.is_none() {
                valid_active = app
                    .calendars
                    .iter()
                    .find(|c| {
                        !app.hidden_calendars.contains(&c.href)
                            && !app.disabled_calendars.contains(&c.href)
                            && !crate::storage::is_system_calendar(&c.href)
                    })
                    .map(|c| c.href.clone());
            }

            if valid_active.is_none() {
                valid_active = Some(LOCAL_CALENDAR_HREF.to_string());
            }

            app.active_cal_href = valid_active.clone();

            if let Some(href) = net_active
                && href != LOCAL_CALENDAR_HREF
                && app.error_msg.is_none()
                && app.edit_generation == app.pending_refresh_generation
            {
                Journal::apply_to_tasks(app.ctx.as_ref(), &mut tasks, &href);
                app.store.insert(href, tasks);
            }

            let cfg = &app.core_config;
            app.hide_completed = cfg.hide_completed;
            app.hide_fully_completed_tags = cfg.hide_fully_completed_tags;
            app.tag_aliases = cfg.tag_aliases.clone();
            app.disabled_calendars = cfg.disabled_calendars.iter().cloned().collect();

            // A background sync finishing should not clobber a deliberate
            // user-facing state (Settings/Help) that the user opened while the
            // sync was in flight — only transition into Active otherwise.
            // A form-submitted connect that failed (warning) returns to the
            // form instead, with the error banner above the fields to fix.
            if let Some(origin) = form_origin.filter(|_| app.error_msg.is_some()) {
                app.state = origin;
            } else if !matches!(app.state, AppState::Settings | AppState::Help(..)) {
                app.state = AppState::Active;
            }
            refresh_filtered_tasks(app);

            // FIXED: Set focus to false so it doesn't steal focus from text inputs
            // when loading completes in the background.
            let scroll_cmd = scroll_to_selected(app, false);

            if app.error_msg.is_none() {
                // Continue into the full fetch: loading stays up until
                // RefreshedAll finishes. Alarms stay muted until the fetch
                // completes (or fails) so a dismissal synced from another
                // device is already in the store before any notification can
                // fire from the stale disk cache.
                app.loading = true;
                app.pending_refresh_generation = app.edit_generation;
                Task::batch(vec![
                    Task::perform(async_fetch_all_wrapper(client, cals), |res| {
                        Message::RefreshedAll(res.map_err(|e| e.to_string()))
                    }),
                    scroll_cmd,
                ])
            } else {
                // No fetch will follow (offline fallback): enable alarms on
                // the disk state now.
                if let Some(tx) = &app.alarm_tx {
                    let _ = tx.try_send(SystemEvent::EnableAlarms);
                }
                // The connection failed: release the loading state now (and any
                // refresh or external reload coalesced during it).
                Task::batch(vec![release_loading(app), scroll_cmd])
            }
        }
        Message::Loaded(Err(e)) => {
            log::error!("Connection Failed: {}", e);
            app.error_msg = Some(rust_i18n::t!("connection_failed", error = e).to_string());
            app.last_sync_failed = true;
            crate::gui::update::common::update_journal_state(app);

            if let Some(tx) = &app.alarm_tx {
                let _ = tx.try_send(SystemEvent::EnableAlarms);
            }

            if app.state != AppState::Active && app.state != AppState::Settings {
                // A connect submitted from the onboarding/settings form that
                // failed returns to that form, where the error banner sits
                // right above the fields the user needs to correct.
                if app.state == AppState::Loading
                    && let Some(origin) = app.connect_form_origin.take()
                {
                    app.state = origin;
                    return release_loading(app);
                }

                let cfg = &app.core_config;
                if !cfg.url.is_empty() {
                    app.state = AppState::Active;
                    let ctx = app.ctx.clone();
                    app.pending_refresh_generation = app.edit_generation;
                    return Task::perform(
                        async move {
                            // All disk I/O is blocking, so run it on the blocking pool
                            // (same as trigger_external_reload).
                            match tokio::task::spawn_blocking(move || {
                                let calendars = load_disk_calendars(ctx.as_ref());
                                let store_data = load_disk_store_data(ctx.as_ref(), &calendars);
                                (calendars, store_data)
                            })
                            .await
                            {
                                Ok((calendars, store_data)) => Ok((calendars, store_data)),
                                Err(e) => Err(format!("local load failed: {}", e)),
                            }
                        },
                        Message::LocalLoaded,
                    );
                } else {
                    app.state = AppState::Onboarding;
                }
            }

            release_loading(app)
        }
        Message::RefreshedAll(Ok(results)) => {
            if app.edit_generation == app.pending_refresh_generation {
                let mut store_data = Vec::with_capacity(results.len());
                for (href, mut tasks) in results {
                    Journal::apply_to_tasks(app.ctx.as_ref(), &mut tasks, &href);
                    store_data.push((href, tasks));
                }
                app.store.insert_many(store_data);
            }

            app.last_sync_failed = false;
            refresh_filtered_tasks(app);

            // The initial fetch completed: alarms may now fire against fresh
            // data (a dismissal synced from another device is already in the
            // store, so its notification will not fire or will be pruned).
            if let Some(tx) = &app.alarm_tx {
                let _ = tx.try_send(SystemEvent::EnableAlarms);
            }

            if let Some(tx) = &app.bg_tx {
                let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::SyncNow);
            }

            // FIXED: Do not steal focus after background sync completes
            Task::batch(vec![release_loading(app), scroll_to_selected(app, false)])
        }
        Message::AlarmSyncFetched(Ok(results)) => {
            // Quiet pre-fire pull requested by the alarm actor: merge the
            // fresh state into the store so a dismissal synced from another
            // device prunes both the ringing panel and the actor's pending
            // alarms. Pending local edits survive via the journal overlay.
            if app.edit_generation == app.pending_refresh_generation {
                let mut store_data = Vec::with_capacity(results.len());
                for (href, mut tasks) in results {
                    Journal::apply_to_tasks(app.ctx.as_ref(), &mut tasks, &href);
                    store_data.push((href, tasks));
                }
                app.store.insert_many(store_data);
                refresh_filtered_tasks(app);
            }
            Task::none()
        }
        Message::AlarmSyncFetched(Err(e)) => {
            log::debug!("Pre-fire fetch failed: {}", e);
            Task::none()
        }
        Message::RefreshedAll(Err(e)) => {
            log::error!("Sync warning (RefreshedAll): {}", e);
            app.error_msg = Some(rust_i18n::t!("sync_warning", msg = e).to_string());
            app.last_sync_failed = true;
            // The fetch failed: enable alarms on the disk state rather than
            // leaving them muted forever (better a possibly-stale reminder
            // than a silently missed one).
            if let Some(tx) = &app.alarm_tx {
                let _ = tx.try_send(SystemEvent::EnableAlarms);
            }
            release_loading(app)
        }
        Message::TasksRefreshed(Ok((href, mut tasks))) => {
            app.error_msg = None;
            app.last_sync_failed = false;
            if app.edit_generation == app.pending_refresh_generation {
                Journal::apply_to_tasks(app.ctx.as_ref(), &mut tasks, &href);
                app.store.insert(href.clone(), tasks);
            }

            if let Some(tx) = &app.bg_tx {
                let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::SyncNow);
            }

            // The user may have switched calendars while the fetch was in
            // flight: release the loading state regardless, and only refresh
            // the view when the fetched calendar is still the active one.
            if app.active_cal_href.as_deref() == Some(&href) {
                refresh_filtered_tasks(app);
                // FIXED: Do not steal focus after changing calendars
                Task::batch(vec![release_loading(app), scroll_to_selected(app, false)])
            } else {
                release_loading(app)
            }
        }
        Message::TasksRefreshed(Err(e)) => {
            log::error!("Fetch failed (TasksRefreshed): {}", e);
            app.error_msg = Some(rust_i18n::t!("error_fetch_failed", error = e).to_string());
            app.last_sync_failed = true;
            release_loading(app)
        }
        Message::MigrationComplete(Ok(count)) => {
            app.error_msg = Some(crate::i18n::t_plural("migration_complete_moved", count));
            refresh_filtered_tasks(app);
            Task::batch(vec![
                release_loading(app),
                Task::perform(async { Ok::<(), String>(()) }, |_| Message::Refresh),
            ])
        }
        Message::MigrationComplete(Err(e)) => {
            log::error!("Migration failed: {}", e);
            app.error_msg = Some(rust_i18n::t!("migration_failed", error = e).to_string());
            release_loading(app)
        }
        _ => Task::none(),
    }
}

/// Starts the disk reload triggered by an external change (another cfait
/// instance wrote the data or cache files). Marks the app as loading and
/// routes the work to the background worker when one is available, falling
/// back to a direct blocking-pool load otherwise.
pub(crate) fn trigger_external_reload(app: &mut GuiApp) -> Task<Message> {
    app.loading = true;
    app.error_msg = None;
    app.pending_refresh_generation = app.edit_generation;

    // Prefer the background worker: channel FIFO guarantees its pending
    // Batches (disk writes) complete before the reload reads the disk,
    // and the worker's store is refreshed in the same pass.
    let routed = app
        .bg_tx
        .as_ref()
        .is_some_and(|tx| tx.try_send(WorkerCommand::FlushAndLoad).is_ok());

    if routed {
        Task::none()
    } else {
        // Fallback: no worker (or its channel is full). Load directly.
        let ctx = app.ctx.clone();
        Task::perform(
            async move {
                // All disk I/O (config + calendars + tasks) is blocking, so run
                // the whole reload on the blocking pool, not the runtime worker.
                match tokio::task::spawn_blocking(move || {
                    crate::config::Config::invalidate_cache();
                    let cfg = crate::config::Config::load_with_credentials(ctx.as_ref())
                        .unwrap_or_default();
                    let (cals, tasks) = crate::cache::Cache::load_all_disk_state(
                        ctx.as_ref(),
                        cfg.enable_local_mode,
                    );
                    (Box::new(cfg), cals, tasks)
                })
                .await
                {
                    Ok((cfg, cals, tasks)) => Ok((cfg, cals, tasks)),
                    Err(e) => Err(format!("external reload failed: {}", e)),
                }
            },
            |res| match res {
                Ok((cfg, cals, tasks)) => Message::ExternalReloaded(cfg, cals, tasks),
                // Route the failure through LocalLoaded so the store is left
                // untouched and the loading state is released.
                Err(e) => Message::LocalLoaded(Err(e)),
            },
        )
    }
}

/// Releases the loading state once a load has finished and, if a refresh or
/// external reload was coalesced while the load was in flight, re-dispatches
/// it now. Returns the follow-up task (`Task::none()` when nothing was
/// pending).
pub(crate) fn release_loading(app: &mut GuiApp) -> Task<Message> {
    app.loading = false;
    app.syncing = false;
    let pending_external_reload = app.pending_external_reload;
    let pending_refresh = app.pending_refresh;
    app.pending_external_reload = false;
    app.pending_refresh = false;

    let mut tasks = Vec::new();
    if pending_external_reload {
        tasks.push(trigger_external_reload(app));
    }
    if pending_refresh {
        // Re-dispatch the coalesced refresh. If the external reload above just
        // started, it will coalesce again and run after that one instead.
        tasks.push(Task::perform(async { Ok::<(), String>(()) }, |_| {
            Message::Refresh
        }));
    }
    match tasks.len() {
        0 => Task::none(),
        1 => tasks.pop().unwrap(),
        _ => Task::batch(tasks),
    }
}
