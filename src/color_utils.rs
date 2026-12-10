// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/color_utils.rs

// Utilities for generating deterministic colors from strings.
// This file provides HSL-based color generation and priority color mappings.
// It intentionally has NO dependencies on iced or other GUI crates so it can be
// used from non-GUI code (TUI, core logic, tests, etc).

use std::hash::{Hash, Hasher};

/// Generates a deterministic tag color tuple (r, g, b) in [0.0, 1.0] range,
/// adapted to the app theme so it stays readable on both light and dark backgrounds.
pub fn generate_tag_color(tag: &str, is_dark_theme: bool) -> (f32, f32, f32) {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    tag.hash(&mut hasher);
    let hash = hasher.finish();

    // Hue: 0-360 degrees
    let h = (hash % 360) as f32;

    let hash_s = hash >> 16;
    let hash_l = hash >> 32;

    let (s, mut l) = if is_dark_theme {
        (
            0.40 + ((hash_s % 51) as f32 / 100.0),
            0.65 + ((hash_l % 26) as f32 / 100.0), // 0.65 - 0.90
        )
    } else {
        (
            0.60 + ((hash_s % 41) as f32 / 100.0), // slightly more saturation for light bg
            0.25 + ((hash_l % 26) as f32 / 100.0), // 0.25 - 0.50 for light bg
        )
    };

    let mut rgb = hsl_to_rgb(h, s, l);
    if !is_dark_theme {
        // Bright hues (yellow, green, cyan) stay bright at any lightness and
        // wash out on light backgrounds, so darken until the color's luminance
        // keeps at least ~3:1 contrast against the lightest app themes.
        while rel_luminance(rgb) > 0.22 && l > 0.10 {
            l -= 0.01;
            rgb = hsl_to_rgb(h, s, l);
        }
    }
    rgb
}

/// Relative luminance per WCAG, for sRGB components in [0.0, 1.0].
fn rel_luminance((r, g, b): (f32, f32, f32)) -> f32 {
    let channel = |v: f32| {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

/// Helper: HSL to RGB conversion
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    // Implementation based on standard HSL->RGB conversion
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r1, g1, b1) = if (0.0..60.0).contains(&h) {
        (c, x, 0.0)
    } else if (60.0..120.0).contains(&h) {
        (x, c, 0.0)
    } else if (120.0..180.0).contains(&h) {
        (0.0, c, x)
    } else if (180.0..240.0).contains(&h) {
        (0.0, x, c)
    } else if (240.0..300.0).contains(&h) {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };

    (r1 + m, g1 + m, b1 + m)
}

/// Determines if text on top of this color should be black or white.
/// Input components are expected in [0.0, 1.0] range.
pub fn is_dark(r: f32, g: f32, b: f32) -> bool {
    // Perceptual luminance approximation
    let brightness = 0.299 * r + 0.587 * g + 0.114 * b;
    brightness < 0.5
}

/// Parse a hex color string like "#RRGGBB" or "RRGGBB" into floats (0.0..1.0).
pub fn parse_hex_to_floats(hex: &str) -> Option<(f32, f32, f32)> {
    parse_hex_to_u8(hex).map(|(r, g, b)| (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0))
}

/// Generates a random-looking but deterministic tree color from a hash.
pub fn generate_tree_color(hash: u32) -> (f32, f32, f32) {
    let r = ((hash >> 16) % 20) as f32 / 100.0;
    let g = 0.6 + ((hash >> 8) % 30) as f32 / 100.0;
    let b = (hash % 20) as f32 / 100.0;
    (r, g, b)
}

/// Parse a hex color string like "#RRGGBB" or "RRGGBB" into u8 tuple.
pub fn parse_hex_to_u8(hex: &str) -> Option<(u8, u8, u8)> {
    let hex = hex.trim_start_matches('#');
    if hex.len() < 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

/// Returns the RGB color tuple for a given priority level.
/// Adapts to light/dark themes to ensure readability.
pub fn get_priority_rgb(priority: u8, is_dark_theme: bool) -> (f32, f32, f32) {
    if is_dark_theme {
        // Bright/Pastel colors for Dark Mode
        match priority {
            1 => (1.0, 0.2, 0.2),    // Red
            2 => (1.0, 0.4, 0.2),    // Orange-Red
            3 => (1.0, 0.6, 0.2),    // Orange
            4 => (1.0, 0.8, 0.2),    // Amber
            5 => (1.0, 1.0, 0.2),    // Yellow
            6 => (0.85, 0.85, 0.55), // Pale Khaki
            7 => (0.7, 0.75, 0.85),  // Light Steel Blue
            8 => (0.65, 0.6, 0.8),   // Slate / Muted Purple
            9 => (0.6, 0.55, 0.65),  // Greyish Lavender
            _ => (1.0, 1.0, 1.0),    // White
        }
    } else {
        // Darker/Saturated colors for Light Mode (White Background).
        // Values are darkened along their hue until they clear WCAG AA
        // (4.5:1) against light backgrounds — the original, lighter ramp
        // washed out badly (e.g. the !5 olive sat at 2:1 on white).
        match priority {
            1 => (0.8, 0.0, 0.0),                               // Dark Red
            2 => (195.0 / 255.0, 65.0 / 255.0, 0.0),            // Burnt Orange
            3 => (163.0 / 255.0, 91.0 / 255.0, 0.0),            // Dark Orange
            4 => (139.0 / 255.0, 104.0 / 255.0, 0.0),           // Dark Gold
            5 => (114.0 / 255.0, 114.0 / 255.0, 0.0),           // Olive/Dark Yellow
            6 => (113.0 / 255.0, 113.0 / 255.0, 45.0 / 255.0),  // Olive Drab
            7 => (0.3, 0.4, 0.6),                               // Navy Blue
            8 => (0.4, 0.4, 0.5),                               // Dark Slate
            9 => (110.0 / 255.0, 110.0 / 255.0, 110.0 / 255.0), // Grey
            _ => (0.0, 0.0, 0.0),                               // Black
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_colors_respect_light_theme_luminance_cap() {
        for tag in ["gardening", "baking", "hiking", "knitting", "sourdough"] {
            let rgb = generate_tag_color(tag, false);
            assert!(
                rel_luminance(rgb) <= 0.22,
                "tag '{tag}' is too bright for light themes"
            );
        }
    }

    #[test]
    fn tag_colors_are_deterministic() {
        for tag in ["gardening", "baking"] {
            assert_eq!(generate_tag_color(tag, true), generate_tag_color(tag, true));
            assert_eq!(
                generate_tag_color(tag, false),
                generate_tag_color(tag, false)
            );
        }
    }

    /// WCAG contrast ratio between two [0,1] sRGB colors.
    fn contrast(a: (f32, f32, f32), b: (f32, f32, f32)) -> f32 {
        let (la, lb) = (rel_luminance(a), rel_luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn light_priority_ramp_meets_wcag_aa() {
        // White is the most lenient light background for dark text, so
        // clearing 4.5:1 here guarantees readability on any light theme;
        // the values are also derived to clear it against Catppuccin
        // Latte's slightly darker base (asserted in palette::catppuccin).
        let white = (1.0f32, 1.0, 1.0);
        for priority in 0..=10 {
            let (r, g, b) = get_priority_rgb(priority, false);
            // Round-trip through u8 exactly like the renderers do.
            let rgb = (
                (r * 255.0) as u8 as f32 / 255.0,
                (g * 255.0) as u8 as f32 / 255.0,
                (b * 255.0) as u8 as f32 / 255.0,
            );
            let c = contrast(rgb, white);
            assert!(
                c >= 4.5,
                "light priority !{priority} contrast is {c:.2}, need >= 4.5"
            );
        }
    }
}
