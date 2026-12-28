// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/cli.rs
//! Shared command-line interface logic, like printing help.

/// Full version string: semver plus the short git commit hash, matching the
/// about dialog format. Falls back to the semver alone when the build has no
/// git metadata (e.g. a source tarball).
pub fn version_string() -> String {
    let hash = env!("GIT_COMMIT_HASH");
    if hash.is_empty() {
        env!("CARGO_PKG_VERSION").to_string()
    } else {
        format!("{} ({})", env!("CARGO_PKG_VERSION"), hash)
    }
}

/// Label for a relation section in `cfait view`. The shared locale keys wrap
/// some labels in decorative square brackets meant for the TUI's markdown
/// headings; plain-text terminal output drops them.
fn plain_label(key: &str) -> String {
    rust_i18n::t!(key).replace(['[', ']'], "")
}

/// Lines describing the tasks linked to `task`, for `cfait view`: its parent,
/// the tasks it is blocked by, the ones it blocks, and relations in both
/// directions. Each linked task is shown as `[x] <uid>  <summary>`, so its uid
/// can be passed to another command. Returns no lines for an unlinked task.
pub fn relation_lines(store: &crate::store::TaskStore, task: &crate::model::Task) -> Vec<String> {
    let resolve = |uids: &[String]| -> Vec<(String, String)> {
        uids.iter()
            .map(|uid| {
                let summary = store
                    .get_summary(uid)
                    .unwrap_or_else(|| rust_i18n::t!("unknown_task").to_string());
                (uid.clone(), summary)
            })
            .collect()
    };
    let parent: Vec<String> = task.parent_uid.iter().cloned().collect();
    let sections: [(_, Vec<(String, String)>); 5] = [
        (plain_label("parent"), resolve(&parent)),
        (plain_label("blocked_by"), resolve(&task.dependencies)),
        (
            plain_label("blocking_label"),
            store.get_tasks_blocking(&task.uid),
        ),
        (plain_label("related_to_label"), resolve(&task.related_to)),
        (
            plain_label("related_from_label"),
            store.get_tasks_related_to(&task.uid),
        ),
    ];

    let mut lines = Vec::new();
    for (label, linked) in sections {
        if linked.is_empty() {
            continue;
        }
        lines.push(label);
        for (uid, summary) in linked {
            let done = store.is_task_done(&uid).unwrap_or(false);
            lines.push(format!(
                "  [{}] {}  {}",
                if done { 'x' } else { ' ' },
                uid,
                summary
            ));
        }
    }
    lines
}

pub fn print_help(binary_name: &str) {
    let is_gui = binary_name.contains("gui");

    // Localized title (uses locales/en.json key `cli_title`)
    println!(
        "{}",
        rust_i18n::t!(
            "cli_title",
            version = env!("CARGO_PKG_VERSION"),
            mode = if is_gui { "GUI" } else { "TUI" }
        )
    );
    println!();

    println!("USAGE:");
    if is_gui {
        println!(
            "    {} [--root <path>] [--force-ssd] [--force-csd] [{}]",
            binary_name,
            rust_i18n::t!("cli_file_path_placeholder")
        );
    } else {
        println!("    {} [--root <path>]", binary_name);
        println!("    {} export [--collection <id>]", binary_name);
        println!(
            "    {} import <{}> [--collection <id>]",
            binary_name,
            rust_i18n::t!("cli_file_placeholder")
        );
        println!("    {} --help", binary_name);
        println!("    {} --version", binary_name);
    }
    println!();

    // Helper to align commands and descriptions uniformly without tabs.
    // Multi-line descriptions wrap under the description column.
    let print_cmd = |cmd: &str, desc: String| {
        let mut lines = desc.split('\n');
        // Pads the command column to exactly 43 characters
        if let Some(first) = lines.next() {
            println!("    {cmd:43} {first}");
        }
        for line in lines {
            println!("    {:43} {}", "", line);
        }
    };

    println!("{}", rust_i18n::t!("cli_options_heading"));
    if is_gui {
        print_cmd(
            "--force-ssd",
            rust_i18n::t!("cli_desc_force_ssd").to_string(),
        );
        print_cmd(
            "--force-csd",
            rust_i18n::t!("cli_desc_force_csd").to_string(),
        );
    } else {
        print_cmd(
            "-r, --root <path>",
            rust_i18n::t!("cli_desc_root").to_string(),
        );
        print_cmd(
            "-n, --no-wait",
            rust_i18n::t!("cli_desc_no_wait").to_string(),
        );
        print_cmd("-w, --wait", rust_i18n::t!("cli_desc_wait").to_string());
    }
    print_cmd("-h, --help", rust_i18n::t!("cli_desc_help").to_string());
    print_cmd(
        "-V, --version",
        rust_i18n::t!("cli_desc_version").to_string(),
    );

    println!();

    if !is_gui {
        println!("{}", rust_i18n::t!("cli_sync_commands_heading"));
        print_cmd(
            &format!("{binary_name} sync"),
            rust_i18n::t!("cli_desc_sync").to_string(),
        );

        print_cmd(
            &format!("{binary_name} daemon"),
            rust_i18n::t!("cli_desc_daemon").to_string(),
        );
        println!();

        println!("{}", rust_i18n::t!("cli_import_command"));
        print_cmd(
            &format!(
                "{binary_name} import <{}>",
                rust_i18n::t!("cli_file_placeholder")
            ),
            rust_i18n::t!("cli_desc_import_default").to_string(),
        );
        print_cmd(
            &format!(
                "{binary_name} import <{}> --collection <id>",
                rust_i18n::t!("cli_file_placeholder")
            ),
            rust_i18n::t!("cli_desc_import_specific").to_string(),
        );
        println!();

        println!("{}", rust_i18n::t!("cli_export_command"));
        print_cmd(
            &format!("{binary_name} export"),
            rust_i18n::t!("cli_desc_export_default").to_string(),
        );
        print_cmd(
            &format!("{binary_name} export --collection <id>"),
            rust_i18n::t!("cli_desc_export_specific").to_string(),
        );
        print_cmd(
            &format!("{binary_name} export > backup.ics"),
            rust_i18n::t!("cli_desc_export_file").to_string(),
        );
        print_cmd(
            &format!("{binary_name} export | grep 'SUMMARY'"),
            rust_i18n::t!("cli_desc_export_filter").to_string(),
        );
        println!();

        // Non-interactive task action commands
        println!("{}", rust_i18n::t!("cli_action_commands_heading"));
        print_cmd(
            &format!(
                "{} add <{}> [--edit] [-c <id>] [--desc <txt>] [-p <uid>]",
                binary_name,
                rust_i18n::t!("cli_task_placeholder")
            ),
            rust_i18n::t!("cli_desc_add").to_string(),
        );
        print_cmd(
            &format!("{} edit <uid> [--tree]", binary_name),
            rust_i18n::t!("cli_desc_edit").to_string(),
        );
        print_cmd(
            &format!(
                "{} replace <uid> [<task...>] [--clear-*] [--file <path>] [--tree]",
                binary_name
            ),
            rust_i18n::t!("cli_desc_replace").to_string(),
        );
        print_cmd(
            &format!(
                "{} append <uid> <{}> [--desc <txt>]",
                binary_name,
                rust_i18n::t!("cli_task_placeholder")
            ),
            rust_i18n::t!("cli_desc_append").to_string(),
        );
        print_cmd(
            &format!(
                "{} list [<query>] [--all] [--json] [--fields <a,b,c>] [-c <id>] [-p <uid>]",
                binary_name
            ),
            rust_i18n::t!("cli_desc_list").to_string(),
        );
        print_cmd(
            &format!(
                "{} search <{}> [--all] [--json] [--fields <a,b,c>] [-c <id>] [-p <uid>]",
                binary_name,
                rust_i18n::t!("cli_query_placeholder")
            ),
            rust_i18n::t!("cli_desc_search").to_string(),
        );
        print_cmd(
            &format!("{} view <uid> [--json]", binary_name),
            rust_i18n::t!("cli_desc_view").to_string(),
        );
        print_cmd(
            &format!("{} start <uid>", binary_name),
            rust_i18n::t!("cli_desc_start").to_string(),
        );
        print_cmd(
            &format!("{} pause <uid>", binary_name),
            rust_i18n::t!("cli_desc_pause").to_string(),
        );
        print_cmd(
            &format!("{} toggle <uid>", binary_name),
            rust_i18n::t!("cli_desc_toggle").to_string(),
        );
        print_cmd(
            &format!("{} done <uid>", binary_name),
            rust_i18n::t!("cli_desc_done").to_string(),
        );
        print_cmd(
            &format!("{} move <uid> <collection> [--tree]", binary_name),
            rust_i18n::t!("cli_desc_move").to_string(),
        );
        print_cmd(
            &format!("{} delete <uid>", binary_name),
            rust_i18n::t!("cli_desc_delete").to_string(),
        );
        print_cmd(
            &format!("{} restore <uid>", binary_name),
            rust_i18n::t!("cli_desc_restore").to_string(),
        );
        print_cmd(
            &format!("{} tree <uid> [--plain]", binary_name),
            rust_i18n::t!("cli_desc_tree").to_string(),
        );
        print_cmd(
            &format!("{} collection list [--json]", binary_name),
            rust_i18n::t!("cli_desc_collection_list").to_string(),
        );
        print_cmd(
            &format!("{} collection create <name> [--color #hex]", binary_name),
            rust_i18n::t!("cli_desc_collection_create").to_string(),
        );
        print_cmd(
            &format!(
                "{} collection edit <href> --name <name> [--color #hex]",
                binary_name
            ),
            rust_i18n::t!("cli_desc_collection_edit").to_string(),
        );
        print_cmd(
            &format!("{} collection default [name-or-href]", binary_name),
            rust_i18n::t!("cli_desc_collection_default").to_string(),
        );
        print_cmd(
            &format!("{} login <url> <username>", binary_name),
            rust_i18n::t!("cli_desc_login").to_string(),
        );
        print_cmd(
            &format!("{} login --oidc <issuer> <client_id> [url]", binary_name),
            rust_i18n::t!("cli_desc_login_oidc").to_string(),
        );
        print_cmd(
            &format!("{} login --bearer <url> [token]", binary_name),
            rust_i18n::t!("cli_desc_login_bearer").to_string(),
        );
        print_cmd(
            &format!("{} logout", binary_name),
            rust_i18n::t!("cli_desc_logout").to_string(),
        );
        println!();
    }

    if is_gui {
        println!("{}", rust_i18n::t!("cli_gui_note"));
    } else {
        println!("{}", rust_i18n::t!("cli_keybindings_heading"));
        println!("    {}", rust_i18n::t!("cli_press_question"));
        println!();
        println!("{}", rust_i18n::t!("cli_smart_input_heading"));

        // Only print the first section (Quick start) for the CLI
        if let Some(sec) = crate::help::get_syntax_help().first() {
            for item in &sec.items {
                let padded = format!("{:width$}", item.keys, width = 18);
                println!("    {} {}", padded, item.desc);
            }
        }
        println!();
        println!("    {}", rust_i18n::t!("help_advanced_prompt"));
        println!();
        println!("{}", rust_i18n::t!("cli_examples_heading"));
        println!("    Buy cookies !1 @2025-01-16 #shopping rem:2025-01-16 8am");
        println!("    Work on report done:25% ~4h #work");
        println!("    Exercise @daily ~30m-1h #health rem:in 1h");
        println!("    Review code ^@2026-06-06 15:00-18:30 #work");
        println!(
            "    Meeting @tomorrow 2pm ~1h +cal {}",
            rust_i18n::t!("cli_example_force_cal")
        );
        println!("    Plant tree #gardening:trees !3 ~2h @@home:garden +pin");
        println!("    #tree_planting:=#gardening,@@home");
        println!(
            "    @@aldi:=#groceries,@@shops {}",
            rust_i18n::t!("cli_example_loc_alias")
        );
        println!("    Pantry is:note {}", rust_i18n::t!("cli_ex_note"));
        println!(
            "    Garden path ideas is:page {}",
            rust_i18n::t!("cli_ex_page")
        );
        println!("    Reading list is:flat {}", rust_i18n::t!("cli_ex_flat"));
        println!(
            "    2026-10-17 is:journal start:2026-10-17 {}",
            rust_i18n::t!("cli_ex_entry")
        );
    }

    println!();
    println!("MORE INFO:");
    println!(
        "    {:<15} https://git.disroot.org/trougnouf/cfait",
        rust_i18n::t!("cli_repo_label")
    );
    println!("    {:<15} GPL-3.0", rust_i18n::t!("cli_license_label"));
    println!(
        "    {:<15} Benoit Brummer (Trougnouf)",
        rust_i18n::t!("cli_author_label")
    );
}
