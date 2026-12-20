//! Win32 shell helpers: single-instance hand-off, the per-user autostart
//! registry value, desktop folders, Explorer reveal, Recycle Bin deletion,
//! monitor work areas and window show/hide/move.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError, HANDLE,
    HWND, LPARAM, POINT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
    SHFileOperationW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetWindowLongPtrW, HWND_BROADCAST,
    HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, IsIconic, IsWindowVisible, PostMessageW,
    RegisterWindowMessageW, SW_HIDE, SW_RESTORE, SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_SYSMENU,
};
use windows::core::{PCWSTR, w};

// ---------------------------------------------------------------------------
// Single instance
// ---------------------------------------------------------------------------

/// Name of the per-session mutex held by the running DeskNest instance.
const INSTANCE_MUTEX_NAME: PCWSTR = w!("DeskNest.SingleInstance");
/// Hidden top-level window message posted (broadcast) to wake the running
/// instance and ask it to show its dock.
const SHOW_WINDOW_MESSAGE_NAME: PCWSTR = w!("DeskNest.ShowWindow");

static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);

fn show_message_id() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(SHOW_WINDOW_MESSAGE_NAME) })
}

/// Keeps the single-instance mutex alive for as long as the process runs.
pub struct SingleInstance {
    handle: isize,
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(HANDLE(self.handle as *mut core::ffi::c_void));
        }
    }
}

/// Takes the single-instance mutex. Returns `None` when another DeskNest
/// instance already holds it (call [`notify_existing_instance`] and exit).
pub fn acquire_single_instance() -> Option<SingleInstance> {
    let handle = unsafe { CreateMutexW(None, true, INSTANCE_MUTEX_NAME) }.ok()?;
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_running {
        unsafe {
            let _ = CloseHandle(handle);
        }
        return None;
    }
    Some(SingleInstance {
        handle: handle.0 as isize,
    })
}

/// Asks the already running instance to show and activate its dock.
pub fn notify_existing_instance() -> bool {
    let message = show_message_id();
    if message == 0 {
        return false;
    }
    unsafe { PostMessageW(Some(HWND_BROADCAST), message, WPARAM(0), LPARAM(0)).is_ok() }
}

/// True when another instance requested that the dock be shown.
pub fn take_show_request() -> bool {
    SHOW_REQUESTED.swap(false, Ordering::SeqCst)
}

/// Called from the window subclass for every incoming message; intercepts the
/// registered single-instance message.
pub(crate) fn handle_instance_message(msg: u32) -> bool {
    if msg != 0 && msg == show_message_id() {
        SHOW_REQUESTED.store(true, Ordering::SeqCst);
        return true;
    }
    false
}

// ---------------------------------------------------------------------------
// Registry helpers
// ---------------------------------------------------------------------------

fn reg_get_string(hkey: HKEY, subkey: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut size: u32 = 0;
    let status = unsafe {
        RegGetValueW(
            hkey,
            subkey,
            value,
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS || size < 2 {
        return None;
    }
    let mut buffer: Vec<u16> = vec![0; (size as usize).div_ceil(2)];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            hkey,
            subkey,
            value,
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let length = (size as usize / 2).min(buffer.len());
    let mut text = String::from_utf16_lossy(&buffer[..length]);
    while text.ends_with('\0') {
        text.pop();
    }
    Some(text)
}

// ---------------------------------------------------------------------------
// Autostart (HKCU\...\Run\DeskNest)
// ---------------------------------------------------------------------------

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const AUTOSTART_VALUE: PCWSTR = w!("DeskNest");

/// Command line stored in the autostart value: the quoted path of this
/// executable.
pub fn autostart_command() -> Option<String> {
    let mut buffer = [0u16; 1024];
    let length =
        unsafe { windows::Win32::System::LibraryLoader::GetModuleFileNameW(None, &mut buffer) }
            as usize;
    if length == 0 || length >= buffer.len() {
        return None;
    }
    let exe = String::from_utf16_lossy(&buffer[..length]);
    Some(format!("\"{exe}\""))
}

/// Enables or disables the per-user autostart entry.
pub fn set_autostart(enabled: bool, command: &str) -> Result<(), String> {
    unsafe {
        if enabled {
            let mut key = HKEY::default();
            let status = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut key,
                None,
            );
            if status != ERROR_SUCCESS {
                return Err(format!("无法更新开机启动设置（错误 {}）", status.0));
            }
            let mut data: Vec<u16> = OsStr::new(command).encode_wide().collect();
            data.push(0);
            let bytes = core::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            let status = RegSetValueExW(key, AUTOSTART_VALUE, None, REG_SZ, Some(bytes));
            let _ = RegCloseKey(key);
            if status != ERROR_SUCCESS {
                return Err(format!("无法更新开机启动设置（错误 {}）", status.0));
            }
            Ok(())
        } else {
            let mut key = HKEY::default();
            let status =
                RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, None, KEY_SET_VALUE, &mut key);
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            if status != ERROR_SUCCESS {
                return Err(format!("无法更新开机启动设置（错误 {}）", status.0));
            }
            let status = RegDeleteValueW(key, AUTOSTART_VALUE);
            let _ = RegCloseKey(key);
            if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
                return Err(format!("无法更新开机启动设置（错误 {}）", status.0));
            }
            Ok(())
        }
    }
}

/// Whether the per-user autostart value currently exists.
pub fn autostart_enabled() -> bool {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, None, KEY_READ, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let mut kind = windows::Win32::System::Registry::REG_VALUE_TYPE::default();
        let mut size: u32 = 0;
        let status = RegQueryValueExW(
            key,
            AUTOSTART_VALUE,
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        );
        let _ = RegCloseKey(key);
        status == ERROR_SUCCESS && size > 2
    }
}

// ---------------------------------------------------------------------------
// Desktop folders, Explorer, Recycle Bin
// ---------------------------------------------------------------------------

fn push_unique(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
    let key = dir.to_string_lossy().to_lowercase();
    if !dirs
        .iter()
        .any(|existing| existing.to_string_lossy().to_lowercase() == key)
    {
        dirs.push(dir);
    }
}

/// User desktop first, then the public desktop.
pub fn desktop_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let user = reg_get_string(
        HKEY_CURRENT_USER,
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Shell Folders"),
        w!("Desktop"),
    )
    .filter(|value| !value.trim().is_empty())
    .map(PathBuf::from)
    .or_else(|| std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Desktop")));
    if let Some(dir) = user {
        push_unique(&mut dirs, dir);
    }
    let public = std::env::var_os("PUBLIC")
        .map(|root| PathBuf::from(root).join("Desktop"))
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public\Desktop"));
    push_unique(&mut dirs, public);
    dirs
}

fn explorer_exe() -> PathBuf {
    std::env::var_os("WINDIR")
        .map(|windir| PathBuf::from(windir).join("explorer.exe"))
        .filter(|exe| exe.is_file())
        .unwrap_or_else(|| PathBuf::from("explorer.exe"))
}

/// Opens Explorer at `path`, selecting it when it exists, or just opens an
/// Explorer window when it does not.
pub fn show_in_explorer(path: &Path) {
    let mut command = std::process::Command::new(explorer_exe());
    if path.is_dir() {
        command.raw_arg(format!("\"{}\"", path.display()));
    } else if path.exists() {
        command.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    let _ = command.spawn();
}

/// Sends files or folders to the Recycle Bin without confirmation prompts.
pub fn recycle_paths(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut from: Vec<u16> = Vec::new();
    for path in paths {
        from.extend(path.as_os_str().encode_wide());
        from.push(0);
    }
    // The shell expects a double-NUL terminated list.
    from.push(0);
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI;
    let mut operation = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: flags.0 as u16,
        ..Default::default()
    };
    let result = unsafe { SHFileOperationW(&mut operation) };
    if result != 0 {
        return Err(format!("回收站操作失败（Shell code {result}）"));
    }
    if operation.fAnyOperationsAborted.as_bool() {
        return Err("回收站操作已取消".to_owned());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Cursor / monitor / window placement
// ---------------------------------------------------------------------------

/// Cursor position in physical screen pixels.
pub fn cursor_position() -> (i32, i32) {
    let mut point = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    (point.x, point.y)
}

/// True while any mouse button is held down.
pub fn mouse_buttons_down() -> bool {
    let down = |vk: i32| (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0;
    // VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2
    down(0x01) || down(0x02) || down(0x04) || down(0x05) || down(0x06)
}

/// Work area `(left, top, right, bottom)` in physical pixels of the monitor
/// nearest to the given screen point.
pub fn work_area_at(x: i32, y: i32) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        if monitor.0.is_null() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: core::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let rect = info.rcWork;
        Some((rect.left, rect.top, rect.right, rect.bottom))
    }
}

/// Whether the window is visible and not minimized.
pub fn is_window_shown(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }
}

/// Shows (restoring from minimized or hidden) and activates the window.
pub fn show_and_activate(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Hides the window (it keeps running in the tray).
pub fn hide_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// Moves/resizes the window in physical pixels, optionally changing its
/// topmost state at the same time (`Some(true)` pins it above other windows,
/// `Some(false)` releases it, `None` leaves the z-order alone). Never
/// activates the window.
pub fn set_window_rect(hwnd: HWND, x: i32, y: i32, width: i32, height: i32, topmost: Option<bool>) {
    let after = match topmost {
        Some(true) => Some(HWND_TOPMOST),
        Some(false) => Some(HWND_NOTOPMOST),
        None => None,
    };
    let mut flags = SWP_NOACTIVATE;
    if topmost.is_none() {
        flags |= SWP_NOZORDER;
    }
    unsafe {
        let _ = SetWindowPos(hwnd, after, x, y, width, height, flags);
    }
}

/// Raises the window to the top of the z-order without activating it.
pub fn raise_window(hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        );
    }
}

/// Switches the window to the Windows 11 transient (Acrylic) system backdrop
/// and asks DWM for the dark variant. Used by the frosted-glass theme; GPUI's
/// own `Blurred` appearance uses the older, much darker accent policy.
pub fn set_acrylic_backdrop(hwnd: HWND) {
    let dark: u32 = 1;
    let acrylic: u32 = 3; // DWMSBT_TRANSIENTWINDOW
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &acrylic as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

/// Whether Windows "Transparency effects" is enabled. DWM falls back to a flat
/// colour for Mica/Acrylic windows while this per-user switch is off.
pub fn transparency_effects_enabled() -> bool {
    let mut enabled: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut enabled as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    status == ERROR_SUCCESS && enabled != 0
}

/// Opens the Windows Colors settings page, where "Transparency effects" lives.
pub fn open_transparency_settings() {
    let _ = std::process::Command::new("cmd.exe")
        .args(["/C", "start", "", "ms-settings:colors"])
        .creation_flags(0x0800_0000)
        .spawn();
}

/// Keeps the dock (and its settings popup) exclusively in the notification
/// area: remove the taskbar / Alt+Tab button by switching the window to a
/// tool window. WS_SYSMENU is also cleared, otherwise Windows paints its own
/// classic close button (the red hover square) over our custom title bar.
/// The tray icon remains the only taskbar-side entry point.
pub fn hide_from_taskbar(hwnd: HWND) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = (style | WS_EX_TOOLWINDOW.0 as isize) & !(WS_EX_APPWINDOW.0 as isize);
        let base_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let next_base_style = base_style & !(WS_SYSMENU.0 as isize);
        if next != style || next_base_style != base_style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            SetWindowLongPtrW(hwnd, GWL_STYLE, next_base_style);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}
