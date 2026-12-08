from __future__ import annotations

from PySide6.QtGui import QColor


# Opaque macOS-inspired dark palette. No translucency is used by request.
# The small tonal steps keep the window flat while still defining three layers:
# chrome, navigation, and content.
WINDOW_TOP = "#202125"
WINDOW_BOTTOM = "#191A1D"
TOOLBAR_TOP = "#232428"
TOOLBAR_BOTTOM = "#1F2024"
TOOLBAR = "#202125"
CONTENT = "#1B1C20"
CONTENT_TOP = "#1D1E22"
CONTENT_BOTTOM = "#191A1E"
SIDEBAR = "#222327"
SIDEBAR_RAISED = "#292A2F"

TEXT_PRIMARY = "#F5F5F7"
TEXT_SECONDARY = "#A7A7AD"
TEXT_TERTIARY = "#929298"

ACCENT = "#0A84FF"
ACCENT_FILL = "rgba(10,132,255,0.17)"
ACCENT_FILL_STRONG = "rgba(10,132,255,0.25)"
ACCENT_HOVER = "rgba(10,132,255,0.32)"
SEPARATOR = "rgba(255,255,255,0.065)"
SEPARATOR_STRONG = "rgba(255,255,255,0.11)"
INNER_HIGHLIGHT = "rgba(255,255,255,0.065)"
HOVER = "rgba(255,255,255,0.055)"

DANGER = "#FF453A"
SUCCESS = "#30D158"
WARNING = "#FF9F0A"
PURPLE = "#BF5AF2"
PINK = "#FF375F"
YELLOW = "#FFD60A"

CATEGORY_COLORS = [ACCENT, SUCCESS, WARNING, PURPLE, PINK, YELLOW]
DEFAULT_CATEGORY_IDS = ("favorites", "software", "ai", "tools", "games", "files")
DEFAULT_CATEGORY_COLORS = {
    "favorites": ACCENT,
    "software": PINK,
    "ai": "#AC8EFF",
    "tools": SUCCESS,
    "games": WARNING,
    "files": PURPLE,
}
LEGACY_DEFAULT_COLORS = {
    "favorites": "#65D6FF",
    "tools": "#7BE0B5",
    "games": "#FFB86B",
    "files": "#C49BFF",
}

# Chrome height of the title bar, shared by the widget and the fold animation.
TITLEBAR_HEIGHT = 36


def category_display_color(category_id: str, stored: str) -> str:
    """Upgrade untouched legacy defaults to the new macOS palette."""
    default = DEFAULT_CATEGORY_COLORS.get(category_id)
    if default is None:
        return stored
    legacy = LEGACY_DEFAULT_COLORS.get(category_id, "")
    if stored.lower() == legacy.lower():
        return default
    return stored


def qcolor(value: str, alpha: int = 255) -> QColor:
    color = QColor(value)
    color.setAlpha(alpha)
    return color
