from __future__ import annotations

from dataclasses import dataclass
import logging
from pathlib import Path

from PySide6.QtCore import QEvent, QEasingCurve, QMimeData, QPoint, QPointF, QPropertyAnimation, QRect, QRectF, Qt, QThread, QTimer, QUrl, Signal
from PySide6.QtGui import QCursor, QColor, QDesktopServices, QDrag, QFont, QIcon, QLinearGradient, QPainter, QPainterPath, QPen, QPixmap, QRegion
from PySide6.QtWidgets import (
    QApplication,
    QColorDialog,
    QFrame,
    QHBoxLayout,
    QInputDialog,
    QLabel,
    QMenu,
    QMessageBox,
    QScrollArea,
    QSplitter,
    QSplitterHandle,
    QVBoxLayout,
    QWidget,
)

from . import theme
from .icons import IconProvider
from .models import VIRTUAL_CATEGORY_IDS, Category, DockItem
from .platform_win import desktop_dirs, desktop_icon_size, is_process_elevated, request_elevated_restart, show_in_explorer
from .store import AppStore
from .vault import DestinationConflict, ExportResult, ImportResult, ItemFailure, VaultError, VaultService
from .widgets import (
    CategoryBar,
    IconGridView,
    INTERNAL_MIME,
    ResizeHandle,
    TitleBar,
    ToastBar,
    encode_internal_items,
)


WINDOW_CORNER_RADIUS = 24.0
# Minimum window size: the height stays just above one icon row so the box can
# shrink shorter while folding still collapses it down to the title bar.
WINDOW_MIN_WIDTH = 360
WINDOW_MIN_HEIGHT = 160


@dataclass
class DragSession:
    item_ids: list[str]
    internal: bool = False


class ImportWorker(QThread):
    result_ready = Signal(object)

    def __init__(self, vault: VaultService, paths: list[Path], category_id: str, copy_only: bool = False, parent=None) -> None:
        super().__init__(parent)
        self.vault = vault
        self.paths = paths
        self.category_id = category_id
        self.copy_only = copy_only

    def run(self) -> None:
        try:
            result = self.vault.import_paths(self.paths, self.category_id, copy_only=self.copy_only)
        except Exception as exc:  # pragma: no cover - defensive thread barrier
            result = ImportResult(failed=[ItemFailure(path, str(exc)) for path in self.paths])
        self.result_ready.emit(result)


class SidebarSplitterHandle(QSplitterHandle):
    def __init__(self, orientation: Qt.Orientation, parent: QSplitter) -> None:
        super().__init__(orientation, parent)
        self._hovered = False
        self.setMouseTracking(True)
        self.setToolTip("拖动调整侧栏宽度，双击恢复默认宽度")

    def enterEvent(self, event) -> None:  # noqa: N802
        self._hovered = True
        self.update()
        super().enterEvent(event)

    def leaveEvent(self, event) -> None:  # noqa: N802
        self._hovered = False
        self.update()
        super().leaveEvent(event)

    def mouseDoubleClickEvent(self, event) -> None:  # noqa: N802
        if event.button() == Qt.MouseButton.LeftButton:
            splitter = self.splitter()
            total = max(1, sum(splitter.sizes()))
            splitter.setSizes([172, max(1, total - 172)])
            event.accept()
            return
        super().mouseDoubleClickEvent(event)

    def paintEvent(self, event) -> None:  # noqa: N802
        painter = QPainter(self)
        painter.fillRect(
            self.rect(),
            theme.qcolor(theme.SIDEBAR_RAISED) if self._hovered else theme.qcolor(theme.SIDEBAR),
        )
        line_color = theme.qcolor(theme.ACCENT, 170) if self._hovered else QColor(255, 255, 255, 20)
        painter.fillRect(QRectF(self.width() / 2 - 0.5, 0, 1, self.height()), line_color)
        if self._hovered:
            center = self.rect().center()
            painter.setBrush(theme.qcolor(theme.ACCENT, 210))
            painter.setPen(Qt.PenStyle.NoPen)
            for offset in (-4, 0, 4):
                painter.drawEllipse(QPointF(center.x(), center.y() + offset), 1.3, 1.3)
        painter.end()


class SidebarSplitter(QSplitter):
    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(Qt.Orientation.Horizontal, parent)
        self.setHandleWidth(12)
        self.setChildrenCollapsible(False)
        self.setOpaqueResize(True)
        self.setStyleSheet("QSplitter { background: transparent; border: 0; }")

    def createHandle(self) -> QSplitterHandle:  # noqa: N802
        return SidebarSplitterHandle(self.orientation(), self)

    def moveSplitter(self, pos: int, index: int) -> None:  # noqa: N802
        if index == 1:
            pos = max(150, min(260, pos))
        super().moveSplitter(pos, index)


class DockWindow(QWidget):
    hidden_to_tray = Signal()

    def __init__(self, store: AppStore, vault: VaultService, icon_provider: IconProvider, app_icon: QIcon) -> None:
        super().__init__()
        self.store = store
        self.vault = vault
        self.icon_provider = icon_provider
        self.state = store.state
        self.selected_ids: set[str] = set()
        self.last_selected_id = ""
        self._drag_session: DragSession | None = None
        self._import_thread: ImportWorker | None = None
        self._import_busy = False
        self._last_import_copy_only = False
        self._last_import_category = ""
        self._pending_permission_paths: list[Path] = []
        self._pending_permission_category = ""
        self._initializing = True
        self._quitting = False
        self._collapsed = False
        self._folding = False
        self._icon_size = self._effective_icon_size()
        self._sidebar_collapsed = bool(self.state.window.sidebar_collapsed)
        self._last_sidebar_width = max(150, min(260, self.state.window.sidebar_width))
        self._auto_hide_hidden = False
        self._auto_hide_animating = False
        self._auto_hide_force_topmost = False
        self._auto_hide_edge = ""
        self._auto_hide_restore_geometry = QRect()

        self.setWindowTitle("桌匣 DeskNest")
        self.setWindowIcon(app_icon)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setAttribute(Qt.WidgetAttribute.WA_NoSystemBackground, True)
        self.setAttribute(Qt.WidgetAttribute.WA_OpaquePaintEvent, False)
        self.setMinimumSize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT)
        self.setAcceptDrops(True)
        self.resize(self.state.window.width, self.state.window.height)
        self._apply_window_flags(self.state.window.topmost)
        self._matte_texture = self._build_matte_texture()

        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(0)
        self.title_bar = TitleBar(app_icon, self)
        self.title_bar.set_pin(self.state.window.topmost)
        self.category_bar = CategoryBar(self)
        self.scroll = QScrollArea(self)
        self.scroll.setWidgetResizable(True)
        self.scroll.setFrameShape(QFrame.Shape.NoFrame)
        self.scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.scroll.setStyleSheet(
            "QScrollArea { background: transparent; border: 0; }"
            # The 7px inset keeps the scrollbar clear of the window resize strip.
            "QScrollBar:vertical { background: transparent; width: 7px; margin: 6px 7px; }"
            "QScrollBar::handle:vertical { background: rgba(255,255,255,0.16); border-radius: 4px; min-height: 30px; }"
            f"QScrollBar::handle:vertical:hover {{ background: {theme.ACCENT_HOVER}; }}"
            "QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical { height: 0; }"
        )
        self.grid = IconGridView(self.vault, self.icon_provider, self._icon_size, self)
        self.scroll.setWidget(self.grid)
        self.toast = ToastBar(self)

        root.addWidget(self.title_bar)
        self.splitter = SidebarSplitter(self)
        self.splitter.addWidget(self.category_bar)
        self.splitter.addWidget(self.scroll)
        self.splitter.setStretchFactor(0, 0)
        self.splitter.setStretchFactor(1, 1)
        self.splitter.setSizes([self.state.window.sidebar_width, 620])
        self.splitter.splitterMoved.connect(self._clamp_sidebar_width)
        self.splitter.splitterMoved.connect(self._schedule_geometry_save)
        root.addWidget(self.splitter, 1)
        root.addWidget(self.toast)

        edge = Qt.Edge
        self._resize_handles: list[ResizeHandle] = [
            ResizeHandle(edges, self)
            for edges in (
                edge.LeftEdge,
                edge.RightEdge,
                edge.TopEdge,
                edge.BottomEdge,
                edge.LeftEdge | edge.BottomEdge,
                edge.RightEdge | edge.BottomEdge,
            )
        ]
        self._layout_resize_handles()

        self._geometry_timer = QTimer(self)
        self._geometry_timer.setSingleShot(True)
        self._geometry_timer.setInterval(420)
        self._geometry_timer.timeout.connect(self._save_geometry)
        self._fold_animation = QPropertyAnimation(self, b"geometry", self)
        self._fold_animation.setDuration(220)
        self._fold_animation.setEasingCurve(QEasingCurve.Type.OutCubic)
        self._fold_animation.finished.connect(self._on_fold_finished)
        self._auto_hide_check_timer = QTimer(self)
        self._auto_hide_check_timer.setSingleShot(True)
        self._auto_hide_check_timer.timeout.connect(self._check_auto_hide)
        self._auto_hide_poll_timer = QTimer(self)
        self._auto_hide_poll_timer.setInterval(120)
        self._auto_hide_poll_timer.timeout.connect(self._poll_auto_hide_reveal)
        self._auto_hide_animation = QPropertyAnimation(self, b"geometry", self)
        self._auto_hide_animation.setDuration(180)
        self._auto_hide_animation.setEasingCurve(QEasingCurve.Type.OutCubic)
        self._auto_hide_animation.finished.connect(self._on_auto_hide_finished)

        self._connect_signals()
        app = QApplication.instance()
        if app is not None:
            app.installEventFilter(self)
        self._current_category_id = self.state.categories[0].id
        self._restore_geometry()
        self.refresh()
        self._initializing = False
        self._apply_sidebar_state_initial()

    def _apply_window_flags(self, topmost: bool) -> None:
        flags = Qt.WindowType.FramelessWindowHint | Qt.WindowType.Tool | Qt.WindowType.NoDropShadowWindowHint
        if topmost:
            flags |= Qt.WindowType.WindowStaysOnTopHint
        self.setWindowFlags(flags)

    def _connect_signals(self) -> None:
        self.title_bar.fold_requested.connect(self.toggle_fold)
        self.title_bar.minimize_requested.connect(self.minimize_window)
        self.title_bar.sidebar_toggled.connect(self.toggle_sidebar)
        self.title_bar.pin_toggled.connect(self.set_topmost)
        self.category_bar.category_selected.connect(self.select_category)
        self.category_bar.add_requested.connect(self.add_category)
        self.category_bar.context_requested.connect(self.show_category_menu)
        self.category_bar.reorder_requested.connect(self.reorder_category)
        self.category_bar.internal_drop_requested.connect(self.handle_category_drop)
        self.category_bar.external_drop_requested.connect(self.import_external_paths)
        self.grid.selection_requested.connect(self.handle_selection)
        self.grid.activate_requested.connect(self.activate_item)
        self.grid.drag_requested.connect(self.start_drag)
        self.grid.context_requested.connect(self.show_item_menu)
        self.grid.external_drop_requested.connect(self.import_external_paths)
        self.grid.internal_drop_requested.connect(self.handle_grid_drop)
        self.grid.zoom_requested.connect(self.adjust_icon_size)
        self.grid.background_context_requested.connect(self.show_grid_menu)

    def _effective_icon_size(self) -> int:
        stored = int(self.state.window.icon_size or 0)
        if stored > 0:
            return max(32, min(128, stored))
        return max(32, min(128, desktop_icon_size(48)))

    def adjust_icon_size(self, direction: int) -> None:
        new_size = max(32, min(128, self._icon_size + (4 if direction > 0 else -4)))
        if new_size == self._icon_size:
            return
        self._icon_size = new_size
        self.state.window.icon_size = new_size
        self.store.save()
        self.grid.set_icon_size(new_size)
        self.show_toast(f"图标大小 {new_size}px")

    def reset_icon_size(self) -> None:
        self._icon_size = max(32, min(128, desktop_icon_size(48)))
        self.state.window.icon_size = 0
        self.store.save()
        self.grid.set_icon_size(self._icon_size)
        self.show_toast(f"图标大小已跟随桌面：{self._icon_size}px")

    def _restore_geometry(self) -> None:
        window = self.state.window
        target = QRect(window.x or 0, window.y or 0, window.width, window.height)
        screens = QApplication.screens()
        visible = any(screen.availableGeometry().intersects(target) for screen in screens)
        if window.x is None or window.y is None or not visible:
            available = QApplication.primaryScreen().availableGeometry()
            width = min(window.width, available.width() - 40)
            height = min(window.height, available.height() - 40)
            self.resize(width, height)
            self.move(
                available.x() + (available.width() - width) // 2,
                available.y() + max(24, (available.height() - height) // 2),
            )
        else:
            screen = QApplication.screenAt(target.center()) or QApplication.primaryScreen()
            available = screen.availableGeometry()
            width = min(max(self.minimumWidth(), target.width()), available.width())
            height = min(max(self.minimumHeight(), target.height()), available.height())
            x = min(max(target.x(), available.left()), available.right() - width + 1)
            y = min(max(target.y(), available.top()), available.bottom() - height + 1)
            self.setGeometry(x, y, width, height)

    def refresh(self) -> None:
        categories = sorted(self.state.categories, key=lambda item: item.order)
        valid_ids = {category.id for category in categories}
        if self._current_category_id not in valid_ids:
            self._current_category_id = categories[0].id
        self.selected_ids = {item_id for item_id in self.selected_ids if self.vault.item_for_id(item_id)}
        counts = {category.id: len(self.vault.items_for_category(category.id)) for category in categories}
        self.category_bar.set_categories(categories, counts, self._current_category_id)
        current = next(
            (category for category in categories if category.id == self._current_category_id),
            categories[0],
        )
        self.title_bar.set_category(current.name)
        items = self.vault.items_for_category(self._current_category_id)
        self.grid.set_items(items, self._current_category_id, self.selected_ids)
        # The count always reflects the selected category's visible items.
        self.title_bar.set_count(len(items))
        self.title_bar.set_pin(self.state.window.topmost)

    def select_category(self, category_id: str) -> None:
        if category_id == self._current_category_id:
            return
        self._current_category_id = category_id
        self.selected_ids.clear()
        self.last_selected_id = ""
        self.refresh()

    def minimize_window(self) -> None:
        self._restore_auto_hide(animate=False)
        self.showMinimized()
        self.hidden_to_tray.emit()

    def hide_to_tray(self) -> None:
        self._restore_auto_hide(animate=False)
        self.hide()
        self.hidden_to_tray.emit()

    def set_quitting(self, quitting: bool) -> None:
        self._quitting = quitting

    def set_topmost(self, enabled: bool) -> None:
        enabled = bool(enabled)
        if self.state.window.topmost == enabled:
            return
        self.state.window.topmost = enabled
        self.store.save()
        self._apply_window_flags(enabled)
        self.title_bar.set_pin(enabled)
        self.show()
        self.raise_()

    def show_toast(self, text: str, error: bool = False) -> None:
        self.toast.show_message(text, error=error)

    def eventFilter(self, obj, event) -> bool:  # noqa: N802
        if (
            event.type() == QEvent.Type.Wheel
            and self.isVisible()
            and not self._collapsed
            and event.modifiers() & Qt.KeyboardModifier.ControlModifier
            and self.frameGeometry().contains(event.globalPosition().toPoint())
        ):
            delta = event.angleDelta().y() or event.pixelDelta().y()
            if delta:
                self.adjust_icon_size(1 if delta > 0 else -1)
            event.accept()
            return True
        return super().eventFilter(obj, event)

    def dragEnterEvent(self, event) -> None:  # noqa: N802
        if event.mimeData().hasUrls() and not event.mimeData().hasFormat(INTERNAL_MIME):
            event.acceptProposedAction()
            return
        super().dragEnterEvent(event)

    def dropEvent(self, event) -> None:  # noqa: N802
        if event.mimeData().hasUrls() and not event.mimeData().hasFormat(INTERNAL_MIME):
            paths = [Path(url.toLocalFile()) for url in event.mimeData().urls() if url.isLocalFile()]
            if paths:
                self.import_external_paths(self._current_category_id, paths)
                event.acceptProposedAction()
                return
        super().dropEvent(event)

    def showEvent(self, event) -> None:  # noqa: N802
        super().showEvent(event)
        self.update()
        self._schedule_auto_hide_check(600)

    def moveEvent(self, event) -> None:  # noqa: N802
        super().moveEvent(event)
        if not self._initializing and not self._folding and not self._collapsed:
            self._geometry_timer.start()
        if not self._auto_hide_hidden and not self._auto_hide_animating:
            self._schedule_auto_hide_check(500)

    def _layout_resize_handles(self) -> None:
        handles = getattr(self, "_resize_handles", None)
        if not handles:
            return
        width, height = self.width(), self.height()
        border, corner = 5, 14
        left, right, top, bottom, bottom_left, bottom_right = handles
        left.setGeometry(QRect(0, 0, border, height))
        right.setGeometry(QRect(width - border, 0, border, height))
        # The title-bar buttons start below this strip, so it can span the edge.
        top.setGeometry(QRect(8, 0, max(0, width - 16), border))
        bottom.setGeometry(QRect(0, height - border, width, border))
        bottom_left.setGeometry(QRect(0, height - corner, corner, corner))
        bottom_right.setGeometry(QRect(width - corner, height - corner, corner, corner))
        for handle in handles:
            handle.raise_()

    def resizeEvent(self, event) -> None:  # noqa: N802
        super().resizeEvent(event)
        self._layout_resize_handles()
        self._apply_rounded_mask()
        if not self._initializing and not self._folding and not self._collapsed:
            self._geometry_timer.start()

    def _apply_sidebar_state_initial(self) -> None:
        self.title_bar.set_sidebar_state(self._sidebar_collapsed)
        if not self._sidebar_collapsed:
            return
        self.category_bar.hide()
        handle = self.splitter.handle(1)
        if handle is not None:
            handle.hide()
        self.splitter.setHandleWidth(0)
        total = max(1, sum(self.splitter.sizes()))
        self.splitter.setSizes([0, total])

    def toggle_sidebar(self) -> None:
        if self._folding:
            return
        self._sidebar_collapsed = not self._sidebar_collapsed
        self.state.window.sidebar_collapsed = self._sidebar_collapsed
        if self._sidebar_collapsed:
            self._last_sidebar_width = max(150, min(260, self.category_bar.width() or self.state.window.sidebar_width))
            self.category_bar.hide()
            handle = self.splitter.handle(1)
            if handle is not None:
                handle.hide()
            self.splitter.setHandleWidth(0)
            total = max(1, self.splitter.width())
            self.splitter.setSizes([0, total])
        else:
            self.category_bar.setMinimumWidth(150)
            self.category_bar.setMaximumWidth(260)
            self.category_bar.show()
            self.splitter.setHandleWidth(12)
            handle = self.splitter.handle(1)
            if handle is not None:
                handle.show()
            total = max(1, self.splitter.width())
            width = max(150, min(260, self._last_sidebar_width))
            self.splitter.setSizes([width, max(1, total - width)])
        self.title_bar.set_sidebar_state(self._sidebar_collapsed)
        self.store.save()
        self.update()

    def toggle_fold(self) -> None:
        if self._folding:
            return
        if self._collapsed:
            self.expand_from_fold()
        else:
            self.collapse_to_titlebar()

    def collapse_to_titlebar(self) -> None:
        if self._folding or self._collapsed:
            return
        self._expanded_height = max(WINDOW_MIN_HEIGHT, self.height())
        self._collapsed = True
        self._folding = True
        self.title_bar.set_fold_state(True)
        self.splitter.setEnabled(False)
        self.toast.hide()
        self.setMinimumHeight(theme.TITLEBAR_HEIGHT)
        self._animate_height(theme.TITLEBAR_HEIGHT)

    def expand_from_fold(self) -> None:
        if self._folding or not self._collapsed:
            return
        self._collapsed = False
        self._folding = True
        self.splitter.show()
        self.splitter.setEnabled(True)
        self.setMinimumHeight(WINDOW_MIN_HEIGHT)
        self.title_bar.set_fold_state(False)
        self._animate_height(max(WINDOW_MIN_HEIGHT, self._expanded_height))

    def _animate_height(self, height: int) -> None:
        start = self.geometry()
        end = QRect(start.x(), start.y(), start.width(), height)
        self._fold_animation.stop()
        self._fold_animation.setStartValue(start)
        self._fold_animation.setEndValue(end)
        self._fold_animation.start()

    def _on_fold_finished(self) -> None:
        self._folding = False
        if self._collapsed:
            self.splitter.hide()
            for handle in self._resize_handles:
                handle.hide()
            self.setMinimumHeight(theme.TITLEBAR_HEIGHT)
        else:
            self.splitter.show()
            for handle in self._resize_handles:
                handle.show()
                handle.raise_()
            self.setMinimumHeight(WINDOW_MIN_HEIGHT)
        self._schedule_auto_hide_check(500)
        self.update()

    @staticmethod
    def _screen_for_rect(rect: QRect):
        return QApplication.screenAt(rect.center()) or QApplication.primaryScreen()

    def _nearest_auto_hide_edge(self, rect: QRect) -> str:
        screen = self._screen_for_rect(rect)
        if screen is None:
            return ""
        area = screen.availableGeometry()
        distances = {
            "top": abs(rect.y() - area.y()),
            "bottom": abs((rect.y() + rect.height()) - (area.y() + area.height())),
            "left": abs(rect.x() - area.x()),
            "right": abs((rect.x() + rect.width()) - (area.x() + area.width())),
        }
        edge = min(distances, key=distances.get)
        return edge if distances[edge] <= 12 else ""

    def _auto_hide_target(self, rect: QRect, edge: str) -> QRect:
        screen = self._screen_for_rect(rect)
        if screen is None:
            return rect
        area = screen.availableGeometry()
        strip = 5
        x, y, width, height = rect.x(), rect.y(), rect.width(), rect.height()
        if edge == "top":
            y = area.y() - height + strip
        elif edge == "bottom":
            y = area.y() + area.height() - strip
        elif edge == "left":
            x = area.x() - width + strip
        elif edge == "right":
            x = area.x() + area.width() - strip
        return QRect(x, y, width, height)

    def _schedule_auto_hide_check(self, delay: int = 500) -> None:
        if (
            not self.state.window.auto_hide_enabled
            or not self.isVisible()
            or self.isMinimized()
            or self._auto_hide_hidden
            or self._auto_hide_animating
        ):
            return
        self._auto_hide_check_timer.start(delay)

    def set_auto_hide_enabled(self, enabled: bool) -> None:
        enabled = bool(enabled)
        self.state.window.auto_hide_enabled = enabled
        self.store.save()
        self._auto_hide_check_timer.stop()
        if not enabled:
            self._restore_auto_hide(animate=False)
            return
        self._schedule_auto_hide_check(300)

    def _check_auto_hide(self) -> None:
        if (
            not self.state.window.auto_hide_enabled
            or self._auto_hide_hidden
            or self._auto_hide_animating
            or self._folding
            or not self.isVisible()
            or self.isMinimized()
        ):
            return
        if QApplication.mouseButtons() != Qt.MouseButton.NoButton:
            self._schedule_auto_hide_check(450)
            return
        if self.frameGeometry().contains(QCursor.pos()):
            self._schedule_auto_hide_check(450)
            return
        edge = self._nearest_auto_hide_edge(self.frameGeometry())
        if not edge:
            self._restore_auto_hide_topmost()
            return
        self._start_auto_hide(edge)

    def _start_auto_hide(self, edge: str) -> None:
        if self._auto_hide_hidden or self._auto_hide_animating:
            return
        rect = QRect(self.geometry())
        self._auto_hide_restore_geometry = rect
        self._auto_hide_edge = edge
        self._auto_hide_hidden = True
        self._auto_hide_animating = True
        if not self.state.window.topmost:
            self._auto_hide_force_topmost = True
            self._apply_window_flags(True)
            self.show()
            self.raise_()
        self._auto_hide_animation.stop()
        self._auto_hide_animation.setStartValue(rect)
        self._auto_hide_animation.setEndValue(self._auto_hide_target(rect, edge))
        self._auto_hide_animation.start()

    def _poll_auto_hide_reveal(self) -> None:
        if not self._auto_hide_hidden or self._auto_hide_animating:
            return
        if not self.state.window.auto_hide_enabled:
            self._reveal_auto_hide()
            return
        rect = self._auto_hide_restore_geometry
        screen = self._screen_for_rect(rect)
        if screen is None:
            return
        area = screen.availableGeometry()
        cursor = QCursor.pos()
        edge = self._auto_hide_edge
        margin = 6
        reveal = False
        if edge == "top":
            reveal = cursor.y() <= area.y() + 5 and rect.left() - margin <= cursor.x() <= rect.right() + margin
        elif edge == "bottom":
            reveal = cursor.y() >= area.y() + area.height() - 5 and rect.left() - margin <= cursor.x() <= rect.right() + margin
        elif edge == "left":
            reveal = cursor.x() <= area.x() + 5 and rect.top() - margin <= cursor.y() <= rect.bottom() + margin
        elif edge == "right":
            reveal = cursor.x() >= area.x() + area.width() - 5 and rect.top() - margin <= cursor.y() <= rect.bottom() + margin
        if reveal:
            self._reveal_auto_hide()

    def _reveal_auto_hide(self) -> None:
        if not self._auto_hide_hidden or self._auto_hide_animating:
            return
        rect = self._auto_hide_restore_geometry
        self._auto_hide_hidden = False
        self._auto_hide_animating = True
        self._auto_hide_poll_timer.stop()
        self.show()
        self.raise_()
        self._auto_hide_animation.stop()
        self._auto_hide_animation.setStartValue(self.geometry())
        self._auto_hide_animation.setEndValue(rect)
        self._auto_hide_animation.start()

    def _on_auto_hide_finished(self) -> None:
        self._auto_hide_animating = False
        if self._auto_hide_hidden:
            self._auto_hide_poll_timer.start()
            self.raise_()
        else:
            self._auto_hide_poll_timer.stop()
            self._schedule_auto_hide_check(700)

    def _restore_auto_hide_topmost(self) -> None:
        if not self._auto_hide_force_topmost:
            return
        self._auto_hide_force_topmost = False
        if not self.state.window.topmost:
            self._apply_window_flags(False)
            self.show()

    def _restore_auto_hide(self, animate: bool = False) -> None:
        self._auto_hide_check_timer.stop()
        self._auto_hide_poll_timer.stop()
        self._auto_hide_animation.stop()
        if self._auto_hide_hidden:
            self._auto_hide_hidden = False
            self._auto_hide_animating = False
            if not self._auto_hide_restore_geometry.isNull():
                self.setGeometry(self._auto_hide_restore_geometry)
        self._restore_auto_hide_topmost()

    def _save_geometry(self) -> None:
        if (
            self._initializing
            or self._folding
            or self._collapsed
            or self._auto_hide_hidden
            or self._auto_hide_animating
        ):
            return
        self.state.window.x = self.x()
        self.state.window.y = self.y()
        self.state.window.width = self.width()
        self.state.window.height = self.height()
        self.state.window.sidebar_collapsed = self._sidebar_collapsed
        sizes = self.splitter.sizes()
        if sizes and not self._sidebar_collapsed:
            self.state.window.sidebar_width = max(150, min(260, sizes[0]))
        self.store.save()

    def _clamp_sidebar_width(self, *_args) -> None:
        if self._sidebar_collapsed:
            return
        sizes = self.splitter.sizes()
        if not sizes:
            return
        target = max(150, min(260, sizes[0]))
        if target == sizes[0]:
            return
        total = sum(sizes)
        self.splitter.setSizes([target, max(1, total - target)])

    def _schedule_geometry_save(self, *_args) -> None:
        self.update()
        if (
            not self._initializing
            and not self._folding
            and not self._collapsed
            and not self._auto_hide_hidden
            and not self._auto_hide_animating
        ):
            self._geometry_timer.start()

    def closeEvent(self, event) -> None:  # noqa: N802
        if self._quitting:
            event.accept()
            return
        self.hide_to_tray()
        event.ignore()

    def _apply_rounded_mask(self) -> None:
        path = QPainterPath()
        path.addRoundedRect(
            QRectF(self.rect()),
            WINDOW_CORNER_RADIUS,
            WINDOW_CORNER_RADIUS,
        )
        self.setMask(QRegion(path.toFillPolygon().toPolygon()))

    @staticmethod
    def _build_matte_texture() -> QPixmap:
        """Build a barely visible fixed grain so large surfaces feel matte."""
        pixmap = QPixmap(64, 64)
        pixmap.fill(Qt.GlobalColor.transparent)
        painter = QPainter(pixmap)
        for y in range(64):
            for x in range(64):
                token = (x * 73 + y * 151 + x * y * 17) & 255
                if token < 18:
                    painter.setPen(QColor(255, 255, 255, 3))
                    painter.drawPoint(x, y)
                elif token > 238:
                    painter.setPen(QColor(0, 0, 0, 5))
                    painter.drawPoint(x, y)
        painter.end()
        return pixmap

    def paintEvent(self, event) -> None:  # noqa: N802
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        painter.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform, True)
        rect = QRectF(self.rect())
        clip = QPainterPath()
        clip.addRoundedRect(rect, WINDOW_CORNER_RADIUS, WINDOW_CORNER_RADIUS)
        painter.setClipPath(clip)

        window_gradient = QLinearGradient(0, 0, 0, self.height())
        window_gradient.setColorAt(0.0, QColor(theme.WINDOW_TOP))
        window_gradient.setColorAt(1.0, QColor(theme.WINDOW_BOTTOM))
        painter.setBrush(window_gradient)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.drawRect(rect)

        title_height = float(self.title_bar.height())
        sidebar_width = float(self.category_bar.width() or self.state.window.sidebar_width)
        content_left = 0.0 if self._sidebar_collapsed else sidebar_width
        if self.height() > title_height:
            if not self._sidebar_collapsed:
                painter.fillRect(
                    QRectF(0, title_height, sidebar_width, self.height() - title_height),
                    QColor(theme.SIDEBAR),
                )
            content_rect = QRectF(
                content_left,
                title_height,
                max(0.0, self.width() - content_left),
                self.height() - title_height,
            )
            content_gradient = QLinearGradient(
                content_rect.left(), content_rect.top(),
                content_rect.left(), content_rect.bottom(),
            )
            content_gradient.setColorAt(0.0, QColor(theme.CONTENT_TOP))
            content_gradient.setColorAt(0.55, QColor(theme.CONTENT))
            content_gradient.setColorAt(1.0, QColor(theme.CONTENT_BOTTOM))
            painter.fillRect(content_rect, content_gradient)

        toolbar_gradient = QLinearGradient(0, 0, 0, title_height)
        toolbar_gradient.setColorAt(0.0, QColor(theme.TOOLBAR_TOP))
        toolbar_gradient.setColorAt(1.0, QColor(theme.TOOLBAR_BOTTOM))
        painter.fillRect(QRectF(0, 0, self.width(), title_height), toolbar_gradient)

        # Fixed low-alpha grain: visible as surface texture, never as noise over
        # icon artwork or labels.
        if not self._matte_texture.isNull():
            painter.drawTiledPixmap(rect.toRect(), self._matte_texture)

        painter.setPen(QPen(theme.qcolor(theme.INNER_HIGHLIGHT), 1))
        painter.drawLine(QPointF(14, 0.5), QPointF(max(14.0, self.width() - 14), 0.5))
        painter.setPen(QPen(theme.qcolor(theme.SEPARATOR_STRONG), 1))
        painter.drawLine(
            QPointF(0, title_height - 0.5),
            QPointF(self.width(), title_height - 0.5),
        )

        bottom_shade = QLinearGradient(0, self.height() - 22, 0, self.height())
        bottom_shade.setColorAt(0.0, QColor(0, 0, 0, 0))
        bottom_shade.setColorAt(1.0, QColor(0, 0, 0, 18))
        painter.fillRect(
            QRectF(0, max(title_height, self.height() - 22), self.width(), 22),
            bottom_shade,
        )

        if self._auto_hide_hidden:
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(theme.qcolor(theme.ACCENT, 190))
            if self._auto_hide_edge == "top":
                painter.drawRoundedRect(QRectF(self.width() / 2 - 26, 1, 52, 3), 1.5, 1.5)
            elif self._auto_hide_edge == "bottom":
                painter.drawRoundedRect(QRectF(self.width() / 2 - 26, self.height() - 4, 52, 3), 1.5, 1.5)
            elif self._auto_hide_edge == "left":
                painter.drawRoundedRect(QRectF(1, self.height() / 2 - 26, 3, 52), 1.5, 1.5)
            elif self._auto_hide_edge == "right":
                painter.drawRoundedRect(QRectF(self.width() - 4, self.height() / 2 - 26, 3, 52), 1.5, 1.5)
        painter.end()

    def handle_selection(self, item_id: str, modifiers: int) -> None:
        ctrl = bool(modifiers & int(Qt.KeyboardModifier.ControlModifier.value))
        shift = bool(modifiers & int(Qt.KeyboardModifier.ShiftModifier.value))
        if ctrl:
            if item_id in self.selected_ids:
                self.selected_ids.remove(item_id)
            else:
                self.selected_ids.add(item_id)
            self.last_selected_id = item_id
        elif shift and self.last_selected_id:
            items = self.vault.items_for_category(self._current_category_id)
            ids = [item.id for item in items]
            try:
                start = ids.index(self.last_selected_id)
                end = ids.index(item_id)
            except ValueError:
                self.selected_ids = {item_id}
            else:
                lo, hi = sorted((start, end))
                self.selected_ids = set(ids[lo : hi + 1])
        else:
            self.selected_ids = {item_id}
            self.last_selected_id = item_id
        self.grid.set_selection(self.selected_ids)

    def activate_item(self, item_id: str) -> None:
        item = self.vault.item_for_id(item_id)
        if not item:
            return
        path = self.vault.item_path(item)
        if not path.exists():
            item.missing = True
            self.store.save()
            self.refresh()
            self.show_toast(f"{item.display_name} 已不在仓库中", error=True)
            return
        if not QDesktopServices.openUrl(QUrl.fromLocalFile(str(path))):
            self.show_toast(f"Windows 无法打开：{item.display_name}", error=True)
            return
        self.vault.record_launch(item_id)
        if self._current_category_id == "favorites":
            # Ranking may have changed, so the 常用 view is rebuilt.
            self.refresh()

    def _drag_pixmap(self, icon: QIcon, count: int) -> QPixmap:
        if count <= 1:
            return icon.pixmap(72, 72)
        canvas = QPixmap(88, 88)
        canvas.fill(Qt.GlobalColor.transparent)
        painter = QPainter(canvas)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        painter.setOpacity(0.94)
        painter.drawPixmap(8, 12, 64, 64, icon.pixmap(64, 64))
        painter.setOpacity(1.0)
        badge = QRectF(54, 3, 30, 21)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor(101, 214, 255, 235))
        painter.drawRoundedRect(badge, 10.5, 10.5)
        badge_font = QFont("Segoe UI")
        badge_font.setPointSizeF(9.0)
        badge_font.setWeight(QFont.Weight.Bold)
        painter.setFont(badge_font)
        painter.setPen(QColor("#10202A"))
        painter.drawText(badge, Qt.AlignmentFlag.AlignCenter, str(count))
        painter.end()
        return canvas

    def start_drag(self, item_id: str) -> None:
        if item_id not in self.selected_ids:
            self.selected_ids = {item_id}
            self.last_selected_id = item_id
            self.grid.set_selection(self.selected_ids)
        ordered_ids = [
            item.id
            for item in self.vault.items_for_category(self._current_category_id)
            if item.id in self.selected_ids
        ]
        if not ordered_ids:
            return
        paths: list[Path] = []
        first_icon: QIcon | None = None
        for selected_id in ordered_ids:
            item = self.vault.item_for_id(selected_id)
            if item:
                path = self.vault.item_path(item)
                if path.exists():
                    paths.append(path)
                    first_icon = first_icon or self.icon_provider.icon(item)
        if not paths:
            self.show_toast("没有可拖出的文件", error=True)
            return

        mime = QMimeData()
        mime.setData(INTERNAL_MIME, encode_internal_items(ordered_ids))
        mime.setUrls([QUrl.fromLocalFile(str(path)) for path in paths])
        drag = QDrag(self)
        drag.setMimeData(mime)
        if first_icon:
            drag.setPixmap(self._drag_pixmap(first_icon, len(ordered_ids)))
        self._drag_session = DragSession(item_ids=ordered_ids)
        action = drag.exec(
            Qt.DropAction.MoveAction | Qt.DropAction.CopyAction,
            Qt.DropAction.MoveAction,
        )
        session = self._drag_session
        self._drag_session = None
        if session and session.internal:
            self.refresh()
            return
        if action == Qt.DropAction.MoveAction:
            warnings = self.vault.finalize_external_move(ordered_ids)
            self.refresh()
            if warnings:
                self.show_toast(warnings[0], error=True)
            else:
                self.show_toast(f"已移出 {len(ordered_ids)} 个图标")
        elif action == Qt.DropAction.CopyAction:
            self.show_toast(f"已复制 {len(ordered_ids)} 个图标，桌匣中保留原项")

    def handle_grid_drop(self, category_id: str, index: int, item_ids: list[str]) -> None:
        if self._drag_session:
            self._drag_session.internal = True
        self.vault.reorder_items(item_ids, category_id, index)
        self._current_category_id = category_id
        self.selected_ids = set(item_ids)
        self.refresh()

    def handle_category_drop(self, category_id: str, item_ids: list[str]) -> None:
        if self._drag_session:
            self._drag_session.internal = True
        self.vault.move_items_to_category(item_ids, category_id)
        self._current_category_id = category_id
        self.selected_ids = set(item_ids)
        self.refresh()

    def import_external_paths(self, category_id: str, paths: object, copy_only: bool = False) -> None:
        if self._import_busy:
            self.show_toast("另一批文件正在移入，请稍候", error=True)
            return
        local_paths = [Path(path) for path in paths if isinstance(path, (str, Path))]
        local_paths = [path for path in local_paths if path.exists()]
        if not local_paths:
            self.show_toast("只支持拖入本地文件或文件夹", error=True)
            return
        self._import_busy = True
        self._last_import_copy_only = copy_only
        self._last_import_category = category_id
        logging.info("Import requested: category=%s count=%s copy_only=%s", category_id, len(local_paths), copy_only)
        self.show_toast(f"正在{'复制' if copy_only else '移入'} {len(local_paths)} 个项目…")
        worker = ImportWorker(self.vault, local_paths, category_id, copy_only, self)
        self._import_thread = worker
        worker.result_ready.connect(self._on_import_finished)
        worker.finished.connect(lambda: self._clear_import_worker(worker))
        worker.start()

    def _on_import_finished(self, result: ImportResult) -> None:
        self._import_busy = False
        if self._last_import_category == "favorites" and result.imported:
            # Dropping onto 常用 means "keep these at hand": pin them.
            self.vault.move_items_to_category([item.id for item in result.imported], "favorites")
        self.refresh()
        if result.failed:
            for failure in result.failed:
                logging.warning("Import failed: %s: %s", failure.path, failure.message)
            first = result.failed[0]
            suffix = f"，另有 {len(result.failed) - 1} 个失败" if len(result.failed) > 1 else ""
            self.show_toast(f"已移入 {len(result.imported)} 个；{first.path}: {first.message}{suffix}", error=True)
            access_denied = any(
                marker in failure.message.lower()
                for failure in result.failed
                for marker in ("winerror 5", "access is denied", "拒绝访问", "permission")
            )
            if access_denied:
                logging.error("Privileged move failed for %s items", len(result.failed))
                self.show_toast("真实移动失败：请检查 DeskNest 文件助手是否已安装", error=True)
        else:
            copy_count = sum(1 for item in result.imported if item.source_retained)
            logging.info("Import completed: %s items, copied=%s", len(result.imported), copy_count)
            if copy_count:
                self.show_toast(f"已收纳 {len(result.imported)} 个图标（{copy_count} 个使用副本，桌面原图标保留）")
            else:
                self.show_toast(f"已移入 {len(result.imported)} 个图标")

    def retry_failed_as_copy(self) -> None:
        paths = list(self._pending_permission_paths)
        category_id = self._pending_permission_category or self._current_category_id
        self._pending_permission_paths = []
        if paths and not self._import_busy:
            self.import_external_paths(category_id, paths, copy_only=True)

    def show_permission_dialog(self) -> None:
        if is_process_elevated():
            self.show_toast("当前已是管理员权限，但仍无法修改该文件，请检查文件是否被占用", error=True)
            return
        box = QMessageBox(self)
        box.setIcon(QMessageBox.Icon.Warning)
        box.setWindowTitle("需要更高权限")
        box.setText("Windows 拒绝了桌面文件移动。")
        box.setInformativeText(
            "当前桌匣运行在受限权限下。你可以复制一份到桌匣继续使用，或尝试以管理员身份重启。"
        )
        copy_button = box.addButton("复制到桌匣（保留原图标）", QMessageBox.ButtonRole.ActionRole)
        restart_button = box.addButton("以管理员身份重启", QMessageBox.ButtonRole.AcceptRole)
        box.addButton("取消", QMessageBox.ButtonRole.RejectRole)
        box.exec()
        if box.clickedButton() is copy_button:
            paths = list(self._pending_permission_paths)
            category_id = self._pending_permission_category or self._current_category_id
            self._pending_permission_paths = []
            if paths:
                self.import_external_paths(category_id, paths, copy_only=True)
        elif box.clickedButton() is restart_button:
            self.restart_as_admin()

    def restart_as_admin(self) -> None:
        if is_process_elevated():
            return
        if not request_elevated_restart():
            self.show_toast("未能启动管理员实例，请右键 DeskNest.exe 并选择“以管理员身份运行”", error=True)
            return
        self.store.save()
        self.set_quitting(True)
        app = QApplication.instance()
        server = getattr(app, "_desknest_server", None)
        if server is not None:
            server.close()
        self.close()
        QTimer.singleShot(100, app.quit)

    def _clear_import_worker(self, worker: ImportWorker) -> None:
        if self._import_thread is worker:
            self._import_thread = None

    def export_selected_to_desktop(self) -> None:
        if not self.selected_ids:
            return
        destination = desktop_dirs()[0]
        ids = list(self.selected_ids)
        result = self.vault.move_items_to(ids, destination, rename_on_conflict=True)
        self.refresh()
        if result.failed:
            self.show_toast(f"移出失败：{result.failed[0].message}", error=True)
        else:
            self.show_toast(f"已移出 {len(result.moved)} 个图标到桌面")

    def delete_selected(self) -> None:
        if not self.selected_ids:
            return
        answer = QMessageBox.question(
            self,
            "删除到回收站",
            f"将 {len(self.selected_ids)} 个图标移到回收站？",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.Cancel,
            QMessageBox.StandardButton.Cancel,
        )
        if answer != QMessageBox.StandardButton.Yes:
            return
        deleted, failed, _ = self.vault.delete_to_recycle_bin(list(self.selected_ids))
        self.selected_ids.clear()
        self.refresh()
        if failed:
            self.show_toast(f"已删除 {len(deleted)} 个；{failed[0].message}", error=True)
        else:
            self.show_toast(f"已删除 {len(deleted)} 个图标到回收站")

    def show_item_menu(self, item_id: str, position: QPoint) -> None:
        if item_id not in self.selected_ids:
            self.selected_ids = {item_id}
            self.last_selected_id = item_id
            self.grid.set_selection(self.selected_ids)
        items = [item for item_id in self.selected_ids if (item := self.vault.item_for_id(item_id)) is not None]
        if not items:
            return
        menu = QMenu(self)
        menu.setStyleSheet(
            f"QMenu {{ background: {theme.SIDEBAR_RAISED}; color: {theme.TEXT_PRIMARY};"
            f" border: 1px solid {theme.SEPARATOR_STRONG}; border-radius: 10px; padding: 6px; }}"
            "QMenu::item { padding: 7px 24px 7px 12px; border-radius: 7px; }"
            f"QMenu::item:selected {{ background: {theme.ACCENT_FILL}; color: {theme.TEXT_PRIMARY}; }}"
            f"QMenu::separator {{ height: 1px; background: {theme.SEPARATOR}; margin: 5px 8px; }}"
        )
        if len(items) == 1:
            item = items[0]
            menu.addAction("打开", lambda: self.activate_item(item.id))
            menu.addAction("编辑显示名称…", lambda: self.rename_item_dialog(item.id))
            menu.addAction("在仓库中显示", lambda: show_in_explorer(self.vault.item_path(item)))
            if item.pinned:
                menu.addAction("从常用移除", lambda: self.unpin_selected())
            else:
                menu.addAction("固定到常用", lambda: self.pin_selected())
            if item.source_retained:
                retained_action = menu.addAction("桌面原图标仍保留（当前为副本）")
                retained_action.setEnabled(False)
            menu.addSeparator()
        elif any(item.pinned for item in items):
            menu.addAction("从常用移除", lambda: self.unpin_selected())
            menu.addSeparator()

        category_menu = menu.addMenu("移动到分类")
        for category in sorted(self.state.categories, key=lambda value: value.order):
            if category.id == "favorites":
                action = category_menu.addAction("常用（固定）")
                action.setEnabled(any(not item.pinned for item in items))
                action.triggered.connect(lambda _checked=False: self.move_selected_to_category("favorites"))
                continue
            action = category_menu.addAction(category.name)
            action.setEnabled(any(item.category_id != category.id for item in items))
            action.triggered.connect(lambda _checked=False, cid=category.id: self.move_selected_to_category(cid))

        menu.addAction(f"移出到桌面（{len(items)}）", self.export_selected_to_desktop)
        menu.addAction(f"删除到回收站（{len(items)}）", self.delete_selected)
        menu.exec(position)

    def rename_item_dialog(self, item_id: str) -> None:
        item = self.vault.item_for_id(item_id)
        if not item:
            return
        name, accepted = QInputDialog.getText(self, "编辑显示名称", "显示名称：", text=item.display_name)
        if not accepted:
            return
        try:
            self.vault.rename_item(item_id, name)
        except VaultError as exc:
            self.show_toast(str(exc), error=True)
            return
        self.refresh()

    def move_selected_to_category(self, category_id: str) -> None:
        self.vault.move_items_to_category(list(self.selected_ids), category_id)
        self.refresh()

    def pin_selected(self) -> None:
        self.vault.move_items_to_category(list(self.selected_ids), "favorites")
        self.refresh()
        self.show_toast("已固定到常用")

    def unpin_selected(self) -> None:
        self.vault.unpin_items(list(self.selected_ids))
        self.refresh()
        self.show_toast("已从常用移除")

    def add_category(self) -> None:
        name, accepted = QInputDialog.getText(self, "新建分类", "分类名称：")
        if not accepted or not name.strip():
            return
        palette = list(theme.CATEGORY_COLORS)
        default = QColor(palette[len(self.state.categories) % len(palette)])
        color = QColorDialog.getColor(default, self, "选择分类颜色")
        if not color.isValid():
            color = default
        try:
            category = self.vault.add_category(name, color.name())
        except VaultError as exc:
            self.show_toast(str(exc), error=True)
            return
        self._current_category_id = category.id
        self.selected_ids.clear()
        self.refresh()

    def reorder_category(self, category_id: str, target_index: int) -> None:
        if self.vault.reorder_category(category_id, target_index):
            self.refresh()

    def _move_category(self, category_id: str, delta: int) -> None:
        self.vault.move_category(category_id, delta)
        self.refresh()

    def show_category_menu(self, category_id: str, position: QPoint) -> None:
        category = next((item for item in self.state.categories if item.id == category_id), None)
        if not category:
            return
        menu = QMenu(self)
        menu.setStyleSheet(
            f"QMenu {{ background: {theme.SIDEBAR_RAISED}; color: {theme.TEXT_PRIMARY};"
            f" border: 1px solid {theme.SEPARATOR_STRONG}; border-radius: 10px; padding: 6px; }}"
            "QMenu::item { padding: 7px 24px 7px 12px; border-radius: 7px; }"
            f"QMenu::item:selected {{ background: {theme.ACCENT_FILL}; color: {theme.TEXT_PRIMARY}; }}"
        )
        if category_id in VIRTUAL_CATEGORY_IDS:
            hint = menu.addAction("按使用频率自动排序")
            hint.setEnabled(False)
            menu.exec(position)
            return
        menu.addAction("重命名分类…", lambda: self.rename_category_dialog(category_id))
        menu.addAction("更改颜色…", lambda: self.change_category_color(category_id))
        self._add_arrange_actions(menu, category_id)
        menu.addAction("向左移动", lambda: self._move_category(category_id, -1))
        menu.addAction("向右移动", lambda: self._move_category(category_id, 1))
        menu.addSeparator()
        delete_action = menu.addAction("删除分类…", lambda: self.delete_category_dialog(category_id))
        delete_action.setEnabled(len(self.state.categories) > 1 and category_id not in VIRTUAL_CATEGORY_IDS)
        menu.exec(position)

    def _add_arrange_actions(self, menu: QMenu, category_id: str) -> None:
        arrange = menu.addMenu("自动排列")
        for label, mode in (
            ("按名称", "name"),
            ("按类型", "type"),
            ("按添加时间", "added"),
        ):
            action = arrange.addAction(label)
            action.triggered.connect(
                lambda _checked=False, cid=category_id, sort_mode=mode: self.sort_category(cid, sort_mode)
            )

    def sort_category(self, category_id: str, mode: str) -> None:
        labels = {"name": "名称", "type": "类型", "added": "添加时间"}
        self.vault.sort_category(category_id, mode)
        self.refresh()
        self.show_toast(f"已按{labels.get(mode, mode)}自动排列")

    def show_grid_menu(self, position: QPoint) -> None:
        menu = QMenu(self)
        menu.setStyleSheet(
            f"QMenu {{ background: {theme.SIDEBAR_RAISED}; color: {theme.TEXT_PRIMARY};"
            f" border: 1px solid {theme.SEPARATOR_STRONG}; border-radius: 10px; padding: 6px; }}"
            "QMenu::item { padding: 7px 24px 7px 12px; border-radius: 7px; }"
            f"QMenu::item:selected {{ background: {theme.ACCENT_FILL}; color: {theme.TEXT_PRIMARY}; }}"
            f"QMenu::separator {{ height: 1px; background: {theme.SEPARATOR}; margin: 5px 8px; }}"
        )
        self._add_arrange_actions(menu, self._current_category_id)
        menu.addSeparator()
        menu.addAction("图标大小跟随桌面", self.reset_icon_size)
        menu.exec(position)

    def rename_category_dialog(self, category_id: str) -> None:
        category = next((item for item in self.state.categories if item.id == category_id), None)
        if not category:
            return
        name, accepted = QInputDialog.getText(self, "重命名分类", "分类名称：", text=category.name)
        if not accepted:
            return
        try:
            self.vault.rename_category(category_id, name)
        except VaultError as exc:
            self.show_toast(str(exc), error=True)
            return
        self.refresh()

    def change_category_color(self, category_id: str) -> None:
        category = next((item for item in self.state.categories if item.id == category_id), None)
        if not category:
            return
        color = QColorDialog.getColor(QColor(category.color), self, "选择分类颜色")
        if not color.isValid():
            return
        self.vault.set_category_color(category_id, color.name())
        self.refresh()

    def delete_category_dialog(self, category_id: str) -> None:
        others = [
            item
            for item in sorted(self.state.categories, key=lambda value: value.order)
            if item.id != category_id and item.id not in VIRTUAL_CATEGORY_IDS
        ]
        if not others:
            self.show_toast("至少需要保留一个分类", error=True)
            return
        labels = [category.name for category in others]
        label, accepted = QInputDialog.getItem(self, "删除分类", "把该分类中的图标移动到：", labels, 0, False)
        if not accepted:
            return
        target = others[labels.index(label)]
        try:
            self.vault.delete_category(category_id, target.id)
        except VaultError as exc:
            self.show_toast(str(exc), error=True)
            return
        self._current_category_id = target.id
        self.selected_ids.clear()
        self.refresh()
