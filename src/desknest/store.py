from __future__ import annotations

import json
import os
import shutil
import sys
import threading
from pathlib import Path
from typing import Any

from .models import AppState


APP_NAME = "DeskNest"


def default_data_dir() -> Path:
    override = os.environ.get("DESKNEST_DATA_DIR")
    if override:
        return Path(override).expanduser().resolve()
    candidates: list[Path] = []
    if getattr(sys, "frozen", False):
        program_data = os.environ.get("ProgramData")
        if program_data:
            candidates.append(Path(program_data) / APP_NAME)
        local_app_data = os.environ.get("LOCALAPPDATA")
        if local_app_data:
            candidates.append(Path(local_app_data) / APP_NAME)
        candidates.append(Path(sys.executable).resolve().parent / "DeskNestData")
    else:
        candidates.append(Path(__file__).resolve().parents[2] / "DeskNestData")
    for candidate in candidates:
        try:
            candidate.mkdir(parents=True, exist_ok=True)
            probe = candidate / ".write-test"
            probe.write_text("ok", encoding="utf-8")
            probe.unlink()
            return candidate
        except OSError:
            continue
    return candidates[-1]


class AppStore:
    """Owns the persistent state and all paths beneath the DeskNest data folder."""

    def __init__(self, data_dir: Path | None = None) -> None:
        self.data_dir = (data_dir or default_data_dir()).resolve()
        self.vault_dir = self.data_dir / "vault"
        self.icons_dir = self.data_dir / "icons"
        self.logs_dir = self.data_dir / "logs"
        self.data_file = self.data_dir / "data.json"
        self.backup_file = self.data_dir / "data.json.bak"
        self.temp_file = self.data_dir / "data.json.tmp"
        self._lock = threading.RLock()
        self.created_new = False
        self._skip_backup_once = False
        self.state = AppState.default()
        self._ensure_dirs()
        self.load()

    def _ensure_dirs(self) -> None:
        for path in (self.data_dir, self.vault_dir, self.icons_dir, self.logs_dir):
            path.mkdir(parents=True, exist_ok=True)

    def load(self) -> AppState:
        with self._lock:
            raw = self._read_json(self.data_file)
            if raw is None:
                raw = self._read_json(self.backup_file)
                self._skip_backup_once = raw is not None
            if raw is None:
                self.created_new = not self.data_file.exists()
                self.state = AppState.default()
                if self.created_new:
                    self.save()
                return self.state
            try:
                self.state = AppState.from_dict(raw)
            except Exception:
                self.state = AppState.default()
            return self.state

    def save(self) -> None:
        with self._lock:
            self._ensure_dirs()
            payload = json.dumps(self.state.to_dict(), ensure_ascii=False, indent=2)
            with self.temp_file.open("w", encoding="utf-8", newline="\n") as handle:
                handle.write(payload)
                handle.flush()
                os.fsync(handle.fileno())
            if self.data_file.exists() and not self._skip_backup_once:
                shutil.copy2(self.data_file, self.backup_file)
            os.replace(self.temp_file, self.data_file)
            self._skip_backup_once = False

    def item_path(self, relative_path: str) -> Path:
        candidate = (self.data_dir / relative_path).resolve()
        vault = self.vault_dir.resolve()
        if candidate != vault and vault not in candidate.parents:
            raise ValueError("物品路径不在 DeskNest 仓库中")
        return candidate

    def icon_path(self, relative_path: str) -> Path:
        if not relative_path:
            return Path()
        candidate = (self.data_dir / relative_path).resolve()
        icons = self.icons_dir.resolve()
        if candidate != icons and icons not in candidate.parents:
            raise ValueError("图标路径不在 DeskNest 缓存目录中")
        return candidate

    def reconcile(self) -> list[str]:
        """Mark missing items and return orphan vault directory names without deleting them."""
        with self._lock:
            referenced: set[str] = set()
            for item in self.state.items:
                try:
                    item.missing = not self.item_path(item.vault_relative_path).exists()
                except ValueError:
                    item.missing = True
                top = Path(item.vault_relative_path).parts[0] if item.vault_relative_path else ""
                if top:
                    referenced.add(top)
            orphans: list[str] = []
            try:
                for child in self.vault_dir.iterdir():
                    if child.is_dir() and not child.name.startswith(".") and child.name not in referenced:
                        orphans.append(child.name)
            except OSError:
                pass
            self.save()
            return sorted(orphans)

    @staticmethod
    def _read_json(path: Path) -> dict[str, Any] | None:
        if not path.exists():
            return None
        try:
            raw = json.loads(path.read_text(encoding="utf-8"))
            return raw if isinstance(raw, dict) else None
        except (OSError, json.JSONDecodeError, UnicodeError):
            return None
