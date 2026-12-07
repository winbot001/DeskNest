from __future__ import annotations

import json
import math
from dataclasses import dataclass
from pathlib import Path

from PySide6.QtCore import QElapsedTimer, QEvent, QMimeData, QPoint, QPointF, QRect, QRectF, QSize, Qt, QTimer, QUrl, Signal, Property
from PySide6.QtGui import QAction, QCursor, QColor, QDrag, QFont, QFontMetrics, QIcon, QPainter, QPainterPath, QPen, QPixmap
from PySide6.QtWidgets import (
    QAbstractButton,
    QApplication,
    QFrame,
    QHBoxLayout,
    QLabel,
    QMenu,
    QPushButton,
    QScrollArea,
    QSizePolicy,
    QToolButton,
    QVBoxLayout,
    QWidget,
)

from . import theme
from .flow_layout import FlowLayout
from .models import Category, DockItem
from .vault import VaultService


INTERNAL_MIME = "application/x-desknest-items"


def encode_internal_items(item_ids: list[str], source: str = "grid") -> bytes:
    return json.dumps({"ids": item_ids, "source": source}, ensure_ascii=False).encode("utf-8")


def decode_internal_items(mime: QMimeData) -> list[str]:
    if not mime.hasFormat(INTERNAL_MIME):
        return []
    try:
        payload = json.loads(bytes(mime.data(INTERNAL_MIME)).decode("utf-8"))
        ids = payload.get("ids", [])
        return [str(item) for item in ids if isinstance(item, str)]
    except (ValueError, UnicodeDecodeError, AttributeError, json.JSONDecodeError):
        return []


def _glyph_pixmap(kind: str, color: QColor, size: int = 18) -> QPixmap:
    """Paint small, consistent title-bar glyphs without relying on emoji fonts."""
    pixmap = QPixmap(size, size)
    pixmap.fill(Qt.GlobalColor.transparent)
    painter = QPainter(pixmap)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)

    if kind == "pin":
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(color)
        # Round head plus a short tapered needle reads as a pushpin at 18px.
        painter.drawEllipse(QRectF(4.8, 2.2, 8.4, 7.2))
        path = QPainterPath()
        path.moveTo(6.2, 7.8)
        path.lineTo(11.8, 7.8)
        path.lineTo(10.4, 10.8)
        path.lineTo(9.5, 16.0)
        path.lineTo(8.5, 10.8)
        path.closeSubpath()
        painter.drawPath(path)
    elif kind in {"chevron_down", "chevron_up", "chevron_left", "chevron_right"}:
        pen = QPen(color, 1.9)
        pen.setCapStyle(Qt.PenCapStyle.RoundCap)
        pen.setJoinStyle(Qt.PenJoinStyle.RoundJoin)
        painter.setPen(pen)
        if kind == "chevron_down":
            painter.drawLine(QPointF(5.0, 7.0), QPointF(9.0, 11.0))
            painter.drawLine(QPointF(9.0, 11.0), QPointF(13.0, 7.0))
        elif kind == "chevron_up":
            painter.drawLine(QPointF(5.0, 11.0), QPointF(9.0, 7.0))
            painter.drawLine(QPointF(9.0, 7.0), QPointF(13.0, 11.0))
        elif kind == "chevron_left":
            painter.drawLine(QPointF(11.0, 5.0), QPointF(7.0, 9.0))
            painter.drawLine(QPointF(7.0, 9.0), QPointF(11.0, 13.0))
        else:
            painter.drawLine(QPointF(7.0, 5.0), QPointF(11.0, 9.0))
            painter.drawLine(QPointF(11.0, 9.0), QPointF(7.0, 13.0))
    elif kind == "minimize":
        pen = QPen(color, 1.9)
        pen.setCapStyle(Qt.PenCapStyle.RoundCap)
        painter.setPen(pen)
        painter.drawLine(QPointF(4.5, 9.0), QPointF(13.5, 9.0))
    elif kind == "hide_tray":
        pen = QPen(color, 1.6)
        pen.setCapStyle(Qt.PenCapStyle.RoundCap)
        pen.setJoinStyle(Qt.PenJoinStyle.RoundJoin)
        painter.setPen(pen)
        painter.drawLine(QPointF(9.0, 2.5), QPointF(9.0, 11.0))
        painter.drawLine(QPointF(5.8, 7.8), QPointF(9.0, 11.0))
        painter.drawLine(QPointF(12.2, 7.8), QPointF(9.0, 11.0))
        painter.drawLine(QPointF(4.0, 10.0), QPointF(4.0, 14.5))
        painter.drawLine(QPointF(4.0, 14.5), QPointF(14.0, 14.5))
        painter.drawLine(QPointF(14.0, 14.5), QPointF(14.0, 10.0))

    painter.end()
    return pixmap


def _tool_icon(kind: str, normal: str = theme.TEXT_SECONDARY, checked: str = theme.ACCENT) -> QIcon:
    icon = QIcon()
    icon.addPixmap(_glyph_pixmap(kind, QColor(normal)), QIcon.Mode.Normal, QIcon.State.Off)
    icon.addPixmap(_glyph_pixmap(kind, QColor(checked)), QIcon.Mode.Normal, QIcon.State.On)
    icon.addPixmap(_glyph_pixmap(kind, QColor("#FFFFFF")), QIcon.Mode.Active, QIcon.State.Off)
    icon.addPixmap(_glyph_pixmap(kind, QColor(checked)), QIcon.Mode.Active, QIcon.State.On)
    return icon


ICON_SIZE_MIN = 32
ICON_SIZE_MAX = 128
MAX_HOVER_SCALE = 1.5
HOVER_SPRING_STIFFNESS = 260.0
HOVER_SPRING_DAMPING = 23.0
HOVER_WAVE_RADIUS_FACTOR = 1.06


def clamp_icon_size(value: int) -> int:
    return max(ICON_SIZE_MIN, min(ICON_SIZE_MAX, int(value)))


def _tile_metrics(icon_px: int) -> tuple[int, int, int, int]:
    icon_px = clamp_icon_size(icon_px)
    max_icon = int(round(icon_px * MAX_HOVER_SCALE))
    icon_bottom = max_icon + 2
    label_top = icon_bottom + 4
    # Reserve only the actual enlarged icon plus a narrow optical gutter. The
    # grid uses a small negative gap so adjacent maximum-size icons still do not
    # overlap while the resting icons read as one compact Dock row.
    width = max(76, max_icon + 12)
    height = label_top + 34
    return width, height, icon_bottom, label_top


def _label_lines(text: str, metrics: QFontMetrics, width: int) -> list[str]:
    """Wrap a tile label to at most two lines, preserving a useful suffix."""
    text = text.strip()
    if not text:
        return [""]
    if metrics.horizontalAdvance(text) <= width:
        return [text]

    lo, hi = 1, len(text)
    while lo < hi:
        mid = (lo + hi + 1) // 2
        if metrics.horizontalAdvance(text[:mid]) <= width:
            lo = mid
        else:
            hi = mid - 1
    cut = max(1, lo)
    space = text.rfind(" ", 0, cut + 1)
    if space >= 4:
        cut = space
    first = text[:cut].rstrip()
    rest = text[cut:].lstrip()
    if not first:
        return [metrics.elidedText(text, Qt.TextElideMode.ElideMiddle, width)]
    if not rest:
        return [first]
    return [first, metrics.elidedText(rest, Qt.TextElideMode.ElideMiddle, width)]


class TitleBar(QWidget):
    fold_requested = Signal()
    minimize_requested = Signal()
    sidebar_toggled = Signal()
    pin_toggled = Signal(bool)
    _folded = False
    _sidebar_collapsed = False

    def __init__(self, icon: QIcon, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setFixedHeight(56)
        self._drag_offset: QPoint | None = None
        layout = QHBoxLayout(self)
        layout.setContentsMargins(16, 7, 12, 5)
        layout.setSpacing(8)

        logo = QLabel()
        logo.setPixmap(icon.pixmap(24, 24))
        logo.setFixedSize(24, 24)
        layout.addWidget(logo)

        self.title_label = QLabel("常用")
        self.title_label.setObjectName("titleLabel")
        self.title_label.setStyleSheet(
            f"QWidget#titleLabel {{ color: {theme.TEXT_PRIMARY}; font-size: 15px; font-weight: 600; }}"
        )
        layout.addWidget(self.title_label)

        self.count_label = QLabel("0 个图标")
        self.count_label.setStyleSheet(
            f"color: {theme.TEXT_SECONDARY}; font-size: 13px; font-weight: 500;"
        )
        layout.addWidget(self.count_label)
        layout.addStretch(1)

        button_style = (
            "QToolButton { border: 1px solid transparent; border-radius: 8px;"
            " background: transparent; padding: 0; }"
            "QToolButton:hover { background: rgba(255,255,255,0.065);"
            " border-color: rgba(255,255,255,0.045); }"
            "QToolButton:pressed { background: rgba(255,255,255,0.11); }"
        )

        self.sidebar_button = QToolButton()
        self.sidebar_button.setIcon(
            _tool_icon("chevron_left", normal=theme.TEXT_SECONDARY, checked=theme.ACCENT)
        )
        self.sidebar_button.setIconSize(QSize(16, 16))
        self.sidebar_button.setToolTip("收起侧栏")
        self.sidebar_button.setAccessibleName("收起侧栏")
        self.sidebar_button.setCursor(Qt.CursorShape.PointingHandCursor)
        self.sidebar_button.setFixedSize(28, 28)
        self.sidebar_button.setStyleSheet(button_style)
        self.sidebar_button.clicked.connect(self.sidebar_toggled)
        layout.insertWidget(0, self.sidebar_button)
        layout.insertSpacing(1, 2)

        self.pin_button = QToolButton()
        self.pin_button.setIcon(_tool_icon("pin"))
        self.pin_button.setIconSize(QSize(18, 18))
        self.pin_button.setToolTip("始终置顶")
        self.pin_button.setAccessibleName("始终置顶")
        self.pin_button.setCheckable(True)
        self.pin_button.setCursor(Qt.CursorShape.PointingHandCursor)
        self.pin_button.setFixedSize(30, 30)
        self.pin_button.setStyleSheet(
            button_style
            + f"QToolButton:checked {{ background: {theme.ACCENT_FILL}; }}"
        )
        self.pin_button.toggled.connect(self.pin_toggled)
        layout.addWidget(self.pin_button)

        self.minimize_button = QToolButton()
        self.minimize_button.setIcon(_tool_icon("minimize"))
        self.minimize_button.setIconSize(QSize(18, 18))
        self.minimize_button.setToolTip("最小化")
        self.minimize_button.setAccessibleName("最小化")
        self.minimize_button.setCursor(Qt.CursorShape.PointingHandCursor)
        self.minimize_button.setFixedSize(30, 30)
        self.minimize_button.setStyleSheet(button_style)
        self.minimize_button.clicked.connect(self.minimize_requested)
        layout.addWidget(self.minimize_button)

        self.hide_button = QToolButton()
        self.hide_button.setIcon(_tool_icon("chevron_down", normal=theme.TEXT_SECONDARY, checked=theme.DANGER))
        self.hide_button.setIconSize(QSize(18, 18))
        self.hide_button.setToolTip("折叠桌匣")
        self.hide_button.setAccessibleName("折叠桌匣")
        self.hide_button.setCursor(Qt.CursorShape.PointingHandCursor)
        self.hide_button.setFixedSize(30, 30)
        self.hide_button.setStyleSheet(button_style)
        self.hide_button.clicked.connect(self.fold_requested)
        layout.addWidget(self.hide_button)

    def paintEvent(self, event) -> None:  # noqa: N802
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        # A single inset highlight plus one hairline gives the chrome a precise
        # matte edge without drawing a full window outline.
        painter.setPen(QPen(theme.qcolor(theme.INNER_HIGHLIGHT), 1))
        painter.drawLine(14, 0, max(14, self.width() - 14), 0)
        painter.setPen(QPen(theme.qcolor(theme.SEPARATOR_STRONG), 1))
        painter.drawLine(0, self.height() - 1, self.width(), self.height() - 1)
        painter.end()

    def set_category(self, name: str) -> None:
        self.title_label.setText(name or "桌匣")

    def set_fold_state(self, folded: bool) -> None:
        self._folded = bool(folded)
        self.hide_button.setIcon(
            _tool_icon(
                "chevron_up" if folded else "chevron_down",
                normal=theme.TEXT_SECONDARY,
                checked=theme.DANGER,
            )
        )
        text = "展开桌匣" if folded else "折叠桌匣"
        self.hide_button.setToolTip(text)
        self.hide_button.setAccessibleName(text)

    def set_sidebar_state(self, collapsed: bool) -> None:
        self._sidebar_collapsed = bool(collapsed)
        self.sidebar_button.setIcon(
            _tool_icon(
                "chevron_right" if collapsed else "chevron_left",
                normal=theme.TEXT_SECONDARY,
                checked=theme.ACCENT,
            )
        )
        text = "展开侧栏" if collapsed else "收起侧栏"
        self.sidebar_button.setToolTip(text)
        self.sidebar_button.setAccessibleName(text)

    def set_count(self, count: int) -> None:
        self.count_label.setText(f"{count} 个图标")

    def set_pin(self, enabled: bool) -> None:
        self.pin_button.blockSignals(True)
        self.pin_button.setChecked(enabled)
        self.pin_button.blockSignals(False)

    def mousePressEvent(self, event) -> None:  # noqa: N802
        if event.button() == Qt.MouseButton.LeftButton:
            self._drag_offset = event.globalPosition().toPoint() - self.window().frameGeometry().topLeft()
            event.accept()
            return
        super().mousePressEvent(event)

    def mouseMoveEvent(self, event) -> None:  # noqa: N802
        if self._drag_offset is not None and event.buttons() & Qt.MouseButton.LeftButton:
            self.window().move(event.globalPosition().toPoint() - self._drag_offset)
            event.accept()
            return
        super().mouseMoveEvent(event)

    def mouseReleaseEvent(self, event) -> None:  # noqa: N802
        self._drag_offset = None
        super().mouseReleaseEvent(event)


class ToastBar(QLabel):
    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.setFixedHeight(30)
        self.setVisible(False)
        self._timer = QTimer(self)
        self._timer.setSingleShot(True)
        self._timer.timeout.connect(self.hide)

    def show_message(self, text: str, error: bool = False, duration_ms: int = 3600) -> None:
        color = theme.DANGER if error else theme.TEXT_SECONDARY
        self.setText(text)
        self.setStyleSheet(
            f"color: {color}; font-size: 14px; background: transparent;"
            f" border-top: 1px solid {theme.SEPARATOR}; padding: 0 12px;"
        )
        self.show()
        self._timer.start(duration_ms)


class IconTile(QWidget):
    selection_requested = Signal(str, int)
    activate_requested = Signal(str)
    drag_requested = Signal(str)
    context_requested = Signal(str, QPoint)
    hover_changed = Signal(str, bool)

    def __init__(
        self, item: DockItem, icon: QIcon, icon_size: int = 48, parent: QWidget | None = None
    ) -> None:
        super().__init__(parent)
        self.item = item
        self.icon = icon
        self._icon_px = clamp_icon_size(icon_size)
        self._icon_pixmap = icon.pixmap(QSize(512, 512))
        self.selected = False
        self._hovered = False
        self._scale = 1.0
        self._target_scale = 1.0
        self._scale_velocity = 0.0
        self._press_pos: QPoint | None = None
        self._suppress_click = False
        self._apply_size()
        self.setMouseTracking(True)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        tooltip = item.display_name
        if item.source_retained:
            tooltip += "\n副本模式：桌面原文件或快捷方式仍然保留"
        elif item.original_path:
            tooltip += f"\n{item.original_path}"
        self.setToolTip(tooltip)

    def _apply_size(self) -> None:
        width, height, self._icon_bottom, self._label_top = _tile_metrics(self._icon_px)
        self.setFixedSize(width, height)
        self.updateGeometry()
        self.update()

    def set_icon_size(self, icon_size: int) -> None:
        icon_size = clamp_icon_size(icon_size)
        if self._icon_px == icon_size:
            return
        self._icon_px = icon_size
        self._apply_size()

    def get_scale(self) -> float:
        return self._scale

    def set_scale(self, value: float) -> None:
        self._scale = max(1.0, min(MAX_HOVER_SCALE, float(value)))
        self._scale_velocity = 0.0
        self.update()

    scale = Property(float, get_scale, set_scale)

    def set_target_scale(self, value: float) -> None:
        self._target_scale = max(1.0, min(MAX_HOVER_SCALE, float(value)))

    def advance_scale(self, elapsed_seconds: float) -> bool:
        """Advance a lightly damped spring and report whether it still moves."""
        dt = max(0.001, min(0.05, float(elapsed_seconds)))
        substeps = max(1, min(5, int(math.ceil(dt / (1.0 / 120.0)))))
        step = dt / substeps
        for _ in range(substeps):
            acceleration = (
                (self._target_scale - self._scale) * HOVER_SPRING_STIFFNESS
                - self._scale_velocity * HOVER_SPRING_DAMPING
            )
            self._scale_velocity += acceleration * step
            self._scale += self._scale_velocity * step
            if self._scale < 1.0:
                self._scale = 1.0
                self._scale_velocity = max(0.0, self._scale_velocity)
            elif self._scale > MAX_HOVER_SCALE:
                self._scale = MAX_HOVER_SCALE
                self._scale_velocity = min(0.0, self._scale_velocity)

        settled = (
            abs(self._target_scale - self._scale) < 0.0008
            and abs(self._scale_velocity) < 0.015
        )
        if settled:
            self._scale = self._target_scale
            self._scale_velocity = 0.0
        self.update()
        return not settled

    def reset_scale(self) -> None:
        self._scale = 1.0
        self._target_scale = 1.0
        self._scale_velocity = 0.0
        self.update()

    def set_selected(self, selected: bool) -> None:
        if self.selected != selected:
            self.selected = selected
            self.update()

    def enterEvent(self, event) -> None:  # noqa: N802
        self._hovered = True
        self.raise_()
        self.hover_changed.emit(self.item.id, True)
        self.update()
        super().enterEvent(event)

    def leaveEvent(self, event) -> None:  # noqa: N802
        self._hovered = False
        self.hover_changed.emit(self.item.id, False)
        self.update()
        super().leaveEvent(event)

    def mousePressEvent(self, event) -> None:  # noqa: N802
        if event.button() == Qt.MouseButton.LeftButton:
            self._press_pos = event.position().toPoint()
            self._suppress_click = bool(event.modifiers() & (Qt.KeyboardModifier.ControlModifier | Qt.KeyboardModifier.ShiftModifier))
            self.selection_requested.emit(self.item.id, int(event.modifiers().value))
            event.accept()
            return
        if event.button() == Qt.MouseButton.RightButton:
            self.selection_requested.emit(self.item.id, int(Qt.KeyboardModifier.ControlModifier.value))
            self.context_requested.emit(self.item.id, event.globalPosition().toPoint())
            event.accept()
            return
        super().mousePressEvent(event)

    def mouseMoveEvent(self, event) -> None:  # noqa: N802
        if self._press_pos is not None and event.buttons() & Qt.MouseButton.LeftButton:
            distance = (event.position().toPoint() - self._press_pos).manhattanLength()
            if distance >= QApplication.startDragDistance():
                self._press_pos = None
                self.drag_requested.emit(self.item.id)
                event.accept()
                return
        super().mouseMoveEvent(event)

    def mouseReleaseEvent(self, event) -> None:  # noqa: N802
        if event.button() == Qt.MouseButton.LeftButton:
            should_activate = self._press_pos is not None and not self._suppress_click
            self._press_pos = None
            self._suppress_click = False
            if should_activate:
                self.activate_requested.emit(self.item.id)
            event.accept()
            return
        super().mouseReleaseEvent(event)

    def paintEvent(self, event) -> None:  # noqa: N802
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        painter.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform, True)
        scale = self._scale
        panel = QRectF(4, 4, self.width() - 8, self.height() - 8)
        if self.selected:
            painter.setBrush(theme.qcolor(theme.ACCENT, 42))
            painter.setPen(Qt.PenStyle.NoPen)
            painter.drawRoundedRect(panel, 13, 13)
        elif self._hovered:
            painter.setBrush(QColor(255, 255, 255, 12))
            painter.setPen(Qt.PenStyle.NoPen)
            painter.drawRoundedRect(panel, 13, 13)

        icon_size = self._icon_px * scale
        icon_rect = QRectF(
            (self.width() - icon_size) / 2,
            self._icon_bottom - icon_size,
            icon_size,
            icon_size,
        )
        shadow = QRectF(icon_rect.x() + 1, icon_rect.y() + 2, icon_rect.width() - 2, icon_rect.height() - 2)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor(0, 0, 0, 30))
        painter.drawRoundedRect(shadow, 12 * scale, 12 * scale)
        pixmap = self._icon_pixmap
        if not pixmap.isNull():
            painter.drawPixmap(icon_rect.toRect(), pixmap)

        if self.item.missing:
            painter.setBrush(QColor(10, 14, 20, 150))
            painter.setPen(QPen(theme.qcolor(theme.DANGER, 230), 3))
            painter.drawEllipse(icon_rect.adjusted(12, 12, -12, -12))
            painter.drawLine(
                QPointF(icon_rect.center().x() - 12, icon_rect.center().y() - 12),
                QPointF(icon_rect.center().x() + 12, icon_rect.center().y() + 12),
            )

        font = QFont("Microsoft YaHei UI")
        font.setPointSizeF(10.5)
        font.setWeight(QFont.Weight.Normal)
        painter.setFont(font)
        painter.setPen(theme.qcolor(theme.TEXT_PRIMARY) if not self.item.missing else theme.qcolor(theme.DANGER))
        metrics = QFontMetrics(font)
        label_width = self.width() - 12
        lines = _label_lines(self.item.display_name, metrics, label_width)
        line_height = metrics.lineSpacing()
        for index, label in enumerate(lines[:2]):
            rect = QRectF(6, self._label_top + index * line_height, label_width, line_height)
            painter.drawText(
                rect,
                Qt.AlignmentFlag.AlignHCenter | Qt.AlignmentFlag.AlignTop,
                label,
            )
        if self.item.source_retained:
            badge = QRectF(self.width() - 27, 13, 18, 18)
            painter.setBrush(theme.qcolor(theme.ACCENT, 210))
            painter.setPen(Qt.PenStyle.NoPen)
            painter.drawEllipse(badge)
            painter.setPen(QColor("#0B1A2A"))
            badge_font = QFont("Segoe UI Symbol", 8, QFont.Weight.Bold)
            painter.setFont(badge_font)
            painter.drawText(badge, Qt.AlignmentFlag.AlignCenter, "C")
        painter.end()


class CategoryGlyph(QWidget):
    """Small monochrome SF-style glyph for the category sidebar."""

    def __init__(self, category_id: str, color: str, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.category_id = category_id
        self.color = QColor(color)
        self.setFixedSize(18, 18)
        self.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents, True)

    def set_color(self, color: str) -> None:
        self.color = QColor(color)
        self.update()

    def paintEvent(self, event) -> None:  # noqa: N802
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        pen = QPen(
            self.color, 1.6, Qt.PenStyle.SolidLine,
            Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin,
        )
        painter.setPen(pen)
        painter.setBrush(Qt.BrushStyle.NoBrush)
        kind = self.category_id
        if kind == "favorites":
            path = QPainterPath()
            for index in range(10):
                radius = 7.0 if index % 2 == 0 else 3.2
                angle = math.radians(-90 + index * 36)
                point = QPointF(9 + math.cos(angle) * radius, 9 + math.sin(angle) * radius)
                if index == 0:
                    path.moveTo(point)
                else:
                    path.lineTo(point)
            path.closeSubpath()
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(self.color)
            painter.drawPath(path)
        elif kind == "tools":
            painter.drawEllipse(QRectF(10.2, 1.8, 5.8, 5.8))
            painter.drawLine(QPointF(11.8, 6.6), QPointF(4.6, 13.8))
            painter.drawLine(QPointF(3.0, 12.2), QPointF(5.8, 15.0))
        elif kind == "games":
            painter.drawRoundedRect(QRectF(2, 5, 14, 9), 4, 4)
            painter.drawLine(QPointF(5.6, 9.5), QPointF(8.2, 9.5))
            painter.drawLine(QPointF(6.9, 8.2), QPointF(6.9, 10.8))
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(self.color)
            painter.drawEllipse(QPointF(11.7, 8.6), 1.1, 1.1)
            painter.drawEllipse(QPointF(13.7, 10.5), 1.1, 1.1)
        elif kind == "files":
            path = QPainterPath()
            path.moveTo(2.5, 6.2)
            path.lineTo(7.3, 6.2)
            path.lineTo(9.0, 4.2)
            path.lineTo(15.5, 4.2)
            path.lineTo(15.5, 14.3)
            path.lineTo(2.5, 14.3)
            path.closeSubpath()
            painter.setBrush(theme.qcolor(self.color.name(), 55))
            painter.drawPath(path)
        else:
            path = QPainterPath()
            path.moveTo(9, 2.2)
            path.lineTo(15.8, 9.0)
            path.lineTo(9, 15.8)
            path.lineTo(2.2, 9.0)
            path.closeSubpath()
            painter.setBrush(theme.qcolor(self.color.name(), 55))
            painter.drawPath(path)
        painter.end()


class CategoryButton(QPushButton):
    selected_requested = Signal(str)
    context_requested = Signal(str, QPoint)
    internal_drop_requested = Signal(str, object)
    external_drop_requested = Signal(str, object)

    def __init__(self, category: Category, count: int, selected: bool, parent: QWidget | None = None) -> None:
        super().__init__("", parent)
        self.category = category
        self._drag_active = False
        self.setCheckable(True)
        self.setChecked(selected)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setAcceptDrops(True)
        self.setFixedHeight(38)
        self.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)

        layout = QHBoxLayout(self)
        layout.setContentsMargins(9, 0, 9, 0)
        layout.setSpacing(8)

        self._display_color = theme.category_display_color(category.id, category.color)
        self.glyph = CategoryGlyph(category.id, self._display_color)
        layout.addWidget(self.glyph)

        self.name_label = QLabel(category.name)
        self.name_label.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents, True)
        self.name_label.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Preferred)
        self.name_label.setMinimumWidth(0)
        name_font = QFont("Microsoft YaHei UI")
        name_font.setPointSizeF(10.5)
        name_font.setWeight(QFont.Weight.Medium)
        self.name_label.setFont(name_font)
        layout.addWidget(self.name_label, 1)

        self.count_label = QLabel(str(count))
        self.count_label.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents, True)
        self.count_label.setAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        count_font = QFont("Microsoft YaHei UI")
        count_font.setPointSizeF(10)
        self.count_label.setFont(count_font)
        layout.addWidget(self.count_label, 0)

        self._refresh_style()
        self.toggled.connect(lambda _checked=False: self._refresh_style())
        self.clicked.connect(lambda: self.selected_requested.emit(self.category.id))

    def _style(self, selected: bool) -> str:
        if self._drag_active:
            background = theme.ACCENT_FILL_STRONG
            border = f"1px dashed {theme.ACCENT}"
        elif selected:
            background = theme.ACCENT_FILL
            border = "1px solid transparent"
        else:
            background = "transparent"
            border = "1px solid transparent"
        hover = theme.ACCENT_FILL if selected else theme.HOVER
        return (
            "QPushButton {"
            f" background: {background}; border: {border};"
            " border-radius: 8px; padding: 0; text-align: left;"
            " }"
            f"QPushButton:hover {{ background: {hover}; }}"
            f"QPushButton:pressed {{ background: {theme.ACCENT_FILL_STRONG}; }}"
        )

    def _refresh_style(self) -> None:
        selected = self.isChecked()
        self.setStyleSheet(self._style(selected))
        name_color = theme.TEXT_PRIMARY if selected else "#C9C9CE"
        count_color = theme.TEXT_SECONDARY
        self.name_label.setStyleSheet(f"color: {name_color}; background: transparent;")
        self.count_label.setStyleSheet(f"color: {count_color}; background: transparent;")
        self.glyph.set_color(theme.TEXT_PRIMARY if selected else self._display_color)

    def set_drag_active(self, active: bool) -> None:
        active = bool(active)
        if self._drag_active == active:
            return
        self._drag_active = active
        self._refresh_style()

    def dragEnterEvent(self, event) -> None:  # noqa: N802
        has_local_url = event.mimeData().hasUrls() and any(
            url.isLocalFile() for url in event.mimeData().urls()
        )
        if event.mimeData().hasFormat(INTERNAL_MIME) or has_local_url:
            self.set_drag_active(True)
            event.acceptProposedAction()
        else:
            self.set_drag_active(False)
            super().dragEnterEvent(event)

    def dragMoveEvent(self, event) -> None:  # noqa: N802
        if event.mimeData().hasFormat(INTERNAL_MIME) or event.mimeData().hasUrls():
            event.acceptProposedAction()
        else:
            super().dragMoveEvent(event)

    def dragLeaveEvent(self, event) -> None:  # noqa: N802
        self.set_drag_active(False)
        super().dragLeaveEvent(event)

    def dropEvent(self, event) -> None:  # noqa: N802
        self.set_drag_active(False)
        ids = decode_internal_items(event.mimeData())
        if ids:
            self.internal_drop_requested.emit(self.category.id, ids)
            event.acceptProposedAction()
            return
        if event.mimeData().hasUrls():
            paths = [Path(url.toLocalFile()) for url in event.mimeData().urls() if url.isLocalFile()]
            if paths:
                self.external_drop_requested.emit(self.category.id, paths)
                event.acceptProposedAction()
                return
        super().dropEvent(event)

    def contextMenuEvent(self, event) -> None:  # noqa: N802
        self.context_requested.emit(self.category.id, event.globalPos())


class CategoryBar(QScrollArea):
    category_selected = Signal(str)
    add_requested = Signal()
    context_requested = Signal(str, QPoint)
    internal_drop_requested = Signal(str, object)
    external_drop_requested = Signal(str, object)

    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setWidgetResizable(True)
        self.setFrameShape(QFrame.Shape.NoFrame)
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.setMinimumWidth(150)
        self.setMaximumWidth(260)
        self.setStyleSheet("QScrollArea { background: transparent; border: 0; }")
        self.content = QWidget()
        self.content.setStyleSheet("background: transparent;")
        self.layout = QVBoxLayout(self.content)
        self.layout.setContentsMargins(8, 12, 8, 10)
        self.layout.setSpacing(2)
        self.setWidget(self.content)

    def set_categories(self, categories: list[Category], counts: dict[str, int], current_id: str) -> None:
        while self.layout.count():
            item = self.layout.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        section = QLabel("分类")
        section.setStyleSheet(
            f"color: {theme.TEXT_TERTIARY}; font-size: 12px; font-weight: 600;"
            " padding: 2px 9px 5px 9px; background: transparent;"
        )
        self.layout.addWidget(section)
        for category in sorted(categories, key=lambda value: value.order):
            button = CategoryButton(category, counts.get(category.id, 0), category.id == current_id)
            button.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
            button.selected_requested.connect(self.category_selected)
            button.context_requested.connect(self.context_requested)
            button.internal_drop_requested.connect(self.internal_drop_requested)
            button.external_drop_requested.connect(self.external_drop_requested)
            self.layout.addWidget(button)
        add_button = QToolButton()
        add_button.setText("＋  新建分类")
        add_button.setToolTip("新建分类")
        add_button.setCursor(Qt.CursorShape.PointingHandCursor)
        add_button.setFixedHeight(38)
        add_button.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        add_button.setStyleSheet(
            "QToolButton { border: 1px solid transparent; border-radius: 8px;"
            f" color: {theme.TEXT_TERTIARY}; font-size: 13px; font-weight: 500;"
            " background: transparent; text-align: left; padding-left: 9px; }"
            f"QToolButton:hover {{ color: {theme.TEXT_PRIMARY}; background: {theme.HOVER};"
            " border-color: rgba(255,255,255,0.045); }"
            f"QToolButton:pressed {{ background: {theme.ACCENT_FILL_STRONG}; }}"
        )
        add_button.clicked.connect(self.add_requested)
        self.layout.addWidget(add_button)
        self.layout.addStretch(1)


class IconGridView(QWidget):
    selection_requested = Signal(str, int)
    zoom_requested = Signal(int)
    background_context_requested = Signal(QPoint)
    activate_requested = Signal(str)
    drag_requested = Signal(str)
    context_requested = Signal(str, QPoint)
    external_drop_requested = Signal(str, object)
    internal_drop_requested = Signal(str, int, object)

    def __init__(
        self, vault: VaultService, icon_provider, icon_size: int = 48, parent: QWidget | None = None
    ) -> None:
        super().__init__(parent)
        self.vault = vault
        self.icon_provider = icon_provider
        self.icon_size = clamp_icon_size(icon_size)
        self.current_category_id = ""
        self.items: list[DockItem] = []
        self.tiles: dict[str, IconTile] = {}
        self._hovered_id = ""
        self._drag_active = False
        self._drop_index = -1
        self.setAcceptDrops(True)
        self.setMouseTracking(True)
        self.setStyleSheet("background: transparent;")
        self.flow = FlowLayout(self, margin=8, spacing=-4)
        self.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.MinimumExpanding)
        self._hover_clock = QElapsedTimer()
        self._hover_timer = QTimer(self)
        self._hover_timer.setInterval(16)
        self._hover_timer.setTimerType(Qt.TimerType.PreciseTimer)
        self._hover_timer.timeout.connect(self._advance_hover_animation)

    def set_items(self, items: list[DockItem], category_id: str, selected_ids: set[str]) -> None:
        self._hover_timer.stop()
        self._hover_clock.invalidate()
        self.current_category_id = category_id
        self.items = items
        while self.flow.count():
            item = self.flow.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        self.tiles.clear()
        for item in items:
            tile = IconTile(item, self.icon_provider.icon(item), self.icon_size, self)
            tile.set_selected(item.id in selected_ids)
            tile.selection_requested.connect(self.selection_requested)
            tile.activate_requested.connect(self.activate_requested)
            tile.drag_requested.connect(self.drag_requested)
            tile.context_requested.connect(self.context_requested)
            tile.hover_changed.connect(self._on_hover_changed)
            self.flow.addWidget(tile)
            self.tiles[item.id] = tile
        self._hovered_id = ""
        self._drag_active = False
        self._drop_index = -1
        for tile in self.tiles.values():
            tile.reset_scale()
            tile.show()
        self.flow.invalidate()
        self.flow.activate()
        self.updateGeometry()
        self.update()

    def set_selection(self, selected_ids: set[str]) -> None:
        for item_id, tile in self.tiles.items():
            tile.set_selected(item_id in selected_ids)

    def set_icon_size(self, icon_size: int) -> None:
        icon_size = clamp_icon_size(icon_size)
        if self.icon_size == icon_size:
            return
        self.icon_size = icon_size
        for tile in self.tiles.values():
            tile.set_icon_size(icon_size)
        self.flow.invalidate()
        self.flow.activate()
        self.updateGeometry()
        self.update()

    def wheelEvent(self, event) -> None:  # noqa: N802
        if event.modifiers() & Qt.KeyboardModifier.ControlModifier:
            delta = event.angleDelta().y() or event.pixelDelta().y()
            if delta:
                self.zoom_requested.emit(1 if delta > 0 else -1)
            event.accept()
            return
        super().wheelEvent(event)

    def contextMenuEvent(self, event) -> None:  # noqa: N802
        self.background_context_requested.emit(event.globalPos())

    def _on_hover_changed(self, item_id: str, entered: bool) -> None:
        if entered:
            self._hovered_id = item_id
        elif self._hovered_id == item_id:
            self._hovered_id = ""

        self._hover_clock.restart()
        self._update_hover_targets()
        if not self._hover_timer.isActive():
            self._hover_timer.start()

    def _update_hover_targets(self, position: QPointF | None = None) -> None:
        """Map pointer distance to a same-row Dock wave.

        Pointer movement is sampled continuously while a tile is hovered. Each
        icon then follows its own spring target, producing a trailing wave rather
        than launching one fixed 2D distance animation.
        """
        if not self.tiles:
            return

        pointer = QPointF(position) if position is not None else QPointF(
            self.mapFromGlobal(QCursor.pos())
        )
        anchor = None
        if position is not None:
            anchor = next(
                (tile for tile in self.tiles.values() if tile.geometry().contains(pointer.toPoint())),
                None,
            )
        if anchor is None:
            anchor = self.tiles.get(self._hovered_id)

        if anchor is None:
            for tile in self.tiles.values():
                tile.set_target_scale(1.0)
            return

        in_grid = self.rect().contains(pointer.toPoint())
        if not in_grid:
            pointer = QPointF(anchor.geometry().center())

        row_top = anchor.geometry().top()
        radius = max(78.0, float(anchor.width()) * HOVER_WAVE_RADIUS_FACTOR)
        for tile in self.tiles.values():
            same_row = abs(tile.geometry().top() - row_top) <= 1
            if not same_row:
                tile.set_target_scale(1.0)
                continue
            horizontal_distance = abs(tile.geometry().center().x() - pointer.x())
            influence = math.exp(-0.5 * (horizontal_distance / radius) ** 2)
            tile.set_target_scale(1.0 + (MAX_HOVER_SCALE - 1.0) * influence)

    def _advance_hover_animation(self) -> None:
        elapsed = 1.0 / 60.0
        if self._hover_clock.isValid():
            elapsed = self._hover_clock.restart() / 1000.0
        else:
            self._hover_clock.start()

        if self._hovered_id:
            self._update_hover_targets()
        else:
            for tile in self.tiles.values():
                tile.set_target_scale(1.0)

        moving = False
        for tile in self.tiles.values():
            moving = tile.advance_scale(elapsed) or moving
        if not self._hovered_id and not moving:
            self._hover_timer.stop()

    def drop_insert_index(self, position: QPoint) -> int:
        if not self.items:
            return 0
        for index, item in enumerate(self.items):
            tile = self.tiles.get(item.id)
            if not tile:
                continue
            geometry = tile.geometry()
            if position.y() < geometry.top():
                return index
            if geometry.top() <= position.y() <= geometry.bottom() and position.x() < geometry.center().x():
                return index
        return len(self.items)

    def _set_drag_state(self, active: bool, position: QPoint | None = None) -> None:
        self._drag_active = bool(active)
        if active:
            self._hovered_id = ""
            for tile in self.tiles.values():
                tile.set_target_scale(1.0)
        self._drop_index = self.drop_insert_index(position) if active and position is not None else -1
        self.update()

    def dragEnterEvent(self, event) -> None:  # noqa: N802
        has_local_url = event.mimeData().hasUrls() and any(
            url.isLocalFile() for url in event.mimeData().urls()
        )
        if event.mimeData().hasFormat(INTERNAL_MIME) or has_local_url:
            self._set_drag_state(True, event.position().toPoint())
            event.acceptProposedAction()
            return
        self._set_drag_state(False)
        super().dragEnterEvent(event)

    def dragMoveEvent(self, event) -> None:  # noqa: N802
        if event.mimeData().hasFormat(INTERNAL_MIME) or event.mimeData().hasUrls():
            self._set_drag_state(True, event.position().toPoint())
            event.acceptProposedAction()
            return
        self._set_drag_state(False)
        super().dragMoveEvent(event)

    def dragLeaveEvent(self, event) -> None:  # noqa: N802
        self._set_drag_state(False)
        super().dragLeaveEvent(event)

    def dropEvent(self, event) -> None:  # noqa: N802
        self._set_drag_state(False)
        ids = decode_internal_items(event.mimeData())
        if ids:
            index = self.drop_insert_index(event.position().toPoint())
            self.internal_drop_requested.emit(self.current_category_id, index, ids)
            event.acceptProposedAction()
            return
        if event.mimeData().hasUrls():
            paths = [Path(url.toLocalFile()) for url in event.mimeData().urls() if url.isLocalFile()]
            if paths:
                self.external_drop_requested.emit(self.current_category_id, paths)
                event.acceptProposedAction()
                return
        super().dropEvent(event)

    def _paint_drag_feedback(self, painter: QPainter) -> None:
        if not self._drag_active:
            return
        panel = QRectF(self.rect()).adjusted(5, 5, -5, -5)
        painter.setBrush(theme.qcolor(theme.ACCENT, 14))
        painter.setPen(
            QPen(
                theme.qcolor(theme.ACCENT, 150),
                1.5,
                Qt.PenStyle.DashLine if not self.items else Qt.PenStyle.SolidLine,
            )
        )
        painter.drawRoundedRect(panel, 12, 12)

        if not self.items or not 0 <= self._drop_index <= len(self.items):
            return
        index = self._drop_index
        if index < len(self.items):
            tile = self.tiles.get(self.items[index].id)
            if not tile:
                return
            x = tile.geometry().left() - 1
        else:
            tile = self.tiles.get(self.items[-1].id)
            if not tile:
                return
            x = tile.geometry().right() + 1
        y = tile.geometry().top() + 8
        height = max(24, tile.geometry().height() - 16)
        painter.setBrush(Qt.BrushStyle.NoBrush)
        painter.setPen(QPen(theme.qcolor(theme.ACCENT, 230), 2, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
        painter.drawLine(QPointF(x, y), QPointF(x, y + height))

    def paintEvent(self, event) -> None:  # noqa: N802
        super().paintEvent(event)
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        if not self.items:
            center = self.rect().center()
            art = QRectF(center.x() - 38, center.y() - 100, 76, 76)
            painter.setBrush(QColor(255, 255, 255, 8))
            painter.setPen(QPen(QColor(255, 255, 255, 28), 1.2))
            painter.drawRoundedRect(art, 18, 18)
            mini_colors = [theme.ACCENT, theme.SUCCESS, theme.WARNING, theme.PURPLE]
            for index, color in enumerate(mini_colors):
                column = index % 2
                row = index // 2
                tile = QRectF(art.x() + 17 + column * 23, art.y() + 17 + row * 23, 18, 18)
                painter.setBrush(theme.qcolor(color, 150))
                painter.setPen(Qt.PenStyle.NoPen)
                painter.drawRoundedRect(tile, 5, 5)

            title_font = QFont("Microsoft YaHei UI")
            title_font.setPointSizeF(15.0)
            title_font.setWeight(QFont.Weight.DemiBold)
            painter.setPen(theme.qcolor(theme.TEXT_PRIMARY))
            painter.setFont(title_font)
            painter.drawText(
                QRectF(20, center.y() + 2, self.width() - 40, 26),
                Qt.AlignmentFlag.AlignCenter,
                "把这个分类的图标拖进来",
            )
            hint_font = QFont("Microsoft YaHei UI")
            hint_font.setPointSizeF(11.0)
            painter.setPen(theme.qcolor(theme.TEXT_SECONDARY))
            painter.setFont(hint_font)
            painter.drawText(
                QRectF(20, center.y() + 34, self.width() - 40, 22),
                Qt.AlignmentFlag.AlignCenter,
                "文件会真实移入桌匣，拖出即可放回资源管理器",
            )
        self._paint_drag_feedback(painter)
        painter.end()
