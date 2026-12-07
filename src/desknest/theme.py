from __future__ import annotations

from PySide6.QtGui import QColor


# Opaque macOS-inspired dark palette. No translucency is used by request.
WINDOW_TOP = "#202023"
WINDOW_BOTTOM = "#18181A"
CONTENT = "#1C1C1E"
SIDEBAR = "#252528"
SIDEBAR_RAISED = "#2C2C2E"
TOOLBAR = "#202023"

TEXT_PRIMARY = "#F5F5F7"
TEXT_SECONDARY = "#A1A1A6"
TEXT_TERTIARY = "#8E8E93"

ACCENT = "#0A84FF"
ACCENT_FILL = "rgba(10,132,255,0.18)"
ACCENT_FILL_STRONG = "rgba(10,132,255,0.26)"
ACCENT_HOVER = "rgba(10,132,255,0.32)"
SEPARATOR = "rgba(255,255,255,0.08)"
SEPARATOR_STRONG = "rgba(255,255,255,0.13)"
HOVER = "rgba(255,255,255,0.06)"

DANGER = "#FF453A"
SUCCESS = "#30D158"
WARNING = "#FF9F0A"
PURPLE = "#BF5AF2"
PINK = "#FF375F"
YELLOW = "#FFD60A"

CATEGORY_COLORS = [ACCENT, SUCCESS, WARNING, PURPLE, PINK, YELLOW]
DEFAULT_CATEGORY_IDS = ("favorites", "tools", "games", "files")
LEGACY_DEFAULT_COLORS = {
    "favorites": "#65D6FF",
    "tools": "#7BE0B5",
    "games": "#FFB86B",
    "files": "#C49BFF",
}


def category_display_color(category_id: str, stored: str) -> str:
    """Upgrade untouched legacy defaults to the new macOS palette."""
    try:
        index = DEFAULT_CATEGORY_IDS.index(category_id)
    except ValueError:
        return stored
    legacy = LEGACY_DEFAULT_COLORS.get(category_id, "")
    if stored.lower() == legacy.lower():
        return CATEGORY_COLORS[index]
    return stored


def qcolor(value: str, alpha: int = 255) -> QColor:
    color = QColor(value)
    color.setAlpha(alpha)
    return color
