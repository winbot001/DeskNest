from __future__ import annotations

import ctypes
import os
import subprocess
import sys
from ctypes import wintypes
from pathlib import Path

try:
    import winreg
except ImportError:  # pragma: no cover - Windows only application
    winreg = None


RUN_KEY = r"Software\Microsoft\Windows\CurrentVersion\Run"
AUTOSTART_VALUE = "DeskNest"


def desktop_icon_size(default: int = 48) -> int:
    """Return the current Explorer desktop icon size in logical pixels."""
    if winreg is None:
        return default
    candidates = (
        (winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\Shell\Bags\1\Desktop", "IconSize"),
        (winreg.HKEY_CURRENT_USER, r"Control Panel\Desktop\WindowMetrics", "Shell Icon Size"),
    )
    for root, path, value_name in candidates:
        try:
            with winreg.OpenKey(root, path) as key:
                raw, _ = winreg.QueryValueEx(key, value_name)
            size = int(raw)
        except (OSError, TypeError, ValueError):
            continue
        if 16 <= size <= 256:
            return max(32, min(128, size))
    return default


def desktop_dirs() -> list[Path]:
    paths: list[Path] = []
    try:
        if winreg is not None:
            with winreg.OpenKey(
                winreg.HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders",
            ) as key:
                paths.append(Path(winreg.QueryValueEx(key, "Desktop")[0]))
    except OSError:
        pass
    if not paths:
        paths.append(Path.home() / "Desktop")
    public = os.environ.get("PUBLIC")
    if public:
        paths.append(Path(public) / "Desktop")
    else:
        paths.append(Path(r"C:\Users\Public\Desktop"))
    result: list[Path] = []
    seen: set[str] = set()
    for path in paths:
        try:
            resolved = path.expanduser().resolve()
        except OSError:
            resolved = path.expanduser()
        key = os.path.normcase(str(resolved))
        if key not in seen:
            seen.add(key)
            result.append(resolved)
    return result


def is_under(path: Path, parent: Path) -> bool:
    try:
        path = path.resolve()
        parent = parent.resolve()
    except OSError:
        return False
    return path == parent or parent in path.parents


def get_autostart_command() -> str:
    if getattr(sys, "frozen", False):
        return f'"{Path(sys.executable).resolve()}"'
    run_py = Path(__file__).resolve().parents[2] / "run.py"
    pythonw = Path(sys.executable).with_name("pythonw.exe")
    executable = pythonw if pythonw.exists() else Path(sys.executable)
    return f'"{executable}" "{run_py}"'


def set_autostart(enabled: bool) -> None:
    if winreg is None:
        raise OSError("当前系统不支持注册表启动项")
    if enabled:
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, RUN_KEY) as key:
            winreg.SetValueEx(key, AUTOSTART_VALUE, 0, winreg.REG_SZ, get_autostart_command())
    else:
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY, 0, winreg.KEY_SET_VALUE) as key:
                winreg.DeleteValue(key, AUTOSTART_VALUE)
        except FileNotFoundError:
            pass


def autostart_enabled() -> bool:
    if winreg is None:
        return False
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY) as key:
            value = str(winreg.QueryValueEx(key, AUTOSTART_VALUE)[0])
            return bool(value)
    except OSError:
        return False


def show_in_explorer(path: Path) -> None:
    if path.is_dir():
        subprocess.Popen(["explorer.exe", str(path)])
    elif path.exists():
        subprocess.Popen(["explorer.exe", "/select,", str(path)])
    else:
        subprocess.Popen(["explorer.exe"])


def recycle_paths(paths: list[Path]) -> tuple[bool, str]:
    """Send paths to the Recycle Bin using the Windows shell."""
    if not paths:
        return True, ""
    if os.name != "nt":
        return False, "仅支持 Windows 回收站"

    class SHFILEOPSTRUCTW(ctypes.Structure):
        _fields_ = [
            ("hwnd", wintypes.HWND),
            ("wFunc", wintypes.UINT),
            ("pFrom", wintypes.LPCWSTR),
            ("pTo", wintypes.LPCWSTR),
            ("fFlags", wintypes.WORD),
            ("fAnyOperationsAborted", wintypes.BOOL),
            ("hNameMappings", wintypes.LPVOID),
            ("lpszProgressTitle", wintypes.LPCWSTR),
        ]

    FO_DELETE = 3
    FOF_SILENT = 0x0004
    FOF_NOCONFIRMATION = 0x0010
    FOF_ALLOWUNDO = 0x0040
    FOF_NOERRORUI = 0x0400
    source = "\0".join(str(path) for path in paths) + "\0\0"
    operation = SHFILEOPSTRUCTW()
    operation.hwnd = None
    operation.wFunc = FO_DELETE
    operation.pFrom = source
    operation.pTo = None
    operation.fFlags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI
    try:
        result = ctypes.windll.shell32.SHFileOperationW(ctypes.byref(operation))
    except Exception as exc:  # pragma: no cover - shell-specific
        return False, str(exc)
    if result != 0:
        return False, f"回收站操作失败（Shell code {result}）"
    if operation.fAnyOperationsAborted:
        return False, "回收站操作已取消"
    return True, ""


def apply_window_effects(hwnd: int) -> None:
    """Apply dark rounded DWM styling plus an acrylic fallback where supported."""
    if os.name != "nt" or not hwnd:
        return
    try:
        dwm = ctypes.windll.dwmapi
        enabled = ctypes.c_int(1)
        dwm.DwmSetWindowAttribute(hwnd, 20, ctypes.byref(enabled), ctypes.sizeof(enabled))
        corner = ctypes.c_int(2)
        dwm.DwmSetWindowAttribute(hwnd, 33, ctypes.byref(corner), ctypes.sizeof(corner))
        backdrop = ctypes.c_int(3)
        dwm.DwmSetWindowAttribute(hwnd, 38, ctypes.byref(backdrop), ctypes.sizeof(backdrop))
    except Exception:
        pass

    try:
        class ACCENTPOLICY(ctypes.Structure):
            _fields_ = [
                ("AccentState", ctypes.c_int),
                ("AccentFlags", ctypes.c_int),
                ("GradientColor", ctypes.c_uint),
                ("AnimationId", ctypes.c_int),
            ]

        class WINDOWCOMPOSITIONATTRIBDATA(ctypes.Structure):
            _fields_ = [
                ("Attribute", ctypes.c_int),
                ("Data", ctypes.c_void_p),
                ("SizeOfData", ctypes.c_size_t),
            ]

        accent = ACCENTPOLICY()
        accent.AccentState = 4  # ACCENT_ENABLE_ACRYLICBLURBEHIND
        accent.AccentFlags = 2
        accent.GradientColor = 0xD01A1B21  # AABBGGRR
        data = WINDOWCOMPOSITIONATTRIBDATA()
        data.Attribute = 19  # WCA_ACCENT_POLICY
        data.Data = ctypes.cast(ctypes.pointer(accent), ctypes.c_void_p)
        data.SizeOfData = ctypes.sizeof(accent)
        ctypes.windll.user32.SetWindowCompositionAttribute(hwnd, ctypes.byref(data))
    except Exception:
        pass


def is_process_elevated() -> bool:
    if os.name != "nt":
        return False
    try:
        token = wintypes.HANDLE()
        if not ctypes.windll.advapi32.OpenProcessToken(
            ctypes.windll.kernel32.GetCurrentProcess(), 0x0008, ctypes.byref(token)
        ):
            return False
        elevated = wintypes.DWORD()
        returned = wintypes.DWORD()
        ok = ctypes.windll.advapi32.GetTokenInformation(
            token, 20, ctypes.byref(elevated), ctypes.sizeof(elevated), ctypes.byref(returned)
        )
        ctypes.windll.kernel32.CloseHandle(token)
        return bool(ok and elevated.value)
    except Exception:
        return False


def request_elevated_restart() -> bool:
    if os.name != "nt":
        return False
    if getattr(sys, "frozen", False):
        executable = str(Path(sys.executable).resolve())
        parameters = "--elevated-instance"
        working_dir = str(Path(sys.executable).resolve().parent)
    else:
        run_py = Path(__file__).resolve().parents[2] / "run.py"
        pythonw = Path(sys.executable).with_name("pythonw.exe")
        executable = str(pythonw if pythonw.exists() else Path(sys.executable))
        parameters = f'"{run_py}" --elevated-instance'
        working_dir = str(run_py.parent)
    try:
        result = ctypes.windll.shell32.ShellExecuteW(
            None,
            "runas",
            executable,
            parameters,
            working_dir,
            1,
        )
        return int(result) > 32
    except Exception:
        return False
