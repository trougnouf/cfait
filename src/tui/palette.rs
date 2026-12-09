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

/// The subset of a Catppuccin flavor the TUI maps onto palette roles.
/// Values are the official palette hexes from <https://catppuccin.com>.
struct Flavor {
    base: [u8; 3],
    crust: [u8; 3],
    text: [u8; 3],
    subtext1: [u8; 3],
    overlay0: [u8; 3],
    overlay1: [u8; 3],
    mauve: [u8; 3],
    red: [u8; 3],
    maroon: [u8; 3],
    peach: [u8; 3],
    yellow: [u8; 3],
    green: [u8; 3],
    teal: [u8; 3],
    sky: [u8; 3],
    blue: [u8; 3],
    pink: [u8; 3],
}

const MOCHA: Flavor = Flavor {
    base: [0x1e, 0x1e, 0x2e],
    crust: [0x11, 0x11, 0x1b],
    text: [0xcd, 0xd6, 0xf4],
    subtext1: [0xba, 0xc2, 0xde],
    overlay0: [0x6c, 0x70, 0x86],
    overlay1: [0x7f, 0x84, 0x9c],
    mauve: [0xcb, 0xa6, 0xf7],
    red: [0xf3, 0x8b, 0xa8],
    maroon: [0xeb, 0xa0, 0xac],
    peach: [0xfa, 0xb3, 0x87],
    yellow: [0xf9, 0xe2, 0xaf],
    green: [0xa6, 0xe3, 0xa1],
    teal: [0x94, 0xe2, 0xd5],
    sky: [0x89, 0xdc, 0xeb],
    blue: [0x89, 0xb4, 0xfa],
    pink: [0xf5, 0xc2, 0xe7],
};

const MACCHIATO: Flavor = Flavor {
    base: [0x24, 0x27, 0x3a],
    crust: [0x18, 0x19, 0x26],
    text: [0xca, 0xd3, 0xf5],
    subtext1: [0xb8, 0xc0, 0xe0],
    overlay0: [0x6e, 0x73, 0x8d],
    overlay1: [0x80, 0x87, 0xa2],
    mauve: [0xc6, 0xa0, 0xf6],
    red: [0xed, 0x87, 0x96],
    maroon: [0xee, 0x99, 0xa0],
    peach: [0xf5, 0xa9, 0x7f],
    yellow: [0xee, 0xd4, 0x9f],
    green: [0xa6, 0xda, 0x95],
    teal: [0x8b, 0xd5, 0xca],
    sky: [0x91, 0xd7, 0xe3],
    blue: [0x74, 0xc7, 0xec],
    pink: [0xf5, 0xbd, 0xe6],
};

const FRAPPE: Flavor = Flavor {
    base: [0x30, 0x34, 0x46],
    crust: [0x23, 0x26, 0x34],
    text: [0xc6, 0xd0, 0xf5],
    subtext1: [0xb5, 0xbf, 0xe2],
    overlay0: [0x73, 0x79, 0x94],
    overlay1: [0x83, 0x8b, 0xa7],
    mauve: [0xca, 0x9e, 0xe6],
    red: [0xe7, 0x82, 0x84],
    maroon: [0xea, 0x99, 0x9c],
    peach: [0xef, 0x9f, 0x76],
    yellow: [0xe5, 0xc8, 0x90],
    green: [0xa6, 0xd1, 0x89],
    teal: [0x81, 0xc8, 0xbe],
    sky: [0x99, 0xd1, 0xdb],
    blue: [0x8c, 0xaa, 0xee],
    pink: [0xf4, 0xb8, 0xe4],
};

const LATTE: Flavor = Flavor {
    base: [0xef, 0xf1, 0xf5],
    crust: [0xdc, 0xe0, 0xe8],
    text: [0x4c, 0x4f, 0x69],
    subtext1: [0x5c, 0x5f, 0x77],
    overlay0: [0x9c, 0xa0, 0xb0],
    overlay1: [0x8c, 0x8f, 0xa1],
    mauve: [0x88, 0x39, 0xef],
    red: [0xd2, 0x0f, 0x39],
    maroon: [0xe6, 0x45, 0x53],
    peach: [0xfe, 0x64, 0x0b],
    yellow: [0xdf, 0x8e, 0x1d],
    green: [0x40, 0xa0, 0x2b],
    teal: [0x17, 0x92, 0x99],
    sky: [0x04, 0xa5, 0xe5],
    blue: [0x1e, 0x66, 0xf5],
    pink: [0xea, 0x76, 0xcb],
};

fn rgb(c: [u8; 3]) -> Color {
    Color::Rgb(c[0], c[1], c[2])
}

/// Darken a color to 65% of each sRGB channel.
///
/// Latte accents whose official value does not reach 4.5:1 against Latte's
/// light `base` (yellow, peach, green, pink, teal, sky, maroon) are darkened
/// along their own hue instead — the same "ink beside accent" approach the
/// Catppuccin ports use for text on light backgrounds. The factor matches the
/// fading math already used for completed rows.
fn ink(c: [u8; 3]) -> Color {
    Color::Rgb(
        (c[0] as f32 * 0.65) as u8,
        (c[1] as f32 * 0.65) as u8,
        (c[2] as f32 * 0.65) as u8,
    )
}

impl TuiPalette {
    pub fn from_theme(theme: AppTheme) -> Self {
        match theme {
            AppTheme::CatppuccinLatte => Self::catppuccin_latte(),
            AppTheme::CatppuccinMocha => Self::catppuccin_dark(&MOCHA),
            AppTheme::CatppuccinMacchiato => Self::catppuccin_dark(&MACCHIATO),
            AppTheme::CatppuccinFrappe => Self::catppuccin_dark(&FRAPPE),
            other if other.is_dark() => Self::generic_dark(),
            _ => Self::generic_light(),
        }
    }

    fn catppuccin_dark(f: &Flavor) -> Self {
        Self {
            is_dark: true,
            text: rgb(f.text),
            muted: rgb(f.overlay0),
            gray: rgb(f.overlay1),
            white: rgb(f.crust),
            on_bright_fg: rgb(f.crust),
            bg: rgb(f.base),
            accent: rgb(f.mauve),
            heading: rgb(f.blue),
            link: rgb(f.teal),
            code: rgb(f.yellow),
            fence: rgb(f.green),
            location: rgb(f.sky),
            location_row: rgb(f.yellow),
            due: rgb(f.blue),
            desc_header: rgb(f.blue),
            status: rgb(f.teal),
            help_section: rgb(f.sky),
            help_tab_fg: rgb(f.crust),
            success: rgb(f.green),
            warning: rgb(f.yellow),
            danger: rgb(f.red),
            danger_light: rgb(f.maroon),
            magenta: rgb(f.pink),
            cyan: rgb(f.teal),
            blue: rgb(f.blue),
            light_magenta: rgb(f.pink),
            relation: rgb(f.blue),
            dependency: rgb(f.peach),
            note: rgb(f.overlay1),
            search_hit_bg: rgb(f.yellow),
            input_create: rgb(f.yellow),
            input_create_child: rgb(f.yellow),
            select_bg: rgb(f.blue),
            task_select_bg: rgb(f.green),
        }
    }

    fn catppuccin_latte() -> Self {
        let f = &LATTE;
        Self {
            is_dark: false,
            text: rgb(f.text),
            muted: rgb(f.subtext1),
            gray: rgb(f.subtext1),
            white: rgb(f.base),
            on_bright_fg: rgb(f.base),
            bg: rgb(f.base),
            accent: rgb(f.mauve),
            heading: ink(f.blue),
            link: ink(f.blue),
            code: ink(f.yellow),
            fence: ink(f.green),
            location: ink(f.pink),
            location_row: ink(f.peach),
            due: ink(f.pink),
            desc_header: ink(f.blue),
            status: ink(f.teal),
            help_section: ink(f.sky),
            help_tab_fg: rgb(f.base),
            success: ink(f.green),
            warning: ink(f.yellow),
            danger: rgb(f.red),
            danger_light: ink(f.maroon),
            magenta: ink(f.pink),
            cyan: ink(f.teal),
            blue: rgb(f.blue),
            light_magenta: ink(f.pink),
            relation: ink(f.blue),
            dependency: ink(f.peach),
            note: rgb(f.subtext1),
            search_hit_bg: ink(f.yellow),
            input_create: ink(f.yellow),
            input_create_child: ink(f.yellow),
            select_bg: rgb(f.blue),
            task_select_bg: rgb(f.blue),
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

    /// WCAG relative luminance for an sRGB color.
    fn luminance(c: Color) -> f32 {
        let Color::Rgb(r, g, b) = c else {
            return 0.0;
        };
        let channel = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let (hi, lo) = (luminance(a), luminance(b));
        (hi.max(lo) + 0.05) / (hi.min(lo) + 0.05)
    }

    #[test]
    fn latte_text_roles_meet_wcag_aa_against_base() {
        let p = TuiPalette::from_theme(AppTheme::CatppuccinLatte);
        let base = rgb(LATTE.base);
        let roles = [
            ("text", p.text),
            ("muted", p.muted),
            ("gray", p.gray),
            ("accent", p.accent),
            ("heading", p.heading),
            ("link", p.link),
            ("code", p.code),
            ("fence", p.fence),
            ("location", p.location),
            ("location_row", p.location_row),
            ("due", p.due),
            ("desc_header", p.desc_header),
            ("status", p.status),
            ("help_section", p.help_section),
            ("success", p.success),
            ("warning", p.warning),
            ("danger", p.danger),
            ("danger_light", p.danger_light),
            ("magenta", p.magenta),
            ("cyan", p.cyan),
            ("relation", p.relation),
            ("dependency", p.dependency),
            ("note", p.note),
            ("input_create", p.input_create),
            ("light_magenta", p.light_magenta),
        ];
        for (role, color) in roles {
            let c = contrast(color, base);
            assert!(
                c >= 4.5,
                "latte {role} ({color:?}) contrast against base is {c:.2}, need >= 4.5"
            );
        }
    }

    #[test]
    fn latte_text_on_highlight_backgrounds_is_readable() {
        let p = TuiPalette::from_theme(AppTheme::CatppuccinLatte);
        // Selections, search hits and the help tab are bold or large UI
        // elements: AA large-text/graphical bar of 4.0.
        let on_colors = [
            ("on select", p.on_bright_fg, p.select_bg),
            ("on task select", p.on_bright_fg, p.task_select_bg),
            ("on search hit", p.on_bright_fg, p.search_hit_bg),
            ("on help tab", p.help_tab_fg, p.accent),
            ("on blue highlight", p.white, p.blue),
        ];
        for (role, fg, bg) in on_colors {
            let c = contrast(fg, bg);
            assert!(
                c >= 4.0,
                "latte {role} ({fg:?} on {bg:?}) contrast is {c:.2}, need >= 4.0"
            );
        }
    }

    #[test]
    fn catppuccin_flavors_construct_with_the_right_polarity() {
        for (theme, is_dark) in [
            (AppTheme::CatppuccinLatte, false),
            (AppTheme::CatppuccinMocha, true),
            (AppTheme::CatppuccinMacchiato, true),
            (AppTheme::CatppuccinFrappe, true),
        ] {
            let p = TuiPalette::from_theme(theme);
            assert_eq!(p.is_dark, is_dark, "{theme:?}");
        }
        // Generic themes keep their historical fallbacks.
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
