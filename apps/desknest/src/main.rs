//! DeskNest (GPUI Kit) entry point.
//!
//! Composition root: the data model lives in `desknest-core`, every Win32
//! call in `desknest-platform-win`, and the view in `desknest-ui`. This file
//! only loads the store, restores the saved window geometry and wires the
//! platform services into the GPUI view.

// GUI subsystem in every profile: launching the dock must never pop up a
// console window. Diagnostics still reach a redirected stderr handle.
#![windows_subsystem = "windows"]

use desknest_core::models::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WindowState};
use desknest_core::store::{Store, default_data_dir};
use desknest_platform_win as platform;
use desknest_ui::{DeskNestView, Services};
use gpui_kit::*;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const WINDOW_TITLE: &str = "桌匣 DeskNest (GPUI)";
const APP_ID: &str = "desknest";

fn main() {
    // One dock per session. A second launch wakes the existing window and
    // exits before touching the store; the mutex lives until process exit.
    let Some(instance) = platform::acquire_single_instance() else {
        platform::notify_existing_instance();
        return;
    };
    std::mem::forget(instance);

    let data_dir = default_data_dir();
    eprintln!("DeskNest data dir: {}", data_dir.display());
    let mut store = match Store::open(&data_dir) {
        Ok(store) => store,
        Err(err) => {
            eprintln!(
                "DeskNest: cannot open data dir {}: {err}",
                data_dir.display()
            );
            return;
        }
    };
    let saved = store.runtime_window();
    store.state.window = saved.clone();
    if store.state.autostart
        && let Some(command) = platform::autostart_command()
        && let Err(err) = platform::set_autostart(true, &command)
    {
        eprintln!("DeskNest: cannot refresh autostart command: {err}");
    }
    eprintln!(
        "DeskNest: {} categories, {} items, window {:?}x{:?} at ({:?}, {:?})",
        store.state.categories.len(),
        store.state.items.len(),
        saved.width,
        saved.height,
        saved.x,
        saved.y
    );
    let icon_base = assets_dir();

    gpui_kit::application()
        // Full icon catalog: the dock title bar and Pomodoro panel use icons
        // outside the default component subset.
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let bounds = resolve_bounds(&saved, cx);
            let origin = (bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
            let topmost = saved.topmost;
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(WINDOW_TITLE.into()),
                        // Frameless: the view paints its own title bar.
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    window_min_size: Some(size(
                        px(WINDOW_MIN_WIDTH as f32),
                        px(WINDOW_MIN_HEIGHT as f32),
                    )),
                    app_id: Some(APP_ID.into()),
                    // Non-opaque GPUI surface so the clear pass keeps alpha and
                    // DWM can draw a backdrop. `set_acrylic_backdrop` below
                    // switches the backdrop to the dark Acrylic variant; the
                    // view paints only translucent tint layers on top.
                    window_background: WindowBackgroundAppearance::MicaBackdrop,
                    is_resizable: true,
                    is_minimizable: true,
                    is_movable: true,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let hwnd = platform::hwnd_of(window);
                    if let Some(hwnd) = hwnd {
                        platform::install_frameless_resize(hwnd);
                        platform::install_tray(hwnd);
                        platform::hide_from_taskbar(hwnd);
                        platform::set_acrylic_backdrop(hwnd);
                        // GPUI's placement leaves a frameless window a few
                        // pixels higher than requested; put the client area
                        // exactly on the fitted origin so save → restore is
                        // stable across launches.
                        platform::place_client_origin(hwnd, origin.0, origin.1);
                        if topmost {
                            platform::set_topmost(hwnd, true);
                        }
                    }
                    let desktop_icon_size = platform::desktop_icon_size(48);
                    let autostart_cmd = platform::autostart_command();
                    // WM_CLOSE (taskbar close, Alt+F4) must not tear the dock
                    // down immediately: queue a request so the view can show
                    // the "minimize to tray / quit" choice.
                    let close_requested = Rc::new(Cell::new(false));
                    let close_flag = close_requested.clone();
                    window.on_window_should_close(cx, move |_window, _cx| {
                        close_flag.set(true);
                        false
                    });
                    cx.new(|cx| {
                        DeskNestView::new(
                            store,
                            Services {
                                clock: platform::local_now,
                                on_alarm: Box::new(move || platform::notify_alarm(hwnd)),
                                open_path: platform::open_path,
                                clipboard_write_files: platform::clipboard_write_files,
                                clipboard_read_files: platform::clipboard_read_files,
                                desktop_icon_size,
                                set_topmost: Box::new(move |value| {
                                    if let Some(hwnd) = hwnd {
                                        platform::set_topmost(hwnd, value);
                                    }
                                }),
                                set_fold_height: Box::new(move |height| {
                                    if let Some(hwnd) = hwnd {
                                        platform::set_fold_height(hwnd, height);
                                    }
                                }),
                                icon_base,
                                vault_env: Box::new(platform::Win32VaultEnv),
                                ensure_icon: Box::new(|source: &Path, dest: &Path| {
                                    platform::extract_icon_png(source, dest)
                                        || platform::write_placeholder_png(dest)
                                }),
                                drag_files_out: platform::drag_files_out,
                                show_in_explorer: platform::show_in_explorer,
                                hide_window: Box::new(move || {
                                    if let Some(hwnd) = hwnd {
                                        platform::hide_window(hwnd);
                                    }
                                }),
                                show_window: Box::new(move || {
                                    if let Some(hwnd) = hwnd {
                                        platform::show_and_activate(hwnd);
                                    }
                                }),
                                window_shown: Box::new(move || {
                                    hwnd.is_some_and(platform::is_window_shown)
                                }),
                                window_rect: Box::new(move || {
                                    hwnd.and_then(platform::window_rect).map(
                                        |(left, top, right, bottom)| {
                                            (left, top, right - left, bottom - top)
                                        },
                                    )
                                }),
                                set_window_rect: Box::new(move |x, y, width, height, topmost| {
                                    if let Some(hwnd) = hwnd {
                                        platform::set_window_rect(
                                            hwnd, x, y, width, height, topmost,
                                        );
                                    }
                                }),
                                work_area_at: platform::work_area_at,
                                cursor_position: platform::cursor_position,
                                mouse_buttons_down: platform::mouse_buttons_down,
                                take_tray_commands: platform::take_tray_commands,
                                take_show_request: platform::take_show_request,
                                take_close_request: Box::new(move || {
                                    close_requested.replace(false)
                                }),
                                transparency_enabled: platform::transparency_effects_enabled,
                                open_transparency_settings: platform::open_transparency_settings,
                                setup_secondary_window: setup_settings_window,
                                update_tray: platform::update_tray_state,
                                remove_tray: platform::remove_tray,
                                set_autostart: Box::new(move |enabled| {
                                    let command = autostart_cmd
                                        .clone()
                                        .ok_or_else(|| "无法获取 DeskNest 程序路径".to_owned())?;
                                    platform::set_autostart(enabled, &command)
                                }),
                            },
                            window,
                            cx,
                        )
                    })
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

/// Shared frameless + Acrylic setup for the settings popup. It runs inside
/// `gpui_kit::open_window` before `SettingsView` is built.
fn setup_settings_window(window: &mut Window) {
    if let Some(hwnd) = platform::hwnd_of(window) {
        platform::install_frameless_resize(hwnd);
        platform::hide_from_taskbar(hwnd);
        platform::set_acrylic_backdrop(hwnd);
    }
}

/// Folder that holds the dock logo `icon.png`: the repository `assets/` while
/// running from the source tree, otherwise an `assets/` folder beside the
/// executable or in the workspace root.
fn assets_dir() -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.push(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets"));
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("assets"));
        // target dir layout: <root>/target/<profile>/desknest.exe
        if let Some(root) = dir
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
        {
            candidates.push(root.join("assets"));
        }
    }
    candidates
        .iter()
        .find(|dir| dir.join("icon.png").is_file())
        .cloned()
        .unwrap_or_else(|| candidates.remove(0))
}

fn intersects(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Work area of one display: `(x, y, width, height)` in logical pixels.
type Area = (f32, f32, f32, f32);

fn resolve_bounds(saved: &WindowState, cx: &App) -> Bounds<Pixels> {
    let rect = |display: &Rc<dyn PlatformDisplay>| -> Area {
        let b = display.visible_bounds();
        (
            b.origin.x.as_f32(),
            b.origin.y.as_f32(),
            b.size.width.as_f32(),
            b.size.height.as_f32(),
        )
    };
    let displays: Vec<Area> = cx.displays().iter().map(rect).collect();
    let primary = cx
        .primary_display()
        .map(|display| rect(&display))
        .or_else(|| displays.first().copied())
        .unwrap_or((0.0, 0.0, 1280.0, 720.0));
    eprintln!("DeskNest: work areas (logical px) = {displays:?}, primary = {primary:?}");
    let (x, y, w, h) = fit_bounds(saved, &displays, primary);
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(w), px(h)),
    }
}

/// Mirrors the Python app's `_restore_geometry`: reopen at the saved position
/// when it is visible on some display, otherwise centre on the primary
/// display's work area; always keep the window inside the work area.
fn fit_bounds(saved: &WindowState, displays: &[Area], primary: Area) -> (f32, f32, f32, f32) {
    let min_w = WINDOW_MIN_WIDTH as f32;
    let min_h = WINDOW_MIN_HEIGHT as f32;

    let width = (saved.width as f32).max(min_w);
    let height = (saved.height as f32).max(min_h);
    let target = (
        saved.x.unwrap_or(0) as f32,
        saved.y.unwrap_or(0) as f32,
        width,
        height,
    );
    let visible = displays.iter().any(|avail| intersects(*avail, target));

    if saved.x.is_none() || saved.y.is_none() || !visible {
        let (ax, ay, aw, ah) = primary;
        let w = width.min((aw - 40.0).max(1.0));
        let h = height.min((ah - 40.0).max(1.0));
        let x = ax + ((aw - w) / 2.0).floor();
        let y = ay + ((ah - h) / 2.0).floor().max(24.0);
        (x, y, w, h)
    } else {
        let center = (target.0 + target.2 / 2.0, target.1 + target.3 / 2.0);
        let (ax, ay, aw, ah) = displays
            .iter()
            .copied()
            .find(|avail| {
                center.0 >= avail.0
                    && center.0 < avail.0 + avail.2
                    && center.1 >= avail.1
                    && center.1 < avail.1 + avail.3
            })
            .unwrap_or(primary);
        let w = width.min(aw);
        let h = height.min(ah);
        let x = target.0.clamp(ax, (ax + aw - w).max(ax));
        let y = target.1.clamp(ay, (ay + ah - h).max(ay));
        (x, y, w, h)
    }
}

#[cfg(test)]
mod tests {
    // Explicit imports only: `use super::*` would pull in the `gpui_kit::*`
    // glob, whose re-exported `test` attribute macro shadows the built-in
    // `#[test]` and makes it recurse into itself.
    use super::fit_bounds;
    use desknest_core::models::WindowState;

    #[test]
    fn saved_geometry_is_kept_when_it_is_visible() {
        // 3840x2160 monitor at 150 % scaling: work area 2560x1392 logical px.
        let saved = WindowState {
            x: Some(676),
            y: Some(7),
            width: 1390,
            height: 265,
            ..WindowState::default()
        };
        let bounds = fit_bounds(
            &saved,
            &[(0.0, 0.0, 2560.0, 1392.0)],
            (0.0, 0.0, 2560.0, 1392.0),
        );
        assert_eq!(bounds, (676.0, 7.0, 1390.0, 265.0));

        // Partly off the right edge: slid back inside, size unchanged.
        let offscreen = WindowState {
            x: Some(2500),
            y: Some(1390),
            ..saved.clone()
        };
        assert_eq!(
            fit_bounds(
                &offscreen,
                &[(0.0, 0.0, 2560.0, 1392.0)],
                (0.0, 0.0, 2560.0, 1392.0)
            ),
            (1170.0, 1127.0, 1390.0, 265.0)
        );
    }

    #[test]
    fn oversized_geometry_shrinks_to_the_work_area() {
        let saved = WindowState {
            x: Some(-200),
            y: Some(-50),
            width: 3000,
            height: 2000,
            ..WindowState::default()
        };
        let bounds = fit_bounds(
            &saved,
            &[(0.0, 0.0, 1280.0, 720.0)],
            (0.0, 0.0, 1280.0, 720.0),
        );
        assert_eq!(bounds, (0.0, 0.0, 1280.0, 720.0));
    }

    #[test]
    fn missing_or_offscreen_position_centres_on_the_primary_display() {
        let fresh = WindowState::default();
        // Primary work area 1707x928, secondary display to its left.
        let displays = [(0.0, 0.0, 1707.0, 928.0), (-720.0, 0.0, 720.0, 1248.0)];
        let (x, y, w, h) = fit_bounds(&fresh, &displays, displays[0]);
        assert_eq!((w, h), (860.0, 520.0));
        assert_eq!(x, ((1707.0_f32 - 860.0) / 2.0).floor());
        assert_eq!(y, ((928.0_f32 - 520.0) / 2.0).floor());

        // Saved on the secondary display: kept there.
        let secondary = WindowState {
            x: Some(-700),
            y: Some(100),
            width: 640,
            height: 480,
            ..WindowState::default()
        };
        assert_eq!(
            fit_bounds(&secondary, &displays, displays[0]),
            (-700.0, 100.0, 640.0, 480.0)
        );
    }
}
