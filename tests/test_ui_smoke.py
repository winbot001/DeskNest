from __future__ import annotations

import os
import sys
import tempfile
import time
import unittest
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))

from PySide6.QtCore import QMimeData, QPoint, QPointF, QRect, QSize, Qt, QUrl
from PySide6.QtGui import QDropEvent, QWheelEvent
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication

from desknest.app import create_app_icon
from desknest.icons import IconProvider
from desknest.store import AppStore
from desknest.vault import VaultService
from desknest.window import DockWindow


class UiSmokeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.app = QApplication.instance() or QApplication([])

    def test_window_builds_with_default_categories(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            store = AppStore(Path(temp) / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            window = DockWindow(store, vault, provider, create_app_icon())
            try:
                self.assertEqual(window.category_bar.layout.count(), 7)  # header + 4 categories + add + stretch
                self.assertEqual(window.title_bar.count_label.text(), "0 个图标")
                self.assertEqual(window.title_bar.title_label.text(), "常用")
                self.assertEqual(window.grid.items, [])
                tile_specs = window.grid.items
                self.assertEqual(tile_specs, [])
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()

    def test_ui_tokens_and_interaction_affordances(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            store = AppStore(Path(temp) / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            window = DockWindow(store, vault, provider, create_app_icon())
            try:
                self.assertEqual(window.splitter.handleWidth(), 12)
                self.assertEqual(window.category_bar.minimumWidth(), 150)
                self.assertEqual(window.category_bar.maximumWidth(), 260)
                self.assertFalse(window.title_bar.pin_button.icon().isNull())
                self.assertEqual(window.title_bar.pin_button.text(), "")
                self.assertEqual(window.title_bar.hide_button.toolTip(), "折叠桌匣")
                self.assertEqual(window.title_bar.minimize_button.toolTip(), "最小化")
                first_category = window.category_bar.layout.itemAt(1).widget()
                self.assertEqual(first_category.count_label.text(), "0")
                self.assertTrue(first_category.glyph.color.isValid())
                self.assertTrue(32 <= window._icon_size <= 128)
                self.assertEqual(window.grid.icon_size, window._icon_size)
                self.assertEqual(window._drag_pixmap(create_app_icon(), 3).size(), QSize(88, 88))
                window.grid._set_drag_state(True, QPoint(12, 12))
                self.assertTrue(window.grid._drag_active)
                first_category.set_drag_active(True)
                self.assertTrue(first_category._drag_active)
                first_category.set_drag_active(False)
                window.grid._set_drag_state(False)
                self.assertFalse(window.grid._drag_active)

                window.resize(900, 540)
                window.show()
                self.app.processEvents()
                handle = window.splitter.handle(1)
                QTest.mousePress(handle, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, QPoint(6, 20))
                QTest.mouseMove(handle, QPoint(300, 20), 30)
                QTest.mouseRelease(handle, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, QPoint(300, 20))
                self.app.processEvents()
                self.assertEqual(window.splitter.sizes()[0], 260)
                QTest.mouseDClick(handle, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, QPoint(6, 20))
                self.app.processEvents()
                self.assertEqual(window.splitter.sizes()[0], 172)

                before_size = window._icon_size
                wheel = QWheelEvent(
                    QPointF(120, 120),
                    QPointF(window.mapToGlobal(QPoint(120, 120))),
                    QPoint(0, 0),
                    QPoint(0, 120),
                    Qt.MouseButton.NoButton,
                    Qt.KeyboardModifier.ControlModifier,
                    Qt.ScrollPhase.NoScrollPhase,
                    False,
                )
                QApplication.sendEvent(window.grid, wheel)
                self.app.processEvents()
                self.assertEqual(window._icon_size, min(128, before_size + 4))

                window.toggle_fold()
                QTest.qWait(260)
                self.app.processEvents()
                self.assertTrue(window._collapsed)
                self.assertEqual(window.height(), 56)
                window.toggle_fold()
                QTest.qWait(260)
                self.app.processEvents()
                self.assertFalse(window._collapsed)
                self.assertGreaterEqual(window.height(), 380)

                window.toggle_sidebar()
                self.app.processEvents()
                self.assertTrue(window._sidebar_collapsed)
                self.assertFalse(window.category_bar.isVisible())
                window.toggle_sidebar()
                self.app.processEvents()
                self.assertFalse(window._sidebar_collapsed)
                self.assertTrue(window.category_bar.isVisible())
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()

    def test_grid_lays_out_every_tile(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            store = AppStore(root / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            window = DockWindow(store, vault, provider, create_app_icon())
            try:
                window.resize(900, 540)
                window.show()
                self.app.processEvents()
                category_id = store.state.categories[0].id
                for name in ("3ds Max 2024", "Visual Studio Code", "Adobe Photoshop 2026"):
                    source = root / f"{name}.txt"
                    source.write_text(name, encoding="utf-8")
                    vault.import_paths([source], category_id)
                window.refresh()
                self.app.processEvents()
                positions = {tile.geometry().topLeft() for tile in window.grid.tiles.values()}
                self.assertEqual(len(positions), 3)
                self.assertNotIn(QPoint(0, 0), positions)
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()

    def test_dock_wave_is_horizontal_row_only_and_compact(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            store = AppStore(root / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            window = DockWindow(store, vault, provider, create_app_icon())
            try:
                window.grid.set_icon_size(48)
                window.resize(720, 480)
                window.show()
                self.app.processEvents()
                category_id = store.state.categories[0].id
                for index in range(12):
                    source = root / f"wave-{index:02d}.txt"
                    source.write_text(str(index), encoding="utf-8")
                    vault.import_paths([source], category_id)
                window.refresh()
                self.app.processEvents()

                rows: dict[int, list] = {}
                for tile in window.grid.tiles.values():
                    rows.setdefault(tile.geometry().top(), []).append(tile)
                ordered_rows = [rows[key] for key in sorted(rows)]
                self.assertGreaterEqual(len(ordered_rows), 2)
                first_row = ordered_rows[0]
                second_row = ordered_rows[1]
                anchor = first_row[0]
                self.assertEqual(anchor.width(), 84)
                self.assertEqual(window.grid.flow._spacing, -4)

                pointer = QPointF(anchor.geometry().center())
                window.grid._hovered_id = anchor.item.id
                window.grid._update_hover_targets(pointer)
                self.assertGreater(anchor._target_scale, 1.4)
                self.assertTrue(any(tile._target_scale > 1.0 for tile in first_row[1:]))
                for tile in second_row:
                    self.assertAlmostEqual(tile._target_scale, 1.0)

                if len(first_row) > 1:
                    center_gap = (
                        first_row[1].geometry().center().x()
                        - anchor.geometry().center().x()
                    )
                    self.assertLessEqual(center_gap, anchor.width())
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()

    def test_auto_hide_edge_metrics(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            store = AppStore(Path(temp) / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            window = DockWindow(store, vault, provider, create_app_icon())
            try:
                screen = QApplication.primaryScreen().availableGeometry()
                top_docked = QRect(screen.x() + 20, screen.y(), 320, 200)
                self.assertEqual(window._nearest_auto_hide_edge(top_docked), "top")
                target = window._auto_hide_target(top_docked, "top")
                self.assertEqual(target.y(), screen.y() - top_docked.height() + 5)
                window.set_auto_hide_enabled(False)
                self.assertFalse(window.state.window.auto_hide_enabled)
                window.set_auto_hide_enabled(True)
                self.assertTrue(window.state.window.auto_hide_enabled)
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()

    def test_external_drop_starts_import_worker(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            store = AppStore(root / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            window = DockWindow(store, vault, provider, create_app_icon())
            source = root / "dropped.txt"
            source.write_text("drop", encoding="utf-8")
            mime = QMimeData()
            mime.setUrls([QUrl.fromLocalFile(str(source))])
            event = QDropEvent(
                QPointF(20, 20),
                Qt.DropAction.MoveAction,
                mime,
                Qt.MouseButton.LeftButton,
                Qt.KeyboardModifier.NoModifier,
            )
            window.grid.dropEvent(event)
            deadline = time.time() + 5
            while window._import_busy and time.time() < deadline:
                self.app.processEvents()
                time.sleep(0.02)
            self.app.processEvents()
            try:
                self.assertFalse(source.exists())
                self.assertEqual(len(store.state.items), 1)
                self.assertEqual(store.state.items[0].display_name, "dropped.txt")
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()


if __name__ == "__main__":
    unittest.main()
