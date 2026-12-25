// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/tui/mod.rs
// Entry point and main loop for the TUI application.
pub mod action;
pub mod handlers;
pub mod images;
pub mod network;
pub mod palette;
pub mod state;
pub mod view;

use crate::config;
use crate::context::AppContext;
use crate::system::{AlarmMessage, SystemEvent};
use crate::tui::action::AppEvent;
use crate::tui::state::AppState;
use crate::tui::view::draw;

use anyhow::Result;
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, MouseButton, MouseEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use rpassword::prompt_password;
use std::collections::HashSet;
use std::{
    env,
    io::{self, Write},
    sync::Arc,
    time::Duration,
};
use tokio::sync::mpsc;

/// Restores the terminal (raw mode, alternate screen, mouse capture, cursor)
/// when dropped, so a panic, early `?` return, or future cancellation can't
/// leave the user's terminal in a broken state.
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            LeaveAlternateScreen,
            DisableMouseCapture,
            crossterm::cursor::Show
        );
    }
}

pub async fn run(ctx: Arc<dyn AppContext>) -> Result<()> {
    // --- 1. PREAMBLE & CONFIG ---
    let args: Vec<String> = env::args().collect();
    let binary_name = args.first().cloned().unwrap_or_else(|| "cfait".to_string());
    if args.len() > 1 && (args[1] == "--help" || args[1] == "-h") {
        crate::cli::print_help(&binary_name);
        return Ok(());
    }

    // Panic Hook
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("cfait_panic.log")
        {
            let _ = writeln!(file, "PANIC: {:?}", info);
        }
        default_hook(info);
    }));

    let config_result = config::Config::load_with_credentials(ctx.as_ref());
    let cfg = match config_result {
        Ok(c) => c,
        Err(e) => {
            // If the error is NOT a missing config file, it's a syntax/permission error.
            // Report it and exit instead of treating it as a fresh install/onboarding.
            if !config::Config::is_missing_config_error(&e) {
                eprintln!("Error loading configuration:\n{}", e);
                std::process::exit(1);
            }

            // Interactive Onboarding
            println!("{}", rust_i18n::t!("tui_welcome_no_config"));
            println!("{}\n", rust_i18n::t!("tui_setup_prompt").trim_end());

            if let Some(Some(warn)) = crate::system::KEYRING_WARNING.get() {
                println!("{}\n", warn);
            }

            println!("{}", rust_i18n::t!("tui_select_mode"));
            println!("  {}", rust_i18n::t!("tui_mode_caldav"));
            println!("  {}", rust_i18n::t!("tui_mode_offline"));

            print!("\n{}", rust_i18n::t!("tui_choice_prompt").trim_start());
            io::stdout().flush()?;

            let mut choice = String::new();
            io::stdin().read_line(&mut choice)?;

            let mut new_config = config::Config::default();

            if choice.trim() == "2" {
                println!("{}", rust_i18n::t!("tui_setting_up_offline"));
                // Config defaults are already suitable for offline (empty url/creds)
            } else {
                // CalDAV Setup Loop
                loop {
                    let title = rust_i18n::t!("tui_caldav_setup_title");
                    println!(
                        "\n--- {} ---",
                        title.trim_matches(|c| c == '\n' || c == '-' || c == ' ')
                    );

                    print!("{}", rust_i18n::t!("tui_caldav_url_prompt"));
                    io::stdout().flush()?;
                    let mut url = String::new();
                    io::stdin().read_line(&mut url)?;
                    new_config.url = url.trim().to_string();

                    print!("{}", rust_i18n::t!("tui_username_prompt"));
                    io::stdout().flush()?;
                    let mut user = String::new();
                    io::stdin().read_line(&mut user)?;
                    new_config.username = user.trim().to_string();

                    let pass = prompt_password(rust_i18n::t!("tui_password_prompt").to_string())?;
                    new_config.password = pass;

                    print!("{}", rust_i18n::t!("tui_insecure_ssl_prompt"));
                    io::stdout().flush()?;
                    let mut insecure = String::new();
                    io::stdin().read_line(&mut insecure)?;
                    let insecure_ans = insecure.trim();
                    let yes_key = rust_i18n::t!("tui_yes_key");
                    new_config.allow_insecure_certs = insecure_ans
                        .eq_ignore_ascii_case(yes_key.as_ref())
                        || insecure_ans.eq_ignore_ascii_case("y");

                    println!("\n{}", rust_i18n::t!("tui_testing_connection").trim_start());

                    let ctx_clone = ctx.clone();
                    let check_result = async {
                        let client = crate::client::RustyClient::new(
                            ctx_clone,
                            &new_config.url,
                            &new_config.username,
                            &new_config.password,
                            new_config.allow_insecure_certs,
                            Some("TUI"),
                        )
                        .map_err(|e| e.to_string())?;

                        match client.get_calendars().await {
                            Ok(cals) => Ok(cals.len()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    .await;

                    match check_result {
                        Ok(count) => {
                            if count == 1 {
                                println!("{}", rust_i18n::t!("tui_success_found_calendars.one"));
                            } else {
                                println!(
                                    "{}",
                                    rust_i18n::t!(
                                        "tui_success_found_calendars.other",
                                        count = count
                                    )
                                );
                            }
                            break;
                        }
                        Err(e) => {
                            eprintln!(
                                "{}",
                                rust_i18n::t!("connection_failed", error = e.to_string())
                            );
                            println!("{}", rust_i18n::t!("tui_retry_config_prompt"));
                            let mut retry = String::new();
                            io::stdin().read_line(&mut retry)?;
                            let retry_ans = retry.trim();
                            let no_key = rust_i18n::t!("tui_no_key");
                            if retry_ans.eq_ignore_ascii_case(no_key.as_ref())
                                || retry_ans.eq_ignore_ascii_case("n")
                            {
                                println!("{}", rust_i18n::t!("tui_fallback_offline"));
                                break;
                            }
                        }
                    }
                }
            }

            match new_config.save_with_credentials(ctx.as_ref()) {
                Err(e) => {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("tui_warning_save_config", error = e.to_string())
                    );
                }
                Ok(persisted) => {
                    if let Ok(path) = config::Config::get_path_string(ctx.as_ref()) {
                        println!("{}", rust_i18n::t!("tui_config_saved", path = path));
                        if !persisted && new_config.password_kept_in_file() {
                            println!(
                                "{}",
                                rust_i18n::t!("password_kept_in_file_note", path = path)
                            );
                        }
                    }
                }
            }

            println!("{}", rust_i18n::t!("tui_starting"));
            std::thread::sleep(Duration::from_secs(1));
            new_config
        }
    };

    let (
        url,
        user,
        pass,
        default_cal,
        hide_completed,
        hide_fully_completed_tags,
        hide_aliases_in_sidebar,
        tag_aliases,
        sort_cutoff_days,
        allow_insecure,
        enable_local_mode,
        hidden_calendars,
        disabled_calendars,
        urgent_days,
        urgent_prio,
        default_priority,
        start_grace_period_days,
        snooze_short_mins,
        snooze_long_mins,
        expanded_tags,
        expanded_locations,
        theme,
    ) = (
        cfg.url,
        cfg.username,
        cfg.password,
        cfg.default_calendar,
        cfg.hide_completed,
        cfg.hide_fully_completed_tags,
        cfg.hide_aliases_in_sidebar,
        cfg.tag_aliases,
        cfg.sort_cutoff_days,
        cfg.allow_insecure_certs,
        cfg.enable_local_mode,
        cfg.hidden_calendars,
        cfg.disabled_calendars,
        cfg.urgent_days_horizon,
        cfg.urgent_priority_threshold,
        cfg.default_priority,
        cfg.start_grace_period_days,
        cfg.snooze_short_mins,
        cfg.snooze_long_mins,
        cfg.expanded_tags,
        cfg.expanded_locations,
        cfg.theme,
    );

    // --- 2. TERMINAL SETUP ---
    enable_raw_mode()?;
    // Restores the terminal on any exit path (panic, early return, cancellation).
    let _guard = TerminalGuard;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    // --- 3. STATE INIT ---
    let mut app_state = AppState::new_with_ctx(ctx.clone());
    // Probe the graphics protocol and font size once (after entering the
    // alternate screen, before terminal events are read).
    app_state.image_cache = crate::tui::images::ImageCache::detect();
    app_state.hide_completed = hide_completed;
    app_state.strikethrough_completed = cfg.strikethrough_completed;
    app_state.dim_future_tasks = cfg.dim_future_tasks;
    app_state.hide_fully_completed_tags = hide_fully_completed_tags;
    app_state.hide_aliases_in_sidebar = hide_aliases_in_sidebar;
    app_state.sort_cutoff_days = sort_cutoff_days;
    app_state.sort_standard_by_priority = cfg.sort_standard_by_priority;
    app_state.tag_aliases = tag_aliases;
    app_state.hidden_calendars = hidden_calendars.into_iter().collect();
    app_state.disabled_calendars = disabled_calendars.into_iter().collect();
    app_state.local_mode_enabled = enable_local_mode;
    app_state.urgent_days = urgent_days;
    app_state.urgent_prio = urgent_prio;
    app_state.default_priority = default_priority;
    app_state.start_grace_period_days = start_grace_period_days;
    app_state.snooze_short_mins = snooze_short_mins;
    app_state.snooze_long_mins = snooze_long_mins;
    app_state.expanded_tags = expanded_tags.into_iter().collect();
    app_state.expanded_locations = expanded_locations.into_iter().collect();
    app_state.expanded_done_groups = HashSet::new();
    app_state.theme = theme;

    // --- START ALARM ACTOR ---
    let (gui_alarm_tx, mut gui_alarm_rx) = tokio::sync::mpsc::channel(100);
    // Spawn the alarm system, giving it a channel to talk back to us
    let alarm_actor_tx = crate::system::spawn_alarm_actor(Some(gui_alarm_tx));
    // Store the handle so we can send task updates to it
    app_state.alarm_actor_tx = Some(alarm_actor_tx.clone());
    // -------------------------

    let (action_tx, action_rx) = mpsc::channel(100);
    let (event_tx, mut event_rx) = mpsc::channel(100);

    // --- 4. NETWORK THREAD ---
    let network_config = network::NetworkActorConfig {
        url,
        user,
        pass,
        allow_insecure,
        enable_local_mode,
    };
    tokio::spawn(network::run_network_actor(
        ctx.clone(),
        network_config,
        action_rx,
        event_tx,
        action_tx.clone(),
    ));

    // --- 5. UI LOOP ---
    let mut last_refresh = std::time::Instant::now();
    let refresh_interval =
        std::time::Duration::from_secs(cfg.auto_refresh_interval_mins as u64 * 60);

    // The frame is only rebuilt when state actually changes, with a 1Hz
    // fallback so time-based displays (durations, "due today") stay fresh
    // while idle.
    let mut dirty = true;
    let mut last_draw = std::time::Instant::now();

    loop {
        // A. Network Events
        while let Ok(event) = event_rx.try_recv() {
            // Check for Sync Complete Status (use stable key emitted by network actor).
            // "ready" means the initial fetch succeeded; "sync_warning" means it
            // failed — in both cases alarms may now fire against whatever state
            // is loaded (fresh, or the disk cache when offline), instead of
            // staying muted forever after a failed startup sync.
            let enable_alarms = matches!(
                event,
                AppEvent::Status { key: ref k, .. } if k == "ready" || k == "sync_warning"
            );
            let is_task_update = matches!(
                event,
                AppEvent::TasksLoaded(_) | AppEvent::FullStateReloaded(_)
            );
            let is_external = matches!(event, AppEvent::ExternalChangeDetected);

            handlers::handle_app_event(&mut app_state, event, &default_cal);

            if is_external {
                app_state.pending_refresh_generation = app_state.edit_generation;
                let _ = action_tx.try_send(crate::tui::action::Action::OfflineRefresh);
            }

            if let Some(tx) = &app_state.alarm_actor_tx {
                if is_task_update {
                    // Exclude settings-disabled calendars so the alarm actor
                    // never fires for them (issue #121). Calendars merely
                    // hidden/untoggled in the collections tab keep their alarms.
                    let all_tasks: Vec<_> = app_state
                        .store
                        .calendars
                        .iter()
                        .filter(|(href, _)| !app_state.disabled_calendars.contains(*href))
                        .flat_map(|(_, m)| m.values())
                        .cloned()
                        .collect();
                    let tx_clone = tx.clone();
                    tokio::spawn(async move {
                        let _ = tx_clone.send(SystemEvent::UpdateTasks(all_tasks)).await;
                    });
                }

                if enable_alarms {
                    let tx_clone = tx.clone();
                    tokio::spawn(async move {
                        let _ = tx_clone.send(SystemEvent::EnableAlarms).await;
                    });
                }
            }
            dirty = true;
        }

        // B. Alarm Signals
        // Check if the alarm actor sent a "Fire" message
        while let Ok(msg) = gui_alarm_rx.try_recv() {
            match msg {
                AlarmMessage::Fire(t_uid, a_uid) => {
                    // Find the task in the store to display details
                    if let Some((task, _)) = app_state.store.get_task_mut(&t_uid) {
                        app_state.active_alarm = Some((task.clone(), a_uid));
                        app_state.alarm_scroll = 0;
                        // Trigger a refresh so if it's done remotely, it will disappear soon.
                        let _ = action_tx.try_send(crate::tui::action::Action::Refresh);
                    }
                }
                AlarmMessage::FocusTask(_t_uid) => {
                    // Ignored in TUI, terminal interfaces typically don't process OS notification clicks efficiently
                }
                AlarmMessage::TriggerSync => {
                    let _ = action_tx.try_send(crate::tui::action::Action::Refresh);
                }
            }
            dirty = true;
        }

        // Prune obsolete active alarm
        if let Some((active_task, a_uid)) = &app_state.active_alarm {
            let mut keep = false;
            if let Some(store_task) = app_state.store.get_task_ref(&active_task.uid)
                && !store_task.status.is_done()
                && !crate::storage::is_system_calendar(&store_task.calendar_href)
            {
                if a_uid.starts_with("implicit_") {
                    let parts: Vec<&str> = a_uid.split('|').collect();
                    if parts.len() >= 2 {
                        let type_key_with_colon = parts[0];
                        let expected_ts = parts[1];

                        let config =
                            crate::config::Config::load(app_state.ctx.as_ref()).unwrap_or_default();
                        let default_time = chrono::NaiveTime::parse_from_str(
                            &config.default_reminder_time,
                            "%H:%M",
                        )
                        .unwrap_or_else(|_| chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap());

                        let mut current_ts = None;
                        if type_key_with_colon == "implicit_due:" {
                            // Accept the stored due date or any projected RRULE
                            // occurrence: by the time the reminder rings, the
                            // projection has already advanced to the next one.
                            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(expected_ts)
                                && crate::model::RecurrenceEngine::is_due_moment(
                                    store_task,
                                    dt.with_timezone(&chrono::Utc),
                                    default_time,
                                )
                            {
                                current_ts = Some(expected_ts.to_string());
                            }
                        } else if type_key_with_colon == "implicit_start:"
                            && let Some(start) = &store_task.dtstart
                        {
                            current_ts =
                                Some(start.to_utc_with_default_time(default_time).to_rfc3339());
                        }
                        if current_ts.as_deref() == Some(expected_ts) {
                            // A done history snapshot covering the stored
                            // occurrence means the instance was completed —
                            // possibly on another device — even if the local
                            // master has not advanced yet.
                            let completed = chrono::DateTime::parse_from_rfc3339(expected_ts)
                                .is_ok_and(|dt| {
                                    app_state.store.occurrence_completed_at(
                                        &active_task.uid,
                                        dt.with_timezone(&chrono::Utc),
                                        default_time,
                                    )
                                });
                            if !completed {
                                keep = true;
                            }
                        }
                    }
                } else if let Some(store_alarm) = store_task.alarms.iter().find(|a| a.uid == *a_uid)
                {
                    if store_alarm.acknowledged.is_some() {
                        keep = false;
                    } else if let Some(active_alarm) =
                        active_task.alarms.iter().find(|a| a.uid == *a_uid)
                    {
                        keep = store_alarm.trigger == active_alarm.trigger;
                    } else {
                        // The fired alarm no longer exists in the task snapshot;
                        // prune it instead of panicking on a stale uid.
                        keep = false;
                    }
                } else {
                    keep = false;
                }
            }
            if !keep {
                app_state.active_alarm = None;
                if app_state.mode == crate::tui::state::InputMode::Snoozing {
                    app_state.mode = crate::tui::state::InputMode::Normal;
                    app_state.reset_input();
                }
                dirty = true;
            }
        }

        // C. Input Events
        // A zero interval means auto-refresh is disabled (matching the GUI and
        // daemon), so skip it to avoid a full sync on every loop tick.
        if !refresh_interval.is_zero() && last_refresh.elapsed() >= refresh_interval {
            app_state.pending_refresh_generation = app_state.edit_generation;
            let _ = action_tx.send(crate::tui::action::Action::Refresh).await;
            last_refresh = std::time::Instant::now();
        }
        if crossterm::event::poll(Duration::from_millis(50))? {
            let event = event::read()?;
            match event {
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollDown => app_state.handle_mouse_scroll(true),
                    MouseEventKind::ScrollUp => app_state.handle_mouse_scroll(false),
                    MouseEventKind::Down(MouseButton::Left) => {
                        app_state.handle_mouse_click(mouse.column, mouse.row)
                    }
                    _ => {}
                },
                Event::Key(key) => {
                    // Filter out KeyRelease events to prevent double input on Windows
                    if key.kind == event::KeyEventKind::Release {
                        continue;
                    }

                    if let Some(action) =
                        handlers::handle_key_event(key, &mut app_state, &action_tx).await
                    {
                        if matches!(action, action::Action::Quit) {
                            break;
                        }
                        let _ = action_tx.send(action).await;
                    }
                }
                // A resize changes the buffer size; force a full clean redraw
                // so the new dimensions take effect without stale artifacts.
                Event::Resize { .. } => {
                    app_state.needs_redraw = true;
                }
                _ => {}
            }
            dirty = true;
        }

        if dirty || app_state.needs_redraw || last_draw.elapsed() >= Duration::from_secs(1) {
            if app_state.needs_redraw {
                // Drawing a full-screen Clear widget forces Ratatui to completely wipe
                // its internal previous-frame buffer, guaranteeing a 100% fresh redraw
                // on the next call to terminal.draw().
                let _ = terminal.draw(|f| {
                    f.render_widget(ratatui::widgets::Clear, f.area());
                });
                app_state.needs_redraw = false;
            }

            terminal.draw(|f| draw(f, &mut app_state))?;
            last_draw = std::time::Instant::now();
            dirty = false;
        }
    }

    // --- 6. CLEANUP ---
    // The terminal is restored by `_guard` dropping as we leave this scope.
    Ok(())
}
