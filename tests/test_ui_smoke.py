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

from desknest import theme
from desknest import window as window_module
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
                self.assertEqual(window.category_bar.layout.count(), 9)  # header + 6 categories + add + stretch
                self.assertEqual(window.title_bar.count_label.text(), "0 个图标")
                self.assertEqual(window.title_bar.title_label.text(), "常用")
                self.assertEqual(window.grid.items, [])
                tile_specs = window.grid.items
                self.assertEqual(tile_specs, [])
            finally:
                window.set_quitting(True)
                window.close()

    def test_long_press_drag_reorders_sidebar_categories(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            store = AppStore(Path(temp) / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            window = DockWindow(store, vault, provider, create_app_icon())
            try:
                window.resize(900, 540)
                window.show()
                self.app.processEvents()
                buttons = {button.category.id: button for button in window.category_bar._category_buttons}
                first = buttons["favorites"]
                source = buttons["ai"]
                start = source.rect().center()
                target_global = first.mapToGlobal(first.rect().center())
                target_local = source.mapFromGlobal(target_global)

                QTest.mousePress(source, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, start)
                QTest.qWait(source.LONG_PRESS_MS + 50)
                self.assertTrue(source._hold_activated)
                QTest.mouseMove(source, target_local, 30)
                ghost = window.category_bar._reorder_ghost
                self.assertIsNotNone(ghost)
                expected_top_left = (
                    window.category_bar.content.mapFromGlobal(target_global)
                    - window.category_bar._reorder_grab_offset
                )
                self.assertEqual(ghost.pos(), expected_top_left)
                QTest.mouseRelease(source, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, target_local)
                QTest.qWait(220)
                self.app.processEvents()

                ordered = [category.id for category in sorted(store.state.categories, key=lambda c: c.order)]
                self.assertEqual(ordered[0], "ai")
                self.assertEqual([category.order for category in sorted(store.state.categories, key=lambda c: c.order)], list(range(6)))
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()

    def test_short_click_still_selects_sidebar_category(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            store = AppStore(Path(temp) / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            window = DockWindow(store, vault, provider, create_app_icon())
            try:
                window.show()
                self.app.processEvents()
                software = next(button for button in window.category_bar._category_buttons if button.category.id == "software")
                QTest.mouseClick(software, Qt.MouseButton.LeftButton)
                self.app.processEvents()
                self.assertEqual(window._current_category_id, "software")
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()

    def test_title_count_follows_the_selected_category(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            store = AppStore(root / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            source = root / "Photoshop.lnk"
            source.write_text("x", encoding="utf-8")
            item = vault.import_paths([source], "software").imported[0]
            window = DockWindow(store, vault, provider, create_app_icon())
            try:
                window.select_category("software")
                self.assertEqual(window.title_bar.title_label.text(), "软件")
                self.assertEqual(window.title_bar.count_label.text(), "1 个图标")
                window.select_category("favorites")
                self.assertEqual(window.title_bar.title_label.text(), "常用")
                self.assertEqual(window.title_bar.count_label.text(), "0 个图标")
                vault.record_launch(item.id)
                window.refresh()
                self.assertEqual(window.title_bar.count_label.text(), "1 个图标")
                window.select_category("tools")
                self.assertEqual(window.title_bar.count_label.text(), "0 个图标")
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()

    def test_launching_an_icon_feeds_the_favorites_view(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            store = AppStore(root / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            items = []
            for name in ("alpha.txt", "bravo.txt", "charlie.txt"):
                source = root / name
                source.write_text(name, encoding="utf-8")
                items.append(vault.import_paths([source], "files").imported[0])
            window = DockWindow(store, vault, provider, create_app_icon())
            original = window_module.QDesktopServices
            window_module.QDesktopServices = type(
                "FakeDesktopServices", (), {"openUrl": staticmethod(lambda _url: True)}
            )
            try:
                window.select_category("favorites")
                self.assertEqual(window.title_bar.count_label.text(), "0 个图标")
                for _ in range(2):
                    window.activate_item(items[1].id)
                window.activate_item(items[0].id)
                self.assertEqual(items[1].launch_count, 2)
                self.assertEqual(
                    [item.id for item in vault.items_for_category("favorites")],
                    [items[1].id, items[0].id],
                )
                window.refresh()
                self.app.processEvents()
                self.assertEqual(window.title_bar.count_label.text(), "2 个图标")
                self.assertEqual(
                    [tile.item.id for tile in window.grid.tiles.values()],
                    [items[1].id, items[0].id],
                )
                self.assertEqual(window.title_bar.count_label.text(), "2 个图标")
            finally:
                window_module.QDesktopServices = original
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
                self.assertEqual(window.height(), theme.TITLEBAR_HEIGHT)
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
                category_id = "software"
                for name in ("3ds Max 2024", "Visual Studio Code", "Adobe Photoshop 2026"):
                    source = root / f"{name}.txt"
                    source.write_text(name, encoding="utf-8")
                    vault.import_paths([source], category_id)
                window.select_category(category_id)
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

    def test_hover_scales_only_target_without_changing_tile_geometry(self) -> None:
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
                category_id = "software"
                for index in range(12):
                    source = root / f"wave-{index:02d}.txt"
                    source.write_text(str(index), encoding="utf-8")
                    vault.import_paths([source], category_id)
                window.select_category(category_id)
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
                for tile in window.grid.tiles.values():
                    if tile is not anchor:
                        self.assertAlmostEqual(tile._target_scale, 1.0)
                geometry = {tile.item.id: QRect(tile.geometry()) for tile in window.grid.tiles.values()}
                for _ in range(10):
                    anchor.advance_scale(1.0 / 60.0)
                self.app.processEvents()
                self.assertGreater(anchor._scale, 1.0)
                self.assertEqual(
                    {tile.item.id: tile.geometry() for tile in window.grid.tiles.values()},
                    geometry,
                )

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

    def test_window_edges_resize_the_frameless_window(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            store = AppStore(Path(temp) / "data")
            vault = VaultService(store)
            provider = IconProvider(store, vault)
            window = DockWindow(store, vault, provider, create_app_icon())
            try:
                window.resize(800, 520)
                window.show()
                self.app.processEvents()
                start = QRect(window.geometry())

                def handle(edges):
                    return next(item for item in window._resize_handles if item._edges == edges)

                right = handle(Qt.Edge.RightEdge)
                self.assertEqual(right.geometry().right(), window.width() - 1)
                self.assertEqual(right.geometry().height(), window.height())
                center = right.rect().center()
                target = center + QPoint(48, 0)
                QTest.mousePress(right, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, center)
                QTest.mouseMove(right, target, 10)
                QTest.mouseRelease(right, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, target)
                self.assertEqual(window.width(), start.width() + 48)
                self.assertEqual(window.height(), start.height())

                bottom = handle(Qt.Edge.BottomEdge)
                center = bottom.rect().center()
                target = center + QPoint(0, 36)
                QTest.mousePress(bottom, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, center)
                QTest.mouseMove(bottom, target, 10)
                QTest.mouseRelease(bottom, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, target)
                self.assertEqual(window.width(), start.width() + 48)
                self.assertEqual(window.height(), start.height() + 36)

                top = handle(Qt.Edge.TopEdge)
                center = top.rect().center()
                before = QRect(window.geometry())
                target = center + QPoint(0, -40)
                QTest.mousePress(top, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, center)
                QTest.mouseMove(top, target, 10)
                QTest.mouseRelease(top, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, target)
                self.assertEqual(window.height(), before.height() + 40)
                self.assertEqual(window.y(), before.y() - 40)
                self.assertEqual(top.geometry().top(), 0)
                self.assertGreater(top.width(), 100)
                title_buttons = (
                    window.title_bar.sidebar_button,
                    window.title_bar.pin_button,
                    window.title_bar.minimize_button,
                    window.title_bar.hide_button,
                )
                for button in title_buttons:
                    button_rect = QRect(button.mapTo(window, QPoint(0, 0)), button.size())
                    self.assertFalse(top.geometry().intersects(button_rect))

                left = handle(Qt.Edge.LeftEdge)
                center = left.rect().center()
                target = center + QPoint(900, 0)
                QTest.mousePress(left, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, center)
                QTest.mouseMove(left, target, 10)
                QTest.mouseRelease(left, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, target)
                self.assertEqual(window.width(), window.minimumWidth())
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
                # The default view is 常用, so a dropped icon is pinned there.
                self.assertTrue(store.state.items[0].pinned)
                self.assertEqual(
                    [item.id for item in vault.items_for_category("favorites")],
                    [store.state.items[0].id],
                )
            finally:
                window.set_quitting(True)
                window.close()
                window.deleteLater()
                self.app.processEvents()


if __name__ == "__main__":
    unittest.main()
