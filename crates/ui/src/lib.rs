//! DeskNest GPUI Kit view: custom title bar (with a live clock), category
//! sidebar, dock grid with spring hover magnification and a Pomodoro panel.
//!
//! This crate never calls Win32 or SQL directly. Every platform effect (clock,
//! alarm, launching, topmost, frame subclassing) is injected through
//! [`Services`] by the composition root in `apps/desknest`.

mod autohide;
mod menu;
mod selection;

use autohide::{ScreenRect, cursor_reveals, hide_target, nearest_edge};
use desknest_core::clock::LocalTime;
use desknest_core::commands::{DragOutcome, TrayCommand, TrayState};
use desknest_core::models::{
    DockItem, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WindowState, is_virtual_category,
};
use desknest_core::pomodoro::{FOCUS_PER_CYCLE, Phase, Pomodoro, format_mm_ss};
use desknest_core::store::Store;
use desknest_core::theme::{ACCENT, CATEGORY_COLORS, category_display_color, format_hex_color};
use desknest_core::tiles::{
    HOVER_PROXIMITY, MAX_HOVER_SCALE, Spring, effective_icon_size, grid_columns,
    grid_content_height, hover_target, resting_icon_center, tile_metrics, tile_origin,
    zoom_icon_size,
};
use desknest_core::vault::{SortMode, Vault, VaultEnv};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, Theme, ThemeMode,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use menu::MenuCommand;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Palette (mirrors the Python DeskNest theme)
// ---------------------------------------------------------------------------

const TITLEBAR_HEIGHT: f32 = 36.0;
const WINDOW_BG_TOP: u32 = 0x1D1E22;
const WINDOW_BG_BOTTOM: u32 = 0x191A1E;
const TITLEBAR_BG: u32 = 0x202125;
const SIDEBAR_BG: u32 = 0x222327;
const PANEL_BG: u32 = 0x1D1E22;
const TOAST_BG: u32 = 0x292A2F;
const TEXT_PRIMARY: u32 = 0xF5F5F7;
const TEXT_SECONDARY: u32 = 0xA7A7AD;
const TEXT_TERTIARY: u32 = 0x929298;
const TEXT_CATEGORY: u32 = 0xC9C9CE;
const DANGER: u32 = 0xFF453A;
const INK: u32 = 0x0A0B0E;
const SHORT_BREAK_ACCENT: u32 = 0x30D158;
const LONG_BREAK_ACCENT: u32 = 0xBF5AF2;

const POMODORO_PANEL_WIDTH: f32 = 300.0;

// Frosted-glass tints. The DWM Acrylic backdrop sits behind the window; the
// main surfaces derive their alpha from the persisted `glass_opacity` setting
// (65% gives the original 0.30 / 0.44 / 0.36 / 0.40 tints). Toast and dialog
// stay more opaque so content remains readable.
const GLASS_TOAST: f32 = 0.84;
const GLASS_DIALOG: f32 = 0.90;
const GLASS_OPACITY_MIN: i32 = 0;
const GLASS_OPACITY_MAX: i32 = 100;

/// UI wake-up interval: drives the clock, the Pomodoro countdown and the
/// window-state persistence debounce.
const TICK: Duration = Duration::from_millis(200);
/// Longest frame gap charged to a running Pomodoro (a sleeping machine pauses
/// the countdown instead of skipping whole phases).
const MAX_FRAME: Duration = Duration::from_millis(2_000);
/// The window state is written once the geometry has been stable this long.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(420);
const TOAST_DURATION: Duration = Duration::from_millis(1800);
/// How often the cursor / window rect are sampled for edge auto-hide.
const AUTO_HIDE_CHECK: Duration = Duration::from_millis(500);
/// Pointer travel (logical px) before a press becomes an OLE drag-out.
const DRAG_THRESHOLD: f32 = 10.0;

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

fn white_alpha(alpha: f32) -> Hsla {
    hsla(0.0, 0.0, 1.0, alpha)
}

fn transparent() -> Hsla {
    hsla(0.0, 0.0, 0.0, 0.0)
}

fn accent_for(phase: Phase) -> Hsla {
    match phase {
        Phase::Focus => hex(ACCENT),
        Phase::ShortBreak => hex(SHORT_BREAK_ACCENT),
        Phase::LongBreak => hex(LONG_BREAK_ACCENT),
    }
}

fn category_glyph(category_id: &str) -> IconName {
    match category_id {
        "favorites" => IconName::Star,
        "tools" => IconName::Pin,
        "games" => IconName::Gamepad2,
        "software" => IconName::AppWindow,
        "files" => IconName::Folder,
        "ai" => IconName::Sparkles,
        _ => IconName::Diamond,
    }
}

fn phase_tab_id(phase: Phase) -> &'static str {
    match phase {
        Phase::Focus => "pomodoro-tab-focus",
        Phase::ShortBreak => "pomodoro-tab-short-break",
        Phase::LongBreak => "pomodoro-tab-long-break",
    }
}

/// Drives the Pomodoro primary tokens: solid phase-accent fill with ink text.
fn apply_accent(accent: Hsla, cx: &mut Context<DeskNestView>) {
    Theme::update(cx, |theme| {
        theme.primary = accent;
        theme.primary_hover = accent.opacity(0.9);
        theme.primary_active = accent.opacity(0.82);
        theme.primary_foreground = hex(INK);
        theme.button_primary = accent;
        theme.button_primary_hover = accent.opacity(0.9);
        theme.button_primary_active = accent.opacity(0.82);
        theme.button_primary_foreground = hex(INK);
        theme.ring = accent;
    });
}

// ---------------------------------------------------------------------------
// Injected platform services
// ---------------------------------------------------------------------------

type IconWriter = dyn Fn(&Path, &Path) -> bool;
type WindowRectReader = dyn Fn() -> Option<(i32, i32, i32, i32)>;
type WindowRectSetter = dyn Fn(i32, i32, i32, i32, Option<bool>);
type WorkAreaAt = fn(i32, i32) -> Option<(i32, i32, i32, i32)>;
type AutostartSetter = dyn Fn(bool) -> Result<(), String>;

/// Platform effects supplied by `apps/desknest` (see `desknest-platform-win`).
pub struct Services {
    /// Local wall-clock time.
    pub clock: fn() -> LocalTime,
    /// Alarm chime + taskbar flash when a Pomodoro phase completes.
    pub on_alarm: Box<dyn Fn()>,
    /// Opens a vault file/shortcut with its shell association.
    pub open_path: fn(&Path) -> bool,
    /// Writes a CF_HDROP file list to the clipboard (cut sets move effect).
    pub clipboard_write_files: fn(&[PathBuf], bool) -> bool,
    /// Reads a CF_HDROP file list and whether the source asked for a move.
    pub clipboard_read_files: fn() -> Option<(Vec<PathBuf>, bool)>,
    /// Explorer desktop icon size, used when no zoom override is stored.
    pub desktop_icon_size: i32,
    /// Keeps the window above other windows (or releases it).
    pub set_topmost: Box<dyn Fn(bool)>,
    /// Pins the window height while folded (`Some(titlebar)` / `None`).
    pub set_fold_height: Box<dyn Fn(Option<f32>)>,
    /// Folder holding `icon.png` (dock logo).
    pub icon_base: PathBuf,

    // -- vault / drag-drop --------------------------------------------------
    /// Platform hooks for the core vault (desktops, shortcuts, recycle bin).
    pub vault_env: Box<dyn VaultEnv>,
    /// Writes an icon cache / placeholder for `src` to `dest`.
    pub ensure_icon: Box<IconWriter>,
    /// Runs a native OLE file drag-out and reports the target's drop effect.
    pub drag_files_out: fn(Vec<PathBuf>, bool) -> DragOutcome,
    /// Reveals a vault file/folder in Explorer.
    pub show_in_explorer: fn(&Path),

    // -- tray / single instance / auto-hide ---------------------------------
    /// Hides the dock to the tray.
    pub hide_window: Box<dyn Fn()>,
    /// Shows, raises and activates the dock window.
    pub show_window: Box<dyn Fn()>,
    /// Whether the window is visible and not minimized.
    pub window_shown: Box<dyn Fn() -> bool>,
    /// Outer window rectangle in physical screen pixels.
    pub window_rect: Box<WindowRectReader>,
    /// Moves/resizes the window in physical pixels.
    pub set_window_rect: Box<WindowRectSetter>,
    /// Work area `(left, top, right, bottom)` of the monitor containing a point.
    pub work_area_at: WorkAreaAt,
    /// Global cursor position in physical screen pixels.
    pub cursor_position: fn() -> (i32, i32),
    /// True while any mouse button is held.
    pub mouse_buttons_down: fn() -> bool,
    /// Pending tray menu / tray icon commands.
    pub take_tray_commands: fn() -> Vec<TrayCommand>,
    /// Whether another DeskNest instance asked this one to show.
    pub take_show_request: fn() -> bool,
    /// Whether the user tried to close the window (taskbar / Alt+F4).
    pub take_close_request: Box<dyn Fn() -> bool>,
    /// Whether Windows "Transparency effects" is enabled (needed for Acrylic).
    pub transparency_enabled: fn() -> bool,
    /// Opens the Windows Colors settings page (transparency toggle lives there).
    pub open_transparency_settings: fn(),
    /// Frameless/backdrop setup for the separate settings popup window.
    pub setup_secondary_window: fn(&mut Window),
    /// Mirrors window/toggle state to the native tray menu.
    pub update_tray: fn(TrayState),
    /// Removes the tray icon before quitting.
    pub remove_tray: fn(),
    /// Writes or removes the HKCU Run autostart value.
    pub set_autostart: Box<AutostartSetter>,
}

/// First real category of the loaded profile (the view opens on it).
pub fn default_category_id(store: &Store) -> String {
    store
        .state
        .categories
        .first()
        .map(|category| category.id.clone())
        .unwrap_or_default()
}

struct Toast {
    text: String,
    until: Instant,
}

/// What a text-prompt dialog will do when confirmed.
enum PromptKind {
    RenameItem { id: String },
    RenameCategory { id: String },
    AddCategory,
}

/// The one modal dialog currently open, if any.
enum Dialog {
    Prompt {
        kind: PromptKind,
        input: Entity<InputState>,
        color_index: usize,
        _subscription: Subscription,
    },
    ColorCategory {
        category_id: String,
        color_index: usize,
    },
    DeleteCategory {
        category_id: String,
        target_id: String,
    },
    DeleteItems {
        ids: Vec<String>,
    },
    /// The window close button was pressed: let the user choose between
    /// minimizing to the tray and quitting.
    CloseChoice,
}

/// A left press that may become a drag-out or a click on release.
struct PressState {
    item_id: String,
    position: Point<Pixels>,
    suppress_click: bool,
}

// ---------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------

pub struct DeskNestView {
    store: Store,
    services: Services,
    current_category_id: String,
    selected: HashSet<String>,
    last_selected_id: String,
    press: Option<PressState>,
    drag_in_progress: bool,
    items: Vec<DockItem>,
    icon_paths: Vec<Option<PathBuf>>,
    springs: Vec<Spring>,
    /// Columns used by the last painted grid; the animation targets use it.
    layout_cols: usize,

    now: LocalTime,
    pomodoro: Pomodoro,
    accent_phase: Phase,
    last_frame: Instant,

    toast: Option<Toast>,
    dialog: Option<Dialog>,

    icon_size_stored: i32,
    glass_opacity: i32,
    sidebar_width: i32,
    sidebar_collapsed: bool,
    topmost: bool,
    auto_hide_enabled: bool,
    auto_hide_hidden: bool,
    auto_hide_force_topmost: bool,
    auto_hide_edge: Option<autohide::Edge>,
    auto_hide_restore: Option<ScreenRect>,
    auto_hide_next_check: Instant,
    autostart: bool,
    last_tray_state: Option<TrayState>,
    focus_handle: FocusHandle,
    folding: bool,
    expanded_height: f32,

    grid_scroll: ScrollHandle,
    category_scroll: ScrollHandle,
    /// Shared state between the dock and its separate settings popup window.
    settings_shared: SettingsHandle,
    /// Paths received from an external OLE drop, imported on the next frame.
    /// Shell icon extraction must run after the IDropTarget callback has
    /// returned: doing it inside Drop leaves shortcuts with placeholder icons.
    pending_external_drops: Vec<PathBuf>,
    /// Previous focus state, used to re-scan the vault after external edits
    /// (e.g. Ctrl+X followed by a paste in Explorer).
    window_active: bool,
    /// Grid scroll offset as of the last painted frame; a Ctrl+wheel event is
    /// not allowed to move the view (it zooms the icons instead).
    saved_grid_offset: Point<Pixels>,
    /// Cursor position in grid-content coordinates (None outside the grid).
    hover_cursor: Option<(f32, f32)>,
    animating: bool,
    last_anim: Instant,

    last_saved: WindowState,
    pending_window: Option<WindowState>,
    dirty_since: Option<Instant>,
}

impl DeskNestView {
    pub fn new(
        mut store: Store,
        services: Services,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Theme::change(ThemeMode::Dark, Some(&mut *window), cx);
        Theme::update(cx, |theme| {
            theme.font_family = "Microsoft YaHei UI".into();
            // The gpui-component Root paints `tokens.background` across the
            // window surface. Keep that surface transparent so the DWM
            // Acrylic backdrop is visible through our translucent layers.
            theme.tokens.background = transparent().into();
            theme.colors.background = transparent();
        });
        apply_accent(accent_for(Phase::Focus), cx);

        let saved = store.runtime_window();
        // Keep the state snapshot used by store.save() in step with the
        // runtime-clamped window (the persisted parse keeps larger minimums).
        store.state.window = saved.clone();
        let auto_hide_enabled = saved.auto_hide_enabled;
        let glass_opacity = saved.glass_opacity;
        let autostart = store.state.autostart;
        let current_category_id = default_category_id(&store);
        let items = store.state.items_for_category(&current_category_id);
        let icon_paths = items.iter().map(|item| store.icon_file(item)).collect();
        let springs = vec![Spring::default(); items.len()];
        let now = (services.clock)();
        let focus_handle = cx.focus_handle();
        let view = Self {
            store,
            services,
            current_category_id,
            selected: HashSet::new(),
            last_selected_id: String::new(),
            press: None,
            drag_in_progress: false,
            items,
            icon_paths,
            springs,
            layout_cols: 1,
            now,
            pomodoro: Pomodoro::new(),
            accent_phase: Phase::Focus,
            last_frame: Instant::now(),
            toast: None,
            dialog: None,
            icon_size_stored: saved.icon_size,
            glass_opacity,
            sidebar_width: saved.sidebar_width,
            sidebar_collapsed: saved.sidebar_collapsed,
            topmost: saved.topmost,
            auto_hide_enabled,
            auto_hide_hidden: false,
            auto_hide_force_topmost: false,
            auto_hide_edge: None,
            auto_hide_restore: None,
            auto_hide_next_check: Instant::now() + Duration::from_millis(600),
            autostart,
            last_tray_state: None,
            focus_handle: focus_handle.clone(),
            folding: false,
            expanded_height: saved.height as f32,
            grid_scroll: ScrollHandle::new(),
            category_scroll: ScrollHandle::new(),
            settings_shared: Rc::new(RefCell::new(SettingsBridge::default())),
            pending_external_drops: Vec::new(),
            window_active: window.is_window_active(),
            saved_grid_offset: point(px(0.), px(0.)),
            hover_cursor: None,
            animating: false,
            last_anim: Instant::now(),
            last_saved: saved,
            pending_window: None,
            dirty_since: None,
        };
        view.settings_shared.borrow_mut().snapshot = view.settings_snapshot();

        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                // A refused update is transient: GPUI can run a foreground
                // task re-entrantly from a nested message pump while the
                // window is already mid-update. Skip that frame and keep
                // ticking so the clock, the Pomodoro countdown and the save
                // debounce never stall; the task is dropped with the app.
                let _ = this.update_in(cx, |view, window, cx| view.on_frame(window, cx));
            }
        })
        .detach();
        window.focus(&focus_handle, cx);

        view
    }

    // -- timing / state ----------------------------------------------------

    fn on_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let frame_now = Instant::now();
        let elapsed = frame_now
            .saturating_duration_since(self.last_frame)
            .min(MAX_FRAME);
        self.last_frame = frame_now;
        let mut dirty = false;

        if self.pump_settings_commands(window, cx) {
            dirty = true;
        }
        if !self.pending_external_drops.is_empty() {
            let paths = std::mem::take(&mut self.pending_external_drops);
            self.import_external_paths(paths, cx);
            dirty = true;
        }
        let active_now = window.is_window_active();
        if active_now && !self.window_active {
            self.refresh_from_disk(false, cx);
            dirty = true;
        }
        self.window_active = active_now;

        if (self.services.take_show_request)() {
            self.show_dock(cx);
            dirty = true;
        }
        if (self.services.take_close_request)() {
            // WM_CLOSE can arrive while the dock is only a hidden auto-hide
            // strip or hidden in the tray. Bring the real window (and its
            // dialog) back on-screen instead of showing the prompt off-screen.
            if self.auto_hide_hidden {
                self.restore_auto_hide();
            }
            if !(self.services.window_shown)() {
                (self.services.show_window)();
            }
            self.ensure_dock_on_screen();
            self.dialog = Some(Dialog::CloseChoice);
            dirty = true;
        }
        for command in (self.services.take_tray_commands)() {
            self.handle_tray_command(command, window, cx);
            dirty = true;
        }

        if self.pomodoro.tick(elapsed.as_millis() as u32).is_some() {
            (self.services.on_alarm)();
            dirty = true;
        }
        if self.sync_accent(cx) {
            dirty = true;
        }

        let clock = (self.services.clock)();
        if clock != self.now {
            self.now = clock;
            dirty = true;
        }

        if let Some(toast) = &self.toast
            && frame_now >= toast.until
        {
            self.toast = None;
            dirty = true;
        }

        // The grid's mouse-move listener is the fast path for hover; polling
        // here covers the cases where no move event reached the view.
        let next_hover = if self.folding || !window.is_window_hovered() {
            None
        } else {
            self.hover_point(window.mouse_position())
        };
        if next_hover != self.hover_cursor {
            self.hover_cursor = next_hover;
            self.start_animation_if_needed(window, cx);
            dirty = true;
        }

        if self.update_window_state(window, frame_now) {
            dirty = true;
        }
        if self.auto_hide_tick(frame_now, cx) {
            dirty = true;
        }
        self.sync_tray();
        self.sync_settings_snapshot();
        if dirty {
            cx.notify();
        }
    }

    fn sync_accent(&mut self, cx: &mut Context<Self>) -> bool {
        let phase = self.pomodoro.phase();
        if self.accent_phase == phase {
            return false;
        }
        self.accent_phase = phase;
        apply_accent(accent_for(phase), cx);
        true
    }

    /// Debounced persistence of position, size, zoom, sidebar and topmost.
    /// Returns `true` when a toast should be shown.
    fn update_window_state(&mut self, window: &mut Window, now: Instant) -> bool {
        if self.folding || self.auto_hide_hidden || !(self.services.window_shown)() {
            return false;
        }
        let candidate = self.current_window_state(window);
        if candidate == self.last_saved {
            self.pending_window = None;
            self.dirty_since = None;
            return false;
        }
        match &self.pending_window {
            Some(pending) if *pending == candidate => {}
            _ => {
                self.pending_window = Some(candidate);
                self.dirty_since = Some(now);
                return false;
            }
        }
        let since = self.dirty_since.unwrap_or(now);
        if now.saturating_duration_since(since) < SAVE_DEBOUNCE {
            return false;
        }
        let Some(state) = self.pending_window.take() else {
            return false;
        };
        self.dirty_since = None;
        match self.store.persist_window(&state) {
            Ok(()) => {
                self.last_saved = state;
                false
            }
            Err(err) => {
                // Do not hammer a failing disk; report once and only retry
                // after the geometry changes again.
                eprintln!("DeskNest: failed to save window state: {err}");
                self.last_saved = state;
                self.show_toast("保存窗口状态失败".to_owned());
                true
            }
        }
    }

    fn show_toast(&mut self, text: String) {
        self.toast = Some(Toast {
            text,
            until: Instant::now() + TOAST_DURATION,
        });
    }

    fn current_window_state(&self, window: &Window) -> WindowState {
        let bounds = window.bounds();
        WindowState {
            x: Some(bounds.origin.x.as_f32().round() as i32),
            y: Some(bounds.origin.y.as_f32().round() as i32),
            width: (bounds.size.width.as_f32().round() as i32).max(WINDOW_MIN_WIDTH),
            height: (bounds.size.height.as_f32().round() as i32).max(WINDOW_MIN_HEIGHT),
            sidebar_width: self.sidebar_width,
            icon_size: self.icon_size_stored,
            sidebar_collapsed: self.sidebar_collapsed,
            auto_hide_enabled: self.auto_hide_enabled,
            topmost: self.topmost,
            glass_opacity: self.glass_opacity,
        }
    }

    // -- tray / single instance / auto-hide --------------------------------

    fn tray_state(&self) -> TrayState {
        TrayState {
            visible: (self.services.window_shown)(),
            topmost: self.topmost,
            autostart: self.autostart,
            auto_hide: self.auto_hide_enabled,
            favorites_limit: self.store.state.favorites_limit as i64,
        }
    }

    fn sync_tray(&mut self) {
        let state = self.tray_state();
        if self.last_tray_state != Some(state) {
            (self.services.update_tray)(state);
            self.last_tray_state = Some(state);
        }
    }

    /// Persists the window flags (topmost / auto-hide / zoom / sidebar)
    /// immediately, keeping the last saved geometry. Used by tray toggles so
    /// they survive quitting before the geometry debounce fires.
    fn persist_flags_now(&mut self) -> bool {
        let mut state = self.last_saved.clone();
        state.sidebar_width = self.sidebar_width;
        state.icon_size = self.icon_size_stored;
        state.sidebar_collapsed = self.sidebar_collapsed;
        state.auto_hide_enabled = self.auto_hide_enabled;
        state.topmost = self.topmost;
        state.glass_opacity = self.glass_opacity;
        if state == self.last_saved {
            return true;
        }
        match self.store.persist_window(&state) {
            Ok(()) => {
                self.last_saved = state;
                true
            }
            Err(err) => {
                eprintln!("DeskNest: failed to save window state: {err}");
                false
            }
        }
    }

    /// If the window was left fully off-screen (e.g. a stale auto-hide
    /// geometry), move it to the centre of its current work area. A folded
    /// titlebar (36 logical px) still counts as visible.
    fn ensure_dock_on_screen(&mut self) {
        let Some(rect) = (self.services.window_rect)().map(ScreenRect::from_tuple) else {
            return;
        };
        let Some(area) =
            (self.services.work_area_at)(rect.x + rect.width / 2, rect.y + rect.height / 2)
                .map(ScreenRect::from_tuple)
        else {
            return;
        };
        let visible_width = rect.right().min(area.right()) - rect.x.max(area.x);
        let visible_height = rect.bottom().min(area.bottom()) - rect.y.max(area.y);
        if visible_width >= 120 && visible_height >= 30 {
            return;
        }
        let width = rect.width.min(area.width);
        let height = rect.height.min(area.height);
        let x = area.x + (area.width - width) / 2;
        let y = area.y + (area.height - height) / 2;
        (self.services.set_window_rect)(x, y, width, height, None);
    }

    fn show_dock(&mut self, cx: &mut Context<Self>) {
        self.restore_auto_hide();
        (self.services.show_window)();
        self.ensure_dock_on_screen();
        self.auto_hide_next_check = Instant::now() + Duration::from_millis(600);
        self.sync_tray();
        cx.notify();
    }

    fn hide_dock(&mut self, cx: &mut Context<Self>) {
        // The settings popup belongs to the dock: minimizing the dock to the
        // tray must not leave the popup floating without its owner.
        self.settings_shared.borrow_mut().close_requested = true;
        self.restore_auto_hide();
        (self.services.hide_window)();
        self.hover_cursor = None;
        self.sync_tray();
        cx.notify();
    }

    fn handle_tray_command(
        &mut self,
        command: TrayCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            TrayCommand::ToggleWindow => {
                if (self.services.window_shown)() {
                    self.hide_dock(cx);
                } else {
                    self.show_dock(cx);
                }
            }
            TrayCommand::ShowWindow => self.show_dock(cx),
            TrayCommand::ToggleTopmost => self.toggle_topmost(cx),
            TrayCommand::ToggleAutostart => self.toggle_autostart(cx),
            TrayCommand::ToggleAutoHide => {
                self.set_auto_hide_enabled(!self.auto_hide_enabled, cx);
            }
            TrayCommand::SetFavoritesLimit(limit) => self.set_favorites_limit(limit, cx),
            TrayCommand::OpenDataDir => {
                let dir = self.store.data_dir().to_path_buf();
                (self.services.show_in_explorer)(&dir);
            }
            TrayCommand::Quit => self.quit_app(window, cx),
        }
        self.sync_tray();
        cx.notify();
    }

    fn set_favorites_limit(&mut self, limit: i64, cx: &mut Context<Self>) {
        let clamped = limit.clamp(3, 60) as usize;
        if self.store.state.favorites_limit == clamped {
            return;
        }
        self.store.state.favorites_limit = clamped;
        if let Err(err) = self.store.save() {
            self.show_toast(format!("保存常用数量失败：{err}"));
        } else if self.current_category_id == "favorites" {
            self.rebuild_items(true);
            self.show_toast(format!("常用显示前 {clamped} 个图标"));
        }
        cx.notify();
    }

    fn toggle_autostart(&mut self, cx: &mut Context<Self>) {
        let next = !self.autostart;
        match (self.services.set_autostart)(next) {
            Ok(()) => {
                self.autostart = next;
                self.store.state.autostart = next;
                if let Err(err) = self.store.save() {
                    self.show_toast(format!("保存开机启动设置失败：{err}"));
                } else {
                    self.show_toast(if next {
                        "已开启开机启动".to_owned()
                    } else {
                        "已关闭开机启动".to_owned()
                    });
                }
            }
            Err(err) => self.show_toast(format!("开机启动设置失败：{err}")),
        }
        cx.notify();
    }

    fn set_auto_hide_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.auto_hide_enabled == enabled {
            return;
        }
        self.auto_hide_enabled = enabled;
        if enabled {
            self.auto_hide_next_check = Instant::now() + Duration::from_millis(300);
        } else {
            self.restore_auto_hide();
        }
        if !self.persist_flags_now() {
            self.show_toast("保存窗口状态失败".to_owned());
        } else {
            self.show_toast(if enabled {
                "已开启靠近边缘自动隐藏".to_owned()
            } else {
                "已关闭靠近边缘自动隐藏".to_owned()
            });
        }
        cx.notify();
    }

    fn restore_auto_hide_topmost(&mut self) {
        if !self.auto_hide_force_topmost {
            return;
        }
        self.auto_hide_force_topmost = false;
        if !self.topmost {
            (self.services.set_topmost)(false);
        }
    }

    /// Puts a hidden / hidden-to-tray window back on its restored rectangle.
    fn restore_auto_hide(&mut self) {
        if let Some(rect) = self.auto_hide_restore.take() {
            let (x, y, width, height) = rect.to_tuple();
            (self.services.set_window_rect)(x, y, width, height, None);
        }
        self.auto_hide_hidden = false;
        self.auto_hide_edge = None;
        self.restore_auto_hide_topmost();
        self.auto_hide_next_check = Instant::now() + Duration::from_millis(600);
    }

    /// Starts hiding against the nearest work-area edge.
    fn hide_against_edge(&mut self, edge: autohide::Edge, rect: ScreenRect, area: ScreenRect) {
        self.auto_hide_restore = Some(rect);
        self.auto_hide_edge = Some(edge);
        self.auto_hide_hidden = true;
        if !self.topmost {
            self.auto_hide_force_topmost = true;
            (self.services.set_topmost)(true);
        }
        let target = hide_target(rect, area, edge);
        let (x, y, width, height) = target.to_tuple();
        (self.services.set_window_rect)(x, y, width, height, None);
    }

    fn auto_hide_tick(&mut self, now: Instant, cx: &mut Context<Self>) -> bool {
        if !self.auto_hide_enabled {
            if self.auto_hide_hidden {
                self.restore_auto_hide();
                return true;
            }
            return false;
        }
        if self.folding || !(self.services.window_shown)() {
            return false;
        }
        if self.auto_hide_hidden {
            let (Some(edge), Some(restore)) = (self.auto_hide_edge, self.auto_hide_restore) else {
                return false;
            };
            let Some(area) = (self.services.work_area_at)(restore.center().0, restore.center().1)
                .map(ScreenRect::from_tuple)
            else {
                return false;
            };
            if cursor_reveals(edge, restore, area, (self.services.cursor_position)()) {
                self.restore_auto_hide();
                cx.notify();
                return true;
            }
            return false;
        }
        // Never slide the window away while an in-window modal (rename, …) is
        // open. The settings popup is a separate window now, so it does not
        // need to keep the dock from auto-hiding.
        if self.dialog.is_some() {
            self.auto_hide_next_check = now + Duration::from_millis(400);
            return false;
        }
        if now < self.auto_hide_next_check {
            return false;
        }
        self.auto_hide_next_check = now + AUTO_HIDE_CHECK;
        if (self.services.mouse_buttons_down)() {
            self.auto_hide_next_check = now + Duration::from_millis(450);
            return false;
        }
        let Some(rect) = (self.services.window_rect)().map(ScreenRect::from_tuple) else {
            return false;
        };
        let cursor = (self.services.cursor_position)();
        if rect.contains(cursor.0, cursor.1) {
            self.auto_hide_next_check = now + Duration::from_millis(450);
            return false;
        }
        let Some(area) = (self.services.work_area_at)(rect.center().0, rect.center().1)
            .map(ScreenRect::from_tuple)
        else {
            return false;
        };
        if let Some(edge) = nearest_edge(rect, area) {
            self.hide_against_edge(edge, rect, area);
            cx.notify();
            return true;
        }
        self.restore_auto_hide_topmost();
        false
    }

    fn quit_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.folding && !self.auto_hide_hidden {
            let state = self.current_window_state(window);
            let _ = self.store.persist_window(&state);
            self.last_saved = state;
        } else {
            let _ = self.persist_flags_now();
        }
        let _ = self.store.save();
        (self.services.remove_tray)();
        window.remove_window();
        cx.quit();
    }

    // -- hover magnification -----------------------------------------------

    /// 0..1 strength of the glass tint layers derived from the 0..100%
    /// `glass_opacity` setting.
    fn glass_t(&self) -> f32 {
        self.glass_opacity
            .clamp(GLASS_OPACITY_MIN, GLASS_OPACITY_MAX) as f32
            / 100.0
    }

    /// Primary surface alpha. The look at the default 65% is unchanged;
    /// above it each tint blends all the way to 1.0, so the 0% transparency
    /// end really is fully opaque and no desktop colour leaks through.
    fn glass_surface(&self, default_alpha: f32) -> f32 {
        const DEFAULT_T: f32 = 0.65;
        let t = self.glass_t();
        if t <= DEFAULT_T {
            default_alpha / DEFAULT_T * t
        } else {
            default_alpha + (1.0 - default_alpha) * (t - DEFAULT_T) / (1.0 - DEFAULT_T)
        }
    }

    /// Toasts and dialogs stay readable at lighter settings, but also become
    /// fully opaque when the main surfaces do.
    fn glass_overlay(&self, default_alpha: f32) -> f32 {
        const DEFAULT_T: f32 = 0.65;
        let t = self.glass_t();
        if t <= DEFAULT_T {
            default_alpha
        } else {
            default_alpha + (1.0 - default_alpha) * (t - DEFAULT_T) / (1.0 - DEFAULT_T)
        }
    }

    fn glass_root_top(&self) -> f32 {
        self.glass_surface(0.30)
    }

    fn glass_root_bottom(&self) -> f32 {
        self.glass_surface(0.22)
    }

    fn glass_titlebar(&self) -> f32 {
        self.glass_surface(0.44)
    }

    fn glass_sidebar(&self) -> f32 {
        self.glass_surface(0.36)
    }

    fn glass_panel(&self) -> f32 {
        self.glass_surface(0.40)
    }

    fn icon_px(&self) -> f32 {
        effective_icon_size(self.icon_size_stored, self.services.desktop_icon_size)
    }

    /// Cursor position (window coordinates) in grid-content coordinates, when
    /// it is over the grid viewport.
    fn hover_point(&self, position: Point<Pixels>) -> Option<(f32, f32)> {
        let bounds = self.grid_scroll.bounds();
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return None;
        }
        if !bounds.contains(&position) {
            return None;
        }
        let offset = self.grid_scroll.offset();
        Some((
            position.x.as_f32() - bounds.origin.x.as_f32() - offset.x.as_f32(),
            position.y.as_f32() - bounds.origin.y.as_f32() - offset.y.as_f32(),
        ))
    }

    fn tile_targets(&self) -> Vec<f32> {
        let Some((cursor_x, cursor_y)) = self.hover_cursor else {
            return vec![1.0; self.items.len()];
        };
        let icon_px = self.icon_px();
        let metrics = tile_metrics(icon_px);
        let cols = self.layout_cols.max(1);
        let radius = icon_px * HOVER_PROXIMITY;
        (0..self.items.len())
            .map(|index| {
                let (x, y) = tile_origin(index, cols, metrics.width, metrics.height);
                let (rx, ry) =
                    resting_icon_center(x, y, metrics.width, icon_px, metrics.icon_bottom);
                let distance = ((cursor_x - rx).powi(2) + (cursor_y - ry).powi(2)).sqrt();
                hover_target(distance, radius)
            })
            .collect()
    }

    fn start_animation_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.animating || self.items.is_empty() {
            return false;
        }
        let targets = self.tile_targets();
        let wants = self
            .springs
            .iter()
            .zip(targets.iter())
            .any(|(spring, target)| {
                (spring.scale - target).abs() > 0.001 || spring.velocity.abs() > 0.001
            });
        if !wants {
            return false;
        }
        self.animating = true;
        self.last_anim = Instant::now();
        self.schedule_anim_frame(window, cx);
        true
    }

    fn schedule_anim_frame(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, |view, window, cx| view.animate_frame(window, cx));
    }

    fn animate_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = now.saturating_duration_since(self.last_anim).as_secs_f32();
        self.last_anim = now;
        let targets = self.tile_targets();
        let mut unsettled = false;
        for (spring, target) in self.springs.iter_mut().zip(targets) {
            if spring.advance(target, dt) {
                unsettled = true;
            }
        }
        self.animating = unsettled;
        cx.notify();
        if unsettled {
            self.schedule_anim_frame(window, cx);
        }
    }

    fn on_grid_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = event.position;
        let next = self.hover_point(position);
        if next != self.hover_cursor {
            self.hover_cursor = next;
            self.start_animation_if_needed(window, cx);
            cx.notify();
        }
        if self.press.is_some() && event.pressed_button != Some(MouseButton::Left) {
            self.press = None;
        }
        let drag_id = self.press.as_ref().and_then(|press| {
            let dx = (position.x - press.position.x).as_f32().abs();
            let dy = (position.y - press.position.y).as_f32().abs();
            (dx + dy >= DRAG_THRESHOLD).then(|| press.item_id.clone())
        });
        if let Some(item_id) = drag_id {
            self.start_drag_out(&item_id, cx);
        }
    }

    fn on_grid_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !event.modifiers.control {
            return;
        }
        // GPUI's own scroll listener runs before this one; undo the scroll it
        // applied so Ctrl+wheel only zooms.
        if self.grid_scroll.offset() != self.saved_grid_offset {
            self.grid_scroll.set_offset(self.saved_grid_offset);
        }
        let lines = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => delta.y.as_f32() / window.line_height().as_f32().max(1.0),
        };
        let steps = if lines > 0.0 {
            (lines.round() as i32).max(1)
        } else if lines < 0.0 {
            (lines.round() as i32).min(-1)
        } else {
            0
        };
        if steps == 0 {
            return;
        }
        let next = zoom_icon_size(
            self.icon_size_stored,
            self.services.desktop_icon_size,
            steps,
        );
        if next == self.icon_size_stored {
            return;
        }
        self.icon_size_stored = next;
        self.saved_grid_offset = point(px(0.), px(0.));
        self.grid_scroll.set_offset(point(px(0.), px(0.)));
        self.springs = vec![Spring::default(); self.items.len()];
        self.animating = false;
        self.hover_cursor = self.hover_point(event.position);
        self.start_animation_if_needed(window, cx);
        self.show_toast(format!("图标大小 {next}px"));
        cx.notify();
    }

    // -- actions -----------------------------------------------------------

    fn rebuild_items(&mut self, reset_springs: bool) {
        self.items = self
            .store
            .state
            .items_for_category(&self.current_category_id);
        self.selected
            .retain(|id| self.store.state.items.iter().any(|item| &item.id == id));
        self.icon_paths = self
            .items
            .iter()
            .map(|item| self.store.icon_file(item))
            .collect();
        if reset_springs || self.springs.len() != self.items.len() {
            self.springs = vec![Spring::default(); self.items.len()];
            self.animating = false;
        }
    }

    fn select_category(&mut self, category_id: &str, cx: &mut Context<Self>) {
        if self.current_category_id == category_id {
            return;
        }
        if self.store.state.category(category_id).is_none() {
            return;
        }
        self.current_category_id = category_id.to_owned();
        self.selected.clear();
        self.last_selected_id.clear();
        self.press = None;
        self.rebuild_items(true);
        self.hover_cursor = None;
        self.saved_grid_offset = point(px(0.), px(0.));
        self.grid_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    // -- selection / drag-and-drop -----------------------------------------

    fn on_tile_primary_down(
        &mut self,
        item_id: &str,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let order: Vec<String> = self.items.iter().map(|item| item.id.clone()).collect();
        let control = event.modifiers.control;
        let shift = event.modifiers.shift;
        selection::apply_click(
            &mut self.selected,
            &mut self.last_selected_id,
            &order,
            item_id,
            control,
            shift,
        );
        self.press = Some(PressState {
            item_id: item_id.to_owned(),
            position: event.position,
            suppress_click: control || shift,
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn on_tile_primary_up(&mut self, item_id: &str, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(press) = self.press.take() else {
            return;
        };
        if press.item_id == item_id
            && !press.suppress_click
            && !event.modifiers.control
            && !event.modifiers.shift
        {
            self.launch_item(item_id, cx);
        }
    }

    fn on_tile_secondary_down(
        &mut self,
        item_id: &str,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selected.contains(item_id) {
            if !event.modifiers.control {
                self.selected.clear();
            }
            self.selected.insert(item_id.to_owned());
            self.last_selected_id = item_id.to_owned();
            cx.notify();
        }
        self.show_item_menu(event.position, window, cx);
    }

    /// Selected ids in grid order, including any selected item that is not in
    /// the current view (moved / pinned away) so batch actions stay lossless.
    fn selected_ids(&self) -> Vec<String> {
        let order: Vec<String> = self.items.iter().map(|item| item.id.clone()).collect();
        let mut ids = selection::ordered_ids(&order, &self.selected);
        for id in &self.selected {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        ids
    }

    fn start_drag_out(&mut self, item_id: &str, cx: &mut Context<Self>) {
        if self.drag_in_progress {
            return;
        }
        if !self.selected.contains(item_id) {
            self.selected.clear();
            self.selected.insert(item_id.to_owned());
            self.last_selected_id = item_id.to_owned();
        }
        let ids = self.selected_ids();
        let mut paths: Vec<PathBuf> = Vec::new();
        for id in &ids {
            let Some(item) = self.store.state.items.iter().find(|item| &item.id == id) else {
                continue;
            };
            if let Some(path) = self.store.vault_path(item)
                && path.exists()
            {
                paths.push(path);
            }
        }
        if paths.is_empty() {
            self.press = None;
            self.show_toast("没有可拖出的文件".to_owned());
            cx.notify();
            return;
        }
        self.drag_in_progress = true;
        self.press = None;
        let drag = self.services.drag_files_out;
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { drag(paths, false) })
                .await;
            let _ = this.update(cx, |view, cx| view.finish_drag_out(ids, outcome, cx));
        })
        .detach();
    }

    fn finish_drag_out(&mut self, ids: Vec<String>, outcome: DragOutcome, cx: &mut Context<Self>) {
        self.drag_in_progress = false;
        match outcome {
            DragOutcome::Move => {
                let warnings = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.finalize_external_move(&ids)
                };
                self.rebuild_items(false);
                if let Some(warning) = warnings.first() {
                    self.show_toast(warning.clone());
                } else {
                    self.show_toast(format!("已移出 {} 个图标", ids.len()));
                }
            }
            DragOutcome::Copy => {
                self.show_toast(format!("已复制 {} 个图标，桌匣中保留原项", ids.len()));
            }
            DragOutcome::Canceled => {}
        }
        cx.notify();
    }

    /// Imports files/folders dropped onto the dock into the current category.
    fn queue_external_drop(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.pending_external_drops.extend(paths);
        cx.notify();
    }

    fn import_external_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.import_external_paths_with(paths, false, cx);
    }

    fn import_external_paths_with(
        &mut self,
        paths: Vec<PathBuf>,
        copy_only: bool,
        cx: &mut Context<Self>,
    ) {
        let existing: Vec<PathBuf> = paths.into_iter().filter(|path| path.exists()).collect();
        if existing.is_empty() {
            self.show_toast("只支持拖入本地文件或文件夹".to_owned());
            cx.notify();
            return;
        }
        let category = self.current_category_id.clone();
        let result = {
            let env = self.services.vault_env.as_ref();
            let mut vault = Vault::new(&mut self.store, env);
            let result = vault.import_paths(&existing, &category, copy_only);
            if category == "favorites" && !result.imported.is_empty() {
                let ids: Vec<String> = result.imported.iter().map(|item| item.id.clone()).collect();
                let _ = vault.move_items_to_category(&ids, "favorites");
            }
            result
        };
        for item in &result.imported {
            let Some(path) = self.store.vault_path(item) else {
                continue;
            };
            let file_name = format!("{}-v4.png", item.id);
            let destination = self.store.icons_dir().join(&file_name);
            if (self.services.ensure_icon)(&path, &destination) {
                let relative = format!("icons/{file_name}");
                if let Some(entry) = self.store.state.item_mut(&item.id) {
                    entry.icon_cache_path = relative;
                }
            }
        }
        if !result.imported.is_empty() {
            let _ = self.store.save();
        }
        self.rebuild_items(false);
        if let Some(first) = result.failed.first() {
            let extra = if result.failed.len() > 1 {
                format!("，另有 {} 个失败", result.failed.len() - 1)
            } else {
                String::new()
            };
            self.show_toast(format!(
                "已移入 {} 个；{}: {}{}",
                result.imported.len(),
                first.path,
                first.message,
                extra
            ));
        } else if !result.imported.is_empty() {
            let copy_count = result
                .imported
                .iter()
                .filter(|item| item.source_retained)
                .count();
            if copy_count > 0 {
                self.show_toast(format!(
                    "已收纳 {} 个图标（{} 个使用副本，桌面原图标保留）",
                    result.imported.len(),
                    copy_count
                ));
            } else {
                self.show_toast(format!("已移入 {} 个图标", result.imported.len()));
            }
        }
        cx.notify();
    }

    /// Re-scans vault files so externally moved / deleted files are marked
    /// missing. F5 uses this, and it also runs when the dock regains focus.
    fn refresh_from_disk(&mut self, announce: bool, cx: &mut Context<Self>) {
        let result = {
            let env = self.services.vault_env.as_ref();
            let mut vault = Vault::new(&mut self.store, env);
            vault.reconcile()
        };
        self.rebuild_items(true);
        if announce {
            match result {
                Ok(_) => self.show_toast("已刷新".to_owned()),
                Err(err) => self.show_toast(format!("刷新失败：{err}")),
            }
        }
        cx.notify();
    }

    fn select_all_items(&mut self, cx: &mut Context<Self>) {
        self.selected = self.items.iter().map(|item| item.id.clone()).collect();
        self.last_selected_id = self
            .items
            .last()
            .map(|item| item.id.clone())
            .unwrap_or_default();
        cx.notify();
    }

    fn selected_vault_paths(&self) -> Vec<PathBuf> {
        self.selected_ids()
            .iter()
            .filter_map(|id| {
                self.store
                    .state
                    .items
                    .iter()
                    .find(|item| &item.id == id)
                    .and_then(|item| self.store.vault_path(item))
            })
            .collect()
    }

    /// Explorer-style Ctrl+C / Ctrl+X: put the vault paths on the system
    /// clipboard as a CF_HDROP file list, optionally with the move effect.
    fn copy_selected_to_clipboard(&mut self, cut: bool, cx: &mut Context<Self>) {
        let paths = self.selected_vault_paths();
        if paths.is_empty() {
            self.show_toast("请先选中图标".to_owned());
            cx.notify();
            return;
        }
        if (self.services.clipboard_write_files)(&paths, cut) {
            self.show_toast(format!(
                "已{} {} 个图标",
                if cut { "剪切" } else { "复制" },
                paths.len()
            ));
        } else {
            self.show_toast("无法写入系统剪贴板".to_owned());
        }
        cx.notify();
    }

    /// Explorer-style Ctrl+V: import files copied / cut in Explorer (or
    /// another app) into the current category. Copy clips stay copy-only;
    /// cut clips move their sources as usual.
    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some((paths, move_files)) = (self.services.clipboard_read_files)() else {
            self.show_toast("剪贴板里没有文件".to_owned());
            cx.notify();
            return;
        };
        if paths.is_empty() {
            self.show_toast("剪贴板里没有文件".to_owned());
            cx.notify();
            return;
        }
        let data_dir = self.store.data_dir().to_path_buf();
        if paths.iter().all(|path| path.starts_with(&data_dir)) {
            self.show_toast("这些文件已经在桌匣里了".to_owned());
            cx.notify();
            return;
        }
        self.import_external_paths_with(paths, !move_files, cx);
    }

    /// Windows / Explorer keyboard conventions for icon operations.
    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.is_held {
            return;
        }
        let key = event.keystroke.key.to_ascii_lowercase();
        let modifiers = &event.keystroke.modifiers;
        if self.dialog.is_some() {
            if key == "escape" && !modifiers.control && !modifiers.alt {
                self.dialog = None;
                window.focus(&self.focus_handle, cx);
                cx.notify();
            }
            return;
        }
        if modifiers.alt {
            return;
        }
        if modifiers.control {
            if modifiers.shift {
                if key == "n" {
                    self.open_add_category_dialog(window, cx);
                }
                return;
            }
            match key.as_str() {
                "a" => self.select_all_items(cx),
                "c" => self.copy_selected_to_clipboard(false, cx),
                "x" => self.copy_selected_to_clipboard(true, cx),
                "v" => self.paste_clipboard(cx),
                _ => {}
            }
            return;
        }
        match key.as_str() {
            "f2" => {
                if let Some(id) = self.selected_ids().first().cloned() {
                    self.on_menu_command(MenuCommand::RenameItem(id), window, cx);
                } else {
                    self.show_toast("请先选中一个图标".to_owned());
                    cx.notify();
                }
            }
            "delete" => {
                if modifiers.shift {
                    self.show_toast(
                        "Shift+Delete 永久删除未启用，请用 Delete 移到回收站".to_owned(),
                    );
                    cx.notify();
                } else {
                    let ids = self.selected_ids();
                    if ids.is_empty() {
                        self.show_toast("请先选中一个图标".to_owned());
                        cx.notify();
                    } else {
                        self.on_menu_command(MenuCommand::Delete(ids), window, cx);
                    }
                }
            }
            "enter" => {
                for id in self.selected_ids() {
                    self.launch_item(&id, cx);
                }
            }
            "f5" => self.refresh_from_disk(true, cx),
            "escape" if !self.selected.is_empty() => {
                self.selected.clear();
                self.last_selected_id.clear();
                self.press = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn launch_item(&mut self, item_id: &str, cx: &mut Context<Self>) {
        let Some(item) = self
            .store
            .state
            .items
            .iter()
            .find(|item| item.id == item_id)
            .cloned()
        else {
            return;
        };
        if item.missing {
            self.show_toast(format!("图标文件已丢失：{}", item.display_name));
            cx.notify();
            return;
        }
        let Some(path) = self.store.vault_path(&item) else {
            self.show_toast(format!("图标路径无效：{}", item.display_name));
            cx.notify();
            return;
        };
        if !path.exists() {
            self.store.set_missing(&item.id, true);
            self.rebuild_items(true);
            self.show_toast(format!("文件不存在：{}", item.display_name));
            cx.notify();
            return;
        }
        // The shell call (`ShellExecuteW`) can wait for the target and pump
        // window messages meanwhile. On the UI thread that re-enters GPUI
        // while the view is borrowed, so it runs on a background worker and
        // the bookkeeping is applied when it reports back.
        let open = self.services.open_path;
        let id = item.id.clone();
        let name = item.display_name.clone();
        cx.spawn(async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move { open(&path) })
                .await;
            let _ = this.update(cx, |view, cx| view.finish_launch(&id, &name, opened, cx));
        })
        .detach();
    }

    /// Applies the outcome of the shell launch started by [`Self::launch_item`].
    fn finish_launch(
        &mut self,
        item_id: &str,
        display_name: &str,
        opened: bool,
        cx: &mut Context<Self>,
    ) {
        if opened {
            if !self.store.record_launch(item_id) {
                self.show_toast("已启动，但保存使用记录失败".to_owned());
            }
            // Favorites are ordered by launch count, so the grid may reorder.
            self.rebuild_items(true);
        } else {
            self.show_toast(format!("无法打开：{display_name}"));
        }
        cx.notify();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        self.hover_cursor = None;
        cx.notify();
    }

    fn toggle_topmost(&mut self, cx: &mut Context<Self>) {
        self.topmost = !self.topmost;
        (self.services.set_topmost)(self.topmost || self.auto_hide_force_topmost);
        if self.persist_flags_now() {
            self.show_toast(if self.topmost {
                "已置顶".to_owned()
            } else {
                "已取消置顶".to_owned()
            });
        } else {
            self.show_toast("保存窗口状态失败".to_owned());
        }
        cx.notify();
    }

    // -- context menus ------------------------------------------------------

    fn arrange_menu(category_id: &str) -> NativeMenu {
        NativeMenu::new()
            .menu(
                "按名称",
                Box::new(MenuCommand::Sort {
                    category_id: category_id.to_owned(),
                    mode: SortMode::Name,
                }),
            )
            .menu(
                "按类型",
                Box::new(MenuCommand::Sort {
                    category_id: category_id.to_owned(),
                    mode: SortMode::Type,
                }),
            )
            .menu(
                "按添加时间",
                Box::new(MenuCommand::Sort {
                    category_id: category_id.to_owned(),
                    mode: SortMode::Added,
                }),
            )
    }

    fn show_item_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids = self.selected_ids();
        let items: Vec<DockItem> = ids
            .iter()
            .filter_map(|id| {
                self.store
                    .state
                    .items
                    .iter()
                    .find(|item| &item.id == id)
                    .cloned()
            })
            .collect();
        if items.is_empty() {
            return;
        }
        window.focus(&self.focus_handle, cx);
        let mut menu = NativeMenu::new();
        if ids.len() == 1 {
            let item = &items[0];
            menu = menu
                .menu("打开", Box::new(MenuCommand::Open(item.id.clone())))
                .menu(
                    "编辑显示名称…",
                    Box::new(MenuCommand::RenameItem(item.id.clone())),
                )
                .menu(
                    "在仓库中显示",
                    Box::new(MenuCommand::ShowInVault(item.id.clone())),
                );
            if item.pinned {
                menu = menu.menu("从常用移除", Box::new(MenuCommand::Unpin(ids.clone())));
            } else {
                menu = menu.menu("固定到常用", Box::new(MenuCommand::Pin(ids.clone())));
            }
            if item.source_retained {
                menu = menu.menu_with_disabled(
                    "桌面原图标仍保留（当前为副本）",
                    true,
                    Box::new(MenuCommand::Noop),
                );
            }
            menu = menu.separator();
        } else {
            if items.iter().any(|item| item.pinned) {
                menu = menu.menu("从常用移除", Box::new(MenuCommand::Unpin(ids.clone())));
            }
            if items.iter().any(|item| !item.pinned) {
                menu = menu.menu("固定到常用", Box::new(MenuCommand::Pin(ids.clone())));
            }
            menu = menu.separator();
        }
        let mut move_menu = NativeMenu::new();
        for category in &self.store.state.categories {
            let (label, disabled) = if category.id == "favorites" {
                (
                    "常用（固定）".to_owned(),
                    items.iter().all(|item| item.pinned),
                )
            } else {
                (
                    category.name.clone(),
                    items.iter().all(|item| item.category_id == category.id),
                )
            };
            move_menu = move_menu.menu_with_disabled(
                label,
                disabled,
                Box::new(MenuCommand::MoveTo {
                    ids: ids.clone(),
                    category_id: category.id.clone(),
                }),
            );
        }
        menu = menu
            .submenu("移动到分类", move_menu)
            .menu(
                format!("移出到桌面（{}）", ids.len()),
                Box::new(MenuCommand::Export(ids.clone())),
            )
            .menu(
                format!("删除到回收站（{}）", ids.len()),
                Box::new(MenuCommand::Delete(ids.clone())),
            );
        menu.show(position, window, cx);
    }

    fn show_grid_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let arrange = Self::arrange_menu(&self.current_category_id);
        window.focus(&self.focus_handle, cx);
        NativeMenu::new()
            .submenu("自动排列", arrange)
            .separator()
            .menu("图标大小跟随桌面", Box::new(MenuCommand::ResetIconSize))
            .show(position, window, cx);
    }

    fn show_category_menu(
        &mut self,
        category_id: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.store.state.category(category_id).is_none() {
            return;
        }
        window.focus(&self.focus_handle, cx);
        if is_virtual_category(category_id) {
            NativeMenu::new()
                .menu_with_disabled("按使用频率自动排序", true, Box::new(MenuCommand::Noop))
                .show(position, window, cx);
            return;
        }
        let arrange = Self::arrange_menu(category_id);
        let can_delete = self.store.state.categories.len() > 1;
        NativeMenu::new()
            .menu(
                "重命名分类…",
                Box::new(MenuCommand::RenameCategory(category_id.to_owned())),
            )
            .menu(
                "更改颜色…",
                Box::new(MenuCommand::ChangeCategoryColor(category_id.to_owned())),
            )
            .submenu("自动排列", arrange)
            .menu(
                "向左移动",
                Box::new(MenuCommand::MoveCategory {
                    category_id: category_id.to_owned(),
                    delta: -1,
                }),
            )
            .menu(
                "向右移动",
                Box::new(MenuCommand::MoveCategory {
                    category_id: category_id.to_owned(),
                    delta: 1,
                }),
            )
            .separator()
            .menu_with_disabled(
                "删除分类…",
                !can_delete,
                Box::new(MenuCommand::DeleteCategory(category_id.to_owned())),
            )
            .show(position, window, cx);
    }

    // -- dialogs ------------------------------------------------------------

    fn open_prompt(
        &mut self,
        kind: PromptKind,
        initial: String,
        placeholder: &'static str,
        color_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(initial)
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.confirm_dialog(window, cx);
                }
            },
        );
        self.dialog = Some(Dialog::Prompt {
            kind,
            input: input.clone(),
            color_index,
            _subscription: subscription,
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    fn open_add_category_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let color_index = self.store.state.categories.len() % CATEGORY_COLORS.len();
        self.open_prompt(
            PromptKind::AddCategory,
            String::new(),
            "分类名称",
            color_index,
            window,
            cx,
        );
    }

    fn set_dialog_color(&mut self, index: usize, cx: &mut Context<Self>) {
        match &mut self.dialog {
            Some(Dialog::Prompt {
                kind: PromptKind::AddCategory,
                color_index,
                ..
            })
            | Some(Dialog::ColorCategory { color_index, .. }) => {
                *color_index = index % CATEGORY_COLORS.len();
            }
            _ => {}
        }
        cx.notify();
    }

    fn set_dialog_target(&mut self, target: &str, cx: &mut Context<Self>) {
        if let Some(Dialog::DeleteCategory { target_id, .. }) = &mut self.dialog {
            *target_id = target.to_owned();
        }
        cx.notify();
    }

    fn confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        match dialog {
            Dialog::Prompt {
                kind,
                input,
                color_index,
                ..
            } => {
                let value = input.read(cx).value().to_string();
                match kind {
                    PromptKind::RenameItem { id } => {
                        let result = {
                            let env = self.services.vault_env.as_ref();
                            let mut vault = Vault::new(&mut self.store, env);
                            vault.rename_item(&id, value.trim())
                        };
                        match result {
                            Ok(()) => self.rebuild_items(false),
                            Err(err) => self.show_toast(err.to_string()),
                        }
                    }
                    PromptKind::RenameCategory { id } => {
                        let result = {
                            let env = self.services.vault_env.as_ref();
                            let mut vault = Vault::new(&mut self.store, env);
                            vault.rename_category(&id, value.trim())
                        };
                        if let Err(err) = result {
                            self.show_toast(err.to_string());
                        }
                    }
                    PromptKind::AddCategory => {
                        let color =
                            format_hex_color(CATEGORY_COLORS[color_index % CATEGORY_COLORS.len()]);
                        let result = {
                            let env = self.services.vault_env.as_ref();
                            let mut vault = Vault::new(&mut self.store, env);
                            vault.add_category(value.trim(), &color)
                        };
                        match result {
                            Ok(category) => {
                                self.current_category_id = category.id;
                                self.selected.clear();
                                self.last_selected_id.clear();
                                self.rebuild_items(true);
                            }
                            Err(err) => self.show_toast(err.to_string()),
                        }
                    }
                }
            }
            Dialog::ColorCategory {
                category_id,
                color_index,
            } => {
                let color = format_hex_color(CATEGORY_COLORS[color_index % CATEGORY_COLORS.len()]);
                let result = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.set_category_color(&category_id, &color)
                };
                if let Err(err) = result {
                    self.show_toast(err.to_string());
                }
            }
            Dialog::DeleteCategory {
                category_id,
                target_id,
            } => {
                let result = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.delete_category(&category_id, &target_id)
                };
                match result {
                    Ok(()) => {
                        self.current_category_id = target_id;
                        self.selected.clear();
                        self.last_selected_id.clear();
                        self.rebuild_items(true);
                    }
                    Err(err) => self.show_toast(err.to_string()),
                }
            }
            Dialog::DeleteItems { ids } => {
                let (deleted, failed) = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.delete_to_recycle_bin(&ids)
                };
                self.selected.clear();
                self.last_selected_id.clear();
                self.rebuild_items(false);
                if let Some(first) = failed.first() {
                    self.show_toast(format!("已删除 {} 个；{}", deleted.len(), first.message));
                } else {
                    self.show_toast(format!("已删除 {} 个图标到回收站", deleted.len()));
                }
            }
            Dialog::CloseChoice => {}
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    // -- menu command dispatch ----------------------------------------------

    fn on_menu_command(
        &mut self,
        command: MenuCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            MenuCommand::Open(id) => self.launch_item(&id, cx),
            MenuCommand::RenameItem(id) => {
                if let Some(item) = self
                    .store
                    .state
                    .items
                    .iter()
                    .find(|item| item.id == id)
                    .cloned()
                {
                    self.open_prompt(
                        PromptKind::RenameItem { id },
                        item.display_name,
                        "显示名称",
                        0,
                        window,
                        cx,
                    );
                }
            }
            MenuCommand::ShowInVault(id) => {
                if let Some(item) = self.store.state.items.iter().find(|item| item.id == id)
                    && let Some(path) = self.store.vault_path(item)
                {
                    (self.services.show_in_explorer)(&path);
                }
            }
            MenuCommand::Pin(ids) => {
                let result = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.move_items_to_category(&ids, "favorites")
                };
                if let Err(err) = result {
                    self.show_toast(err.to_string());
                } else {
                    self.rebuild_items(true);
                    self.show_toast("已固定到常用".to_owned());
                }
            }
            MenuCommand::Unpin(ids) => {
                let result = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.unpin_items(&ids)
                };
                if let Err(err) = result {
                    self.show_toast(err.to_string());
                } else {
                    self.rebuild_items(true);
                    self.show_toast("已从常用移除".to_owned());
                }
            }
            MenuCommand::MoveTo { ids, category_id } => {
                let result = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.move_items_to_category(&ids, &category_id)
                };
                if let Err(err) = result {
                    self.show_toast(err.to_string());
                } else {
                    self.selected.clear();
                    self.last_selected_id.clear();
                    self.rebuild_items(true);
                }
            }
            MenuCommand::Export(ids) => {
                let Some(destination) = self.services.vault_env.desktop_dirs().into_iter().next()
                else {
                    self.show_toast("找不到桌面目录".to_owned());
                    cx.notify();
                    return;
                };
                let result = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.move_items_to(&ids, &destination, false, true)
                };
                match result {
                    Ok(export) => {
                        self.rebuild_items(false);
                        if let Some(first) = export.failed.first() {
                            self.show_toast(format!("移出失败：{}", first.message));
                        } else {
                            self.show_toast(format!("已移出 {} 个图标到桌面", export.moved.len()));
                        }
                    }
                    Err(err) => self.show_toast(err.to_string()),
                }
            }
            MenuCommand::Delete(ids) => {
                self.dialog = Some(Dialog::DeleteItems { ids });
                cx.notify();
                return;
            }
            MenuCommand::Sort { category_id, mode } => {
                let result = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.sort_category(&category_id, mode)
                };
                match result {
                    Ok(()) => {
                        if category_id == self.current_category_id {
                            self.rebuild_items(true);
                        }
                        self.show_toast(format!("已按{}自动排列", mode.label()));
                    }
                    Err(err) => self.show_toast(err.to_string()),
                }
            }
            MenuCommand::MoveCategory { category_id, delta } => {
                let result = {
                    let env = self.services.vault_env.as_ref();
                    let mut vault = Vault::new(&mut self.store, env);
                    vault.move_category(&category_id, delta)
                };
                if let Err(err) = result {
                    self.show_toast(err.to_string());
                }
            }
            MenuCommand::RenameCategory(id) => {
                if let Some(category) = self.store.state.category(&id).cloned() {
                    self.open_prompt(
                        PromptKind::RenameCategory { id },
                        category.name,
                        "分类名称",
                        0,
                        window,
                        cx,
                    );
                }
            }
            MenuCommand::ChangeCategoryColor(id) => {
                if let Some(category) = self.store.state.category(&id) {
                    let color_index = CATEGORY_COLORS
                        .iter()
                        .position(|color| {
                            format_hex_color(*color).eq_ignore_ascii_case(&category.color)
                        })
                        .unwrap_or(0);
                    self.dialog = Some(Dialog::ColorCategory {
                        category_id: id,
                        color_index,
                    });
                }
            }
            MenuCommand::DeleteCategory(id) => {
                let Some(target_id) = self
                    .store
                    .state
                    .categories
                    .iter()
                    .find(|category| category.id != id && !is_virtual_category(&category.id))
                    .map(|category| category.id.clone())
                else {
                    self.show_toast("至少需要保留一个分类".to_owned());
                    cx.notify();
                    return;
                };
                self.dialog = Some(Dialog::DeleteCategory {
                    category_id: id,
                    target_id,
                });
            }
            MenuCommand::ResetIconSize => {
                self.follow_desktop_icon_size(cx);
            }
            MenuCommand::Noop => {}
        }
        cx.notify();
    }

    fn open_close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::CloseChoice);
        cx.notify();
    }

    fn settings_snapshot(&self) -> SettingsSnapshot {
        SettingsSnapshot {
            topmost: self.topmost,
            auto_hide: self.auto_hide_enabled,
            autostart: self.autostart,
            favorites_limit: self.store.state.favorites_limit as i64,
            icon_px: self.icon_px().round() as i32,
            glass_opacity: self.glass_opacity,
            transparency_enabled: (self.services.transparency_enabled)(),
        }
    }

    fn sync_settings_snapshot(&mut self) {
        let snapshot = self.settings_snapshot();
        let mut shared = self.settings_shared.borrow_mut();
        if shared.snapshot != snapshot {
            shared.snapshot = snapshot;
        }
    }

    fn pump_settings_commands(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let commands: Vec<SettingsCommand> = {
            let mut shared = self.settings_shared.borrow_mut();
            std::mem::take(&mut shared.commands)
        };
        if commands.is_empty() {
            return false;
        }
        for command in commands {
            match command {
                SettingsCommand::ToggleTopmost => self.toggle_topmost(cx),
                SettingsCommand::ToggleAutoHide => {
                    self.set_auto_hide_enabled(!self.auto_hide_enabled, cx)
                }
                SettingsCommand::ToggleAutostart => self.toggle_autostart(cx),
                SettingsCommand::SetFavoritesLimit(limit) => self.set_favorites_limit(limit, cx),
                SettingsCommand::StepIconSize(step) => self.step_icon_size(step, cx),
                SettingsCommand::FollowDesktopIconSize => self.follow_desktop_icon_size(cx),
                SettingsCommand::SetGlassOpacity(value) => self.set_glass_opacity(value, cx),
                SettingsCommand::OpenDataDir => {
                    let dir = self.store.data_dir().to_path_buf();
                    (self.services.show_in_explorer)(&dir);
                }
                SettingsCommand::OpenTransparencySettings => {
                    (self.services.open_transparency_settings)()
                }
            }
        }
        self.sync_settings_snapshot();
        true
    }

    fn open_settings_window(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_shared.borrow().open {
            let handle = self.settings_shared.borrow().window_handle;
            if let Some(handle) = handle {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            }
            return;
        }
        self.sync_settings_snapshot();
        {
            let mut shared = self.settings_shared.borrow_mut();
            shared.open = true;
            shared.close_requested = false;
        }

        let (area_x, area_y, area_w, area_h) = cx
            .displays()
            .first()
            .map(|display| {
                let bounds = display.visible_bounds();
                (
                    bounds.origin.x.as_f32(),
                    bounds.origin.y.as_f32(),
                    bounds.size.width.as_f32(),
                    bounds.size.height.as_f32(),
                )
            })
            .unwrap_or((0.0, 0.0, 1920.0, 1080.0));
        let popup_width = 520.0;
        let popup_height = 620.0;
        let popup_bounds = Bounds {
            origin: point(
                px(area_x + (area_w - popup_width) / 2.0),
                px(area_y + (area_h - popup_height) / 2.0),
            ),
            size: size(px(popup_width), px(popup_height)),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(popup_bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("设置 — 桌匣 DeskNest".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            app_id: Some("desknest.settings".into()),
            window_background: WindowBackgroundAppearance::MicaBackdrop,
            is_resizable: false,
            is_minimizable: false,
            is_movable: true,
            ..Default::default()
        };
        let shared = self.settings_shared.clone();
        let view_shared = shared.clone();
        let setup_window = self.services.setup_secondary_window;
        gpui_kit::open_window(options, cx, move |window, cx| {
            setup_window(window);
            window.set_window_title("设置 — 桌匣 DeskNest");
            shared.borrow_mut().window_handle = Some(window.window_handle());
            cx.new(move |cx| SettingsView::new(view_shared, window, cx))
        })
        .detach_and_log_err(cx);
    }

    fn set_icon_size_and_reset(&mut self, next: i32, toast: String, cx: &mut Context<Self>) {
        self.icon_size_stored = next;
        self.saved_grid_offset = point(px(0.), px(0.));
        self.grid_scroll.set_offset(point(px(0.), px(0.)));
        self.springs = vec![Spring::default(); self.items.len()];
        self.animating = false;
        self.hover_cursor = None;
        if !self.persist_flags_now() {
            self.show_toast("保存窗口状态失败".to_owned());
        } else if !toast.is_empty() {
            self.show_toast(toast);
        }
        cx.notify();
    }

    fn step_icon_size(&mut self, step: i32, cx: &mut Context<Self>) {
        let next = zoom_icon_size(self.icon_size_stored, self.services.desktop_icon_size, step);
        if next == self.icon_size_stored {
            return;
        }
        self.set_icon_size_and_reset(next, format!("图标大小 {next}px"), cx);
    }

    fn follow_desktop_icon_size(&mut self, cx: &mut Context<Self>) {
        let icon = effective_icon_size(0, self.services.desktop_icon_size);
        self.set_icon_size_and_reset(0, format!("图标大小已跟随桌面：{icon}px"), cx);
    }

    fn set_glass_opacity(&mut self, value: i32, cx: &mut Context<Self>) {
        let next = value.clamp(GLASS_OPACITY_MIN, GLASS_OPACITY_MAX);
        if next == self.glass_opacity {
            return;
        }
        self.glass_opacity = next;
        cx.notify();
    }

    fn toggle_fold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let width = window.bounds().size.width;
        if self.folding {
            self.folding = false;
            (self.services.set_fold_height)(None);
            let height = self.expanded_height.max(WINDOW_MIN_HEIGHT as f32);
            window.resize(size(width, px(height)));
        } else {
            self.expanded_height = window
                .bounds()
                .size
                .height
                .as_f32()
                .max(WINDOW_MIN_HEIGHT as f32);
            self.folding = true;
            self.hover_cursor = None;
            self.animating = false;
            (self.services.set_fold_height)(Some(TITLEBAR_HEIGHT));
            window.resize(size(width, px(TITLEBAR_HEIGHT)));
        }
        cx.notify();
    }

    fn select_phase(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.last_frame = Instant::now();
        self.pomodoro.select(phase);
        self.sync_accent(cx);
        cx.notify();
    }

    fn toggle_pomodoro(&mut self, cx: &mut Context<Self>) {
        self.last_frame = Instant::now();
        self.pomodoro.toggle();
        self.sync_accent(cx);
        cx.notify();
    }

    fn reset_pomodoro(&mut self, cx: &mut Context<Self>) {
        self.last_frame = Instant::now();
        self.pomodoro.reset();
        self.sync_accent(cx);
        cx.notify();
    }

    fn skip_pomodoro(&mut self, cx: &mut Context<Self>) {
        self.last_frame = Instant::now();
        self.pomodoro.skip();
        self.sync_accent(cx);
        cx.notify();
    }

    // -- rendering ---------------------------------------------------------

    fn render_titlebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let collapsed = self.sidebar_collapsed;
        let folding = self.folding;
        let topmost = self.topmost;
        let title: SharedString = self
            .store
            .state
            .category(&self.current_category_id)
            .map(|category| category.name.clone())
            .unwrap_or_default()
            .into();
        let count = format!("{} 个图标", self.items.len());
        let mono = cx.theme().mono_font_family.clone();
        let logo_path = self.services.icon_base.join("icon.png");

        let sidebar_icon = if collapsed {
            IconName::ChevronRight
        } else {
            IconName::ChevronLeft
        };
        let sidebar_color = if collapsed {
            hex(ACCENT)
        } else {
            hex(TEXT_SECONDARY)
        };
        let sidebar_tip = if collapsed {
            "展开侧栏"
        } else {
            "收起侧栏"
        };

        let pin_color = if topmost {
            hex(ACCENT)
        } else {
            hex(TEXT_SECONDARY)
        };
        let fold_icon = if folding {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        };
        let fold_color = if folding {
            hex(DANGER)
        } else {
            hex(TEXT_SECONDARY)
        };
        let fold_tip = if folding {
            "展开桌匣"
        } else {
            "折叠桌匣"
        };

        let clock_pill = div()
            .h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .px(px(8.))
            .mr(px(2.))
            .rounded(px(8.))
            .bg(white_alpha(0.045))
            .border_1()
            .border_color(white_alpha(0.06))
            .child(
                Icon::new(IconName::Clock)
                    .with_size(px(13.))
                    .text_color(hex(ACCENT)),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(relative(1.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_family(mono)
                    .text_color(hex(TEXT_PRIMARY))
                    .whitespace_nowrap()
                    .child(self.now.time_text()),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(relative(1.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hex(TEXT_SECONDARY))
                    .whitespace_nowrap()
                    .child(self.now.short_date_text()),
            );

        div()
            .relative()
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(hex(TITLEBAR_BG).opacity(self.glass_titlebar()))
            .border_b_1()
            .border_color(white_alpha(0.11))
            .child(
                // Dragging the empty title bar moves the window. Buttons are
                // painted after this layer and occlude it, so they stay
                // clickable.
                div()
                    .id("titlebar-drag")
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .size_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .relative()
                    .size_full()
                    .h_flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(12.))
                    .pr(px(8.))
                    .pt(px(6.))
                    .pb(px(6.))
                    .child(title_button(
                        "btn-sidebar",
                        sidebar_icon,
                        15.0,
                        sidebar_color,
                        collapsed,
                        sidebar_tip,
                        cx.listener(|this, _: &ClickEvent, _window, cx| this.toggle_sidebar(cx)),
                    ))
                    .child(div().w(px(2.)).flex_shrink_0())
                    .child(
                        img(logo_path)
                            .size(px(18.))
                            .flex_shrink_0()
                            .with_fallback(|| {
                                Icon::new(IconName::AppWindow)
                                    .with_size(px(18.))
                                    .text_color(hex(TEXT_PRIMARY))
                                    .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .flex_shrink(1.0)
                            .text_size(px(14.))
                            .line_height(relative(1.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hex(TEXT_PRIMARY))
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .line_height(relative(1.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(hex(TEXT_SECONDARY))
                            .whitespace_nowrap()
                            .child(count),
                    )
                    .child(div().flex_1().min_w(px(0.)))
                    .child(clock_pill)
                    .child(title_button(
                        "btn-pin",
                        IconName::Pin,
                        16.0,
                        pin_color,
                        topmost,
                        "始终置顶",
                        cx.listener(|this, _: &ClickEvent, _window, cx| this.toggle_topmost(cx)),
                    ))
                    .child(title_button(
                        "btn-minimize",
                        IconName::Minus,
                        16.0,
                        hex(TEXT_SECONDARY),
                        false,
                        "最小化",
                        cx.listener(|_this, _: &ClickEvent, window, _cx| {
                            window.minimize_window();
                        }),
                    ))
                    .child(title_button(
                        "btn-fold",
                        fold_icon,
                        16.0,
                        fold_color,
                        folding,
                        fold_tip,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.toggle_fold(window, cx)
                        }),
                    ))
                    .child(title_button(
                        "btn-settings",
                        IconName::Settings,
                        16.0,
                        hex(TEXT_SECONDARY),
                        false,
                        "设置",
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_settings_window(window, cx)
                        }),
                    ))
                    .child(title_button(
                        "btn-close",
                        IconName::X,
                        16.0,
                        hex(TEXT_SECONDARY),
                        false,
                        "关闭桌匣",
                        cx.listener(|this, _: &ClickEvent, _window, cx| this.open_close_dialog(cx)),
                    )),
            )
            .into_any_element()
    }

    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut body = div()
            .h_flex()
            .flex_1()
            .w_full()
            .min_h(px(0.))
            .overflow_hidden();
        if !self.sidebar_collapsed {
            body = body.child(self.render_sidebar(window, cx));
        }
        body = body.child(self.render_grid(window, cx));
        body = body.child(self.render_pomodoro(cx));
        body.into_any_element()
    }

    fn render_sidebar(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for category in &self.store.state.categories {
            let selected = category.id == self.current_category_id;
            let id = category.id.clone();
            let click_id = id.clone();
            let menu_id = id.clone();
            let glyph_color = if selected {
                hex(TEXT_PRIMARY)
            } else {
                hex(category_display_color(&category.id, &category.color))
            };
            let name_color = if selected {
                hex(TEXT_PRIMARY)
            } else {
                hex(TEXT_CATEGORY)
            };
            let count = self.store.state.count_for_category(&category.id);
            rows.push(
                div()
                    .id(SharedString::from(format!("cat-{id}")))
                    .occlude()
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                        this.queue_external_drop(paths.paths().to_vec(), cx);
                    }))
                    .cursor_pointer()
                    .h(px(38.))
                    .flex_shrink_0()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(9.))
                    .rounded(px(8.))
                    .bg(if selected {
                        hex(ACCENT).opacity(0.17)
                    } else {
                        transparent()
                    })
                    .when(!selected, |this| {
                        this.hover(|style| style.bg(white_alpha(0.055)))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.select_category(&click_id, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.show_category_menu(&menu_id, event.position, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        Icon::new(category_glyph(&id))
                            .with_size(px(18.))
                            .text_color(glyph_color),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(14.))
                            .line_height(relative(1.15))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(name_color)
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(category.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(13.))
                            .line_height(relative(1.15))
                            .text_color(hex(TEXT_SECONDARY))
                            .child(count.to_string()),
                    )
                    .into_any_element(),
            );
        }

        rows.push(
            div()
                .id("cat-add")
                .occlude()
                .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                    this.queue_external_drop(paths.paths().to_vec(), cx);
                }))
                .cursor_pointer()
                .h(px(38.))
                .flex_shrink_0()
                .h_flex()
                .items_center()
                .pl(px(9.))
                .rounded(px(8.))
                .border_1()
                .border_color(transparent())
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(hex(TEXT_TERTIARY))
                .hover(|style| {
                    style
                        .bg(white_alpha(0.055))
                        .text_color(hex(TEXT_PRIMARY))
                        .border_color(white_alpha(0.045))
                })
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_add_category_dialog(window, cx);
                }))
                .tooltip(|window, cx| Tooltip::new("新建分类").build(window, cx))
                .child("＋  新建分类")
                .into_any_element(),
        );

        div()
            .relative()
            .h_full()
            .w(px(self.sidebar_width as f32))
            .flex_shrink_0()
            .bg(hex(SIDEBAR_BG).opacity(self.glass_sidebar()))
            .border_r_1()
            .border_color(white_alpha(0.065))
            .overflow_hidden()
            .child(
                div()
                    .id("category-list")
                    .size_full()
                    .v_flex()
                    .pt(px(12.))
                    .pb(px(10.))
                    .px(px(8.))
                    .gap(px(2.))
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.category_scroll)
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .line_height(relative(1.15))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hex(TEXT_TERTIARY))
                            .px(px(9.))
                            .pt(px(2.))
                            .pb(px(5.))
                            .child("分类"),
                    )
                    .children(rows),
            )
            .child(
                Scrollbar::vertical(&self.category_scroll)
                    .id("category-scrollbar")
                    .mode(ScrollbarMode::Scrolling)
                    .styles(|styles| {
                        styles
                            .track(|track| track.bg(transparent()))
                            .thumb(|thumb| thumb.bg(white_alpha(0.14)))
                            .thumb_hover(|thumb| thumb.bg(white_alpha(0.28)))
                            .thumb_active(|thumb| thumb.bg(white_alpha(0.36)))
                    }),
            )
            .into_any_element()
    }

    fn render_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let icon_px = self.icon_px();
        let metrics = tile_metrics(icon_px);
        let mut avail_width = self.grid_scroll.bounds().size.width.as_f32();
        if avail_width <= 0.0 {
            // First frame: no painted bounds yet, estimate from the viewport.
            let viewport_width = window.viewport_size().width.as_f32();
            let sidebar = if self.sidebar_collapsed {
                0.0
            } else {
                self.sidebar_width as f32
            };
            avail_width =
                (viewport_width - sidebar - POMODORO_PANEL_WIDTH).max(metrics.width + 16.0);
        }
        let cols = grid_columns(avail_width, metrics.width).max(1);
        let rows = self.items.len().div_ceil(cols).max(1);
        let content_height = grid_content_height(rows, metrics.height);
        self.layout_cols = cols;

        // Magnified tiles paint in ascending scale so the largest stays on top.
        let mut order: Vec<usize> = (0..self.items.len()).collect();
        order.sort_by(|&a, &b| {
            let sa = self.springs.get(a).map(|s| s.scale).unwrap_or(1.0);
            let sb = self.springs.get(b).map(|s| s.scale).unwrap_or(1.0);
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut tiles: Vec<AnyElement> = Vec::with_capacity(self.items.len());
        for index in order {
            let item = &self.items[index];
            let spring = self.springs.get(index).copied().unwrap_or_default();
            let scale = spring.scale.clamp(1.0, MAX_HOVER_SCALE);
            let hovered = scale > 1.001;
            let (x, y) = tile_origin(index, cols, metrics.width, metrics.height);
            let icon = icon_px * scale;
            let icon_left = (metrics.width - icon) / 2.0;
            let icon_top = metrics.icon_bottom - icon;
            let missing = item.missing;
            let pinned = item.pinned;
            let retained = item.source_retained;
            let selected = self.selected.contains(&item.id);
            let label = item.display_name.clone();
            let down_id = item.id.clone();
            let up_id = item.id.clone();
            let menu_id = item.id.clone();
            let path = self.icon_paths.get(index).cloned().flatten();

            let icon_element: AnyElement = match path {
                Some(path) => img(path)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(move || {
                        Icon::new(IconName::AppWindow)
                            .with_size(px((icon * 0.6).max(12.)))
                            .text_color(hex(TEXT_SECONDARY))
                            .into_any_element()
                    })
                    .into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(IconName::AppWindow)
                            .with_size(px((icon * 0.6).max(12.)))
                            .text_color(hex(TEXT_SECONDARY)),
                    )
                    .into_any_element(),
            };

            let missing_overlay = div()
                .absolute()
                .left(px(icon_left))
                .top(px(icon_top))
                .size(px(icon))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .left(px(0.))
                        .size_full()
                        .rounded(px(8.))
                        .bg(hex(0x0A0E14).opacity(150.0 / 255.0)),
                )
                .child(
                    Icon::new(IconName::CircleSlash)
                        .with_size(px(icon * 0.5))
                        .text_color(hex(DANGER)),
                );

            let pin_dot = div()
                .absolute()
                .left(px(11.))
                .top(px(12.))
                .size(px(8.))
                .rounded_full()
                .bg(hex(ACCENT).opacity(235.0 / 255.0))
                .border_1()
                .border_color(white_alpha(90.0 / 255.0));

            let retained_badge = div()
                .absolute()
                .left(px(metrics.width - 27.0))
                .top(px(13.))
                .size(px(18.))
                .rounded_full()
                .bg(hex(ACCENT).opacity(210.0 / 255.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .text_color(hex(0x0B1A2A))
                .child("C");

            tiles.push(
                div()
                    .id(SharedString::from(format!("tile-{}", item.id)))
                    .cursor_pointer()
                    // Hover magnification/selection children make this tile
                    // its own hover layer; keep the external-drop target here
                    // as well as on the grid so a file can be dropped on an
                    // existing icon.
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                        this.queue_external_drop(paths.paths().to_vec(), cx);
                    }))
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(metrics.width))
                    .h(px(metrics.height))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.on_tile_primary_down(&down_id, event, window, cx);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseUpEvent, _window, cx| {
                            this.on_tile_primary_up(&up_id, event, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.on_tile_secondary_down(&menu_id, event, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(4.))
                            .top(px(4.))
                            .w(px(metrics.width - 8.0))
                            .h(px(metrics.height - 8.0))
                            .rounded(px(13.))
                            .bg(if selected {
                                hex(ACCENT).opacity(42.0 / 255.0)
                            } else if hovered {
                                white_alpha(12.0 / 255.0)
                            } else {
                                transparent()
                            }),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(icon_left))
                            .top(px(icon_top))
                            .size(px(icon))
                            .child(icon_element),
                    )
                    .when(missing, |this| this.child(missing_overlay))
                    .when(pinned, |this| this.child(pin_dot))
                    .when(retained, |this| this.child(retained_badge))
                    .child(
                        div()
                            .absolute()
                            .left(px(6.))
                            .top(px(metrics.label_top))
                            .w(px(metrics.width - 12.0))
                            .text_center()
                            .text_size(px(14.))
                            .line_height(relative(1.15))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(if missing {
                                hex(DANGER)
                            } else {
                                hex(TEXT_PRIMARY)
                            })
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(label),
                    )
                    .into_any_element(),
            );
        }

        div()
            .id("dock-region")
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .overflow_hidden()
            .block_mouse_except_scroll()
            // The dock region blocks mouse look-through for its children, so a
            // drop listener on the root alone would never be hovered here.
            // Keep the external-file drop target on this blocking hitbox too.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.queue_external_drop(paths.paths().to_vec(), cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.on_grid_mouse_move(event, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.show_grid_menu(event.position, window, cx);
                }),
            )
            .child(
                div()
                    .id("dock-grid")
                    .size_full()
                    .relative()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.grid_scroll)
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                        this.on_grid_scroll(event, window, cx);
                    }))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(content_height))
                            .children(tiles),
                    ),
            )
            .child(
                Scrollbar::vertical(&self.grid_scroll)
                    .id("dock-grid-scrollbar")
                    .mode(ScrollbarMode::Scrolling)
                    .styles(|styles| {
                        styles
                            .track(|track| track.bg(transparent()))
                            .thumb(|thumb| thumb.bg(white_alpha(0.16)))
                            .thumb_hover(|thumb| thumb.bg(hex(ACCENT).opacity(0.32)))
                            .thumb_active(|thumb| thumb.bg(hex(ACCENT).opacity(0.45)))
                    }),
            )
            .into_any_element()
    }

    fn render_phase_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(2.))
            .children(Phase::ALL.map(|phase| {
                let tint = accent_for(phase);
                let tab = Button::new(phase_tab_id(phase))
                    .small()
                    .label(phase.label())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.select_phase(phase, cx);
                    }));
                if self.pomodoro.phase() == phase {
                    tab.selected(true).custom(
                        ButtonCustomVariant::new(cx)
                            .color(tint)
                            .foreground(tint)
                            .hover(tint.opacity(0.28))
                            .hover_foreground(tint)
                            .active(tint.opacity(0.24)),
                    )
                } else {
                    tab.ghost()
                }
                .into_any_element()
            }))
            .into_any_element()
    }

    fn render_pomodoro(&self, cx: &mut Context<Self>) -> AnyElement {
        let pomodoro = &self.pomodoro;
        let phase = pomodoro.phase();
        let accent = accent_for(phase);
        let running = pomodoro.is_running();
        let started = pomodoro.is_started();
        let notice = pomodoro.notice();
        let mono = cx.theme().mono_font_family.clone();

        let status = if running {
            if phase.is_break() {
                "休息中"
            } else {
                "专注中"
            }
        } else if notice.is_some() {
            "阶段完成"
        } else if started {
            "已暂停"
        } else {
            "准备开始"
        };
        let toggle_label = if running {
            "暂停"
        } else if started {
            "继续"
        } else {
            "开始"
        };
        let toggle_icon = if running {
            IconName::Pause
        } else {
            IconName::Play
        };

        let header = div()
            .h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .child(
                Icon::new(IconName::AlarmClock)
                    .with_size(px(15.))
                    .text_color(accent),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(13.))
                    .line_height(relative(1.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hex(TEXT_PRIMARY))
                    .whitespace_nowrap()
                    .child("番茄闹钟"),
            )
            .child(div().flex_1().min_w(px(0.)))
            .child(self.render_phase_tabs(cx));

        let ring_row = div()
            .h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap(px(10.))
            .child(
                ProgressCircle::new("pomodoro-ring")
                    .value(pomodoro.progress())
                    .color(accent)
                    .with_size(px(128.))
                    .child(
                        div()
                            .v_flex()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(relative(1.05))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .font_family(mono)
                                    .text_color(hex(TEXT_PRIMARY))
                                    .whitespace_nowrap()
                                    .child(pomodoro.time_text()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(relative(1.2))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(accent)
                                    .whitespace_nowrap()
                                    .child(status),
                            ),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(5.))
                    .child(
                        Button::new("pomodoro-toggle")
                            .primary()
                            .small()
                            .w_full()
                            .icon(toggle_icon)
                            .label(toggle_label)
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.toggle_pomodoro(cx);
                            })),
                    )
                    .child(
                        Button::new("pomodoro-reset")
                            .secondary()
                            .small()
                            .w_full()
                            .icon(IconName::RotateCcw)
                            .label("重置")
                            .disabled(!running && !started && notice.is_none())
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.reset_pomodoro(cx);
                            })),
                    )
                    .child(
                        Button::new("pomodoro-skip")
                            .ghost()
                            .small()
                            .w_full()
                            .icon(IconName::SkipForward)
                            .label("跳过")
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.skip_pomodoro(cx);
                            })),
                    ),
            );

        let footer: AnyElement = match notice {
            Some(finished) => {
                let next = finished.next;
                let next_accent = accent_for(next);
                div()
                    .v_flex()
                    .w_full()
                    .flex_shrink_0()
                    .gap(px(2.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(next_accent.opacity(0.10))
                    .border_1()
                    .border_color(next_accent.opacity(0.35))
                    .child(
                        div()
                            .h_flex()
                            .items_start()
                            .gap(px(6.))
                            .child(
                                Icon::new(IconName::CircleCheck)
                                    .with_size(px(14.))
                                    .text_color(next_accent),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(12.))
                                    .line_height(relative(1.3))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(hex(TEXT_PRIMARY))
                                    .child(finished.message()),
                            ),
                    )
                    .child(
                        div()
                            .pl(px(20.))
                            .text_size(px(11.))
                            .line_height(relative(1.3))
                            .text_color(hex(TEXT_SECONDARY))
                            .child(format!(
                                "下一阶段：{} {} · 点击「开始」继续",
                                next.label(),
                                format_mm_ss(next.duration_secs())
                            )),
                    )
                    .into_any_element()
            }
            None => {
                let next = pomodoro.next_phase();
                let cycle_done = pomodoro.cycle_done();
                div()
                    .v_flex()
                    .w_full()
                    .flex_shrink_0()
                    .gap(px(4.))
                    .px(px(2.))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(relative(1.2))
                                    .text_color(hex(TEXT_SECONDARY))
                                    .child(format!(
                                        "已完成 {} 个 · 专注 {} 分钟",
                                        pomodoro.focus_done(),
                                        pomodoro.focus_minutes()
                                    )),
                            )
                            .child(div().h_flex().items_center().gap(px(5.)).children(
                                (0..FOCUS_PER_CYCLE).map(|index| {
                                    div().size(px(7.)).rounded_full().bg(if index < cycle_done {
                                        accent
                                    } else {
                                        white_alpha(0.14)
                                    })
                                }),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(relative(1.2))
                            .text_color(hex(TEXT_TERTIARY))
                            .child(format!(
                                "下一阶段：{} {}",
                                next.label(),
                                format_mm_ss(next.duration_secs())
                            )),
                    )
                    .into_any_element()
            }
        };

        div()
            .h_full()
            .w(px(POMODORO_PANEL_WIDTH))
            .flex_shrink_0()
            .v_flex()
            .gap(px(8.))
            .px(px(12.))
            .py(px(10.))
            .bg(hex(PANEL_BG).opacity(self.glass_panel()))
            .border_l_1()
            .border_color(white_alpha(0.065))
            .overflow_hidden()
            .child(header)
            .child(ring_row)
            .child(footer)
            .into_any_element()
    }

    fn render_toast(&self) -> Option<AnyElement> {
        let toast = self.toast.as_ref()?;
        // Plain decorative nodes: no hitbox, so the toast never blocks clicks.
        Some(
            div()
                .absolute()
                .bottom(px(12.))
                .left(px(0.))
                .right(px(0.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(px(14.))
                        .py(px(6.))
                        .rounded_full()
                        .bg(hex(TOAST_BG).opacity(self.glass_overlay(GLASS_TOAST)))
                        .border_1()
                        .border_color(white_alpha(0.11))
                        .text_size(px(12.))
                        .line_height(relative(1.2))
                        .text_color(hex(TEXT_PRIMARY))
                        .whitespace_nowrap()
                        .child(toast.text.clone()),
                )
                .into_any_element(),
        )
    }

    fn render_color_palette(&self, selected: usize, cx: &mut Context<Self>) -> AnyElement {
        let mut swatches: Vec<AnyElement> = Vec::new();
        for (index, color) in CATEGORY_COLORS.iter().enumerate() {
            let chosen = index == selected;
            swatches.push(
                div()
                    .id(SharedString::from(format!("dialog-color-{index}")))
                    .occlude()
                    .cursor_pointer()
                    .size(px(28.))
                    .rounded_full()
                    .bg(hex(*color))
                    .border_2()
                    .border_color(if chosen {
                        hex(TEXT_PRIMARY)
                    } else {
                        transparent()
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.set_dialog_color(index, cx);
                    }))
                    .into_any_element(),
            );
        }
        div()
            .h_flex()
            .items_center()
            .gap(px(10.))
            .children(swatches)
            .into_any_element()
    }

    fn render_dialog(&self, _window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.dialog.as_ref()?;
        let (title, ok_label, body): (String, &'static str, AnyElement) = match dialog {
            Dialog::Prompt {
                kind,
                input,
                color_index,
                ..
            } => {
                let (title, ok_label) = match kind {
                    PromptKind::RenameItem { .. } => ("编辑显示名称".to_owned(), "保存"),
                    PromptKind::RenameCategory { .. } => ("重命名分类".to_owned(), "保存"),
                    PromptKind::AddCategory => ("新建分类".to_owned(), "创建"),
                };
                let mut body = div()
                    .v_flex()
                    .w_full()
                    .gap(px(10.))
                    .child(Input::new(input).small().w_full());
                if matches!(kind, PromptKind::AddCategory) {
                    body = body
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(hex(TEXT_SECONDARY))
                                .child("分类颜色"),
                        )
                        .child(self.render_color_palette(*color_index, cx));
                }
                (title, ok_label, body.into_any_element())
            }
            Dialog::ColorCategory { color_index, .. } => (
                "选择分类颜色".to_owned(),
                "应用",
                div()
                    .v_flex()
                    .w_full()
                    .child(self.render_color_palette(*color_index, cx))
                    .into_any_element(),
            ),
            Dialog::DeleteCategory {
                category_id,
                target_id,
            } => {
                let category_name = self
                    .store
                    .state
                    .category(category_id)
                    .map(|category| category.name.clone())
                    .unwrap_or_default();
                let mut rows: Vec<AnyElement> = Vec::new();
                for category in &self.store.state.categories {
                    if &category.id == category_id || is_virtual_category(&category.id) {
                        continue;
                    }
                    let chosen = &category.id == target_id;
                    let click_id = category.id.clone();
                    rows.push(
                        div()
                            .id(SharedString::from(format!("dialog-target-{}", category.id)))
                            .occlude()
                            .cursor_pointer()
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(8.))
                            .bg(if chosen {
                                hex(ACCENT).opacity(0.18)
                            } else {
                                transparent()
                            })
                            .hover(|style| style.bg(white_alpha(0.06)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                this.set_dialog_target(&click_id, cx);
                            }))
                            .child(div().size(px(8.)).rounded_full().bg(if chosen {
                                hex(ACCENT)
                            } else {
                                white_alpha(0.25)
                            }))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(hex(TEXT_PRIMARY))
                                    .child(category.name.clone()),
                            )
                            .into_any_element(),
                    );
                }
                (
                    "删除分类".to_owned(),
                    "移动并删除",
                    div()
                        .v_flex()
                        .w_full()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .line_height(relative(1.3))
                                .text_color(hex(TEXT_SECONDARY))
                                .child(format!("把「{category_name}」中的图标移动到：")),
                        )
                        .children(rows)
                        .into_any_element(),
                )
            }
            Dialog::DeleteItems { ids } => (
                "删除到回收站".to_owned(),
                "移到回收站",
                div()
                    .w_full()
                    .text_size(px(13.))
                    .line_height(relative(1.3))
                    .text_color(hex(TEXT_SECONDARY))
                    .child(format!("将 {} 个图标移到回收站？", ids.len()))
                    .into_any_element(),
            ),
            Dialog::CloseChoice => (
                "关闭桌匣".to_owned(),
                "",
                div()
                    .v_flex()
                    .w_full()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(relative(1.35))
                            .text_color(hex(TEXT_SECONDARY))
                            .child("要最小化到托盘，还是退出桌匣？"),
                    )
                    .child(
                        div()
                            .h_flex()
                            .w_full()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                Button::new("close-cancel")
                                    .secondary()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.dialog = None;
                                        window.focus(&this.focus_handle, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("close-minimize")
                                    .secondary()
                                    .small()
                                    .label("最小化到托盘")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                        this.dialog = None;
                                        this.hide_dock(cx);
                                    })),
                            )
                            .child(
                                Button::new("close-quit")
                                    .primary()
                                    .small()
                                    .label("退出程序")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.dialog = None;
                                        this.quit_app(window, cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            ),
        };
        Some(
            div()
                .id("dialog-backdrop")
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(0.0, 0.0, 0.0, 0.55))
                .occlude()
                .child(
                    div()
                        .id("dialog-panel")
                        .occlude()
                        .w(px(420.))
                        .max_w(px(500.))
                        .v_flex()
                        .gap(px(12.))
                        .rounded(px(14.))
                        .border_1()
                        .border_color(white_alpha(0.12))
                        .bg(hex(0x25262B).opacity(self.glass_overlay(GLASS_DIALOG)))
                        .pt(px(16.))
                        .pb(px(14.))
                        .pl(px(18.))
                        .pr(px(18.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hex(TEXT_PRIMARY))
                                .child(title),
                        )
                        .child(body)
                        .when(!ok_label.is_empty(), |this| {
                            this.child(
                                div()
                                    .h_flex()
                                    .w_full()
                                    .justify_end()
                                    .gap(px(8.))
                                    .child(
                                        Button::new("dialog-cancel")
                                            .secondary()
                                            .small()
                                            .label("取消")
                                            .on_click(cx.listener(
                                                |this, _: &ClickEvent, window, cx| {
                                                    this.dialog = None;
                                                    window.focus(&this.focus_handle, cx);
                                                    cx.notify();
                                                },
                                            )),
                                    )
                                    .child(
                                        Button::new("dialog-ok")
                                            .primary()
                                            .small()
                                            .label(ok_label)
                                            .on_click(cx.listener(
                                                |this, _: &ClickEvent, window, cx| {
                                                    this.confirm_dialog(window, cx);
                                                },
                                            )),
                                    ),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

/// A 24x24 title-bar button. `checked` paints the accent-tinted pill (pin /
/// fold). Every button occludes the drag layer underneath it.
fn title_button(
    id: &'static str,
    icon: IconName,
    icon_size: f32,
    icon_color: Hsla,
    checked: bool,
    tooltip: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let accent_fill = hex(ACCENT).opacity(0.17);
    div()
        // The toggle state is part of the element id: GPUI builds a tooltip
        // once when it appears and keeps that view while the pointer stays
        // put, so a new state needs a new element to show the new wording.
        .id(SharedString::from(format!("{id}-{checked}")))
        .occlude()
        .cursor_pointer()
        .flex_shrink_0()
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .border_1()
        .border_color(if checked { accent_fill } else { transparent() })
        .bg(if checked { accent_fill } else { transparent() })
        .hover(|style| {
            style
                .bg(white_alpha(0.065))
                .border_color(white_alpha(0.045))
        })
        .on_click(on_click)
        .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
        .child(
            Icon::new(icon)
                .with_size(px(icon_size))
                .text_color(icon_color),
        )
}

impl Render for DeskNestView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The scroll offset GPUI last painted is the baseline Ctrl+wheel zoom
        // restores before zooming.
        self.saved_grid_offset = self.grid_scroll.offset();
        let folding = self.folding;
        div()
            .id("desknest-root")
            .track_focus(&self.focus_handle)
            .v_flex()
            .size_full()
            .relative()
            .overflow_hidden()
            .on_action(cx.listener(|this, action: &MenuCommand, window, cx| {
                this.on_menu_command(action.clone(), window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.handle_key_down(event, window, cx);
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.queue_external_drop(paths.paths().to_vec(), cx);
            }))
            .bg(linear_gradient(
                180.,
                linear_color_stop(hex(WINDOW_BG_TOP).opacity(self.glass_root_top()), 0.),
                linear_color_stop(hex(WINDOW_BG_BOTTOM).opacity(self.glass_root_bottom()), 1.),
            ))
            .text_color(hex(TEXT_PRIMARY))
            .font_family("Microsoft YaHei UI")
            .child(self.render_titlebar(cx))
            .when(!folding, |this| this.child(self.render_body(window, cx)))
            .when_some(self.render_toast(), |this, toast| this.child(toast))
            .when_some(self.render_dialog(window, cx), |this, dialog| {
                this.child(dialog)
            })
    }
}

// ---------------------------------------------------------------------------
// Separate settings popup window
// ---------------------------------------------------------------------------

/// State mirrored from the dock to the settings popup. The dock remains the
/// single owner of persisted state; the popup reads this snapshot and queues
/// [`SettingsCommand`]s that the dock applies on its next frame.
#[derive(Clone, Debug, PartialEq)]
struct SettingsSnapshot {
    topmost: bool,
    auto_hide: bool,
    autostart: bool,
    favorites_limit: i64,
    icon_px: i32,
    glass_opacity: i32,
    transparency_enabled: bool,
}

impl Default for SettingsSnapshot {
    fn default() -> Self {
        Self {
            topmost: true,
            auto_hide: true,
            autostart: false,
            favorites_limit: 12,
            icon_px: 48,
            glass_opacity: 65,
            transparency_enabled: false,
        }
    }
}

#[derive(Clone, Debug)]
enum SettingsCommand {
    ToggleTopmost,
    ToggleAutoHide,
    ToggleAutostart,
    SetFavoritesLimit(i64),
    StepIconSize(i32),
    FollowDesktopIconSize,
    SetGlassOpacity(i32),
    OpenDataDir,
    OpenTransparencySettings,
}

#[derive(Default)]
struct SettingsBridge {
    snapshot: SettingsSnapshot,
    commands: Vec<SettingsCommand>,
    open: bool,
    window_handle: Option<AnyWindowHandle>,
    close_requested: bool,
}

type SettingsHandle = Rc<RefCell<SettingsBridge>>;

struct SettingsView {
    shared: SettingsHandle,
    opacity_slider: Entity<SliderState>,
    _opacity_subscription: Subscription,
    last_snapshot: SettingsSnapshot,
}

impl SettingsView {
    fn new(shared: SettingsHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = shared.borrow().snapshot.clone();
        let initial_transparency = (100 - initial.glass_opacity).clamp(0, 100) as f32;
        let opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value(initial_transparency)
        });
        let opacity_subscription = cx.subscribe_in(
            &opacity_slider,
            window,
            |this, _, event: &SliderEvent, _, cx| {
                let SliderEvent::Change(SliderValue::Single(value)) = event else {
                    return;
                };
                let transparency = value.round().clamp(0.0, 100.0) as i32;
                let opacity = 100 - transparency;
                {
                    let mut shared = this.shared.borrow_mut();
                    if shared.snapshot.glass_opacity == opacity {
                        return;
                    }
                    shared
                        .commands
                        .push(SettingsCommand::SetGlassOpacity(opacity));
                    shared.snapshot.glass_opacity = opacity;
                }
                this.last_snapshot = this.shared.borrow().snapshot.clone();
                cx.notify();
            },
        );

        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.shared.borrow().close_requested {
                        window.remove_window();
                        return;
                    }
                    let snapshot = this.shared.borrow().snapshot.clone();
                    if snapshot != this.last_snapshot {
                        this.last_snapshot = snapshot;
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        Self {
            shared,
            opacity_slider,
            _opacity_subscription: opacity_subscription,
            last_snapshot: initial,
        }
    }

    fn send(&self, command: SettingsCommand, cx: &mut Context<Self>) {
        self.shared.borrow_mut().commands.push(command);
        cx.notify();
    }

    fn toggle_row(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        command: SettingsCommand,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut button = Button::new(SharedString::from(format!("settings-{id}")))
            .small()
            .label(if on { "已开启" } else { "已关闭" });
        button = if on {
            button.primary()
        } else {
            button.secondary()
        };
        let button = button.on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
            this.send(command.clone(), cx);
        }));
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(hex(TEXT_PRIMARY))
                    .child(label),
            )
            .child(div().flex_1())
            .child(button)
            .into_any_element()
    }

    fn action_row(
        &self,
        id: &'static str,
        label: &'static str,
        button_label: &'static str,
        command: SettingsCommand,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let button = Button::new(SharedString::from(format!("settings-{id}")))
            .small()
            .secondary()
            .label(button_label)
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.send(command.clone(), cx);
            }));
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(hex(TEXT_PRIMARY))
                    .child(label),
            )
            .child(div().flex_1())
            .child(button)
            .into_any_element()
    }

    fn section_heading(text: &'static str) -> AnyElement {
        div()
            .pt(px(4.))
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hex(TEXT_TERTIARY))
            .child(text)
            .into_any_element()
    }
}

impl Drop for SettingsView {
    fn drop(&mut self) {
        let mut shared = self.shared.borrow_mut();
        shared.open = false;
        shared.window_handle = None;
        shared.close_requested = false;
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.shared.borrow().snapshot.clone();
        let transparency = (100 - snapshot.glass_opacity).clamp(0, 100);

        let header = div()
            .h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(46.))
            .px(px(20.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(white_alpha(0.08))
            .child(
                Icon::new(IconName::Settings)
                    .with_size(px(17.))
                    .text_color(hex(ACCENT)),
            )
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hex(TEXT_PRIMARY))
                    .child("设置"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(hex(TEXT_TERTIARY))
                    .child("桌匣 DeskNest"),
            )
            .child(div().flex_1())
            .child(title_button(
                "settings-close",
                IconName::X,
                16.0,
                hex(TEXT_SECONDARY),
                false,
                "关闭设置",
                cx.listener(|_this, _: &ClickEvent, window, _cx| {
                    window.remove_window();
                }),
            ));

        let mut rows: Vec<AnyElement> = vec![Self::section_heading("窗口")];
        rows.push(self.toggle_row(
            "topmost",
            "始终置顶",
            snapshot.topmost,
            SettingsCommand::ToggleTopmost,
            cx,
        ));
        rows.push(self.toggle_row(
            "auto-hide",
            "靠近边缘自动隐藏",
            snapshot.auto_hide,
            SettingsCommand::ToggleAutoHide,
            cx,
        ));
        rows.push(self.toggle_row(
            "autostart",
            "开机启动",
            snapshot.autostart,
            SettingsCommand::ToggleAutostart,
            cx,
        ));

        rows.push(Self::section_heading("图标与常用"));
        let mut limit_buttons: Vec<AnyElement> = Vec::new();
        for limit in [6i64, 12, 18, 24] {
            let mut button = Button::new(SharedString::from(format!("settings-fav-{limit}")))
                .small()
                .label(format!("{limit}"));
            button = if snapshot.favorites_limit == limit {
                button.primary()
            } else {
                button.secondary()
            };
            let button = button.on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                if this.shared.borrow().snapshot.favorites_limit != limit {
                    this.send(SettingsCommand::SetFavoritesLimit(limit), cx);
                }
            }));
            limit_buttons.push(button.into_any_element());
        }
        rows.push(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(hex(TEXT_PRIMARY))
                        .child("常用显示数量"),
                )
                .child(div().flex_1())
                .children(limit_buttons)
                .into_any_element(),
        );
        rows.push(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(hex(TEXT_PRIMARY))
                        .child(format!("图标大小 {}px", snapshot.icon_px)),
                )
                .child(div().flex_1())
                .child(
                    Button::new("settings-icon-minus")
                        .small()
                        .secondary()
                        .label("−")
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.send(SettingsCommand::StepIconSize(-1), cx);
                        })),
                )
                .child(
                    Button::new("settings-icon-follow")
                        .small()
                        .secondary()
                        .label("跟随桌面")
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.send(SettingsCommand::FollowDesktopIconSize, cx);
                        })),
                )
                .child(
                    Button::new("settings-icon-plus")
                        .small()
                        .secondary()
                        .label("＋")
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.send(SettingsCommand::StepIconSize(1), cx);
                        })),
                )
                .into_any_element(),
        );

        rows.push(Self::section_heading("外观"));
        rows.push(
            div()
                .w_full()
                .text_size(px(13.))
                .text_color(hex(TEXT_PRIMARY))
                .child("主题：深色磨砂玻璃（Acrylic）")
                .into_any_element(),
        );
        rows.push(
            div()
                .w_full()
                .text_size(px(12.))
                .text_color(if snapshot.transparency_enabled {
                    hex(TEXT_SECONDARY)
                } else {
                    hex(0xFFD60A)
                })
                .child(if snapshot.transparency_enabled {
                    "Windows 透明效果已开启"
                } else {
                    "Windows 透明效果未开启，磨砂会显示为纯色"
                })
                .into_any_element(),
        );
        rows.push(self.action_row(
            "color-settings",
            "透明效果属于系统设置",
            "打开系统颜色设置",
            SettingsCommand::OpenTransparencySettings,
            cx,
        ));
        rows.push(
            div()
                .v_flex()
                .w_full()
                .gap(px(4.))
                .child(
                    div()
                        .h_flex()
                        .w_full()
                        .items_center()
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(hex(TEXT_PRIMARY))
                                .child("玻璃透明度"),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(hex(TEXT_SECONDARY))
                                .child(format!("{transparency}%")),
                        ),
                )
                .child(
                    div().w_full().child(
                        Slider::new(&self.opacity_slider)
                            .horizontal()
                            .accessibility_label("玻璃透明度")
                            .bg(hex(ACCENT))
                            .text_color(hex(TEXT_PRIMARY)),
                    ),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(px(11.))
                        .text_color(hex(TEXT_TERTIARY))
                        .child("0% = 不透明（不显示桌面背景） · 100% = 全透明（只保留磨砂背景）"),
                )
                .into_any_element(),
        );

        rows.push(Self::section_heading("数据"));
        rows.push(self.action_row(
            "open-data-dir",
            "数据目录",
            "打开数据目录",
            SettingsCommand::OpenDataDir,
            cx,
        ));

        let body = div()
            .id("settings-body")
            .v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .gap(px(9.))
            .px(px(22.))
            .pt(px(12.))
            .pb(px(10.))
            .overflow_y_scroll()
            .children(rows);

        let footer = div()
            .h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(52.))
            .px(px(22.))
            .items_center()
            .gap(px(8.))
            .border_t_1()
            .border_color(white_alpha(0.06))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(hex(TEXT_TERTIARY))
                    .child("更改即时生效并自动保存"),
            )
            .child(div().flex_1())
            .child(
                Button::new("settings-done")
                    .primary()
                    .small()
                    .label("完成")
                    .on_click(cx.listener(|_this, _: &ClickEvent, window, _cx| {
                        window.remove_window();
                    })),
            );

        div()
            .id("settings-root")
            .v_flex()
            .size_full()
            .relative()
            .overflow_hidden()
            .font_family("Microsoft YaHei UI")
            .text_color(hex(TEXT_PRIMARY))
            .bg(linear_gradient(
                180.,
                linear_color_stop(hex(WINDOW_BG_TOP).opacity(0.92), 0.),
                linear_color_stop(hex(WINDOW_BG_BOTTOM).opacity(0.90), 1.),
            ))
            .child(header)
            .child(body)
            .child(footer)
    }
}
