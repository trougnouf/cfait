// SPDX-License-Identifier: GPL-3.0-or-later
// Handles settings and onboarding messages.

use crate::cache::Cache;

use crate::gui::async_ops::*;
use crate::gui::message::Message;
use crate::gui::state::{AppState, GuiApp};
use crate::gui::update::common::{
    apply_alias_retroactively, cancel_edit_sessions_for_calendar_change, dispatch_intent,
    flash_info_message, refresh_filtered_tasks, save_config,
};
use crate::model::{find_useless_alias_values, parser::validate_alias_integrity};
use crate::storage::{LOCAL_CALENDAR_HREF, LocalCalendarRegistry, LocalStorage};
use iced::Task;
use std::sync::Arc;

fn update_tab_visibility<F>(
    app: &mut GuiApp,
    val: bool,
    field: F,
    mode: crate::gui::state::SidebarMode,
) -> bool
where
    F: FnOnce(&mut GuiApp) -> &mut bool,
{
    if !val {
        let others = [
            app.show_calendars_tab,
            app.show_tags_tab,
            app.show_locations_tab,
            app.show_goals_tab,
            app.show_journal_tab,
        ]
        .iter()
        .filter(|&&v| v)
        .count();
        if others <= 1 {
            return false;
        }
    }
    *field(app) = val;
    if !val && app.sidebar_mode == mode {
        app.sidebar_mode = if app.show_calendars_tab {
            crate::gui::state::SidebarMode::Calendars
        } else if app.show_tags_tab {
            crate::gui::state::SidebarMode::Categories
        } else if app.show_locations_tab {
            crate::gui::state::SidebarMode::Locations
        } else if app.show_goals_tab {
            crate::gui::state::SidebarMode::Goals
        } else {
            crate::gui::state::SidebarMode::Journal
        };
    }
    true
}

/// Clear the alias editor form.
fn reset_alias_inputs(app: &mut GuiApp) {
    app.editing_alias_key = None;
    app.alias_input_key.clear();
    app.alias_input_values.clear();
}

/// Applies the location coordinates dialog input for `name`: parses
/// "lat, lon" (empty input clears the coordinates), writes the geo: value
/// into the location's alias through the core helper, and persists the
/// config (which also syncs the settings payload to other devices).
fn submit_location_coords(app: &mut GuiApp, name: &str, input: &str) -> Task<Message> {
    let input = input.trim();
    if crate::model::parser::is_here_keyword(input) {
        // The GUI has no GPS to resolve the keyword with (Android resolves
        // it to the current position); recognize it and say so honestly.
        app.error_msg = Some(rust_i18n::t!("could_not_determine_location").to_string());
        return Task::none();
    }
    let coords = if input.is_empty() {
        None
    } else {
        match crate::model::parser::parse_geo_coords(input) {
            Some(c) => Some(c),
            None => {
                app.error_msg = Some(rust_i18n::t!("location_coords_invalid").to_string());
                return Task::none();
            }
        }
    };
    if let Err(e) = crate::model::set_location_coords(&mut app.tag_aliases, name, coords) {
        app.error_msg = Some(e);
        return Task::none();
    }
    save_config(app);
    app.location_coords_target = None;
    app.location_coords_input.clear();
    let msg = if coords.is_some() {
        rust_i18n::t!("location_coords_saved", name = name).to_string()
    } else {
        rust_i18n::t!("location_coords_cleared", name = name).to_string()
    };
    flash_info_message(app, msg)
}

/// Applies the current-location dialog input via the shared core validator:
/// empty clears the pointer, raw coordinates are stored canonically as
/// `geo:lat,lon`, a place name must be known AND have coordinates (so the
/// pointer always resolves), and the `here` keyword is recognized but
/// unresolvable without GPS. Stored on the per-device config (excluded from
/// the settings sync payload).
fn submit_current_location(app: &mut GuiApp, input: &str) -> Task<Message> {
    let known: Vec<String> = app
        .cached_locations
        .iter()
        .map(|l| l.full_key.clone())
        .collect();
    let coords = crate::model::parser::location_coords_from_aliases(&app.tag_aliases);
    let value = match crate::model::parse_current_location_input(input, &known, &coords) {
        Ok(v) => v,
        Err(e) => {
            app.error_msg = Some(match e {
                crate::model::CurrentLocationError::HereKeyword => {
                    rust_i18n::t!("could_not_determine_location").to_string()
                }
                crate::model::CurrentLocationError::UnknownPlace => {
                    rust_i18n::t!("current_location_invalid").to_string()
                }
                crate::model::CurrentLocationError::PlaceWithoutCoords => {
                    rust_i18n::t!("current_location_no_coords").to_string()
                }
            });
            return Task::none();
        }
    };
    app.core_config.current_location = value.clone();
    save_config(app);
    app.current_location_target = None;
    app.current_location_input.clear();
    let msg = match &value {
        Some(v) => rust_i18n::t!("current_location_saved", name = v.as_str()).to_string(),
        None => rust_i18n::t!("current_location_cleared").to_string(),
    };
    flash_info_message(app, msg)
}

/// Clear the goal editor form back to its defaults.
fn reset_goal_inputs(app: &mut GuiApp) {
    app.editing_goal_key = None;
    app.goal_input_key.clear();
    app.goal_input_target.clear();
    app.goal_input_amount = "1".to_string();
    app.goal_input_type = crate::config::GoalType::Count;
    app.goal_input_unit = crate::config::IntervalUnit::Weeks;
}

/// The user-facing summary of a successful ICS import.
fn import_success_message(count: usize, file_name: &str) -> String {
    if count == 1 {
        rust_i18n::t!("import_success_from_file.one", file = file_name).to_string()
    } else {
        rust_i18n::t!(
            "import_success_from_file.other",
            count = count,
            file = file_name
        )
        .to_string()
    }
}

/// Import ICS content into a calendar. Local calendars are written to disk;
/// remote calendars create tasks through the controller so the journal can
/// sync them.
async fn import_ics_into(
    ctx: Arc<dyn crate::context::AppContext>,
    controller: crate::controller::TaskController,
    href: &str,
    content: &str,
) -> Result<usize, String> {
    if href.starts_with("local://") {
        LocalStorage::import_from_ics(ctx.as_ref(), href, content).map_err(|e| e.to_string())
    } else {
        let tasks = LocalStorage::parse_ics(href, content)
            .map_err(|e| rust_i18n::t!("import_failed", error = e.to_string()).to_string())?;
        let mut count = 0;
        for task in tasks {
            if controller.create_task(task).await.is_ok() {
                count += 1;
            }
        }
        if count == 0 {
            return Err(rust_i18n::t!("import_no_tasks").to_string());
        }
        Ok(count)
    }
}

pub fn apply_config_to_app(app: &mut GuiApp, config: &crate::config::Config) -> Task<Message> {
    // A calendar change invalidates every buffer rendered under the old
    // system: flush and close edit sessions before switching (so their
    // text parses under the system it was rendered in), then re-render the
    // journal editor under the new one at the end of this function.
    let calendar_changed = app.calendar_system != config.calendar_system;
    let journal_open = calendar_changed && app.journal_editing_uid.is_some();
    if journal_open {
        crate::gui::update::view::flush_journal_save(app);
    }
    let had_sessions = calendar_changed && cancel_edit_sessions_for_calendar_change(app);

    app.core_config = config.clone();
    app.sort_calendars();
    app.hidden_calendars = config.hidden_calendars.clone().into_iter().collect();
    app.disabled_calendars = config.disabled_calendars.clone().into_iter().collect();
    app.sort_cutoff_days = config.sort_cutoff_days;
    app.tag_aliases = config.tag_aliases.clone();
    app.hide_completed = config.hide_completed;
    app.hide_fully_completed_tags = config.hide_fully_completed_tags;
    app.hide_aliases_in_sidebar = config.hide_aliases_in_sidebar;
    app.blur_when_unfocused = config.blur_when_unfocused;
    app.show_inline_descriptions = config.show_inline_descriptions;
    app.sort_standard_by_priority = config.sort_standard_by_priority;
    app.paused_sort_behavior = config.paused_sort_behavior;
    app.sort_tiebreak_recent = config.sort_tiebreak_recent;
    app.sort_preset = config.sort_preset;
    app.date_format = config.date_format;
    crate::model::parser::set_configured_date_formats(config.date_format.chrono_formats());
    app.calendar_system = config.calendar_system;
    crate::model::calendar::set_calendar_system(config.calendar_system);
    app.ui_scale = config.ui_scale;
    app.show_priority_numbers = config.show_priority_numbers;
    app.sync_settings = config.sync_settings;
    app.current_theme = config.theme;
    app.quick_filter_term = config.quick_filter_term.clone();
    app.quick_filter_icon = config.quick_filter_icon.clone();
    app.show_quick_filter = config.show_quick_filter;
    app.show_calendars_tab = config.show_calendars_tab;
    app.show_tags_tab = config.show_tags_tab;
    app.show_locations_tab = config.show_locations_tab;
    app.show_goals_tab = config.show_goals_tab;
    app.show_journal_tab = config.show_journal_tab;

    let at_least_one_tab = app.show_calendars_tab
        || app.show_tags_tab
        || app.show_locations_tab
        || app.show_goals_tab
        || app.show_journal_tab;
    if !at_least_one_tab {
        app.show_calendars_tab = true;
    }

    app.verify_sidebar_mode();
    app.sidebar_is_hidden = config.sidebar_is_hidden;
    app.sort_collections_by_size = config.sort_collections_by_size;

    app.urgent_days = config.urgent_days_horizon;
    app.urgent_prio = config.urgent_priority_threshold;
    app.default_priority = config.default_priority;
    app.start_grace_period_days = config.start_grace_period_days;
    app.auto_reminders = config.auto_reminders;
    app.default_reminder_time = config.default_reminder_time.clone();
    app.snooze_short_mins = config.snooze_short_mins;
    app.create_events_for_tasks = config.create_events_for_tasks;
    app.delete_events_on_completion = config.delete_events_on_completion;
    app.snooze_long_mins = config.snooze_long_mins;
    app.auto_refresh_interval_mins = config.auto_refresh_interval_mins;
    app.strikethrough_completed = config.strikethrough_completed;
    app.dim_future_tasks = config.dim_future_tasks;
    app.trash_retention_days = config.trash_retention_days;
    app.sessions_count_as_completions = config.sessions_count_as_completions;
    app.session.expanded_tags = config.expanded_tags.clone();
    app.session.expanded_locations = config.expanded_locations.clone();
    app.pinned_actions = config.pinned_actions.clone();

    app.ob_sort_days_input = match config.sort_cutoff_days {
        Some(d) => d.to_string(),
        None => "".to_string(),
    };
    app.ob_urgent_days_input = app.urgent_days.to_string();
    app.ob_urgent_prio_input = app.urgent_prio.to_string();
    app.ob_default_priority_input = app.default_priority.to_string();
    app.ob_start_grace_input = app.start_grace_period_days.to_string();
    app.ob_snooze_short_input =
        crate::model::parser::format_duration_compact(config.snooze_short_mins);
    app.ob_snooze_long_input =
        crate::model::parser::format_duration_compact(config.snooze_long_mins);
    app.ob_auto_refresh_input =
        crate::model::parser::format_duration_compact(config.auto_refresh_interval_mins);
    app.ob_trash_retention_input = config.trash_retention_days.to_string();
    app.ob_default_duration_goal_mins_input = config.default_duration_goal_mins.to_string();
    app.ob_max_done_roots_input = config.max_done_roots.to_string();
    app.ob_max_done_subtasks_input = config.max_done_subtasks.to_string();
    app.ob_quick_filter_term_input = config.quick_filter_term.clone();
    app.ob_quick_filter_icon_input = config.quick_filter_icon.clone();
    app.log_level = config.log_level;
    app.first_day_of_week = config.first_day_of_week;
    crate::system::set_log_level(config.log_level.to_level_filter());

    if calendar_changed {
        if journal_open {
            crate::gui::update::view::reload_journal_editor(app);
        }
        if had_sessions || journal_open {
            return flash_info_message(
                app,
                rust_i18n::t!("edit_cancelled_calendar_changed").to_string(),
            );
        }
    }
    Task::none()
}

pub fn handle(app: &mut GuiApp, message: Message) -> Task<Message> {
    match message {
        Message::ConfigLoaded(Ok(config_box)) => {
            let config = *config_box;

            app.config_loaded = true;
            app.ob_password_visible = false;
            let locals = LocalCalendarRegistry::load(app.ctx.as_ref()).unwrap_or_default();
            app.local_cals_editing = locals.clone();

            app.remote_cals_editing = app
                .calendars
                .iter()
                .filter(|c| !c.href.starts_with("local://"))
                .cloned()
                .collect();

            app.ob_url = config.url.clone();
            app.ob_local_url = config.local_url.clone();
            app.ob_local_url_expanded = false;
            app.ob_user = config.username.clone();
            app.ob_pass = config.password.clone();
            app.ob_auth_mode = config.auth_mode;
            app.ob_oidc_issuer = config.oidc_issuer.clone();
            app.ob_oidc_client_id = config.oidc_client_id.clone();
            app.ob_oidc_signed_in =
                crate::client::oidc::load_bundle(&config.oidc_keyring_key()).is_some();
            app.ob_oidc_signing_in = false;
            app.ob_insecure = config.allow_insecure_certs;
            app.ob_tls_client_cert_path = config.tls_client_cert_path.clone().unwrap_or_default();
            app.ob_tls_client_key_path = config.tls_client_key_path.clone().unwrap_or_default();
            app.ob_default_cal = config.default_calendar.clone();

            let config_flash = apply_config_to_app(app, &config);

            let mut cached_cals = Cache::load_calendars(app.ctx.as_ref()).unwrap_or_default();

            for loc in locals {
                if !cached_cals.iter().any(|c| c.href == loc.href) {
                    cached_cals.push(loc);
                }
            }
            app.calendars = cached_cals;
            app.sort_calendars();

            app.store.clear();

            for cal in &app.calendars {
                if cal.href.starts_with("local://") {
                    if let Ok(mut tasks) = LocalStorage::load_for_href(app.ctx.as_ref(), &cal.href)
                    {
                        crate::journal::Journal::apply_to_tasks(
                            app.ctx.as_ref(),
                            &mut tasks,
                            &cal.href,
                        );
                        app.store.insert(cal.href.clone(), tasks);
                    }
                } else if let Ok((mut tasks, _)) = Cache::load(app.ctx.as_ref(), &cal.href) {
                    crate::journal::Journal::apply_to_tasks(
                        app.ctx.as_ref(),
                        &mut tasks,
                        &cal.href,
                    );
                    app.store.insert(cal.href.clone(), tasks);
                }
            }

            let mut target_href = None;
            if let Some(def) = &app.ob_default_cal
                && let Some(cal) = app
                    .calendars
                    .iter()
                    .find(|c| c.name == *def || c.href == *def)
            {
                if app.hidden_calendars.contains(&cal.href) {
                    app.hidden_calendars.remove(&cal.href);
                }
                target_href = Some(cal.href.clone());
            }

            if target_href.is_none() {
                target_href = app
                    .calendars
                    .iter()
                    .find(|c| {
                        !app.hidden_calendars.contains(&c.href)
                            && !app.disabled_calendars.contains(&c.href)
                            && !crate::storage::is_system_calendar(&c.href)
                    })
                    .map(|c| c.href.clone());
            }

            if target_href.is_none() {
                target_href = Some(LOCAL_CALENDAR_HREF.to_string());
            }
            app.active_cal_href = target_href.clone();
            app.ob_default_cal = target_href;

            refresh_filtered_tasks(app);
            app.state = AppState::Active;
            app.loading = true;
            app.syncing = true;
            Task::batch(vec![
                config_flash,
                Task::perform(connect_and_fetch_wrapper(app.ctx.clone(), config), |res| {
                    Message::Loaded(res.map_err(|e| e.to_string()))
                }),
            ])
        }
        Message::ConfigUpdated(config_box) => {
            let config = *config_box;
            let config_flash = apply_config_to_app(app, &config);

            // Refresh UI without full reload
            refresh_filtered_tasks(app);
            config_flash
        }

        Message::ConfigLoaded(Err(e)) => {
            app.state = AppState::Onboarding;
            if !e.contains("Config file not found") {
                app.error_msg = Some(
                    rust_i18n::t!("config_error_prefix", error = e)
                        .to_string()
                        .trim()
                        .to_owned(),
                );
                app.config_was_corrupted = true;
            } else {
                // First run: the async load has finished and no real config
                // exists on disk to protect, so saves must go through —
                // otherwise onboarding's Save & connect would silently
                // connect with the empty pre-load defaults and discard the
                // typed credentials.
                app.config_loaded = true;
            }
            Task::none()
        }
        Message::ObUrlChanged(v) => {
            app.ob_url = v;
            Task::none()
        }
        Message::ObLocalUrlChanged(v) => {
            app.ob_local_url = v;
            Task::none()
        }
        Message::ToggleObLocalUrl => {
            app.ob_local_url_expanded = !app.ob_local_url_expanded;
            Task::none()
        }
        Message::ObUserChanged(v) => {
            app.ob_user = v;
            Task::none()
        }
        Message::ObPassChanged(v) => {
            app.ob_pass = v;
            Task::none()
        }
        Message::ToggleObPasswordVisibility => {
            app.ob_password_visible = !app.ob_password_visible;
            Task::none()
        }
        Message::ObAuthModeChanged(mode) => {
            app.ob_auth_mode = mode;
            Task::none()
        }
        Message::ObOidcIssuerChanged(v) => {
            app.ob_oidc_issuer = v;
            Task::none()
        }
        Message::ObOidcClientIdChanged(v) => {
            app.ob_oidc_client_id = v;
            Task::none()
        }
        Message::OidcSignIn => {
            if app.ob_oidc_signing_in {
                return Task::none();
            }
            let issuer = app.ob_oidc_issuer.trim().to_string();
            let client_id = app.ob_oidc_client_id.trim().to_string();
            if issuer.is_empty() || client_id.is_empty() {
                app.error_msg = Some(rust_i18n::t!("oidc_missing_fields").to_string());
                return Task::none();
            }
            app.ob_oidc_signing_in = true;
            let scope = app.core_config.oidc_scope.clone();
            let secret = app
                .core_config
                .oidc_client_secret_command
                .as_ref()
                .filter(|c| !c.trim().is_empty())
                .and_then(|cmd| crate::config::Config::run_password_command(cmd).ok());
            Task::perform(
                async move {
                    crate::client::oidc::pkce_login(&issuer, &client_id, secret, scope.as_deref())
                        .await
                },
                |res| Message::OidcSignInResult(res.map_err(|e| e.to_string())),
            )
        }
        Message::OidcSignInResult(Ok(bundle)) => {
            app.ob_oidc_signing_in = false;
            let key = app.core_config.oidc_keyring_key();
            match crate::client::oidc::save_bundle(&key, &bundle) {
                Ok(()) => {
                    app.ob_oidc_signed_in = true;
                    app.ob_auth_mode = crate::config::AuthMode::Oidc;
                    save_config(app);
                    flash_info_message(app, rust_i18n::t!("oidc_signin_success").to_string())
                }
                Err(e) => {
                    app.error_msg = Some(format!("OIDC sign-in failed: {e}"));
                    Task::none()
                }
            }
        }
        Message::OidcSignInResult(Err(e)) => {
            app.ob_oidc_signing_in = false;
            app.error_msg = Some(e);
            Task::none()
        }
        Message::OidcSignOut => {
            app.ob_oidc_signed_in = false;
            app.ob_oidc_signing_in = false;
            crate::client::oidc::clear_bundle(&app.core_config.oidc_keyring_key());
            save_config(app);
            flash_info_message(app, rust_i18n::t!("oidc_signout_done").to_string())
        }
        Message::ObDefaultCalChanged(v) => {
            app.ob_default_cal = Some(v);
            save_config(app);
            Task::none()
        }
        Message::SetTlsClientCertPath(val) => {
            app.ob_tls_client_cert_path = val;
            Task::none()
        }
        Message::SetTlsClientKeyPath(val) => {
            app.ob_tls_client_key_path = val;
            Task::none()
        }
        Message::ThemeChanged(theme) => {
            app.current_theme = theme;
            save_config(app);
            Task::none()
        }
        Message::ObSubmit => {
            app.ob_password_visible = false;
            app.calendars.retain(|c| !c.href.starts_with("local://"));
            app.calendars.extend(app.local_cals_editing.clone());
            app.sort_calendars();

            if app.ob_sort_days_input.trim().is_empty() {
                app.sort_cutoff_days = None;
            } else if let Ok(n) = app.ob_sort_days_input.trim().parse::<u32>() {
                app.sort_cutoff_days = Some(n);
            }

            let config_to_save = save_config(app);

            // Remember which form submitted this connect so a failure can
            // return there (with the error banner) instead of dumping the
            // user into the empty main view.
            if matches!(app.state, AppState::Onboarding | AppState::Settings) {
                app.connect_form_origin = Some(app.state);
            }

            app.state = AppState::Loading;
            app.error_msg = Some(rust_i18n::t!("connecting").to_string());

            Task::perform(
                connect_and_fetch_wrapper(app.ctx.clone(), config_to_save),
                |res| Message::Loaded(res.map_err(|e| e.to_string())),
            )
        }
        Message::OpenSettings => {
            let cfg = &app.core_config;
            app.ob_password_visible = false;
            app.ob_url = cfg.url.clone();
            app.ob_local_url = cfg.local_url.clone();
            app.ob_local_url_expanded = false;
            app.ob_user = cfg.username.clone();
            // app.ob_pass is already securely held in memory from startup
            app.ob_auth_mode = cfg.auth_mode;
            app.ob_oidc_issuer = cfg.oidc_issuer.clone();
            app.ob_oidc_client_id = cfg.oidc_client_id.clone();
            app.ob_oidc_signed_in =
                crate::client::oidc::load_bundle(&cfg.oidc_keyring_key()).is_some();
            app.ob_oidc_signing_in = false;

            app.remote_cals_editing = app
                .calendars
                .iter()
                .filter(|c| !c.href.starts_with("local://"))
                .cloned()
                .collect();

            let mut target_href = cfg.default_calendar.clone();
            if let Some(ref def) = target_href
                && let Some(found) = app
                    .calendars
                    .iter()
                    .find(|c| c.name == *def || c.href == *def)
            {
                target_href = Some(found.href.clone());
            }
            app.ob_default_cal = target_href;
            app.hide_completed = cfg.hide_completed;
            app.hide_fully_completed_tags = cfg.hide_fully_completed_tags;
            app.hide_aliases_in_sidebar = cfg.hide_aliases_in_sidebar;
            app.ob_insecure = cfg.allow_insecure_certs;
            app.ob_tls_client_cert_path = cfg.tls_client_cert_path.clone().unwrap_or_default();
            app.ob_tls_client_key_path = cfg.tls_client_key_path.clone().unwrap_or_default();
            app.hidden_calendars = cfg.hidden_calendars.iter().cloned().collect();
            app.tag_aliases = cfg.tag_aliases.clone();
            app.sort_cutoff_days = cfg.sort_cutoff_days;
            app.current_theme = cfg.theme;
            app.ob_sort_days_input = match cfg.sort_cutoff_days {
                Some(d) => d.to_string(),
                None => "".to_string(),
            };
            app.trash_retention_days = cfg.trash_retention_days;
            app.ob_trash_retention_input = cfg.trash_retention_days.to_string();

            app.ob_quick_filter_term_input = cfg.quick_filter_term.clone();
            app.ob_quick_filter_icon_input = cfg.quick_filter_icon.clone();
            app.show_quick_filter = cfg.show_quick_filter;
            app.sidebar_is_hidden = cfg.sidebar_is_hidden;
            app.log_level = cfg.log_level;
            app.state = AppState::Settings;

            reset_alias_inputs(app);

            Task::none()
        }
        Message::CancelSettings => {
            app.ob_password_visible = false;
            app.verify_sidebar_mode();
            app.calendars.retain(|c| !c.href.starts_with("local://"));
            app.calendars.extend(app.local_cals_editing.clone());
            app.sort_calendars();

            reset_alias_inputs(app);

            save_config(app);
            refresh_filtered_tasks(app);
            app.state = AppState::Active;
            Task::none()
        }
        Message::ObSubmitOffline => {
            app.ob_password_visible = false;
            app.ob_url.clear();
            app.ob_local_url.clear();
            app.ob_user.clear();
            app.ob_pass.clear();

            let config_to_save = save_config(app);

            // Going offline is deliberate: even a failure lands in the main
            // view, not back in the form.
            app.connect_form_origin = None;

            app.state = AppState::Loading;
            Task::perform(
                connect_and_fetch_wrapper(app.ctx.clone(), config_to_save),
                |res| Message::Loaded(res.map_err(|e| e.to_string())),
            )
        }
        Message::AliasKeyInput(v) => {
            app.alias_input_key = v;
            Task::none()
        }
        Message::AliasValueInput(v) => {
            app.alias_input_values = v;
            Task::none()
        }
        Message::EditAlias(key, vals) => {
            app.editing_alias_key = Some(key.clone());
            app.alias_input_key = if key.starts_with("@@") {
                key
            } else {
                format!("#{}", key)
            };
            app.alias_input_values = vals;
            Task::none()
        }
        Message::CancelEditAlias => {
            reset_alias_inputs(app);
            reset_goal_inputs(app);

            Task::none()
        }
        Message::AddAlias => {
            if !app.alias_input_key.is_empty() && !app.alias_input_values.is_empty() {
                let tags = crate::model::parser::parse_alias_values(&app.alias_input_values);

                if !tags.is_empty() {
                    let raw_key = app.alias_input_key.trim();
                    let key = if raw_key.starts_with("@@") {
                        raw_key.to_string()
                    } else if raw_key.to_lowercase().starts_with("loc:") {
                        format!("@@{}", raw_key[4..].trim())
                    } else {
                        raw_key.trim_start_matches('#').to_string()
                    };

                    let useless = find_useless_alias_values(&tags);
                    match validate_alias_integrity(&key, &tags, &app.tag_aliases) {
                        Ok(_) => {
                            // If we were editing and changed the key, remove the old one
                            if let Some(old_key) = &app.editing_alias_key
                                && old_key != &key
                            {
                                app.tag_aliases.remove(old_key);
                            }
                            app.tag_aliases.insert(key.clone(), tags.clone());
                            reset_alias_inputs(app);
                            app.error_msg = None;
                            save_config(app);

                            let modified_tasks = apply_alias_retroactively(app, &key, &tags);
                            if !modified_tasks.is_empty() {
                                let actions: Vec<_> = modified_tasks
                                    .into_iter()
                                    .map(crate::journal::Action::Update)
                                    .collect();
                                if let Some(tx) = &app.bg_tx {
                                    let _ = tx.try_send(
                                        crate::gui::async_ops::WorkerCommand::Batch(actions),
                                    );
                                }
                            }
                            if !useless.is_empty() {
                                return flash_info_message(
                                    app,
                                    rust_i18n::t!(
                                        "alias_useless_values",
                                        values = useless.join(", ")
                                    )
                                    .to_string(),
                                );
                            }
                            Task::none()
                        }
                        Err(e) => {
                            app.error_msg = Some(format!(
                                "{}",
                                rust_i18n::t!("error_adding_alias", error = e)
                            ));
                            Task::none()
                        }
                    }
                } else {
                    Task::none()
                }
            } else {
                Task::none()
            }
        }
        Message::RemoveAlias(key) => {
            if app.editing_alias_key.as_ref() == Some(&key) {
                reset_alias_inputs(app);
            }
            app.tag_aliases.remove(&key);
            save_config(app);
            Task::none()
        }
        Message::GoalKeyInput(v) => {
            app.goal_input_key = v;
            Task::none()
        }
        Message::GoalTargetInput(v) => {
            if v.is_empty() || v.chars().all(|c| c.is_ascii_alphanumeric()) {
                app.goal_input_target = v;
            }
            Task::none()
        }
        Message::GoalTypeChanged(t) => {
            app.goal_input_type = t;
            Task::none()
        }
        Message::GoalAmountChanged(v) => {
            if v.is_empty() || v.chars().all(|c| c.is_numeric()) {
                app.goal_input_amount = v;
            }
            Task::none()
        }
        Message::GoalUnitChanged(u) => {
            app.goal_input_unit = u;
            Task::none()
        }
        Message::EditGoal(key, goal) => {
            app.editing_goal_key = Some(key.clone());
            app.goal_input_key = key;
            app.goal_input_type = goal.goal_type;
            app.goal_input_target = goal.target.to_string();
            app.goal_input_amount = goal.interval.amount.to_string();
            app.goal_input_unit = goal.interval.unit;
            Task::none()
        }
        Message::CancelEditGoal => {
            reset_goal_inputs(app);
            Task::none()
        }
        Message::AddGoal => {
            let mut key = app.goal_input_key.trim().to_string();
            if key.to_lowercase().starts_with("loc:") {
                key = format!("@@{}", key[4..].trim());
            } else if !key.starts_with('#') && !key.starts_with("@@") {
                key = format!("#{}", key);
            }
            let target_str = app.goal_input_target.trim();

            let target = if app.goal_input_type == crate::config::GoalType::Duration {
                crate::model::parser::parse_duration(target_str)
                    .unwrap_or_else(|| target_str.parse().unwrap_or(0))
            } else {
                target_str.parse().unwrap_or(0)
            };

            if !key.is_empty() && target > 0 {
                let old_config = app.core_config.clone();

                if let Some(old_key) = &app.editing_goal_key
                    && old_key != &key
                {
                    app.core_config.goals.remove(old_key);
                }

                let amount = app.goal_input_amount.parse().unwrap_or(1).max(1);
                let goal = crate::config::Goal {
                    goal_type: app.goal_input_type,
                    target,
                    interval: crate::config::Interval {
                        amount,
                        unit: app.goal_input_unit,
                    },
                };

                app.core_config.goals.insert(key, goal);
                app.core_config
                    .update_sync_timestamp_if_changed(&old_config);

                if app.core_config.settings_updated_at != old_config.settings_updated_at
                    && let Some(tx) = &app.bg_tx
                {
                    let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::SyncNow);
                }

                reset_goal_inputs(app);

                save_config(app);
            }
            Task::none()
        }
        Message::RemoveGoal(key) => {
            if app.editing_goal_key.as_ref() == Some(&key) {
                reset_goal_inputs(app);
            }
            let old_config = app.core_config.clone();
            app.core_config.goals.remove(&key);
            app.core_config
                .update_sync_timestamp_if_changed(&old_config);

            if app.core_config.settings_updated_at != old_config.settings_updated_at
                && let Some(tx) = &app.bg_tx
            {
                let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::SyncNow);
            }

            save_config(app);
            Task::none()
        }
        Message::SetDefaultReminderTime(val) => {
            app.default_reminder_time = val;
            save_config(app);
            Task::none()
        }
        Message::SetLanguage(lang) => {
            let lang_opt = if lang == "auto" {
                None
            } else {
                Some(lang.clone())
            };
            app.language = lang_opt.clone();
            if let Some(ref l) = lang_opt {
                crate::config::set_locale_with_fallback(l);
            } else if let Some(sys_lang) = sys_locale::get_locale() {
                crate::config::set_locale_with_fallback(&sys_lang);
            } else {
                crate::model::parser::rebuild_lexicon();
            }
            app.core_config.language = app.language.clone();
            if app.config_loaded {
                let _ = app.core_config.save(app.ctx.as_ref());
            }
            Task::none()
        }
        Message::SetFirstDayOfWeek(val) => {
            app.first_day_of_week = val;
            save_config(app);
            Task::none()
        }
        Message::ToggleAdvancedSettings(val) => {
            app.show_advanced_settings = val;
            Task::none()
        }
        Message::SetLogLevel(level) => {
            app.log_level = level;
            app.core_config.log_level = level;
            save_config(app);
            crate::system::set_log_level(level.to_level_filter());
            Task::none()
        }
        Message::TogglePinnedAction(action, enabled) => {
            if enabled {
                if !app.pinned_actions.contains(&action) {
                    app.pinned_actions.push(action);
                }
            } else {
                app.pinned_actions.retain(|a| *a != action);
            }
            save_config(app);
            Task::none()
        }
        Message::MoveCalendar(href, direction) => {
            let mut current_order = app.core_config.collection_order.clone();
            for cal in &app.calendars {
                if !current_order.contains(&cal.href)
                    && !crate::storage::is_system_calendar(&cal.href)
                {
                    current_order.push(cal.href.clone());
                }
            }
            if let Some(idx) = current_order.iter().position(|h| h == &href) {
                let new_idx = (idx as i32 + direction as i32)
                    .clamp(0, (current_order.len() - 1) as i32)
                    as usize;
                if idx != new_idx {
                    current_order.swap(idx, new_idx);
                    app.core_config.collection_order = current_order;
                    save_config(app);
                    app.sort_calendars();
                    refresh_filtered_tasks(app);
                }
            }
            Task::none()
        }

        Message::SetNumericField(field, val) => {
            if val.is_empty() || val.chars().all(|c| c.is_numeric()) {
                // Helper: set the input string and parse into a target field.
                // `input` is the ob_*_input field, `target` is the parsed config field.
                macro_rules! set_num {
                    ($input:ident, $target:expr) => {{
                        app.$input = val.clone();
                        if let Ok(n) = val.trim().parse() {
                            $target = n;
                        }
                    }};
                    ($input:ident) => {{
                        app.$input = val.clone();
                    }};
                }
                match field {
                    crate::gui::message::NumericField::SortDays => {
                        app.ob_sort_days_input = val.clone();
                        app.sort_cutoff_days = if val.trim().is_empty() {
                            None
                        } else {
                            val.trim().parse().ok()
                        };
                    }
                    crate::gui::message::NumericField::UrgentDays => {
                        set_num!(ob_urgent_days_input, app.urgent_days);
                    }
                    crate::gui::message::NumericField::UrgentPrio => {
                        set_num!(ob_urgent_prio_input, app.urgent_prio);
                    }
                    crate::gui::message::NumericField::DefaultPriority => {
                        app.ob_default_priority_input = val.clone();
                        if let Ok(n) = val.trim().parse()
                            && n > 0
                        {
                            app.default_priority = n;
                        }
                    }
                    crate::gui::message::NumericField::StartGrace => {
                        set_num!(ob_start_grace_input, app.start_grace_period_days);
                    }
                    crate::gui::message::NumericField::TrashRetention => {
                        set_num!(ob_trash_retention_input, app.trash_retention_days);
                    }
                    crate::gui::message::NumericField::DefaultDurationGoal => {
                        app.ob_default_duration_goal_mins_input = val.clone();
                        if let Ok(n) = val.trim().parse() {
                            app.core_config.default_duration_goal_mins = n;
                        }
                    }
                    crate::gui::message::NumericField::MaxDoneRoots => {
                        set_num!(ob_max_done_roots_input);
                    }
                    crate::gui::message::NumericField::MaxDoneSubtasks => {
                        set_num!(ob_max_done_subtasks_input);
                    }
                }
                save_config(app);
                refresh_filtered_tasks(app);
            }
            Task::none()
        }
        Message::SetStringField(field, val) => {
            match field {
                crate::gui::message::StringField::SnoozeShort => {
                    app.ob_snooze_short_input = val.clone();
                    if let Some(n) = crate::model::parser::parse_duration(&val) {
                        app.snooze_short_mins = n;
                    }
                }
                crate::gui::message::StringField::SnoozeLong => {
                    app.ob_snooze_long_input = val.clone();
                    if let Some(n) = crate::model::parser::parse_duration(&val) {
                        app.snooze_long_mins = n;
                    }
                }
                crate::gui::message::StringField::AutoRefresh => {
                    app.ob_auto_refresh_input = val.clone();
                    if let Some(n) = crate::model::parser::parse_duration(&val) {
                        app.auto_refresh_interval_mins = n;
                    }
                }
                crate::gui::message::StringField::QuickFilterTerm => {
                    app.ob_quick_filter_term_input = val.clone();
                    app.quick_filter_term = val;
                    refresh_filtered_tasks(app);
                }
                crate::gui::message::StringField::QuickFilterIcon => {
                    app.ob_quick_filter_icon_input = val.clone();
                    app.quick_filter_icon = val;
                }
            }
            save_config(app);
            Task::none()
        }
        Message::ToggleField(field, val) => {
            use crate::gui::message::BoolField;
            match field {
                BoolField::HideCompleted => app.hide_completed = val,
                BoolField::HideFullyCompletedTags => app.hide_fully_completed_tags = val,
                BoolField::HideAliasesInSidebar => app.hide_aliases_in_sidebar = val,
                BoolField::SortStandardByPriority => app.sort_standard_by_priority = val,
                BoolField::SortTiebreakRecent => app.sort_tiebreak_recent = val,
                BoolField::AutoReminders => app.auto_reminders = val,
                BoolField::DeleteEventsOnCompletion => app.delete_events_on_completion = val,
                BoolField::SessionsCountAsCompletions => {
                    app.sessions_count_as_completions = val;
                    app.core_config.sessions_count_as_completions = val;
                }
                BoolField::ShowPriorityNumbers => app.show_priority_numbers = val,
                BoolField::ShowInlineDescriptions => app.show_inline_descriptions = val,
                BoolField::SyncSettings => app.sync_settings = val,
                BoolField::BlurWhenUnfocused => app.blur_when_unfocused = val,
                BoolField::ShowQuickFilter => app.show_quick_filter = val,
                BoolField::ShowTaskGoalsInSidebar => {
                    app.core_config.show_task_goals_in_sidebar = val
                }
                BoolField::ObInsecure => app.ob_insecure = val,
                BoolField::CreateEventsForTasks => {
                    let was_disabled = !app.create_events_for_tasks;
                    app.create_events_for_tasks = val;
                    save_config(app);
                    if val
                        && was_disabled
                        && let Some(client) = &app.client
                    {
                        let all_tasks: Vec<_> = app
                            .store
                            .calendars
                            .values()
                            .flat_map(|m| m.values())
                            .cloned()
                            .collect();
                        return Task::perform(
                            async_backfill_events_wrapper(
                                client.clone(),
                                all_tasks,
                                val,
                                app.delete_events_on_completion,
                            ),
                            Message::BackfillEventsComplete,
                        );
                    }
                    return Task::none();
                }
                BoolField::ShowCalendarsTab => {
                    update_tab_visibility(
                        app,
                        val,
                        |a| &mut a.show_calendars_tab,
                        crate::gui::state::SidebarMode::Calendars,
                    );
                }
                BoolField::ShowTagsTab => {
                    update_tab_visibility(
                        app,
                        val,
                        |a| &mut a.show_tags_tab,
                        crate::gui::state::SidebarMode::Categories,
                    );
                }
                BoolField::ShowLocationsTab => {
                    update_tab_visibility(
                        app,
                        val,
                        |a| &mut a.show_locations_tab,
                        crate::gui::state::SidebarMode::Locations,
                    );
                }
                BoolField::ShowGoalsTab => {
                    update_tab_visibility(
                        app,
                        val,
                        |a| &mut a.show_goals_tab,
                        crate::gui::state::SidebarMode::Goals,
                    );
                }
                BoolField::ShowJournalTab => {
                    update_tab_visibility(
                        app,
                        val,
                        |a| &mut a.show_journal_tab,
                        crate::gui::state::SidebarMode::Journal,
                    );
                }
                BoolField::SortCollectionsBySize => {
                    app.sort_collections_by_size = val;
                    app.sort_calendars();
                }
                BoolField::StrikethroughCompleted => app.strikethrough_completed = val,
                BoolField::DimFutureTasks => app.dim_future_tasks = val,
                BoolField::CelebrateCompletions => {
                    app.core_config.celebrate_completions = val;
                }
            }
            save_config(app);
            if field != BoolField::ObInsecure
                && field != BoolField::AutoReminders
                && field != BoolField::DeleteEventsOnCompletion
                && field != BoolField::CelebrateCompletions
            {
                refresh_filtered_tasks(app);
            }
            Task::none()
        }
        Message::DeleteAllCalendarEvents => {
            // Clone client first to avoid immutable borrow of `app` conflicting with mutable borrow below
            let client_opt = app.client.clone();

            if let Some(client) = client_opt {
                app.deleting_events = true;

                // Auto-disable event creation
                app.create_events_for_tasks = false;
                save_config(app);

                // Grab all known calendar hrefs
                let cals: Vec<String> = app.store.calendars.keys().cloned().collect();

                return Task::perform(async_delete_all_events_wrapper(client, cals), |res| {
                    Message::BackfillEventsComplete(res.map_err(|e| e.to_string()))
                });
            }
            Task::none()
        }
        Message::BackfillEventsComplete(Ok(count)) => {
            app.deleting_events = false;
            app.last_sync_failed = false;

            if count > 0 {
                let action = if app.create_events_for_tasks {
                    rust_i18n::t!("calendar_action_created")
                } else {
                    rust_i18n::t!("calendar_action_deleted")
                };

                let translated = if count == 1 {
                    rust_i18n::t!(
                        "calendar_events_changed.one",
                        action = action,
                        count = count
                    )
                    .to_string()
                } else {
                    rust_i18n::t!(
                        "calendar_events_changed.other",
                        action = action,
                        count = count
                    )
                    .to_string()
                };

                return flash_info_message(app, translated);
            }
            flash_info_message(app, rust_i18n::t!("no_events_changed").to_string())
        }
        Message::BackfillEventsComplete(Err(e)) => {
            app.deleting_events = false;
            app.last_sync_failed = true;
            app.error_msg = Some(rust_i18n::t!("backfill_error", error = e).to_string());
            Task::none()
        }
        Message::ExportLocalIcs(calendar_href) => {
            // For local collections, read from disk; for remote, read from in-memory store
            let tasks_result = if calendar_href.starts_with("local://") {
                LocalStorage::load_for_href(app.ctx.as_ref(), &calendar_href)
            } else {
                Ok(app
                    .store
                    .calendars
                    .get(&calendar_href)
                    .map(|m| m.values().cloned().collect::<Vec<_>>())
                    .unwrap_or_default())
            };
            let cal_name = calendar_href.clone();

            Task::perform(
                async move {
                    let tasks = tasks_result.map_err(|e| e.to_string())?;
                    let ics_content = LocalStorage::to_ics_string(&tasks)?;

                    let cal_id = if let Some(local_id) = cal_name.strip_prefix("local://") {
                        local_id.to_string()
                    } else {
                        // Use last path segment of remote HREF for a readable filename
                        cal_name
                            .trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .unwrap_or("backup")
                            .to_string()
                    };
                    let filename = format!("cfait_{}.ics", cal_id);

                    let file_handle = rfd::AsyncFileDialog::new()
                        .add_filter("Calendar", &["ics"])
                        .set_file_name(&filename)
                        .save_file()
                        .await;

                    if let Some(handle) = file_handle {
                        let path = handle.path().to_path_buf();
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            use tokio::io::AsyncWriteExt;
                            let mut file = tokio::fs::File::create(&path)
                                .await
                                .map_err(|e| e.to_string())?;
                            file.write_all(ics_content.as_bytes())
                                .await
                                .map_err(|e| e.to_string())?;
                        }
                        Ok(path)
                    } else {
                        Err(rust_i18n::t!("export_cancelled").to_string())
                    }
                },
                Message::ExportSaved,
            )
        }
        Message::ExportSaved(Ok(path)) => flash_info_message(
            app,
            rust_i18n::t!(
                "export_success",
                file = path.file_name().unwrap_or_default().to_string_lossy()
            )
            .to_string(),
        ),
        Message::ExportSaved(Err(e)) => {
            if e != rust_i18n::t!("export_cancelled") {
                app.error_msg = Some(rust_i18n::t!("export_error", error = e).to_string());
            }
            Task::none()
        }
        Message::ImportLocalIcs(calendar_href) => {
            let ctx = app.ctx.clone();
            let controller = app.controller.clone();
            Task::perform(
                async move {
                    if let Some(file) = rfd::AsyncFileDialog::new()
                        .add_filter("iCalendar", &["ics"])
                        .pick_file()
                        .await
                    {
                        let content = file.read().await;
                        match String::from_utf8(content) {
                            Ok(ics_content) => {
                                match import_ics_into(ctx, controller, &calendar_href, &ics_content)
                                    .await
                                {
                                    Ok(count) => {
                                        Ok(import_success_message(count, &file.file_name()))
                                    }
                                    Err(e) => {
                                        Err(rust_i18n::t!("import_failed", error = e).to_string())
                                    }
                                }
                            }
                            Err(e) => Err(rust_i18n::t!(
                                "import_failed_read_text",
                                error = e.to_string()
                            )
                            .to_string()),
                        }
                    } else {
                        Err(rust_i18n::t!("import_cancelled").to_string())
                    }
                },
                Message::ImportCompleted,
            )
        }
        Message::ImportCompleted(Ok(msg)) => {
            let info_task = flash_info_message(app, msg);
            if let Some(client) = &app.client {
                app.loading = true;
                app.pending_refresh_generation = app.edit_generation;
                return Task::batch(vec![
                    info_task,
                    Task::perform(
                        async_fetch_all_wrapper(client.clone(), app.calendars.clone()),
                        |res| Message::RefreshedAll(res.map_err(|e| e.to_string())),
                    ),
                ]);
            }
            info_task
        }
        Message::ImportCompleted(Err(e)) => {
            if e != rust_i18n::t!("import_cancelled") {
                app.error_msg = Some(e);
            }
            Task::none()
        }
        Message::AddLocalCalendar => {
            use uuid::Uuid;
            let id = Uuid::new_v4().to_string();
            let new_cal = crate::model::CalendarListEntry {
                name: rust_i18n::t!("new_calendar_name").to_string(),
                href: format!("local://{}", id),
                color: None,
                supports_vjournal: Some(true),
                supports_vevent: Some(true),
            };
            app.local_cals_editing.push(new_cal.clone());

            let _ = LocalCalendarRegistry::save(app.ctx.as_ref(), &app.local_cals_editing);

            if !app.calendars.iter().any(|c| c.href == new_cal.href) {
                app.calendars.push(new_cal.clone());
            }
            app.sort_calendars();

            app.edit_generation = app.edit_generation.wrapping_add(1);
            app.store.insert(new_cal.href.clone(), vec![]);

            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::DeleteLocalCalendar(href) => {
            if href == LOCAL_CALENDAR_HREF {
                return Task::none();
            }

            if let Some(idx) = app.local_cals_editing.iter().position(|c| c.href == href) {
                app.local_cals_editing.remove(idx);
                let _ = LocalCalendarRegistry::save(app.ctx.as_ref(), &app.local_cals_editing);

                app.calendars.retain(|c| c.href != href);
                app.edit_generation = app.edit_generation.wrapping_add(1);
                app.store.remove(&href);

                if let Some(path) = LocalStorage::get_path_for_href(app.ctx.as_ref(), &href) {
                    let _ = std::fs::remove_file(path);
                }

                refresh_filtered_tasks(app);
            }
            Task::none()
        }
        Message::LocalCalendarNameChanged(href, name) => {
            if let Some(cal) = app.local_cals_editing.iter_mut().find(|c| c.href == href) {
                cal.name = name.clone();
                let _ = LocalCalendarRegistry::save(app.ctx.as_ref(), &app.local_cals_editing);

                if let Some(main_cal) = app.calendars.iter_mut().find(|c| c.href == href) {
                    main_cal.name = name;
                }
            }
            Task::none()
        }
        Message::OpenColorPicker(href, current) => {
            app.color_picker_active_href = Some(href);
            app.temp_color = current;
            Task::none()
        }
        Message::CancelColorPicker => {
            app.color_picker_active_href = None;
            Task::none()
        }
        Message::SubmitColorPicker(color) => {
            if let Some(active_href) = app.color_picker_active_href.as_ref() {
                let hex = format!(
                    "#{:02X}{:02X}{:02X}",
                    (color.r * 255.0) as u8,
                    (color.g * 255.0) as u8,
                    (color.b * 255.0) as u8
                );
                if let Some(cal) = app
                    .local_cals_editing
                    .iter_mut()
                    .find(|c| c.href == *active_href)
                {
                    cal.color = Some(hex.clone());
                    let _ = LocalCalendarRegistry::save(app.ctx.as_ref(), &app.local_cals_editing);

                    if let Some(main_cal) =
                        app.calendars.iter_mut().find(|c| c.href == *active_href)
                    {
                        main_cal.color = Some(hex.clone());
                    }
                } else if let Some(cal) = app
                    .remote_cals_editing
                    .iter_mut()
                    .find(|c| c.href == *active_href)
                {
                    cal.color = Some(hex.clone());
                    let href = cal.href.clone();
                    // Not yet created: the color is picked up by the create call.
                    if !href.starts_with("new_remote_")
                        && let Some(client) = app.client.clone()
                    {
                        let name = cal.name.clone();
                        app.color_picker_active_href = None;
                        app.loading = true;
                        return Task::perform(
                            async_update_remote_calendar_wrapper(
                                client,
                                href.clone(),
                                name,
                                Some(hex),
                            ),
                            move |res| {
                                Message::RemoteCalendarUpdated(href, res.map_err(|e| e.to_string()))
                            },
                        );
                    }
                }
            }
            app.color_picker_active_href = None;
            Task::none()
        }
        Message::OpenLocationCoords(name) => {
            app.location_coords_target = Some(name.clone());
            app.location_coords_input =
                crate::model::parser::location_coords_from_aliases(&app.tag_aliases)
                    .get(&name)
                    .map(|(lat, lon)| format!("{}, {}", lat, lon))
                    .unwrap_or_default();
            app.error_msg = None;
            // Focus the field so the user can type (or press Enter to
            // submit) immediately.
            iced::widget::operation::focus(iced::widget::Id::new("location_coords_input"))
        }
        Message::LocationCoordsInput(v) => {
            app.location_coords_input = v;
            Task::none()
        }
        Message::SubmitLocationCoords => {
            let Some(name) = app.location_coords_target.clone() else {
                return Task::none();
            };
            let input = app.location_coords_input.clone();
            submit_location_coords(app, &name, &input)
        }
        Message::ClearLocationCoords => {
            let Some(name) = app.location_coords_target.clone() else {
                return Task::none();
            };
            submit_location_coords(app, &name, "")
        }
        Message::CancelLocationCoords => {
            app.location_coords_target = None;
            app.location_coords_input.clear();
            Task::none()
        }
        Message::OpenCurrentLocation(name) => {
            // Pre-filled with the clicked place's name: saving immediately
            // marks that place as this device's current location.
            app.current_location_target = Some(name.clone());
            app.current_location_input = name;
            app.error_msg = None;
            iced::widget::operation::focus(iced::widget::Id::new("current_location_input"))
        }
        Message::CurrentLocationInput(v) => {
            app.current_location_input = v;
            Task::none()
        }
        Message::SubmitCurrentLocation => {
            let input = app.current_location_input.clone();
            submit_current_location(app, &input)
        }
        Message::ClearCurrentLocation => {
            app.current_location_input.clear();
            submit_current_location(app, "")
        }
        Message::CancelCurrentLocation => {
            app.current_location_target = None;
            app.current_location_input.clear();
            Task::none()
        }
        Message::AddRemoteCalendar => {
            use uuid::Uuid;
            let id = Uuid::new_v4().to_string();
            let new_cal = crate::model::CalendarListEntry {
                name: rust_i18n::t!("new_calendar_name").to_string(),
                href: format!("new_remote_{}", id),
                color: None,
                supports_vjournal: Some(true),
                supports_vevent: Some(true),
            };
            app.remote_cals_editing.push(new_cal);
            Task::none()
        }
        Message::RemoteCalendarNameChanged(href, name) => {
            if let Some(cal) = app.remote_cals_editing.iter_mut().find(|c| c.href == href) {
                cal.name = name;
            }
            Task::none()
        }
        Message::SubmitRemoteCalendar(href) => {
            if let Some(cal) = app.remote_cals_editing.iter().find(|c| c.href == href)
                && let Some(client) = &app.client
            {
                let name = cal.name.clone();
                let color = cal.color.clone();
                let old_href = href.clone();
                app.loading = true;
                if href.starts_with("new_remote_") {
                    return Task::perform(
                        async_create_remote_calendar_wrapper(client.clone(), name, color),
                        move |res| {
                            Message::RemoteCalendarCreated(
                                old_href.clone(),
                                res.map_err(|e| e.to_string()),
                            )
                        },
                    );
                } else {
                    let h = href.clone();
                    return Task::perform(
                        async_update_remote_calendar_wrapper(client.clone(), h, name, color),
                        move |res| {
                            Message::RemoteCalendarUpdated(
                                old_href.clone(),
                                res.map_err(|e| e.to_string()),
                            )
                        },
                    );
                }
            }
            Task::none()
        }
        Message::RemoteCalendarCreated(old_href, Ok(new_href)) => {
            app.loading = false;
            let info_task =
                flash_info_message(app, rust_i18n::t!("collection_created").to_string());
            if let Some(cal) = app
                .remote_cals_editing
                .iter_mut()
                .find(|c| c.href == old_href)
            {
                cal.href = new_href.clone();
                app.calendars.push(cal.clone()); // Optimistic update
            }
            app.sort_calendars();
            Task::batch(vec![
                info_task,
                Task::perform(async { Ok::<(), String>(()) }, |_| Message::Refresh),
            ])
        }
        Message::RemoteCalendarUpdated(href, Ok(_)) => {
            app.loading = false;
            let info_task =
                flash_info_message(app, rust_i18n::t!("collection_updated").to_string());
            if let Some(cal) = app.remote_cals_editing.iter().find(|c| c.href == href)
                && let Some(main_cal) = app.calendars.iter_mut().find(|c| c.href == href)
            {
                main_cal.name = cal.name.clone();
                main_cal.color = cal.color.clone();
            }
            Task::batch(vec![
                info_task,
                Task::perform(async { Ok::<(), String>(()) }, |_| Message::Refresh),
            ])
        }
        Message::RemoteCalendarCreated(_, Err(e)) | Message::RemoteCalendarUpdated(_, Err(e)) => {
            app.loading = false;
            app.error_msg = Some(e);
            Task::none()
        }

        Message::IcsFileLoaded(Ok((file_path, content))) => {
            let vtodo_count = content.split("BEGIN:VTODO").count().saturating_sub(1);
            let vjournal_count = content.split("BEGIN:VJOURNAL").count().saturating_sub(1);
            let task_count = vtodo_count + vjournal_count;

            app.ics_import_dialog_open = true;
            app.ics_import_file_path = Some(file_path);
            app.ics_import_content = Some(content);
            app.ics_import_task_count = Some(task_count);
            app.ics_import_selected_calendar = app
                .calendars
                .iter()
                .filter(|c| {
                    !app.disabled_calendars.contains(&c.href)
                        && !crate::storage::is_system_calendar(&c.href)
                })
                .map(|c| c.href.clone())
                .next();

            Task::none()
        }
        Message::IcsFileLoaded(Err(e)) => {
            app.error_msg = Some(format!(
                "{}",
                rust_i18n::t!("import_failed_read_text", error = e)
            ));
            Task::none()
        }
        Message::IcsImportDialogCalendarSelected(href) => {
            app.ics_import_selected_calendar = Some(href);
            Task::none()
        }
        Message::IcsImportDialogCancel => {
            app.ics_import_dialog_open = false;
            app.ics_import_file_path = None;
            app.ics_import_content = None;
            app.ics_import_selected_calendar = None;
            app.ics_import_task_count = None;
            Task::none()
        }
        Message::ConfirmDeleteAllDialog => {
            app.confirm_delete_all_open = true;
            Task::none()
        }
        Message::CancelDeleteAll => {
            app.confirm_delete_all_open = false;
            Task::none()
        }
        Message::ExecuteDeleteAll => {
            app.confirm_delete_all_open = false;
            let uids: Vec<String> = app
                .tasks
                .iter()
                .filter_map(|t| {
                    if let crate::store::TaskListItem::Task(task) = t {
                        Some(task.uid.clone())
                    } else {
                        None
                    }
                })
                .collect();
            if !uids.is_empty() {
                dispatch_intent(app, crate::model::AppIntent::DeleteTasks { uids });
            }
            Task::none()
        }

        Message::IcsImportDialogConfirm => {
            if let (Some(calendar_href), Some(ics_content)) = (
                app.ics_import_selected_calendar.clone(),
                app.ics_import_content.clone(),
            ) {
                app.ics_import_dialog_open = false;
                let file_path = app.ics_import_file_path.take();
                app.ics_import_content = None;
                app.ics_import_selected_calendar = None;
                app.ics_import_task_count = None;

                let ctx = app.ctx.clone();
                let controller = app.controller.clone();
                return Task::perform(
                    async move {
                        match import_ics_into(ctx, controller, &calendar_href, &ics_content).await {
                            Ok(count) => {
                                let file_name = file_path
                                    .as_ref()
                                    .and_then(|p| std::path::Path::new(p).file_name())
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("file");
                                Ok(import_success_message(count, file_name))
                            }
                            Err(e) => Err(rust_i18n::t!("import_failed", error = e).to_string()),
                        }
                    },
                    Message::ImportCompleted,
                );
            }
            Task::none()
        }

        _ => Task::none(),
    }
}
