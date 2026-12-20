//! Colour helpers shared by the view: the macOS-style accent and category
//! colours, including the upgrade of untouched legacy defaults.

pub const ACCENT: u32 = 0x0A84FF;

/// Palette offered for new categories and the "更改颜色" picker.
pub const CATEGORY_COLORS: [u32; 6] = [0x0A84FF, 0x30D158, 0xFF9F0A, 0xBF5AF2, 0xFF375F, 0xFFD60A];

/// Formats `0xRRGGBB` as `#RRGGBB` for storage in `data.json`.
pub fn format_hex_color(color: u32) -> String {
    format!("#{:06X}", color & 0x00FF_FFFF)
}

/// Default colour string for a newly created category: the palette entries
/// are handed out in order of the existing category count.
pub fn default_category_color(category_count: usize) -> String {
    format_hex_color(CATEGORY_COLORS[category_count % CATEGORY_COLORS.len()])
}

const DEFAULT_CATEGORY_COLORS: [(&str, u32); 6] = [
    ("favorites", 0x0A84FF),
    ("software", 0xFF375F),
    ("ai", 0xAC8EFF),
    ("tools", 0x30D158),
    ("games", 0xFF9F0A),
    ("files", 0xBF5AF2),
];

const LEGACY_DEFAULT_COLORS: [(&str, u32); 4] = [
    ("favorites", 0x65D6FF),
    ("tools", 0x7BE0B5),
    ("games", 0xFFB86B),
    ("files", 0xC49BFF),
];

/// Parses `#RRGGBB` (or `RRGGBB`) into `0xRRGGBB`.
pub fn parse_hex_color(value: &str) -> Option<u32> {
    let digits = value.trim().strip_prefix('#').unwrap_or(value.trim());
    if digits.len() != 6 || !digits.is_ascii() {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// Display colour for a category, mirroring `theme.category_display_color`:
/// a stored colour equal to the legacy default of a built-in category is
/// upgraded to the current default; any other stored colour is kept, falling
/// back to the default (or the accent) only when it is not a valid hex colour.
pub fn category_display_color(category_id: &str, stored: &str) -> u32 {
    let parsed = parse_hex_color(stored);
    let Some(default) = DEFAULT_CATEGORY_COLORS
        .iter()
        .find(|(id, _)| *id == category_id)
        .map(|(_, color)| *color)
    else {
        return parsed.unwrap_or(ACCENT);
    };
    let legacy = LEGACY_DEFAULT_COLORS
        .iter()
        .find(|(id, _)| *id == category_id)
        .map(|(_, color)| *color);
    match parsed {
        Some(color) if Some(color) != legacy => color,
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colours() {
        assert_eq!(parse_hex_color("#0A84FF"), Some(0x0A84FF));
        assert_eq!(parse_hex_color("30d158"), Some(0x30D158));
        assert_eq!(parse_hex_color("#FFF"), None);
        assert_eq!(parse_hex_color("#GGGGGG"), None);
        assert_eq!(parse_hex_color(""), None);
    }

    #[test]
    fn category_colours_upgrade_legacy_and_keep_custom() {
        assert_eq!(category_display_color("ai", "#AC8EFF"), 0xAC8EFF);
        assert_eq!(category_display_color("favorites", "#65D6FF"), 0x0A84FF);
        assert_eq!(category_display_color("games", "#ffb86b"), 0xFF9F0A);
        assert_eq!(category_display_color("tools", "#7BE0B5"), 0x30D158);
        // A user-chosen colour on a built-in category is kept.
        assert_eq!(category_display_color("ai", "#123456"), 0x123456);
        assert_eq!(category_display_color("custom", "#123456"), 0x123456);
        assert_eq!(category_display_color("custom", "bogus"), ACCENT);
        assert_eq!(category_display_color("favorites", "bogus"), 0x0A84FF);
    }
}
