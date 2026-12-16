# Changelog

## [1.2.3] - 2026-12-16

### 🐛 Bug Fixes

- *(recurrence)* Don't project a start-only recurring task's start forward (https://github.com/trougnouf/cfait/issues/133)
- *(sort)* Keep pinned rank 0 when propagating child ranks to a note (reported by wunter8)
## [1.2.2] - 2026-12-16

### 🚀 Features

- *(search)* Add col: filter to match tasks by collection name or href
- *(tui)* Make the journal calendar its own focusable pane
- *(journal)* Archive pages under completed tasks and via is:archived
- *(journal)* Promote sub-pages from the journal tab in all clients
- *(snooze)* Accept clock times like 16:20 or 4:20pm in the snooze bar of all clients
- *(config)* Keep config password when keyring unreachable, add password_command
- *(gui)* Indent and outdent the whole selection with tab in the list editors
- Support wiki links as literal task titles via the \[[...]] escape
- Manual task sorting with is:manual and Alt+Up/Down sibling moves ( https://github.com/trougnouf/cfait/issues/49 )
- Dim future-start task rows behind dim_future_tasks setting ( https://git.disroot.org/trougnouf/cfait/issues/21 )
- *(sync)* Pick the settings carrier component from the collection's supported set (https://github.com/trougnouf/cfait/issues/122)
- *(recurrence)* Show past-due recurring tasks at their next occurrence
- *(recurrence)* Show past-due recurring tasks at their next occurrence
- *(model)* Autocomplete is: in the task input (suggested by abrifq)
- *(auth)* OIDC/OAuth2 login support (issue #118)
- *(cli)* Cfait import --with-timestamps, show created/modified (requested by wunter8)
- *(search)* Has:* presence filters and search-bar autocomplete
- *(tui)* Show the reminder popup's keys in a 'Reminder Actions' footer
- *(recurrence)* Add "End recurrence" action that stops a series at UNTIL=today and marks the master done
- *(reminders)* Location reminders (rem:@@loc[:leave][:Nm]) via system geofences, foreground-only on Play builds
- *(gui,android)* Visual feedback when copying the app version ( https://git.disroot.org/trougnouf/cfait/issues/30 )
- *(reminders)* Resolve location coordinates from alias geo: values and rem:geo:lat,lon ( https://git.disroot.org/trougnouf/cfait/issues/26 )
- *(reminders)* Autocomplete rem:@@place modifiers and add Android picker sheet
- *(android)* Move location reminder settings to advanced, note Play background limits, and prompt for location permission when a rem:@@ reminder is added
- *(android)* Add today's note home-screen widget with collection switcher and always-on collections
- *(android)* Rework today's note widget setup UI and header collection buttons
- *(android)* Today's note widget: per-collection header buttons, app ordering, real collection colors
- *(android)* Today's note widget opens without creating an empty note and refreshes after journal edits
- *(android)* Show persisted sync errors in-app (long-press sync icon) and mirror worker failures into cfait.log
- *(tui)* Render the Catppuccin themes with the official palette
- *(release)* Auto-bump the Homebrew formula tag in prepare_release.py
- *(search)* Accent-insensitive matching

### 🐛 Bug Fixes

- *(gui)* Draw caret at the styled position after pasting stylized text (https://git.disroot.org/trougnouf/cfait/issues/24)
- *(tui)* Size the journal sidebar to fit the full month calendar (https://github.com/trougnouf/cfait/issues/109)
- *(gui)* Track and restore the maximized state so a maximized window re-opens maximized (https://git.disroot.org/trougnouf/cfait/issues/20)
- *(tui)* Make the alarm popup dismissable and show its key hints (https://codeberg.org/trougnouf/cfait/issues/103)
- *(parser)* Reset page state on re-parse so deleting is:page unpages the task
- *(tui,gui)* Don't show flat document previews as task list sub-items
- *(mobile)* Don't show flat document previews as task list sub-items
- *(cli)* Route import to the default calendar when no collection is given (https://github.com/trougnouf/cfait/issues/112)
- *(alarms)* Stop snoozing from stacking reminders and conflict-copying tasks
- *(tui)* Scroll open modals, not the task list, with the mouse wheel ( https://github.com/trougnouf/cfait/issues/114 )
- *(extractor)* Stop shredding flat-doc prose that mentions is:* tokens or uid tags
- *(parser)* Resolve snooze dates against the injected now, not the wall clock
- *(tui)* Clip the edit input to the footer width so every character stays reachable on narrow terminals (https://github.com/trougnouf/cfait/issues/116)
- *(tui)* Scroll the open reminder popup with the mouse wheel instead of the task list (https://github.com/trougnouf/cfait/issues/114)
- *(gui)* Drop EDIT from the journal icon pool, the collision hid the has-entry indicator
- *(sync)* Retry spurious 412s with If-Match: * instead of minting a conflict copy
- *(gui)* Leave the caret after an applied suggestion and close the banner on chip click
- *(store)* Bind [[wiki links]] to existing tasks instead of minting duplicates
- *(sync)* LWW on carrier 412s and isolate carrier failures from the queue (https://github.com/trougnouf/cfait/issues/123)
- *(alarms)* Dedupe same-moment alarms so doubled reminders fire once
- *(android)* Draw widget checkboxes as tinted shapes; ☑/☐ glyphs render as purple emoji on many devices
- *(search)* Match col: hrefs exactly and names by substring, so col:<account> no longer matches every remote collection
- *(alarms)* Suppress alarms only for settings-disabled calendars (https://github.com/trougnouf/cfait/issues/121)
- *(search)* Gate subtree expansion on search results when the query has a negation, so -#tag actually excludes children of a matched parent (https://github.com/trougnouf/cfait/issues/100)
- *(tui)* Preserve tags, locations, archive flag and date anchor on the journal E edit line (reported by wunter8)
- *(tui)* Journal tab e/E edit title and body like collections, and pages stop becoming notes when their smart string is re-parsed
- *(gui)* Reserve space for focus arrow on long tags and locations
- *(gui)* Refresh journal page list when a page title changes
- *(android)* Collapse the journal sidebar when creating a new wiki page (reported by wunter8)
- *(android)* Collapse the journal drawer on navigation and focus new page titles (reported by wunter8)
- *(tests)* Adapt recurring_upcoming to rebuild_from_tasks' disabled_calendars arg
- Emit DTSTART for recurring due-only tasks (RFC 5545) ( https://github.com/trougnouf/cfait/issues/124 )
- *(goals)* Hide a done task's goal from the Goals tab
- *(tui)* Don't leak a bare is:page token into the wiki page title (reported by wunter8)
- *(android)* Invalidate widget state on sync so task lists refresh (https://codeberg.org/trougnouf/cfait/issues/108)
- *(gui)* Skip config saves until the initial ConfigLoaded completes
- *(gui)* Reload journal editor from store when re-entering the journal tab
- *(gui)* Debounce journal page title saves and skip no-op updates
- *(store)* Apply dep:/rel: removals when syncing a tree from markdown
- *(gui)* End suggestion Tab cycle when the caret moves past the completed word (https://codeberg.org/trougnouf/cfait/issues/110)
- *(parser)* Keep backslashes that escape nothing and escape them on serialize (https://codeberg.org/trougnouf/cfait/issues/111)
- *(gui)* Don't run list commands on keys a focused text field didn't capture, e.g. AltGr+Space (https://codeberg.org/trougnouf/cfait/issues/112)
- *(alarms)* Invalidate ringing reminders whose occurrence was completed on another device
- *(recurrence)* Project a stale recurring task's start together with its due
- *(mobile)* Don't hold the store lock during alarm rebuild; make dense RRULE projection O(1)
- *(android)* Hide Trash collection on "show all" via toggleAllCalendars, matching the GUI/CLI
- *(gui)* Show "End recurrence" in the right-click (full) context menu
- *(gui)* Keep the context menu open during startup and refreshes
- *(android)* Skip stale Weblate locale keys when generating strings.xml
- *(client)* Resolve user principal via path walk-up and well-known fallback so Nextcloud's 405 on the web root no longer forces offline mode ( https://git.disroot.org/trougnouf/cfait/issues/35 )
- *(sort)* Rank pure notes/journal pages below actionable tasks but above done (archived below done, pinned keeps rank 0)
- *(tools)* Pass source path to uniffi 0.33 BindgenLoader::load_cis
- *(i18n)* Complete fr locale and fix mistranslations (yank -> retenir)
- *(android)* Make auto theme follow system dark mode on ROMs that don't propagate uiMode ( https://git.disroot.org/trougnouf/cfait/issues/27 )
- *(gui)* Auto-scroll the journal editor to keep the caret visible while typing
- *(tags)* Sort tag/location aggregates segment-wise so subtags stay under their own parent
- *(sort)* Acknowledged (dismissed) alarms no longer affect rank of future-start tasks
- *(gui)* Task menu now shows Show Details' action's shortcut
- *(tui)* Light-theme color correctness
- *(color)* Darken the light-theme priority ramp to meet WCAG AA
- *(gui)* Readable blocked task text and badge on light themes
- *(android)* Sync icon shows amber SYNC_OFF for queued changes and red SYNC_ALERT only on recorded sync errors (long-press for details); journal context rows no longer dispatch tag-collapse
- *(gui)* Let clicks pass through the confetti overlay (drop opaque wrapper that captured all mouse presses during the burst)
- *(gui)* Creating more child tasks with the lock now gets the correct initial text
- *(widget)* Chunk Glance containers to respect the 10-child limit ( https://git.disroot.org/trougnouf/cfait/issues/38 )

### 💼 Other

- *(tui)* Translate 'Reminder Actions' footer title (de/es/fr) and fix SPECS.md wording
- Add Homebrew formula and macOS installation instructions

### 🚜 Refactor

- *(model)* Journals are never notes — is:note is notes-only and pages need no note flag
- *(tui)* Introduce a semantic color palette
- *(tui)* Move the Catppuccin data into palette/catppuccin.rs
- Unify child-task prefill in Task::initial_child_input

### 📚 Documentation

- Align the CONTRIBUTING test command with CI (no --all-targets)
- Specify the shared snooze target grammar (clock time, duration, minutes, date)
- Clarify that only the TUI move self-heals is:manual in the manual-sort rule
- Drop short issue reference and clarify rank 7 wording in SPECS
- *(specs)* Document OIDC/OAuth2 login support (https://github.com/trougnouf/cfait/issues/118)
- *(specs)* Document the GUI auth settings; Android device flow is API-only for now
- *(specs)* Document the GUI authentication settings section
- Describe the TUI palette in SPECS and the config template

### 🧪 Testing

- Make daily recurrence test DST-transition robust
- Fix stale is: suggestion expectation and apply rustfmt
- *(gui)* Cover text-editor selection before the layout pass after a paste
- *(gui)* Adjust caret regression tests to the non-breaking iced backport

### ⚙️ Miscellaneous Tasks

- *(i18n)* Fix broken es tokens and document parser/search synonym limits
- *(locales)* Remove orphaned help_metadata_flat from de and es
- *(tui)* Grow the journal sidebar
- Add CLI to issue template ( https://github.com/trougnouf/cfait/issues/111 )
- Rename is:manual token to sort:manual ( https://github.com/trougnouf/cfait/issues/49 )
- Android bindings, clippy
- Update deps
- Update Rust an dependencies
- Clippy
- *(reminders)* Bundle location eval inputs into LocationEval to satisfy clippy
- Add commit-msg hook enforcing one-line commit messages
- Keep commit-msg hook local-only
- Regenerate Android bindings
- Point iced patch at the non-breaking caret-layout fix (20c20f412)
- Update Cargo.lock
- Gate camino, isolang and uniffi_meta behind the features that use them
- *(ci)* Switch disroot release upload from tea to gt (arch renamed the tea package to gitea-cli)
## [1.2.1] - 2026-10-18

### 🚀 Features

- *(cli)* Add --edit flag to create tasks from the external editor ( https://github.com/trougnouf/cfait/issues/93 )
- *(tui)* Left-click switches pane focus and selects the clicked row ( https://github.com/trougnouf/cfait/issues/105 )
- *(release)* Add aarch64 linux builds and aarch64 to the AUR package (https://github.com/trougnouf/cfait/issues/104)
- Add is:flat/is:doc keyword for flat-document task descriptions

### 🐛 Bug Fixes

- *(gui)* Adapt tag colors to the theme's light/dark variant so they stay readable on light themes ( https://git.disroot.org/trougnouf/cfait/issues/22 )
- *(tui)* Wrap markdown tables to the pane width so box-drawn borders stay aligned ( https://github.com/trougnouf/cfait/issues/103 )
- *(tui)* Show journal key hints in the bottom bar and re-anchor the wiki index selection so Enter works
- *(android)* Only style hash lines with a trailing space as markdown headers ( https://github.com/trougnouf/cfait/issues/103 )
- *(gui)* Strip child shadow lines from description previews (https://git.disroot.org/trougnouf/cfait/issues/23)
- Store prose-only descriptions on plain tasks; journal pages keep shadow lines (https://git.disroot.org/trougnouf/cfait/issues/23)
- *(tui)* Apply external editor text when creating a journal entry

### 📚 Documentation

- *(readme)* Remove GitLab mirror release links, uploads are not publicly downloadable
- Move the reference resolution note after the token table so it no longer breaks the table ( https://github.com/trougnouf/cfait/issues/103 )
- Explain item types (tasks, notes, pages, journal entries) in SPECS, ? help, and CLI

### 🧪 Testing

- *(gui)* Prove the markdown highlighter handles the syntax reference table ( https://github.com/trougnouf/cfait/issues/103 )

### ⚙️ Miscellaneous Tasks

- Update dependencies
- *(i18n)* Remove space in vi parser_is_page token so the parser can split arguments
- *(journal)* Show sub-pages as links in document editors, full tree in the tree editor
- *(i18n)* Remove stale help_metadata_note translations breaking android lint
## [1.2.0] - 2026-10-12

### 🚀 Features

- *(parser)* Accept compound durations like 2h20m and anchor dateless rem: to now (suggested by wunter8)
- *(sync)* Prefer a reachable local (LAN) address over the primary CalDAV URL
- *(trash)* Restore a deleted sub-tree to its place in the tree
- *(journal)* Group task-parented pages under dimmed context rows and add a header yank button
- *(journal)* Group context rows under common task ancestors, align rows and highlight yank state
- *(journal)* Merge context rows into an ancestor trie and unyank by pressing yank again

### 🐛 Bug Fixes

- *(sync)* Send strong entity-tags in If-Match so weak-etag servers stop conflict-copying every save ( https://codeberg.org/trougnouf/cfait/issues/102 )
- *(markdown)* Dim uid round-trip comments in raw editors instead of dropping or rendering them plain
- *(markdown)* Keep extracted tasks at their typed position via uid-tagged shadow lines
- *(gui)* Submit the journal title input instead of leaking Enter to the selected task
- *(gui)* Move the selection highlight to the right-clicked task so the highlighted row always reflects the context menu target
- *(store)* Resolve uid-prefix references before fuzzy summary matches
- *(journal)* Reuse the link yank icon and offer a child-of-yanked button in the header

### 🧪 Testing

- *(sync)* Expect the quoted strong entity-tag form in If-Match mocks ( https://codeberg.org/trougnouf/cfait/issues/102 )

### ⚙️ Miscellaneous Tasks

- Update dependencies
## [1.1.9] - 2026-10-09

### 🚀 Features

- *(view)* Show start date and recurrence in cfait view and task details ( https://github.com/trougnouf/cfait/issues/84 )
- *(extractor)* Serialize journals as is:page and scope subtask extraction by journal context
- Show today/tomorrow/yesterday relative dates in task lists ( https://git.disroot.org/trougnouf/cfait/issues/11 )
- *(cli)* Add cfait login command
- *(tui)* Add :settings/:config to edit config.toml in $EDITOR and reload
- Add :delete-all command with confirmation dialog ( https://github.com/trougnouf/cfait/issues/86 https://github.com/trougnouf/cfait/issues/6 )
- Watch data and cache dirs for cross-instance change detection
- *(adapter)* Honor TZID on DUE, DTSTART and EXDATE
- *(editors)* Word navigation and deletion in GUI/TUI text editors ( https://git.disroot.org/trougnouf/cfait/issues/12 )
- *(client)* Add a 120s backstop timeout for HTTP requests
- *(client)* Merge the 120s HTTP backstop timeout (chore/http-timeout)
- *(android)* Save task without leaving the detail screen
- *(tui)* Auto-complete smart-input tokens with a navigable suggestion popup
- *(cli)* Print version with --version and -V ( https://github.com/trougnouf/cfait/issues/90 )
- *(i18n)* Localize task intent descriptions shown in undo and redo
- *(cli)* Include the commit hash in --version output
- *(aliases)* Warn about useless alias values and enforce integrity in cli
- *(gui)* Hint at Nextcloud /remote.php/dav URL in onboarding and 404 errors
- *(gui)* Describe recurrence on hover of the repeat icon
- *(cli)* Add collection default subcommand to pick the active collection
- *(journal)* Hint that a VJOURNAL-capable collection can be created from cfait
- *(cli)* Add --plain flag to tree command for copy without UIDs
- *(cli)* Add --fields to list/search for scriptable field output ( https://github.com/trougnouf/cfait/issues/92 )
- Add copy-link action to tasks ( https://github.com/trougnouf/cfait/issues/77 )
- *(search)* Add is:recurrent filter for recurring and non-recurring tasks (suggested by montherlant)
- *(config)* Add date_format setting for explicit typed-date digit order ( https://github.com/trougnouf/cfait/issues/85 )
- *(hierarchy)* Add parent: token, resolve re-parent sync conflicts toward the newest move
- *(gui)* Cycle through autocomplete suggestions with repeated tab presses (suggested by Michael)
- *(gui)* Highlight the applied suggestion chip and let clicks join the tab cycle
- Celebrate completed tasks with confetti (GUI, Android) and a terminal bell (TUI), behind the per-device celebrate_completions setting (https://github.com/trougnouf/cfait/discussions/98)
- *(gui)* Randomize confetti launch style per burst, from a single party-popper point to spread along the bottom edge (https://github.com/trougnouf/cfait/discussions/98)
- *(android)* Randomize confetti launch style per burst and add air drag so some bursts stay in one screen region instead of always covering it (https://github.com/trougnouf/cfait/discussions/98)

### 🐛 Bug Fixes

- *(parser)* Fall back to rec: format for RRULEs the prettifier can't represent
- *(mobile)* Use setOnlyAlertOnce so already-fired alarms don't re-alert (reported by montherlant)
- *(journal)* Fall back to walk_or_create_wiki_path for missing links in gui, tui, and android
- *(editor)* Keep journal sub-pages out of the parent's markdown buffer
- *(gui)* Always yield at least one span per line to avoid iced layout cache panic
- *(store)* Snapshot referencing tasks so undoing a delete restores them ( https://github.com/trougnouf/cfait/issues/86 https://github.com/trougnouf/cfait/issues/6 )
- *(gui)* Fill delete-all dialog list width so the scrollbar sits at the right edge ( https://github.com/trougnouf/cfait/issues/86 https://github.com/trougnouf/cfait/issues/6 )
- *(android)* Stop journal tab from blanking the task list on return
- *(android)* Stop journal tab from blanking the task list on return
- *(store)* Undo of start-timer and delete no longer hard-deletes ancestors/children
- *(store)* Sidebar has_children false-negative when a sibling sorts between a key and its children
- *(tui)* Convert char-count cursor to byte offset before slicing input buffer
- *(gui)* Demote no-ops instead of panicking when the row above is a group header
- *(config)* Treat an empty config file as missing so the app re-onboards
- *(config)* Don't delete the keyring credential when the keyring is unreadable
- *(tui)* Restore the terminal on any exit path via a Drop guard
- *(tui)* Use the DST-safe date conversion in the date picker
- *(tui)* Skip auto-refresh when the interval is zero
- *(parser)* Capture the full RHS of the spaced alias form
- *(parser)* Convert two-token duration units and saturate on overflow
- *(parser)* Keep the DAILY interval when rewriting blocked weekdays
- *(adapter)* Tolerate malformed and lowercase ICS input
- *(adapter)* Treat property and parameter names as case-insensitive
- *(adapter)* Scope relations and alarms to the master component
- *(cli)* Exit non-zero when cfait sync leaves remote calendars unfetched
- *(tui)* Guard stale journal pointer and session timestamps
- Guard non-ASCII uid truncation and session timestamp prefill
- *(cli)* Propagate background sync failures and report partial imports
- Skip task creation for pure alias and goal definitions in tui and gui
- *(cli)* Surface argument and export errors that were silently ignored
- Make trash operations disk-based and report failures
- *(gui)* Report invalid snooze and session input instead of guessing
- *(gui)* Convert caret column to byte offset for description link lookup
- *(tui)* Guard rendering panics on short terminals and fix blocked-row width
- *(gui)* Sync journal editing uid and report empty wiki links and bad dates
- *(tui)* Give the help modal its own scroll offset and speed up goal panels
- *(gui)* Dedupe journal daily-note loading and keep sidebar mode valid when clearing filters
- *(tui)* Keep the calendar list when a network fetch fails
- *(gui)* Support undo and redo in the journal editor
- *(parser)* Do not panic on multibyte month tokens
- *(extractor)* Start a new numbered block when the list number decreases
- *(adapter)* Parse alarms from the unfolded ICS so folded lines survive
- *(storage)* Match import component markers at line starts only
- *(merge)* Respect deletions of unmapped properties in 3-way merge
- *(gui)* Keep the minute timer tick running when a running task is hidden by filters
- *(gui)* Never make a disabled calendar the active one after a load
- *(gui)* Ctrl+Delete in journal mode now deletes the visible page, not a stale main-list selection
- *(cli)* Make done idempotent, honor list query, apply add aliases retroactively, drop complete, wrap help
- *(android)* Run blocking FFI syncs and edits off the main thread
- *(android)* Fire overdue alarms instead of dropping them
- *(android)* Stop recreating the activity on notification and widget taps
- *(android)* Guard widget config FFI calls and color palette indices
- *(android)* Report unknown calendar sync mode as failure
- *(android)* Give feedback when background operations fail
- *(android)* Localize user-facing errors and labels
- *(i18n)* Use automatic plural selection for count messages
- *(tui)* Repair keyboard nav, post-migration refresh, and alarm prune
- *(android)* Await cache load in background workers and centralize intent extras
- *(android)* Await cache load in widget callbacks and offload calendar reads
- *(android)* Restart live session timer when logged time changes
- *(android)* Preserve unsaved edits when changing sessions or links
- *(recurrence)* Increment sequence on advance instead of resetting to 1
- *(android)* Keep the Done notification action from un-completing an already done task
- *(sync)* Retry task move with overwrite when the destination already exists
- *(android)* Count running not paused tasks in the widget active badge
- *(android)* Show the collection picker in search mode of the entry widget config
- *(ics)* Stop double-unescaping text properties in the vtodo parse path
- *(client)* Match companion events by exact uid so cleanup can't delete other tasks' events
- *(client)* Degrade to cached tasks instead of erroring when the cache file is unreadable
- *(store)* Complete the root before descendants so recurring resets can't undo tree completion
- *(store)* Skip history snapshots when resetting descendants on recurring completion
- *(mobile)* Keep description-extracted subtasks in the parent's target collection
- *(tui)* Never drop persist batches when the action channel is full
- Honour col: on description-extracted tasks across tui, gui, and mobile
- *(android)* Mask sign bit of hash-based icon colors to avoid negative indices
- *(android)* Render the advanced-settings error status that was written but never shown
- *(alarm)* Anchor relative reminders on all-day and fuzzy dates so they actually fire
- *(journal)* Treat same-calendar moves as no-ops so tasks don't vanish on replay
- *(tui)* Keep recovery calendar hidden when showing all calendars
- *(android)* Migrate text fields to state-based TextFieldState so cursor handle can scroll beyond visible text ( https://git.disroot.org/trougnouf/cfait/issues/13 )
- *(matcher)* Route prefix stripping through byte-safe extract_prefix
- *(sync)* Keep all unsynced cached tasks when matching server hrefs
- *(logging)* Fall back to terminal logging when the log file cannot be created
- *(android)* Keep post-action navigation on the main thread and avoid duplicate home entries
- *(android)* Fix stale home screen refreshes and auto-scroll, and move per-keystroke FFI off the main thread
- *(android)* Guard stale suggestion taps, coalesce background syncs, and move screen FFI off the main thread
- *(gui)* Log persist failures, surface event deletion failures, and fix migration loading state
- *(parser)* Cap brace expansion depth to prevent stack overflow on nested input
- *(tui)* Bump edit generation when wiki links create pages from the relationship browser
- *(tui)* Fill the whole main pane in journal mode instead of leaving a blank details strip
- *(ics)* Escape semicolons, commas, and newlines in serialized categories, summaries, and alarm descriptions
- *(tree)* Resolve a numbered dependency to the last parallel sibling, not all members sharing its number
- *(deps)* Stop dropping explicit dep: tokens when creating description subtasks
- *(i18n)* Translate the completed-group toggle labels in the gui and tui
- *(gui)* Render indented list bullets in inline descriptions like the expanded view
- *(gui)* Route settings success messages through the green info banner
- *(i18n)* Translate the sidebar goal and journal tooltips and help examples in gui and tui
- *(android)* Resave journal edits that land while a save is in flight
- *(recycle)* Start next occurrence with fresh time tracking
- *(store)* Clamp alias priority consistently in retroactive sync
- *(sync)* Keep pause percent when saving the tree editor
- *(parser)* Treat word-attached quotes as literals so an inch mark no longer pairs with a later quote
- *(gui)* Stop background worker debounce starvation and self-heal failed syncs
- *(gui)* Keep Settings/Help open when a background sync completes
- *(alarms)* Show auto-reminders in-app and stop re-firing after restart
- *(journal)* Keep sub-pages out of the main task list
- *(help)* Only list the maximize-editor shortcut in the GUI help
- *(gui)* Localize the editor context banner strings
- *(gui)* Stop duplicating the time range in the session input placeholder
- *(gui)* Restore the missing spacing in the settings form
- Localize the journal date headers
- *(tui)* Actually move the task when Move is picked from the action menu
- *(tui)* Fall back to the daily entry when the journal page pointer is stale
- *(gui)* Hide the move action when the picker would have no targets
- *(gui)* Reject bare + wiki links instead of panicking in journal mode
- *(gui)* Don't open the move modal when no calendar is a valid target
- *(i18n)* Localize leftover hardcoded strings in header, delete-all and journal views
- *(store)* Allow unchecking completed tasks in the tree editor
- *(android)* Keep cross-collection parents visible when focusing a collection
- *(gui)* Keep daily layout for date-bound journal entries and dedupe repasted sub-pages
- *(gui)* Save remote collection color changes immediately
- *(sync)* Prune deleted tasks from the calendar caches once their Delete is pushed
- *(gui)* Keep editor cursor relative to line text on tab indent
- Scope dep:/rel:/parent: reference resolution to visible collections, surface ambiguous references as a GUI error banner, and offer short-UID autocomplete suggestions; also re-tag minted lines in the journal editor so typing doesn't accumulate duplicates
- *(sync)* Rescue any deterministic 4xx rejection, persist the queue head's failure reason in journal.json, and surface it in the GUI unsynced tooltip ( https://github.com/trougnouf/cfait/issues/96 )
- *(sync)* Rescue rejected 412 creations instead of assuming success, retry ghost updates as creations, and stop parking on deterministic conflict-fetch failures ( https://github.com/trougnouf/cfait/issues/96 )
- *(journal)* Merge duplicate same-calendar deletes so stalled producers cannot pile up the queue ( https://github.com/trougnouf/cfait/issues/96 )
- *(android)* Write journal entries to a VJOURNAL-capable collection instead of the active tab ( https://github.com/trougnouf/cfait/issues/96 )
- *(gui)* Keyboard-friendly context menu and layout-safe hotkeys
- *(gui)* Actually wire Tab into the suggestion cycle
- *(gui)* Dispatch applied suggestions to tasks::handle so Tab actually completes words
- *(sync)* Resolve 412s against our own previous edit chain by SEQUENCE instead of duplicating the task
- *(sync)* Record the server-agreed state per pushed task and etag-match it as the 412 merge base
- *(gui)* Debias confetti bursts with splitmix64 seeding and widen the randomized speed, drag, and spin ranges (https://github.com/trougnouf/cfait/discussions/98)
- *(android)* Show toasts on the main looper so background threads don't crash

### 💼 Other

- *(release)* Split build-windows from publish
- Store settings as collection properties with VEVENT fallback ( https://github.com/trougnouf/cfait/issues/91 )

Synchronize the Cfait settings payload as custom WebDAV properties
(CF:settings / CF:settings-rev in the http://trougnouf.com/ns/cfait/
namespace) on the default calendar collection, after probing for
arbitrary-property support with a temporary CF:probe property. On
servers that reject custom properties, fall back to a 1970 CANCELLED
VEVENT carrier that most calendar clients filter out by time range.
A deleted or changed target collection is healed by re-provisioning
the property on the new target and removing the stale properties from
the old one. Includes unit tests, ICS round-trip tests and mockito
integration tests, plus a fix for CATEGORIES parsing on VEVENTs.

### 🚜 Refactor

- *(tui)* Deduplicate GPX, journal-calendar, and external-editor logic
- *(android)* Dedupe journal date navigation into selectJournalDate
- *(client)* Remove dead calendar discovery fallbacks and url correction plumbing
- *(mobile)* Drop unused get_next_global_alarm_time FFI surface
- *(mobile)* Drop unused get_all_tags, get_all_locations, and yank_task FFI stubs
- *(tui)* Extract shared goal and journal page deletion helpers
- *(tui)* Drop unused Ok(None) variant from run_editor_cli
- *(gui)* Dedupe journal header and drop dead editor closures
- Name pending-refresh etag and dedupe gui task handlers
- *(gui)* Extract shared helpers for task row labels and description text
- *(gui)* Dedupe scroll-snap and cursor-offset logic in view update
- *(gui)* Dedupe settings form widgets and localize hardcoded labels
- *(gui)* Dedupe ics import and form resets in settings update
- *(gui)* Dedupe sidebar goal rows and clear-all button
- *(gui)* Tidy state helpers and default construction
- *(gui)* Dedupe local disk load and move it to the blocking pool
- *(gui)* Dedupe help section headers and card styles
- *(gui)* Dedupe modal, sidebar and journal view helpers in view/mod.rs
- *(gui)* Dedupe undo, focus, alarm and batch helpers in update/tasks.rs
- *(gui)* Dedupe relation rows and markdown helpers in task_row.rs
- *(gui)* Dedupe focus, search and navigation boilerplate in update handlers
- *(gui)* Dedupe settings form rows into numeric_row, pick_row and add_cancel_buttons
- *(gui)* Extract ringing-task validity and placeholder helpers in update dispatcher, dedupe highlighter formats
- *(gui)* Dedupe cmd shortcuts and navigation keys across captured and normal hotkey paths
- *(gui)* Extract with_timeout, offline_fallback and flush_and_load in async ops
- *(gui)* Normalize stale headers and remove dead icon constants
- *(gui)* Drop stale dev comments, hoist rusty-dark theme helper, serve --help before config load
- *(parser)* Remove unreachable done: datetime branch and add completion round-trip test
- *(tui)* Share calendar fetch helper and one controller in the network actor
- *(tui)* Dedupe journal target uid resolution into a state helper
- *(tui)* Extract yank, navigation and move-target logic into state helpers
- *(tui)* Build goal sidebar entries via a shared helper
- *(parser)* Dedupe recurrence time and start/due assignment in smart input
- *(recurrence)* Reuse to_date_naive and Ord for exdate handling
- *(adapter)* Dedupe ics insertion and related-to routing
- *(storage)* Name recovery calendar, centralize system-calendar checks, dedupe interval merging
- *(tui)* Share calendar-merge and cached-task-load helpers in the network actor
- *(client)* Share companion event directory derivation
- *(controller)* Dedup trash purging and drop dead config flag
- *(gui)* Remove eight dead message variants and the help_expanded_sections field
- *(merge)* Sort merged alarms by uid so merge output is deterministic
- *(gui)* Guard truncate_chars against small limits and drop a dead style mode
- *(core)* Dedupe hex color parsing and take &Path in the journal loader
- *(gui)* Drop the dead non-gui cfg branch in settings
- *(store)* Reuse the shared month-name helper in the journal tree
- *(tui)* Drop dead cursor-movement branches in normal mode

### 📚 Documentation

- *(cli)* Simplify non-interactive help, drop -n/-w and replace extras
- *(specs)* List :delete-all among the smart commands in SPECS.md ( https://github.com/trougnouf/cfait/issues/86 https://github.com/trougnouf/cfait/issues/6 )
- Localize the journal calendar weekday header in all three clients
- Specify incremental remote fetch
- Correct alarm firing grace period comment

### ⚡ Performance

- *(model)* Strip inline data: URI payloads from task descriptions
- *(client)* Per-calendar timeout and cache fallback in get_all_tasks
- *(store)* Batch relation-index rebuilds via insert_many
- *(store)* Cut filter() cost with search memo, plain short-circuit, O(N) ancestry maps
- *(store)* Compute goal progress and history in a single store scan
- *(gui)* Use the single-scan goal stats in the sidebar and detail panel
- *(tui)* Redraw only on state change or once per second instead of every tick
- *(android)* Avoid redundant FFI and notification work in widgets and refreshes
- *(android)* Move store FFI calls off the main thread
- *(android)* Hoist regex and formatter compilation out of hot paths
- *(android)* Memoize task row description spans and session placeholder example
- *(android)* Count ICS tasks without allocating split lists and off the main thread
- *(android)* Stop re-reading the keyring on every task refresh
- *(android)* Keep settings disk IO off the main thread
- *(android)* Keep advanced settings disk IO off the main thread
- *(android)* Keep home screen store calls off the main thread
- *(android)* Move remaining settings and task detail store calls off the main thread
- *(store)* Compute the local date once in filter instead of per task
- *(mobile)* Score goal progress and history in a single store scan
- *(mobile)* Only save config in dispatch when the expanded sidebar state changed
- *(tui)* Index journal entries by date once instead of re-scanning every task per calendar day
- *(tui)* Look up calendar colors via a per-frame map instead of a per-row scan
- *(sync)* Peek journal front read-only to skip a full fsync per action
- Skip descendant walks in get_aggregated_time_seconds for tasks without time data
- *(gui)* Load cached disk data on the blocking pool in the connect path
- *(mobile)* Precompute subtree time in one store pass and reuse filter's location counts
- *(mobile)* Read calendar colors directly in get_view_tasks to avoid a blocking store lock
- *(gui)* Collect journal month dates in one pass instead of scanning per day

### 🎨 Styling

- *(android)* Replace fully-qualified names with imports in ui screens
- *(android)* Replace fully-qualified names with imports in HomeScreen
- *(android)* Replace fully-qualified names with imports in Shared
- *(android)* Replace fully-qualified names with imports in MainActivity
- *(android)* Replace fully-qualified names with imports in CfaitApplication
- *(android)* Replace fully-qualified names with imports in TaskListWidget
- *(android)* Replace fully-qualified names with imports in workers
- *(android)* Replace fully-qualified names with imports in remaining files
- *(tui)* Localise the wiki-link fallback search message
- *(tui)* Replace stale refactor note above the modal popups with an accurate one

### 🧪 Testing

- *(adapter)* Add robustness tests for malformed input, TZID and case
- *(tui)* Cover suggestion refresh, navigation, apply and undo paths
- *(store)* Lock in auto-heal of recurring history snapshots mislinked as sub-tasks

### ⚙️ Miscellaneous Tasks

- *(mobile)* Add data dir migration to external storage ( https://github.com/trougnouf/cfait/issues/83 )
- *(mobile)* Replace data dir migration with config-only switch ( https://github.com/trougnouf/cfait/issues/83 )
- Remove unused string
- *(mobile)* Switch external storage to Android/media for file-manager visibility ( https://github.com/trougnouf/cfait/issues/83 )
- *(android)* Stop ghost-clear from skipping legitimately empty lists
- *(sync)* Make the cross-instance file watcher apply external changes and suppress its own writes
- *(watch)* Coalesce reloads during in-flight loads, surface failures
- *(sync)* Serialize journal syncs across processes with a bounded flock
- *(android)* Remove dead ACTION_CANCEL branch and unused OUTPUT_COUNT
- Regenerate Android bindings
- Update dependencies
- *(tui)* Dispatch :commands in task edit mode, matching create mode
- *(android)* Respect error color in tag alias status banner
- *(android)* Silence compiler warnings and migrate to PrimaryScrollableTabRow
- *(android)* Replace deprecated ClickableText with LinkAnnotation links
- Clarify action_bar_position wording
- Silence android build warnings in tui sync strategy and journal lock
- Silence remaining android target warnings in system stubs and locking tests
- *(model)* Only autocomplete [[wiki links]] while they are still open
- *(config)* Namespace keyring passwords by server host
- *(gui)* Journal editing, sync indicator, and search bar polish
- *(i18n)* Select plural subkeys explicitly since rust_i18n returns the key itself for plural parents
- *(android)* Pass fallback error to migration_failed toast, template needs a param
- *(android)* Let the description editor keep its newline key
- Update Rust toolchain to 1.99.0
- *(journal)* Make the is:note token the single source of truth for page note state
- *(cli)* Accept -c short flag for import collection target ( https://github.com/trougnouf/cfait/issues/97 )
- *(cli)* Accept -c short flag for export collection target
- *(i18n)* Restore the parent: parser token in the Spanish locale
- *(i18n)* Rm English-default and accent-duplicate parser tokens from the German locale
## [1.1.8] - 2026-09-15

### 🚀 Features

- *(android)* Custom label, more colors, collection color, rename widget
- Remote collection import/export with VJOURNAL support; move sidebar tab toggles to advanced settings
- *(widget)* Respect fold/unfold state in task list widget; switch off journal tab on task open
- *(gui)* Add tooltip and feedback to version copy button in about page ( https://github.com/trougnouf/cfait/issues/78 )
- *(android)* Fix entry widget custom color cycling, add collection filter and quick-add to list widget, sync after widget actions
- *(android)* Add list auto-indent to create-task description field (suggested by wunter8)
- Add author Benoit Brummer (Trougnouf) to about and CLI
- *(ci)* Mirror releases to GitLab as fallback when disroot is down ( https://codeberg.org/trougnouf/cfait/issues/101 )

### 🐛 Bug Fixes

- Restore nested VTODO comp-filter so sync works with SOGo
- Gate duration formatter on goal type in list badge
- *(android)* Fix widget config not applied and per-instance prefs overwriting
- *(android)* Make widget config changes actually trigger recomposition
- *(android)* Quick-add widget after journal and auto-switch tab from action bar
- *(android)* Guard widget receivers and fix search widget collection picker
- *(android)* Prevent widget layout bleed-over between TaskList and TaskEntry
- Move offline refresh I/O off the iced main thread and add edit-generation guard against async store wipes in GUI and TUI ( https://github.com/trougnouf/cfait/issues/78 )
- *(parser)* Preserve dependencies/relations across title edits and resolve dep: with colons in summary
- *(parser)* Fix tag alias resolution and retain trigger tags on expansion

### 📚 Documentation

- Clarify sorting settings explanations in GUI
- Document data_dir config setting in SPECS.md
- *(i18n)* Complete fr.json with missing keys
- Clarify alias documentation ( https://github.com/trougnouf/cfait/issues/81 / https://github.com/trougnouf/cfait/issues/82 )

### 🎨 Styling

- *(tui)* Replace hardcoded colors for light themes

### ⚙️ Miscellaneous Tasks

- *(android)* Re-enable widgets
- *(android)* Ensure config activity finishes even if widget update fails
- *(i18n)* Replace enfant with sous-tâche/sous-page in fr.json
- *(android)* Localize widget strings and fix text contrast on dark backgrounds
- *(android)* Fix widget opacity string crash and add force_sync shortcut to tooltip
## [1.1.7] - 2026-09-08

### 🚀 Features

- *(android)* Add quick settings tile for one-tap launch (requested by montherlant)
- *(android)* Add task-list home screen widget
- *(android)* Deep-link widget rows to the tapped task
- Aggregate subtree time in duration badge
- *(android)* Add checkbox toggles, tree indentation, and background customization to widget
- Sign release artifacts with GPG
- Add native Linux tarball to rolling release
- Add openSUSE RPM spec and OBS service file
- Allow config to specify data directory
- *(android)* Color checkboxes by calendar and fix widget refresh after toggle
- *(android)* Add task entry (quick-add) home-screen widget
- *(android)* Add journal and search modes to entry widget with per-instance settings

### 🐛 Bug Fixes

- *(android)* Update widgets after in-app mutations
- *(goals)* Dedup overlapping cascade sessions via interval subtraction
- *(goals)* Aggregate subtree time and dedup cascade sessions
- Add --passphrase '' to gpg signing in CI
- Count goals double-counted midnight-spanning sessions
- *(android)* Use Color instead of int for Glance color providers
- *(android)* Use Glance state to force widget refresh after checkbox toggle
- Use children_index for move tree checkbox visibility
- Delete task tree before cleaning up references

### 🚜 Refactor

- *(android)* Switch widget from snapshot file to live API

### 📚 Documentation

- Fix vertical bar inside Markdown table cell
- Fix vertical bar inside Markdown table cell ( https://codeberg.org/trougnouf/cfait/pulls/98 )

### ⚡ Performance

- *(sync)* Skip companion-event cleanup on delete when events disabled; compact journal once per sync

### 🧪 Testing

- *(sync)* Pin no-conflict-copy on failed move with pending update

### ⚙️ Miscellaneous Tasks

- *(android)* Fix widget config layout
- *(android)* Fix widget config crash and text color logic
- *(android)* Use Glance default loading layout for widget
- *(android)* Disable widgets for release
## [1.1.6] - 2026-09-06

### 🚀 Features

- VJOURNAL (TUI and GUI)
- *(journal)* Add worked on today section, clickable context banners, arrow navigation, and date highlights
- Improve VJOURNAL handling, markdown subtask extraction, and TUI journal mode
- Allow hiding any tab ( https://github.com/trougnouf/cfait/issues/68 )
- *(journal)* Implement move
- *(android)* VJOURNAL
- *(android)* VJOURNAL month grid, tab visibility settings
- Improve Android VJOURNAL UI
- Autocomplete [[
- *(android)* Move VJOURNALs
- *(android)* Minimize clutter in VJOURNAL daily editor
- *(journal)* Create sub-page action
- *(journal)* Create sub-page action (Android)
- *(tui)* Jkhl vim-like journal navigation (per wunter8)
- *(journal)* Make current opened page bold (and make GUI window draggable while in the journal tab)
- *(search)* Highlight matches
- Journal page tree collapse
- *(tui)* Ctrl+o to open link under the cursor
- Add transient description tags/locations parsing in VJOURNALs
- Privacy mode ( https://git.disroot.org/trougnouf/cfait/issues/6 )
- Include parents in the search terms
- *(gui)* Improve markdown formatter in editor
- Symmetric sorting for notes and journals
- *(android)* ShowInlineDescriptions (setting)
- *(android)* Add markdown highlighting for blockquotes, tables, and code fences
- *(gui)* Ctrl+click wiki links/URLs in the description editor
- *(tui)* Color task checkbox brackets with their collection color

### 🐛 Bug Fixes

- Ignore non-200 propstat elements in WebDAV response
- *(tui)* Enable journal scrolling, fix wiki page editing, refine activity logs
- *(gui)* Prevent focus loss when auto-completing in the journal
- Alias token duplication, wiki index navigation, filter clearing. Add journal page deletion. (Reported by wunter8)
- Show deleted pages in the trash
- Prioritize exact dependency match over partial matches
- Journal pages label, timeline month format, and C shortcut handling (reported by wunter8)
- *(gui)* Journal pages label, timeline month format, and C shortcut handling
- Prevent notes and journal pages from being completed by CompleteTree
- *(android)* Strikethrough setting, sort preset mapping, and search highlight visibility
- *(tui)* Prevent alarm popup from toggling task completion ( https://git.disroot.org/trougnouf/cfait/issues/4 )
- Add cycle detection to parent_uid traversals
- Add RUST_MIN_STACK=16777216 to Arch PKGBUILDs ( https://git.disroot.org/trougnouf/cfait/issues/7 )
- *(gui)* Do not intercept digits in text fields; add ctrl+1..5 tab shortucts as an alternative ( https://github.com/trougnouf/cfait/issues/71 )
- *(gui)* Match digit tab shortcuts on logical character for layout support
- *(gui)* Journal tab defaults to today's daily note on first open, restores state after
- *(gui)* Reserve right padding in journal page list so scrollbar doesn't overlap buttons
- Journal tab now obeys tags and locations filters
- Accept localized yes/no keys in TUI setup prompts
- *(android)* Use SAF picker for TLS client cert/key files
- Auto-correct URL to Nextcloud /remote.php/dav on connect failure ( https://github.com/trougnouf/cfait/issues/11 )
- Use a saturated default color for new collection color picker
- *(sync)* Avoid spurious conflict copies on transient fetch failures (#56)
- *(android)* Make wiki links tappable and fix cursor-context banner
- *(tui)* Add browse-relationships action and show shortcuts in action menu
- *(android)* Resolve task title color for ClickableText bold spans
- *(android)* Show open banner for resolved wiki links in editor
- Correct TUI action menu keyboard shortcuts
- *(android)* Remove empty gap above bottom action bar

### 🚜 Refactor

- *(journal)* Remove virtual note hacks, fix Markdown indentation, add journal title input, fix layouts
- *(autocomplete)* Start #tag autocomplete after first character (allows # header without loss of focus)
- *(autocomplete)* Ignore all hash prefixes (#/##/###/...)
- Improve tui journal navigation
- *(journal)* Hide journal entries from hidden collections
- *(extractor)* Restore # header level parsing for VTODO / non-VJOURNAL
- Decouple is:page from is:note, show VJOURNAL entries in task list iff they contain tasks, is:note or is:pinned
- Add VJOURNALs to search and is:page/is:journal search term
- VJOURNALs which are child of a task are visible in the tasks list
- Use DTSTART to differentiate between date and wiki-based journal pages (compatibility with jtx Board)
- Rm starting tasks from worked on tasks in journal, add is:canceled to search terms, rm #cfait-internal from autocomplete, fix Android col: handling
- Rm starting tasks from worked on tasks in journal, add is:canceled to search terms, rm #cfait-internal from autocomplete, fix Android col: handling
- *(store)* Show parent tasks which are not in a visible collection
- *(store)* Inherit best child props for search context items
- Improve VJOURNAL sub-page management for date-based journals, display collection color
- Improve VJOURNAL sub-page management for date-based journals, display collection color (Android)
- *(vjournal)* Add context-aware hierarchical wiki-links and refine VJOURNAL tree workflows
- *(DRY)* Centralize sidebar validation, task status updates, and tree colors
- Extract inline markdown parsing and consolidate config assignment logic
- Extract shared helpers for URL opening, tab visibility, date conversion, and task metadata
- *(DRY)* Consolidate codebase with abstractions for SortKey, syntax, intent dispatcher, headers, and date handling
- Unify text undo/redo logic, simplify DateType/Config/parser/alarm logic
- Consolidate Markdown highlighter, settings handlers, and task_row match blocks
- Unify undo/redo stacks
- *(android)* Deduplicate calendar/alarm/task-creation helpers in mobile.rs
- Extract walk_or_create_wiki_path into TaskStore

### 📚 Documentation

- Spec cursor-context open actions for gui and android
- Add example .desktop for launching the TUI with a dedicated panel icon
- Improve specs, readme, and built-in help coverage
- *(tui)* Show 1..5 keyboard shortcuts in the main interface
- *(i18n)* Rename calendars to collections
- Update TUI screenshot

### ⚡ Performance

- *(android)* Cache markdown parsing with remember to fix recomposition lag
- *(android)* Reduce JNI payload
- Optimize search with zero-allocation ASCII case-insensitive matching
- Replace string-keyed maps with index-based and &str-borrowde graphs in topo sort and filter pipeline
- Switch topo sorts to heap-based Kahn's,, slim resolve() to a sort-key tuple, single-pass lowercase categories
- Optimize store traversals, cache subtask checks, and prune dependencies
- Cut clones, fix O(n^2) has_children, dedup deps/rels in filter pipeline
- Avoid full Config clones, use children_index for subtask checks
- *(ci)* Add benchmarks

### 🎨 Styling

- Improve markdown preview (GUI, TUI)
- *(android)* Move "delete" left of "move" in journal editor
- *(tui)* Color journals based on collection
- *(android)* Improve journal header flexibility
- *(android)* AMOLED black theme ( https://git.disroot.org/trougnouf/cfait/issues/4 )
- *(gui)* Use primary accent color with more opacity for task selection visibility ( https://git.disroot.org/trougnouf/cfait/issues/4 )
- *(gui)* Dim formatting markdown characters in editor
- *(android)* Add option to change top bar position ( https://codeberg.org/trougnouf/cfait/issues/31 )
- *(android)* Add option to change top bar position ( https://codeberg.org/trougnouf/cfait/issues/31 )
- *(tui)* Drop horizontal rule separator in details metadata
- *(tui)* Separate tab name from 1..5 (bottom-right) when space is limited

### ⚙️ Miscellaneous Tasks

- *(vjournal)* Preserve parent relationships and metadata in ICS serialization and improve wiki-link page creation
- Update rust to 1.98 and dependencies
- Fix Android build
- Fix Flatpak (update to rust 1.98)
- Fix accidental task deletion in journal mode, restore wiki index visibility (reported by wunter8)
- Omit childless VJOURNALs from task lists and refine TUI tree and journal editing state management (per wunter8's reports)
- Decouple is:note from Wiki index, identify daily notes by YYYY-MM-DD format
- Journal 'a' opens editor for current date, avoid creating empty is:page (reported by wunter8)
- *(android)* Remove task input bar from journal tab
- *(gui)* Fix journal visibility
- Fix Android edit journal title lag, add delete journal button
- Unfold VJOURNAL properties, decouple journal collection selector, prevent date header wrap
- *(android)* Show collections which have a daily journal first
- *(android)* Fix journal collection header, auto-scale iso dates
- *(journal)* Improve markdown parsing
- Fix wiki index collapse button
- Fix Android deadlock
- Remove unused strings
- *(journal)* Make current opened day bold
- *(android)* Fix toggle expansion
- Fix TUI calendar navigation, editor sidebar focus, and restore timeline month with capitalization
- *(journal)* Add z-key hint, fix journal navigation, link support
- Fix android build
- Fix Android strikethroughCompleted
- Clippy
- Rm accidental backup file
- Fix fuzzy dates regression introduced in refactors
- *(ci)* Fix hostname
- *(parser)* Restore wiki-link and mailto: inline link parsing
- *(android)* Move ongoing task notifications toggle to main settings
- *(ci)* Better compress the benchmarks
- Update dependencies
- *(tui)* Reduce space between 1..5 and the tab's name
- Update rust dependency licenses
- Regenerate rust licenses in prepare_release
## [1.1.5] - 2026-08-18

### 🚀 Features

- *(model)* Rank overdue notes as completed to drop them to the bottom of the list
- *(parser)* Support duration ranges with a unit on the right-hand side only (e.g. ~1-3d)
- *(gui)* Introduce TabPressed message for editor auto-complete and focus cycling
- *(gui)* Implement Tab-triggered auto-complete and fix editor focus handling
- Allow multiple (|-separated) locations ( https://github.com/trougnouf/cfait/issues/62 )
- Sort related tasks (incl. recurrences) by newest first
- *(sorting)* Rename Started->Ongoing ( https://github.com/trougnouf/cfait/issues/54 ), add option to sort paused tasks higher (default-on), add option to sort by last-modified over alphabetical (default-off)
- Add sorting options for paused tasks ( https://github.com/trougnouf/cfait/issues/54 )

### 🐛 Bug Fixes

- *(mobile)* Sync session search state, resolve col: target, and expose parse_snooze_target
- *(android)* Advance cursor past inserted text upon suggestion selection
- *(android)* Use parseSnoozeTarget to handle custom snooze dates and trimmed input
- Fix calendar fallback to skip hidden/disabled/system collections ( https://codeberg.org/trougnouf/cfait/issues/97 )
- Missing dependency resolution in mobile and TUI task updates
- Auto-reveal hidden tasks when following links

### 💼 Other

- *(PKGBUILD)* Use pkgver and url variables in source

### 🚜 Refactor

- Sort by last modified over alphabetical by default
- Generate two separate 1-day events for long fuzzy dated tasks

### 🎨 Styling

- *(android)* Use translucent inverseSurface styling and rounded borders for undo snackbar

### ⚙️ Miscellaneous Tasks

- Fix README screenshots legend
- Update dependencies, switch libdav back to upstream
- Remove unused string
## [1.1.4] - 2026-08-06

### 🚀 Features

- *(android)* Add auto-indentation and cache VisualTransformation (perf)

### 🐛 Bug Fixes

- *(gui)* Indent to the correct level in markdown editor
- *(android)* Fix crash with international characters
## [1.1.3] - 2026-08-02

### 🚀 Features

- Skip #cfait-internal in auto-completion/suggestions
- *(autocomplete)* Add `col:`
- *(gui)* Add ctrl+M / button to maximize text editor (and fix # of lines estimation for text wrapping)
- *(gui)* Add SaveTaskKeepEditing button

### 🐛 Bug Fixes

- *(alarm)* Prevent dismissed implicit alarms from reappearing
- *(sync)* Apply updated ETags to prevent 412 conflicts and conflict copies

### ⚡ Performance

- Optimize tokenization from O(N) to O(L) by processing only current line
- *(android)* Cache line styles in MarkdownTransformation to fix scrolling lag

### ⚙️ Miscellaneous Tasks

- Update dependencies
- Fix mangled android regex
## [1.1.2] - 2026-08-01

### 🚀 Features

- Make cfait tree deterministic (git diff friendly)
- Implement undo/redo ( https://codeberg.org/trougnouf/cfait/issues/96 )
- Add context to undo/redo message, auto-dismiss banner, preserve focus
- Add empty-trash command, sort tags/locations by frequency, improve undo/redo UX
- Give warning and save degraded dependencies instead of showing an error when saving the description
- Add graceful dependency resolution with disambiguation prompts and search fallback
- *(gui)* Show autocomplete suggestions in single-line input bar
- Implement undo/redo for text
- Add ctrl+shift+z as an alternative to ctrl+y
- Add ctrl+shift+z as an alternative to ctrl+y
- *(android)* Use action description in undo snackbar

### 🐛 Bug Fixes

- Prevent focused task from bypassing search filter
- Add explicit RELTYPE=PARENT to parent RELATED-TO properties for CalDAV compatibility ( https://git.disroot.org/trougnouf/cfait/issues/1 )
- *(gui)* Auto-complete banner height and suggestion field targeting

### 🚜 Refactor

- Remove redundant "Depends On" and "Related To" labels from autocomplete suggestions

### 🎨 Styling

- *(android)* Make Snackbar transparent
- *(gui)* Improve the look of auto-complete

### ⚙️ Miscellaneous Tasks

- Fix Android build
- Attemps to remove ghost rolling release builds
- Another attempt to remove ghost rolling release builds
- Another attempt to remove ghost rolling release builds
- Another attempt to remove ghost rolling release builds
- *(android)* Fix build
- Update Cargo dependencies
- Handle ctrl+shift+z in GUI and remove duplicate TUI redo handler
## [1.1.1] - 2026-07-27

### 🐛 Bug Fixes

- Fix ancestry chain for structural notes ( https://codeberg.org/trougnouf/cfait/issues/94 )
- *(tui)* Make * key clear all filters consistently with GUI and help (reported by wunter8)
- *(store)* Preserve tree structure with combined is:ready and search filters ( https://codeberg.org/trougnouf/cfait/issues/94 )
- *(ci)* Move RUSTFLAGS to Build Rust JNI Libs step for reproducible Android builds on F-Droid
- *(ci)* Exclude rolling tag from test_roll.yml triggers to prevent duplicate workflow runs
- *(ci)* Mirror F-Droid directory structure to bypass CMake path leaks

### ⚙️ Miscellaneous Tasks

- Backfill releases (for F-Droid CI)
- Fix backfill-releases.yml
- Fix backfill-releases.yml
- *(ci)* Fix Android backfill releases
- Remove backfill-release.yml
- *(ci)* Add CFLAGS and CXXFLAGS path remapping for C dependencies
- *(ci)* CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 (reproducible F-Droid build)
- *(ci)* Fix failed Android build
- *(ci)* Switch Android release build to Debian (match F-Droid)
- *(ci)* Nuke .gcc_except_table and .eh_frame
## [1.1.0] - 2026-07-26

### 🚀 Features

- *(parser)* Implement localized syntax parsing via cached lexicon ( https://codeberg.org/trougnouf/cfait/issues/83 )
- *(parser)* Localized parser support for is:(some_status), translate built-in help, localize the syntax highlighter and filtering logic
- Add wiki-link support and inline description previews
- Add focus action (GUI+TUI)
- Add round-trip markdown editing with header support and syntax highlighting (GUI)
- Edit task tree
- Edit task tree (TUI)
- Col:/cal: prefixes, complete tree action, markdown table syntax
- Add [>]/[<] paused checkbox support for markdown task tree editor
- Tree extractor: support parallel tasks with same number in markdown lists
- *(core)* Implement fuzzy wiki-link dependency resolution and markdown round-tripping
- Add native markdown inline formatting (GUI, TUI)
- Add native markdown link and bare URL rendering support
- Hide markdown formatting marks in viewers (all clients), implement markdown formatting in Android
- *(android)* Implement task focus and pinning, and fix search collapse state
- *(cli)* Add --parent/-p flag to list and search commands for subtree focus
- *(cli)* Add tree command and support task resolution by title
- *(cli)* Append action
- *(android)* Add edit task tree action (within edit task dialog)
- Save and edit tree action from the edit dialog
- Consolidate subtask extraction into standard description editing
- Implement Kahn's algorithm for topological sorting of dependencies
- Implement custom collection reordering ( https://github.com/trougnouf/cfait/issues/48 )
- Implement path-based search filtering with dimmed ancestors
- *(gui)* Remember window size ( https://github.com/trougnouf/cfait/issues/47 )
- *(gui)* Double click title bar to toggle maximize ( https://github.com/trougnouf/cfait/issues/47 )
- Support TLS client certificate ( https://github.com/trougnouf/cfait/issues/51 )
- *(cli)* Add --clear-deps flag to the edit action
- `rel:` syntax
- *(markdown)* Show sub-task's collection when it differs from its parent
- Prevent writes to system collections (trash/recovery)
- *(android)* Add logcat dumps to crash handler and debug export, fix blocked_by/related_to mismatch
- Add structural notes (without checkboxes). Android: fix panic/logcat capture
- Inherit parent categories, location, and priority when creating subtasks ( https://codeberg.org/trougnouf/cfait/pulls/88 )
- Implement is:* syntax for flags
- *(android)* Markdown syntax highlighting
- Sort collections by size (default:on) option
- Ensure system collections are sorted below when sorting collections by size
- *(cli)* Refactor edit to use external editor, rename edit to replace
- Split whole month and year defined tasks' VEVENTs into two VEVENTs (first and last day)
- Support `@next <day of the month>` syntax ( https://codeberg.org/trougnouf/cfait/issues/86 )
- Include root task in task tree editor (single text field)
- Add resolve_selection_aliases to fix alias expansion in search (reported by wunter8)
- Promote moves one level up instead of systematically removing parent
- *(tools)* Analyze_radicale_logs.py for data usage
- Sync default_calendar and disabled_calendars globally, fix Android isolation behavior (reported by wunter8)
- *(markdown)* Skip trashed sub-tasks
- Move dates to end of smart string (Michael FR) and make date badges clickable)
- Support custom URI schemes and auto-prepend https:// for schemeless URLs ( https://github.com/trougnouf/cfait/issues/60 )
- Add smart syntax highlighting to markdown fields (Android) and support out-of-order numbered lists
- *(cli)* Add replace --file flag to replace tasks and/or trees from markdown files
- Allow comma-separated synonyms for search keywords ( @gallegonovato )
- *(i18n)* Make parser accent-agnostic, sanitize locale tokens, and add placeholder CI tests
- *(markdown)* Show human-friendly col: name
- Add move task tree toggle (and CLI move action)
- *(filter)* Hide note containers from is:ready view ( https://codeberg.org/trougnouf/cfait/issues/94 )
- *(sort)* Notes inherit most actionable child rank ( https://codeberg.org/trougnouf/cfait/issues/94 )
- *(gui)* Show linked tasks in the markdown editor
- *(android)* Show linked tasks in the markdown editor

### 🐛 Bug Fixes

- *(cli)* Intercept --help and -h flags globally (reported by wunter8)
- *(localization)* Complete SessionHighlighter date and goal interval unit lexicon support
- *(store)* Use exact token matching for search status filter
- *(android)* Prevent TopAppBar overflow for long translation strings ( https://codeberg.org/trougnouf/cfait/issues/85 )
- *(android)* Propagate and display authentification failure errors to UI
- Correct 403 error classification in sync
- Ensure there are no alarms for trashed tasks (TUI and Android)
- Unpaired quote lookahead, heading/list hierarchy, [/]/[>] paused/running status mapping
- Unambiguous deps with short UIDs, topological markdown sort, and move actions on collection change
- Markdown highlighting in checkbox lines
- Wiki link marker typo from "[[]" to "[["
- *(store)* Ignore trash and recovery collections in fuzzy-matching
- Re-quote CLI arguments with spaces for smart syntax parser
- *(store)* Fix search when focused on a task
- Resolve search duplication and orphaned results bug
- Consolidate search expansion and task extraction parent tracking
- *(store)* Only add ancestors to search results when focused
- Prevent silent drop of wiki links and empty prefix values in parser
- *(android)* Fix race condition by capturing state values before coroutine launches ( https://github.com/trougnouf/cfait/issues/46 )
- *(android)* Fix duplicate key crash and virtual task UID collision ( https://github.com/trougnouf/cfait/issues/46 )
- *(cli)* Don't auto-quote plain text args in shell_arg_to_smart_token
- *(cli)* Hide trash and recovery calendars in list --all (reported by winter8)
- *(parser)* Prevent location alias expansion from overwriting hierarchy (reported by wunter8)
- *(sync)* Preserve task ETags and HREFs during journal compaction ( https://github.com/trougnouf/cfait/issues/56 )
- *(gui)* Prevent auto-scroll when clicking on a task (makes it easier to double-click)
- *(gui)* Show all tooltips with (truncated) task names ( https://github.com/trougnouf/cfait/issues/57 )
- *(deps)* Validate dependencies and display errors globally across all clients
- Make expanded_done_groups transient
- *(store)* Move expand/collapse to bottom and bypass limits during search
- *(android)* Restore expand/collapse rows
- Prioritize active collections over system collections in duplicate UID resolution
- Prevent data loss in task creation from premature UI clearing and silenced disk errors
- Detach keyring blocking call to prevent background worker freeze
- Use dedicated Tokia runtime for keyring to prevent D-Bus disconnection ( https://codeberg.org/trougnouf/cfait/issues/89 )
- *(android)* Prevent ANR by moving disk I/O outside store locks and fixing lock order
- Resolve sync alert loop for settings task conflicts
- *(gui)* Prevent panic on multi-byte UTF-8 characters in markdown list markers
- Resolve infinite sync loop and 412 conflicts from ETag mismatches (reported by Geoffrey Frogeye)
- *(android)* Fix compilation issue
- *(help)* Increase layout widths, add missing fr translations, reorder parser arrays
- *(locales)* Spaces after commas, symbols first, correct placeholders
- *(gui)* Truncate long task names and reorder remove link buttons in details view
- Prevent unnecessary moves
- *(gui)* Increase move task modal height to show toggle and cancel button
- *(android)* Add null safety to move dialog remember blocks ( https://codeberg.org/trougnouf/cfait/issues/93 )
- *(gui)* Increase channel buffer sizes ( https://github.com/trougnouf/cfait/issues/58 )
- *(i18n)* Complete French help translation and reorder parser tokens
- *(android)* Wrap help screen items vertically and localize hardcoded UI strings
- *(i18n)* Remove spaces from parser tokens
- *(android)* Fix Kotlin regex syntax errors in Markdown highlighting
- *(i18n)* Remove spaces from parser tokens
- Add pre-installed python packages to ubuntu-builder Docker image and update remaining codeberg.org links to git.disroot.org, update GUI and Android screenshots

### 💼 Other

- O(N^2) markdown parsing performance with early termination and paragraph-by-paragraph rendering
- Update README.md

Added FreeBSD installation instructions

### 🚜 Refactor

- Cache localized search terms in ParserLexicon and simplify session examples
- *(markdown)* Resolve fuzzy wiki-links via dependency resolver and inherit collection on extraction
- Use only `col:` instead of `cal:` and `col:` (less ambiguous with `+cal`)
- Replace #permanent with is:permanent
- *(keyring)* Force secret portal in flatpak to prevent keyutils fallback ( https://codeberg.org/trougnouf/cfait/issues/89 )
- Unify task filtering for search, categories and locations (reported by wunter8)
- Show `col:collection_name` under any task whose parent's collection differs instead of comparing to the root's collection

### 📚 Documentation

- Update specs
- *(gui)* Add missing keyboard shortcuts to action strings
- *(cli)* Clarify edit / append
- Clarify `is:ready` ( https://github.com/trougnouf/cfait/issues/55 ), document `dep:`
- Display commit number along with version
- *(android)* Display commit number along with version
- *(specs)* Match listing to in-app order of icons
- *(specs)* Clarify Round-trip UIDs
- *(i18n)* French translation
- *(i18n)* Fix locales issues
- *(tui)* Add move toggle hint

### ⚡ Performance

- *(search)* Cache localized strings and lexicon lock
- Optimize SessionHighlighter lock usage
- Add fast-path optimizations for markdown parsing and dependency resolution
- Add persistent children_index to TaskStore to eliminate O(N²) descendant lookups
- Eliminate GUI bottlenecks - use widget::Id directly and remove responsive wrapper
- Memoize tree location counts and effective states to eliminate O(N*Depth) lookups in GUI filter loop
- Batch local storage operations by calendar href to eliminate save freeze
- Cache TLS RootCertStore and debounce Refresh messages ( https://github.com/trougnouf/cfait/issues/58 )
- Collapse N+1 calendar discovery queries into a single PROPFIND
- Reduce data consumption by pushing local journal mutations before fetching remote tasks to prevent CTAG cache invalidation
- Use unconditional PUT to eliminate double-uploads and 412 errors
- Remove redundant DELETE fallback in bulk companion event sync
- Use indexed UID and VTODO filters for efficient CalDAV sync
- Add HTTP response decompression support
- *(store)* Skip unchanged tasks in sync_tree_from_markdown, doc(i18n): show English syntax in the built-in help

### 🎨 Styling

- *(gui)* Set default window size to 1024x768
- *(gui)* Distinct headers in the settings
- *(gui)* Improve description editor fit
- Display notes as colored blocks
- *(gui)* Prevent checkboxes from shifting when focused
- *(android)* Differentiate local collections in the settings screen (suggested by wunter8)
- Dim up/down arrow in settings screens for collections that cannot move up/down (suggested by wunter8)
- Differentiate tasks due today

### 🧪 Testing

- Recognize #blocked tag and legacy blocked category for task blocking

### ⚙️ Miscellaneous Tasks

- *(i18n)* Fix Spanish parser_tomorrow typo
- *(gui)* Move focus to the bottom of the context menu
- *(android)* Regen bindings
- Fix Android compilation error
- Remove unused strings
- Fix Android move collection feature, (all clients:) rm confirmation button when modifying collection color or sort order
- Remove redundant message
- Fix Android build
- Update tests
- Fix CLI order of operations for --clear-deps
- *(android)* Escape closing brace in plural regex and remove dead logcat code
- Fix Android compilation
- GUI tooltip, config docs, Android sort_preset settings parity
- Regenerate Android bindings
- Update rust dependencies and rust version (1.96->1.97)
- Remove unused strings
- *(flatpak)* Add Notifications permission
- Update uniffi.toml to new format
- Handle legacy dependencies and self-heal dangling references
- *(android)* Fix compilation issue
- Correct bare URL end index calculation in Markdown parser
- Fix tests
- Update rust dependencies
- Fix tests
- Fix compilation errors
- Fix GUI move task tree toggle
- *(android)* Update dependencies
- *(android)* Update dependencies (gradle)
- *(android)* Bump compileSdk from 36 to 37
- Fix Android build
- Move main mirror and CI to disroot
## [1.0.9] - 2026-06-25

### 🚀 Features

- *(goals)* Add data engine and details pane for habit tracking ( https://github.com/trougnouf/cfait/issues/41 )
- *(goals)* Implement dynamic timeframe windows for habit tracking and add Goals tab
- *(goals)* Add show_goals_tab
- *(gui)* Add goal manager to the GUI settings and rm cancelled occurrences from goals count
- *(goals)* Add inline goal parsing from smart input bar
- *(goals)* Add smart duration formatting, implicit progression settings, and quick delete actions
- *(goals)* Sync timestamps for goals, auto-prefix keys, enable TUI goal navigation
- *(goals)* Android/Kotlin implementation
- *(goals)* Replace GoalPeriod with flexible interval system for goal tracking
- *(goals)* Update goal syntax to use / spearator
- Align codebase with SPECS: pinned sort, GUI shortcut tooltips, Ctrl+E docs
- Implement transient sidebar auto-expansion and manual task tree collapse in searches, ensure Android feature parity ( https://github.com/trougnouf/cfait/issues/42 )
- *(gui)* Exit settings using the escape key
- Add syntax highlighting for single-task goal:
- Show task-specific goals in sidebar (optional)
- Add goal:weekly syntax and hide task-specific goals from hidden collection
- *(android)* Support deleting goals in goals tab, move some settings to more (advanced) settings
- Add #permanent tasks, weekday time logging, and human-friendly duration formatting
- *(goals)* Implement heatmap ( https://github.com/trougnouf/cfait/issues/41 )
- Improve goal formatting (all clients), add log time action (Android)
- *(goals)* Ignore trash collection
- Replace priority cutoff (months) with priority cutoff (days) and default to 30-days, document the sorting settings
- *(android)* Split save/expand button in task input bar
- *(goals)* Time sessions editor
- *(cli)* Support parent (-p)
- *(gui)* Add settings and help buttons when sidebar is hidden
- Implement JIT sync to prevent phantom alarms across devices
- *(parser)* Implement done:now
- *(merge)* Apply set-based 3-way merge for list fields and smart alarm merging (avoids conflict copies)
- *(goals)* Apply set log level to all clients

### 🐛 Bug Fixes

- *(goals)* Fix parser typo, add documentation, UI polish
- *(goals)* Implicit duration math, help docs
- *(goals)* Duration goal top-up logic
- Android build
- *(goals)* Refine goals setting placement, localized empty message, and android tab headers
- *(goals)* Prevent empty task creation on Android
- *(gui)* Use stateless handlers for settings and onboarding hotkey subscriptions
- Fix index out of bounds panic in merge_assignment_tokens by reordering bounds check
- Fix TUI task creation with metadata-only inputs by falling back to raw input as summary
- *(android)* Unify goal row click behavior and hide delete button for task goals
- *(merge)* Add missing fields to 3-way merge and fix unmapped_properties merge logic
- *(parser)* Reset create_event and goal in apply_smart_input
- Fix settings (and aliases, goals) synchronization
- *(cli)* Fetch all affected calendars during sync and daemon operations to ensure the local cache is fully updated
- Syntax highlight hours range (e.g. `^@16:20-17:20`)

### 📚 Documentation

- *(goals)* Show both count and duration examples, mention settings
- Update README and CONTRIBUTING
- *(specs)* Add @after in tokens table
- Fix copy address in support
- Update goal syntax example
- Rm settings keyboard shortcut from TUI help ( https://github.com/trougnouf/cfait/issues/43 )
- *(help)* Clarify goals usage
- *(i18n)* Make examples localizable
- *(i18n)* French translations
- Add built-in examples when tags and/or locations are empty
- *(i18n)* Remove unused strings
- *(i18n)* Fix CLI path and make hardcoded strings localizable

### ⚡ Performance

- *(goal)* Cache goal progress, fix date boundaries, wire keyboard navigation
- *(client)* Replace REPORT with unbounded blind DELETEs and skip cleanup for new tasks

### 🎨 Styling

- *(gui)* Increase right click menu width slightly
- *(android)* Move goal and tag alias editor from advanced settings to the main settings screen
- *(android)* Conditionally show save button iff description editor is expanded

### ⚙️ Miscellaneous Tasks

- *(gui)* Set a single constant for the menu width
- Update README test badge
- Fix Android compilation issue
- Fix tests
- Fix Android build error
- *(android)* Move per-task heatmap to TaskDetailScreen ( https://github.com/trougnouf/cfait/issues/41 )
- *(android)* Correct goal interval formatting
- *(android)* Correct goal interval formatting
- *(i18n)* Remove "Task Manager" from about_title
- Update rust dependencies
- *(android)* Fix i18n pluralization
- Set default reminder time to 08:00
- Change default log level from info to warn
## [1.0.8] - 2026-06-12

### 🐛 Bug Fixes

- *(tui)* Calculate input cursor position using visual unicode width for CJK support ( https://github.com/trougnouf/cfait/issues/39 )
- *(gui)* Update ACTIVE_FOCUS state when focusing text inputs (avoids toggling tasks while editing)

### ⚙️ Miscellaneous Tasks

- Fix TUI dependencies (lock time version)
## [1.0.7] - 2026-06-11

### 🚀 Features

- Sort overdue tasks by priority over due date (fixed)

### 🐛 Bug Fixes

- *(gui)* Pin swash to v0.2.7 to prevent rendering bugs with iced
## [1.0.6] - 2026-06-10

### 🚀 Features

- *(sort)* Sort overdue tasks by priority over due date
- *(cli)* Expand CLI with edit command, collection listing/writing, and json outputs
- *(sorting)* Add sort presets and default to Urgent > Started > Due Soon, add +pin
- *(cli)* Add --no-wait/-w flags with background process auto-detection
- *(ui)* Auto-expand sidebar tags and locations when selected (tui, gui, https://github.com/trougnouf/cfait/issues/38 )
- *(ui)* Auto-expand sidebar tags when selected (tui, gui)
- Implement nested tag grouping and key=value rendering
- Expose tasks creation date
- *(ui)* Implement GUI sidebar focus navigation and refine TUI tree indicators ( https://github.com/trougnouf/cfait/issues/38 , winter8)

### 🐛 Bug Fixes

- Treat DAV:all aggregate privilege as writable in calendar discovery
- *(tui)* Avoid redundant journal actions and syncs on no-op collapse and priority change (reported by starkgoose)
- Resolve DTSTAMP fallback for modified dates, deduplicate identical timestamps, and bump storage versions

### 📚 Documentation

- Reduce new README content

### ⚙️ Miscellaneous Tasks

- *(gui)* Try to intercept 1,2,3 keys first
## [1.0.5] - 2026-06-03

### 🚀 Features

- *(tui)* Add a way to delete relations (delete key in the links list (L)) and to lock yank (shift+y), add missing help items (reported by wunter8)
- *(tui)* Add context menu (enter)
- Add ExtractSubtasks action
- *(gui)* Right click context menu materializes at cursor height
- *(gui)* Right click context menu materializes exactly where the cursor is positioned
- *(tui)* Adapt TUI color contrasts dynamically to match the configured light/dark app theme ( https://codeberg.org/trougnouf/cfait/issues/77 )

### 🐛 Bug Fixes

- Fix RFC 5545 compliance by aligning RRULE UNTIL and EXDATE value types with DTSTART
- *(tui)* Hide relationship menu when empty and add parent task support

### 💼 Other

- Automatically publish AUR bin package on release

### 🎨 Styling

- Vary and randomize ExtractSubtasks action icon

### ⚙️ Miscellaneous Tasks

- Unify Arch packages in packaging/arch
- Add logging for notification errors ( https://codeberg.org/trougnouf/cfait/issues/80 )
## [1.0.4] - 2026-05-30

### 🚀 Features

- *(gui)* Alias editing

### 🐛 Bug Fixes

- Propagate tag aliases and config updates on startup and refresh across all clients
- Reorder controller logic to push settings changes upstream before journal sync
- Fix initial settings and aliases sync by honoring remote payload when uninitialized

### ⚙️ Miscellaneous Tasks

- Improve CHANGELOG.md auto-generation
## [1.0.3] - 2026-05-30

### 🚀 Features

- "complete and shift schedule" on recurrent tasks with shift+enter keyboard shortcut (TUI, GUI), add @after syntax as alternative to @every where CompleteAndShift is the default
- Complete and shift schedule: test and Android feature parity
- *(gui)* Add missing keyboard navigation when moving tasks
- *(settings)* Allow password hide/show
- *(gui)* Make context menu (right click / more actions) scrollable
- *(sorting)* Sort standard tasks by priority (toggle with p)
- *(gui)* Persist ui_scale between sessions
- *(gui)* Improve selection behavior after task completion
- Highlight relative recurrence and hide redundant shift action
- *(tui)* Support external editors (EDITOR/VISUAL env variable or description_editor setting, https://github.com/trougnouf/cfait/issues/36 )
- *(android)* Expose sorting and priority settings in UI
- Implement collapsible tag/location trees in TUI/GUI with alias hiding and persistent state ( https://github.com/trougnouf/cfait/issues/37 )
- *(android)* Implement collapsible tag/location trees in Android UI ( https://github.com/trougnouf/cfait/issues/37 )
- Implement settings and alias synchronization over CalDAV ( https://codeberg.org/trougnouf/cfait/issues/21 )

### 🐛 Bug Fixes

- *(i18n)* Improve Czech translation wording for sorting/priority terms
- *(store)* Stop_task resets time tracking instead of accumulating
- *(sync)* Deduplicate cross-collection uids and add android parent navigation
- *(ci)* Build Android APKs originating from PRs with dummy signing key ( https://codeberg.org/trougnouf/cfait/pulls/68 )
- *(ci)* Move dummy keystore fallback logic from release.yml to test_roll.yml
- *(auth)* Ensure android returns config with credentials
- *(gui)* Remove "All actions pinned" from right click menu
- *(gui)* Move sort-by-priority to settings, change shortcut to Ctrl+P
- *(android)* Move sort_standard_by_priority to end of Preferences section
- *(android)* Add missing sortStandardByPriority param to saveConfig call
- *(gui)* Keep selection reasonable when task marked complete
- *(gui)* Show priority tag even without other metadata
- Prevent offline description data loss and add terminal-safe save shortcuts
- Prevent offline description data loss and add terminal-safe save shortcuts

### 💼 Other

- Add cfait-bin AUR package to docs
- Remove tui feature
- Unify for also toggle task case

### 🚜 Refactor

- *(model)* Introduce CompareOptions struct for compare_with_cutoff
- *(gui)* Centralized actions visibility logic
- Disallow(clippy::too_many_arguments)

### 📚 Documentation

- *(readme)* Update sort toggle shortcut P → Ctrl+P, remove toolbar reference

### ⚡ Performance

- *(gui)* Defer tooltips, remove CursorMoved, use dynamic context menu placement
- *(gui)* Defer tooltips, remove CursorMoved, use dynamic context menu placement (part 2)

### 🎨 Styling

- Use the same tree icons for tags and locations as in the tasks list

### ⚙️ Miscellaneous Tasks

- Update Rust toolchain to 1.96.0
- Fix Android compilation error
## [1.0.2] - 2026-05-22

### 🚀 Features

- Add target path to recovered tasks' description ( https://github.com/trougnouf/cfait/issues/25 )
- Optimize companion event sync using CalDAV REPORT queries and task UID metadata
- Log level advanced setting ( https://github.com/trougnouf/cfait/issues/31 )
- Add ability to create remote CalDAV collections ( https://codeberg.org/trougnouf/cfait/issues/62 )
- Remember and synchronize task trees collapsed status
- *(android)* Merge calendar visibility toggles into collection editors ( https://codeberg.org/trougnouf/cfait/issues/62 )
- *(android)* Log Kotlin-related crashes to cache/android_crash.txt ( https://codeberg.org/trougnouf/cfait/issues/63 )
- *(i18n)* Add complete Czech translation
- Set sub-tasks' implicit start datetime based on parent's (for e.g. is:ready filtering and random task selection)
- Add ## and @@@ syntax to add tags and locations that remain in the title
- *(gui)* Remember cursor position after deleting a task

### 🐛 Bug Fixes

- Fix cyclic parent_uid loops and prevent recursive UI event flood
- Refine CalDAV path overlap detection to ignore root-only slashes and support disjoint paths ( https://github.com/trougnouf/cfait/issues/25 )
- *(sync)* Use status codes for robust error handling and allow recovery export ( https://github.com/trougnouf/cfait/issues/31 )
- *(i18n)* Fix mismatching substitution
- *(android)* Preserve stored password only for unchanged username
- *(tui)* Store password to keyring during onboarding
- *(gui,mobile)* Implement optimistic updates for remote calendar actions to prevent UI jitter ( https://codeberg.org/trougnouf/cfait/issues/62 )
- *(mobile)* Prevent DST gap panics in implicit alarm evaluators
- *(i18n)* Improve Czech translation terminology and add missing keys
- Hide collapsed sub-tasks which were picked up by the fallback routine for orphaned tasks (reported by @Shadowminx )
- *(android)* Fix language switch on older (<13) Android versions ( https://github.com/trougnouf/cfait/issues/32 )

### 📚 Documentation

- Update French translations
- *(i18n)* Localize hardcoded strings, prune unused keys, and unify TUI/CLI help
- *(i18n)* Allow migration_complete_moved to be singular/pluralized (per gallegonovato)
- *(i18n)* Allow migration_complete_moved to be singular/pluralized (update existing translations)
- *(i18n)* Support singular/plural forms for calendars and sessions (reported by gallegonovato)
- *(i18n)* Add zero plural form and use tasks_count i18n key (suggested by @gallegonovato)
- *(i18n)* Remove unused color strings
- *(i18n)* French translations
- *(i18n)* Remove unnecessary formatting marks from translatable strings
- *(i18n)* Fix pluralization usage and remove duplicate help_search_filter_by_duration string
- *(i18n)* Replace hardcoded text with i18n strings, fix tasks_count usage
- *(i18n)* Replace hardcoded text with i18n strings
- *(i18n)* Remove unused strings

### 🎨 Styling

- Make the Collapse tree button/icon a random shade of green
- Make Windows icons transparent ( https://codeberg.org/trougnouf/cfait/issues/60 )
- *(android)* Use one line per collection in the settings
- *(gui)* Improve collapsed tree icon visibility
- *(android)* Reduce space between collections in the settings

### 🧪 Testing

- Build binaries on PR
- Improve test coverage

### ⚙️ Miscellaneous Tasks

- Switch locales to 4-spaces
- Fix Android compilation error
## [1.0.1] - 2026-05-14

### 🚀 Features

- *(parser)* Support start-due time range (e.g. ^@2026-05-06 12:20-16:20)
- *(linux)* Warn users using the volatile keyutils keystore ( https://github.com/trougnouf/cfait/issues/29 )
- *(gui)* Unsynced icon tooltip shows unsynced items
- Optimize companion event sync using CalDAV REPORT queries and task UID metadata

### 🐛 Bug Fixes

- Decouple keyring access and ensure Linux Secret Service unlocking to fix password loss ( https://github.com/trougnouf/cfait/issues/29 )
- *(gui)* Restore broken GUI task list items and navigation
- *(linux)* Handle locked keyrings and prevent redundant config save ( https://github.com/trougnouf/cfait/issues/29 )
- *(flatpak-gui)* Resolve flatpak hang and prevent mid-session password loss
- *(gui)* Silence calloop log noise by replacing blocking sleep with tokio sleep
- Decouple disk persistence from network sync to resolve timeouts and 412 ETag conflicts ( https://github.com/trougnouf/cfait/issues/25 )
- *(gui)* Use in-memory state for UI refreshes to fix config race condition
- *(tui)* Restore and localize About/Support help screen
- *(android)* Fix Android filter flash by using local UI state after task dispatch

### 💼 Other

- Fix stale unsynced state by triggering journal sync after local actions

### 🚜 Refactor

- Centralize clients logic via AppIntent
- *(tui)* Preserve optimistic updates by using granular sync events in network actor
- Revert unified UI code (keep AppIntent, SessienState)

### 📚 Documentation

- Update cfait-gui bin name

### ⚡ Performance

- *(ui)* Optimize UI responsiveness by precomputing transient visual attributes in the filtering pipeline
- *(client)* Optimize companion event sync with concurrency and early returns

### 🎨 Styling

- *(gui)* Restore tight layout
- *(gui)* Align tags/datetime/etc to the right
- *(android)* Improve android UI
- *(gui)* Add "Toggle Sidebar (Ctrl+B)" button and auto-hide/show depending on window size ( https://github.com/trougnouf/cfait/issues/12 , https://codeberg.org/trougnouf/cfait/issues/53 )
- *(android)* Improve UI

### ⚙️ Miscellaneous Tasks

- *(ci)* Prevent test_roll.yml jobs on new releases
- Fix Android version parser and bump version up to v1.0.0
- *(pkg)* Add org.freedesktop.secrets dependency (Arch, *.deb, README, https://github.com/trougnouf/cfait/issues/29 )
- Update libdav dependency (v0.10.4 is out, https://codeberg.org/trougnouf/cfait/issues/57 )
- Mute zbus spam from log and show INFO messages in the terminal
- *(gui)* Add permanent keyring subtitle in the loading screen, mute zbus log messages and unmute others
- Re-log some iced info messages
- Bump cache/storage versions, fix config save race condition, and remove unsafe unwraps
- Update libdav to v0.10.5 (breaking change) and other rust dependencies
## [0.5.9] - 2026-05-05

### 🚀 Features

- *(sorting)* If a task depends on another task, the due date(time) of the blocking task is the sooner of its own or that of the task it blocks
- Handle more ISO 8601 date formats (YYYYMMDD and YYYY-MM) as well as YYYY alone ( https://codeberg.org/trougnouf/cfait/issues/38 )
- *(parser)* Allow decimal degrees with cardinal directions geo-coordinates format (e.g. "geo:50.13120° N, 4.50010° E", default format in OsmAnd~)
- *(android)* Add "geo:here" syntax to map current geo-coordinates
- Support sub(sub*) tasks creation and descriptions in initial task creation dialog using markdown syntax ( https://github.com/trougnouf/cfait/issues/22 )
- *(android)* Support sub(sub*) tasks creation and descriptions in initial task creation dialog usin markdown syntax ( https://github.com/trougnouf/cfait/issues/22 )
- Log to file (CLI, GUI, and TUI) and to stderr (CLI and TUI) ( https://codeberg.org/trougnouf/cfait/issues/48 )
- *(android)* Log to file which is part of the exportable debug data ( https://codeberg.org/trougnouf/cfait/issues/48 )
- Build Flatpak and Windows executables in rolling release
- *(android)* Add delete task tree, duplicate and promote actions (TUI/GUI parity)
- *(android)* Add haptic feedback
- Open locations (GPX) action which opens all sub-tasks locations on a map (Android, GUI, TUI)
- Improve create task with details and sub-tasks (Ctrl+e) experience (GUI, TUI)
- *(gui)* Add Open URL action to the customizable actions and version the settings
- *(gui)* Clickable jump to parent task
- Add a collapse/expand button for task trees
- Add work mode / is:ready "w" keyboard shortcut and button (feature requested by Geoffrey Frogeye, ﻿T[]M_S∆W, Martin Stut)
- Use OS-native keyring instead of plaintext password ( https://github.com/trougnouf/cfait/issues/9 , https://codeberg.org/trougnouf/cfait/issues/33 )
- Implement 'z' tree fold shortcut in GUI and update help documentation
- Implement robust history (custom) tagging and display completion info for related tasks
- *(gui)* Add missing keyboard shortcuts (TUI parity)
- *(gui)* Add keyboard shortcuts and document them on hover, use tab to switch from search/add to task list
- Filter read-only collections and handle 405 errors via task recovery ( https://github.com/trougnouf/cfait/issues/11 )
- Catch unrecoverable errors with error codes only ( https://github.com/trougnouf/cfait/issues/11 )

### 🐛 Bug Fixes

- Support geo coordinates in alias and fix uncategorized tasks filtering ( https://codeberg.org/trougnouf/cfait/issues/39 and https://codeberg.org/trougnouf/cfait/issues/40 )
- Fix recurence issues
- Count sub-tags only once ( https://codeberg.org/trougnouf/cfait/issues/41 )
- *(android)* Detect global locale if system is set to an untranslated regional variation (e.g. fr_FR -> fr, https://codeberg.org/trougnouf/cfait/issues/42 )
- *(android)* Use strict CalDAV Content-Type and fix coroutine cancellation handling
- *(Android)* Log sync errors, show journaled tasks in tasks list
- *(sync)* Route 404/409 errors to local recovery and prevent infinite sync loops ( https://codeberg.org/trougnouf/cfait/issues/43 )
- *(client)* Robust strip_host logic to fix URL matching collisions (journal_apply_move_removes_from_source_and_adds_to_target test failed on the CI but passed locally)
- *(android)* Fix geo:here feature (request permission)
- *(sync)* Enforce RFC 5545 compliance and resolve migration duplication ( https://codeberg.org/trougnouf/cfait/issues/43 )
- *(model)* Restore RFC 5545 duration compliance rules for ICS serialization
- *(ui)* Use (UID, Collection) identity to resolve disappearing tags and recovery tasks ( https://codeberg.org/trougnouf/cfait/issues/43 )
- Fix search result context and restore cross-collection parent-child linking
- *(gui)* Restore theme selection lost in 31fc410fedb80bf994fbd37c3d7d143afdb1bfbb ( https://github.com/trougnouf/cfait/issues/23 )
- Catch and send all network exceptions to the logger ( https://codeberg.org/trougnouf/cfait/issues/48 ), mute iced, winit and wgpu libraries ( https://codeberg.org/trougnouf/cfait/issues/50 ), increase channel size from 10 to 100
- Connection timeouts and sync race conditions via transactional journal processing ( https://github.com/trougnouf/cfait/issues/25 )
- *(gui)* Fix flickering help icon
- *(tui)* Preserve create flow and add remote-only mode
- *(tui)* Create with alias
- *(gui)* Fix flickering help icon
- *(gui)* Prevent timeout from unseating the active application
- Ensure fs sync on atomic writes and DRY on datetime and duration utilities
- Decouple UI mutations from background sync via transactional diffing and fix tree soft-delete ( https://github.com/trougnouf/cfait/issues/25 )
- *(gui)* Clear remote metadata on remote-to-local moves and optimize worker batching
- *(gui)* Stabilize widget tree reconciliation
- Case-insensitive RELATED-TO parsing and auto-heal mislinked sub-tasks
- *(android)* Fix GPX file export
- Fallback to create+delete if move failed ( https://codeberg.org/trougnouf/cfait/issues/54 )
- Resolve CalDAV connection timeouts and task state reversion race conditions ( https://github.com/trougnouf/cfait/issues/25 )
- *(keyring)* Initialize ndk-context via JNI to resolve Android startup crash
- *(android)* Properly initialize NDK context via global JNI reference
- *(gui)* Remote task creation was mapped to update action ( https://github.com/trougnouf/cfait/issues/27 )
- Prevent recurring history snapshots from being misparsed as sub-tasks
- Properly randomize "Support development" icon
- Merge description tags from smart input with editor content instead of overwriting it
- *(windows)* Correct path to cfait.ico ( https://github.com/trougnouf/cfait/discussions/28 , https://github.com/trougnouf/cfait/issues/24 )
- Detect and reject cyclic parent/sub-tasks dependencies ( https://codeberg.org/trougnouf/cfait/issues/56 )
- Improve CalDAV compatibility, URL encoding, and sync reliability ( https://github.com/trougnouf/cfait/issues/25 )
- Robust CalDAV path reconstruction for proxies and safe character encoding
- *(flatpak)* Add keyring support
- Debounce toggling, add startup timeouts, strict error matching ( https://github.com/trougnouf/cfait/issues/25 )
- *(flatpak)* Fix flatpak keyring using oo7

### 🚜 Refactor

- Remove redundant Tokio runtime in GUI to fix UI thread blocking
- Remove VirtualState from Task model and decouple UI rendering lists
- Better error handling with anyhow
- Better error handling with anyhow (up to GUI boundary)
- *(gui)* Migrate GUI to debounced background actor to eliminate store cloning, prevent network spam, and ensure safe tree restoration

### 📚 Documentation

- Explicitly mention the dependencies, set rfd to use xdg-portal s.t. gtk3 is not required ( https://codeberg.org/trougnouf/cfait/issues/44 )
- *(pkg)* Add vulkan to requirements
- Clarify dependencies and use PKGBUILD as ground-truth ( https://codeberg.org/trougnouf/cfait/issues/44 and https://codeberg.org/trougnouf/cfait/issues/46 )
- Clarify dependencies ( https://codeberg.org/trougnouf/cfait/issues/44 and https://codeberg.org/trougnouf/cfait/issues/46 )
- Rename Advanced settings to More settings ( https://codeberg.org/trougnouf/cfait/issues/52 )
- Begin refactoring the built-in help
- Refactor built-in help
- Improve built-in help
- Make hardcoded strings translatable
- Update French translations
- *(i18n)* Fix missing and hardcoded strings
- *(android)* Remove keyboard shortcuts from Android built-in help

### ⚡ Performance

- MULTIGET parallel chunking optimization ( https://codeberg.org/trougnouf/cfait/issues/49 )
- Prevent stack overflow in the alias validation
- *(gui)* Debounce the search bar, make config saving asynchronous, incremental store indexing
- *(gui)* Keyed columns
- *(gui)* Fix performance and D-Bus spam by using cached config values

### 🎨 Styling

- Change editor expansion icon (Android, GUI)
- *(android)* Make the help button more obvious
- *(gui)* More accurate GUI scroll-to-selected
- *(gui)* More accurate GUI scroll-to-selected
- Invert random task and work mode button position (Android, GUI)

### 🧪 Testing

- *(tui)* Add test_tui_creating_task_and_alias_simultaneously
- Adapt sync_create_conflicts to MOVE create+delete fallback

### ⚙️ Miscellaneous Tasks

- Bump up chache and local store version (required with 4adb37573ee3094a9bf1b772689d3e410105a6e9 )
- Remove parent_map from search
- Update rust toolchain to 1.95.0
- Fix CI indentation
- Update license to GPL-3.0-or-later and specify it in all source files ( https://codeberg.org/trougnouf/cfait/issues/47 )
- Change CI permissions for flatpak build
- Rename gui to cfait-gui ( https://codeberg.org/trougnouf/cfait/issues/45 )
- Fix CI flatpak build
- Fix CI flatpak build
- Fix CI flatpak build
- Remove PULL.md from repository
- Fix CI rolling release upload
- Fix CI per-commit upload
- Ensure recurrence engine handles TZID parameter
- Make storage more robust to manual local store changes
- *(android)* Fix missing strings and icon compilation error
- Fix failing test
- Fix Android compilation issue, move hardcoded strings to en.json
- Remove duplicate strings
- Remove unused translated strings (previously removed duplicates)
- Fix failed test
- Update rust-i18n and iced_aw crates
## [0.5.8] - 2026-04-10

### 🐛 Bug Fixes

- *(gui)* Right click on a task no longer jumps to the top of the task list
## [rolling] - 2026-04-08

### 🚀 Features

- Implement task tree duplication, visual priority indicators, and explicit relationship UI (GUI, TUI, https://codeberg.org/trougnouf/cfait/issues/36 )
- Delete tree (GUI, TUI, https://codeberg.org/trougnouf/cfait/issues/36 )
- Make relations tooltip explicit (GUI, https://codeberg.org/trougnouf/cfait/issues/36 )
- *(gui)* Add right click and customizable more actions menu ( https://codeberg.org/trougnouf/cfait/issues/9 )
- *(gui)* Create dedicated move action (moved from task edit dialog), fix synchronization issue

### 🐛 Bug Fixes

- *(android)* Fix endless/stuck sync loop
- Disable reminders for the Trash collection ( https://github.com/trougnouf/cfait/issues/18 )
- Resolve default calendar to href instead of name for server compatibility
- Report CLI sync errors and prevent queue poisoning from invalid URIs ( https://github.com/trougnouf/cfait/issues/20 )
- Increase CLI timeout to 10 seconds and make the warning less doomy
- *(calendar)* Fix sessions calendar integration in dateless events, perf improvements in calendar integration
- *(gui)* Fix ctrl+... keyboard shortcuts
- Fix drifting recursion time when crossing DST boundary ( https://github.com/trougnouf/cfait/issues/19 )
- *(android)* Switch to custom view when deselecting one or more collection(s) ( https://github.com/trougnouf/cfait/issues/21 )
- *(android)* Prevent initial UI state from overwriting custom visibility settings on startup (reported by  CycyX)
- *(gui)* Improve custom actions
- *(android)* Correctly restore previous tab on startup (reported by CycyX )
- *(android)* Remember write collection even shortly after startup
## [0.5.6] - 2026-03-22

### 🚀 Features

- *(android)* Font size scaling ( https://codeberg.org/trougnouf/cfait/issues/27 and https://codeberg.org/trougnouf/cfait/issues/35 )
- *(android)* Add permanent timer/notification for ongoing tasks

### 🐛 Bug Fixes

- *(android)* Fix Android crash when deleting a session
- *(android)* Fix Manage collections settings misplacement

### ⚙️ Miscellaneous Tasks

- *(android)* Move font size setting below manage collections
## [0.5.5] - 2026-03-17

### 🐛 Bug Fixes

- Handle local v4->v5 migration and test version handling ( https://github.com/trougnouf/cfait/issues/15 )
## [0.5.4] - 2026-03-14

### 🚀 Features

- Expose % done in the parser and UI and stop relying on % done for paused tasks ( https://github.com/trougnouf/cfait/issues/14 )
- Remember the task list position when going back from editing a task

### 🐛 Bug Fixes

- Fix flatpak compilation issue (AWS_LC_SYS_NO_JITTER_ENTROPY=1)
- *(alarm)* Fix absolute time alarms (s.t. they are based on due date rather than now) and alarm recurrences ( https://github.com/trougnouf/cfait/issues/14 )
- Ensure % completion does not spam the task list with 0% nor reset time spent

### ⚙️ Miscellaneous Tasks

- Fix Android compilation issues, bump local collection and cache version, update documentation
- *(Android)* Re-run uniffi-bindgen
- Fix unused variables warnings when generating Android bindings
- Fix Android compilation error
## [0.5.3] - 2026-03-14

### 🚀 Features

- Remove export dialog from the Trash and Recovery collections

### 🐛 Bug Fixes

- *(MacOS)* Fix MacOS compilation issue reported by Martin Stut
- *(android)* Show Trash calendar when it is not empty ( https://github.com/trougnouf/cfait/issues/14 )
- *(Android)* Compilation issue / missing import
- *(pkg)* Fix Arch PKGBUILD compilation issue (AWS_LC_SYS_NO_JITTER_ENTROPY=1)

### 📚 Documentation

- Update F-Droid and flathub screenshots
- Fix Android doc to track the other clients'

### ⚙️ Miscellaneous Tasks

- Fix rolling release message
- Update Rust toolchain to 1.94.0
## [0.5.2] - 2026-03-12

### 🚀 Features

- Support i18n translations and add French
- *(android)* Prune stale notifications (from done/canceled/snoozed/modified tasks)
- Replace d with Delete key in TUI and GUI
- *(gui)* Add network status to refresh icon (feature-parity with Android client)
- *(gui)* Zoom in and out with ctrl++ ctrl+- (or ctrl+scroll), reset with ctrl+0 ( https://codeberg.org/trougnouf/cfait/issues/9 )
- *(alarm)* Trim done/canceled notifications and refresh before firing them (GUI and TUI, feature parity with Android)
- *(sort)* Put ongoing tasks in the ongoing bin even if they are blocked or have not started
- *(cli)* Implement cli (non-interactive) add, list, search, toggle, start, pause, and delete commands
- Yank copies task smart title and description, TUI description is selectable in edit screen
- Time tracking management (list, add and delete sessions) in the UIs. Fix sessions synchronization and GUI unsynced state
- Time tracking management (list, add and delete sessions) in the UIs. Fix sessions synchronization and GUI unsynced state
- Create a new line (not blocking title/menus/status) for Android search, prepend completed calendar events with 🗹, opening a notification focuses on it, fix edit task/description string mismatch, fix Android compilation error
- (all) show sessions with valid syntax, (android) use the same icons as in the GUI, ability to manually create sessions when none exist, reduce search input height
- *(parser)* Parse days of the week and parse past time as the next day
- *(Android)* Use task-bound hash for notifications s.t. newer alarms overwrite older ones
- Clickable collection name (header) toggles show all collections (Android and GUI, https://codeberg.org/trougnouf/cfait/issues/24 )
- Add a lock toggle for yanked tasks and create sub-tasks (GUI and Android clients, https://github.com/trougnouf/cfait/issues/13 )
- *(android)* Swipe to switch collection ( https://codeberg.org/trougnouf/cfait/issues/3 )
- *(android)* Improve swipe collections navigation
- *(android)* Improve swipe collections navigation
- *(android)* Improve swipe collections navigation (3)
- *(android)* Improve swipe collections navigation (4)
- *(android)* Improve swipe collections navigation (5)
- *(android)* Improve swipe collections navigation (6: jump to "Custom" list when selecting multiple collections and speed-up swiping/switching collection tab)
- *(android)* Improve swipe collections navigation (7: eliminate visual glitch in swiping animation)
- *(android)* Improve swipe collections navigation (10)
- *(android)* Improve and debug swipe collections navigation (11)
- *(android)* Improve swipe collections navigation (12: fix auto-hide toggle and unresponsive custom tab, fix post-swipe vertical scroll delay)
- *(android)* Improve swipe collections navigation (13: switch ordering, fix unresponsive area)
- *(android)* Change search icon color when search is active in the background and auto-focus on search bar when it pops out

### 🐛 Bug Fixes

- Fix Android build
- *(gui)* Fix loss of input focus after a refresh
- *(help)* Fix some mismatching strings
- *(strings)* Fix pluralization
- *(android)* Fix language selection overlap and application
- *(local)* Process local tasks directly without going through the journal, fixes https://codeberg.org/trougnouf/cfait/issues/32
- *(android)* Support BCP-47 locales
- *(locale)* Fix mismatched strings
- Fix some timezone edge cases
- *(ui)* Ensure that local Trash and Recovery collections are shown on the bottom and only when not empty
- Fix github issue templates
- *(android)* Restore search field s.t. bottom of text is not cut-off
- *(gui)* Fix an issue where another collection than the current active one(s) may be temporarily shown during synchronization
- Fix calendar events' newline character
- *(Android)* Fix error handling on addSession
- *(sorting)* Prevent ghost alarms left by other clients from pinning future tasks to the top of the list
- *(android)* Export local tasks dialog was shown when switching from Local to All/Custom
- *(android)* Improve swipe collections navigation (14: restore interleaved sorting)
- *(android)* Improve swipe collections navigation (16: fix half-swipes and panic back swipes after random)
- *(android)* Improve swipe collections navigation (17: ensure checkboxes are still easily togglable, restore sorting (local last), unrelated/style: restore search icon color during search)
- *(android)* Improve swipe collections navigation (17: create and jump to custom tab by selecting new write/viewable collection while focused on a different collection)
- *(Windows)* Fix Windows compilation (notifications are fire-and-forget, not interactive)

### 🚜 Refactor

- Fix sync issue w/ rapidly changing states and consolidate sync logic across clients

### 📚 Documentation

- Document boolean search
- Update Android screenshot to v0.5.1
- Fix CLI help menu
- Remove unused strings and add missing translations
- Fix CLI help alignment
- Replace title case with sentence case
- Update translations
- Pluralize translations
- Simplify translations
- Improve fr translation
- Add link to translation page in settings, fix Android compilation and add missing strings
- Add link to translation page in settings, fix Android compilation and add missing strings
- Add https://translate.codeberg.org/projects/cfait/ to README.md
- Remove unused strings
- Remove syntax strings which should not be translated from locales
- Add de, es, it translations and complete fr
- Localize short_description.txt (de, es, it)
- Update GUI and Android screenshots to v0.5.2

### ⚡ Performance

- *(android)* Improve swipe collections navigation (15: improve switching performance)

### 🎨 Styling

- *(android)* Show collections list in the bottom by default, reduce spacing between collections, restore collection+++ behavior for Custom and replace All header
- *(android)* Add settings+help combined icon (superposition of GNOME icons with dimmer red)

### 🧪 Testing

- Fix cargo check without --all-features (reported by Geoffrey Frogeye)

### ⚙️ Miscellaneous Tasks

- Fix tests
- Fix Android compilation issues
- Update test
- *(android)* Reduce example task s.t. it fits in one line
## [0.5.1] - 2026-02-25

### 🚀 Features

- Add --root flag (TUI, GUI)
- *(client)* Implement automatic CalDAV root discovery and URL correction
- *(gui)* Keep focus in input bar after entering a task
- Add done/cancel actions to alarm (suggested by busterkeaton) and implement auto-refresh
- *(ui)* Add done/completed tasks expansion arrow (and advanced settings to control # of tasks shown)
- Android rolling release (build a new APK on every commit)
- Pre-fill sub-tasks tags and location with that of their parent
- Implement time tracking (between start and done) and `spent:` syntax (suggested by savion)
- Implement recursive subtask reset ( https://github.com/trougnouf/cfait/discussions/5#discussioncomment-15734983 ) and unify task completion logic
- Add boolean search with |or, -not and parentheses (and implied and) ( https://github.com/trougnouf/cfait/issues/4 )
- Show blocking task (in addition to blocked-by), link both ways
- Highlight search and sidebar filters red when they result in an empty task list
- *(android)* Replace {snooze (preset), snooze..., done} with {snooze..., start, done} and show time spent after start
- Add work session recording w/ matching calendar events, show completed datetime in the task list and expose COMPLETED date tracking with done: property in the smart syntax
- Use distinct completed/canceled icons and full datetime for done: tasks (syntax and UI)
- Add Trash calendar (unrelated: fix calendar event creation datetime to better match completion time)
- *(gui)* Keyboard shortcuts parity with TUI
- *(store)* One-step increase/decrease from default priority
- *(android)* Second BackHandler to exit search UI, clear yanked task, clear search text, and clear tag/location filters before exiting the app
- Expose blocks:link_to_other_task in GUI and Android task list
- Reduce tags&locations list and counts based on search terms
- Handle multi-task start/pause/stop and unify alarm snooze/dismiss; add Task.handle_* helpers and mobile boxed mutator; improve time/session tracking, ICS duration & recurrence handling, and settings UI typing/layout
- Reduce duplicate alarms
- Make sub-tasks of blocked tasks implicitly blocked and sort entire group to a lower bin
- Improve calendar events creation length: all-day same-day -> single all-day event, all-day different days -> start and due event, specific time (<24h) -> span length of event, specific time (>24h) -> two separate 1h events
- Further calendar events improvements (and fix toggle-all button)
- *(calendar)* Improve calendar events handling: merge 2 consecutive 1-day tasks into 2, avoid copying RRULE of completed recurrent tasks
- Centralize help and document keyboard shortcuts in GUI
- Ensure sessions information is kept across clients, more calendar integration improvements&fixes&tests
- Add background synchronization (Android) and synchronization daemon (desktop) ( https://codeberg.org/trougnouf/cfait/issues/30 )
- Add AND/OR tag selection in Android, (all clients) default to AND and fix OR tags and locations selection s.t. others are not filtered out
- Ensure multiple clients/instances can share the same local collection concurrently
- Parse "@daily 09:00" format (shorter than "@daily @today 09:00")
- *(gui)* First esc does not clear the search

### 🐛 Bug Fixes

- *(model)* Fix missing and flickering tags introduced in refactor
- *(tui)* Suppress alarm in completed/canceled tasks
- *(recurrence)* Centralize task recycling logic in model and fix various recurrence (incl. cancellation, until, smart-syntax) bugs
- *(recurrence)* Use local date for all-day search floor to prevent skipping occurrences ( https://github.com/trougnouf/cfait/discussions/5#discussioncomment-15652213 )
- *(android)* Explicitly follow redirects (fix some Android connection issues, reported by yknip)
- *(android)* Fix Android 13 timezone issue reported by busterkeaton
- *(gui)* Retain scroll position when yanking a task
- *(sync)* Handle fatal 400/403/415 errors and duplicate CREATEs in journal sync, unblocking stuck queues
- *(sync)* Reconstruct missing HREF in Update actions to prevent PUT / 403 errors
- *(ci)* Fix Android rolling release
- *(android)* Resolve infinite loading in TaskDetailScreen by using direct task lookup
- *(android)* Restore custom redirect logic but more secure, https://codeberg.org/trougnouf/cfait/issues/28
- *(gui)* Ensure tasks from all visible calendars are shown in the task list
- *(windows)* Force server-side decorations on Windows 10 (fixes cursor shifting issue reported by busterkeaton) and add --force-csd launch option
- *(gui)* Hide tasks from disabled calendars (reported by busterkeaton)
- *(android)* Color past due-dates red for all-day tasks
- *(sorting)* Fix priority inheritence in paused sub-tasks
- *(android)* Fix android client initialization
- *(android)* Restore settings panel scroll
- *(pkg)* Fix Arch cfait-git PKGBUILD's pkgver
- Fix deletion from recovery calendar and hide recovery and trash local calendars when empty
- *(sort)* Propagate sort value from sub-tasks to parents
- Show timer in task list when there is no provided time estimation (GUI/TUI)

### 💼 Other

- Implement UID-based upsert for imports and auto-repair duplicates on load ( https://github.com/trougnouf/cfait/issues/8 )
- *(android)* Handle coroutine cancellation gracefully
- Replace calendar with collection wording in CLI

### 🚜 Refactor

- Centralize view logic (per-client shadowing logic -> Task::resolve_display_properties)
- Optimize TaskStore perf (O(1) lookups) and centralize visibility logic
- Decompose Task god struct
- Modularize sync logic
- Transition from global AppPaths to AppContext
- Transition from global AppPaths to AppContext (everywhere)
- Switch from custom redirect.rs to tower_http::follow_redirect
- Centralize task logic into a new shared controller
- Refactor client sync logic, consolidate CLI help

### 📚 Documentation

- Self-document config file
- Switch from title case to sentence case and replace the term "calendar" with "collection"

### ⚡ Performance

- Optimize event deletion speed

### 🎨 Styling

- Make overdue date(time) red in task list (suggested by Kursti)
- Syntax highlighting search queries and +cal/-cal ( https://codeberg.org/trougnouf/cfait/issues/24 )
- *(android)* Contrasting tag colors ( https://codeberg.org/trougnouf/cfait/issues/27 )
- *(GUI, TUI)* Dim completed & canceled tasks, add strikethrough_completed advanced config (suggested by busterkeaton)
- *(windows)* Embed application icon (reported by busterkeaton)

### 🧪 Testing

- Android rolling release is built only on successful tets
## [0.4.9] - 2026-01-28

### 🚀 Features

- *(store)* Group tags (and sort them) in a case-insensitive way in the tags list (requested by Christian Meixner)
- Add a (weighted) random task selector ( https://codeberg.org/trougnouf/cfait/issues/17 )
- *(randomizer)* Only pick from is:ready tasks
- *(sorting)* Sort done/canceled tasks by most recently done/canceled first
- *(core)* Send user agent to CalDAV server (suggested by Geoffrey Frogeye)
- *(android)* Add export all data debug option
- *(core)* Detect and reject non-VTODO collections
- *(core)* Move tasks rejected by the CalDAV server to a local recovery calendar
- *(android)* Remember tags and locations when coming back from a task's details
- *(recurrence)* Switch from respawning to recycling + regeneration (compatibility with other clients, https://github.com/trougnouf/cfait/discussions/5 )
- Make yanked task clippy/sticky (GUI, TUI)
- *(gui)* Escape exits the input field then clears the yanked task then the search filter then the tags/locations ( https://codeberg.org/trougnouf/cfait/issues/9 )
- Condense start-due datetime in task list when a task has the same date but different times
- Link done recurrence snapshots to their parent

### 🐛 Bug Fixes

- *(rfc5545)* Clamp priority to 9 ( https://codeberg.org/trougnouf/cfait/issues/22 )
- *(android)* Show local timezone (not UTC) in tasks list ( https://codeberg.org/trougnouf/cfait/issues/23 )
- *(android)* Add imePadding s.t. keyboard does not hide bottom of settings screen ( https://codeberg.org/trougnouf/cfait/issues/23 )
- *(recurrence)* Preserve both start and due date(time) in recurrence
- *(migration)* Ensure that tasks are present on the server before deleting them from the local store
- *(core)* Propagate newly created href to journal and guard empty DELETE
- *(android)* Ensure task migration message does not repeatedly come up
- *(gui)* Fix auto-scroll (focus to current task) in filtered view
- Fix increase/decrease priority action
- *(recurrence)* Remove COMPLETED timestamp on recurring task recycling ( https://github.com/trougnouf/cfait/discussions/5 )
- *(tui)* Ensure tags are not cropped; use visual width instead of char count ( https://codeberg.org/trougnouf/cfait/issues/26 )

### 📚 Documentation

- Add disroot as a CalDAV provider

### 🎨 Styling

- *(android)* Tighter task list layout ( proposed by busterkeaton )
- *(android)* Fix spacing of loading/spinning icon
## [0.4.8] - 2026-01-20

### 🚀 Features

- *(tasks)* Implement time estimation ranges (e.g. ~10m-3h) with compatible search logic
- *(gui)* Initial work on keyboard shortcuts ( https://codeberg.org/trougnouf/cfait/issues/9 )
- *(gui)* Towards keyboard shortcuts
- *(gui)* Expandable description field with scroll bar
- *(android)* Parse new alias definitions in task input bar
- *(gui)* Double click to edit a task ( https://codeberg.org/trougnouf/cfait/issues/9 )
- *(tui)* Improved task editing experience with enter for newline, basic markdown highlighting, and markdown viewer in the task details view (with plain-text auto-detection to maintain basic newlines) ( https://codeberg.org/trougnouf/cfait/issues/14 )
- *(tui)* Support horizontal scrolling in the description editor and multi-byte characters ( https://codeberg.org/trougnouf/cfait/issues/14 )
- *(config)* Differentiate between corrupted and missing config files ( https://codeberg.org/trougnouf/cfait/issues/13 )

### 🐛 Bug Fixes

- *(android)* Maintain keyboard after adding task and jump to task instantly instead of with animation
- *(recurrence)* Preserve task UID on cancellation to prevent duplication
- *(tui)* Restore onboarding ( https://codeberg.org/trougnouf/cfait/issues/13 )
- *(gui)* Load iced_aw fonts to render correct icons in color picker (reported by beh bah)
- *(android)* Disable keyboard autocorrect for login fields and enable url / password mode ( https://codeberg.org/trougnouf/cfait/issues/15 )
- *(android)* Fix cursor position in new task field and adjust size of task description field when keyboard is out
- *(tests)* Properly isolate all write tests in a temporary directory (reported by Geoffrey Frogeye)
- *(model)* Fix stuck recurring tasks by normalizing AllDay/EXDATE calculations to UTC
- *(gui)* Auto-scroll to task (linked or up/down)

### ⚡ Performance

- Pre-calculate and cache is_blocked status and parent attributes (fixes O(N^2) rendering lag)

### 🎨 Styling

- Use consistant style for start - due date(time) (hourglass_empty - hourglass_full), avoid identical start/due date(time) repetitions
- *(gui)* Restore calendar icon for due date(time) when it's the only date(time) shown

### ⚙️ Miscellaneous Tasks

- *(android)* Bump min SDK to 28 (Android 9) due to uniffi v0.31 update
- Move Cargo.lock update to every release and disable check
## [0.4.7] - 2026-01-13

### 🚀 Features

- Show start date (if not yet started) in tasks list
- Add ^@ syntax (sets both start and due date(time)). sorting: if parent is canceled/paused/done, use that for the whole group
- Implement multi-select filtering and focus for tags & locations, make the clear icon always visible, improve UI and make it consistent between GUI and Android
-  feat: implement multi-select filtering and focus for tags & locations and make the clear icon always visible on Android (feature parity with GUI)

### 🐛 Bug Fixes

- Ignore Release KeyEvents (fixes doubled characters on Windows reported by Christian Meixner
- *(adapter)* Use X-ESTIMATED-DURATION for all-day tasks to fix RFC 5545 / iCalendar standard compliance
- *(android)* Hide keyboard after adding task s.t. it is visible when we jump to it ( https://codeberg.org/trougnouf/cfait/issues/7 ), ensure that the jump-to-top icon hiden after 3-seconds and after getting pressed

### 📚 Documentation

- Confirm MacOS compatibility and add CONTRIBUTING.md file

### 🎨 Styling

- *(gui)* Improve tags list UI
- *(gui)* Remove empty space between title bar and input bar
## [0.4.6] - 2026-01-11

### 🚀 Features

- *(gui)* Navigate back to tasks list after moving a task
- *(sorting)* Sort task and its sub-task(s) according to the first sort_rank of the whole group
- *(sorting)* Propagate more tie-breaker fields from sub-tasks
- *(gui)* Ensure resize handles are available in every panel
- *(parser)* Parse time in recurrences
- *(calendar)* Move completed tasks to the time they were done (and add undated done tasks)

### 🐛 Bug Fixes

- Moving a task no longer leaves the old calendar event
- *(windows)* Avoid spawning a console window with the GUI ( https://codeberg.org/trougnouf/cfait/issues/8 )
- Fix respawn logic and timezone handling for recurring tasks (reported by Antoine Bargel)
- *(android)* Correct cursor position in high DPI screens
- Fix legacy data migration and floating time parsing for all-day tasks
- *(recurrence)* Fix respawn logic and timezone handling for recurring tasks (for realz this time)

### 🚜 Refactor

- *(gui)* Reduce theme repetition, rm fragile manual count and position-dependent code

### 📚 Documentation

- *(readme)* Update F-Droid link to com.trougnouf.cfait

### 🎨 Styling

- *(gui)* Add a bunch of themes
- *(gui)* Improve themes
- *(gui)* Add Random theme and make it the default
- *(gui)* Switch to fastrand randomness generator
- *(gui)* Add two rounded corners
- *(gui)* Allow server-side decorations with --force-ssd flag ( https://codeberg.org/trougnouf/cfait/issues/11 )
- Show calendar's name in its own color, add ++... with each calendar's color (GUI, Android, https://codeberg.org/trougnouf/cfait/issues/4 proposed by devinside)
- *(android)* Add theme switch w/ light, dark, dynamic light, dynamic dark, default to dynamic auto-detect ( https://codeberg.org/trougnouf/cfait/issues/6 proposed by devinside )
- *(gui)* Only show calendar+++ when not in calendar list view. chore: update screenshots

### ⚙️ Miscellaneous Tasks

- *(flatpak)* Add changelog to future releases
- *(flathub)* Add release notes, categories, keywords, controls
- Update rust licenses
## [0.4.5] - 2026-01-06

### 🚀 Features

- Allow canceling single occurrence of recurring task
- Allow grace period before pushing tasks with a future date in the future/bottom bin
- *(gui)* Make window draggable in the settings and help panels
- Improve Android related-tasks navigation
- Show related-task icon in the tasks list (Android, GUI)
- *(android)* Add jump back up shortcut button
- Allow default sorting priority > 9

### 🐛 Bug Fixes

- Test concurrency issue
- *(android)* Rm dead scroll zone in Settings > Manage calendars

### 📚 Documentation

- *(installation)* Mention MacOS binaries provided by Martin Stut and Flatpak Linux binaries
- *(readme)* Add Android build instructions

### 🎨 Styling

- *(gui)* Merge local calendars and data management settings

### ⚙️ Miscellaneous Tasks

- *(android)* Rename com.cfait to com.trougnouf.cfait
- *(flathub)* Attempt auto-release
- Fix prepare_release.py
- Fix flathub-release CI script
## [0.4.3] - 2026-01-05

### 🚀 Features

- Add import ics local store function and warn Android users about upcoming name change
- Allow opening ics files from outside the app. Show Android migration warning max. once a day.
- Allow changing default priority for sorting ( https://github.com/trougnouf/cfait/discussions/3 )

### 🐛 Bug Fixes

- *(android)* Local store backward compatibility: add missing #[serde(default)] to Task fields

### 📚 Documentation

- *(comments)* Add a short descriptive header to each source file
- *(comments)* Comment on possible required cache / local store version bumps (and bump cache version)

### ⚙️ Miscellaneous Tasks

- *(flathub)* Update org.codeberg.trougnouf.cfait.yml per request and automate prepare_release
- *(flathub)* Rename to com.trougnouf.Cfait
- *(flatpak)* Try to auto-update
- *(flathub)* Update cargo-sources.yml
- *(flathub)* Fix linting issues
- Prep for v0.4.3 release (last before com.cfait to com.trougnouf.cfait migration on Android)
## [0.4.2] - 2026-01-03

### 🐛 Bug Fixes

- *(parser)* Restore RFC5545 duration compliance (use custom tag for DUE+DURATION)

### 💼 Other

- Add filesystem permission for app data directory

### ⚙️ Miscellaneous Tasks

- Update Flatpak manifest for v0.4.1 release
- Set GUI as default command for Flatpak
## [0.4.1] - 2026-01-03

### 🚀 Features

- *(tui)* Implement custom snooze (and change default snooze durations from 15m,1h to 1h,1d)
- Include sub-tasks in search results when parent matches
- *(sorting)* Sort started tasks like standard tasks (due date then priority), replace is:ongoing with is:started
- *(android)* Allow pressing enter to edit a task's title
- *(local)* Support multiple local collections
- Support manual #blocked tag, move blocked tasks away from bins 1,2,3
- *(ui)* Click on a linked task to jump to it (GUI, TUI (L), Android)
- *(gui)* Decouple exit button from scrollable area in settings and help
- *(android)* Make url and geo icons more accessible (new action in tasks list and task details)
- *(parser)* Parse "until" (date(time)) and "except" (date(time), month, year, comma-separated) in recurrence. Fix timezone issue.

### 🐛 Bug Fixes

- *(android)* Show canceled tasks with the correct checkbox (previously appeared as done)
- *(priorities)* Per https://github.com/trougnouf/cfait/discussions/3
- Move tasks between calendars
- *(android)* Force visibility on write calendar
- *(android)* No longer showing disabled calendars when moving a task from the description screen
- *(sorting)* Treat paused tasks like unstarted tasks
- *(parser)* Fix some parser recurrence edge cases

### 🎨 Styling

- *(help)* Add hugicon in help header (GUI, Android)
- *(help)* Add more hugicons (GUI, Android)

### ⚙️ Miscellaneous Tasks

- Add 10" tablet screenshots, complete Cargo.toml exclude
- Prepare for release v0.4.1
## [0.4.0] - 2025-12-30

### 🚀 Features

- *(search)* Add work mode ("is:ready") suggested by Martin Stut, relative start time ("^<2d"), or not set (append !, e.g. "^<2d!")
- Calendar integration
- Export local store to ics

### 🐛 Bug Fixes

- *(Local)* Add migration path to avoid catastrophic data loss (reported by montherlant)

### ⚡ Performance

- *(calendars, migration)* Implement concurrent calendar sync with Android WorkManager support

### 🎨 Styling

- *(gui)* Show dependency tree even in search mode
- *(calendar)* Event description <- put task description before managed event warning
## [0.3.14] - 2025-12-29

### 🚀 Features

- Sub-locations (e.g. @@home:office, like sub-tags)
- Location-based aliases (e.g. @@aldi:=#groceries)
- Alias shadowing: not showing alias expansions in tasks list view
- Add generic related-to relationships
- *(tui)* Show yank and its actions in the main help bar

### 🐛 Bug Fixes

- Multiple relationships issue
- *(tui)* Restore priority color in tasks list (regression)
- *(tui)* Allow editing long titles with horizontal scrolling

### 📚 Documentation

- Fix reminder wording (not an alarm atm)
- Update screenshots to upcoming v0.3.14

### ⚡ Performance

- Eliminate disk I/O on every action, excessive cloning in hierarchy, and redundant sidebar recalculation

### 🎨 Styling

- Don't show sub-task's location in the tasks list when it is the same as its parent's
- *(tui)* Align tags to the right
- *(tui)* If a task title is too long, truncate it... and repeat it in the description
- *(tui)* Show title in the description only if it does not fit in the tasks list

### ⚙️ Miscellaneous Tasks

- Prepare for flathub release
## [0.3.13] - 2025-12-28

### 🚀 Features

- Add core logic for all-day/specific-time events, reminders, and alarm snoozing
- Add reminder UI elements
- Implement TUI and GUI notifications (rem:TIME), and fix(sync): robustly handle MOVE conflicts and no-op moves (otherwise journal could get stuck)
- Implement configurable auto-reminders and fix parsing for rem:, today, and tomorrow
- *(reminders)* Implement Android notifications, fix GUI snooze, enhance reminder parser (incl. rem:in TIME, relative to now)
- *(android)* Migrate alarms to WorkManager and add alarm index cache
- *(notifications)* GUI and TUI wait until 1st network sync attempt is done before firing notifications
- *(android notifications)* Add two snooze options
- *(android)* Add "Create subtask" action
- Parse time units in snooze settings presets
- *(parser)* Add rem:in ... and rem:next ...

### 🐛 Bug Fixes

- Invisible(->pushed back) tasks after cutoff date
- Local time shift
- *(android)* Working Android notifications, still need to fix Dismiss issue
- *(android)* Dismissing reminders is taken into account right away
- *(android)* Snooze

### 📚 Documentation

- Update documentation with due:datetime
- Update GUI screenshot to v0.3.13

### 🎨 Styling

- Do not show timestamp for all-day tasks
- Show appropriate time unit when editing a task
- Properly syntax-highlight rem:date time
- *(settings)* Move "Manage calendars" right below the connexion settings (Android & GUI)

### ⚙️ Miscellaneous Tasks

- Rm strip and debug from Arch packages
## [0.3.12] - 2025-12-24

### 🚀 Features

- *(sort)* Prioritize urgent tasks and make urgency rules configurable (priority and days to overdue).
- *(parser)* Handle escape character

### 🐛 Bug Fixes

- *(android)* Use i32 for token indices to match Kotlin/JVM Int type

### 🚜 Refactor

- *(android)* Unify syntax highlighting with core Rust parser via UniFFI.

### ⚙️ Miscellaneous Tasks

- Remove dead code
## [0.3.11] - 2025-12-24

### 🚜 Refactor

- *(parser)* Improve smart input engine for robust date, recurrence, and metadata parsing. (Fixes bug where short dates were parsed as start dates.)

### 🧪 Testing

- Improve test coverage
## [0.3.10] - 2025-12-24

### 🐛 Bug Fixes

- *(parser)* Correct recurrence parsing, fix highlighting, and add comprehensive README compliance tests

### 📚 Documentation

- Fix README syntax error & minor update
- Add Matrix chatroom to README
## [0.3.9] - 2025-12-23

### 🚀 Features

- *(android)* Improve (multi-words) highlighting, add pull down to refresh, add move in task menu, add description indicator in tasks list
- *(ui)* Add clickable URL/Geo icons and randomized location tab
- *(ui)* Count only active tasks (header)

### 🐛 Bug Fixes

- *(cache)* Add versioning to invalidate stale caches on upgrade
- *(geo)* Allow entering spaced geocoordinates (e.g. geo:53.046880, -121.105042)

### 🎨 Styling

- *(android)* Only show Move if there are multiple calendars
- Add some random icons to the mix, include Android
## [0.3.8] - 2025-12-23

### 🚀 Features

- *(core/ui)* Add locations, URLs, recursive aliases with cycle detection, quoted string support, safer alias syntax (:=), and filter views by location
- *(search)* Implement implicit location search and jump-to-location navigation

### 🐛 Bug Fixes

- *(journal)* Skip ghost pruning for local calendar to prevent data loss
- *(core)* Optimize sync, fix GUI inputs, and improve alias expansion
- *(core)* Resolve timezone and multi-word date parsing bugs

### ⚡ Performance

- Compact journal on sync

### 🎨 Styling

- Add location icons and color
## [0.3.7] - 2025-12-21

### 🚀 Features

- *(ui)* Refine smart input syntax highlighting (different color per type), add (optional) "in" date keyword, set default cutoff to 2 months

### 🐛 Bug Fixes

- *(sync)* Correctly journal offline task moves to prevent duplication
- *(android)* Preserve tag filter and sidebar state on back navigation using rememberSaveable

### 🚜 Refactor

- *(core)* Centralize journal application logic, improve sort consistency, and fix sync race conditions

### 📚 Documentation

- Mention Baikal in README since it has been explicitly tested
## [0.3.6] - 2025-12-21

### 🚀 Features

- *(client)* Add Digest authentication and fix Android SSL

### 📚 Documentation

- *(android)* Published on F-Droid
## [0.3.5] - 2025-12-20

### 🚀 Features

- *(ui)* Decorate @^special statements and #tags in real time in the input bar
- *(android)* Press once to search

### 🐛 Bug Fixes

- *(android)* Default sortMonths = 2 months
- *(android)* Decorate only valid special statements in the smart bar

### 📚 Documentation

- Add suggested CalDAV providers, TOC to the README
## [0.3.4] - 2025-12-19

### 🚀 Features

- *(android)* Improve offline remote calendar handling, show current state of connexion
- *(ux)* Refactor settings for instant save, adjust layout, and enhance Android options

### 🐛 Bug Fixes

- *(sync)* Resolve journal deadlock by handling 412 conflict on task creation

### ⚙️ Miscellaneous Tasks

- *(skip)* Fix overeager app store inclusion in README
## [0.3.3] - 2025-12-19

### 🚀 Features

- *(android)* Add loading state to task save (visual feedback) and handle coroutine cancellation
- *(workflow)* Implement pause/stop states
- *(android)* Implement optimistic UI updates for instant task creation and modification
- *(android)* If no calendars are setup (Local-only) then default sideview to Tags rather than Calendars
- *(android)* Show task duration

### 🐛 Bug Fixes

- Resolve infinite sync loop and implement optimistic save with auto-scroll to task in Android
- *(tui)* Fix double flipping logic

### 📚 Documentation

- Update README & TUI help w/ start/stop/pause shortcuts
- Update screenshots to upcoming v0.3.3

### 🎨 Styling

- *(gui)* Make RustyDark the default theme
- *(tui)* Dynamic details height

### ⚙️ Miscellaneous Tasks

- Prepare for release v0.3.3
- Disable signed commit
## [0.3.2] - 2025-12-18

### 🐛 Bug Fixes

- Don't include uniffi/mobile for TUI/GUI desktop builds
- *(android)* Replace target_os = "android" with feature = "mobile"

### 💼 Other

- *(android)* Rm i686-linux-android

### 📚 Documentation

- Update README

### ⚙️ Miscellaneous Tasks

- *(android)* Generate static Android version number for F-Droid release
- Auto-generate changelogs (fastlane and CHANGELOG.md), backfill previous ones
- Add Cargo.lock
## [0.3.1] - 2025-12-17

### 🐛 Bug Fixes

- *(android)* Prevent crash on "Show all calendars" toggle on first run by handling missing config file
- *(android)* Prevent sync conflicts by writing post-sync ETag/sequence back to store

### ⚙️ Miscellaneous Tasks

- Prepare for 0.3.1
## [0.3.0] - 2025-12-17

### 🚀 Features

- *(ux)* Unhide and activate default calendar on startup
- *(core)* Implement hierarchical tag filtering and sidebar aggregation
- *(gui)* Retroactively apply new aliases to existing tasks
- *(core)* Support inline alias definition (#a=#b,#c) with retroactive application in TUI and GUI
- *(core)* Implement tag inheritance for child tasks (GUI+TUI) and hide redundant tags in the GUI task list, fix GUI yank button
- *(gui)* Add promote button for child tasks
- *(workflow)* Auto-clear yanked state after linking (child/block) in GUI and TUI
- *(ui)* Implement priority gradient
- Fix alias expansion for sub-categories, hide expanded alias tags in list view
- *(ui)* Display CalDAV calendar colors in TUI and GUI
- *(android)* Implement native Android client using Jetpack Compose and UniFFI
- *(android)* Polish UI with NerdFonts, add calendar selection, and automate asset copying
- *(android)* Implement sidebar tabs (Calendars/Tags), advanced search, and task hierarchy
- *(android)* Optimize startup with optimistic caching, fix tag layout, add back navigation, and implement task action menu
- *(android)* Compact UI layout, custom state checkbox with (currently wrong) calendar colors, blocked-by details, and expanded action menu
- *(android)* Align UI styling with desktop (calendar colors, state backgrounds, priority text) and fix icon alignment
- *(android)* Streamline task creation and editing workflow
- *(android)* Add an arrow_right / isolate button next to each calendar
- *(gui)* Refine task row layout for title and tags
- *(android)* Auto-scroll to newly created task, tag jumping, migration tool, write calendar color
- *(android)* Add help screen (under settings)
- *(tui)* Add auto-jump on create, fix search focus, wrap long titles, reduce sidebar/list ratio
- *(gui)* Improve search UX, task row layout, and add auto-scroll
- *(gui)* Add keyboard shortcuts for focusing input fields ("/" to search, "a" for smart input)

### 🐛 Bug Fixes

- Allow starting newly created tasks
- *(store)* Ensure index update on recurring task creation and network sync
- *(core)* Prevent data loss by routing alias updates through journal instead of direct cache overwrite
- *(core)* Fail loudly on corrupted local storage instead of overwriting with empty state
- *(android)* Align play icon, implement disabled calendars in settings, and resolve kotlin deprecation warnings
- *(core)* Prevent data loss by correcting relation parsing and sync ETag propagation
- *(android)* Implement full sync on connect/refresh
- *(core)* Fix Android locking, sync consistency, and model logic
- *(client)* Prevent data loss by verifying journal queue head identity before removal
- *(mobile)* Resolve lifecycle, timezone, and data safety issues
- *(Android)* Fix build
- *(core)* Resolve persistent ghost tasks by forcing sync on empty ETags
- *(core)* Recycle recurring tasks on completion to prevent duplication
- *(ci)* Downgrade artifact actions to v3 for forgejo compatibility
- *(ci)* Grant builder user permissions for AUR generation
- *(android)* Correct kotlin dsl syntax for signing config
- *(android)* Add R8 rules for JNA/UniFFI
- *(ci)* Use absolute path for keystore to fix signing

### 💼 Other

- *(release)* Add signed Android build pipeline and prepare for v0.3.0
- *(refactor)* Centralize release logic in arch container and build in parallel

### 🚜 Refactor

- *(core)* Deduplicate task logic and centralize path resolution
- *(gui&core)* Restore edit functionality and optimize store lookups
- *(android)* Split UI into submodules and implement task relationships

### 📚 Documentation

- Add support options and improve help
- Improve TUI help
- Add Android screenshot

### 🎨 Styling

- Convert UI text and documentation from title case to normal case capitalization
- *(android)* Modify header with active calendar info, compact tag list layout, and add sidebar footer logo
- *(gui)* Highlight task on hover, display details on click
- *(android)* Reduce space between tasks, highlight current task, allow long press for more actions
- *(android)* Dark background icon
- *(gui)* Make recurrence_icon gray
- *(gui)* Implement theme switcher with custom 'Rusty Dark' option
- *(gui)* Rusty Dark: make selector yellow-amber instead of default blue
- FeatureGraphic v1
- FeatureGraphic v2

### 🧪 Testing

- *(model)* Add unit tests for ICS relation parsing and case-insensitivity
- *(sync)* Add sync safety and concurrency tests

### ⚙️ Miscellaneous Tasks

- *(android)* Update versions
- Update licenses
- Fastlane stuff for Android release
- *(android)* Update gradle to 9.2, build apk in next release
## [0.2.9] - 2025-12-08

### 🚀 Features

- *(sync)* Preserve recurring task exceptions written by other clients
- *(gui)* Click on tag jumps to it
- *(gui)* Help on hover

### 💼 Other

- *(forgejo)* Build once for different Linux releases

### ⚡ Performance

- *(sync)* Optimize VTODO parsing and exception preservation to speedup startup from empty cache

### 🎨 Styling

- *(gui)* Always align tags to the right and try to share a line with the title
- *(gui)* Switch calendar highlight from blue to amber
- *(gui)* (deterministically) randomize tag color
- *(gui)* Switch Calendars/Tags header from blue to amber
- *(gui)* Move logo/icon to the sidebar when space permits

### ⚙️ Miscellaneous Tasks

- Switch to iced 0.14.0 (dev->release)
## [0.2.8] - 2025-12-08

### 🚀 Features

- *(ui)* Implement smart tag navigation, search result jumping, and implicit tag matching
- *(sync)* Implement safe 3-way merge for 412 conflicts to reduce duplicate tasks
- *(core)* Safe unmapped property handling
- *(gui)* Implement optimistic cache loading for instant startup

### 🐛 Bug Fixes

- *(gui)* Reset child creation mode when unlinking/canceling the parent reference
- *(tui)* Use default color for default text for white bg terminals compatibility
- *(core)* Optimize unmapped property parsing and ensure backward compatibility

### 📚 Documentation

- *(readme)* Mentian Mint

### 🎨 Styling

- *(gui)* "select" active task

### ⚙️ Miscellaneous Tasks

- Update CHANGELOG
## [0.2.7] - 2025-12-06

### 🚀 Features

- *(ui)* Display active task count next to each tag in GUI and TUI sidebars
- *(core)* Implement Start Date (DTSTART) with smart input parsing, sorting, and recurrence compatibility
- *(tui)* Implement PageUp/PageDown scrolling for sidebar lists
- *(tui)* Re-use '*' keybinding to clear all selected tags in tags view
- *(gui)* Add 'Clear All Tags' button to sidebar
- *(GUI)* Add help screen, use icons for help and settings
- *(gui)* Implement custom draggable and resizable client-side decorations
- *(gui)* Make the entire window header draggable

### 🐛 Bug Fixes

- *(tui)* Enable cursor movement in task creation input field
- *(gui)* Swap delete/cancel icon positions and adjust icons padding to prevent cropping

### 🚜 Refactor

- *(gui)* Decompose monolithic update logic into domain-specific modules
- *(gui)* Upgrade to iced 0.14-dev for native window resizing support

### 📚 Documentation

- Add icon to README

### 🎨 Styling

- *(tui)* Improve highlight contrast and right-align tags for readability
- Update logo (nerd-fonts cat -> Font Awesome, CC-BY-SA-4.0, license in LICENSES/nerd-fonts)
- Cleanup new logo
- Fix cropped cat outline
- *(gui)* Use ghost buttons for task actions and highlight destructive operations
- *(gui)* Add padding right of scroll bar to separate it from resizing
- *(gui)* Reduce vertical spacing between header and task list
- *(gui)* Reduce spacing between input bar and 1st task

### ⚙️ Miscellaneous Tasks

- Fix Cargo.toml (too many keywords)
## [0.2.5] - 2025-12-04

### 🚀 Features

- *(workflow)* Streamline child task creation from parent in GUI and TUI
- *(tui)* Add toggleable, dynamic, and comprehensive help screen
- *(ui)* Implement auto-jump to new tasks (TUI & GUI) and better scrollable logic
- *(GUI)* Tab between fields in the settings window

### 🚜 Refactor

- Split model, client, and gui view into granular submodules
- Modularize TUI logic into network actor and event handlers
- *(core)* Decouple search matching logic from store to model domain

### 🎨 Styling

- *(GUI)* Allow main content area to expand with window width
## [0.2.4] - 2025-12-03

### 🚀 Features

- *(core)* Implement robust file locking with fs2, atomic journal processing, and isolated tests to prevent data corruption
- *(ui)* Enable multiline task descriptions in GUI and TUI (Alt+Enter), fix visual corruption in TUI, and propagate sync errors

### 💼 Other

- *(release)* Add cmake and nasm to fix windows cross-compilation and fix shell script syntax

### 📚 Documentation

- Move main mirror from github to codeberg
## [0.2.3] - 2025-12-01

### 🚀 Features

- *(core)* Implement layered calendars, disabled state, and robust tui visibility toggles

### 🐛 Bug Fixes

- *(gui)* Add close button to error banner and clear on success
- *(sync)* Implement safe conflict resolution (copy on 412), atomic file writes, and atomic move operations
- *(gui)* Preserve active calendar on refresh, always inject local calendar, and show duration metadata for untagged tasks
- *(model)* Treat no priority as implied normal priority (5) for sorting

### 🚜 Refactor

- *(sync)* Implement CTag caching, optimize fetch, and fix journal atomicity bugs

### ⚡ Performance

- *(net)* Constrain concurrent calendar fetches to 4 to prevent server overload
- *(core)* Implement bounded concurrency and delta sync for task fetching

### ⚙️ Miscellaneous Tasks

- Add licenses
## [0.2.2] - 2025-11-29

### 🐛 Bug Fixes

- *(sync)* Handle 412 Precondition Failed by refreshing ETag and retrying

### 🎨 Styling

- [GUI] align tags with titles

### ⚙️ Miscellaneous Tasks

- Update changelog
## [0.2.1] - 2025-11-29

### 🚀 Features

- *(security)* Implement secure TLS with insecure toggle and improve connection UX
- *(config)* Add setting to hide specific calendars from view
- *(core)* Implement moving tasks between calendars in GUI and TUI
- *(core)* Introduce a local-only calendar with an option to migrate tasks to a CalDAV server
- *(journaling)* Implement offline task queue and UI indicators
- *(gui)* Embed Symbols Nerd Font, iconify UI and compact task-row layout

### 📚 Documentation

- Replace #urgent with !<4 in Advanced search example
- Installation instructions (Arch, deb, Windows, generic-Linux, Rust crate)
- Update README

### 🎨 Styling

- *(gui)* Overhaul task row with a space-saving layout

### ⚙️ Miscellaneous Tasks

- Auto-add changelog to release notes
## [0.2.0] - 2025-11-27

### 💼 Other

- Initial implementation of ongoing & canceled tasks (Need custom checkboxes)
- Custom checkmark icons (V,>,X)
- Implement GTD workflow and advanced search parser
- Lint
- Lint
- More linting and update screenshots for next release

### 🎨 UI/UX Improvements

- [TUI] Show [E]dit description in help bar
- [TUI] Refresh on error and add refresh key
- [GUI] add remove dependency button(s) in the task description

### ⚙️ Miscellaneous Tasks

- Automate changelog with git-cliff
## [0.1.9] - 2025-11-26

### 💼 Other

- Update funding sources in FUNDING.yml
- Mention sorting
- Preparing for crate release
- Preparing for crate release
- Default to True
- Set cutoff date s.t. timed tasks are not always on top (default: 6-months). Add scroll wheel in GUI settings.
- Tags were saved with comma / not fully compatible w/ other clients
- Change hide_completed_in_tags setting to hide_fully_completed_tags (i.e. hide the tags, not the tasks within)

### 🎨 UI/UX Improvements

- [GUI] remove "<" and ">" buttons (replaced w/ Link functionality)
## [0.1.7] - 2025-11-25

### 💼 Other

- Rename GUI window
- Attempt Windows build (in next release)
- Groundwork to support RFC 9253 (DEPENDS-ON) in model
- Support RFC 9253 (DEPENDS-ON) in both TUI and GUI, and improve children dependency handling
- Add options=('!lto') to Arch PKGBUILD (fix issues when lto is enabled in makepkg.conf)
- Support aliases (set in the config file and/or in the GUI settings)
- Add subtitle
- Manually allow multiple RELATED-TO fields (not supported by icalendar library)

### 📚 Documentation

- Mention categories

### 🎨 UI/UX Improvements

- [TUI] add space after [ ]
- [TUI] support RFC 9253 (DEPENDS-ON)
- [GUI] set window name in Linux only (fix Windows build?)

### 🧪 Testing

- Add unit tests
## [0.1.6] - 2025-11-24

### 💼 Other

- Rm warning
- Add icon, replace milk w/ cat food
- [README] add screenshots
- [README] add screenshots
- [README] use raw Wikimedia Commons URL for screenshots; gitlab does not support redirects
- Add cfait-git Arch PKGBUILD
- Uncomment icon
- Fix missing icon in opened application
- Refactor GUI, add support for #categories
- Refactor TUI
- Fix hide completed tasks in tab view, fix GUI save settings
- Fix bug where completed tags remained selected but invisible / hiding all tasks. Add uncategorized tag
- Fix TUI build error on CI, update screenshots

### 🎨 UI/UX Improvements

- [GUI] add Tags (categories) view (pulling from all calendars), add settings to hide completed tasks
- [TUI] Browse by category/tags, restore cache
- [GUI] fix cutoff tags AND/OR text

### 🧪 Testing

- Add unit tests
## [0.1.5] - 2025-11-22

### 💼 Other

- Fix github release
- Optimize binary size
- Add onboarding prompt
- Rename fairouille->cfait, automate Arch Linux PKGBUILD
- Add .deb release

### 🎨 UI/UX Improvements

- [TUI] respond to --help
## [0.1.4] - 2025-11-22

### 💼 Other

- Add license file, bump version
- Add Arch Linux PKGBUILD
- Rustache -> ferouille
- Rustache -> ferouille
## [0.1.3] - 2025-11-22

### 💼 Other

- Add recurrence support, recurrence symbol, and expand relative dates
- Add caching (fast inter-calendar switching)

### 🧪 Testing

- Add unit tests to model.rs
## [0.1.2] - 2025-11-21

### 💼 Other

- Allow viewing + editing description in GUI + TUI
- Bump version up to 0.1.2

### 🎨 UI/UX Improvements

- [GUI] Add priority / subtask / edit / delete buttons
- [GUI] show tasks description
## [0.1.1] - 2025-11-21

### 💼 Other

- Initial commit (working TUI with create/add/complete/delete, sorted by date+priorities
- Add multiple calendars support (from the same server)
- Add README
- Rename to rustache
- Add edit support
- Support moving cursor
- Prep for GUI
- Basic GUI (single-calendar)
- Update README

### 🎨 UI/UX Improvements

- [TUI] add scrolling
- [GUI] multi-calendar support
- [GUI] sub-tasks support
- [TUI] sub-tasks support
- [GUI] search function
- [GUI] show date. Bump to version 0.1.1
