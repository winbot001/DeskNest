from __future__ import annotations

import json
import logging
import os
import subprocess
from pathlib import Path

import pythoncom
from win32com.shell import shell

from PySide6.QtCore import QFileInfo, QRect, QSize, Qt
from PySide6.QtGui import QIcon, QImage, QPainter, QPixmap
from PySide6.QtWidgets import QFileIconProvider

from .models import DockItem
from .store import AppStore
from .vault import VaultService


logger = logging.getLogger(__name__)


class IconProvider:
    CACHE_VERSION = "v4"

    def __init__(self, store: AppStore, vault: VaultService) -> None:
        self.store = store
        self.vault = vault
        self.provider = QFileIconProvider()
        self._memory: dict[str, QIcon] = {}
        try:
            pythoncom.CoInitialize()
        except Exception:
            logger.warning("COM initialization failed", exc_info=True)

    def icon(self, item: DockItem) -> QIcon:
        if item.id in self._memory:
            return self._memory[item.id]
        expected_suffix = f"-{self.CACHE_VERSION}.png"
        if item.icon_cache_path.endswith(expected_suffix):
            try:
                cached = self.store.icon_path(item.icon_cache_path)
                if cached.exists():
                    icon = QIcon(str(cached))
                    if not icon.isNull():
                        self._memory[item.id] = icon
                        return icon
            except ValueError:
                pass

        path = self.vault.item_path(item)
        icon_source = self._resolve_icon_source(item, path)
        icon = self.provider.icon(QFileInfo(str(icon_source)))
        pixmap = icon.pixmap(QSize(256, 256))
        if pixmap.isNull():
            fallback = self.provider.icon(QFileInfo(str(path)))
            pixmap = fallback.pixmap(QSize(256, 256))
        pixmap = self._normalize_icon_pixmap(pixmap)
        if pixmap.isNull():
            pixmap = QPixmap(128, 128)
            pixmap.fill(Qt.GlobalColor.transparent)
            painter = QPainter(pixmap)
            painter.setRenderHint(QPainter.RenderHint.Antialiasing)
            painter.setBrush(Qt.GlobalColor.darkGray)
            painter.setPen(Qt.PenStyle.NoPen)
            painter.drawRoundedRect(14, 10, 100, 88, 18, 18)
            painter.end()
        cache_file = self.store.icons_dir / f"{item.id}-{self.CACHE_VERSION}.png"
        pixmap.save(str(cache_file), "PNG")
        try:
            relative = cache_file.relative_to(self.store.data_dir).as_posix()
        except ValueError:
            relative = ""
        self.vault.set_icon_cache(item.id, relative)
        result = QIcon(pixmap)
        self._memory[item.id] = result
        return result


    @staticmethod
    def _normalize_icon_pixmap(pixmap: QPixmap) -> QPixmap:
        """Trim transparent shell-icon padding, then center the visible icon."""
        if pixmap.isNull():
            return pixmap
        image = pixmap.toImage().convertToFormat(QImage.Format.Format_ARGB32)
        width, height = image.width(), image.height()
        raw = bytes(image.constBits())
        min_x, min_y = width, height
        max_x, max_y = -1, -1
        for index in range(3, len(raw), 4):
            if raw[index] <= 8:
                continue
            pixel = (index - 3) // 4
            x = pixel % width
            y = pixel // width
            if x < min_x:
                min_x = x
            if x > max_x:
                max_x = x
            if y < min_y:
                min_y = y
            if y > max_y:
                max_y = y
        if max_x < min_x or max_y < min_y:
            return pixmap
        visible = QRect(min_x, min_y, max_x - min_x + 1, max_y - min_y + 1)
        if visible.width() >= width - 4 and visible.height() >= height - 4:
            return pixmap
        cropped = image.copy(visible)
        side = max(cropped.width(), cropped.height())
        canvas = QImage(side, side, QImage.Format.Format_ARGB32)
        canvas.fill(Qt.GlobalColor.transparent)
        painter = QPainter(canvas)
        painter.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform)
        painter.drawImage(
            (side - cropped.width()) // 2,
            (side - cropped.height()) // 2,
            cropped,
        )
        painter.end()
        normalized = canvas.scaled(
            256, 256,
            Qt.AspectRatioMode.KeepAspectRatio,
            Qt.TransformationMode.SmoothTransformation,
        )
        return QPixmap.fromImage(normalized)

    def _resolve_icon_source(self, item: DockItem, stored_path: Path) -> Path:
        if item.kind == "shortcut" and stored_path.suffix.lower() == ".lnk":
            target, icon_path = self._read_shortcut(stored_path)
            for candidate in (icon_path, target):
                if candidate and Path(candidate).exists():
                    return Path(candidate)
        if item.kind == "url" and stored_path.suffix.lower() == ".url":
            icon_path = self._read_url_icon(stored_path)
            if icon_path and Path(icon_path).exists():
                return Path(icon_path)
        if item.kind in {"program", "file", "folder"} and stored_path.exists():
            return stored_path
        original = Path(item.original_path) if item.original_path else None
        if original and original.exists():
            return original
        return stored_path

    def _read_shortcut(self, path: Path) -> tuple[str, str]:
        target = ""
        icon_location = ""
        try:
            link = pythoncom.CoCreateInstance(
                shell.CLSID_ShellLink,
                None,
                pythoncom.CLSCTX_INPROC_SERVER,
                shell.IID_IShellLink,
            )
            persist = link.QueryInterface(pythoncom.IID_IPersistFile)
            persist.Load(str(path), 0)
            target = str(link.GetPath(0)[0] or "")
            icon_location = str(link.GetIconLocation()[0] or "")
        except Exception:
            logger.warning("COM shortcut resolution failed for %s", path, exc_info=True)
            target, icon_location = self._read_shortcut_powershell(path)
        icon_location = self._clean_icon_location(icon_location)
        if target:
            logger.info("Resolved shortcut %s -> %s", path.name, target)
        return target, icon_location

    @staticmethod
    def _clean_icon_location(value: str) -> str:
        value = value.strip().strip('"')
        if not value or value.startswith(","):
            return ""
        if "," in value:
            candidate, index = value.rsplit(",", 1)
            if index.strip().lstrip("-").isdigit():
                value = candidate
        expanded = os.path.expandvars(value)
        path = Path(expanded).expanduser()
        return str(path) if path.exists() else ""

    @staticmethod
    def _read_shortcut_powershell(path: Path) -> tuple[str, str]:
        script = (
            "$ErrorActionPreference='Stop';"
            "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:DESKNEST_LNK);"
            "[pscustomobject]@{target=$s.TargetPath;icon=$s.IconLocation}|ConvertTo-Json -Compress"
        )
        env = os.environ.copy()
        env["DESKNEST_LNK"] = str(path)
        try:
            completed = subprocess.run(
                ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script],
                env=env,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=6,
                creationflags=0x08000000,
            )
            if completed.returncode != 0 or not completed.stdout.strip():
                return "", ""
            data = json.loads(completed.stdout.strip())
            return str(data.get("target") or ""), str(data.get("icon") or "")
        except Exception:
            return "", ""

    @staticmethod
    def _read_url_icon(path: Path) -> str:
        try:
            for line in path.read_text(encoding="utf-8", errors="ignore").splitlines():
                if line.lower().startswith("iconfile="):
                    return str(Path(line.split("=", 1)[1].strip()).expanduser())
        except OSError:
            pass
        return ""
    def invalidate(self, item_id: str) -> None:
        self._memory.pop(item_id, None)
