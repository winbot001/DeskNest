from __future__ import annotations

import json
import logging
import os
import shutil
import sys
import time
from pathlib import Path

import pywintypes
import win32file
import win32pipe
import win32process
import win32security

PIPE_PREFIX = r"\\.\pipe\DeskNestFileOp_"
SERVER_BUFFER = 65536


def _is_under(path: Path, root: Path) -> bool:
    try:
        path = path.resolve()
        root = root.resolve()
    except OSError:
        return False
    return path == root or root in path.parents


def _write_result(result_path: Path, payload: dict) -> None:
    result_path.parent.mkdir(parents=True, exist_ok=True)
    temp = result_path.with_suffix(result_path.suffix + ".tmp")
    temp.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")
    os.replace(temp, result_path)


def run_file_operation(data_dir: str, allowed_roots: list[str]) -> int:
    data_root = Path(data_dir).resolve()
    request_path = data_root / "fileop" / "request.json"
    result_path = data_root / "fileop" / "result.json"
    log_dir = data_root / "logs"
    log_dir.mkdir(parents=True, exist_ok=True)
    logging.basicConfig(
        filename=str(log_dir / "fileop.log"),
        level=logging.INFO,
        format="%(asctime)s %(levelname)s %(message)s",
        encoding="utf-8",
    )

    request_id = ""
    try:
        request = json.loads(request_path.read_text(encoding="utf-8"))
        request_id = str(request.get("id") or "")
        operation = str(request.get("operation") or "")
        source = Path(str(request.get("source") or "")).resolve(strict=True)
        destination = Path(str(request.get("destination") or "")).resolve(strict=False)
        vault_root = (data_root / "vault").resolve()
        roots = [Path(root).resolve() for root in allowed_roots]

        if operation != "move_to_vault":
            raise PermissionError("不支持的助手操作")
        if not any(_is_under(source, root) for root in roots):
            raise PermissionError("源路径不在允许的用户目录中")
        if not _is_under(destination, vault_root):
            raise PermissionError("目标路径不在桌匣仓库中")
        if source == vault_root or vault_root in source.parents:
            raise PermissionError("不能移动桌匣仓库自身")
        if destination.exists():
            raise FileExistsError(f"目标已存在：{destination}")

        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(source), str(destination))
        if source.exists() or not destination.exists():
            raise OSError("文件移动未完成")
        _write_result(result_path, {"id": request_id, "ok": True, "error": ""})
        logging.info("Moved %s -> %s", source, destination)
        return 0
    except Exception as exc:
        _write_result(result_path, {"id": request_id, "ok": False, "error": str(exc)})
        logging.exception("File operation failed")
        return 1


def main(argv: list[str] | None = None) -> int:
    args = list(argv if argv is not None else sys.argv)
    if "--file-op" not in args:
        raise SystemExit(2)
    index = args.index("--file-op")
    remaining = args[index + 1 :]
    if not remaining:
        raise SystemExit(2)
    return run_file_operation(remaining[0], remaining[1:])

def current_sid() -> str:
    token = win32security.OpenProcessToken(win32process.GetCurrentProcess(), win32security.TOKEN_QUERY)
    try:
        sid, _attributes = win32security.GetTokenInformation(token, win32security.TokenUser)
        return str(win32security.ConvertSidToStringSid(sid))
    finally:
        win32file.CloseHandle(token)


def pipe_name_for_current_user() -> str:
    return PIPE_PREFIX + current_sid()


def process_request(request: dict, data_root: Path, allowed_roots: list[Path]) -> dict:
    operation = str(request.get("operation") or "")
    source = Path(str(request.get("source") or "")).resolve(strict=True)
    destination = Path(str(request.get("destination") or "")).resolve(strict=False)
    vault_root = (data_root / "vault").resolve()

    if operation != "move_to_vault":
        raise PermissionError("不支持的助手操作")
    if not any(_is_under(source, root) for root in allowed_roots):
        raise PermissionError("源路径不在允许的用户目录中")
    if not _is_under(destination, vault_root):
        raise PermissionError("目标路径不在桌匣仓库中")
    if source == vault_root or vault_root in source.parents:
        raise PermissionError("不能移动桌匣仓库自身")
    if destination.exists():
        raise FileExistsError(f"目标已存在：{destination}")

    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.move(str(source), str(destination))
    if source.exists() or not destination.exists():
        raise OSError("文件移动未完成")
    return {"ok": True, "error": ""}

def _pipe_security(username_sid: str):
    sddl = f"D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{username_sid})"
    descriptor = win32security.ConvertStringSecurityDescriptorToSecurityDescriptor(
        sddl, win32security.SDDL_REVISION_1
    )
    attributes = win32security.SECURITY_ATTRIBUTES()
    attributes.SECURITY_DESCRIPTOR = descriptor
    return attributes


def _handle_pipe_client(pipe, data_root: Path, allowed_roots: list[Path]) -> None:
    try:
        _err, raw = win32file.ReadFile(pipe, SERVER_BUFFER)
        request = json.loads(bytes(raw).decode("utf-8"))
        request_id = str(request.get("id") or "")
        try:
            result = process_request(request, data_root, allowed_roots)
            payload = {"id": request_id, **result}
        except Exception as exc:
            payload = {"id": request_id, "ok": False, "error": str(exc)}
        win32file.WriteFile(pipe, json.dumps(payload, ensure_ascii=False).encode("utf-8"))
    except Exception:
        logging.exception("Named-pipe request failed")
    finally:
        try:
            win32pipe.DisconnectNamedPipe(pipe)
        except Exception:
            pass
        win32file.CloseHandle(pipe)

def run_fileop_service(data_dir: str, allowed_roots: list[str], username_sid: str) -> int:
    data_root = Path(data_dir).resolve()
    roots = [Path(root).resolve() for root in allowed_roots]
    (data_root / "logs").mkdir(parents=True, exist_ok=True)
    logging.basicConfig(
        filename=str(data_root / "logs" / "fileop.log"),
        level=logging.INFO,
        format="%(asctime)s %(levelname)s %(message)s",
        encoding="utf-8",
    )
    pipe_path = PIPE_PREFIX + username_sid
    security = _pipe_security(username_sid)
    logging.info("File helper service listening on %s", pipe_path)

    while True:
        pipe = None
        try:
            pipe = win32pipe.CreateNamedPipe(
                pipe_path,
                win32pipe.PIPE_ACCESS_DUPLEX,
                win32pipe.PIPE_TYPE_MESSAGE | win32pipe.PIPE_READMODE_MESSAGE | win32pipe.PIPE_WAIT,
                1,
                SERVER_BUFFER,
                SERVER_BUFFER,
                0,
                security,
            )
            try:
                win32pipe.ConnectNamedPipe(pipe, None)
            except pywintypes.error as exc:
                if getattr(exc, "winerror", None) != 535:
                    raise
            _handle_pipe_client(pipe, data_root, roots)
        except Exception:
            logging.exception("File helper service loop failed")
            if pipe is not None:
                try:
                    win32file.CloseHandle(pipe)
                except Exception:
                    pass
            time.sleep(0.5)


def main(argv: list[str] | None = None) -> int:
    args = list(argv if argv is not None else sys.argv)
    if "--file-op" in args:
        index = args.index("--file-op")
        remaining = args[index + 1 :]
        if not remaining:
            return 2
        return run_file_operation(remaining[0], remaining[1:])
    if "--fileop-service" in args:
        index = args.index("--fileop-service")
        remaining = args[index + 1 :]
        if len(remaining) < 3:
            return 2
        return run_fileop_service(remaining[0], remaining[1:-1], remaining[-1])
    return 2
