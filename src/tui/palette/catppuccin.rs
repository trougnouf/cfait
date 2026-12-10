// SPDX-License-Identifier: GPL-3.0-or-later
// File: src/tui/palette/catppuccin.rs
/* Catppuccin flavor data for the TUI palette.
 *
 * The four official flavors (<https://catppuccin.com>) mapped onto the
 * semantic roles defined in `super::TuiPalette`. Dark flavors use the
 * official hexes directly; Latte accents whose contrast against the light
 * `base` falls below WCAG AA are darkened along the same hue via `ink`.
 */

use super::TuiPalette;
use crate::config::AppTheme;
use ratatui::style::Color;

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

/// Build the Catppuccin palette for `theme`, or `None` when the theme is
/// not one of the four flavors.
pub(super) fn from_theme(theme: AppTheme) -> Option<TuiPalette> {
    match theme {
        AppTheme::CatppuccinLatte => Some(latte()),
        AppTheme::CatppuccinMocha => Some(dark(&MOCHA)),
        AppTheme::CatppuccinMacchiato => Some(dark(&MACCHIATO)),
        AppTheme::CatppuccinFrappe => Some(dark(&FRAPPE)),
        _ => None,
    }
}

fn dark(f: &Flavor) -> TuiPalette {
    TuiPalette {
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

fn latte() -> TuiPalette {
    let f = &LATTE;
    TuiPalette {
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
    fn latte_priority_colors_meet_wcag_aa_against_base() {
        // The priority ramp lives in color_utils (shared with the GUI);
        // tie its light branch to Latte's base here, since that is the
        // light flavor the TUI ships data for.
        let base = rgb(LATTE.base);
        for priority in 1..=9 {
            let (r, g, b) = crate::color_utils::get_priority_rgb(priority, false);
            let c = contrast(
                Color::Rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8),
                base,
            );
            assert!(
                c >= 4.5,
                "latte priority !{priority} contrast is {c:.2}, need >= 4.5"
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
    }
}
