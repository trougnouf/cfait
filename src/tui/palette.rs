// SPDX-License-Identifier: GPL-3.0-or-later
// File: src/tui/palette.rs
/* Semantic color roles for the TUI.
 *
 * Every color the TUI renders goes through this palette, so a theme can be
 * swapped by changing one value per role instead of hunting hardcoded ANSI
 * constants through the view layer.
 *
 * `TuiPalette::from_theme` maps an `AppTheme` onto the roles. Themes without
 * an explicit palette fall back to the historical generic values — ANSI
 * colors on dark backgrounds, hand-tuned RGB values on light ones — which
 * keeps rendering identical to the pre-palette implementation.
 *
 * Colors shared with other clients (tag colors, priority colors, collection
 * colors) intentionally stay in `color_utils` / the data model and are not
 * part of this palette.
 */

use crate::config::AppTheme;
use ratatui::style::Color;

#[derive(Debug, Clone)]
pub struct TuiPalette {
    /// Whether the theme reads as dark. Used by logic that stays outside the
    /// palette (deterministic tag colors, priority color ramps).
    pub is_dark: bool,

    // --- core text ---
    /// Default text (the terminal's own foreground).
    pub text: Color,
    /// Faded/secondary text: metadata, quotes, muted rows.
    pub muted: Color,
    /// Plain gray text: calendar days, descriptions.
    pub gray: Color,
    /// Solid white text on a colored background.
    pub white: Color,
    /// Foreground on a bright/highlighted background (selections, search hits).
    pub on_bright_fg: Color,

    // --- accents ---
    /// Focused borders, active tabs, tree indicators, popup frames.
    pub accent: Color,
    /// Markdown headings.
    pub heading: Color,
    /// Links, expand/collapse rows, goal and filter tokens.
    pub link: Color,
    /// Inline code and markdown list bullets.
    pub code: Color,
    /// Fenced code blocks.
    pub fence: Color,
    /// `@@` location prefix and location tokens.
    pub location: Color,
    /// Right-aligned location column on task rows.
    pub location_row: Color,
    /// Due dates plus geo/url metadata on task rows.
    pub due: Color,
    /// Headers inside inline descriptions.
    pub desc_header: Color,
    /// Status line message.
    pub status: Color,
    /// Help modal section titles.
    pub help_section: Color,
    /// Foreground of the active help tab.
    pub help_tab_fg: Color,

    // --- status roles ---
    /// Goal bars, search-OK, start-date and parent tokens.
    pub success: Color,
    /// Due-tally, goal bars in progress, session input modes.
    pub warning: Color,
    /// Errors: overdue, empty-filter borders, search misses.
    pub danger: Color,
    /// Softer alerts: unsynced badge, pins, alarms, reminders.
    pub danger_light: Color,
    /// Recurrence, operator, calendar tokens.
    pub magenta: Color,
    /// Journal collection chips and tree-edit mode.
    pub cyan: Color,
    /// Details border, today marker, description-edit mode.
    pub blue: Color,
    /// Support card title in the About tab.
    pub light_magenta: Color,
    /// Relationship tokens.
    pub relation: Color,
    /// `dep:` tokens.
    pub dependency: Color,
    /// `note:` tokens.
    pub note: Color,
    /// Background of search-match highlights.
    pub search_hit_bg: Color,

    // --- input modes ---
    /// Create/default input mode.
    pub input_create: Color,
    /// Create-child input mode.
    pub input_create_child: Color,

    // --- selection ---
    /// Selected row in suggestion/action popups.
    pub select_bg: Color,
    /// Selected task row in the main list.
    pub task_select_bg: Color,
}

impl TuiPalette {
    pub fn from_theme(theme: AppTheme) -> Self {
        if theme.is_dark() {
            Self::generic_dark()
        } else {
            Self::generic_light()
        }
    }

    /// Historical values for dark themes: plain ANSI colors.
    fn generic_dark() -> Self {
        Self {
            is_dark: true,
            text: Color::Reset,
            muted: Color::DarkGray,
            gray: Color::Gray,
            white: Color::White,
            on_bright_fg: Color::Black,
            accent: Color::Yellow,
            heading: Color::Blue,
            link: Color::Cyan,
            code: Color::Yellow,
            fence: Color::Green,
            location: Color::LightCyan,
            location_row: Color::Yellow,
            due: Color::LightBlue,
            desc_header: Color::LightBlue,
            status: Color::Cyan,
            help_section: Color::LightCyan,
            help_tab_fg: Color::Black,
            success: Color::Green,
            warning: Color::Yellow,
            danger: Color::Red,
            danger_light: Color::LightRed,
            magenta: Color::Magenta,
            cyan: Color::Cyan,
            blue: Color::Blue,
            light_magenta: Color::LightMagenta,
            relation: Color::LightBlue,
            dependency: Color::Rgb(229, 152, 52),
            note: Color::Rgb(128, 128, 128),
            search_hit_bg: Color::Yellow,
            input_create: Color::Yellow,
            input_create_child: Color::LightYellow,
            select_bg: Color::Blue,
            task_select_bg: Color::Green,
        }
    }

    /// Historical values for light themes: the hand-tuned RGB fallbacks that
    /// replaced the ANSI colors which assume a dark background.
    fn generic_light() -> Self {
        Self {
            is_dark: false,
            text: Color::Reset,
            muted: Color::DarkGray,
            gray: Color::Gray,
            white: Color::White,
            on_bright_fg: Color::Black,
            accent: Color::Rgb(200, 100, 0),
            heading: Color::Rgb(150, 50, 50),
            link: Color::Blue,
            code: Color::Rgb(150, 100, 0),
            fence: Color::Rgb(0, 120, 0),
            location: Color::Magenta,
            location_row: Color::Rgb(180, 100, 0),
            due: Color::Magenta,
            desc_header: Color::Blue,
            status: Color::Rgb(200, 100, 0),
            help_section: Color::Rgb(200, 100, 0),
            help_tab_fg: Color::White,
            success: Color::Green,
            warning: Color::Yellow,
            danger: Color::Red,
            danger_light: Color::LightRed,
            magenta: Color::Magenta,
            cyan: Color::Cyan,
            blue: Color::Blue,
            light_magenta: Color::LightMagenta,
            relation: Color::LightBlue,
            dependency: Color::Rgb(229, 152, 52),
            note: Color::Rgb(128, 128, 128),
            search_hit_bg: Color::Yellow,
            input_create: Color::Rgb(180, 100, 0),
            input_create_child: Color::Rgb(200, 150, 0),
            select_bg: Color::Rgb(255, 200, 100),
            task_select_bg: Color::Rgb(255, 200, 100),
        }
    }
}
