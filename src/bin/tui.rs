// SPDX-License-Identifier: GPL-3.0-or-later
// Binary entry point for the TUI application (supports non-interactive CLI subcommands).
//
// This file implements a small CLI dispatcher on top of the existing TUI entry
// point so that users can run quick commands non-interactively (add, list,
// search, toggle, delete, import, export, sync, daemon). The interactive TUI
// still runs when no command is provided.
//
// Note: This file intentionally mirrors the project's existing controller/store
// APIs and uses the app context for config/data paths.

rust_i18n::i18n!("locales", fallback = "en");

use anyhow::Result;
use cfait::cache::Cache;
use cfait::context::{AppContext, StandardContext};
use cfait::model::Task;
use cfait::storage::{LocalCalendarRegistry, LocalStorage};
use cfait::store::{FilterOptions, TaskStore};
use chrono::Utc;
use std::collections::HashSet;
use std::env;
use std::path::PathBuf;
use std::sync::Arc;

// Helper function to re-quote arguments that were grouped by the shell
fn shell_arg_to_smart_token(arg: &str, lex: &cfait::model::parser::ParserLexicon) -> String {
    if !arg.contains(' ') {
        return arg.to_string();
    }

    if arg.contains(":=") {
        return arg.to_string();
    }

    let wrap_rem = |rem: &str| -> String {
        if (rem.starts_with('"') && rem.ends_with('"'))
            || (rem.starts_with('{') && rem.ends_with('}'))
        {
            rem.to_string()
        } else {
            format!("\"{}\"", rem)
        }
    };

    if let Some((_, _, rem)) = lex.extract_prefix(arg, &arg.to_lowercase()) {
        let p_len = arg.len() - rem.len();
        let prefix = &arg[..p_len];
        format!("{}{}", prefix, wrap_rem(rem))
    } else if let Some(rem) = arg.strip_prefix("@@@") {
        format!("@@@{}", wrap_rem(rem))
    } else if let Some(rem) = arg.strip_prefix("@@") {
        format!("@@{}", wrap_rem(rem))
    } else if let Some(rem) = arg.strip_prefix("##") {
        format!("##{}", wrap_rem(rem))
    } else if let Some(rem) = arg.strip_prefix('#') {
        format!("#{}", wrap_rem(rem))
    } else {
        arg.to_string()
    }
}

// Helper to quickly build the store from local files and cache for CLI reads
async fn build_store_cli(ctx: &Arc<dyn AppContext>) -> TaskStore {
    let mut store = TaskStore::new(ctx.clone());

    if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
        for loc in locals {
            if let Ok(mut tasks) =
                cfait::storage::LocalStorage::load_for_href(ctx.as_ref(), &loc.href)
            {
                cfait::journal::Journal::apply_to_tasks(ctx.as_ref(), &mut tasks, &loc.href);
                store.insert(loc.href, tasks);
            }
        }
    }

    if let Ok(cals) = cfait::cache::Cache::load_calendars(ctx.as_ref()) {
        for cal in cals {
            if cal.href.starts_with("local://") {
                continue;
            }
            if let Ok((mut tasks, _)) = cfait::cache::Cache::load(ctx.as_ref(), &cal.href) {
                cfait::journal::Journal::apply_to_tasks(ctx.as_ref(), &mut tasks, &cal.href);
                store.insert(cal.href, tasks);
            }
        }
    }

    store
}

// Helper to resolve a collection ID or name back to its full HREF
async fn resolve_collection_href(ctx: &Arc<dyn AppContext>, target: &str) -> String {
    let mut all_cals = Vec::new();
    if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
        all_cals.extend(locals);
    }
    if let Ok(remotes) = cfait::cache::Cache::load_calendars(ctx.as_ref()) {
        all_cals.extend(remotes);
    }
    if let Some(found) = all_cals.into_iter().find(|c| {
        c.name == target
            || c.href == target
            || c.href.ends_with(&format!("/{}/", target))
            || c.href.ends_with(&format!("/{}", target))
    }) {
        found.href
    } else {
        target.to_string() // Fallback to raw input
    }
}

/// Resolve the target collection when no explicit collection was given.
///
/// Delegates to the core `resolve_default_target` (the CLI `add` default):
/// the configured `default_calendar`, else the first visible, non-disabled,
/// non-system collection (sorted per the user's collection ordering), else
/// the local default calendar. Returns the raw target (a name or HREF) —
/// the caller still resolves it via `resolve_collection_href` and validates
/// the result.
fn resolve_default_target_href(
    ctx: &Arc<dyn AppContext>,
    config: &cfait::config::Config,
    store: &TaskStore,
) -> String {
    let mut cals = Cache::load_calendars(ctx.as_ref()).unwrap_or_default();
    if let Ok(locals) = LocalCalendarRegistry::load(ctx.as_ref()) {
        cals.extend(locals);
    }
    let sizes = store
        .calendars
        .iter()
        .map(|(href, tasks)| (href.clone(), tasks.len()))
        .collect();
    cfait::model::resolve_default_target(
        &cals,
        config.default_calendar.as_deref(),
        &config.hidden_calendars,
        &config.disabled_calendars,
        &config.collection_order,
        config.sort_collections_by_size,
        &sizes,
    )
}

// Helper to resolve short partial UIDs, summaries, or wiki-links back to a full UID
fn resolve_uid(store: &TaskStore, partial: &str) -> Option<String> {
    match store.resolve_dependency_ref(partial, None) {
        Ok(uid) => Some(uid),
        Err(msg) => {
            eprintln!("{}", msg);
            None
        }
    }
}

async fn apply_markdown_update(
    ctx: &Arc<dyn AppContext>,
    store: &mut TaskStore,
    config: &cfait::config::Config,
    full_uid: &str,
    new_content: &str,
    use_tree: bool,
) -> Result<
    (
        Vec<cfait::journal::Action>,
        Vec<cfait::store::DependencyWarning>,
    ),
    String,
> {
    let def_time = chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();
    // Calendar guard: verify the buffer's marker before ANY parsing. The
    // non-tree branch below parses the smart-input first line itself, before
    // sync_tree_from_markdown re-checks the remainder, so the check cannot
    // live only inside the tree sync.
    cfait::model::calendar::verify_markdown_buffer(new_content)?;
    let mut actions = Vec::new();
    let mut warnings = Vec::new();

    if use_tree {
        let mut cals = cfait::cache::Cache::load_calendars(ctx.as_ref()).unwrap_or_default();
        if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
            cals.extend(locals);
        }
        let is_journal = store
            .get_task_ref(full_uid)
            .map(|t| t.is_journal)
            .unwrap_or(false);
        let sync_options = cfait::store::SyncTreeOptions {
            aliases: &config.tag_aliases,
            default_reminder_time: def_time,
            trash_retention_days: config.trash_retention_days,
            calendars: &cals,
        };
        match store.sync_tree_from_markdown(full_uid, new_content, &sync_options, is_journal, true)
        {
            Ok((acts, warns, _mints)) => {
                actions.extend(acts);
                warnings.extend(warns);
            }
            Err(e) => return Err(e),
        }
    } else {
        let (first_line, rest) = new_content.split_once('\n').unwrap_or((new_content, ""));
        let smart_input = first_line.trim();
        let description = rest.trim();

        let is_journal = store
            .get_task_ref(full_uid)
            .map(|t| t.is_journal)
            .unwrap_or(false);
        let mut task = store.get_task_ref(full_uid).unwrap().clone();
        task.apply_smart_input(smart_input, &config.tag_aliases, def_time);

        warnings.extend(store.resolve_dependencies(&mut task));

        task.sequence += 1;
        actions.push(cfait::journal::Action::Update(task.clone()));
        store.update_or_add_task(task.clone());

        // The buffer below the first line is the serialized subtree minus
        // the root line (see the editor content builder): reconcile it as a
        // tree so shadow-bound children update in place instead of
        // duplicating, and deleted lines soft-delete.
        let mut cals = cfait::cache::Cache::load_calendars(ctx.as_ref()).unwrap_or_default();
        if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
            cals.extend(locals);
        }
        let sync_options = cfait::store::SyncTreeOptions {
            aliases: &config.tag_aliases,
            default_reminder_time: def_time,
            trash_retention_days: config.trash_retention_days,
            calendars: &cals,
        };
        match store.sync_tree_from_markdown(full_uid, description, &sync_options, is_journal, false)
        {
            Ok((tree_actions, tree_warnings, _mints)) => {
                actions.extend(tree_actions);
                warnings.extend(tree_warnings);
            }
            Err(e) => return Err(e),
        }
    }
    Ok((actions, warnings))
}

fn run_editor_cli(initial_content: &str, config: &cfait::config::Config) -> Result<String, String> {
    let mut editor_cmd = None;
    if !config.description_editor.is_empty() && config.description_editor != "builtin" {
        editor_cmd = Some(config.description_editor.clone());
    } else {
        if let Ok(v) = std::env::var("VISUAL")
            && !v.is_empty()
        {
            editor_cmd = Some(v);
        }
        if editor_cmd.is_none()
            && let Ok(e) = std::env::var("EDITOR")
            && !e.is_empty()
        {
            editor_cmd = Some(e);
        }
    }

    let cmd = editor_cmd.unwrap_or_else(|| "nano".to_string());

    let uuid = uuid::Uuid::new_v4();
    let path = std::env::temp_dir().join(format!("cfait_edit_{}.md", uuid));
    if std::fs::write(&path, initial_content.as_bytes()).is_err() {
        return Err("Failed to create temp file for external editor.".to_string());
    }

    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("cmd")
        .arg("/C")
        .arg(format!("{} \"{}\"", cmd, path.display()))
        .status();

    #[cfg(not(target_os = "windows"))]
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{} \"{}\"", cmd, path.display()))
        .status();

    let success = status.map(|s| s.success()).unwrap_or(false);

    if success && let Ok(new_content) = std::fs::read_to_string(&path) {
        let _ = std::fs::remove_file(&path);
        return Ok(new_content);
    }

    let _ = std::fs::remove_file(&path);
    Err(format!("Editor '{}' failed or was aborted.", cmd))
}

// Helper to determine if we should skip waiting based on args and background presence
#[allow(unused_variables)] // `ctx` is unused on android, where presence is always false
fn get_sync_strategy(
    no_wait_flag: bool,
    wait_flag: bool,
    ctx: &Arc<dyn AppContext>,
) -> (bool, bool) {
    if wait_flag {
        (false, false)
    } else if no_wait_flag {
        (true, false)
    } else {
        #[cfg(not(target_os = "android"))]
        {
            let is_present = cfait::storage::PresenceLock::is_present(ctx.as_ref());
            (is_present, is_present)
        }
        #[cfg(target_os = "android")]
        {
            (false, false)
        }
    }
}

// Best-effort sync helper that can be called without passing a pre-loaded config
// Delegate to `sync_background` so the shared helper is used and keeps logic centralized.
async fn maybe_sync(ctx: Arc<dyn AppContext>) -> Result<(), String> {
    if let Ok(config) = cfait::config::Config::load_with_credentials(ctx.as_ref()) {
        // Reuse the existing background sync helper which already implements a
        // timeout and client fallback. This ensures `sync_background` is referenced.
        sync_background(ctx, config).await
    } else {
        Ok(())
    }
}

// Background sync trigger so the CLI stays incredibly fast (keeps old helper for callers that prefer to pass config)
async fn sync_background(
    ctx: Arc<dyn AppContext>,
    config: cfait::config::Config,
) -> Result<(), String> {
    if config.url.is_empty() {
        return Ok(());
    }

    // Read journal to know which calendars are affected BEFORE connect_with_fallback consumes it
    let journal = cfait::journal::Journal::load(ctx.as_ref());
    let mut affected_cals = std::collections::HashSet::new();
    for action in &journal.queue {
        match action {
            cfait::journal::Action::Create(t)
            | cfait::journal::Action::Update(t)
            | cfait::journal::Action::Delete(t) => {
                affected_cals.insert(t.calendar_href.clone());
            }
            cfait::journal::Action::Move(t, target) => {
                affected_cals.insert(t.calendar_href.clone());
                affected_cals.insert(target.clone());
            }
        }
    }

    let ctx_clone = ctx.clone();
    let cfg_clone = config.clone();
    let sync_future = async move {
        // Pass an Arc<dyn AppContext> (clone) to the client helper which expects an Arc.
        let (client, cals, _, active_href, _) =
            cfait::client::RustyClient::connect_with_fallback(ctx_clone, cfg_clone, Some("CLI"))
                .await
                .map_err(|e| e.to_string())?;
        let mut cals_to_fetch = Vec::new();
        for cal in cals {
            // connect_with_fallback already fetched the active calendar.
            if affected_cals.contains(&cal.href) && Some(&cal.href) != active_href.as_ref() {
                cals_to_fetch.push(cal);
            }
        }
        if !cals_to_fetch.is_empty() {
            // get_all_tasks_reported falls back to the on-disk cache for failed
            // calendars, so surface the failures instead of silently claiming
            // the sync succeeded.
            let (_, failed) = client
                .get_all_tasks_reported(&cals_to_fetch)
                .await
                .map_err(|e| e.to_string())?;
            if !failed.is_empty() {
                return Err(rust_i18n::t!(
                    "sync_partial_failure",
                    count = failed.len(),
                    hrefs = failed.join(", ")
                )
                .to_string());
            }
        }
        Ok(())
    };

    // Give it up to 15 seconds to sync, otherwise gracefully detach
    match tokio::time::timeout(std::time::Duration::from_secs(15), sync_future).await {
        Ok(res) => res,
        Err(_) => Err(rust_i18n::t!("sync_timed_out").to_string()),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args: Vec<String> = env::args().collect();
    let binary_name = args.first().cloned().unwrap_or_else(|| "cfait".to_string());

    // Answer --version before any side effects (locale, logging, keyring).
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("cfait {}", cfait::cli::version_string());
        return Ok(());
    }

    // Parse for --root argument before creating the context
    let mut override_root: Option<PathBuf> = None;
    if let Some(pos) = args.iter().position(|arg| arg == "--root" || arg == "-r") {
        if pos + 1 < args.len() {
            override_root = Some(PathBuf::from(args[pos + 1].clone()));
            // Remove the flag and its value so they don't interfere with other parsing
            args.remove(pos);
            args.remove(pos);
        } else {
            eprintln!("Error: Missing value for --root");
            std::process::exit(1);
        }
    }

    let ctx: Arc<dyn AppContext> = Arc::new(StandardContext::new(override_root));
    cfait::config::init_locale(ctx.as_ref());

    let command = args.get(1).map(|s| s.as_str()).unwrap_or("");

    // If command is empty, we are launching the interactive TUI.
    // It is ONLY safe to use stderr if we are NOT in the interactive TUI.
    let is_interactive_tui = command.is_empty();
    let config = cfait::config::Config::load(ctx.as_ref()).unwrap_or_default();
    cfait::model::parser::set_configured_date_formats(config.date_format.chrono_formats());
    cfait::model::calendar::set_calendar_system(config.calendar_system);
    cfait::system::init_logging(
        ctx.as_ref(),
        !is_interactive_tui,
        Some(config.log_level.to_level_filter()),
    );
    cfait::system::init_keyring(); // <-- ADD THIS LINE

    if command.starts_with('-')
        || command == "help"
        || args.iter().any(|arg| arg == "--help" || arg == "-h")
    {
        cfait::cli::print_help(&binary_name);
        return Ok(());
    }

    match command {
        "import" => {
            if args.len() < 3 {
                eprintln!("{}", rust_i18n::t!("error_missing_file_path"));
                eprintln!("{}", rust_i18n::t!("cli_usage_import"));
                std::process::exit(1);
            }
            let file_path = &args[2];
            let mut collection_id: Option<String> = None;
            let mut with_timestamps = false;
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--collection" | "-c" => {
                        if args.len() > i + 1 {
                            collection_id = Some(args[i + 1].clone());
                            i += 2;
                        } else {
                            eprintln!("Error: Missing value for --collection");
                            std::process::exit(1);
                        }
                    }
                    "--with-timestamps" => {
                        with_timestamps = true;
                        i += 1;
                    }
                    other if other.starts_with('-') => {
                        eprintln!("Error: Unknown flag '{}' for import command", other);
                        eprintln!("{}", rust_i18n::t!("cli_usage_import"));
                        std::process::exit(1);
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            let ics_content = std::fs::read_to_string(file_path).unwrap_or_else(|e| {
                eprintln!(
                    "{}",
                    rust_i18n::t!(
                        "error_reading_file",
                        path = file_path,
                        error = e.to_string()
                    )
                );
                std::process::exit(1);
            });

            let href = if let Some(col_id) = collection_id {
                if col_id == "default" {
                    "local://default".to_string()
                } else if col_id.starts_with("local://")
                    || col_id.starts_with('/')
                    || col_id.starts_with("http")
                {
                    col_id.clone()
                } else {
                    // Try to resolve as a collection name (may be remote)
                    resolve_collection_href(&ctx, &col_id).await
                }
            } else {
                // No collection specified: use the default calendar (like `add`).
                let store = build_store_cli(&ctx).await;
                let default_input = resolve_default_target_href(&ctx, &config, &store);
                let resolved = resolve_collection_href(&ctx, &default_input).await;
                if !resolved.starts_with("local://")
                    && !resolved.starts_with('/')
                    && !resolved.starts_with("http")
                {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("warning_calendar_not_found", calendar = resolved)
                    );
                    cfait::storage::LOCAL_RECOVERY_HREF.to_string()
                } else {
                    resolved
                }
            };

            // Prevent importing to trash or recovery calendars
            if cfait::storage::is_system_calendar(&href) {
                eprintln!(
                    "{}",
                    rust_i18n::t!("error_cannot_import_to_system_calendar")
                );
                std::process::exit(1);
            }

            if href.starts_with("local://") {
                match LocalStorage::import_from_ics_with(
                    ctx.as_ref(),
                    &href,
                    &ics_content,
                    with_timestamps,
                ) {
                    Ok(count) => {
                        println!("{}", cfait::i18n::t_plural("import_success", count));
                    }
                    Err(e) => {
                        eprintln!("{}", rust_i18n::t!("import_error", error = e.to_string()));
                        std::process::exit(1);
                    }
                }
            } else {
                // Remote collection: parse and create via controller (journaled for sync)
                let mut tasks = match LocalStorage::parse_ics(&href, &ics_content) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("{}", rust_i18n::t!("import_error", error = e.to_string()));
                        std::process::exit(1);
                    }
                };
                if with_timestamps {
                    for t in &mut tasks {
                        t.backfill_timestamps_from_dtstamp();
                    }
                }
                let store = Arc::new(tokio::sync::Mutex::new(TaskStore::new(ctx.clone())));
                let client = Arc::new(tokio::sync::Mutex::new(None));
                let controller = cfait::controller::TaskController::new(store, client, ctx.clone());
                let mut count = 0;
                let mut failed = 0;
                for task in tasks {
                    if controller.create_task(task).await.is_ok() {
                        count += 1;
                    } else {
                        failed += 1;
                    }
                }
                if count == 0 {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("import_error", error = "Failed to import any tasks")
                    );
                    std::process::exit(1);
                }
                if failed > 0 {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("import_partial", count = count, failed = failed)
                    );
                }
                println!("{}", cfait::i18n::t_plural("import_success", count));
                // Best-effort background sync
                if let Err(e) = maybe_sync(ctx.clone()).await {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("warning_background_sync_failed", error = e.to_string())
                    );
                }
            }
            return Ok(());
        }
        "export" => {
            let collection_id = if args
                .get(2)
                .is_some_and(|a| a == "--collection" || a == "-c")
            {
                if args.len() > 3 {
                    Some(args[3].clone())
                } else {
                    eprintln!("Error: Missing value for --collection");
                    std::process::exit(1);
                }
            } else {
                None
            };
            let href = if let Some(col_id) = collection_id {
                if col_id == "default" {
                    "local://default".to_string()
                } else if col_id.starts_with("local://")
                    || col_id.starts_with('/')
                    || col_id.starts_with("http")
                {
                    col_id.clone()
                } else {
                    // Try to resolve as a collection name (may be remote)
                    resolve_collection_href(&ctx, &col_id).await
                }
            } else {
                "local://default".to_string()
            };

            let tasks = if href.starts_with("local://") {
                LocalStorage::load_for_href(ctx.as_ref(), &href)?
            } else {
                // Remote collection: load from cache (offline-first)
                let store = build_store_cli(&ctx).await;
                match store.calendars.get(&href) {
                    Some(m) => m.values().cloned().collect::<Vec<_>>(),
                    None => {
                        eprintln!(
                            "{}",
                            rust_i18n::t!("export_collection_not_found", collection = href)
                        );
                        std::process::exit(1);
                    }
                }
            };
            match LocalStorage::to_ics_string(&tasks) {
                Ok(ics) => println!("{ics}"),
                Err(e) => {
                    eprintln!("export failed: {e}");
                    std::process::exit(1);
                }
            }
            return Ok(());
        }
        "sync" => {
            let config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
            if config.url.is_empty() {
                println!("{}", rust_i18n::t!("offline_mode_configured"));
                return Ok(());
            }
            if config.password_kept_in_file() {
                let path = cfait::config::Config::get_path_string(ctx.as_ref()).unwrap_or_default();
                eprintln!(
                    "{}",
                    rust_i18n::t!("password_kept_in_file_note", path = path)
                );
            }
            println!("{}", rust_i18n::t!("syncing"));
            match cfait::client::RustyClient::connect_with_fallback(
                ctx.clone(),
                config,
                Some("CLI-Sync"),
            )
            .await
            {
                Ok((client, cals, _, _, warning)) => {
                    let (_, failed) = match client.get_all_tasks_reported(&cals).await {
                        Ok(r) => r,
                        Err(e) => {
                            eprintln!("{}", rust_i18n::t!("sync_error", error = e.to_string()));
                            std::process::exit(1);
                        }
                    };
                    // Local calendars are read straight from disk; only remote
                    // failures mean the server didn't fully sync.
                    let remote_failed: Vec<&str> = failed
                        .iter()
                        .filter(|h| !h.starts_with("local://"))
                        .map(|h| h.as_str())
                        .collect();
                    if let Some(w) = &warning {
                        eprintln!("{}", w);
                    }
                    if !remote_failed.is_empty() {
                        eprintln!(
                            "{}",
                            rust_i18n::t!(
                                "sync_partial_failure",
                                count = remote_failed.len(),
                                hrefs = remote_failed.join(", ")
                            )
                        );
                        std::process::exit(1);
                    }
                    println!("{}", rust_i18n::t!("sync_completed_successfully"));
                }
                Err(e) => {
                    eprintln!("{}", rust_i18n::t!("sync_error", error = e.to_string()));
                    std::process::exit(1);
                }
            }
            return Ok(());
        }
        "daemon" => {
            println!("{}", rust_i18n::t!("starting_daemon"));
            #[cfg(not(target_os = "android"))]
            let _presence_lock = cfait::storage::PresenceLock::acquire_shared(ctx.as_ref())
                .map_err(|e| eprintln!("Warning: Could not acquire presence lock: {}", e))
                .ok();
            let mut warned_password_in_file = false;
            loop {
                let config =
                    cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
                let interval = config.auto_refresh_interval_mins;
                if interval == 0 {
                    println!("{}", rust_i18n::t!("daemon_auto_refresh_disabled"));
                    return Ok(());
                }
                if config.url.is_empty() {
                    println!("{}", rust_i18n::t!("daemon_offline_sleeping"));
                } else {
                    if !warned_password_in_file && config.password_kept_in_file() {
                        let path = cfait::config::Config::get_path_string(ctx.as_ref())
                            .unwrap_or_default();
                        eprintln!(
                            "{}",
                            rust_i18n::t!("password_kept_in_file_note", path = path)
                        );
                        warned_password_in_file = true;
                    }
                    #[cfg(not(target_os = "android"))]
                    match cfait::storage::DaemonLock::try_acquire_exclusive(ctx.as_ref()) {
                        Ok(Some(_lock)) => {
                            println!("{}", rust_i18n::t!("daemon_syncing"));
                            if let Ok((client, cals, _, _, _)) =
                                cfait::client::RustyClient::connect_with_fallback(
                                    ctx.clone(),
                                    config,
                                    Some("CLI-Daemon"),
                                )
                                .await
                            {
                                let _ = client.get_all_tasks(&cals).await;
                            }
                        }
                        Ok(None) => {}
                        Err(e) => eprintln!(
                            "{}",
                            rust_i18n::t!("daemon_lock_failed", error = e.to_string())
                        ),
                    }
                }
                tokio::time::sleep(tokio::time::Duration::from_secs(interval as u64 * 60)).await;
            }
        }
        "add" | "create" => {
            let mut col_href = None;
            let mut desc_text = None;
            let mut parent_uid_arg = None;
            let mut no_wait = false;
            let mut wait = false;
            let mut use_editor = false;
            let mut i = 2;
            let mut task_args = Vec::new();
            while i < args.len() {
                if args[i] == "--no-wait" || args[i] == "-n" {
                    no_wait = true;
                    i += 1;
                } else if args[i] == "--wait" || args[i] == "-w" {
                    wait = true;
                    i += 1;
                } else if args[i] == "--edit" || args[i] == "-e" {
                    use_editor = true;
                    i += 1;
                } else if args[i] == "--collection" || args[i] == "-c" {
                    if i + 1 < args.len() {
                        col_href = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for {}", args[i]);
                        std::process::exit(1);
                    }
                } else if args[i] == "--desc" {
                    if i + 1 < args.len() {
                        desc_text = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for --desc");
                        std::process::exit(1);
                    }
                } else if args[i] == "--parent" || args[i] == "-p" {
                    if i + 1 < args.len() {
                        parent_uid_arg = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for --parent");
                        std::process::exit(1);
                    }
                } else {
                    task_args.push(args[i].clone());
                    i += 1;
                }
            }
            let mut input = {
                let lex_guard = cfait::model::parser::LEXICON.read().unwrap();
                let lex = &*lex_guard;
                task_args
                    .iter()
                    .map(|arg| shell_arg_to_smart_token(arg, lex))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            if input.trim().is_empty() && !use_editor {
                eprintln!("{}", rust_i18n::t!("error_empty_task_description"));
                std::process::exit(1);
            }

            let mut config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
            let def_time =
                chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

            // `--edit`: let the user refine the buffer in the external editor
            // before creating. Line 1 is the smart title, the lines below
            // become the description (unless --desc was given). Saving the
            // buffer unchanged creates the same task as without the flag.
            if use_editor {
                let new_content = match run_editor_cli(&input, &config) {
                    Ok(content) => content,
                    Err(e) => {
                        eprintln!("Error running editor: {}", e);
                        std::process::exit(1);
                    }
                };
                if new_content.trim().is_empty() {
                    eprintln!("{}", rust_i18n::t!("error_empty_task_description"));
                    std::process::exit(1);
                }
                let (first_line, rest) = new_content
                    .split_once('\n')
                    .unwrap_or((new_content.as_str(), ""));
                input = first_line.trim().to_string();
                if desc_text.is_none() && !rest.trim().is_empty() {
                    desc_text = Some(rest.trim().to_string());
                }
            }

            // Allow ad-hoc alias definition via CLI
            let (clean_input_1, new_goals) = cfait::model::extract_inline_goals(&input);
            let (clean_input, new_aliases) = cfait::model::extract_inline_aliases(&clean_input_1);

            let mut config_changed = false;
            if !new_goals.is_empty() {
                config.goals.extend(new_goals);
                config_changed = true;
            }
            // Only keep aliases that pass integrity checks (no self-reference or
            // cycles); warn about values that will not be applied as tags.
            let mut accepted_aliases: Vec<(String, Vec<String>)> = Vec::new();
            if !new_aliases.is_empty() {
                for (k, v) in &new_aliases {
                    match cfait::model::validate_alias_integrity(k, v, &config.tag_aliases) {
                        Ok(()) => {
                            let useless = cfait::model::find_useless_alias_values(v);
                            if !useless.is_empty() {
                                eprintln!(
                                    "{}",
                                    rust_i18n::t!(
                                        "alias_useless_values",
                                        values = useless.join(", ")
                                    )
                                );
                            }
                            config.tag_aliases.insert(k.clone(), v.clone());
                            accepted_aliases.push((k.clone(), v.clone()));
                        }
                        Err(e) => {
                            eprintln!("{}", rust_i18n::t!("error_adding_alias", error = e));
                        }
                    }
                }
                config_changed = true;
            }
            if config_changed {
                let _ = config.save_with_credentials(ctx.as_ref());
            }

            let mut temp_store = build_store_cli(&ctx).await;

            // Apply new aliases retroactively so existing tasks pick up the
            // expanded tags/locations/priority immediately. Mirrors the TUI.
            let mut alias_updates_persisted = false;
            if !accepted_aliases.is_empty() {
                let store = Arc::new(tokio::sync::Mutex::new(TaskStore::new(ctx.clone())));
                let client = Arc::new(tokio::sync::Mutex::new(None));
                let controller = cfait::controller::TaskController::new(store, client, ctx.clone());
                for (key, values) in &accepted_aliases {
                    for t in temp_store.apply_alias_retroactively(key, values) {
                        controller
                            .persist_changes(vec![cfait::journal::Action::Update(t)])
                            .await
                            .map_err(|e| anyhow::anyhow!(e))?;
                        alias_updates_persisted = true;
                    }
                }
            }

            // A pure alias/goal definition leaves only the key token behind
            // (e.g. `#garden := #balcony, #green` -> `#garden`); don't create
            // a task for it. Mirrors the mobile ALIAS_UPDATED early return.
            if cfait::model::is_pure_alias_remainder(&clean_input, config_changed) {
                println!("{}", rust_i18n::t!("goal_or_alias_updated"));
                if alias_updates_persisted {
                    let (effective_no_wait, is_auto) = get_sync_strategy(no_wait, wait, &ctx);
                    if !effective_no_wait {
                        if let Err(e) = maybe_sync(ctx.clone()).await {
                            eprintln!(
                                "{}",
                                rust_i18n::t!(
                                    "warning_background_sync_failed",
                                    error = e.to_string()
                                )
                            );
                        }
                    } else if is_auto {
                        println!("{}", rust_i18n::t!("cli_action_queued_auto"));
                    } else {
                        println!("{}", rust_i18n::t!("cli_action_queued"));
                    }
                }
                return Ok(());
            }
            let full_parent_uid = if let Some(partial) = parent_uid_arg {
                match resolve_uid(&temp_store, &partial) {
                    Some(uid) => Some(uid),
                    None => std::process::exit(1),
                }
            } else {
                None
            };

            let mut task = Task::new(&clean_input, &config.tag_aliases, def_time);
            let warnings = temp_store.resolve_dependencies(&mut task);
            if !warnings.is_empty() {
                for w in warnings {
                    eprintln!("Warning: {}", w);
                }
            }

            if let Some(d) = desc_text {
                task.description = d;
            }
            if let Some(p) = full_parent_uid {
                task.parent_uid = Some(p);
            }

            let target_href_input =
                col_href.unwrap_or_else(|| resolve_default_target_href(&ctx, &config, &temp_store));

            let mut target_href = resolve_collection_href(&ctx, &target_href_input).await;

            if !target_href.starts_with("local://")
                && !target_href.starts_with('/')
                && !target_href.starts_with("http")
            {
                eprintln!(
                    "{}",
                    rust_i18n::t!("warning_calendar_not_found", calendar = target_href)
                );
                target_href = cfait::storage::LOCAL_RECOVERY_HREF.to_string();
            }

            task.calendar_href = target_href;

            let store = Arc::new(tokio::sync::Mutex::new(TaskStore::new(ctx.clone())));
            let client = Arc::new(tokio::sync::Mutex::new(None));
            let controller = cfait::controller::TaskController::new(store, client, ctx.clone());

            let uid = controller
                .create_task(task)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            println!(
                "{}",
                rust_i18n::t!(
                    "task_added_successfully",
                    uid = &uid[..std::cmp::min(8, uid.len())]
                )
            );

            let (effective_no_wait, is_auto) = get_sync_strategy(no_wait, wait, &ctx);

            if !effective_no_wait {
                // Best-effort background sync of the journal
                if let Err(e) = maybe_sync(ctx.clone()).await {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("warning_background_sync_failed", error = e.to_string())
                    );
                }
            } else if is_auto {
                println!("{}", rust_i18n::t!("cli_action_queued_auto"));
            } else {
                println!("{}", rust_i18n::t!("cli_action_queued"));
            }
            return Ok(());
        }
        "replace" | "append" => {
            let is_append = command == "append";
            let mut col_href = None;
            let mut desc_text = None;
            let mut parent_uid_arg = None;
            let mut clear_parent = false;
            let mut clear_due = false;
            let mut clear_start = false;
            let mut clear_tags = false;
            let mut clear_loc = false;
            let mut clear_deps = false;
            let mut no_wait = false;
            let mut wait = false;
            let mut use_tree = false;
            let mut file_path = None;
            let mut i = 2;
            let mut task_args = Vec::new();
            while i < args.len() {
                if args[i] == "--no-wait" || args[i] == "-n" {
                    no_wait = true;
                    i += 1;
                } else if args[i] == "--wait" || args[i] == "-w" {
                    wait = true;
                    i += 1;
                } else if args[i] == "--tree" || args[i] == "-t" {
                    use_tree = true;
                    i += 1;
                } else if args[i] == "--file" || args[i] == "-f" {
                    if i + 1 < args.len() {
                        file_path = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for {}", args[i]);
                        std::process::exit(1);
                    }
                } else if args[i] == "--collection" || args[i] == "-c" {
                    if is_append {
                        eprintln!("Error: --collection not supported for append command");
                        std::process::exit(1);
                    }
                    if i + 1 < args.len() {
                        col_href = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for {}", args[i]);
                        std::process::exit(1);
                    }
                } else if args[i] == "--desc" {
                    if i + 1 < args.len() {
                        desc_text = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for --desc");
                        std::process::exit(1);
                    }
                } else if args[i] == "--parent" || args[i] == "-p" {
                    if is_append {
                        eprintln!("Error: --parent not supported for append command");
                        std::process::exit(1);
                    }
                    if i + 1 < args.len() {
                        parent_uid_arg = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for --parent");
                        std::process::exit(1);
                    }
                } else if args[i] == "--clear-parent" {
                    if !is_append {
                        clear_parent = true;
                    } else {
                        eprintln!("Error: --clear-parent not supported for append command");
                        std::process::exit(1);
                    }
                    i += 1;
                } else if args[i] == "--clear-due" {
                    if !is_append {
                        clear_due = true;
                    } else {
                        eprintln!("Error: --clear-due not supported for append command");
                        std::process::exit(1);
                    }
                    i += 1;
                } else if args[i] == "--clear-start" {
                    if !is_append {
                        clear_start = true;
                    } else {
                        eprintln!("Error: --clear-start not supported for append command");
                        std::process::exit(1);
                    }
                    i += 1;
                } else if args[i] == "--clear-tags" {
                    if !is_append {
                        clear_tags = true;
                    } else {
                        eprintln!("Error: --clear-tags not supported for append command");
                        std::process::exit(1);
                    }
                    i += 1;
                } else if args[i] == "--clear-loc" {
                    if !is_append {
                        clear_loc = true;
                    } else {
                        eprintln!("Error: --clear-loc not supported for append command");
                        std::process::exit(1);
                    }
                    i += 1;
                } else if args[i] == "--clear-deps" {
                    if !is_append {
                        clear_deps = true;
                    } else {
                        eprintln!("Error: --clear-deps not supported for append command");
                        std::process::exit(1);
                    }
                    i += 1;
                } else {
                    task_args.push(args[i].clone());
                    i += 1;
                }
            }
            if task_args.is_empty() {
                if is_append {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("cli_usage_append", binary_name = binary_name)
                    );
                } else {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("cli_usage_replace", binary_name = binary_name)
                    );
                }
                std::process::exit(1);
            }
            let partial_uid = task_args[0].clone();

            let input = {
                let lex_guard = cfait::model::parser::LEXICON.read().unwrap();
                let lex = &*lex_guard;
                task_args[1..]
                    .iter()
                    .map(|arg| shell_arg_to_smart_token(arg, lex))
                    .collect::<Vec<_>>()
                    .join(" ")
            };

            let mut store = build_store_cli(&ctx).await;
            let full_uid = match resolve_uid(&store, &partial_uid) {
                Some(uid) => uid,
                None => std::process::exit(1),
            };

            let mut config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();

            if let Some(path) = file_path {
                if is_append {
                    eprintln!("Error: --file is not supported for append command");
                    std::process::exit(1);
                }
                // --file replaces the whole task, so the other modifiers would
                // be silently ignored; refuse instead.
                let mut exclusive = Vec::new();
                if desc_text.is_some() {
                    exclusive.push("--desc");
                }
                if parent_uid_arg.is_some() {
                    exclusive.push("--parent");
                }
                if col_href.is_some() {
                    exclusive.push("--collection");
                }
                if clear_parent {
                    exclusive.push("--clear-parent");
                }
                if clear_due {
                    exclusive.push("--clear-due");
                }
                if clear_start {
                    exclusive.push("--clear-start");
                }
                if clear_tags {
                    exclusive.push("--clear-tags");
                }
                if clear_loc {
                    exclusive.push("--clear-loc");
                }
                if clear_deps {
                    exclusive.push("--clear-deps");
                }
                if !exclusive.is_empty() {
                    eprintln!(
                        "Error: --file cannot be combined with {}",
                        exclusive.join(", ")
                    );
                    std::process::exit(1);
                }
                let new_content = std::fs::read_to_string(&path).unwrap_or_else(|e| {
                    eprintln!("Error reading file '{}': {}", path, e);
                    std::process::exit(1);
                });

                let (actions, warnings) = match apply_markdown_update(
                    &ctx,
                    &mut store,
                    &config,
                    &full_uid,
                    &new_content,
                    use_tree,
                )
                .await
                {
                    Ok(res) => res,
                    Err(e) => {
                        eprintln!("Error applying markdown: {}", e);
                        std::process::exit(1);
                    }
                };

                if !warnings.is_empty() {
                    for w in warnings {
                        eprintln!("Warning: {}", w);
                    }
                }

                if !actions.is_empty() {
                    let store_arc = Arc::new(tokio::sync::Mutex::new(store));
                    let client_arc = Arc::new(tokio::sync::Mutex::new(None));
                    let controller =
                        cfait::controller::TaskController::new(store_arc, client_arc, ctx.clone());

                    controller
                        .persist_changes(actions)
                        .await
                        .map_err(|e| anyhow::anyhow!(e))?;
                    println!(
                        "{}",
                        rust_i18n::t!("task_updated_successfully", uid = partial_uid)
                    );

                    let (effective_no_wait, is_auto) = get_sync_strategy(no_wait, wait, &ctx);

                    if !effective_no_wait {
                        if let Err(e) = maybe_sync(ctx.clone()).await {
                            eprintln!(
                                "{}",
                                rust_i18n::t!(
                                    "warning_background_sync_failed",
                                    error = e.to_string()
                                )
                            );
                        }
                    } else if is_auto {
                        println!("{}", rust_i18n::t!("cli_action_queued_auto"));
                    } else {
                        println!("{}", rust_i18n::t!("cli_action_queued"));
                    }
                } else {
                    println!(
                        "{}",
                        rust_i18n::t!("task_no_changes_made", uid = partial_uid)
                    );
                }
                return Ok(());
            }

            let full_parent_uid = if let Some(partial) = parent_uid_arg {
                match resolve_uid(&store, &partial) {
                    Some(uid) => {
                        if uid == full_uid {
                            eprintln!("{}", rust_i18n::t!("error_cannot_be_child_of_self"));
                            std::process::exit(1);
                        }
                        Some(uid)
                    }
                    None => std::process::exit(1),
                }
            } else {
                None
            };

            let def_time =
                chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

            let mut actions = Vec::new();
            let mut changed = false;

            if !input.trim().is_empty() {
                let (clean_input_1, new_goals) = cfait::model::extract_inline_goals(&input);
                let (clean_input, new_aliases) =
                    cfait::model::extract_inline_aliases(&clean_input_1);

                let mut config_changed = false;
                if !new_goals.is_empty() {
                    config.goals.extend(new_goals);
                    config_changed = true;
                }
                if !new_aliases.is_empty() {
                    for (k, v) in &new_aliases {
                        match cfait::model::validate_alias_integrity(k, v, &config.tag_aliases) {
                            Ok(()) => {
                                let useless = cfait::model::find_useless_alias_values(v);
                                if !useless.is_empty() {
                                    eprintln!(
                                        "{}",
                                        rust_i18n::t!(
                                            "alias_useless_values",
                                            values = useless.join(", ")
                                        )
                                    );
                                }
                                config.tag_aliases.insert(k.clone(), v.clone());
                            }
                            Err(e) => {
                                eprintln!("{}", rust_i18n::t!("error_adding_alias", error = e));
                            }
                        }
                    }
                    config_changed = true;
                }
                if config_changed {
                    let _ = config.save_with_credentials(ctx.as_ref());
                }

                let mut temp_task = None;
                if let Some((task_mut, _)) = store.get_task_mut(&full_uid) {
                    let input_to_apply = if is_append {
                        let mut existing = task_mut.to_smart_string();
                        if !clean_input.trim().is_empty() {
                            existing.push(' ');
                            existing.push_str(clean_input.trim());
                        }
                        existing
                    } else {
                        clean_input
                    };
                    let mut t = task_mut.clone();

                    if clear_deps {
                        t.dependencies.clear();
                    }

                    t.apply_smart_input(&input_to_apply, &config.tag_aliases, def_time);
                    temp_task = Some(t);
                }
                if let Some(mut t) = temp_task {
                    let warnings = store.resolve_dependencies(&mut t);
                    if !warnings.is_empty() {
                        for w in warnings {
                            eprintln!("Warning: {}", w);
                        }
                    }
                    if let Some((task_mut, _)) = store.get_task_mut(&full_uid) {
                        *task_mut = t;
                        changed = true;
                    }
                }
            }

            if let Some(d) = desc_text
                && let Some((task_mut, _)) = store.get_task_mut(&full_uid)
            {
                if is_append {
                    if !task_mut.description.is_empty() {
                        task_mut.description.push_str("\n\n");
                    }
                    task_mut.description.push_str(&d);
                } else {
                    task_mut.description = d;
                }
                changed = true;
            }

            if let Some((task_mut, _)) = store.get_task_mut(&full_uid)
                && !is_append
            {
                if clear_parent {
                    if task_mut.parent_uid.is_some() {
                        task_mut.parent_uid = None;
                        changed = true;
                    }
                } else if let Some(p) = &full_parent_uid
                    && task_mut.parent_uid.as_deref() != Some(p.as_str())
                {
                    task_mut.parent_uid = Some(p.clone());
                    changed = true;
                }

                if clear_due && task_mut.due.is_some() {
                    task_mut.due = None;
                    changed = true;
                }
                if clear_start && task_mut.dtstart.is_some() {
                    task_mut.dtstart = None;
                    changed = true;
                }
                if clear_tags && !task_mut.categories.is_empty() {
                    task_mut.categories.clear();
                    changed = true;
                }
                if clear_loc && !task_mut.locations.is_empty() {
                    task_mut.locations.clear();
                    changed = true;
                }
                if clear_deps && input.trim().is_empty() && !task_mut.dependencies.is_empty() {
                    task_mut.dependencies.clear();
                    changed = true;
                }
            }

            if changed && let Some((task_mut, _)) = store.get_task_mut(&full_uid) {
                task_mut.sequence += 1;
                actions.push(cfait::journal::Action::Update(task_mut.clone()));
            }

            if !is_append && let Some(target_href_input) = col_href {
                let matched_href = resolve_collection_href(&ctx, &target_href_input).await;
                let intent = cfait::model::AppIntent::MoveTask {
                    uid: full_uid.clone(),
                    target_href: matched_href,
                };
                let (move_forward, _, _, _) = store.apply_task_intent(&intent, &config);
                actions.extend(move_forward);
            }

            if !actions.is_empty() {
                let store_arc = Arc::new(tokio::sync::Mutex::new(store));
                let client_arc = Arc::new(tokio::sync::Mutex::new(None));
                let controller =
                    cfait::controller::TaskController::new(store_arc, client_arc, ctx.clone());

                controller
                    .persist_changes(actions)
                    .await
                    .map_err(|e| anyhow::anyhow!(e))?;
                println!(
                    "{}",
                    rust_i18n::t!("task_updated_successfully", uid = partial_uid)
                );

                let (effective_no_wait, is_auto) = get_sync_strategy(no_wait, wait, &ctx);

                if !effective_no_wait {
                    if let Err(e) = maybe_sync(ctx.clone()).await {
                        eprintln!(
                            "{}",
                            rust_i18n::t!("warning_background_sync_failed", error = e.to_string())
                        );
                    }
                } else if is_auto {
                    println!("{}", rust_i18n::t!("cli_action_queued_auto"));
                } else {
                    println!("{}", rust_i18n::t!("cli_action_queued"));
                }
            } else {
                println!(
                    "{}",
                    rust_i18n::t!("task_no_changes_made", uid = partial_uid)
                );
            }
            return Ok(());
        }
        "edit" => {
            let mut no_wait = false;
            let mut wait = false;
            let mut use_tree = false;
            let mut partial_uid = String::new();

            let mut i = 2;
            while i < args.len() {
                if args[i] == "--no-wait" || args[i] == "-n" {
                    no_wait = true;
                } else if args[i] == "--wait" || args[i] == "-w" {
                    wait = true;
                } else if args[i] == "--tree" || args[i] == "-t" {
                    use_tree = true;
                } else if partial_uid.is_empty() {
                    partial_uid = args[i].clone();
                }
                i += 1;
            }
            if partial_uid.is_empty() {
                eprintln!("{}", rust_i18n::t!("error_missing_uid"));
                std::process::exit(1);
            }

            let mut store = build_store_cli(&ctx).await;
            let full_uid = match resolve_uid(&store, &partial_uid) {
                Some(uid) => uid,
                None => std::process::exit(1),
            };

            let config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();

            let task_is_journal = store
                .get_task_ref(&full_uid)
                .map(|t| t.is_journal)
                .unwrap_or(false);
            let initial_content = cfait::model::calendar::tag_edit_buffer(if use_tree {
                let mut cals =
                    cfait::cache::Cache::load_calendars(ctx.as_ref()).unwrap_or_default();
                if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
                    cals.extend(locals);
                }
                cfait::model::extractor::serialize_task_tree(
                    &store,
                    &full_uid,
                    &cals,
                    task_is_journal,
                )
            } else {
                let task = store.get_task_ref(&full_uid).unwrap();
                let mut content = task.to_smart_string();
                // The subtree minus the root line: child shadows render
                // inline, and the save re-binds what the user saw.
                let mut cals =
                    cfait::cache::Cache::load_calendars(ctx.as_ref()).unwrap_or_default();
                if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
                    cals.extend(locals);
                }
                let desc_md =
                    cfait::model::extractor::serialize_merged_description(&store, &full_uid, &cals);
                if !desc_md.is_empty() {
                    content.push_str("\n\n");
                    content.push_str(&desc_md);
                }
                content
            });

            let new_content = match run_editor_cli(&initial_content, &config) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("Error running editor: {}", e);
                    std::process::exit(1);
                }
            };

            if new_content.trim() == initial_content.trim() {
                println!("No changes made.");
                return Ok(());
            }

            let (actions, warnings) = match apply_markdown_update(
                &ctx,
                &mut store,
                &config,
                &full_uid,
                &new_content,
                use_tree,
            )
            .await
            {
                Ok(res) => res,
                Err(e) => {
                    eprintln!("Error applying markdown: {}", e);
                    std::process::exit(1);
                }
            };
            if !warnings.is_empty() {
                for w in warnings {
                    eprintln!("Warning: {}", w);
                }
            }

            if !actions.is_empty() {
                let store_arc = Arc::new(tokio::sync::Mutex::new(store));
                let client_arc = Arc::new(tokio::sync::Mutex::new(None));
                let controller =
                    cfait::controller::TaskController::new(store_arc, client_arc, ctx.clone());

                controller
                    .persist_changes(actions)
                    .await
                    .map_err(|e| anyhow::anyhow!(e))?;
                println!(
                    "{}",
                    rust_i18n::t!("task_updated_successfully", uid = partial_uid)
                );

                let (effective_no_wait, is_auto) = get_sync_strategy(no_wait, wait, &ctx);

                if !effective_no_wait {
                    if let Err(e) = maybe_sync(ctx.clone()).await {
                        eprintln!(
                            "{}",
                            rust_i18n::t!("warning_background_sync_failed", error = e.to_string())
                        );
                    }
                } else if is_auto {
                    println!("{}", rust_i18n::t!("cli_action_queued_auto"));
                } else {
                    println!("{}", rust_i18n::t!("cli_action_queued"));
                }
            } else {
                println!("No actions generated.");
            }
            return Ok(());
        }
        "list" | "search" => {
            // Parse arguments: support explicit --all, --json, --fields <a,b>, and -c <id>
            let mut show_all = false;
            let mut as_json = false;
            let mut fields_csv: Option<String> = None;
            let mut col_href = None;
            let mut parent_uid_arg = None;
            let mut query_parts: Vec<String> = Vec::new();

            let mut i = 2;
            while i < args.len() {
                if args[i] == "--all" {
                    show_all = true;
                    i += 1;
                } else if args[i] == "--json" {
                    as_json = true;
                    i += 1;
                } else if args[i] == "--fields" {
                    if i + 1 < args.len() {
                        fields_csv = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for --fields");
                        std::process::exit(1);
                    }
                } else if args[i] == "--collection" || args[i] == "-c" {
                    if i + 1 < args.len() {
                        col_href = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for {}", args[i]);
                        std::process::exit(1);
                    }
                } else if args[i] == "--parent" || args[i] == "-p" {
                    if i + 1 < args.len() {
                        parent_uid_arg = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        eprintln!("Error: Missing value for --parent");
                        std::process::exit(1);
                    }
                } else {
                    query_parts.push(args[i].clone());
                    i += 1;
                }
            }

            // Both `list` and `search` accept an optional positional query that
            // filters the output; a bare `cfait list` still shows everything.
            let query = query_parts.join(" ");

            let config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
            let default_reminder_time = config.parsed_default_reminder_time();
            let store = build_store_cli(&ctx).await;

            let mut hidden: HashSet<String> = HashSet::new();
            let mut hide_completed = config.hide_completed;
            if !show_all {
                hidden.extend(config.hidden_calendars.into_iter());
                hidden.extend(config.disabled_calendars.into_iter());
            } else {
                hide_completed = false;
            }

            let mut target_href = None;
            if let Some(col_id) = col_href {
                target_href = Some(resolve_collection_href(&ctx, &col_id).await);
            }

            if target_href.as_deref() != Some(cfait::storage::LOCAL_TRASH_HREF) {
                hidden.insert(cfait::storage::LOCAL_TRASH_HREF.to_string());
            }
            if target_href.as_deref() != Some(cfait::storage::LOCAL_RECOVERY_HREF) {
                hidden.insert(cfait::storage::LOCAL_RECOVERY_HREF.to_string());
            }

            let full_parent_uid = if let Some(partial) = parent_uid_arg {
                match resolve_uid(&store, &partial) {
                    Some(uid) => Some(uid),
                    None => std::process::exit(1),
                }
            } else {
                None
            };

            let cutoff_date = if show_all {
                None
            } else {
                config
                    .sort_cutoff_days
                    .map(|d| Utc::now() + chrono::Duration::days(d as i64))
            };

            // Local empty sets to satisfy FilterOptions references
            let selected_categories: HashSet<String> = HashSet::new();
            let selected_locations: HashSet<String> = HashSet::new();
            let expanded_done_groups: HashSet<String> = HashSet::new();
            let expanded_tags: HashSet<String> = HashSet::new();
            let expanded_locations: HashSet<String> = HashSet::new();
            let search_collapsed_tasks: HashSet<String> = HashSet::new();

            // Collection registry so `col:` search filters can match by name.
            let mut all_calendars: Vec<cfait::model::CalendarListEntry> = Vec::new();
            if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
                all_calendars.extend(locals);
            }
            if let Ok(remotes) = cfait::cache::Cache::load_calendars(ctx.as_ref()) {
                all_calendars.extend(remotes);
            }

            let res = store.filter(FilterOptions {
                active_cal_href: target_href.as_deref(),
                hidden_calendars: &hidden,
                calendars: &all_calendars,
                selected_categories: &selected_categories,
                selected_locations: &selected_locations,
                match_all_categories: false,
                search_term: &query,
                hide_completed_global: hide_completed,
                hide_fully_completed_tags: !show_all && config.hide_fully_completed_tags,
                hide_aliases_in_sidebar: config.hide_aliases_in_sidebar,
                cutoff_date,
                min_duration: None,
                max_duration: None,
                include_unset_duration: true,
                urgent_days: config.urgent_days_horizon,
                urgent_prio: config.urgent_priority_threshold,
                default_priority: config.default_priority,
                start_grace_period_days: config.start_grace_period_days,
                sort_standard_by_priority: config.sort_standard_by_priority,
                sort_preset: config.sort_preset,
                paused_sort_behavior: config.paused_sort_behavior,
                sort_tiebreak_recent: config.sort_tiebreak_recent,
                default_reminder_time,
                expanded_done_groups: &expanded_done_groups,
                expanded_tags: &expanded_tags,
                expanded_locations: &expanded_locations,
                max_done_roots: usize::MAX,
                max_done_subtasks: usize::MAX,
                tag_aliases: &config.tag_aliases,
                search_collapsed_tasks: &search_collapsed_tasks,
                focused_task_uid: full_parent_uid.as_deref(),
            });

            // --fields takes precedence over --json: print one TSV line per
            // task with only the requested columns, for scripting.
            if let Some(fields_csv) = fields_csv {
                let fields: Vec<&str> = fields_csv
                    .split(',')
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                    .collect();
                if fields.is_empty() {
                    eprintln!("Error: --fields needs at least one field name");
                    std::process::exit(1);
                }
                let unknown: Vec<&str> = fields
                    .iter()
                    .copied()
                    .filter(|f| !cfait::model::display::TASK_FIELDS.contains(f))
                    .collect();
                if !unknown.is_empty() {
                    eprintln!(
                        "Error: unknown field(s): {}\nValid fields: {}",
                        unknown.join(", "),
                        cfait::model::display::TASK_FIELDS.join(", ")
                    );
                    std::process::exit(1);
                }
                for item in res.items {
                    if let cfait::store::TaskListItem::Task(t) = item {
                        let cols: Vec<String> = fields
                            .iter()
                            .map(|f| {
                                cfait::model::display::task_field_value(&t, f).unwrap_or_default()
                            })
                            .collect();
                        println!("{}", cols.join("\t"));
                    }
                }
                return Ok(());
            }

            if as_json {
                let tasks: Vec<&Task> = res
                    .items
                    .iter()
                    .filter_map(|i| {
                        if let cfait::store::TaskListItem::Task(t) = i {
                            Some(t.as_ref())
                        } else {
                            None
                        }
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&tasks).unwrap_or_default()
                );
                return Ok(());
            }

            if res.items.is_empty() {
                println!("{}", rust_i18n::t!("status_no_tasks_found"));
                return Ok(());
            }

            for item in res.items {
                if let cfait::store::TaskListItem::Task(t) = item {
                    let symbol = t.checkbox_symbol();
                    let indent = "  ".repeat(t.depth);
                    let smart = t.to_smart_string();
                    let summary_escaped = cfait::model::parser::escape_summary(&t.summary);
                    let metadata = smart.replacen(&summary_escaped, "", 1).trim().to_string();
                    let uid_short: String = t.uid.chars().take(8).collect();

                    let meta_str = if metadata.is_empty() {
                        String::new()
                    } else {
                        format!(" {}", metadata)
                    };
                    println!(
                        "{}{} {}{} [{}]",
                        indent, symbol, t.summary, meta_str, uid_short
                    );
                }
            }
            return Ok(());
        }
        "tree" => {
            let mut partial = String::new();
            let mut plain = false;
            for arg in args.iter().skip(2) {
                if arg == "--plain" {
                    plain = true;
                } else if arg.starts_with('-') {
                    eprintln!("Error: Unknown flag '{}' for tree command", arg);
                    std::process::exit(1);
                } else if !partial.is_empty() {
                    eprintln!("Error: tree command takes exactly one <uid>");
                    std::process::exit(1);
                } else {
                    partial = arg.clone();
                }
            }
            if partial.is_empty() {
                eprintln!("{}", rust_i18n::t!("error_uid_required"));
                std::process::exit(1);
            }

            let store = build_store_cli(&ctx).await;
            let uid = match resolve_uid(&store, &partial) {
                Some(uid) => uid,
                None => std::process::exit(1),
            };

            let mut cals = cfait::cache::Cache::load_calendars(ctx.as_ref()).unwrap_or_default();
            if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
                cals.extend(locals);
            }
            let is_journal = store
                .get_task_ref(&uid)
                .map(|t| t.is_journal)
                .unwrap_or(false);
            let tree_md = if plain {
                cfait::model::extractor::serialize_task_tree_plain(&store, &uid, &cals, is_journal)
            } else {
                cfait::model::extractor::serialize_task_tree(&store, &uid, &cals, is_journal)
            };
            println!("{}", tree_md);
            return Ok(());
        }
        "view" | "show" => {
            let mut as_json = false;
            let mut partial = String::new();
            for arg in args.iter().skip(2) {
                if arg == "--json" {
                    as_json = true;
                } else if arg.starts_with('-') {
                    eprintln!("Error: Unknown flag '{}' for {} command", arg, command);
                    std::process::exit(1);
                } else if !partial.is_empty() {
                    eprintln!("Error: {} command takes exactly one <uid>", command);
                    std::process::exit(1);
                } else {
                    partial = arg.clone();
                }
            }
            if partial.is_empty() {
                eprintln!("{}", rust_i18n::t!("error_uid_required"));
                std::process::exit(1);
            }

            let store = build_store_cli(&ctx).await;
            let uid = match resolve_uid(&store, &partial) {
                Some(uid) => uid,
                None => std::process::exit(1),
            };
            let t = store
                .get_task_ref(&uid)
                .ok_or_else(|| anyhow::anyhow!(rust_i18n::t!("error_task_not_found")))?;

            if as_json {
                println!("{}", serde_json::to_string_pretty(&t).unwrap_or_default());
                return Ok(());
            }

            println!("{}:  {}", rust_i18n::t!("cli_view_summary"), t.summary);
            println!(
                "{}:   {:?} {}",
                rust_i18n::t!("cli_view_status"),
                t.status,
                t.checkbox_symbol()
            );
            println!("{}:      {}", rust_i18n::t!("cli_view_uid"), t.uid);
            if let Some(c) = t.created_date() {
                println!(
                    "{}:   {}",
                    rust_i18n::t!("cli_view_created"),
                    c.to_rfc3339()
                );
            }
            if let Some(m) = t.last_modified_date() {
                println!("{}: {}", rust_i18n::t!("cli_view_modified"), m.to_rfc3339());
            }
            if let Some(s) = &t.dtstart {
                println!(
                    "{}:    {}",
                    rust_i18n::t!("cli_view_start"),
                    s.format_smart()
                );
            }
            if let Some(d) = &t.due {
                println!(
                    "{}:      {}",
                    rust_i18n::t!("cli_view_due"),
                    d.format_smart()
                );
            }
            if let Some(r) = &t.rrule {
                let pretty =
                    cfait::model::parser::prettify_recurrence(r, t.is_relative_recurrence());
                println!("{}:    {}", rust_i18n::t!("cli_view_recur"), pretty);
            }
            if !t.categories.is_empty() {
                println!(
                    "{}:     {}",
                    rust_i18n::t!("cli_view_tags"),
                    t.categories.join(", ")
                );
            }
            if !t.locations.is_empty() {
                println!(
                    "{}: {}",
                    rust_i18n::t!("cli_view_location"),
                    t.locations.join(", ")
                );
            }
            for line in cfait::cli::relation_lines(&store, t) {
                println!("{}", line);
            }
            if !t.description.is_empty() {
                println!(
                    "\n{}:\n{}",
                    rust_i18n::t!("cli_view_description"),
                    t.description
                );
            }
            return Ok(());
        }
        "start" | "pause" | "toggle" | "done" => {
            let store = build_store_cli(&ctx).await;
            let mut partial_uid = String::new();
            let mut no_wait = false;
            let mut wait = false;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--no-wait" || args[i] == "-n" {
                    no_wait = true;
                } else if args[i] == "--wait" || args[i] == "-w" {
                    wait = true;
                } else if partial_uid.is_empty() {
                    partial_uid = args[i].clone();
                }
                i += 1;
            }
            if partial_uid.is_empty() {
                eprintln!("{}", rust_i18n::t!("error_missing_uid"));
                std::process::exit(1);
            }
            let full_uid = match resolve_uid(&store, &partial_uid) {
                Some(uid) => uid,
                None => std::process::exit(1),
            };

            let config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
            let store_arc = Arc::new(tokio::sync::Mutex::new(store));
            let client_arc = Arc::new(tokio::sync::Mutex::new(None));
            let controller =
                cfait::controller::TaskController::new(store_arc, client_arc, ctx.clone());

            match command {
                "start" => {
                    let mut store_lock = controller.store.lock().await;
                    let intent = cfait::model::AppIntent::StartTask {
                        uid: full_uid.clone(),
                    };
                    let (forward, _, _, _) = store_lock.apply_task_intent(&intent, &config);
                    drop(store_lock);
                    controller
                        .persist_changes(forward)
                        .await
                        .map_err(|e| anyhow::anyhow!(e))?;
                    println!("{}", rust_i18n::t!("task_started", uid = partial_uid));
                }
                "pause" => {
                    let mut store_lock = controller.store.lock().await;
                    let intent = cfait::model::AppIntent::PauseTask {
                        uid: full_uid.clone(),
                    };
                    let (forward, _, _, _) = store_lock.apply_task_intent(&intent, &config);
                    drop(store_lock);
                    controller
                        .persist_changes(forward)
                        .await
                        .map_err(|e| anyhow::anyhow!(e))?;
                    println!("{}", rust_i18n::t!("task_paused", uid = partial_uid));
                }
                "toggle" => {
                    let mut store_lock = controller.store.lock().await;
                    let intent = cfait::model::AppIntent::ToggleTask {
                        uid: full_uid.clone(),
                    };
                    let (forward, _, _, _) = store_lock.apply_task_intent(&intent, &config);
                    drop(store_lock);
                    controller
                        .persist_changes(forward)
                        .await
                        .map_err(|e| anyhow::anyhow!(e))?;
                    println!("{}", rust_i18n::t!("task_toggled", uid = partial_uid));
                }
                "done" => {
                    // Idempotent: completing an already-closed task is a no-op
                    // instead of re-opening it (the old toggle behavior).
                    let mut store_lock = controller.store.lock().await;
                    let already_done = store_lock
                        .get_task_ref(&full_uid)
                        .is_some_and(|t| t.status.is_done());
                    if already_done {
                        drop(store_lock);
                        println!("{}", rust_i18n::t!("task_already_done", uid = partial_uid));
                        return Ok(());
                    }
                    let intent = cfait::model::AppIntent::ToggleTask {
                        uid: full_uid.clone(),
                    };
                    let (forward, _, _, _) = store_lock.apply_task_intent(&intent, &config);
                    drop(store_lock);
                    controller
                        .persist_changes(forward)
                        .await
                        .map_err(|e| anyhow::anyhow!(e))?;
                    println!("{}", rust_i18n::t!("task_done", uid = partial_uid));
                }
                _ => unreachable!("command is one of start/pause/toggle/done"),
            }

            let (effective_no_wait, is_auto) = get_sync_strategy(no_wait, wait, &ctx);

            if !effective_no_wait {
                // Best-effort background sync
                if let Err(e) = maybe_sync(ctx.clone()).await {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("warning_background_sync_failed", error = e.to_string())
                    );
                }
            } else if is_auto {
                println!("{}", rust_i18n::t!("cli_action_queued_auto"));
            } else {
                println!("{}", rust_i18n::t!("cli_action_queued"));
            }
            return Ok(());
        }
        "login" => {
            let rest: Vec<&str> = args[2..].iter().map(|s| s.as_str()).collect();
            if rest.contains(&"--oidc") {
                login_oidc_cmd(ctx.clone(), &rest).await?;
                return Ok(());
            }
            if rest.contains(&"--bearer") {
                login_bearer_cmd(ctx.clone(), &rest)?;
                return Ok(());
            }
            if args.len() < 4 {
                eprintln!("Usage: {} login <url> <username>", binary_name);
                std::process::exit(1);
            }
            let url = &args[2];
            let username = &args[3];
            let pass =
                rpassword::prompt_password(rust_i18n::t!("tui_password_prompt").to_string())?;

            let mut config = cfait::config::Config::load(ctx.as_ref()).unwrap_or_default();
            let old_config = config.clone();

            config.url = url.clone();
            config.username = username.clone();
            config.password = pass;

            config.update_sync_timestamp_if_changed(&old_config);
            let persisted = config.save_with_credentials(ctx.as_ref())?;

            if config.password_command.is_some() {
                println!("{}", rust_i18n::t!("login_password_command"));
            } else if persisted {
                println!("{}", rust_i18n::t!("login_saved_keyring"));
            } else {
                let path = cfait::config::Config::get_path_string(ctx.as_ref()).unwrap_or_default();
                println!(
                    "{}",
                    rust_i18n::t!("password_kept_in_file_note", path = path)
                );
            }
            return Ok(());
        }
        "logout" => {
            let mut config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
            // Best-effort: drop the stored OIDC token bundle.
            cfait::client::oidc::clear_bundle(&config.oidc_keyring_key());
            config.auth_mode = cfait::config::AuthMode::Basic;
            config.password = String::new();
            config.oidc_issuer = String::new();
            config.oidc_client_id = String::new();
            config.oidc_scope = None;
            config.oidc_client_secret_command = None;
            config.save_with_credentials(ctx.as_ref())?;
            println!("{}", rust_i18n::t!("logout_done"));
            return Ok(());
        }
        "collection" => {
            let sub = args.get(2).map(|s| s.as_str()).unwrap_or("list");
            if sub == "list" {
                let as_json = args.iter().any(|a| a == "--json");
                let mut all_cals = Vec::new();
                if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
                    all_cals.extend(locals);
                }
                if let Ok(remotes) = cfait::cache::Cache::load_calendars(ctx.as_ref()) {
                    all_cals.extend(remotes);
                }
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&all_cals).unwrap_or_default()
                    );
                    return Ok(());
                }
                println!("{:<30} {:<40} COLOR", "NAME", "HREF");
                for cal in all_cals {
                    println!(
                        "{:<30} {:<40} {}",
                        cal.name,
                        cal.href,
                        cal.color.unwrap_or_default()
                    );
                }
                return Ok(());
            }

            if sub == "default" {
                let mut config =
                    cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
                if args.len() < 4 {
                    match &config.default_calendar {
                        Some(href) => {
                            println!(
                                "{}",
                                rust_i18n::t!("collection_default_current", href = href)
                            );
                        }
                        None => {
                            eprintln!(
                                "{}",
                                rust_i18n::t!("cli_usage_collection", binary_name = binary_name)
                            );
                            std::process::exit(1);
                        }
                    }
                    return Ok(());
                }
                let query = args[3].to_lowercase();
                let mut all_cals = Vec::new();
                if let Ok(locals) = cfait::storage::LocalCalendarRegistry::load(ctx.as_ref()) {
                    all_cals.extend(locals);
                }
                if let Ok(remotes) = cfait::cache::Cache::load_calendars(ctx.as_ref()) {
                    all_cals.extend(remotes);
                }
                let matches: Vec<_> = all_cals
                    .iter()
                    .filter(|c| {
                        c.href.eq_ignore_ascii_case(&query) || c.name.eq_ignore_ascii_case(&query)
                    })
                    .collect();
                let target = match matches.as_slice() {
                    [] => {
                        eprintln!(
                            "{}",
                            rust_i18n::t!(
                                "error_collection_not_found",
                                query = args[3],
                                binary_name = binary_name
                            )
                        );
                        std::process::exit(1);
                    }
                    [t] => *t,
                    _ => {
                        eprintln!(
                            "{}",
                            rust_i18n::t!(
                                "error_collection_ambiguous",
                                query = args[3],
                                binary_name = binary_name
                            )
                        );
                        std::process::exit(1);
                    }
                };
                config.default_calendar = Some(target.href.clone());
                config.hidden_calendars.retain(|h| h != &target.href);
                if let Err(e) = config.save_with_credentials(ctx.as_ref()) {
                    eprintln!("Failed to save config: {}", e);
                    std::process::exit(1);
                }
                println!(
                    "{}",
                    rust_i18n::t!(
                        "collection_default_set",
                        name = target.name,
                        href = target.href
                    )
                );
                return Ok(());
            }

            if args.len() < 4 {
                eprintln!(
                    "{}",
                    rust_i18n::t!("cli_usage_collection", binary_name = binary_name)
                );
                std::process::exit(1);
            }
            let sub = &args[2];
            let config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
            let client =
                match cfait::client::RustyClient::from_config(ctx.clone(), &config, Some("CLI")) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("Failed to initialize client: {}", e);
                        std::process::exit(1);
                    }
                };

            match sub.as_str() {
                "create" => {
                    let name = &args[3];
                    let mut color = None;
                    if args.get(4).is_some_and(|a| a == "--color") {
                        if args.len() >= 6 {
                            color = Some(args[5].as_str());
                        } else {
                            eprintln!("Error: Missing value for --color");
                            std::process::exit(1);
                        }
                    }
                    match client.create_calendar(name, color).await {
                        Ok(href) => {
                            println!("{}", rust_i18n::t!("collection_created_href", href = href))
                        }
                        Err(e) => {
                            eprintln!("{}", rust_i18n::t!("error_creating_collection", error = e));
                            std::process::exit(1);
                        }
                    }
                }
                "edit" => {
                    let href = &args[3];
                    let mut name = None;
                    let mut color = None;
                    let mut i = 4;
                    while i < args.len() {
                        if args[i] == "--name" && i + 1 < args.len() {
                            name = Some(args[i + 1].as_str());
                            i += 2;
                        } else if args[i] == "--color" && i + 1 < args.len() {
                            color = Some(args[i + 1].as_str());
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    if let Some(n) = name {
                        match client.update_calendar(href, n, color).await {
                            Ok(_) => println!(
                                "{}",
                                rust_i18n::t!("collection_updated_href", href = href)
                            ),
                            Err(e) => {
                                eprintln!(
                                    "{}",
                                    rust_i18n::t!("error_updating_collection", error = e)
                                );
                                std::process::exit(1);
                            }
                        }
                    } else {
                        eprintln!("{}", rust_i18n::t!("error_name_required"));
                        std::process::exit(1);
                    }
                }
                _ => {
                    eprintln!("{}", rust_i18n::t!("error_unknown_collection_command"));
                    std::process::exit(1);
                }
            }
            return Ok(());
        }
        "move" | "mv" => {
            let mut target_href = None;
            let mut partial_uid = String::new();
            let mut no_wait = false;
            let mut wait = false;
            let mut use_tree = false;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--no-wait" || args[i] == "-n" {
                    no_wait = true;
                    i += 1;
                } else if args[i] == "--wait" || args[i] == "-w" {
                    wait = true;
                    i += 1;
                } else if args[i] == "--tree" || args[i] == "-t" {
                    use_tree = true;
                    i += 1;
                } else if partial_uid.is_empty() {
                    partial_uid = args[i].clone();
                    i += 1;
                } else if target_href.is_none() {
                    target_href = Some(args[i].clone());
                    i += 1;
                } else {
                    i += 1;
                }
            }

            if partial_uid.is_empty() || target_href.is_none() {
                eprintln!("Usage: {} move <uid> <collection> [--tree]", binary_name);
                std::process::exit(1);
            }
            let target_str = target_href.unwrap();
            let matched_href = resolve_collection_href(&ctx, &target_str).await;

            let mut store = build_store_cli(&ctx).await;
            let full_uid = match resolve_uid(&store, &partial_uid) {
                Some(uid) => uid,
                None => std::process::exit(1),
            };

            let config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
            let intent = if use_tree {
                cfait::model::AppIntent::MoveTaskTree {
                    uid: full_uid.clone(),
                    target_href: matched_href,
                }
            } else {
                cfait::model::AppIntent::MoveTask {
                    uid: full_uid.clone(),
                    target_href: matched_href,
                }
            };

            let (forward, _, _, _) = store.apply_task_intent(&intent, &config);

            if !forward.is_empty() {
                let store_arc = Arc::new(tokio::sync::Mutex::new(store));
                let client_arc = Arc::new(tokio::sync::Mutex::new(None));
                let controller =
                    cfait::controller::TaskController::new(store_arc, client_arc, ctx.clone());

                controller
                    .persist_changes(forward)
                    .await
                    .map_err(|e| anyhow::anyhow!(e))?;
                println!("Task moved successfully.");

                let (effective_no_wait, is_auto) = get_sync_strategy(no_wait, wait, &ctx);

                if !effective_no_wait {
                    if let Err(e) = maybe_sync(ctx.clone()).await {
                        eprintln!(
                            "{}",
                            rust_i18n::t!("warning_background_sync_failed", error = e.to_string())
                        );
                    }
                } else if is_auto {
                    println!("{}", rust_i18n::t!("cli_action_queued_auto"));
                } else {
                    println!("{}", rust_i18n::t!("cli_action_queued"));
                }
            } else {
                println!("No changes made (task already in collection).");
            }
            return Ok(());
        }
        "delete" | "rm" => {
            let mut partial_uid = String::new();
            let mut no_wait = false;
            let mut wait = false;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--no-wait" || args[i] == "-n" {
                    no_wait = true;
                } else if args[i] == "--wait" || args[i] == "-w" {
                    wait = true;
                } else if partial_uid.is_empty() {
                    partial_uid = args[i].clone();
                }
                i += 1;
            }
            if partial_uid.is_empty() {
                eprintln!("{}", rust_i18n::t!("error_missing_uid"));
                std::process::exit(1);
            }
            let store = build_store_cli(&ctx).await;
            let full_uid = match resolve_uid(&store, &partial_uid) {
                Some(uid) => uid,
                None => std::process::exit(1),
            };

            let config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
            let store_arc = Arc::new(tokio::sync::Mutex::new(store));
            let client_arc = Arc::new(tokio::sync::Mutex::new(None));
            let controller =
                cfait::controller::TaskController::new(store_arc, client_arc, ctx.clone());

            let actions = {
                let mut store_lock = controller.store.lock().await;
                let intent = cfait::model::AppIntent::DeleteTask {
                    uid: full_uid.clone(),
                };
                let (forward, _, _, _) = store_lock.apply_task_intent(&intent, &config);
                forward
            };
            controller
                .persist_changes(actions)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            println!("{}", rust_i18n::t!("task_deleted", uid = partial_uid));

            let (effective_no_wait, is_auto) = get_sync_strategy(no_wait, wait, &ctx);

            if !effective_no_wait {
                // Best-effort background sync
                if let Err(e) = maybe_sync(ctx.clone()).await {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("warning_background_sync_failed", error = e.to_string())
                    );
                }
            } else if is_auto {
                println!("{}", rust_i18n::t!("cli_action_queued_auto"));
            } else {
                println!("{}", rust_i18n::t!("cli_action_queued"));
            }
            return Ok(());
        }
        "restore" => {
            let mut partial_uid = String::new();
            let mut no_wait = false;
            let mut wait = false;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--no-wait" || args[i] == "-n" {
                    no_wait = true;
                } else if args[i] == "--wait" || args[i] == "-w" {
                    wait = true;
                } else if partial_uid.is_empty() {
                    partial_uid = args[i].clone();
                }
                i += 1;
            }
            if partial_uid.is_empty() {
                eprintln!("{}", rust_i18n::t!("error_missing_uid"));
                std::process::exit(1);
            }
            let mut store = build_store_cli(&ctx).await;
            // resolve_uid ignores system calendars, so trash items are
            // matched directly against the trash calendar.
            let mut trash_tasks = cfait::storage::LocalStorage::load_for_href(
                ctx.as_ref(),
                cfait::storage::LOCAL_TRASH_HREF,
            )
            .unwrap_or_default();
            cfait::journal::Journal::apply_to_tasks(
                ctx.as_ref(),
                &mut trash_tasks,
                cfait::storage::LOCAL_TRASH_HREF,
            );
            if !trash_tasks.is_empty() {
                store.insert(
                    cfait::storage::LOCAL_TRASH_HREF.to_string(),
                    trash_tasks.clone(),
                );
            }
            let clean = partial_uid.trim();
            let matches: Vec<String> = trash_tasks
                .iter()
                .filter(|t| {
                    t.uid.starts_with(clean)
                        || cfait::model::matcher::contains_ignore_case(&t.summary, clean)
                })
                .map(|t| t.uid.clone())
                .collect();
            let full_uid = match matches.len() {
                1 => matches.into_iter().next().unwrap(),
                0 => {
                    eprintln!("{}", rust_i18n::t!("cli_restore_no_match"));
                    std::process::exit(1);
                }
                _ => {
                    eprintln!("{}", rust_i18n::t!("cli_restore_ambiguous"));
                    std::process::exit(1);
                }
            };

            let config =
                cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap_or_default();
            let store_arc = Arc::new(tokio::sync::Mutex::new(store));
            let client_arc = Arc::new(tokio::sync::Mutex::new(None));
            let controller =
                cfait::controller::TaskController::new(store_arc, client_arc, ctx.clone());

            let actions = {
                let mut store_lock = controller.store.lock().await;
                let intent = cfait::model::AppIntent::RestoreTaskTree {
                    uid: full_uid.clone(),
                };
                let (forward, _, _, _) = store_lock.apply_task_intent(&intent, &config);
                forward
            };
            if actions.is_empty() {
                eprintln!("{}", rust_i18n::t!("cli_restore_not_trashed"));
                std::process::exit(1);
            }
            controller
                .persist_changes(actions)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            println!("{}", rust_i18n::t!("task_restored", uid = partial_uid));

            let (effective_no_wait, is_auto) = get_sync_strategy(no_wait, wait, &ctx);

            if !effective_no_wait {
                // Best-effort background sync
                if let Err(e) = maybe_sync(ctx.clone()).await {
                    eprintln!(
                        "{}",
                        rust_i18n::t!("warning_background_sync_failed", error = e.to_string())
                    );
                }
            } else if is_auto {
                println!("{}", rust_i18n::t!("cli_action_queued_auto"));
            } else {
                println!("{}", rust_i18n::t!("cli_action_queued"));
            }
            return Ok(());
        }
        "" => {
            // No non-interactive command provided; fall through to start the interactive TUI.
        }
        _ => {
            eprintln!(
                "{}",
                rust_i18n::t!("error_unknown_command", command = command)
            );
            std::process::exit(1);
        }
    }

    // --- Start interactive TUI ---
    #[cfg(not(target_os = "android"))]
    let _ui_lock = cfait::storage::DaemonLock::acquire_shared(ctx.as_ref())
        .map_err(|e| eprintln!("Warning: Could not acquire shared UI lock: {}", e))
        .ok();

    #[cfg(not(target_os = "android"))]
    let _presence_lock = cfait::storage::PresenceLock::acquire_shared(ctx.as_ref())
        .map_err(|e| eprintln!("Warning: Could not acquire presence lock: {}", e))
        .ok();

    cfait::tui::run(ctx).await
}

// ---------------------------------------------------------------------------
// `login --oidc` / `login --bearer` / `logout` helpers
// ---------------------------------------------------------------------------

/// `cfait login --oidc <issuer> <client_id> [url] [--scope <scope>]`
///
/// Runs the RFC 8628 device flow: the user completes sign-in on any device
/// (browser, phone, ...) and the token bundle is stored in the OS keyring.
async fn login_oidc_cmd(ctx: Arc<dyn AppContext>, rest: &[&str]) -> Result<()> {
    use cfait::client::oidc;

    let mut issuer: Option<&str> = None;
    let mut client_id: Option<&str> = None;
    let mut url: Option<&str> = None;
    let mut scope: Option<&str> = None;
    let mut i = rest
        .iter()
        .position(|a| *a == "--oidc")
        .map(|p| p + 1)
        .unwrap_or(1);
    while i < rest.len() {
        if rest[i] == "--scope" {
            if i + 1 < rest.len() {
                scope = Some(rest[i + 1]);
                i += 2;
            } else {
                eprintln!("Error: Missing value for --scope");
                std::process::exit(1);
            }
        } else {
            match (issuer, client_id, url) {
                (None, _, _) => issuer = Some(rest[i]),
                (_, None, _) => client_id = Some(rest[i]),
                (_, _, None) => url = Some(rest[i]),
                (_, _, Some(_)) => {
                    eprintln!(
                        "Usage: cfait login --oidc <issuer> <client_id> [url] [--scope <scope>]"
                    );
                    std::process::exit(1);
                }
            }
            i += 1;
        }
    }
    let (Some(issuer), Some(client_id)) = (issuer, client_id) else {
        eprintln!("Usage: cfait login --oidc <issuer> <client_id> [url] [--scope <scope>]");
        std::process::exit(1);
    };

    println!("{}", rust_i18n::t!("oidc_contacting_provider"));
    let transport = oidc::HyperTransport::new()?;
    let client = oidc::OidcClient::new(transport);
    let (meta, authz) = oidc::start_device_login(&client, issuer, client_id, None, scope).await?;

    let display_url = authz
        .verification_uri_complete
        .clone()
        .unwrap_or_else(|| authz.verification_uri.clone());
    println!(
        "{}",
        rust_i18n::t!("oidc_user_code", code = authz.user_code)
    );
    println!("{}", rust_i18n::t!("oidc_visit_url", url = display_url));
    if let Err(e) = oidc::open_url(&display_url) {
        log::debug!("could not open a browser automatically: {e}");
    }
    println!("{}", rust_i18n::t!("oidc_waiting_auth"));
    let bundle = oidc::finish_device_login(&client, &meta, client_id, None, &authz).await?;

    let mut config = cfait::config::Config::load(ctx.as_ref()).unwrap_or_default();
    let old_config = config.clone();
    config.auth_mode = cfait::config::AuthMode::Oidc;
    config.oidc_issuer = issuer.to_string();
    config.oidc_client_id = client_id.to_string();
    if let Some(u) = url {
        config.url = u.to_string();
    }
    config.update_sync_timestamp_if_changed(&old_config);
    config.save(ctx.as_ref())?;
    oidc::save_bundle(&config.oidc_keyring_key(), &bundle)?;

    println!("{}", rust_i18n::t!("oidc_login_success", issuer = issuer));

    // Best-effort: verify the new credentials actually reach the CalDAV server.
    match tokio::time::timeout(std::time::Duration::from_secs(15), async {
        let c = cfait::client::RustyClient::from_config(ctx.clone(), &config, Some("CLI"))?;
        c.get_calendars().await
    })
    .await
    {
        Ok(Ok(_)) => println!("{}", rust_i18n::t!("oidc_login_test_ok")),
        Ok(Err(e)) => {
            eprintln!(
                "{}",
                rust_i18n::t!("oidc_login_test_failed", error = e.to_string())
            );
        }
        Err(_) => eprintln!(
            "{}",
            rust_i18n::t!("oidc_login_test_failed", error = "timeout".to_string())
        ),
    }
    Ok(())
}

/// `cfait login --bearer <url> [token]`
///
/// Stores a static bearer token, vaulted in the OS keyring like a password.
fn login_bearer_cmd(ctx: Arc<dyn AppContext>, rest: &[&str]) -> Result<()> {
    let mut url: Option<&str> = None;
    let mut token: Option<&str> = None;
    for arg in rest.iter().skip(
        rest.iter()
            .position(|a| *a == "--bearer")
            .map(|p| p + 1)
            .unwrap_or(1),
    ) {
        if url.is_none() {
            url = Some(*arg);
        } else if token.is_none() {
            token = Some(*arg);
        } else {
            eprintln!("Usage: cfait login --bearer <url> [token]");
            std::process::exit(1);
        }
    }
    let Some(url) = url else {
        eprintln!("Usage: cfait login --bearer <url> [token]");
        std::process::exit(1);
    };
    let token = match token {
        Some(t) => t.to_string(),
        None => rpassword::prompt_password(rust_i18n::t!("tui_bearer_token_prompt").to_string())?,
    };

    let mut config = cfait::config::Config::load(ctx.as_ref()).unwrap_or_default();
    let old_config = config.clone();
    config.auth_mode = cfait::config::AuthMode::Bearer;
    config.url = url.to_string();
    config.password = token;
    config.update_sync_timestamp_if_changed(&old_config);
    let persisted = config.save_with_credentials(ctx.as_ref())?;
    if config.password_command.is_some() {
        println!("{}", rust_i18n::t!("login_password_command"));
    } else if persisted {
        println!("{}", rust_i18n::t!("login_saved_keyring"));
    } else {
        let path = cfait::config::Config::get_path_string(ctx.as_ref()).unwrap_or_default();
        println!(
            "{}",
            rust_i18n::t!("password_kept_in_file_note", path = path)
        );
    }
    Ok(())
}
