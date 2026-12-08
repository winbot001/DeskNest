from __future__ import annotations

import os
import shutil
import uuid
from dataclasses import dataclass, field
from pathlib import Path

from .models import (
    DEFAULT_CATEGORY_SPECS,
    INTRODUCED_CATEGORIES,
    SCHEMA_VERSION,
    VIRTUAL_CATEGORY_IDS,
    Category,
    DockItem,
    now_iso,
)
from .platform_win import desktop_dirs, is_under, recycle_paths
from .store import AppStore


FILE_ATTRIBUTE_REPARSE_POINT = 0x0400

FILE_EXTENSIONS = {
    ".txt", ".md", ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx",
    ".csv", ".json", ".xml", ".yaml", ".yml", ".py", ".ps1", ".bat", ".cmd",
    ".zip", ".rar", ".7z", ".tar", ".gz", ".png", ".jpg", ".jpeg", ".gif",
    ".bmp", ".webp", ".svg", ".mp3", ".wav", ".flac", ".mp4", ".mkv", ".avi",
    ".mov", ".webm",
}

GAME_HINTS = (
    "game", "steam", "epic games", "battle.net", "minecraft", "roblox",
    "league of legends", "valorant", "counter-strike", "dota", "原神",
    "崩坏", "星穹铁道", "永劫无间", "幻兽帕鲁", "黑神话", "wuthering",
    "granblue", "fantasy", "demo", "代驾",
)

# Executables and installers that land straight in 软件.
SOFTWARE_EXTENSIONS = {".exe", ".msi", ".msix", ".appx"}
SOFTWARE_HINTS = ("setup", "installer", "install", "安装包", "安装程序")

# A .lnk pointing at a program launcher counts as 软件, unless the program is a
# system maintenance utility. Those stay in 工具, together with script and
# control-panel launchers.
TOOL_TARGET_HINTS = (
    "uninstall", "diskgenius", "hwinfo", "aomei", "partition", "分区", "硬件",
    "cpu-z", "gpu-z", "crystaldisk", "winrar", "7-zip", "regedit", "autoruns",
    "processhacker", "sysinternals", "cmd.exe", "powershell", "control.exe",
    "regedit.exe", "taskmgr",
)

SYSTEM_TARGET_MARKERS = ("\\windows\\system32\\", "\\windows\\syswow64\\", "\\windows\\explorer.exe")


def _shortcut_target(path: Path) -> str:
    """Resolve a .lnk through WScript.Shell; '' when COM is unavailable."""
    try:
        import pythoncom
        from win32com.client import Dispatch
    except Exception:
        return ""
    try:
        pythoncom.CoInitialize()
    except Exception:
        pass
    try:
        return str(Dispatch("WScript.Shell").CreateShortCut(str(path)).TargetPath or "")
    except Exception:
        return ""
    finally:
        try:
            pythoncom.CoUninitialize()
        except Exception:
            pass


class VaultError(Exception):
    pass


class ProtectedPathError(VaultError):
    pass


class DestinationConflict(VaultError):
    def __init__(self, destination: Path) -> None:
        super().__init__(f"目标位置已存在：{destination.name}")
        self.destination = destination


@dataclass
class ItemFailure:
    path: str
    message: str


@dataclass
class ImportResult:
    imported: list[DockItem] = field(default_factory=list)
    failed: list[ItemFailure] = field(default_factory=list)


@dataclass
class ExportResult:
    moved: list[DockItem] = field(default_factory=list)
    failed: list[ItemFailure] = field(default_factory=list)


class VaultService:
    def __init__(self, store: AppStore) -> None:
        self.store = store
        self._target_cache: dict[str, str] = {}

    @property
    def state(self):
        return self.store.state

    def item_path(self, item: DockItem) -> Path:
        return self.store.item_path(item.vault_relative_path)

    def item_for_id(self, item_id: str) -> DockItem | None:
        return next((item for item in self.state.items if item.id == item_id), None)

    def _resolved_target(self, path: Path, kind: str) -> str:
        if kind != "shortcut":
            return ""
        key = str(path).casefold()
        if key not in self._target_cache:
            self._target_cache[key] = _shortcut_target(path).casefold()
        return self._target_cache[key]

    def _auto_category_id(self, display_name: str, path: Path, kind: str) -> str:
        available = {category.id for category in self.state.categories}
        haystack = f"{display_name} {path}".casefold()
        if "games" in available and any(hint in haystack for hint in GAME_HINTS):
            return "games"
        suffix = path.suffix.casefold()
        target = self._resolved_target(path, kind)
        toolish = any(hint in f"{haystack} {target}" for hint in TOOL_TARGET_HINTS) or any(
            marker in target for marker in SYSTEM_TARGET_MARKERS
        )
        program_like = (
            kind == "program"
            or suffix in SOFTWARE_EXTENSIONS
            or target.endswith(".exe")
            or any(hint in haystack for hint in SOFTWARE_HINTS)
        )
        if "software" in available and program_like and not toolish:
            return "software"
        if "files" in available and (kind in {"file", "folder"} or suffix in FILE_EXTENSIONS):
            return "files"
        if "tools" in available:
            return "tools"
        return self.home_category_id()

    def home_category_id(self) -> str:
        """First category an item can live in; 常用 is a virtual view."""
        for category in self.state.categories:
            if category.id not in VIRTUAL_CATEGORY_IDS:
                return category.id
        return self.state.categories[0].id

    def record_launch(self, item_id: str) -> None:
        """Count one launch so 常用 can rank by how often an icon is used."""
        item = self.item_for_id(item_id)
        if item is None:
            return
        item.launch_count += 1
        item.last_launched = now_iso()
        self.store.save()

    def reclassify_tools_as_software(self) -> int:
        """Move 工具 items that are really installed programs into 软件.

        Runs once. Only 工具 → 软件 is re-evaluated, so categories the user
        picked by hand elsewhere are left alone.
        """
        if self.state.auto_classify_version >= 2 or "software" not in {
            category.id for category in self.state.categories
        }:
            return 0
        moved = 0
        for item in list(self.state.items):
            if item.category_id != "tools":
                continue
            try:
                target = self._auto_category_id(item.display_name, self.item_path(item), item.kind)
            except ValueError:
                continue
            if target == "software":
                item.category_id = "software"
                moved += 1
        for category in self.state.categories:
            self._renumber_items(category.id)
        self.state.auto_classify_version = max(2, self.state.auto_classify_version)
        self.store.save()
        return moved

    def seed_new_default_categories(self) -> list[str]:
        """Add categories that a newer schema introduced, keeping user edits.

        Only ids listed in ``models.INTRODUCED_CATEGORIES`` are seeded, so a
        category the user deleted on purpose is not resurrected.
        """
        added: list[str] = []
        removed_legacy = any(category.id == "all" for category in self.state.categories)
        if removed_legacy:
            self.state.categories = [category for category in self.state.categories if category.id != "all"]
            self._renumber_categories()
        if removed_legacy or any(item.category_id == "all" for item in self.state.items):
            home = self.home_category_id()
            for item in self.state.items:
                if item.category_id == "all":
                    item.category_id = home
            for category in self.state.categories:
                self._renumber_items(category.id)
        existing = {category.id for category in self.state.categories}
        wanted: set[str] = set()
        for version in sorted(INTRODUCED_CATEGORIES):
            if self.state.schema_version < version:
                wanted.update(INTRODUCED_CATEGORIES[version])
        # Seed in the position the default list puts them, so 软件 sits next to
        # 常用 instead of being appended after the user's own categories.
        for position, (cid, name, color) in enumerate(DEFAULT_CATEGORY_SPECS):
            if cid not in wanted or cid in existing:
                continue
            self.state.categories.insert(
                min(position, len(self.state.categories)),
                Category(id=cid, name=name, color=color, order=position),
            )
            existing.add(cid)
            added.append(cid)
        for order, category in enumerate(self.state.categories):
            category.order = order
        migrated = self.state.schema_version < SCHEMA_VERSION
        self.state.schema_version = SCHEMA_VERSION
        if added or migrated or removed_legacy:
            self.store.save()
        return added

    def auto_classify_legacy_items(self) -> int:
        if self.state.auto_classify_version >= 1:
            return 0
        moved = 0
        for item in list(self.state.items):
            if item.category_id != "favorites":
                continue
            target = self._auto_category_id(item.display_name, self.item_path(item), item.kind)
            if target != item.category_id:
                item.category_id = target
                moved += 1
        for category in self.state.categories:
            self._renumber_items(category.id)
        self.state.auto_classify_version = 1
        self.store.save()
        return moved

    def import_paths(self, paths: list[Path], category_id: str, copy_only: bool = False) -> ImportResult:
        result = ImportResult()
        if category_id not in {category.id for category in self.state.categories}:
            category_id = self.home_category_id()
        for raw_path in paths:
            try:
                item = self._import_one(Path(raw_path), category_id, copy_only=copy_only)
                result.imported.append(item)
            except Exception as exc:
                result.failed.append(ItemFailure(str(raw_path), str(exc)))
        return result

    def _import_one(self, source: Path, category_id: str, copy_only: bool = False) -> DockItem:
        if not source.exists():
            raise VaultError("源文件不存在")
        try:
            source = source.resolve(strict=True)
        except OSError as exc:
            raise VaultError(f"无法访问源文件：{exc}") from exc
        self._validate_source(source)

        item_id = uuid.uuid4().hex
        item_dir = self.store.vault_dir / item_id
        item_dir.mkdir(parents=True, exist_ok=False)
        destination = item_dir / source.name
        used_copy = copy_only
        try:
            if copy_only:
                if source.is_dir():
                    shutil.copytree(source, destination)
                else:
                    shutil.copy2(source, destination)
                if not destination.exists():
                    raise VaultError("文件复制未完成")
            else:
                try:
                    shutil.move(str(source), str(destination))
                    if source.exists() or not destination.exists():
                        raise VaultError("文件移动未完成，源文件已保留")
                except (PermissionError, OSError):
                    if destination.exists():
                        self._remove_path(destination)
                    if source.is_dir():
                        shutil.copytree(source, destination)
                    else:
                        shutil.copy2(source, destination)
                    if not destination.exists():
                        raise VaultError("文件复制未完成")
                    used_copy = True
        except Exception:
            if destination.exists() and (copy_only or source.exists()):
                self._remove_path(destination)
            if item_dir.exists():
                try:
                    if not any(item_dir.iterdir()):
                        item_dir.rmdir()
                except OSError:
                    pass
            raise

        relative = destination.relative_to(self.store.data_dir).as_posix()
        display_name = source.stem if source.suffix.lower() in {".lnk", ".url"} else source.name
        kind = self._kind_for(destination)
        if category_id in VIRTUAL_CATEGORY_IDS:
            category_id = self._auto_category_id(display_name, destination, kind)
        order = max(
            (item.order for item in self.state.items if item.category_id == category_id),
            default=-1,
        ) + 1
        all_order = max((item.all_order for item in self.state.items), default=-1) + 1
        item = DockItem(
            id=item_id,
            display_name=display_name,
            vault_relative_path=relative,
            category_id=category_id,
            order=order,
            all_order=all_order,
            kind=kind,
            original_path=str(source),
            source_root=self._source_root(source),
            source_retained=used_copy,
            imported_at=now_iso(),
        )
        self.state.items.append(item)
        self.store.save()
        return item

    def _validate_source(self, source: Path) -> None:
        if source.anchor and str(source) == source.anchor:
            raise ProtectedPathError("不能移动磁盘根目录")
        attrs = getattr(source.stat(follow_symlinks=False), "st_file_attributes", 0)
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT:
            raise ProtectedPathError("暂不支持移动符号链接或目录联接")
        protected_roots: list[Path] = [self.store.data_dir]
        for env_name in ("WINDIR", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"):
            value = os.environ.get(env_name)
            if value:
                protected_roots.append(Path(value))
        for root in protected_roots:
            if is_under(source, root):
                raise ProtectedPathError(f"受保护目录不能移入：{root}")
        if is_under(self.store.data_dir, source):
            raise ProtectedPathError("不能把 DeskNest 数据目录本身移入仓库")

    def _source_root(self, source: Path) -> str:
        dirs = desktop_dirs()
        if dirs and is_under(source, dirs[0]):
            return "user_desktop"
        if len(dirs) > 1 and is_under(source, dirs[1]):
            return "public_desktop"
        return "other"

    @staticmethod
    def _kind_for(path: Path) -> str:
        if path.is_dir():
            return "folder"
        suffix = path.suffix.lower()
        if suffix == ".lnk":
            return "shortcut"
        if suffix == ".url":
            return "url"
        if suffix == ".exe":
            return "program"
        return "file"

    def move_items_to(self, item_ids: list[str], destination_dir: Path, overwrite: bool = False, rename_on_conflict: bool = False) -> ExportResult:
        destination_dir = destination_dir.expanduser()
        if not destination_dir.is_dir():
            raise VaultError("目标文件夹不存在")
        result = ExportResult()
        for item_id in item_ids:
            item = self.item_for_id(item_id)
            if not item:
                result.failed.append(ItemFailure(item_id, "图标记录不存在"))
                continue
            source = self.item_path(item)
            destination = destination_dir / source.name
            try:
                if destination.exists():
                    if rename_on_conflict:
                        destination = self._next_available(destination)
                    elif overwrite:
                        self._remove_path(destination)
                    else:
                        raise DestinationConflict(destination)
                shutil.move(str(source), str(destination))
                if source.exists() or not destination.exists():
                    raise VaultError("移出未完成")
                self._remove_item_record(item)
                self._cleanup_empty_item_dir(source)
                result.moved.append(item)
            except Exception as exc:
                result.failed.append(ItemFailure(item.display_name, str(exc)))
        self.store.save()
        return result

    def finalize_external_move(self, item_ids: list[str]) -> list[str]:
        warnings: list[str] = []
        changed = False
        for item_id in item_ids:
            item = self.item_for_id(item_id)
            if not item:
                continue
            try:
                path = self.item_path(item)
            except ValueError:
                path = None
            if path is not None and path.exists():
                warnings.append(f"{item.display_name} 仍留在仓库，未从列表移除")
                continue
            self._remove_item_record(item)
            if path is not None:
                self._cleanup_empty_item_dir(path)
            changed = True
        if changed:
            self.store.save()
        return warnings


    @staticmethod
    def _next_available(path: Path) -> Path:
        if not path.exists():
            return path
        index = 2
        while True:
            candidate = path.with_name(f"{path.stem} ({index}){path.suffix}")
            if not candidate.exists():
                return candidate
            index += 1

    def delete_to_recycle_bin(self, item_ids: list[str]) -> tuple[list[DockItem], list[ItemFailure], str]:
        deleted: list[DockItem] = []
        failed: list[ItemFailure] = []
        for item_id in item_ids:
            item = self.item_for_id(item_id)
            if not item:
                failed.append(ItemFailure(item_id, "图标记录不存在"))
                continue
            try:
                path = self.item_path(item)
            except ValueError as exc:
                failed.append(ItemFailure(item.display_name, str(exc)))
                continue
            ok, message = recycle_paths([path])
            if ok:
                deleted.append(item)
                self._remove_item_record(item)
                self._cleanup_empty_item_dir(path)
            else:
                failed.append(ItemFailure(item.display_name, message))
        if deleted:
            self.store.save()
        return deleted, failed, ""

    def remove_missing_records(self, item_ids: list[str]) -> None:
        for item_id in item_ids:
            item = self.item_for_id(item_id)
            if item and item.missing:
                self._remove_item_record(item)
        self.store.save()

    def add_category(self, name: str, color: str) -> Category:
        name = name.strip()
        if not name:
            raise VaultError("分类名称不能为空")
        category = Category(id=uuid.uuid4().hex, name=name[:40], color=color, order=len(self.state.categories))
        self.state.categories.append(category)
        self.store.save()
        return category

    def rename_category(self, category_id: str, name: str) -> None:
        category = self._category(category_id)
        name = name.strip()
        if not name:
            raise VaultError("分类名称不能为空")
        category.name = name[:40]
        self.store.save()

    def set_category_color(self, category_id: str, color: str) -> None:
        self._category(category_id).color = color
        self.store.save()

    def move_category(self, category_id: str, delta: int) -> None:
        categories = sorted(self.state.categories, key=lambda category: category.order)
        index = next((i for i, category in enumerate(categories) if category.id == category_id), -1)
        target = max(0, min(len(categories) - 1, index + delta))
        self.reorder_category(category_id, target)

    def reorder_category(self, category_id: str, target_index: int) -> bool:
        categories = sorted(self.state.categories, key=lambda category: category.order)
        source_index = next((i for i, category in enumerate(categories) if category.id == category_id), -1)
        if source_index < 0:
            return False
        target_index = max(0, min(len(categories) - 1, int(target_index)))
        if target_index == source_index:
            return False
        category = categories.pop(source_index)
        categories.insert(target_index, category)
        for order, entry in enumerate(categories):
            entry.order = order
        self.store.save()
        return True

    def delete_category(self, category_id: str, target_category_id: str) -> None:
        if category_id in VIRTUAL_CATEGORY_IDS or target_category_id in VIRTUAL_CATEGORY_IDS:
            raise VaultError("常用是视图，不能删除也不能作为承接分类")
        if len(self.state.categories) <= 1:
            raise VaultError("至少需要保留一个分类")
        if category_id == target_category_id:
            raise VaultError("承接分类不能是当前分类")
        self._category(category_id)
        target = self._category(target_category_id)
        for item in self.state.items:
            if item.category_id == category_id:
                item.category_id = target.id
        self.state.categories = [category for category in self.state.categories if category.id != category_id]
        self._renumber_categories()
        self._renumber_items(target.id)
        self.store.save()

    def reorder_items(self, item_ids: list[str], category_id: str, insert_index: int) -> None:
        self._category(category_id)
        if category_id == "favorites":
            # Dropping into 常用 pins items; pinned items can be reordered here.
            self._pin_items(item_ids, insert_index)
            return
        selected = [item for item_id in item_ids if (item := self.item_for_id(item_id)) is not None]
        if not selected:
            return
        selected_ids = {item.id for item in selected}
        source_category_ids = {item.category_id for item in selected} - {category_id}
        target_items = sorted(
            (item for item in self.state.items if item.category_id == category_id and item.id not in selected_ids),
            key=lambda item: item.order,
        )
        insert_index = max(0, min(insert_index, len(target_items)))
        for item in selected:
            item.category_id = category_id
        target_items[insert_index:insert_index] = selected
        for order, item in enumerate(target_items):
            item.order = order
        for source_id in source_category_ids:
            self._renumber_items(source_id)
        self.store.save()

    def _pin_items(self, item_ids: list[str], insert_index: int | None = None) -> None:
        selected = [item for item_id in item_ids if (item := self.item_for_id(item_id)) is not None]
        if not selected:
            return
        selected_ids = {item.id for item in selected}
        others = sorted(
            (item for item in self.state.items if item.pinned and item.id not in selected_ids),
            key=lambda item: (item.favorite_order, item.all_order, item.id),
        )
        if insert_index is None or insert_index < 0 or insert_index > len(others):
            insert_index = len(others)
        ordered = others[:insert_index] + selected + others[insert_index:]
        for order, item in enumerate(ordered):
            item.pinned = True
            item.favorite_order = order
        self.store.save()

    def unpin_items(self, item_ids: list[str]) -> None:
        selected_ids = set(item_ids)
        changed = False
        for item in self.state.items:
            if item.id in selected_ids and item.pinned:
                item.pinned = False
                item.favorite_order = -1
                changed = True
        if changed:
            self._renumber_favorites()
            self.store.save()

    def _renumber_favorites(self) -> None:
        pinned = sorted(
            (item for item in self.state.items if item.pinned),
            key=lambda item: (item.favorite_order, item.all_order, item.id),
        )
        for order, item in enumerate(pinned):
            item.favorite_order = order

    def sort_category(self, category_id: str, mode: str) -> None:
        self._category(category_id)
        if category_id == "favorites":
            pinned = [item for item in self.state.items if item.pinned]
            if mode == "name":
                key = lambda item: (item.display_name.casefold(), item.favorite_order)
            elif mode == "type":
                key = lambda item: (
                    Path(item.display_name).suffix.casefold() or item.kind,
                    item.display_name.casefold(),
                )
            elif mode == "added":
                key = lambda item: (item.imported_at or "", item.favorite_order)
            else:
                return
            for order, item in enumerate(sorted(pinned, key=key)):
                item.favorite_order = order
            self.store.save()
            return
        items = self.items_for_category(category_id)
        if mode == "name":
            key = lambda item: (item.display_name.casefold(), item.order)
        elif mode == "type":
            key = lambda item: (
                Path(item.display_name).suffix.casefold() or item.kind,
                item.display_name.casefold(),
                item.order,
            )
        elif mode == "added":
            key = lambda item: (item.imported_at or "", item.order)
        else:
            return
        for order, item in enumerate(sorted(items, key=key)):
            item.order = order
        self.store.save()

    def move_items_to_category(self, item_ids: list[str], category_id: str) -> None:
        if category_id == "favorites":
            self._pin_items(item_ids)
            return
        self.unpin_items(item_ids)
        self.reorder_items(item_ids, category_id, 10**9)

    def rename_item(self, item_id: str, display_name: str) -> None:
        item = self.item_for_id(item_id)
        if not item:
            raise VaultError("图标记录不存在")
        display_name = display_name.strip()
        if not display_name:
            raise VaultError("显示名称不能为空")
        item.display_name = display_name[:260]
        self.store.save()

    def set_icon_cache(self, item_id: str, relative_path: str) -> None:
        item = self.item_for_id(item_id)
        if item:
            item.icon_cache_path = relative_path
            self.store.save()

    def items_for_category(self, category_id: str) -> list[DockItem]:
        if category_id == "favorites":
            return self.favorite_items()
        return sorted(
            (item for item in self.state.items if item.category_id == category_id),
            key=lambda item: item.order,
        )

    def favorite_items(self) -> list[DockItem]:
        """Manually pinned icons first, then the most launched ones."""
        pinned = sorted(
            (item for item in self.state.items if item.pinned),
            key=lambda item: (item.favorite_order, item.all_order, item.id),
        )
        launched = [item for item in self.state.items if not item.pinned and item.launch_count > 0]
        # Stable sorts compose: name, then most recent, then most launched.
        launched.sort(key=lambda item: (item.display_name.casefold(), item.id))
        launched.sort(key=lambda item: item.last_launched, reverse=True)
        launched.sort(key=lambda item: item.launch_count, reverse=True)
        room = max(0, self.state.favorites_limit - len(pinned))
        return pinned + launched[:room]

    def _category(self, category_id: str) -> Category:
        category = next((entry for entry in self.state.categories if entry.id == category_id), None)
        if not category:
            raise VaultError("分类不存在")
        return category

    def _remove_item_record(self, item: DockItem) -> None:
        self.state.items = [entry for entry in self.state.items if entry.id != item.id]
        self._renumber_items(item.category_id)
        if item.pinned:
            self._renumber_favorites()

    def _renumber_categories(self) -> None:
        for order, category in enumerate(sorted(self.state.categories, key=lambda item: item.order)):
            category.order = order

    def _renumber_items(self, category_id: str) -> None:
        if category_id in VIRTUAL_CATEGORY_IDS:
            return
        for order, item in enumerate(self.items_for_category(category_id)):
            item.order = order

    @staticmethod
    def _remove_path(path: Path) -> None:
        if path.is_dir() and not path.is_symlink():
            shutil.rmtree(path)
        elif path.exists() or path.is_symlink():
            path.unlink()

    def _cleanup_empty_item_dir(self, moved_path: Path) -> None:
        parent = moved_path.parent
        if parent == self.store.vault_dir:
            return
        try:
            if parent.exists() and not any(parent.iterdir()):
                parent.rmdir()
        except OSError:
            pass
