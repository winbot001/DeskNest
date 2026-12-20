//! The only DeskNest crate allowed to call Win32 APIs directly.
//!
//! Everything here is injected into `desknest-ui` as plain function pointers
//! or closures, so the view crate stays free of Win32. All calls use the
//! documented Win32 registry / shell / window APIs (no WMI).

use desknest_core::clock::LocalTime;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, FLASHW_ALL, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx,
    GWLP_WNDPROC, GetClientRect, GetWindowLongPtrW, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsZoomed, MB_ICONASTERISK, MINMAXINFO, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
    WM_GETMINMAXINFO, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WNDPROC,
};
use windows::core::{PCWSTR, w};

mod drag;
mod icons;
mod shell;
mod tray;
mod vaultenv;

pub use drag::{clipboard_read_files, clipboard_write_files, drag_files_out};
pub use icons::{extract_icon_png, shortcut_info, write_placeholder_png};
pub use shell::{
    SingleInstance, acquire_single_instance, autostart_command, autostart_enabled, cursor_position,
    desktop_dirs, hide_from_taskbar, hide_window, is_window_shown, mouse_buttons_down,
    notify_existing_instance, open_transparency_settings, raise_window, recycle_paths,
    set_acrylic_backdrop, set_autostart, set_window_rect, show_and_activate, show_in_explorer,
    take_show_request, transparency_effects_enabled, work_area_at,
};
pub use tray::{install_tray, remove_tray, take_tray_commands, update_tray_state};
pub use vaultenv::Win32VaultEnv;

/// NUL-terminated UTF-16 encoding of `text`.
pub(crate) fn wide_str(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Current local wall-clock time via `GetLocalTime` (no time-zone SQL or WMI).
pub fn local_now() -> LocalTime {
    let t = unsafe { GetLocalTime() };
    LocalTime {
        year: t.wYear,
        month: t.wMonth as u8,
        day: t.wDay as u8,
        // SYSTEMTIME counts Sunday as 0; `LocalTime` uses ISO weekday numbers.
        weekday: match t.wDayOfWeek {
            0 => 7,
            day => day as u8,
        },
        hour: t.wHour as u8,
        minute: t.wMinute as u8,
        second: t.wSecond as u8,
    }
}

/// Extracts the native window handle from a GPUI window.
pub fn hwnd_of(handle: &impl HasWindowHandle) -> Option<HWND> {
    let handle = handle.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(HWND(win32.hwnd.get() as *mut core::ffi::c_void)),
        _ => None,
    }
}

/// Plays the alarm chime and flashes the DeskNest window in the taskbar.
pub fn notify_alarm(hwnd: Option<HWND>) {
    let _ = unsafe { MessageBeep(MB_ICONASTERISK) };
    if let Some(hwnd) = hwnd {
        let info = FLASHWINFO {
            cbSize: core::mem::size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
            uCount: 5,
            dwTimeout: 0,
        };
        let _ = unsafe { FlashWindowEx(&info) };
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Opens a file, folder, shortcut or URL with its shell association.
pub fn open_path(path: &Path) -> bool {
    let file = wide(path.as_os_str());
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

/// Reads the Explorer desktop icon size (in pixels), falling back to
/// `default` when neither registry value is present or valid.
pub fn desktop_icon_size(default: i32) -> i32 {
    let bags = reg_dword(
        w!("Software\\Microsoft\\Windows\\Shell\\Bags\\1\\Desktop"),
        w!("IconSize"),
    );
    let metrics = reg_dword(
        w!("Control Panel\\Desktop\\WindowMetrics"),
        w!("Shell Icon Size"),
    );
    bags.or(metrics)
        .filter(|size| (16..=256).contains(size))
        .map(|size| size.clamp(32, 128))
        .unwrap_or(default)
}

fn reg_dword(subkey: PCWSTR, value: PCWSTR) -> Option<i32> {
    let mut data: u32 = 0;
    let mut size = core::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS && size >= core::mem::size_of::<u32>() as u32).then_some(data as i32)
}

/// Keeps the window above (or back below) other windows without moving,
/// resizing or re-activating it.
pub fn set_topmost(hwnd: HWND, topmost: bool) {
    let after = if topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Effective DPI of a window (96 = 100 %).
pub fn window_dpi(hwnd: HWND) -> u32 {
    unsafe { GetDpiForWindow(hwnd) }.max(96)
}

/// Converts a logical coordinate to physical pixels at `dpi` (96 = 100 %).
fn logical_to_physical(logical: f32, dpi: u32) -> i32 {
    (logical * dpi as f32 / 96.0).round() as i32
}

/// Moves the window so that the top-left corner of its *client area* lands on
/// the given logical screen position, in the DPI context of the monitor the
/// window is on.
///
/// GPUI's own placement centres the frame offset on the top edge; for a
/// frameless window the top inset is zero, so it opens a few pixels higher
/// than requested and a saved position would drift upward on every launch.
/// Moving the client area explicitly makes save → restore exact. Does nothing
/// when the client area is already where it should be.
pub fn place_client_origin(hwnd: HWND, logical_x: f32, logical_y: f32) {
    let dpi = window_dpi(hwnd);
    let target_x = logical_to_physical(logical_x, dpi);
    let target_y = logical_to_physical(logical_y, dpi);
    unsafe {
        let mut window = RECT::default();
        let mut client = RECT::default();
        if GetWindowRect(hwnd, &mut window).is_err() || GetClientRect(hwnd, &mut client).is_err() {
            return;
        }
        let mut origin = POINT::default();
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return;
        }
        if origin.x == target_x && origin.y == target_y {
            return;
        }
        // Inset of the client area inside the window rectangle (frame sizes),
        // measured rather than assumed: it differs between frameless and
        // regular windows and scales with the DPI.
        let inset_x = origin.x - window.left;
        let inset_y = origin.y - window.top;
        let _ = SetWindowPos(
            hwnd,
            None,
            target_x - inset_x,
            target_y - inset_y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Physical window rectangle `(left, top, right, bottom)` in screen pixels.
pub fn window_rect(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some((rect.left, rect.top, rect.right, rect.bottom))
}

/// Width of the grab band along the window edges, scaled for the window DPI.
fn resize_band(hwnd: HWND) -> i32 {
    let dpi = window_dpi(hwnd) as i64;
    (((6 * dpi) + 48) / 96) as i32
}

/// Decides whether a point on the window frame should start a side / bottom
/// (or bottom-corner) resize. GPUI only handles the top edge.
///
/// The band is measured from the *client* area, not from the window
/// rectangle: a frameless GPUI window still has an invisible resize border
/// outside the client area (about 7 px at 100 % scaling, 11 px at 150 %), so
/// a band measured from the window edge would lie entirely in that border
/// and no point inside the client area could ever reach it.
fn frameless_edge_hit(hwnd: HWND, lparam: LPARAM) -> Option<u32> {
    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client).ok()?;
        let mut origin = POINT::default();
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
        let client_right = origin.x + (client.right - client.left);
        let client_bottom = origin.y + (client.bottom - client.top);
        let x = (lparam.0 & 0xFFFF) as i16 as i32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
        let band = resize_band(hwnd);
        let left = x - origin.x < band;
        let right = client_right - x <= band;
        let top = y - origin.y < band;
        let bottom = client_bottom - y <= band;
        match (left, right, top, bottom) {
            (true, _, _, true) => Some(HTBOTTOMLEFT),
            (_, true, _, true) => Some(HTBOTTOMRIGHT),
            (true, _, true, _) => Some(HTTOPLEFT),
            (_, true, true, _) => Some(HTTOPRIGHT),
            (true, _, _, _) => Some(HTLEFT),
            (_, true, _, _) => Some(HTRIGHT),
            (_, _, _, true) => Some(HTBOTTOM),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct SubclassState {
    previous: isize,
    /// Logical client height (px) the window height is pinned to while set,
    /// so the folded dock stays at its title bar height. `None` leaves GPUI's
    /// own limits in place.
    fold_height: Option<f32>,
}

/// Total window height (physical px) that gives a client area of
/// `logical_height` px at the window's current DPI, including the frame.
fn pinned_window_height(hwnd: HWND, logical_height: f32) -> i32 {
    unsafe {
        let dpi = window_dpi(hwnd) as f32;
        let mut window = RECT::default();
        let mut client = RECT::default();
        let _ = GetWindowRect(hwnd, &mut window);
        let _ = GetClientRect(hwnd, &mut client);
        let frame = (window.bottom - window.top - (client.bottom - client.top)).max(0);
        ((logical_height * dpi / 96.0).round() as i32)
            .saturating_add(frame)
            .max(1)
    }
}

fn subclasses() -> &'static Mutex<HashMap<isize, SubclassState>> {
    static SUBCLASSES: OnceLock<Mutex<HashMap<isize, SubclassState>>> = OnceLock::new();
    SUBCLASSES.get_or_init(|| Mutex::new(HashMap::new()))
}

unsafe extern "system" fn desknest_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let key = hwnd.0 as isize;
    let state = subclasses()
        .lock()
        .ok()
        .and_then(|map| map.get(&key).copied());
    let Some(state) = state else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    if msg == tray::TRAY_CALLBACK_MESSAGE {
        tray::handle_tray_message(hwnd, lparam);
        return LRESULT(0);
    }
    if shell::handle_instance_message(msg) {
        return LRESULT(0);
    }
    if msg == WM_NCLBUTTONDBLCLK && wparam.0 as u32 == HTCAPTION {
        // A dock does not maximize on a double-clicked title bar. Answered
        // before GPUI's own procedure sees it: that one toggles maximize
        // itself instead of leaving it to `DefWindowProcW`.
        return LRESULT(0);
    }
    // SAFETY: the value was stored from `GetWindowLongPtrW(GWLP_WNDPROC)` /
    // `SetWindowLongPtrW(GWLP_WNDPROC)` for this window class.
    let previous_proc: WNDPROC = unsafe { core::mem::transmute::<isize, WNDPROC>(state.previous) };
    let result = unsafe { CallWindowProcW(previous_proc, hwnd, msg, wparam, lparam) };
    if msg == WM_NCHITTEST
        && (result.0 == HTCLIENT as isize
            || result.0 == HTCAPTION as isize
            || result.0 == HTTOP as isize)
    {
        // GPUI reports the title bar drag area as HTCAPTION; the side and
        // bottom edges inside it still resize, exactly like the rest of the
        // frameless frame.
        if let Some(hit) = frameless_edge_hit(hwnd, lparam) {
            return LRESULT(hit as isize);
        }
    }
    if msg == WM_GETMINMAXINFO
        && let (Some(height), true) = (state.fold_height, lparam.0 != 0)
    {
        let target = pinned_window_height(hwnd, height);
        // SAFETY: WM_GETMINMAXINFO carries a pointer to MINMAXINFO.
        let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        info.ptMinTrackSize.y = target;
        info.ptMaxTrackSize.y = target;
    }
    if msg == WM_NCDESTROY
        && let Ok(mut map) = subclasses().lock()
    {
        map.remove(&key);
    }
    result
}

/// Subclasses a frameless GPUI window so its left, right and bottom edges
/// (and the bottom corners) resize it, its title bar drag area does not
/// maximize on a double-click, and its height can be pinned while the dock is
/// folded. GPUI's own hit test only covers the top edge. Safe to call once per
/// window; repeated calls are ignored.
pub fn install_frameless_resize(hwnd: HWND) {
    let key = hwnd.0 as isize;
    let Ok(map) = subclasses().lock() else {
        return;
    };
    if map.contains_key(&key) {
        return;
    }
    let current = unsafe { GetWindowLongPtrW(hwnd, GWLP_WNDPROC) };
    if current == 0 {
        return;
    }
    drop(map);
    let previous = unsafe {
        SetWindowLongPtrW(
            hwnd,
            GWLP_WNDPROC,
            desknest_subclass_proc as *const () as usize as isize,
        )
    };
    if previous == 0 {
        return;
    }
    if let Ok(mut map) = subclasses().lock() {
        map.insert(
            key,
            SubclassState {
                previous,
                fold_height: None,
            },
        );
    }
}

/// Pins the window height to `Some(logical_client_height)` (the dock is
/// folded: the height cannot be dragged below or above it) or releases the
/// pin with `None`, restoring GPUI's own minimum from
/// `WindowOptions::window_min_size`. No-op when the window is not subclassed.
pub fn set_fold_height(hwnd: HWND, logical_client_height: Option<f32>) {
    if let Ok(mut map) = subclasses().lock()
        && let Some(state) = map.get_mut(&(hwnd.0 as isize))
    {
        state.fold_height = logical_client_height.map(|h| h.max(1.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_icon_size_is_clamped_to_supported_range() {
        let size = desktop_icon_size(48);
        assert!((32..=128).contains(&size), "{size}");
    }

    #[test]
    fn logical_coordinates_scale_with_the_window_dpi() {
        assert_eq!(logical_to_physical(676.0, 96), 676);
        assert_eq!(logical_to_physical(676.0, 144), 1014);
        assert_eq!(logical_to_physical(4.0, 144), 6);
        assert_eq!(logical_to_physical(1390.0, 144), 2085);
        assert_eq!(logical_to_physical(7.0, 120), 9);
    }

    #[test]
    fn local_now_is_a_plausible_date() {
        let now = local_now();
        assert!((2024..=2100).contains(&now.year));
        assert!((1..=12).contains(&now.month));
        assert!((1..=31).contains(&now.day));
        assert!((1..=7).contains(&now.weekday));
        assert!(now.hour < 24 && now.minute < 60 && now.second < 60);
    }
}
