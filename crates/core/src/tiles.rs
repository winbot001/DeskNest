//! Dock tile geometry and the proximity-magnification spring.
//!
//! The formulas mirror `widgets.py`: each tile reserves a fixed slot, the icon
//! is drawn (magnified) around a fixed bottom-centre anchor so neighbours
//! never reflow, and the scale follows the cursor with a critically damped
//! spring.

pub const ICON_SIZE_MIN: i32 = 32;
pub const ICON_SIZE_MAX: i32 = 128;
/// Size change of one zoom step (Ctrl + wheel notch).
pub const ICON_SIZE_STEP: i32 = 4;

pub const MAX_HOVER_SCALE: f32 = 1.5;
pub const HOVER_PROXIMITY: f32 = 2.0;
pub const HOVER_STIFFNESS: f32 = 260.0;
pub const HOVER_DAMPING: f32 = 23.0;

/// Flow-layout spacing between tile slots (negative: slots touch edge to edge).
pub const TILE_GAP: f32 = -4.0;
/// Content inset around the tile flow.
pub const GRID_PAD: f32 = 8.0;

/// Icon size actually used for drawing: the stored override when set,
/// otherwise the Explorer desktop icon size.
pub fn effective_icon_size(stored: i32, desktop: i32) -> f32 {
    if stored > 0 {
        stored.clamp(ICON_SIZE_MIN, ICON_SIZE_MAX) as f32
    } else {
        desktop.clamp(ICON_SIZE_MIN, ICON_SIZE_MAX) as f32
    }
}

/// New explicit icon size after zooming `steps` notches from the effective size.
pub fn zoom_icon_size(stored: i32, desktop: i32, steps: i32) -> i32 {
    let base = effective_icon_size(stored, desktop).round() as i32;
    base.saturating_add(steps.saturating_mul(ICON_SIZE_STEP))
        .clamp(ICON_SIZE_MIN, ICON_SIZE_MAX)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileMetrics {
    /// Largest icon extent at full magnification.
    pub max_icon: f32,
    /// Distance from the tile top to the resting icon bottom edge.
    pub icon_bottom: f32,
    /// Distance from the tile top to the label block.
    pub label_top: f32,
    pub width: f32,
    pub height: f32,
}

pub fn tile_metrics(icon_px: f32) -> TileMetrics {
    let max_icon = (icon_px * MAX_HOVER_SCALE).round();
    let icon_bottom = max_icon + 2.0;
    let label_top = icon_bottom + 4.0;
    let width = 76.0_f32.max(max_icon + 12.0);
    let height = label_top + 34.0;
    TileMetrics {
        max_icon,
        icon_bottom,
        label_top,
        width,
        height,
    }
}

/// Number of tile columns that fit in `avail_width` (at least one).
pub fn grid_columns(avail_width: f32, tile_width: f32) -> usize {
    let step = tile_width + TILE_GAP;
    if step <= 0.0 {
        return 1;
    }
    let usable = avail_width - 2.0 * GRID_PAD + TILE_GAP;
    if usable < step {
        1
    } else {
        (usable / step).floor() as usize
    }
}

/// Top-left corner of tile `index` inside the grid content.
pub fn tile_origin(index: usize, cols: usize, tile_w: f32, tile_h: f32) -> (f32, f32) {
    let cols = cols.max(1);
    let row = (index / cols) as f32;
    let col = (index % cols) as f32;
    (
        GRID_PAD + col * (tile_w + TILE_GAP),
        GRID_PAD + row * (tile_h + TILE_GAP),
    )
}

/// Height of the grid content for `rows` rows of tiles.
pub fn grid_content_height(rows: usize, tile_h: f32) -> f32 {
    let rows = rows.max(1) as f32;
    2.0 * GRID_PAD + rows * tile_h + (rows - 1.0) * TILE_GAP
}

/// Resting position of the icon centre for a tile at `(x, y)`.
pub fn resting_icon_center(
    x: f32,
    y: f32,
    tile_w: f32,
    icon_px: f32,
    icon_bottom: f32,
) -> (f32, f32) {
    (x + tile_w / 2.0, y + icon_bottom - icon_px / 2.0)
}

/// Magnification target for a cursor `distance` away from the icon centre:
/// 1.5 at the centre, falling off as a quarter cosine to 1.0 at `radius`.
pub fn hover_target(distance: f32, radius: f32) -> f32 {
    if radius <= 0.0 || distance >= radius {
        return 1.0;
    }
    let falloff = (distance / radius).clamp(0.0, 1.0);
    1.0 + (MAX_HOVER_SCALE - 1.0) * (falloff * std::f32::consts::FRAC_PI_2).cos()
}

/// Per-tile hover spring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub scale: f32,
    pub velocity: f32,
}

impl Default for Spring {
    fn default() -> Self {
        Self {
            scale: 1.0,
            velocity: 0.0,
        }
    }
}

impl Spring {
    /// Integrates towards `target` over `dt_secs` (in sub-steps of at most
    /// 1/120 s). Returns `true` while the spring has not settled yet.
    pub fn advance(&mut self, target: f32, dt_secs: f32) -> bool {
        let mut remaining = dt_secs.clamp(0.0, 0.1);
        while remaining > 1e-6 {
            let step = remaining.min(1.0 / 120.0);
            let accel = HOVER_STIFFNESS * (target - self.scale) - HOVER_DAMPING * self.velocity;
            self.velocity += accel * step;
            self.scale += self.velocity * step;
            remaining -= step;
        }
        self.scale = self.scale.clamp(1.0, MAX_HOVER_SCALE);
        if (target - self.scale).abs() < 0.0008 && self.velocity.abs() < 0.015 {
            self.scale = target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_size_follows_desktop_until_overridden() {
        assert_eq!(effective_icon_size(0, 48), 48.0);
        assert_eq!(effective_icon_size(0, 8), 32.0);
        assert_eq!(effective_icon_size(0, 512), 128.0);
        assert_eq!(effective_icon_size(36, 48), 36.0);
    }

    #[test]
    fn zoom_steps_clamp_to_the_supported_range() {
        assert_eq!(zoom_icon_size(36, 48, 1), 40);
        assert_eq!(zoom_icon_size(36, 48, -1), 32);
        assert_eq!(zoom_icon_size(0, 48, 1), 52);
        assert_eq!(zoom_icon_size(0, 48, -10), 32);
        assert_eq!(zoom_icon_size(126, 48, 2), 128);
        assert_eq!(zoom_icon_size(32, 48, -1), 32);
    }

    #[test]
    fn tile_metrics_match_the_python_layout() {
        let m = tile_metrics(36.0);
        assert_eq!(m.max_icon, 54.0);
        assert_eq!(m.icon_bottom, 56.0);
        assert_eq!(m.label_top, 60.0);
        assert_eq!(m.width, 76.0);
        assert_eq!(m.height, 94.0);

        // Large icons widen the slot so the magnified icon still fits.
        let big = tile_metrics(128.0);
        assert_eq!(big.max_icon, 192.0);
        assert_eq!(big.width, 204.0);
        assert_eq!(big.icon_bottom, 194.0);
        assert_eq!(big.label_top, 198.0);
        assert_eq!(big.height, 232.0);
        assert_eq!(tile_metrics(64.0).width, 108.0);
    }

    #[test]
    fn columns_and_origins_follow_the_flow_layout() {
        // 894 px grid, 36 px icons: 12 columns of 76 px slots with -4 gap.
        assert_eq!(grid_columns(894.0, 76.0), 12);
        assert_eq!(grid_columns(76.0 + 16.0 - 4.0, 76.0), 1);
        assert_eq!(grid_columns(10.0, 76.0), 1);
        assert_eq!(grid_columns(204.0, 204.0), 1);
        assert_eq!(tile_origin(0, 12, 76.0, 94.0), (8.0, 8.0));
        assert_eq!(tile_origin(1, 12, 76.0, 94.0), (80.0, 8.0));
        assert_eq!(tile_origin(12, 12, 76.0, 94.0), (8.0, 98.0));
        assert_eq!(grid_content_height(2, 94.0), 16.0 + 188.0 - 4.0);
        assert_eq!(grid_content_height(0, 94.0), 16.0 + 94.0);
    }

    #[test]
    fn hover_target_peaks_at_the_icon_and_falls_off_to_one() {
        let radius = 36.0 * HOVER_PROXIMITY;
        assert!((hover_target(0.0, radius) - 1.5).abs() < 1e-6);
        assert_eq!(hover_target(radius, radius), 1.0);
        assert_eq!(hover_target(radius + 10.0, radius), 1.0);
        let mut previous = 1.5;
        for step in 1..=20 {
            let d = radius * step as f32 / 20.0;
            let t = hover_target(d, radius);
            assert!(t <= previous + 1e-6, "must be monotonic at {d}");
            assert!((1.0..=1.5).contains(&t));
            previous = t;
        }
        assert_eq!(hover_target(0.0, 0.0), 1.0);
    }

    #[test]
    fn resting_center_is_the_tile_middle_above_the_icon_bottom() {
        let m = tile_metrics(36.0);
        let (cx, cy) = resting_icon_center(8.0, 8.0, m.width, 36.0, m.icon_bottom);
        assert_eq!(cx, 8.0 + 38.0);
        assert_eq!(cy, 8.0 + 56.0 - 18.0);
    }

    #[test]
    fn spring_is_stable_at_rest() {
        let mut spring = Spring::default();
        assert!(!spring.advance(1.0, 1.0 / 60.0));
        assert_eq!(spring.scale, 1.0);
        assert_eq!(spring.velocity, 0.0);
    }

    #[test]
    fn spring_reaches_and_settles_at_the_target() {
        let mut spring = Spring::default();
        let dt = 1.0 / 60.0;
        let mut moving = spring.advance(1.5, dt);
        assert!(moving);
        let mut frames = 1;
        while moving && frames < 240 {
            moving = spring.advance(1.5, dt);
            frames += 1;
            assert!(spring.scale <= MAX_HOVER_SCALE + 1e-6);
        }
        assert!(!moving, "spring must settle");
        assert!(frames < 90, "settled after {frames} frames");
        assert_eq!(spring.scale, 1.5);
        assert_eq!(spring.velocity, 0.0);

        // And it returns to rest the same way.
        let mut frames = 0;
        let mut moving = spring.advance(1.0, dt);
        while moving && frames < 240 {
            moving = spring.advance(1.0, dt);
            frames += 1;
        }
        assert!(!moving);
        assert_eq!(spring.scale, 1.0);
    }

    #[test]
    fn spring_is_independent_of_frame_rate() {
        let mut coarse = Spring::default();
        let mut fine = Spring::default();
        for _ in 0..12 {
            coarse.advance(1.5, 1.0 / 30.0);
        }
        for _ in 0..24 {
            fine.advance(1.5, 1.0 / 60.0);
        }
        assert!(
            (coarse.scale - fine.scale).abs() < 0.05,
            "{} vs {}",
            coarse.scale,
            fine.scale
        );
    }
}
