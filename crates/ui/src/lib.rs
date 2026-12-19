//! DeskNest GPUI Kit view: custom title bar (with a live clock), category
//! sidebar, dock grid with spring hover magnification and a Pomodoro panel.
//!
//! This crate never calls Win32 or SQL directly. Every platform effect (clock,
//! alarm, launching, topmost, frame subclassing) is injected through
//! [`Services`] by the composition root in `apps/desknest`.

use desknest_core::clock::LocalTime;
use desknest_core::models::{DockItem, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WindowState};
use desknest_core::pomodoro::{FOCUS_PER_CYCLE, Phase, Pomodoro, format_mm_ss};
use desknest_core::store::Store;
use desknest_core::theme::{ACCENT, category_display_color};
use desknest_core::tiles::{
    HOVER_PROXIMITY, MAX_HOVER_SCALE, Spring, effective_icon_size, grid_columns,
    grid_content_height, hover_target, resting_icon_center, tile_metrics, tile_origin,
    zoom_icon_size,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, Theme, ThemeMode,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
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

/// UI wake-up interval: drives the clock, the Pomodoro countdown and the
/// window-state persistence debounce.
const TICK: Duration = Duration::from_millis(200);
/// Longest frame gap charged to a running Pomodoro (a sleeping machine pauses
/// the countdown instead of skipping whole phases).
const MAX_FRAME: Duration = Duration::from_millis(2_000);
/// The window state is written once the geometry has been stable this long.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(420);
const TOAST_DURATION: Duration = Duration::from_millis(1800);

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

/// Platform effects supplied by `apps/desknest` (see `desknest-platform-win`).
pub struct Services {
    /// Local wall-clock time.
    pub clock: fn() -> LocalTime,
    /// Alarm chime + taskbar flash when a Pomodoro phase completes.
    pub on_alarm: Box<dyn Fn()>,
    /// Opens a vault file/shortcut with its shell association.
    pub open_path: fn(&Path) -> bool,
    /// Explorer desktop icon size, used when no zoom override is stored.
    pub desktop_icon_size: i32,
    /// Keeps the window above other windows (or releases it).
    pub set_topmost: Box<dyn Fn(bool)>,
    /// Pins the window height while folded (`Some(titlebar)` / `None`).
    pub set_fold_height: Box<dyn Fn(Option<f32>)>,
    /// Folder holding `icon.png` (dock logo).
    pub icon_base: PathBuf,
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

// ---------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------

pub struct DeskNestView {
    store: Store,
    services: Services,
    current_category_id: String,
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

    icon_size_stored: i32,
    sidebar_width: i32,
    sidebar_collapsed: bool,
    topmost: bool,
    folding: bool,
    expanded_height: f32,

    grid_scroll: ScrollHandle,
    category_scroll: ScrollHandle,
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
        store: Store,
        services: Services,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Theme::change(ThemeMode::Dark, Some(&mut *window), cx);
        Theme::update(cx, |theme| {
            theme.font_family = "Microsoft YaHei UI".into();
        });
        apply_accent(accent_for(Phase::Focus), cx);

        let saved = store.runtime_window();
        let current_category_id = default_category_id(&store);
        let items = store.state.items_for_category(&current_category_id);
        let icon_paths = items.iter().map(|item| store.icon_file(item)).collect();
        let springs = vec![Spring::default(); items.len()];
        let now = (services.clock)();
        let view = Self {
            store,
            services,
            current_category_id,
            items,
            icon_paths,
            springs,
            layout_cols: 1,
            now,
            pomodoro: Pomodoro::new(),
            accent_phase: Phase::Focus,
            last_frame: Instant::now(),
            toast: None,
            icon_size_stored: saved.icon_size,
            sidebar_width: saved.sidebar_width,
            sidebar_collapsed: saved.sidebar_collapsed,
            topmost: saved.topmost,
            folding: false,
            expanded_height: saved.height as f32,
            grid_scroll: ScrollHandle::new(),
            category_scroll: ScrollHandle::new(),
            saved_grid_offset: point(px(0.), px(0.)),
            hover_cursor: None,
            animating: false,
            last_anim: Instant::now(),
            last_saved: saved,
            pending_window: None,
            dirty_since: None,
        };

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
        if self.folding {
            return false;
        }
        let bounds = window.bounds();
        let candidate = WindowState {
            x: Some(bounds.origin.x.as_f32().round() as i32),
            y: Some(bounds.origin.y.as_f32().round() as i32),
            width: (bounds.size.width.as_f32().round() as i32).max(WINDOW_MIN_WIDTH),
            height: (bounds.size.height.as_f32().round() as i32).max(WINDOW_MIN_HEIGHT),
            sidebar_width: self.sidebar_width,
            icon_size: self.icon_size_stored,
            sidebar_collapsed: self.sidebar_collapsed,
            auto_hide_enabled: self.last_saved.auto_hide_enabled,
            topmost: self.topmost,
        };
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

    // -- hover magnification -----------------------------------------------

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
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = self.hover_point(position);
        if next != self.hover_cursor {
            self.hover_cursor = next;
            self.start_animation_if_needed(window, cx);
            cx.notify();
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
        self.rebuild_items(true);
        self.hover_cursor = None;
        self.saved_grid_offset = point(px(0.), px(0.));
        self.grid_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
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
        (self.services.set_topmost)(self.topmost);
        self.show_toast(if self.topmost {
            "已置顶".to_owned()
        } else {
            "已取消置顶".to_owned()
        });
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
            .bg(hex(TITLEBAR_BG))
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
            body = body.child(self.render_sidebar(cx));
        }
        body = body.child(self.render_grid(window, cx));
        body = body.child(self.render_pomodoro(cx));
        body.into_any_element()
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for category in &self.store.state.categories {
            let selected = category.id == self.current_category_id;
            let id = category.id.clone();
            let click_id = id.clone();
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
                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.show_toast("新建分类暂未在 GPUI 版实现".to_owned());
                    cx.notify();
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
            .bg(hex(SIDEBAR_BG))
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
            let label = item.display_name.clone();
            let click_id = item.id.clone();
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
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(metrics.width))
                    .h(px(metrics.height))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                        let modifiers = event.modifiers();
                        if modifiers.control || modifiers.shift {
                            return;
                        }
                        this.launch_item(&click_id, cx);
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(px(4.))
                            .top(px(4.))
                            .w(px(metrics.width - 8.0))
                            .h(px(metrics.height - 8.0))
                            .rounded(px(13.))
                            .bg(if hovered {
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
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.on_grid_mouse_move(event.position, window, cx);
            }))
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
            .bg(hex(PANEL_BG))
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
                        .bg(hex(TOAST_BG))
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
            .v_flex()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(linear_gradient(
                180.,
                linear_color_stop(hex(WINDOW_BG_TOP), 0.),
                linear_color_stop(hex(WINDOW_BG_BOTTOM), 1.),
            ))
            .text_color(hex(TEXT_PRIMARY))
            .font_family("Microsoft YaHei UI")
            .child(self.render_titlebar(cx))
            .when(!folding, |this| this.child(self.render_body(window, cx)))
            .when_some(self.render_toast(), |this, toast| this.child(toast))
    }
}
