//! Vault operations: importing, moving, recycling and organising the files
//! kept in `vault/`, plus category CRUD, sorting and the one-time schema
//! migrations. A direct port of the legacy `vault.py`, with every platform
//! detail (desktop folders, `.lnk` targets, Recycle Bin) injected through
//! [`VaultEnv`] so this crate stays free of Win32.

use crate::models::{
    AppState, Category, DEFAULT_CATEGORY_SPECS, DockItem, SCHEMA_VERSION, is_virtual_category,
};
use crate::store::{Store, now_iso};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

const FILE_EXTENSIONS: &[&str] = &[
    ".txt", ".md", ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".csv", ".json",
    ".xml", ".yaml", ".yml", ".py", ".ps1", ".bat", ".cmd", ".zip", ".rar", ".7z", ".tar", ".gz",
    ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp", ".svg", ".mp3", ".wav", ".flac", ".mp4",
    ".mkv", ".avi", ".mov", ".webm",
];

const GAME_HINTS: &[&str] = &[
    "game",
    "steam",
    "epic games",
    "battle.net",
    "minecraft",
    "roblox",
    "league of legends",
    "valorant",
    "counter-strike",
    "dota",
    "原神",
    "崩坏",
    "星穹铁道",
    "永劫无间",
    "幻兽帕鲁",
    "黑神话",
    "wuthering",
    "granblue",
    "fantasy",
    "demo",
    "代驾",
];

/// Executables and installers that land straight in 软件.
const SOFTWARE_EXTENSIONS: &[&str] = &[".exe", ".msi", ".msix", ".appx"];
const SOFTWARE_HINTS: &[&str] = &["setup", "installer", "install", "安装包", "安装程序"];

/// A `.lnk` pointing at a program launcher counts as 软件, unless the program
/// is a system maintenance utility; those stay in 工具 with script and
/// control-panel launchers.
const TOOL_TARGET_HINTS: &[&str] = &[
    "uninstall",
    "diskgenius",
    "hwinfo",
    "aomei",
    "partition",
    "分区",
    "硬件",
    "cpu-z",
    "gpu-z",
    "crystaldisk",
    "winrar",
    "7-zip",
    "regedit",
    "autoruns",
    "processhacker",
    "sysinternals",
    "cmd.exe",
    "powershell",
    "control.exe",
    "regedit.exe",
    "taskmgr",
];

const SYSTEM_TARGET_MARKERS: &[&str] = &[
    "\\windows\\system32\\",
    "\\windows\\syswow64\\",
    "\\windows\\explorer.exe",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// Ordinary validation or filesystem failure; the message is user-facing.
    Message(String),
    /// The path is protected and must not be moved into the vault.
    Protected(String),
    /// A move target already exists.
    Conflict(String),
}

impl VaultError {
    fn msg(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultError::Message(text)
            | VaultError::Protected(text)
            | VaultError::Conflict(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for VaultError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemFailure {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportResult {
    pub imported: Vec<DockItem>,
    pub failed: Vec<ItemFailure>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportResult {
    pub moved: Vec<DockItem>,
    pub failed: Vec<ItemFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    Name,
    Type,
    Added,
}

impl SortMode {
    pub fn label(self) -> &'static str {
        match self {
            SortMode::Name => "名称",
            SortMode::Type => "类型",
            SortMode::Added => "添加时间",
        }
    }
}

/// Platform hooks the vault needs from the host.
pub trait VaultEnv {
    /// User desktop first, then public desktop (when present).
    fn desktop_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    /// Resolves the target of a `.lnk` shortcut; empty when unknown.
    fn shortcut_target(&self, _path: &Path) -> String {
        String::new()
    }
    /// Sends paths to the Recycle Bin.
    fn recycle(&self, _paths: &[PathBuf]) -> Result<(), String> {
        Err("回收站不可用".to_owned())
    }
    fn env_var(&self, name: &str) -> Option<String> {
        std::env::var_os(name)
            .map(|v| v.to_string_lossy().into_owned())
            .filter(|v| !v.is_empty())
    }
}

pub struct Vault<'a> {
    pub store: &'a mut Store,
    pub env: &'a dyn VaultEnv,
    target_cache: HashMap<String, String>,
}

impl<'a> Vault<'a> {
    pub fn new(store: &'a mut Store, env: &'a dyn VaultEnv) -> Self {
        Self {
            store,
            env,
            target_cache: HashMap::new(),
        }
    }

    fn state(&self) -> &AppState {
        &self.store.state
    }

    fn save(&mut self) -> Result<(), VaultError> {
        self.store
            .save()
            .map_err(|err| VaultError::msg(format!("保存失败：{err}")))
    }

    fn item_for_id(&self, item_id: &str) -> Option<DockItem> {
        self.state().items.iter().find(|i| i.id == item_id).cloned()
    }

    fn item_path(&self, item: &DockItem) -> Result<PathBuf, VaultError> {
        self.store
            .vault_path(item)
            .ok_or_else(|| VaultError::msg("物品路径不在 DeskNest 仓库中"))
    }

    fn resolved_target(&mut self, path: &Path) -> String {
        let key = path.to_string_lossy().to_lowercase();
        if let Some(found) = self.target_cache.get(&key) {
            return found.clone();
        }
        let target = self.env.shortcut_target(path).to_lowercase();
        self.target_cache.insert(key, target.clone());
        target
    }

    fn has_category(&self, id: &str) -> bool {
        self.state().categories.iter().any(|c| c.id == id)
    }

    /// First category an item can live in; 常用 is a virtual view.
    pub fn home_category_id(&self) -> String {
        self.state()
            .categories
            .iter()
            .find(|c| !is_virtual_category(&c.id))
            .or_else(|| self.state().categories.first())
            .map(|c| c.id.clone())
            .unwrap_or_default()
    }

    fn auto_category_id(&mut self, display_name: &str, path: &Path, kind: &str) -> String {
        let haystack = format!("{display_name} {}", path.display()).to_lowercase();
        if self.has_category("games") && GAME_HINTS.iter().any(|hint| haystack.contains(hint)) {
            return "games".to_owned();
        }
        let suffix = suffix_lower(path);
        let target = if kind == "shortcut" {
            self.resolved_target(path)
        } else {
            String::new()
        };
        let toolish = TOOL_TARGET_HINTS
            .iter()
            .any(|hint| format!("{haystack} {target}").contains(hint))
            || SYSTEM_TARGET_MARKERS
                .iter()
                .any(|marker| target.contains(marker));
        let program_like = kind == "program"
            || suffix
                .as_deref()
                .is_some_and(|s| SOFTWARE_EXTENSIONS.contains(&s))
            || target.ends_with(".exe")
            || SOFTWARE_HINTS.iter().any(|hint| haystack.contains(hint));
        if self.has_category("software") && program_like && !toolish {
            return "software".to_owned();
        }
        if self.has_category("files")
            && (kind == "file"
                || kind == "folder"
                || suffix
                    .as_deref()
                    .is_some_and(|s| FILE_EXTENSIONS.contains(&s)))
        {
            return "files".to_owned();
        }
        if self.has_category("tools") {
            return "tools".to_owned();
        }
        self.home_category_id()
    }

    // ------------------------------------------------------------------
    // Migrations
    // ------------------------------------------------------------------

    /// One-time 工具 → 软件 re-evaluation of items that are really programs.
    pub fn reclassify_tools_as_software(&mut self) -> Result<usize, VaultError> {
        if self.state().auto_classify_version >= 2 || !self.has_category("software") {
            return Ok(0);
        }
        let tools_items: Vec<DockItem> = self
            .state()
            .items
            .iter()
            .filter(|i| i.category_id == "tools")
            .cloned()
            .collect();
        let mut to_move: Vec<String> = Vec::new();
        for item in &tools_items {
            let Ok(path) = self.item_path(item) else {
                continue;
            };
            if self.auto_category_id(&item.display_name, &path, &item.kind) == "software" {
                to_move.push(item.id.clone());
            }
        }
        let moved = to_move.len();
        for id in &to_move {
            if let Some(item) = self.store.state.item_mut(id) {
                item.category_id = "software".to_owned();
            }
        }
        let ids: Vec<String> = self
            .store
            .state
            .categories
            .iter()
            .map(|c| c.id.clone())
            .collect();
        for id in ids {
            self.renumber_items(&id);
        }
        self.store.state.auto_classify_version = self.store.state.auto_classify_version.max(2);
        self.save()?;
        Ok(moved)
    }

    /// Adds categories that a newer schema introduced, keeping user edits.
    pub fn seed_new_default_categories(&mut self) -> Result<Vec<String>, VaultError> {
        let mut added: Vec<String> = Vec::new();
        let removed_legacy = self.state().categories.iter().any(|c| c.id == "all");
        if removed_legacy {
            self.store.state.categories.retain(|c| c.id != "all");
            self.renumber_categories();
        }
        if removed_legacy || self.state().items.iter().any(|i| i.category_id == "all") {
            let home = self.home_category_id();
            for item in &mut self.store.state.items {
                if item.category_id == "all" {
                    item.category_id = home.clone();
                }
            }
            let ids: Vec<String> = self
                .store
                .state
                .categories
                .iter()
                .map(|c| c.id.clone())
                .collect();
            for id in ids {
                self.renumber_items(&id);
            }
        }
        let mut existing: HashSet<String> = self
            .state()
            .categories
            .iter()
            .map(|c| c.id.clone())
            .collect();
        let version = self.state().schema_version;
        let mut wanted: Vec<&str> = Vec::new();
        if version < 2 {
            wanted.push("software");
        }
        if version < 5 {
            wanted.push("ai");
        }
        for (position, (cid, name, color)) in DEFAULT_CATEGORY_SPECS.iter().enumerate() {
            if !wanted.contains(cid) || existing.contains(*cid) {
                continue;
            }
            let at = position.min(self.store.state.categories.len());
            self.store.state.categories.insert(
                at,
                Category {
                    id: (*cid).to_owned(),
                    name: (*name).to_owned(),
                    color: (*color).to_owned(),
                    order: position as i64,
                },
            );
            existing.insert((*cid).to_owned());
            added.push((*cid).to_owned());
        }
        for (order, category) in self.store.state.categories.iter_mut().enumerate() {
            category.order = order as i64;
        }
        let migrated = self.store.state.schema_version < SCHEMA_VERSION;
        self.store.state.schema_version = SCHEMA_VERSION;
        if !added.is_empty() || migrated || removed_legacy {
            self.save()?;
        }
        Ok(added)
    }

    /// Moves items that an early version stored directly in the virtual 常用
    /// view into real categories.
    pub fn auto_classify_legacy_items(&mut self) -> Result<usize, VaultError> {
        if self.state().auto_classify_version >= 1 {
            return Ok(0);
        }
        let legacy: Vec<DockItem> = self
            .state()
            .items
            .iter()
            .filter(|i| i.category_id == "favorites")
            .cloned()
            .collect();
        let mut moved = 0;
        for item in &legacy {
            let Ok(path) = self.item_path(item) else {
                continue;
            };
            let target = self.auto_category_id(&item.display_name, &path, &item.kind);
            if target != item.category_id
                && let Some(entry) = self.store.state.item_mut(&item.id)
            {
                entry.category_id = target;
                moved += 1;
            }
        }
        let ids: Vec<String> = self
            .store
            .state
            .categories
            .iter()
            .map(|c| c.id.clone())
            .collect();
        for id in ids {
            self.renumber_items(&id);
        }
        self.store.state.auto_classify_version = 1;
        self.save()?;
        Ok(moved)
    }

    /// Re-checks which items still exist in the vault and reports unregistered
    /// top-level directories left in `vault/` (kept untouched).
    pub fn reconcile(&mut self) -> Result<Vec<String>, VaultError> {
        let mut referenced: HashSet<String> = HashSet::new();
        for item in &self.store.state.items {
            if let Some(Component::Normal(first)) =
                Path::new(&item.vault_relative_path).components().next()
            {
                referenced.insert(first.to_string_lossy().into_owned());
            }
        }
        let mut changes: Vec<(String, bool)> = Vec::new();
        for item in &self.store.state.items {
            let missing = match self.store.vault_path(item) {
                Some(path) => !path.exists(),
                None => true,
            };
            if item.missing != missing {
                changes.push((item.id.clone(), missing));
            }
        }
        for (id, missing) in changes {
            if let Some(item) = self.store.state.item_mut(&id) {
                item.missing = missing;
            }
        }
        let mut orphans: Vec<String> = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.store.vault_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with('.') && !referenced.contains(&name) {
                    orphans.push(name);
                }
            }
        }
        orphans.sort();
        self.save()?;
        Ok(orphans)
    }

    // ------------------------------------------------------------------
    // Import
    // ------------------------------------------------------------------

    pub fn import_paths(
        &mut self,
        paths: &[PathBuf],
        category_id: &str,
        copy_only: bool,
    ) -> ImportResult {
        let mut result = ImportResult::default();
        let category = if self.has_category(category_id) {
            category_id.to_owned()
        } else {
            self.home_category_id()
        };
        for raw_path in paths {
            match self.import_one(raw_path, &category, copy_only) {
                Ok(item) => result.imported.push(item),
                Err(err) => result.failed.push(ItemFailure {
                    path: raw_path.display().to_string(),
                    message: err.to_string(),
                }),
            }
        }
        result
    }

    fn import_one(
        &mut self,
        source: &Path,
        category_id: &str,
        copy_only: bool,
    ) -> Result<DockItem, VaultError> {
        if !source.exists() {
            return Err(VaultError::msg("源文件不存在"));
        }
        let source = fs::canonicalize(source)
            .map_err(|err| VaultError::msg(format!("无法访问源文件：{err}")))?;
        self.validate_source(&source)?;

        let item_id = uuid::Uuid::new_v4().simple().to_string();
        let item_dir = self.store.vault_dir.join(&item_id);
        fs::create_dir(&item_dir)
            .map_err(|err| VaultError::msg(format!("无法创建仓库目录：{err}")))?;
        let file_name = source
            .file_name()
            .map(OsString::from)
            .ok_or_else(|| VaultError::msg("源文件没有名称"))?;
        let destination = item_dir.join(&file_name);

        let used_copy = if copy_only {
            match copy_path(&source, &destination, true) {
                Ok(()) if destination.exists() => true,
                Ok(()) => {
                    cleanup_failed_import(&item_dir, &destination, &source, true);
                    return Err(VaultError::msg("文件复制未完成"));
                }
                Err(err) => {
                    cleanup_failed_import(&item_dir, &destination, &source, true);
                    return Err(err);
                }
            }
        } else {
            match fs::rename(&source, &destination) {
                Ok(()) => {
                    if source.exists() || !destination.exists() {
                        cleanup_failed_import(&item_dir, &destination, &source, false);
                        return Err(VaultError::msg("文件移动未完成，源文件已保留"));
                    }
                    false
                }
                Err(_) => {
                    if destination.exists() {
                        remove_path(&destination);
                    }
                    match copy_path(&source, &destination, true) {
                        Ok(()) if destination.exists() => {
                            // `fs::rename` cannot cross volumes (the desktop is
                            // usually on C:, the vault on E:). Finish a real
                            // move like `shutil.move`: copy, verify, delete the
                            // source. If the delete is refused, keep the
                            // verified copy and report it as retained.
                            let removed = if source.is_dir() {
                                fs::remove_dir_all(&source)
                            } else {
                                fs::remove_file(&source)
                            };
                            removed.is_err() || source.exists()
                        }
                        Ok(()) => {
                            cleanup_failed_import(&item_dir, &destination, &source, false);
                            return Err(VaultError::msg("文件复制未完成"));
                        }
                        Err(err) => {
                            cleanup_failed_import(&item_dir, &destination, &source, false);
                            return Err(err);
                        }
                    }
                }
            }
        };

        let relative = relative_to_posix(&self.store.data_dir, &destination)
            .ok_or_else(|| VaultError::msg("仓库路径无效"))?;
        let suffix = suffix_lower(&source);
        let display_name = if matches!(suffix.as_deref(), Some(".lnk") | Some(".url")) {
            source
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            file_name.to_string_lossy().into_owned()
        };
        let kind = kind_for(&destination).to_owned();
        let category_id = if is_virtual_category(category_id) {
            self.auto_category_id(&display_name, &destination, &kind)
        } else {
            category_id.to_owned()
        };
        let order = self
            .state()
            .items
            .iter()
            .filter(|i| i.category_id == category_id)
            .map(|i| i.order)
            .max()
            .unwrap_or(-1)
            + 1;
        let all_order = self
            .state()
            .items
            .iter()
            .map(|i| i.all_order)
            .max()
            .unwrap_or(-1)
            + 1;
        let item = DockItem {
            id: item_id,
            display_name,
            vault_relative_path: relative,
            category_id,
            order,
            all_order,
            kind,
            original_path: strip_verbatim(&source),
            source_root: self.source_root(&source),
            source_retained: used_copy,
            imported_at: now_iso(),
            ..DockItem::default()
        };
        self.store.state.items.push(item.clone());
        self.save()?;
        Ok(item)
    }

    fn validate_source(&self, source: &Path) -> Result<(), VaultError> {
        if source.parent().is_none() {
            return Err(VaultError::Protected("不能移动磁盘根目录".to_owned()));
        }
        let attrs = fs::symlink_metadata(source)
            .map(|meta| file_attributes(&meta))
            .unwrap_or(0);
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(VaultError::Protected(
                "暂不支持移动符号链接或目录联接".to_owned(),
            ));
        }
        let mut protected: Vec<PathBuf> = vec![self.store.data_dir.clone()];
        for name in ["WINDIR", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
            if let Some(value) = self.env.env_var(name) {
                protected.push(PathBuf::from(value));
            }
        }
        for root in &protected {
            if is_under(source, root) {
                return Err(VaultError::Protected(format!(
                    "受保护目录不能移入：{}",
                    root.display()
                )));
            }
        }
        if is_under(&self.store.data_dir, source) {
            return Err(VaultError::Protected(
                "不能把 DeskNest 数据目录本身移入仓库".to_owned(),
            ));
        }
        Ok(())
    }

    fn source_root(&self, source: &Path) -> String {
        let dirs = self.env.desktop_dirs();
        if let Some(first) = dirs.first()
            && is_under(source, first)
        {
            return "user_desktop".to_owned();
        }
        if dirs.len() > 1 && is_under(source, &dirs[1]) {
            return "public_desktop".to_owned();
        }
        "other".to_owned()
    }

    // ------------------------------------------------------------------
    // Export / delete
    // ------------------------------------------------------------------

    pub fn move_items_to(
        &mut self,
        item_ids: &[String],
        destination_dir: &Path,
        overwrite: bool,
        rename_on_conflict: bool,
    ) -> Result<ExportResult, VaultError> {
        let destination_dir = expand_user(destination_dir, self.env);
        if !destination_dir.is_dir() {
            return Err(VaultError::msg("目标文件夹不存在"));
        }
        let mut result = ExportResult::default();
        for item_id in item_ids {
            let Some(item) = self.item_for_id(item_id) else {
                result.failed.push(ItemFailure {
                    path: item_id.clone(),
                    message: "图标记录不存在".to_owned(),
                });
                continue;
            };
            let outcome: Result<(), VaultError> = (|| {
                let source = self.item_path(&item)?;
                let name = source
                    .file_name()
                    .map(OsString::from)
                    .ok_or_else(|| VaultError::msg("物品没有文件名"))?;
                let mut destination = destination_dir.join(&name);
                if destination.exists() {
                    if rename_on_conflict {
                        destination = next_available(&destination);
                    } else if overwrite {
                        remove_path(&destination);
                    } else {
                        return Err(VaultError::Conflict(format!(
                            "目标位置已存在：{}",
                            destination
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        )));
                    }
                }
                move_path(&source, &destination)?;
                if source.exists() || !destination.exists() {
                    return Err(VaultError::msg("移出未完成"));
                }
                self.remove_item_record(&item.id);
                cleanup_empty_item_dir(&source, &self.store.vault_dir);
                Ok(())
            })();
            match outcome {
                Ok(()) => result.moved.push(item),
                Err(err) => result.failed.push(ItemFailure {
                    path: item.display_name.clone(),
                    message: err.to_string(),
                }),
            }
        }
        self.save()?;
        Ok(result)
    }

    /// Called after an outbound drag-and-drop: items whose file no longer
    /// exists in the vault (the target moved them) are dropped from the list.
    pub fn finalize_external_move(&mut self, item_ids: &[String]) -> Vec<String> {
        let mut warnings: Vec<String> = Vec::new();
        let mut changed = false;
        for item_id in item_ids {
            let Some(item) = self.item_for_id(item_id) else {
                continue;
            };
            let path = self.store.vault_path(&item);
            if let Some(existing) = &path
                && existing.exists()
            {
                warnings.push(format!("{} 仍留在仓库，未从列表移除", item.display_name));
                continue;
            }
            self.remove_item_record(&item.id);
            if let Some(existing) = &path {
                cleanup_empty_item_dir(existing, &self.store.vault_dir);
            }
            changed = true;
        }
        if changed {
            let _ = self.store.save();
        }
        warnings
    }

    pub fn delete_to_recycle_bin(
        &mut self,
        item_ids: &[String],
    ) -> (Vec<DockItem>, Vec<ItemFailure>) {
        let mut deleted: Vec<DockItem> = Vec::new();
        let mut failed: Vec<ItemFailure> = Vec::new();
        for item_id in item_ids {
            let Some(item) = self.item_for_id(item_id) else {
                failed.push(ItemFailure {
                    path: item_id.clone(),
                    message: "图标记录不存在".to_owned(),
                });
                continue;
            };
            let path = match self.item_path(&item) {
                Ok(path) => path,
                Err(err) => {
                    failed.push(ItemFailure {
                        path: item.display_name.clone(),
                        message: err.to_string(),
                    });
                    continue;
                }
            };
            match self.env.recycle(std::slice::from_ref(&path)) {
                Ok(()) => {
                    deleted.push(item.clone());
                    self.remove_item_record(&item.id);
                    cleanup_empty_item_dir(&path, &self.store.vault_dir);
                }
                Err(message) => failed.push(ItemFailure {
                    path: item.display_name.clone(),
                    message,
                }),
            }
        }
        if !deleted.is_empty() {
            let _ = self.store.save();
        }
        (deleted, failed)
    }

    pub fn remove_missing_records(&mut self, item_ids: &[String]) -> Result<(), VaultError> {
        let missing: Vec<String> = self
            .state()
            .items
            .iter()
            .filter(|i| i.missing && item_ids.contains(&i.id))
            .map(|i| i.id.clone())
            .collect();
        for id in missing {
            self.remove_item_record(&id);
        }
        self.save()
    }

    // ------------------------------------------------------------------
    // Categories
    // ------------------------------------------------------------------

    pub fn add_category(&mut self, name: &str, color: &str) -> Result<Category, VaultError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(VaultError::msg("分类名称不能为空"));
        }
        let category = Category {
            id: uuid::Uuid::new_v4().simple().to_string(),
            name: name.chars().take(40).collect(),
            color: color.to_owned(),
            order: self.state().categories.len() as i64,
        };
        self.store.state.categories.push(category.clone());
        self.save()?;
        Ok(category)
    }

    pub fn rename_category(&mut self, category_id: &str, name: &str) -> Result<(), VaultError> {
        self.ensure_category(category_id)?;
        let name = name.trim();
        if name.is_empty() {
            return Err(VaultError::msg("分类名称不能为空"));
        }
        let trimmed: String = name.chars().take(40).collect();
        if let Some(category) = self
            .store
            .state
            .categories
            .iter_mut()
            .find(|c| c.id == category_id)
        {
            category.name = trimmed;
        }
        self.save()
    }

    pub fn set_category_color(&mut self, category_id: &str, color: &str) -> Result<(), VaultError> {
        self.ensure_category(category_id)?;
        if let Some(category) = self
            .store
            .state
            .categories
            .iter_mut()
            .find(|c| c.id == category_id)
        {
            category.color = color.to_owned();
        }
        self.save()
    }

    pub fn move_category(&mut self, category_id: &str, delta: i64) -> Result<bool, VaultError> {
        let mut categories: Vec<Category> = self.state().categories.clone();
        categories.sort_by_key(|c| c.order);
        let Some(index) = categories.iter().position(|c| c.id == category_id) else {
            return Ok(false);
        };
        let target = (index as i64 + delta).clamp(0, categories.len() as i64 - 1) as usize;
        self.reorder_category(category_id, target)
    }

    pub fn reorder_category(
        &mut self,
        category_id: &str,
        target_index: usize,
    ) -> Result<bool, VaultError> {
        let mut categories: Vec<Category> = self.state().categories.clone();
        categories.sort_by_key(|c| c.order);
        let Some(source_index) = categories.iter().position(|c| c.id == category_id) else {
            return Ok(false);
        };
        let target_index = target_index.min(categories.len().saturating_sub(1));
        if target_index == source_index {
            return Ok(false);
        }
        let category = categories.remove(source_index);
        categories.insert(target_index, category);
        for (order, entry) in categories.iter_mut().enumerate() {
            entry.order = order as i64;
        }
        self.store.state.categories = categories;
        self.save()?;
        Ok(true)
    }

    pub fn delete_category(
        &mut self,
        category_id: &str,
        target_id: &str,
    ) -> Result<(), VaultError> {
        if is_virtual_category(category_id) || is_virtual_category(target_id) {
            return Err(VaultError::msg("常用是视图，不能删除也不能作为承接分类"));
        }
        if self.state().categories.len() <= 1 {
            return Err(VaultError::msg("至少需要保留一个分类"));
        }
        if category_id == target_id {
            return Err(VaultError::msg("承接分类不能是当前分类"));
        }
        self.ensure_category(category_id)?;
        self.ensure_category(target_id)?;
        for item in &mut self.store.state.items {
            if item.category_id == category_id {
                item.category_id = target_id.to_owned();
            }
        }
        self.store.state.categories.retain(|c| c.id != category_id);
        self.renumber_categories();
        self.renumber_items(target_id);
        self.save()
    }

    // ------------------------------------------------------------------
    // Items: order, pins, sort
    // ------------------------------------------------------------------

    pub fn reorder_items(
        &mut self,
        item_ids: &[String],
        category_id: &str,
        insert_index: i64,
    ) -> Result<(), VaultError> {
        self.ensure_category(category_id)?;
        if category_id == "favorites" {
            return self.pin_items(item_ids, Some(insert_index));
        }
        let mut selected: Vec<String> = Vec::new();
        for id in item_ids {
            if self.state().items.iter().any(|i| &i.id == id) && !selected.contains(id) {
                selected.push(id.clone());
            }
        }
        if selected.is_empty() {
            return Ok(());
        }
        let selected_set: HashSet<&str> = selected.iter().map(String::as_str).collect();
        let mut source_categories: Vec<String> = Vec::new();
        for item in &self.state().items {
            if selected_set.contains(item.id.as_str())
                && item.category_id != category_id
                && !source_categories.contains(&item.category_id)
            {
                source_categories.push(item.category_id.clone());
            }
        }
        let mut target_items: Vec<DockItem> = self
            .state()
            .items
            .iter()
            .filter(|i| i.category_id == category_id && !selected_set.contains(i.id.as_str()))
            .cloned()
            .collect();
        target_items.sort_by_key(|i| i.order);
        let mut target_ids: Vec<String> = target_items.into_iter().map(|i| i.id).collect();
        let index = insert_index.clamp(0, target_ids.len() as i64) as usize;
        target_ids.splice(index..index, selected);
        for (order, id) in target_ids.iter().enumerate() {
            if let Some(item) = self.store.state.item_mut(id) {
                item.category_id = category_id.to_owned();
                item.order = order as i64;
            }
        }
        for source in source_categories {
            self.renumber_items(&source);
        }
        self.save()
    }

    fn pin_items(
        &mut self,
        item_ids: &[String],
        insert_index: Option<i64>,
    ) -> Result<(), VaultError> {
        let mut selected: Vec<String> = Vec::new();
        for id in item_ids {
            if self.state().items.iter().any(|i| &i.id == id) && !selected.contains(id) {
                selected.push(id.clone());
            }
        }
        if selected.is_empty() {
            return Ok(());
        }
        let selected_set: HashSet<&str> = selected.iter().map(String::as_str).collect();
        let mut others: Vec<DockItem> = self
            .state()
            .items
            .iter()
            .filter(|i| i.pinned && !selected_set.contains(i.id.as_str()))
            .cloned()
            .collect();
        others.sort_by(|a, b| {
            (a.favorite_order, a.all_order, &a.id).cmp(&(b.favorite_order, b.all_order, &b.id))
        });
        let mut ordered: Vec<String> = others.into_iter().map(|i| i.id).collect();
        let len = ordered.len() as i64;
        let index = match insert_index {
            Some(value) if (0..=len).contains(&value) => value as usize,
            _ => ordered.len(),
        };
        ordered.splice(index..index, selected);
        for (order, id) in ordered.iter().enumerate() {
            if let Some(item) = self.store.state.item_mut(id) {
                item.pinned = true;
                item.favorite_order = order as i64;
            }
        }
        self.save()
    }

    pub fn unpin_items(&mut self, item_ids: &[String]) -> Result<(), VaultError> {
        let mut changed = false;
        for item in &mut self.store.state.items {
            if item_ids.contains(&item.id) && item.pinned {
                item.pinned = false;
                item.favorite_order = -1;
                changed = true;
            }
        }
        if changed {
            self.renumber_favorites();
            self.save()?;
        }
        Ok(())
    }

    fn renumber_favorites(&mut self) {
        let mut pinned: Vec<(String, i64, i64)> = self
            .store
            .state
            .items
            .iter()
            .filter(|i| i.pinned)
            .map(|i| (i.id.clone(), i.favorite_order, i.all_order))
            .collect();
        pinned.sort_by(|a, b| (a.1, a.2, &a.0).cmp(&(b.1, b.2, &b.0)));
        for (order, (id, _, _)) in pinned.into_iter().enumerate() {
            if let Some(item) = self.store.state.item_mut(&id) {
                item.favorite_order = order as i64;
            }
        }
    }

    pub fn sort_category(&mut self, category_id: &str, mode: SortMode) -> Result<(), VaultError> {
        self.ensure_category(category_id)?;
        if category_id == "favorites" {
            let mut pinned: Vec<DockItem> = self
                .state()
                .items
                .iter()
                .filter(|i| i.pinned)
                .cloned()
                .collect();
            match mode {
                SortMode::Name => pinned.sort_by(|a, b| {
                    (a.display_name.to_lowercase(), a.favorite_order)
                        .cmp(&(b.display_name.to_lowercase(), b.favorite_order))
                }),
                SortMode::Type => pinned.sort_by(|a, b| {
                    (type_key(a), a.display_name.to_lowercase(), a.favorite_order).cmp(&(
                        type_key(b),
                        b.display_name.to_lowercase(),
                        b.favorite_order,
                    ))
                }),
                SortMode::Added => pinned.sort_by(|a, b| {
                    (&a.imported_at, a.favorite_order).cmp(&(&b.imported_at, b.favorite_order))
                }),
            }
            for (order, item) in pinned.iter().enumerate() {
                if let Some(entry) = self.store.state.item_mut(&item.id) {
                    entry.favorite_order = order as i64;
                }
            }
            return self.save();
        }
        let mut items: Vec<DockItem> = self
            .state()
            .items
            .iter()
            .filter(|i| i.category_id == category_id)
            .cloned()
            .collect();
        match mode {
            SortMode::Name => items.sort_by(|a, b| {
                (a.display_name.to_lowercase(), a.order)
                    .cmp(&(b.display_name.to_lowercase(), b.order))
            }),
            SortMode::Type => items.sort_by(|a, b| {
                (type_key(a), a.display_name.to_lowercase(), a.order).cmp(&(
                    type_key(b),
                    b.display_name.to_lowercase(),
                    b.order,
                ))
            }),
            SortMode::Added => {
                items.sort_by(|a, b| (&a.imported_at, a.order).cmp(&(&b.imported_at, b.order)))
            }
        }
        for (order, item) in items.iter().enumerate() {
            if let Some(entry) = self.store.state.item_mut(&item.id) {
                entry.order = order as i64;
            }
        }
        self.save()
    }

    pub fn move_items_to_category(
        &mut self,
        item_ids: &[String],
        category_id: &str,
    ) -> Result<(), VaultError> {
        if category_id == "favorites" {
            return self.pin_items(item_ids, None);
        }
        self.unpin_items(item_ids)?;
        self.reorder_items(item_ids, category_id, 1_000_000_000)
    }

    pub fn rename_item(&mut self, item_id: &str, display_name: &str) -> Result<(), VaultError> {
        if self.item_for_id(item_id).is_none() {
            return Err(VaultError::msg("图标记录不存在"));
        }
        let display_name = display_name.trim();
        if display_name.is_empty() {
            return Err(VaultError::msg("显示名称不能为空"));
        }
        let trimmed: String = display_name.chars().take(260).collect();
        if let Some(item) = self.store.state.item_mut(item_id) {
            item.display_name = trimmed;
        }
        self.save()
    }

    /// Updates the cached icon path in memory; call [`Store::save`] to persist.
    pub fn set_icon_cache(&mut self, item_id: &str, relative_path: &str) {
        if let Some(item) = self.store.state.item_mut(item_id) {
            item.icon_cache_path = relative_path.to_owned();
        }
    }

    // ------------------------------------------------------------------
    // Helpers
    // ------------------------------------------------------------------

    fn ensure_category(&self, category_id: &str) -> Result<(), VaultError> {
        if self.has_category(category_id) {
            Ok(())
        } else {
            Err(VaultError::msg("分类不存在"))
        }
    }

    fn remove_item_record(&mut self, item_id: &str) {
        let Some(item) = self.item_for_id(item_id) else {
            return;
        };
        self.store.state.items.retain(|entry| entry.id != item.id);
        self.renumber_items(&item.category_id);
        if item.pinned {
            self.renumber_favorites();
        }
    }

    fn renumber_categories(&mut self) {
        let mut categories = std::mem::take(&mut self.store.state.categories);
        categories.sort_by_key(|c| c.order);
        for (order, category) in categories.iter_mut().enumerate() {
            category.order = order as i64;
        }
        self.store.state.categories = categories;
    }

    fn renumber_items(&mut self, category_id: &str) {
        if is_virtual_category(category_id) {
            return;
        }
        let mut ids: Vec<(String, i64)> = self
            .store
            .state
            .items
            .iter()
            .filter(|i| i.category_id == category_id)
            .map(|i| (i.id.clone(), i.order))
            .collect();
        ids.sort_by_key(|(_, order)| *order);
        for (order, (id, _)) in ids.into_iter().enumerate() {
            if let Some(item) = self.store.state.item_mut(&id) {
                item.order = order as i64;
            }
        }
    }
}

fn type_key(item: &DockItem) -> String {
    suffix_lower(Path::new(&item.display_name)).unwrap_or_else(|| item.kind.clone())
}

/// Lower-case extension including the leading dot (`".png"`), or `None`.
fn suffix_lower(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    if ext.is_empty() {
        None
    } else {
        Some(format!(".{ext}"))
    }
}

fn kind_for(path: &Path) -> &'static str {
    if path.is_dir() {
        return "folder";
    }
    match suffix_lower(path).as_deref() {
        Some(".lnk") => "shortcut",
        Some(".url") => "url",
        Some(".exe") => "program",
        _ => "file",
    }
}

fn relative_to_posix(base: &Path, target: &Path) -> Option<String> {
    let rel = target.strip_prefix(base).ok()?;
    let mut parts: Vec<String> = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn strip_verbatim(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

fn expand_user(path: &Path, env: &dyn VaultEnv) -> PathBuf {
    let text = path.to_string_lossy();
    if (text == "~" || text.starts_with("~/") || text.starts_with(r"~\"))
        && let Some(home) = env.env_var("USERPROFILE").or_else(|| env.env_var("HOME"))
    {
        if text.len() > 2 {
            return PathBuf::from(home).join(&text[2..]);
        }
        return PathBuf::from(home);
    }
    path.to_path_buf()
}

/// Canonical containment test, case-insensitive on Windows paths.
pub fn is_under(path: &Path, parent: &Path) -> bool {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    let path_parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let parent_parts: Vec<String> = parent
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parent_parts.is_empty() || path_parts.len() < parent_parts.len() {
        return false;
    }
    parent_parts
        .iter()
        .zip(path_parts.iter())
        .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn file_attributes(meta: &fs::Metadata) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes()
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        0
    }
}

fn copy_file(src: &Path, dst: &Path) -> io::Result<()> {
    fs::copy(src, dst)?;
    if let Ok(meta) = fs::metadata(src) {
        let _ = fs::set_permissions(dst, meta.permissions());
    }
    Ok(())
}

fn copy_dir_all(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_dir_all(&from, &to)?;
        } else if file_type.is_symlink() {
            // Copy the linked file's content when it is a file; skip linked dirs.
            if fs::metadata(&from).map(|m| m.is_file()).unwrap_or(false) {
                copy_file(&from, &to)?;
            }
        } else {
            copy_file(&from, &to)?;
        }
    }
    Ok(())
}

/// Copies a file or directory tree. `keep_attributes` copies permissions too.
fn copy_path(src: &Path, dst: &Path, keep_attributes: bool) -> Result<(), VaultError> {
    let is_dir = fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false);
    let result = if is_dir {
        copy_dir_all(src, dst)
    } else if keep_attributes {
        copy_file(src, dst)
    } else {
        fs::copy(src, dst).map(|_| ())
    };
    result.map_err(|err| VaultError::msg(format!("复制失败：{err}")))
}

/// Renames `src` to `dst`, falling back to copy + delete across volumes.
fn move_path(src: &Path, dst: &Path) -> Result<(), VaultError> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            if dst.exists() {
                remove_path(dst);
            }
            copy_path(src, dst, false)?;
            let removed = if dst.is_dir() {
                fs::remove_dir_all(src)
            } else {
                fs::remove_file(src)
            };
            removed.map_err(|err| VaultError::msg(format!("移出未完成：{err}")))
        }
    }
}

pub fn remove_path(path: &Path) {
    let meta = fs::symlink_metadata(path);
    match meta {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {
            let _ = fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = fs::remove_file(path);
        }
        Err(_) => {}
    }
}

fn cleanup_failed_import(item_dir: &Path, destination: &Path, source: &Path, copy_only: bool) {
    if destination.exists() && (copy_only || source.exists()) {
        remove_path(destination);
    }
    if item_dir.exists() {
        let empty = fs::read_dir(item_dir)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
        if empty {
            let _ = fs::remove_dir(item_dir);
        }
    }
}

fn cleanup_empty_item_dir(moved_path: &Path, vault_dir: &Path) {
    let Some(parent) = moved_path.parent() else {
        return;
    };
    if parent == vault_dir {
        return;
    }
    if parent.exists()
        && fs::read_dir(parent)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false)
    {
        let _ = fs::remove_dir(parent);
    }
}

fn next_available(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let suffix = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let mut index = 2_u64;
    loop {
        let candidate = path.with_file_name(format!("{stem} ({index}){suffix}"));
        if !candidate.exists() {
            return candidate;
        }
        index += 1;
    }
}
