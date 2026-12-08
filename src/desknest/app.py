from __future__ import annotations

import logging
import os
import sys
from pathlib import Path

from PySide6.QtCore import QRectF, QSize, Qt, QTimer
from PySide6.QtGui import (
    QAction,
    QColor,
    QFont,
    QIcon,
    QLinearGradient,
    QPainter,
    QPainterPath,
    QPen,
    QPixmap,
    QRadialGradient,
)
from PySide6.QtNetwork import QLocalServer, QLocalSocket
from PySide6.QtWidgets import QApplication, QMenu, QSystemTrayIcon

from . import theme
from .icons import IconProvider
from .platform_win import is_process_elevated, set_autostart, show_in_explorer
from .store import AppStore
from .vault import VaultService
from .window import DockWindow


SERVER_NAME = "DeskNest.SingleInstance"


def _app_icon_pixmap(size: int = 1024) -> QPixmap:
    pixmap = QPixmap(size, size)
    pixmap.fill(QColor(0, 0, 0, 0))
    painter = QPainter(pixmap)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)
    painter.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform, True)
    painter.scale(size / 1024.0, size / 1024.0)

    background = QPainterPath()
    background.addRoundedRect(QRectF(64, 64, 896, 896), 220, 220)
    painter.save()
    painter.setClipPath(background)
    base = QLinearGradient(64, 64, 64, 960)
    base.setColorAt(0.0, QColor("#17243A"))
    base.setColorAt(0.55, QColor("#0D1727"))
    base.setColorAt(1.0, QColor("#09111D"))
    painter.setBrush(base)
    painter.setPen(Qt.PenStyle.NoPen)
    painter.drawRect(QRectF(0, 0, 1024, 1024))

    glow = QRadialGradient(320, 240, 760)
    glow.setColorAt(0.0, QColor(10, 132, 255, 95))
    glow.setColorAt(0.55, QColor(10, 132, 255, 20))
    glow.setColorAt(1.0, QColor(10, 132, 255, 0))
    painter.setBrush(glow)
    painter.drawRect(QRectF(64, 64, 896, 896))

    def draw_tile(x: float, y: float, width: float, height: float, radius: float, top: str, bottom: str) -> None:
        tile = QPainterPath()
        tile.addRoundedRect(QRectF(x, y, width, height), radius, radius)
        for offset, alpha, grow in ((22, 62, 0), (10, 42, 5)):
            shadow = QPainterPath()
            shadow.addRoundedRect(
                QRectF(x - grow, y - grow + offset, width + grow * 2, height + grow * 2),
                radius + grow,
                radius + grow,
            )
            painter.setBrush(QColor(0, 0, 0, alpha))
            painter.setPen(Qt.PenStyle.NoPen)
            painter.drawPath(shadow)

        fill = QLinearGradient(x, y, x, y + height)
        fill.setColorAt(0.0, QColor(top))
        fill.setColorAt(1.0, QColor(bottom))
        painter.setBrush(fill)
        painter.setPen(QPen(QColor(255, 255, 255, 46), 4))
        painter.drawPath(tile)

        painter.save()
        painter.setClipPath(tile)
        gloss = QLinearGradient(x, y, x, y + height * 0.58)
        gloss.setColorAt(0.0, QColor(255, 255, 255, 72))
        gloss.setColorAt(1.0, QColor(255, 255, 255, 0))
        painter.setBrush(gloss)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.drawRect(QRectF(x, y, width, height * 0.58))
        painter.restore()

    draw_tile(190, 210, 380, 300, 82, "#3E9BFF", "#0A6FEA")
    draw_tile(454, 398, 380, 300, 82, "#52D97A", "#20B34C")
    draw_tile(210, 548, 330, 252, 68, "#FFB54A", "#F28400")

    painter.setBrush(Qt.BrushStyle.NoBrush)
    painter.setPen(QPen(QColor(255, 255, 255, 28), 6))
    painter.drawRoundedRect(QRectF(72, 72, 880, 880), 212, 212)
    painter.restore()
    painter.end()
    return pixmap


def create_app_icon() -> QIcon:
    return QIcon(_app_icon_pixmap(1024))


class ApplicationController:
    def __init__(self, app: QApplication, store: AppStore, vault: VaultService, window: DockWindow, icon: QIcon) -> None:
        self.app = app
        self.store = store
        self.vault = vault
        self.window = window
        self.icon = icon
        self.tray: QSystemTrayIcon | None = None
        self.show_action: QAction | None = None
        self.pin_action: QAction | None = None
        self.autostart_action: QAction | None = None
        self.auto_hide_action: QAction | None = None
        self.favorites_menu: QMenu | None = None
        self._favorites_actions: list[tuple[QAction, int]] = []
        self._build_tray()
        self.window.hidden_to_tray.connect(self._sync_show_action)

    def _build_tray(self) -> None:
        if not QSystemTrayIcon.isSystemTrayAvailable():
            return
        self.tray = QSystemTrayIcon(self.icon, self.app)
        self.tray.setToolTip("桌匣 DeskNest")
        menu = QMenu()
        menu.setStyleSheet(
            f"QMenu {{ background: {theme.SIDEBAR_RAISED}; color: {theme.TEXT_PRIMARY};"
            f" border: 1px solid {theme.SEPARATOR_STRONG}; border-radius: 10px; padding: 6px; }}"
            "QMenu::item { padding: 7px 28px 7px 12px; border-radius: 7px; }"
            f"QMenu::item:selected {{ background: {theme.ACCENT_FILL}; color: {theme.TEXT_PRIMARY}; }}"
            f"QMenu::separator {{ height: 1px; background: {theme.SEPARATOR}; margin: 5px 8px; }}"
        )
        self.show_action = menu.addAction("隐藏桌匣")
        self.show_action.triggered.connect(self.toggle_window)
        self.pin_action = menu.addAction("始终置顶")
        self.pin_action.setCheckable(True)
        self.pin_action.setChecked(self.store.state.window.topmost)
        self.pin_action.toggled.connect(self._set_pin)
        self.autostart_action = menu.addAction("开机启动")
        self.autostart_action.setCheckable(True)
        self.autostart_action.setChecked(self.store.state.autostart)
        self.autostart_action.toggled.connect(self._set_autostart)
        self.auto_hide_action = menu.addAction("靠近边缘自动隐藏")
        self.auto_hide_action.setCheckable(True)
        self.auto_hide_action.setChecked(self.store.state.window.auto_hide_enabled)
        self.auto_hide_action.toggled.connect(self._set_auto_hide)
        self.favorites_menu = menu.addMenu("常用显示数量")
        self._favorites_actions: list[tuple[QAction, int]] = []
        for limit in (6, 12, 18, 24):
            action = self.favorites_menu.addAction(f"前 {limit} 个")
            action.setCheckable(True)
            action.setChecked(limit == self.store.state.favorites_limit)
            action.triggered.connect(
                lambda _checked=False, value=limit: self._set_favorites_limit(value)
            )
            self._favorites_actions.append((action, limit))
        menu.addSeparator()
        menu.addAction("打开数据目录", lambda: show_in_explorer(self.store.data_dir))
        menu.addSeparator()
        menu.addAction("退出桌匣", self.quit)
        self.tray.setContextMenu(menu)
        self.tray.activated.connect(self._tray_activated)
        self.tray.show()

    def toggle_window(self) -> None:
        if self.window.isVisible() and not self.window.isMinimized():
            self.window.hide()
        else:
            self.window.show()
            self.window.raise_()
            self.window.activateWindow()
        self._sync_show_action()

    def show_window(self) -> None:
        self.window.show()
        self.window.raise_()
        self.window.activateWindow()
        self._sync_show_action()

    def _sync_show_action(self) -> None:
        if self.show_action:
            visible = self.window.isVisible() and not self.window.isMinimized()
            self.show_action.setText("隐藏桌匣" if visible else "显示桌匣")

    def _set_favorites_limit(self, limit: int) -> None:
        self.store.state.favorites_limit = max(3, min(60, limit))
        self.store.save()
        for action, value in self._favorites_actions:
            action.blockSignals(True)
            action.setChecked(value == self.store.state.favorites_limit)
            action.blockSignals(False)
        self.window.refresh()

    def _tray_activated(self, reason: QSystemTrayIcon.ActivationReason) -> None:
        if reason in (QSystemTrayIcon.ActivationReason.Trigger, QSystemTrayIcon.ActivationReason.DoubleClick):
            self.toggle_window()

    def _set_pin(self, enabled: bool) -> None:
        self.window.set_topmost(enabled)
        if self.pin_action:
            self.pin_action.blockSignals(True)
            self.pin_action.setChecked(enabled)
            self.pin_action.blockSignals(False)

    def _set_auto_hide(self, enabled: bool) -> None:
        self.window.set_auto_hide_enabled(enabled)
        if self.auto_hide_action:
            self.auto_hide_action.blockSignals(True)
            self.auto_hide_action.setChecked(enabled)
            self.auto_hide_action.blockSignals(False)

    def _set_autostart(self, enabled: bool) -> None:
        try:
            set_autostart(enabled)
        except OSError as exc:
            self.window.show_toast(str(exc), error=True)
            if self.autostart_action:
                self.autostart_action.blockSignals(True)
                self.autostart_action.setChecked(not enabled)
                self.autostart_action.blockSignals(False)
            return
        self.store.state.autostart = enabled
        self.store.save()
        self.window.show_toast("已开启开机启动" if enabled else "已关闭开机启动")

    def quit(self) -> None:
        if self.window._import_thread and self.window._import_thread.isRunning():
            self.window._import_thread.wait(1500)
        self.window.set_quitting(True)
        self.window.close()
        self.app.quit()


def _configure_logging(store: AppStore) -> None:
    log_file = store.logs_dir / "desknest.log"
    logging.basicConfig(
        filename=str(log_file),
        level=logging.INFO,
        format="%(asctime)s %(levelname)s %(name)s %(message)s",
        encoding="utf-8",
    )
    logging.info("DeskNest starting; data=%s", store.data_dir)


def _notify_existing_instance(server_name: str = SERVER_NAME) -> bool:
    socket = QLocalSocket()
    socket.connectToServer(server_name)
    if socket.waitForConnected(250):
        socket.write(b"show")
        socket.flush()
        socket.waitForBytesWritten(250)
        socket.disconnectFromServer()
        return True
    return False


def main() -> int:
    app = QApplication(sys.argv)
    app.setApplicationName("DeskNest")
    app.setApplicationDisplayName("桌匣")
    app.setOrganizationName("DeskNest")
    app.setQuitOnLastWindowClosed(False)
    app.setStyle("Fusion")

    elevated_instance = "--elevated-instance" in sys.argv
    server_name = SERVER_NAME + (".Elevated" if elevated_instance else "")
    if not elevated_instance and _notify_existing_instance(server_name):
        return 0

    QLocalServer.removeServer(server_name)
    server = QLocalServer()
    if not server.listen(server_name):
        logging.error("Unable to listen for single-instance channel: %s", server.errorString())
    app._desknest_server = server  # type: ignore[attr-defined]

    store = AppStore()
    _configure_logging(store)
    orphans = store.reconcile()
    vault = VaultService(store)
    try:
        vault.seed_new_default_categories()
    except OSError:
        logging.exception("Could not seed new default categories")
    vault.auto_classify_legacy_items()
    try:
        vault.reclassify_tools_as_software()
    except OSError:
        logging.exception("Could not reclassify tools as software")
    icon_provider = IconProvider(store, vault)
    icon = create_app_icon()
    window = DockWindow(store, vault, icon_provider, icon)
    controller = ApplicationController(app, store, vault, window, icon)
    app._desknest_controller = controller  # type: ignore[attr-defined]

    def accept_connection() -> None:
        while server.hasPendingConnections():
            connection = server.nextPendingConnection()
            if connection:
                connection.readyRead.connect(lambda c=connection: _handle_instance_message(c, controller))
                connection.disconnected.connect(connection.deleteLater)

    server.newConnection.connect(accept_connection)

    try:
        if (
            store.state.autostart
            and getattr(sys, "frozen", False)
            and is_process_elevated()
            and not os.environ.get("DESKNEST_DISABLE_AUTOSTART")
        ):
            set_autostart(True)
    except OSError:
        logging.exception("Could not refresh autostart command")

    window.show()
    controller._sync_show_action()
    if orphans:
        QTimer.singleShot(
            500,
            lambda: window.show_toast(f"发现 {len(orphans)} 个未登记仓库目录，数据已原样保留", error=True),
        )
    return app.exec()


def _handle_instance_message(connection: QLocalSocket, controller: ApplicationController) -> None:
    data = bytes(connection.readAll())
    if data == b"show":
        controller.show_window()
    connection.disconnectFromServer()


if __name__ == "__main__":
    raise SystemExit(main())
