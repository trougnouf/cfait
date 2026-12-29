// SPDX-License-Identifier: GPL-3.0-or-later
//! Regression tests for https://github.com/trougnouf/cfait/issues/136
//!
//! On a fresh install the GUI reported a failed connect with no error
//! message and never persisted the typed credentials. Two defects combined:
//!
//! 1. The `config_loaded` save gate (meant to protect a real config from
//!    empty pre-load defaults during the async startup load) was only opened
//!    by `ConfigLoaded(Ok)`. The first-run `ConfigLoaded(Err("Config file not
//!    found"))` path left it closed forever, so onboarding's Save & connect
//!    early-returned the empty default config: nothing was saved and the
//!    connect ran against an empty URL, discarding the typed credentials.
//! 2. Connect failures could surface as a bare red sync icon
//!    (`BackgroundSyncFailed` carried no reason) and a form-submitted connect
//!    that failed dumped the user into the empty main view instead of back
//!    into the form holding their input.
#![cfg(feature = "gui")]

use cfait::client::RustyClient;
use cfait::context::TestContext;
use cfait::gui::message::{LoadedResult, Message};
use cfait::gui::state::{AppState, GuiApp};
use cfait::gui::update;
use cfait::model::CalendarListEntry;
use std::sync::Arc;

fn app_with_test_ctx(ctx: &Arc<TestContext>) -> GuiApp {
    GuiApp {
        ctx: ctx.clone(),
        ..Default::default()
    }
}

/// First run: the missing-config error must open the save gate, otherwise
/// onboarding's Save & connect silently connects with the empty pre-load
/// defaults and discards the typed credentials.
#[test]
fn first_run_save_and_connect_persists_typed_credentials() {
    let ctx = Arc::new(TestContext::new());
    let mut app = app_with_test_ctx(&ctx);

    let _ = update::update(
        &mut app,
        Message::ConfigLoaded(Err("Config file not found".to_string())),
    );
    assert_eq!(app.state, AppState::Onboarding);
    assert!(
        app.config_loaded,
        "first-run ConfigLoaded(Err) must open the save gate so onboarding can persist"
    );

    // Keep the save thread away from the real OS keyring: a password_command
    // owns the credential and short-circuits the keyring write.
    app.core_config.password_command = Some("true".to_string());

    app.ob_url = "https://cloud.example.com/remote.php/dav".to_string();
    app.ob_user = "gardener".to_string();
    app.ob_pass = "compost".to_string();
    let _ = update::update(&mut app, Message::ObSubmit);

    assert_eq!(
        app.core_config.url, "https://cloud.example.com/remote.php/dav",
        "Save & connect must apply the typed URL to the config"
    );
    assert_eq!(app.core_config.username, "gardener");
    assert_eq!(app.core_config.password, "compost");
    assert_eq!(app.state, AppState::Loading);
    assert_eq!(app.connect_form_origin, Some(AppState::Onboarding));
}

/// A form-submitted connect that fails hard must return to the form that
/// submitted it, with the error banner set, instead of dumping the user into
/// the empty main view.
#[test]
fn failed_form_connect_returns_to_the_form_with_the_error() {
    let ctx = Arc::new(TestContext::new());
    let mut app = app_with_test_ctx(&ctx);
    app.state = AppState::Loading;
    app.connect_form_origin = Some(AppState::Onboarding);
    app.core_config.url = "https://cloud.example.com/remote.php/dav".to_string();

    let _ = update::update(&mut app, Message::Loaded(Err("auth failed".to_string())));

    assert_eq!(app.state, AppState::Onboarding);
    assert!(app.last_sync_failed);
    let banner = app
        .error_msg
        .expect("the failure must be shown in a banner");
    assert!(banner.contains("auth failed"), "banner: {banner}");
}

/// A form-submitted connect that comes back with a warning (auth failure,
/// offline fallback, ...) must also return to the form; a clean success still
/// lands in the main view.
#[test]
fn warned_form_connect_returns_to_the_form_but_success_goes_active() {
    let ctx = Arc::new(TestContext::new());

    let local_cal = || CalendarListEntry {
        name: "Local".to_string(),
        href: "local://default".to_string(),
        color: None,
        supports_vjournal: Some(true),
        supports_vevent: Some(true),
    };
    let offline_client =
        || RustyClient::new(ctx.clone(), "", "", "", false, None).expect("offline client");

    // Warning (e.g. auth failed): back to the Settings form with the banner.
    let mut app = app_with_test_ctx(&ctx);
    app.state = AppState::Loading;
    app.connect_form_origin = Some(AppState::Settings);
    let warned: LoadedResult = Ok((
        offline_client(),
        vec![local_cal()],
        vec![],
        Some("local://default".to_string()),
        Some("Authentication failed. Check username and password.".to_string()),
        vec![],
    ));
    let _ = update::update(&mut app, Message::Loaded(warned));
    assert_eq!(app.state, AppState::Settings);
    assert!(app.error_msg.is_some());
    assert!(app.last_sync_failed);

    // Clean success: lands in the main view as before.
    let mut app = app_with_test_ctx(&ctx);
    app.state = AppState::Loading;
    app.connect_form_origin = Some(AppState::Settings);
    let clean: LoadedResult = Ok((
        offline_client(),
        vec![local_cal()],
        vec![],
        Some("local://default".to_string()),
        None,
        vec![],
    ));
    let _ = update::update(&mut app, Message::Loaded(clean));
    assert_eq!(app.state, AppState::Active);
    assert!(app.error_msg.is_none());
    assert!(!app.last_sync_failed);
}
