// SPDX-License-Identifier: GPL-3.0-or-later
// File: src/tui/palette.rs
/* Semantic color roles for the TUI.
 *
 * Every color the TUI renders goes through this palette, so a theme can be
 * swapped by changing one value per role instead of hunting hardcoded ANSI
 * constants through the view layer.
 *
 * `TuiPalette::from_theme` maps an `AppTheme` onto the roles. Themes with
 * dedicated data start with their own submodule (currently only
 * `palette::catppuccin`); everything else falls back to the historical
 * generic values — ANSI colors on dark backgrounds, hand-tuned RGB values on
 * light ones — which keeps rendering identical to the pre-palette
 * implementation.
 *
 * Colors shared with other clients (tag colors, priority colors, collection
 * colors) intentionally stay in `color_utils` / the data model and are not
 * part of this palette.
 */

mod catppuccin;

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

    // --- background ---
    /// The theme's background color. Used as the blend target when fading
    /// completed rows; it is not painted by the TUI itself (the terminal
    /// provides the background). Generic themes cannot know the terminal's
    /// actual background, so dark assumes black and light assumes white.
    pub bg: Color,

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
        if let Some(palette) = catppuccin::from_theme(theme) {
            return palette;
        }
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
            bg: Color::Rgb(0, 0, 0),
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
            gray: Color::Rgb(90, 90, 90),
            white: Color::White,
            on_bright_fg: Color::Black,
            bg: Color::Rgb(255, 255, 255),
            accent: Color::Rgb(200, 100, 0),
            heading: Color::Rgb(40, 80, 180),
            link: Color::Blue,
            code: Color::Rgb(150, 100, 0),
            fence: Color::Rgb(0, 120, 0),
            location: Color::Rgb(150, 0, 150),
            location_row: Color::Rgb(180, 100, 0),
            due: Color::Rgb(150, 0, 150),
            desc_header: Color::Blue,
            status: Color::Rgb(200, 100, 0),
            help_section: Color::Rgb(200, 100, 0),
            help_tab_fg: Color::White,
            success: Color::Green,
            warning: Color::Rgb(140, 110, 0),
            danger: Color::Rgb(180, 0, 0),
            danger_light: Color::Rgb(190, 70, 70),
            magenta: Color::Rgb(150, 0, 150),
            cyan: Color::Rgb(0, 110, 110),
            blue: Color::Blue,
            light_magenta: Color::Rgb(160, 50, 140),
            relation: Color::Rgb(40, 90, 190),
            dependency: Color::Rgb(229, 152, 52),
            note: Color::Rgb(128, 128, 128),
            search_hit_bg: Color::Yellow,
            input_create: Color::Rgb(180, 100, 0),
            input_create_child: Color::Rgb(200, 150, 0),
            select_bg: Color::Rgb(255, 200, 100),
            task_select_bg: Color::Rgb(255, 200, 100),
        }
    }

    /// Fade a color toward the theme background ([`Self::bg`]): 75% of the
    /// color blended over the background approximates 75% opacity. Named
    /// colors are converted to their xterm RGB equivalents first; unknown
    /// variants pass through unchanged.
    ///
    /// On dark themes the background is assumed black, which reproduces the
    /// historical "scale RGB by 0.75" behaviour exactly; on light themes it
    /// fades toward white so completed rows recede instead of darkening and
    /// becoming more prominent.
    pub fn dim(&self, color: Color) -> Color {
        let fg = match color {
            Color::Rgb(r, g, b) => (r, g, b),
            Color::DarkGray => (105, 105, 105),
            Color::Red => (255, 0, 0),
            Color::Yellow => (255, 255, 0),
            Color::White => (255, 255, 255),
            other => return other,
        };
        let bg = match self.bg {
            Color::Rgb(r, g, b) => (r, g, b),
            _ => (0, 0, 0),
        };
        let blend = |f: u8, b: u8| (f as f32 * 0.75 + b as f32 * 0.25) as u8;
        Color::Rgb(blend(fg.0, bg.0), blend(fg.1, bg.1), blend(fg.2, bg.2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_themes_keep_their_historical_fallbacks() {
        assert_eq!(
            TuiPalette::from_theme(AppTheme::RustyDark).accent,
            Color::Yellow
        );
        assert_eq!(
            TuiPalette::from_theme(AppTheme::Light).accent,
            Color::Rgb(200, 100, 0)
        );
    }

    #[test]
    fn completed_rows_fade_toward_the_flavor_background() {
        let mocha = TuiPalette::from_theme(AppTheme::CatppuccinMocha);
        let faded = mocha.dim(Color::Rgb(255, 255, 255));
        // Toward Mocha's base (#1e1e2e), not toward black: every channel
        // stays above the pure "scale by 0.75" result of 191.
        assert!(
            matches!(faded, Color::Rgb(r, g, b) if r > 191 && g > 191 && b > 191),
            "expected a blend toward the base, got {faded:?}"
        );

        let latte = TuiPalette::from_theme(AppTheme::CatppuccinLatte);
        let faded = latte.dim(Color::Rgb(100, 100, 100));
        // On light themes the row must get lighter, not darker.
        assert!(
            matches!(faded, Color::Rgb(r, ..) if r > 100),
            "expected a blend toward white, got {faded:?}"
        );
    }
}
