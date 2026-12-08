from __future__ import annotations

from dataclasses import dataclass, field
from datetime import datetime, timezone
from typing import Any


SCHEMA_VERSION = 6


DEFAULT_CATEGORY_SPECS = (
    ("favorites", "常用", "#0A84FF"),
    ("software", "软件", "#FF375F"),
    ("ai", "AI", "#AC8EFF"),
    ("tools", "工具", "#30D158"),
    ("games", "游戏", "#FF9F0A"),
    ("files", "文件", "#BF5AF2"),
)

# 常用 ranks launched icons and cannot be an item's home category.
VIRTUAL_CATEGORY_IDS = ("favorites",)

DEFAULT_FAVORITES_LIMIT = 12

# Categories introduced by each schema bump; only these are seeded into
# existing profiles, so categories the user deleted on purpose stay deleted.
INTRODUCED_CATEGORIES = {
    2: ("software",),
    5: ("ai",),
}


@dataclass
class Category:
    id: str
    name: str
    color: str
    order: int

    @classmethod
    def from_dict(cls, raw: dict[str, Any], fallback_order: int = 0) -> "Category":
        return cls(
            id=str(raw.get("id") or ""),
            name=str(raw.get("name") or "未命名分类").strip()[:40],
            color=str(raw.get("color") or "#0A84FF"),
            order=_int(raw.get("order"), fallback_order),
        )

    def to_dict(self) -> dict[str, Any]:
        return {"id": self.id, "name": self.name, "color": self.color, "order": self.order}


@dataclass
class DockItem:
    id: str
    display_name: str
    vault_relative_path: str
    category_id: str
    order: int
    all_order: int
    kind: str
    original_path: str
    source_root: str
    icon_cache_path: str = ""
    missing: bool = False
    source_retained: bool = False
    imported_at: str = ""
    launch_count: int = 0
    last_launched: str = ""
    pinned: bool = False
    favorite_order: int = -1

    @classmethod
    def from_dict(cls, raw: dict[str, Any], fallback_order: int = 0) -> "DockItem":
        return cls(
            id=str(raw.get("id") or ""),
            display_name=str(raw.get("display_name") or "未命名")[:260],
            vault_relative_path=str(raw.get("vault_relative_path") or ""),
            category_id=str(raw.get("category_id") or ""),
            order=_int(raw.get("order"), fallback_order),
            all_order=_int(raw.get("all_order"), fallback_order),
            kind=str(raw.get("kind") or "file"),
            original_path=str(raw.get("original_path") or ""),
            source_root=str(raw.get("source_root") or "other"),
            icon_cache_path=str(raw.get("icon_cache_path") or ""),
            missing=bool(raw.get("missing", False)),
            source_retained=bool(raw.get("source_retained", False)),
            imported_at=str(raw.get("imported_at") or ""),
            launch_count=max(0, _int(raw.get("launch_count"), 0)),
            last_launched=str(raw.get("last_launched") or ""),
            pinned=bool(raw.get("pinned", False)),
            favorite_order=_int(raw.get("favorite_order"), -1),
        )

    def to_dict(self) -> dict[str, Any]:
        return {
            "id": self.id,
            "display_name": self.display_name,
            "vault_relative_path": self.vault_relative_path,
            "category_id": self.category_id,
            "order": self.order,
            "all_order": self.all_order,
            "kind": self.kind,
            "original_path": self.original_path,
            "source_root": self.source_root,
            "icon_cache_path": self.icon_cache_path,
            "missing": self.missing,
            "source_retained": self.source_retained,
            "imported_at": self.imported_at,
            "launch_count": self.launch_count,
            "last_launched": self.last_launched,
            "pinned": self.pinned,
            "favorite_order": self.favorite_order,
        }


@dataclass
class WindowState:
    x: int | None = None
    y: int | None = None
    width: int = 860
    height: int = 520
    sidebar_width: int = 172
    icon_size: int = 0
    sidebar_collapsed: bool = False
    auto_hide_enabled: bool = True
    topmost: bool = True

    @classmethod
    def from_dict(cls, raw: dict[str, Any] | None) -> "WindowState":
        raw = raw or {}
        return cls(
            x=_optional_int(raw.get("x")),
            y=_optional_int(raw.get("y")),
            width=max(620, _int(raw.get("width"), 860)),
            height=max(380, _int(raw.get("height"), 520)),
            sidebar_width=max(150, min(260, _int(raw.get("sidebar_width"), 172))),
            icon_size=max(0, min(128, _int(raw.get("icon_size"), 0))),
            sidebar_collapsed=bool(raw.get("sidebar_collapsed", False)),
            auto_hide_enabled=bool(raw.get("auto_hide_enabled", True)),
            topmost=bool(raw.get("topmost", True)),
        )

    def to_dict(self) -> dict[str, Any]:
        return {
            "x": self.x,
            "y": self.y,
            "width": self.width,
            "height": self.height,
            "sidebar_width": self.sidebar_width,
            "icon_size": self.icon_size,
            "sidebar_collapsed": self.sidebar_collapsed,
            "auto_hide_enabled": self.auto_hide_enabled,
            "topmost": self.topmost,
        }


@dataclass
class AppState:
    schema_version: int = SCHEMA_VERSION
    categories: list[Category] = field(default_factory=list)
    items: list[DockItem] = field(default_factory=list)
    window: WindowState = field(default_factory=WindowState)
    autostart: bool = True
    auto_classify_version: int = 1
    favorites_limit: int = DEFAULT_FAVORITES_LIMIT

    @classmethod
    def default(cls) -> "AppState":
        return cls(
            categories=[
                Category(id=cid, name=name, color=color, order=index)
                for index, (cid, name, color) in enumerate(DEFAULT_CATEGORY_SPECS)
            ]
        )

    @classmethod
    def from_dict(cls, raw: dict[str, Any]) -> "AppState":
        categories_raw = raw.get("categories")
        if not isinstance(categories_raw, list) or not categories_raw:
            state = cls.default()
        else:
            categories = [
                Category.from_dict(entry, index)
                for index, entry in enumerate(categories_raw)
                if isinstance(entry, dict) and entry.get("id") and str(entry.get("id")) != "all"
            ]
            state = cls(categories=categories or cls.default().categories)

        seen_categories: set[str] = set()
        unique_categories: list[Category] = []
        for category in sorted(state.categories, key=lambda item: item.order):
            if category.id in seen_categories:
                continue
            seen_categories.add(category.id)
            unique_categories.append(category)
        for order, category in enumerate(unique_categories):
            category.order = order
        state.categories = unique_categories

        items_raw = raw.get("items")
        items: list[DockItem] = []
        if isinstance(items_raw, list):
            for index, entry in enumerate(items_raw):
                if not isinstance(entry, dict) or not entry.get("id"):
                    continue
                item = DockItem.from_dict(entry, index)
                if item.category_id not in seen_categories or item.category_id in VIRTUAL_CATEGORY_IDS:
                    item.category_id = _home_category_id(state.categories)
                items.append(item)
        state.items = items
        state.window = WindowState.from_dict(raw.get("window") if isinstance(raw.get("window"), dict) else None)
        state.autostart = bool(raw.get("autostart", True))
        state.auto_classify_version = _int(raw.get("auto_classify_version"), 0)
        state.favorites_limit = max(3, min(60, _int(raw.get("favorites_limit"), DEFAULT_FAVORITES_LIMIT)))
        state.schema_version = _int(raw.get("schema_version"), 1)
        return state

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema_version": SCHEMA_VERSION,
            "categories": [category.to_dict() for category in self.categories],
            "items": [item.to_dict() for item in self.items],
            "window": self.window.to_dict(),
            "autostart": self.autostart,
            "auto_classify_version": self.auto_classify_version,
            "favorites_limit": self.favorites_limit,
        }


def _home_category_id(categories: list[Category]) -> str:
    """First category that can actually hold an item (常用 cannot)."""
    for category in categories:
        if category.id not in VIRTUAL_CATEGORY_IDS:
            return category.id
    return categories[0].id


def now_iso() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def _int(value: Any, default: int) -> int:
    try:
        return int(value)
    except (TypeError, ValueError):
        return default


def _optional_int(value: Any) -> int | None:
    if value is None or value == "":
        return None
    try:
        return int(value)
    except (TypeError, ValueError):
        return None
