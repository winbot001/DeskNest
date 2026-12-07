from __future__ import annotations

import json
import uuid
from pathlib import Path

import pywintypes
import win32file
import win32pipe

from .fileop import pipe_name_for_current_user


class PrivilegedHelperError(RuntimeError):
    pass


def move_to_vault(source: Path, destination: Path, data_dir: Path, timeout: float = 25.0) -> None:
    payload = json.dumps(
        {
            "id": uuid.uuid4().hex,
            "operation": "move_to_vault",
            "source": str(source),
            "destination": str(destination),
        },
        ensure_ascii=False,
    ).encode("utf-8")
    handle = None
    try:
        handle = win32file.CreateFile(
            pipe_name_for_current_user(),
            win32file.GENERIC_READ | win32file.GENERIC_WRITE,
            0,
            None,
            win32file.OPEN_EXISTING,
            0,
            None,
        )
        win32pipe.SetNamedPipeHandleState(handle, win32pipe.PIPE_READMODE_MESSAGE, None, None)
        win32file.WriteFile(handle, payload)
        _err, raw = win32file.ReadFile(handle, 65536)
        result = json.loads(bytes(raw).decode("utf-8"))
        if not result.get("ok"):
            raise PrivilegedHelperError(str(result.get("error") or "文件助手移动失败"))
    except PrivilegedHelperError:
        raise
    except (pywintypes.error, OSError, ValueError) as exc:
        raise PrivilegedHelperError(f"桌匣文件助手不可用：{exc}") from exc
    finally:
        if handle is not None:
            try:
                win32file.CloseHandle(handle)
            except Exception:
                pass
