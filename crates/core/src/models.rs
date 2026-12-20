//! DeskNest data model, schema version 6 compatible with the Python app.
//!
//! Reading is tolerant (missing fields fall back to defaults) and mirrors
//! `models.py`: obsolete `all` categories are dropped, categories are
//! de-duplicated and re-numbered, and items pointing at a virtual or unknown
//! category are re-homed to the first real category.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const SCHEMA_VERSION: i64 = 6;
pub const DEFAULT_FAVORITES_LIMIT: i64 = 12;
pub const VIRTUAL_CATEGORY_IDS: [&str; 1] = ["favorites"];
pub const DEFAULT_CATEGORY_SPECS: [(&str, &str, &str); 6] = [
    ("favorites", "常用", "#0A84FF"),
    ("software", "软件", "#FF375F"),
    ("ai", "AI", "#AC8EFF"),
    ("tools", "工具", "#30D158"),
    ("games", "游戏", "#FF9F0A"),
    ("files", "文件", "#BF5AF2"),
];

pub fn is_virtual_category(id: &str) -> bool {
    VIRTUAL_CATEGORY_IDS.contains(&id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub color: String,
    pub order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockItem {
    pub id: String,
    pub display_name: String,
    pub vault_relative_path: String,
    pub category_id: String,
    pub order: i64,
    pub all_order: i64,
    pub kind: String,
    pub original_path: String,
    pub source_root: String,
    pub icon_cache_path: String,
    pub missing: bool,
    pub source_retained: bool,
    pub imported_at: String,
    pub launch_count: i64,
    pub last_launched: String,
    pub pinned: bool,
    pub favorite_order: i64,
}

impl Default for DockItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            display_name: "未命名".to_owned(),
            vault_relative_path: String::new(),
            category_id: String::new(),
            order: 0,
            all_order: 0,
            kind: "file".to_owned(),
            original_path: String::new(),
            source_root: "other".to_owned(),
            icon_cache_path: String::new(),
            missing: false,
            source_retained: false,
            imported_at: String::new(),
            launch_count: 0,
            last_launched: String::new(),
            pinned: false,
            favorite_order: -1,
        }
    }
}

/// Persisted window state (`window` object of `data.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: i32,
    pub height: i32,
    pub sidebar_width: i32,
    pub icon_size: i32,
    pub sidebar_collapsed: bool,
    pub auto_hide_enabled: bool,
    pub topmost: bool,
    /// Overall opacity (0–100) of the translucent glass tint layers. The
    /// settings popup shows it as transparency: `100 - glass_opacity`.
    pub glass_opacity: i32,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 860,
            height: 520,
            sidebar_width: 172,
            icon_size: 0,
            sidebar_collapsed: false,
            auto_hide_enabled: true,
            topmost: true,
            glass_opacity: 65,
        }
    }
}

/// Smallest window the running app allows while dragging its edges. The
/// persisted-state parse keeps Python's more conservative 620x380 floor, but
/// a compact dock saved by either app (e.g. height 265) opens at its real size.
pub const WINDOW_MIN_WIDTH: i32 = 360;
pub const WINDOW_MIN_HEIGHT: i32 = 160;

impl WindowState {
    /// Tolerant parse with the same clamping as `WindowState.from_dict`.
    pub fn from_raw(raw: Option<&Value>) -> Self {
        Self::from_raw_with_min(raw, 620, 380)
    }

    /// Tolerant parse whose size floor is the caller's runtime minimum.
    pub fn from_raw_with_min(raw: Option<&Value>, min_width: i32, min_height: i32) -> Self {
        let Some(Value::Object(map)) = raw else {
            return Self::default();
        };
        let d = Self::default();
        Self {
            x: opt_int(map.get("x")).map(|v| v as i32),
            y: opt_int(map.get("y")).map(|v| v as i32),
            width: int(map.get("width"), d.width as i64).max(min_width as i64) as i32,
            height: int(map.get("height"), d.height as i64).max(min_height as i64) as i32,
            sidebar_width: int(map.get("sidebar_width"), d.sidebar_width as i64).clamp(150, 260)
                as i32,
            icon_size: int(map.get("icon_size"), d.icon_size as i64).clamp(0, 128) as i32,
            sidebar_collapsed: boolean(map.get("sidebar_collapsed"), d.sidebar_collapsed),
            auto_hide_enabled: boolean(map.get("auto_hide_enabled"), d.auto_hide_enabled),
            topmost: boolean(map.get("topmost"), d.topmost),
            glass_opacity: int(map.get("glass_opacity"), d.glass_opacity as i64).clamp(0, 100)
                as i32,
        }
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppState {
    pub schema_version: i64,
    pub categories: Vec<Category>,
    pub items: Vec<DockItem>,
    pub window: WindowState,
    pub autostart: bool,
    pub auto_classify_version: i64,
    pub favorites_limit: usize,
}

impl Default for AppState {
    fn default() -> Self {
        Self::from_raw(&Value::Null)
    }
}

impl AppState {
    pub fn from_raw(raw: &Value) -> Self {
        let Some(root) = raw.as_object() else {
            return Self::from_parts(
                default_categories(),
                Vec::new(),
                &WindowState::default(),
                0,
                DEFAULT_FAVORITES_LIMIT,
            );
        };
        let mut categories: Vec<Category> = match root.get("categories") {
            Some(Value::Array(list)) if !list.is_empty() => list
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let map = entry.as_object()?;
                    let id = str_field(map, "id");
                    if id.is_empty() || id == "all" {
                        return None;
                    }
                    let name = str_field(map, "name");
                    let name = if name.trim().is_empty() {
                        "未命名分类".to_owned()
                    } else {
                        name.trim().chars().take(40).collect()
                    };
                    let color = match map.get("color").and_then(Value::as_str) {
                        Some(c) if !c.is_empty() => c.to_owned(),
                        _ => "#0A84FF".to_owned(),
                    };
                    Some(Category {
                        id,
                        name,
                        color,
                        order: int(map.get("order"), index as i64),
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        if categories.is_empty() {
            categories = default_categories();
        }
        categories.sort_by_key(|c| c.order);
        let mut seen: Vec<String> = Vec::new();
        categories.retain(|c| {
            if seen.contains(&c.id) {
                false
            } else {
                seen.push(c.id.clone());
                true
            }
        });
        for (order, category) in categories.iter_mut().enumerate() {
            category.order = order as i64;
        }

        let home = categories
            .iter()
            .find(|c| !is_virtual_category(&c.id))
            .map(|c| c.id.clone())
            .unwrap_or_else(|| categories[0].id.clone());

        let mut items: Vec<DockItem> = Vec::new();
        if let Some(Value::Array(list)) = root.get("items") {
            for (index, entry) in list.iter().enumerate() {
                let Some(map) = entry.as_object() else {
                    continue;
                };
                let id = str_field(map, "id");
                if id.is_empty() {
                    continue;
                }
                let mut item: DockItem = serde_json::from_value(entry.clone()).unwrap_or_default();
                item.id = id;
                item.display_name = item.display_name.chars().take(260).collect();
                if item.display_name.is_empty() {
                    item.display_name = "未命名".to_owned();
                }
                if item.kind.is_empty() {
                    item.kind = "file".to_owned();
                }
                if item.source_root.is_empty() {
                    item.source_root = "other".to_owned();
                }
                item.launch_count = item.launch_count.max(0);
                if !seen.contains(&item.category_id) || is_virtual_category(&item.category_id) {
                    item.category_id = home.clone();
                }
                let _ = index;
                items.push(item);
            }
        }

        Self::from_parts(
            categories,
            items,
            &WindowState::from_raw(root.get("window")),
            int(root.get("auto_classify_version"), 0),
            int(root.get("favorites_limit"), DEFAULT_FAVORITES_LIMIT),
        )
        .with_flags(boolean(root.get("autostart"), true), schema_version(root))
    }

    fn from_parts(
        categories: Vec<Category>,
        items: Vec<DockItem>,
        window: &WindowState,
        auto_classify_version: i64,
        favorites_limit: i64,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            categories,
            items,
            window: window.clone(),
            autostart: true,
            auto_classify_version,
            favorites_limit: favorites_limit.clamp(3, 60) as usize,
        }
    }

    fn with_flags(mut self, autostart: bool, schema_version: i64) -> Self {
        self.autostart = autostart;
        self.schema_version = schema_version;
        self
    }

    pub fn category(&self, id: &str) -> Option<&Category> {
        self.categories.iter().find(|c| c.id == id)
    }

    /// Items shown for a sidebar category: `favorites` is the virtual pinned +
    /// most-launched view; every other category lists its own items by `order`.
    pub fn items_for_category(&self, category_id: &str) -> Vec<DockItem> {
        if category_id == "favorites" {
            return self.favorite_items();
        }
        let mut items: Vec<DockItem> = self
            .items
            .iter()
            .filter(|item| item.category_id == category_id)
            .cloned()
            .collect();
        items.sort_by_key(|item| item.order);
        items
    }

    /// Pinned items first (by `favorite_order`), then the most frequently
    /// launched unpinned items, capped at `favorites_limit`.
    pub fn favorite_items(&self) -> Vec<DockItem> {
        let mut pinned: Vec<&DockItem> = self.items.iter().filter(|i| i.pinned).collect();
        pinned.sort_by(|a, b| {
            (a.favorite_order, a.all_order, &a.id).cmp(&(b.favorite_order, b.all_order, &b.id))
        });
        let mut launched: Vec<&DockItem> = self
            .items
            .iter()
            .filter(|i| !i.pinned && i.launch_count > 0)
            .collect();
        // Stable passes: name ascending, then last launch descending, then
        // launch count descending (the last sort is the primary key).
        launched.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        launched.sort_by_key(|item| std::cmp::Reverse(item.last_launched.clone()));
        launched.sort_by_key(|item| std::cmp::Reverse(item.launch_count));
        let room = self.favorites_limit.saturating_sub(pinned.len());
        pinned
            .into_iter()
            .chain(launched.into_iter().take(room))
            .cloned()
            .collect()
    }

    pub fn count_for_category(&self, category_id: &str) -> usize {
        if category_id == "favorites" {
            self.favorite_items().len()
        } else {
            self.items
                .iter()
                .filter(|item| item.category_id == category_id)
                .count()
        }
    }

    pub fn item_mut(&mut self, id: &str) -> Option<&mut DockItem> {
        self.items.iter_mut().find(|item| item.id == id)
    }
}

fn default_categories() -> Vec<Category> {
    DEFAULT_CATEGORY_SPECS
        .iter()
        .enumerate()
        .map(|(order, (id, name, color))| Category {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            color: (*color).to_owned(),
            order: order as i64,
        })
        .collect()
}

fn str_field(map: &Map<String, Value>, key: &str) -> String {
    map.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn int(value: Option<&Value>, default: i64) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(default),
        _ => default,
    }
}

fn opt_int(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        _ => None,
    }
}

fn boolean(value: Option<&Value>, default: bool) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().map(|v| v != 0).unwrap_or(default),
        _ => default,
    }
}

fn schema_version(root: &Map<String, Value>) -> i64 {
    int(root.get("schema_version"), 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, name: &str, category: &str) -> DockItem {
        DockItem {
            id: id.to_owned(),
            display_name: name.to_owned(),
            category_id: category.to_owned(),
            ..DockItem::default()
        }
    }

    #[test]
    fn default_state_has_no_all_category() {
        let state = AppState::default();
        let ids: Vec<&str> = state.categories.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            ["favorites", "software", "ai", "tools", "games", "files"]
        );
        assert_eq!(state.favorites_limit, 12);
        assert!(state.items.is_empty());
    }

    #[test]
    fn from_raw_drops_obsolete_all_category_and_rehomes_items() {
        let raw = json!({
            "schema_version": 6,
            "categories": [
                {"id": "all", "name": "全部", "color": "#fff", "order": 0},
                {"id": "tools", "name": "工具", "color": "#30D158", "order": 5},
                {"id": "tools", "name": "重复", "color": "#30D158", "order": 6},
                {"id": "files", "name": "文件", "color": "#BF5AF2", "order": 2}
            ],
            "items": [
                {"id": "a", "display_name": "A", "category_id": "all", "order": 3, "icon_cache_path": "icons/a-v4.png"},
                {"id": "b", "display_name": "B", "category_id": "favorites", "order": 1},
                {"id": "c", "display_name": "C", "category_id": "tools", "order": 0},
                {"id": "d", "display_name": "D", "category_id": "ghost", "order": 2}
            ],
            "window": {"x": 676, "y": 7, "width": 1390, "height": 265, "sidebar_width": 172, "icon_size": 36, "sidebar_collapsed": false, "auto_hide_enabled": true, "topmost": false},
            "autostart": false,
            "auto_classify_version": 2,
            "favorites_limit": 60
        });
        let state = AppState::from_raw(&raw);
        let ids: Vec<&str> = state.categories.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["files", "tools"]);
        assert_eq!(state.categories[0].order, 0);
        assert_eq!(state.categories[1].order, 1);
        // First real home category is `files`.
        assert_eq!(state.items[0].category_id, "files");
        assert_eq!(state.items[1].category_id, "files");
        assert_eq!(state.items[2].category_id, "tools");
        assert_eq!(state.items[3].category_id, "files");
        assert_eq!(state.items[0].icon_cache_path, "icons/a-v4.png");
        assert_eq!(state.items[0].order, 3);
        assert_eq!(state.window.x, Some(676));
        // The Python-compatible state parse applies the 620x380 floor; the
        // runtime restore parse keeps the compact dock height.
        assert_eq!(state.window.height, 380);
        let runtime =
            WindowState::from_raw_with_min(raw.get("window"), WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
        assert_eq!(runtime.height, 265);
        assert_eq!(runtime.width, 1390);
        assert_eq!(state.window.icon_size, 36);
        assert!(!state.window.topmost);
        assert!(!state.autostart);
        assert_eq!(state.auto_classify_version, 2);
        assert_eq!(state.favorites_limit, 60);
        assert_eq!(state.items_for_category("tools").len(), 1);
    }

    #[test]
    fn window_state_clamps_like_python() {
        let raw = json!({"width": 100, "height": 50, "sidebar_width": 999, "icon_size": 300, "topmost": true});
        let w = WindowState::from_raw(Some(&raw));
        assert_eq!(w.width, 620);
        assert_eq!(w.height, 380);
        assert_eq!(w.sidebar_width, 260);
        assert_eq!(w.icon_size, 128);
        assert!(w.topmost);
        assert!(w.auto_hide_enabled);
        assert!(!w.sidebar_collapsed);
        assert_eq!(w.x, None);
    }

    #[test]
    fn window_state_round_trips_through_json() {
        let w = WindowState {
            x: Some(676),
            y: Some(7),
            width: 1390,
            height: 520,
            sidebar_width: 172,
            icon_size: 36,
            sidebar_collapsed: false,
            auto_hide_enabled: true,
            topmost: false,
            glass_opacity: 65,
        };
        let value = w.to_value();
        assert_eq!(value["x"], 676);
        assert_eq!(value["topmost"], false);
        assert_eq!(WindowState::from_raw(Some(&value)), w);
        // A compact dock height survives the runtime restore parse too.
        let compact = WindowState {
            height: 265,
            ..w.clone()
        };
        assert_eq!(
            WindowState::from_raw_with_min(
                Some(&compact.to_value()),
                WINDOW_MIN_WIDTH,
                WINDOW_MIN_HEIGHT,
            ),
            compact
        );
        let fully_transparent = WindowState {
            glass_opacity: 0,
            ..w.clone()
        };
        assert_eq!(
            WindowState::from_raw(Some(&fully_transparent.to_value())).glass_opacity,
            0
        );
        let none = WindowState { x: None, ..w };
        assert!(none.to_value()["x"].is_null());
        assert_eq!(WindowState::from_raw(Some(&none.to_value())).x, None);
    }

    #[test]
    fn favorites_puts_pinned_first_then_most_launched() {
        let mut state = AppState::default();
        let mut a = item("a", "Alpha", "files");
        a.launch_count = 2;
        a.last_launched = "2026-12-17T15:39:01+00:00".into();
        let mut b = item("b", "Beta", "files");
        b.launch_count = 6;
        b.last_launched = "2026-12-10T10:00:00+00:00".into();
        let mut c = item("c", "Gamma", "files");
        c.launch_count = 2;
        c.last_launched = "2026-12-16T09:00:00+00:00".into();
        let mut p1 = item("p1", "置顶一", "files");
        p1.pinned = true;
        p1.favorite_order = 1;
        p1.launch_count = 0;
        let mut p2 = item("p2", "置顶零", "files");
        p2.pinned = true;
        p2.favorite_order = 0;
        let idle = item("idle", "未启动", "files");
        state.items = vec![a, b, c, p1, p2, idle];
        let ids: Vec<String> = state.favorite_items().into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["p2", "p1", "b", "a", "c"]);
        assert_eq!(state.count_for_category("favorites"), 5);
        assert_eq!(state.count_for_category("files"), 6);
        assert_eq!(state.items_for_category("favorites").len(), 5);

        // The favorites limit caps only the launched part; pinned always show.
        state.favorites_limit = 4;
        let ids: Vec<String> = state.favorite_items().into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["p2", "p1", "b", "a"]);
        state.favorites_limit = 3;
        let ids: Vec<String> = state.favorite_items().into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["p2", "p1", "b"]);
        // When pinned items already fill the limit no launched item is added.
        state.favorites_limit = 2;
        let ids: Vec<String> = state.favorite_items().into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["p2", "p1"]);
    }

    #[test]
    fn items_for_category_sorts_by_order() {
        let mut state = AppState::default();
        let mut a = item("a", "A", "ai");
        a.order = 2;
        let mut b = item("b", "B", "ai");
        b.order = 0;
        let c = item("c", "C", "files");
        state.items = vec![a, b, c];
        let ids: Vec<String> = state
            .items_for_category("ai")
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, ["b", "a"]);
    }
}
