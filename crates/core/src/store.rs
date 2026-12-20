//! Persistent store for `DeskNestData`: `data.json` (schema v6) plus the
//! `vault/` and `icons/` folders.
//!
//! `data.json` is owned jointly with the Python DeskNest app, so every write
//! re-reads the file from disk, patches only the fields this app owns, and
//! writes atomically through `data.json.tmp` with the previous version copied
//! to `data.json.bak` — the same protocol as `store.py`.

use crate::models::{AppState, DockItem, SCHEMA_VERSION, WindowState};
use serde_json::{Value, json};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(err) => write!(f, "DeskNest 数据目录不可用: {err}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(value: io::Error) -> Self {
        StoreError::Io(value)
    }
}

pub struct Store {
    pub(crate) data_dir: PathBuf,
    pub(crate) vault_dir: PathBuf,
    pub(crate) icons_dir: PathBuf,
    pub(crate) raw: Value,
    pub state: AppState,
}

impl Store {
    /// Opens (or creates) a data directory. Missing `data.json` falls back to
    /// `data.json.bak`, then to a fresh default profile.
    pub fn open(data_dir: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let data_dir = data_dir.into();
        let vault_dir = data_dir.join("vault");
        let icons_dir = data_dir.join("icons");
        fs::create_dir_all(&vault_dir)?;
        fs::create_dir_all(&icons_dir)?;
        fs::create_dir_all(data_dir.join("logs"))?;
        let data_file = data_dir.join("data.json");
        let backup_file = data_dir.join("data.json.bak");
        let loaded = read_json(&data_file).or_else(|| read_json(&backup_file));
        let (raw, state) = match loaded {
            Some(raw) => {
                let state = AppState::from_raw(&raw);
                (raw, state)
            }
            None => {
                let state = AppState::default();
                let raw = state_to_raw(&state);
                (raw, state)
            }
        };
        let store = Self {
            data_dir,
            vault_dir,
            icons_dir,
            raw,
            state,
        };
        if !store.data_file().exists() {
            store.write_atomic(&store.raw.clone())?;
        }
        Ok(store)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn icons_dir(&self) -> &Path {
        &self.icons_dir
    }

    pub fn vault_dir(&self) -> &Path {
        &self.vault_dir
    }

    pub(crate) fn data_file(&self) -> PathBuf {
        self.data_dir.join("data.json")
    }

    /// Persists the whole in-memory state (categories, items and flags) into
    /// the latest `data.json` on disk, keeping foreign top-level keys intact.
    pub fn save(&mut self) -> io::Result<()> {
        let mut fresh = self.fresh_raw();
        let Some(root) = fresh.as_object_mut() else {
            return Err(io::Error::other("data.json 根节点不是对象"));
        };
        if let Some(state_raw) = state_to_raw(&self.state).as_object() {
            for (key, value) in state_raw {
                root.insert(key.clone(), value.clone());
            }
        }
        self.write_atomic(&fresh)?;
        self.raw = fresh;
        self.state.schema_version = SCHEMA_VERSION;
        Ok(())
    }

    /// Mutates the in-memory state and saves it. The mutation is kept in memory
    /// even when writing fails.
    pub fn update_state<F: FnOnce(&mut AppState)>(&mut self, change: F) -> io::Result<()> {
        change(&mut self.state);
        self.save()
    }

    /// Absolute path of an item's cached icon, if the cache path stays inside
    /// the data directory's `icons/` folder.
    pub fn icon_file(&self, item: &DockItem) -> Option<PathBuf> {
        if item.icon_cache_path.is_empty() {
            return None;
        }
        let path = safe_join(&self.data_dir, &item.icon_cache_path)?;
        (path.starts_with(&self.icons_dir) && path != self.icons_dir).then_some(path)
    }

    /// Absolute path of the item's file in the vault.
    pub fn vault_path(&self, item: &DockItem) -> Option<PathBuf> {
        if item.vault_relative_path.is_empty() {
            return None;
        }
        let path = safe_join(&self.data_dir, &item.vault_relative_path)?;
        (path.starts_with(&self.vault_dir) && path != self.vault_dir).then_some(path)
    }

    /// Persisted window state for restoring the window at startup: the same
    /// parse as `state.window`, but clamped only to the runtime minimums
    /// (`WINDOW_MIN_WIDTH` x `WINDOW_MIN_HEIGHT`) so a compact dock reopens at
    /// the size the user left it.
    pub fn runtime_window(&self) -> WindowState {
        WindowState::from_raw_with_min(
            self.raw.get("window"),
            crate::models::WINDOW_MIN_WIDTH,
            crate::models::WINDOW_MIN_HEIGHT,
        )
    }

    /// Persists the window fields (position, size, icon size, sidebar state,
    /// topmost) into the latest `data.json` on disk.
    pub fn persist_window(&mut self, window: &WindowState) -> io::Result<()> {
        let mut fresh = self.fresh_raw();
        if let Some(root) = fresh.as_object_mut() {
            root.insert("window".to_owned(), window.to_value());
        } else {
            return Err(io::Error::other("data.json 根节点不是对象"));
        }
        self.write_atomic(&fresh)?;
        self.raw = fresh;
        self.state.window = window.clone();
        Ok(())
    }

    /// Records a launch: increments `launch_count` and stamps `last_launched`
    /// with the current UTC time. Returns `true` if the change reached disk;
    /// the in-memory state is updated either way.
    pub fn record_launch(&mut self, item_id: &str) -> bool {
        let now = now_iso();
        let mut count = None;
        let mut fresh = self.fresh_raw();
        if let Some(entry) = fresh
            .get_mut("items")
            .and_then(Value::as_array_mut)
            .and_then(|items| {
                items
                    .iter_mut()
                    .find(|item| str_of(item, "id") == Some(item_id))
            })
            .and_then(Value::as_object_mut)
        {
            let next = int_of(entry.get("launch_count")).unwrap_or(0).max(0) + 1;
            entry.insert("launch_count".to_owned(), json!(next));
            entry.insert("last_launched".to_owned(), json!(now));
            count = Some(next);
        }
        let persisted = match (count, fresh.as_object().is_some()) {
            (Some(_), true) => match self.write_atomic(&fresh) {
                Ok(()) => {
                    self.raw = fresh;
                    true
                }
                Err(_) => false,
            },
            _ => false,
        };
        if let Some(item) = self.state.item_mut(item_id) {
            item.launch_count = count.unwrap_or(item.launch_count + 1);
            item.last_launched = now;
        }
        persisted
    }

    /// Marks (or clears) the `missing` flag of an item and persists it.
    pub fn set_missing(&mut self, item_id: &str, missing: bool) -> bool {
        let mut fresh = self.fresh_raw();
        let mut found = false;
        if let Some(entry) = fresh
            .get_mut("items")
            .and_then(Value::as_array_mut)
            .and_then(|items| {
                items
                    .iter_mut()
                    .find(|item| str_of(item, "id") == Some(item_id))
            })
            .and_then(Value::as_object_mut)
        {
            entry.insert("missing".to_owned(), json!(missing));
            found = true;
        }
        let persisted = found && fresh.as_object().is_some() && self.write_atomic(&fresh).is_ok();
        if persisted {
            self.raw = fresh;
        }
        if let Some(item) = self.state.item_mut(item_id) {
            item.missing = missing;
        }
        persisted
    }

    /// Latest document from disk (another process may have saved since we
    /// opened it), falling back to the in-memory copy.
    pub(crate) fn fresh_raw(&self) -> Value {
        read_json(&self.data_file())
            .filter(Value::is_object)
            .unwrap_or_else(|| self.raw.clone())
    }

    pub(crate) fn write_atomic(&self, value: &Value) -> io::Result<()> {
        let payload = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
        let tmp = self.data_dir.join("data.json.tmp");
        {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(payload.as_bytes())?;
            file.flush()?;
            file.sync_all()?;
        }
        let data_file = self.data_file();
        if data_file.exists() {
            let _ = fs::copy(&data_file, self.data_dir.join("data.json.bak"));
        }
        fs::rename(&tmp, &data_file)
    }
}

/// Picks the data directory the same way `store.py::default_data_dir` does:
/// the `DESKNEST_DATA_DIR` override, the repository's `DeskNestData` folder
/// next to the source tree, `%ProgramData%\DeskNest`, `%LOCALAPPDATA%\DeskNest`
/// and finally `DeskNestData` beside the executable. The first candidate that
/// exists (or can be created) and passes a write probe wins.
pub fn default_data_dir() -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("DESKNEST_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../DeskNestData"));
    for var in ["ProgramData", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            candidates.push(PathBuf::from(base).join("DeskNest"));
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("DeskNestData"));
    }
    if let Some(found) = candidates.iter().find(|dir| is_writable_dir(dir)) {
        return found.clone();
    }
    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("DeskNestData"))
}

fn is_writable_dir(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".write-test");
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// The `data.json` document for a whole `AppState` (used when creating a new
/// profile; field order matches `models.py`).
pub fn state_to_raw(state: &AppState) -> Value {
    let categories: Vec<Value> = state
        .categories
        .iter()
        .map(|c| json!({"id": c.id, "name": c.name, "color": c.color, "order": c.order}))
        .collect();
    let items: Vec<Value> = state
        .items
        .iter()
        .map(|item| serde_json::to_value(item).unwrap_or(Value::Null))
        .collect();
    json!({
        "schema_version": SCHEMA_VERSION,
        "categories": categories,
        "items": items,
        "window": state.window.to_value(),
        "autostart": state.autostart,
        "auto_classify_version": state.auto_classify_version,
        "favorites_limit": state.favorites_limit,
    })
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value.is_object().then_some(value)
}

/// Joins a relative path while refusing absolute paths, drive prefixes and
/// `..` segments so a crafted profile cannot escape the data directory.
fn safe_join(base: &Path, relative: &str) -> Option<PathBuf> {
    let rel = Path::new(relative);
    if rel.is_absolute() {
        return None;
    }
    let mut out = base.to_path_buf();
    let mut parts = 0_usize;
    for component in rel.components() {
        match component {
            Component::Normal(part) => {
                out.push(part);
                parts += 1;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (parts > 0).then_some(out)
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.as_object()?.get(key)?.as_str()
}

fn int_of(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        _ => None,
    }
}

/// Current UTC time as ISO-8601 with second precision, e.g.
/// `2026-12-17T15:39:01+00:00` (the format `models.now_iso` writes).
pub fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian (year, month, day).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Category;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "desknest-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn civil_dates_match_known_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
        assert_eq!(civil_from_days(20_806), (2026, 12, 19));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }

    #[test]
    fn now_iso_has_the_python_shape() {
        let text = now_iso();
        assert_eq!(text.len(), 25, "{text}");
        assert!(text.ends_with("+00:00"), "{text}");
        assert_eq!(&text[4..5], "-");
        assert_eq!(&text[10..11], "T");
        assert_eq!(&text[19..20], "+");
        // Year 2026+ (the system clock of this build).
        let year: i32 = text[..4].parse().unwrap();
        assert!(year >= 2026, "{text}");
    }

    #[test]
    fn safe_join_rejects_escapes() {
        let base = Path::new(r"C:\data");
        assert_eq!(
            safe_join(base, "icons/a.png"),
            Some(PathBuf::from(r"C:\data\icons\a.png"))
        );
        assert_eq!(
            safe_join(base, "icons/./a.png"),
            Some(PathBuf::from(r"C:\data\icons\a.png"))
        );
        assert_eq!(safe_join(base, "../secret.txt"), None);
        assert_eq!(safe_join(base, "icons/../../secret.txt"), None);
        assert_eq!(safe_join(base, r"C:\Windows\win.ini"), None);
        assert_eq!(safe_join(base, ""), None);
        assert_eq!(
            safe_join(base, "icons"),
            Some(PathBuf::from(r"C:\data\icons"))
        );
    }

    #[test]
    fn open_creates_default_profile_and_directories() {
        let dir = temp_dir("default");
        let store = Store::open(&dir).unwrap();
        assert!(dir.join("vault").is_dir());
        assert!(dir.join("icons").is_dir());
        assert!(dir.join("data.json").is_file());
        let raw: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("data.json")).unwrap()).unwrap();
        assert_eq!(raw["schema_version"], 6);
        assert_eq!(raw["categories"].as_array().unwrap().len(), 6);
        assert_eq!(raw["categories"][0]["id"], "favorites");
        assert_eq!(raw["items"].as_array().unwrap().len(), 0);
        assert_eq!(raw["window"]["width"], 860);
        assert_eq!(raw["favorites_limit"], 12);
        assert_eq!(raw["autostart"], true);
        assert!(
            raw["window"]
                .as_object()
                .unwrap()
                .contains_key("auto_hide_enabled")
        );
        assert_eq!(store.state.categories.len(), 6);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_window_patches_latest_disk_document_and_keeps_backup() {
        let dir = temp_dir("window");
        let mut store = Store::open(&dir).unwrap();
        // Pretend the Python app added an item after we opened the store.
        let mut disk: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("data.json")).unwrap()).unwrap();
        disk["items"] = json!([{"id": "x", "display_name": "中文名称", "launch_count": 0, "last_launched": ""}]);
        fs::write(
            dir.join("data.json"),
            serde_json::to_string_pretty(&disk).unwrap(),
        )
        .unwrap();
        let before = fs::read_to_string(dir.join("data.json")).unwrap();

        let mut window = store.state.window.clone();
        window.x = Some(676);
        window.y = Some(7);
        window.width = 1390;
        window.height = 265;
        window.icon_size = 36;
        window.topmost = false;
        store.persist_window(&window).unwrap();

        let after: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("data.json")).unwrap()).unwrap();
        assert_eq!(after["window"]["x"], 676);
        assert_eq!(after["window"]["height"], 265);
        assert_eq!(after["window"]["topmost"], false);
        assert_eq!(after["window"]["icon_size"], 36);
        // Foreign change survived, Chinese text is not escaped, backup is the old file.
        assert_eq!(after["items"][0]["display_name"], "中文名称");
        let text = fs::read_to_string(dir.join("data.json")).unwrap();
        assert!(text.contains("中文名称"));
        assert!(!text.ends_with('\n'));
        assert_eq!(
            fs::read_to_string(dir.join("data.json.bak")).unwrap(),
            before
        );
        assert!(!dir.join("data.json.tmp").exists());
        assert_eq!(store.state.window.x, Some(676));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn record_launch_increments_count_and_stamps_time() {
        let dir = temp_dir("launch");
        fs::create_dir_all(&dir).unwrap();
        let mut raw = state_to_raw(&AppState::default());
        raw["items"] = json!([
            {"id": "a", "display_name": "A", "category_id": "files", "launch_count": 2, "last_launched": "2026-12-17T15:39:01+00:00"},
            {"id": "b", "display_name": "B", "category_id": "files", "launch_count": 0, "last_launched": ""}
        ]);
        fs::write(
            dir.join("data.json"),
            serde_json::to_string_pretty(&raw).unwrap(),
        )
        .unwrap();
        let mut store = Store::open(&dir).unwrap();
        assert_eq!(store.state.items[0].launch_count, 2);
        assert!(store.record_launch("a"));
        let after: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("data.json")).unwrap()).unwrap();
        assert_eq!(after["items"][0]["launch_count"], 3);
        let stamp = after["items"][0]["last_launched"].as_str().unwrap();
        assert!(
            stamp.ends_with("+00:00") && stamp > "2026-12-17T15:39:01+00:00",
            "{stamp}"
        );
        assert_eq!(after["items"][1]["launch_count"], 0);
        assert_eq!(store.state.items[0].launch_count, 3);
        assert_eq!(store.state.items[0].last_launched, stamp);
        assert!(!store.record_launch("missing-id"));

        assert!(store.set_missing("b", true));
        let after: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("data.json")).unwrap()).unwrap();
        assert_eq!(after["items"][1]["missing"], true);
        assert!(store.state.items[1].missing);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn runtime_window_keeps_compact_dock_sizes() {
        let dir = temp_dir("runtime-window");
        let mut raw = state_to_raw(&AppState::default());
        raw["window"] = json!({
            "x": 676, "y": 7, "width": 1390, "height": 265,
            "sidebar_width": 172, "icon_size": 36, "sidebar_collapsed": false,
            "auto_hide_enabled": true, "topmost": false
        });
        fs::write(
            dir.join("data.json"),
            serde_json::to_string_pretty(&raw).unwrap(),
        )
        .unwrap();
        let store = Store::open(&dir).unwrap();
        // The Python-compatible view keeps its 380 floor ...
        assert_eq!(store.state.window.height, 380);
        // ... while the window restore honours the saved 265 px compact dock.
        let runtime = store.runtime_window();
        assert_eq!(runtime.height, 265);
        assert_eq!(runtime.width, 1390);
        assert_eq!(runtime.x, Some(676));
        assert!(!runtime.topmost);
        // Runtime minimums still apply.
        raw["window"]["height"] = json!(40);
        raw["window"]["width"] = json!(100);
        fs::write(
            dir.join("data.json"),
            serde_json::to_string_pretty(&raw).unwrap(),
        )
        .unwrap();
        let store = Store::open(&dir).unwrap();
        let runtime = store.runtime_window();
        assert_eq!(runtime.width, crate::models::WINDOW_MIN_WIDTH);
        assert_eq!(runtime.height, crate::models::WINDOW_MIN_HEIGHT);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_must_stay_inside_icons_and_vault() {
        let dir = temp_dir("paths");
        let store = Store::open(&dir).unwrap();
        let mut item = DockItem {
            icon_cache_path: "icons/a-v4.png".into(),
            vault_relative_path: "vault/id/app.lnk".into(),
            ..DockItem::default()
        };
        assert_eq!(
            store.icon_file(&item),
            Some(dir.join("icons").join("a-v4.png"))
        );
        assert_eq!(
            store.vault_path(&item),
            Some(dir.join("vault").join("id").join("app.lnk"))
        );
        item.icon_cache_path = "../data.json".into();
        assert_eq!(store.icon_file(&item), None);
        item.icon_cache_path = "vault/a.png".into();
        assert_eq!(store.icon_file(&item), None);
        item.icon_cache_path = String::new();
        assert_eq!(store.icon_file(&item), None);
        item.vault_relative_path = "icons/a.png".into();
        assert_eq!(store.vault_path(&item), None);
        item.vault_relative_path = "vault/../data.json".into();
        assert_eq!(store.vault_path(&item), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_data_dir_resolves_to_the_repository_folder() {
        // The makefile-style `DeskNestData` sits next to `src/` and `crates/`.
        let dir = default_data_dir();
        assert_eq!(
            dir.file_name().and_then(|n| n.to_str()),
            Some("DeskNestData"),
            "{}",
            dir.display()
        );
        assert!(dir.join("data.json").is_file(), "{}", dir.display());
    }

    #[test]
    fn corrupt_primary_falls_back_to_backup() {
        let dir = temp_dir("backup");
        let mut state = AppState {
            categories: vec![Category {
                id: "files".into(),
                name: "文件".into(),
                color: "#BF5AF2".into(),
                order: 0,
            }],
            ..AppState::default()
        };
        state.window.icon_size = 64;
        fs::write(dir.join("data.json"), "{ not json").unwrap();
        fs::write(
            dir.join("data.json.bak"),
            serde_json::to_string_pretty(&state_to_raw(&state)).unwrap(),
        )
        .unwrap();
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.state.categories.len(), 1);
        assert_eq!(store.state.window.icon_size, 64);
        let _ = fs::remove_dir_all(&dir);
    }
}
