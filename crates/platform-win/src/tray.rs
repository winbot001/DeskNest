//! System tray icon and native popup menu (`Shell_NotifyIconW`).
//!
//! The icon lives on the dock's own (subclassed) window; `desknest_subclass_proc`
//! forwards the callback message here. Clicking the icon queues
//! [`TrayCommand::ToggleWindow`]; right-clicking runs the native menu and the
//! chosen entry is queued for the view's tick.

use crate::wide_str;
use desknest_core::commands::{TrayCommand, TrayState};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION, NIN_SELECT,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, GetSystemMetrics,
    IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LoadIconW, LoadImageW, MF_CHECKED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, PostMessageW, SM_CXSMICON, SM_CYSMICON,
    SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_APP,
    WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
};
use windows::core::PCWSTR;

/// Callback message the shell sends for the tray icon (version 4 layout:
/// `lparam` low word = event, `wparam` low/high words = screen x/y).
pub(crate) const TRAY_CALLBACK_MESSAGE: u32 = WM_APP + 1;
const TRAY_ICON_ID: u32 = 1;
const TRAY_ICON_RESOURCE_ID: usize = 1;
const TRAY_TOOLTIP: &str = "桌匣 DeskNest";
/// `NIN_KEYSELECT`, missing from the windows crate's constant table.
const NIN_KEYSELECT_RAW: u32 = 1025;

const ID_TOGGLE: usize = 1;
const ID_TOPMOST: usize = 2;
const ID_AUTOSTART: usize = 3;
const ID_AUTO_HIDE: usize = 4;
const ID_OPEN_DATA: usize = 5;
const ID_QUIT: usize = 6;
/// Favorites-limit entries use `ID_LIMIT_BASE + limit` as command id.
const ID_LIMIT_BASE: usize = 100;
const FAVORITES_LIMITS: [i64; 4] = [6, 12, 18, 24];

fn command_queue() -> &'static Mutex<VecDeque<TrayCommand>> {
    static QUEUE: OnceLock<Mutex<VecDeque<TrayCommand>>> = OnceLock::new();
    QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn shared_state() -> &'static Mutex<TrayState> {
    static STATE: OnceLock<Mutex<TrayState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(TrayState::default()))
}

static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_HICON: AtomicIsize = AtomicIsize::new(0);

/// Queues a command for the view's next tick.
pub(crate) fn push_command(command: TrayCommand) {
    if let Ok(mut queue) = command_queue().lock() {
        queue.push_back(command);
    }
}

/// Drains the commands queued by tray clicks, the tray menu and the
/// single-instance hand-off. Called from the view's tick.
pub fn take_tray_commands() -> Vec<TrayCommand> {
    match command_queue().lock() {
        Ok(mut queue) => queue.drain(..).collect(),
        Err(_) => Vec::new(),
    }
}

/// Mirrors the state the tray menu displays (called by the view when any of
/// these values change).
pub fn update_tray_state(state: TrayState) {
    if let Ok(mut current) = shared_state().lock() {
        *current = state;
    }
}

/// Adds the notification-area icon for the dock window. Safe to call again:
/// an existing icon is replaced.
pub fn install_tray(hwnd: HWND) {
    unsafe {
        let cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let cy = GetSystemMetrics(SM_CYSMICON).max(16);
        let hmodule = GetModuleHandleW(None).unwrap_or_default();
        let instance = HINSTANCE(hmodule.0);
        // The application icon is embedded as resource id 1 (build.rs); fall
        // back to the stock application icon when it is unavailable.
        let loaded = LoadImageW(
            Some(instance),
            PCWSTR(TRAY_ICON_RESOURCE_ID as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        )
        .map(|handle| windows::Win32::UI::WindowsAndMessaging::HICON(handle.0))
        .unwrap_or_default();
        let hicon = if loaded.0.is_null() {
            LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
        } else {
            loaded
        };
        if hicon.0.is_null() {
            return;
        }

        let mut data = NOTIFYICONDATAW {
            cbSize: core::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: TRAY_CALLBACK_MESSAGE,
            hIcon: hicon,
            ..Default::default()
        };
        for (slot, unit) in data.szTip.iter_mut().zip(TRAY_TOOLTIP.encode_utf16()) {
            *slot = unit;
        }
        let previous = TRAY_HWND.swap(hwnd.0 as isize, Ordering::SeqCst);
        if previous != 0 && previous != hwnd.0 as isize {
            let old_icon = TRAY_HICON.load(Ordering::SeqCst);
            if old_icon != 0 {
                let old = NOTIFYICONDATAW {
                    cbSize: core::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: HWND(previous as *mut core::ffi::c_void),
                    uID: TRAY_ICON_ID,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &old);
                let _ = DestroyIcon(windows::Win32::UI::WindowsAndMessaging::HICON(
                    old_icon as *mut core::ffi::c_void,
                ));
            }
        }
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            let _ = DestroyIcon(hicon);
            TRAY_HWND.store(previous, Ordering::SeqCst);
            return;
        }
        // Version 4 notifications: the event is in the low word of lParam and
        // the cursor position in wParam.
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        TRAY_HICON.store(hicon.0 as isize, Ordering::SeqCst);
    }
}

/// Removes the notification-area icon and releases its handle.
pub fn remove_tray() {
    let raw = TRAY_HWND.swap(0, Ordering::SeqCst);
    if raw != 0 {
        let data = NOTIFYICONDATAW {
            cbSize: core::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(raw as *mut core::ffi::c_void),
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        }
    }
    let icon = TRAY_HICON.swap(0, Ordering::SeqCst);
    if icon != 0 {
        unsafe {
            let _ = DestroyIcon(windows::Win32::UI::WindowsAndMessaging::HICON(
                icon as *mut core::ffi::c_void,
            ));
        }
    }
}

/// Handles the tray callback message received by the subclassed dock window.
/// Returns `true` when the message was consumed.
pub(crate) fn handle_tray_message(hwnd: HWND, lparam: LPARAM) -> bool {
    let event = (lparam.0 as usize & 0xFFFF) as u32;
    match event {
        NIN_SELECT | NIN_KEYSELECT_RAW | WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
            push_command(TrayCommand::ToggleWindow);
        }
        WM_CONTEXTMENU | WM_RBUTTONUP => show_tray_menu(hwnd),
        _ => {}
    }
    true
}

fn show_tray_menu(hwnd: HWND) {
    let state = shared_state().lock().map(|s| *s).unwrap_or_default();
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let toggle_text = wide_str(if state.visible {
            "隐藏桌匣"
        } else {
            "显示桌匣"
        });
        let _ = AppendMenuW(menu, MF_STRING, ID_TOGGLE, PCWSTR(toggle_text.as_ptr()));
        let _ = AppendMenuW(
            menu,
            MF_STRING
                | if state.topmost {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                },
            ID_TOPMOST,
            PCWSTR(wide_str("始终置顶").as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING
                | if state.autostart {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                },
            ID_AUTOSTART,
            PCWSTR(wide_str("开机启动").as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING
                | if state.auto_hide {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                },
            ID_AUTO_HIDE,
            PCWSTR(wide_str("靠近边缘自动隐藏").as_ptr()),
        );
        if let Ok(sub) = CreatePopupMenu() {
            for limit in FAVORITES_LIMITS {
                let text = wide_str(&format!("前 {limit} 个"));
                let checked = if state.favorites_limit == limit {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                let _ = AppendMenuW(
                    sub,
                    MF_STRING | checked,
                    ID_LIMIT_BASE + limit as usize,
                    PCWSTR(text.as_ptr()),
                );
            }
            let _ = AppendMenuW(
                menu,
                MF_POPUP,
                sub.0 as usize,
                PCWSTR(wide_str("常用显示数量").as_ptr()),
            );
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            ID_OPEN_DATA,
            PCWSTR(wide_str("打开数据目录").as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            ID_QUIT,
            PCWSTR(wide_str("退出桌匣").as_ptr()),
        );

        // Standard tray-menu dance: bring the owner to the foreground, run the
        // menu, then post a null message so it dismisses when clicking away.
        let _ = SetForegroundWindow(hwnd);
        let mut cursor = windows::Win32::Foundation::POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let flags = TPM_RETURNCMD.0 | TPM_RIGHTBUTTON.0 | TPM_NONOTIFY.0;
        let chosen = TrackPopupMenuEx(menu, flags, cursor.x, cursor.y, hwnd, None);
        let _ = PostMessageW(
            Some(hwnd),
            WM_NULL,
            windows::Win32::Foundation::WPARAM(0),
            LPARAM(0),
        );
        let _ = DestroyMenu(menu);

        let id = chosen.0 as usize;
        match id {
            ID_TOGGLE => push_command(TrayCommand::ToggleWindow),
            ID_TOPMOST => push_command(TrayCommand::ToggleTopmost),
            ID_AUTOSTART => push_command(TrayCommand::ToggleAutostart),
            ID_AUTO_HIDE => push_command(TrayCommand::ToggleAutoHide),
            ID_OPEN_DATA => push_command(TrayCommand::OpenDataDir),
            ID_QUIT => push_command(TrayCommand::Quit),
            _ if id >= ID_LIMIT_BASE => {
                let limit = (id - ID_LIMIT_BASE) as i64;
                if FAVORITES_LIMITS.contains(&limit) {
                    push_command(TrayCommand::SetFavoritesLimit(limit));
                }
            }
            _ => {}
        }
    }
}
