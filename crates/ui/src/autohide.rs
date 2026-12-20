//! Screen geometry for edge auto-hide. All coordinates are physical screen
//! pixels, matching the Win32 cursor / monitor / window-rectangle helpers.

/// A window rectangle in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ScreenRect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    pub const fn center(self) -> (i32, i32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }

    pub const fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub const fn from_tuple(rect: (i32, i32, i32, i32)) -> Self {
        Self::new(rect.0, rect.1, rect.2, rect.3)
    }

    pub const fn to_tuple(self) -> (i32, i32, i32, i32) {
        (self.x, self.y, self.width, self.height)
    }
}

/// The screen edge a window docks against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// How close (inclusive) a window must be to a work-area edge to auto-hide.
pub const EDGE_ZONE: i32 = 12;
/// The strip of the window left visible while hidden.
pub const STRIP: i32 = 5;
/// How close the cursor must get to the screen edge to reveal the window.
pub const REVEAL_ZONE: i32 = 5;
/// Extra cursor slack along the hidden window's edge.
pub const REVEAL_MARGIN: i32 = 6;

/// The nearest work-area edge within [`EDGE_ZONE`], if any.
pub fn nearest_edge(rect: ScreenRect, area: ScreenRect) -> Option<Edge> {
    let distances = [
        (Edge::Top, (rect.y - area.y).abs()),
        (Edge::Bottom, (rect.bottom() - area.bottom()).abs()),
        (Edge::Left, (rect.x - area.x).abs()),
        (Edge::Right, (rect.right() - area.right()).abs()),
    ];
    let mut best: Option<(Edge, i32)> = None;
    for (edge, distance) in distances {
        if best.is_none_or(|(_, current)| distance < current) {
            best = Some((edge, distance));
        }
    }
    match best {
        Some((edge, distance)) if distance <= EDGE_ZONE => Some(edge),
        _ => None,
    }
}

/// Where the window slides to when it hides against `edge`: all but a
/// [`STRIP`]-pixel trigger band moves past the work-area edge.
pub fn hide_target(rect: ScreenRect, area: ScreenRect, edge: Edge) -> ScreenRect {
    let mut target = rect;
    match edge {
        Edge::Top => target.y = area.y - rect.height + STRIP,
        Edge::Bottom => target.y = area.bottom() - STRIP,
        Edge::Left => target.x = area.x - rect.width + STRIP,
        Edge::Right => target.x = area.right() - STRIP,
    }
    target
}

/// Whether the cursor is on the reveal band for a window hidden against
/// `edge` (the span comes from the window's restored rectangle).
pub fn cursor_reveals(
    edge: Edge,
    restored: ScreenRect,
    area: ScreenRect,
    cursor: (i32, i32),
) -> bool {
    let (x, y) = cursor;
    match edge {
        Edge::Top => {
            y <= area.y + REVEAL_ZONE
                && x >= restored.x - REVEAL_MARGIN
                && x <= restored.right() + REVEAL_MARGIN
        }
        Edge::Bottom => {
            y >= area.bottom() - REVEAL_ZONE
                && x >= restored.x - REVEAL_MARGIN
                && x <= restored.right() + REVEAL_MARGIN
        }
        Edge::Left => {
            x <= area.x + REVEAL_ZONE
                && y >= restored.y - REVEAL_MARGIN
                && y <= restored.bottom() + REVEAL_MARGIN
        }
        Edge::Right => {
            x >= area.right() - REVEAL_ZONE
                && y >= restored.y - REVEAL_MARGIN
                && y <= restored.bottom() + REVEAL_MARGIN
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: ScreenRect = ScreenRect::new(0, 0, 2560, 1392);

    #[test]
    fn nearest_edge_uses_a_twelve_pixel_zone() {
        assert_eq!(
            nearest_edge(ScreenRect::new(100, 7, 800, 300), AREA),
            Some(Edge::Top)
        );
        assert_eq!(
            nearest_edge(ScreenRect::new(100, 12, 800, 300), AREA),
            Some(Edge::Top)
        );
        assert_eq!(nearest_edge(ScreenRect::new(100, 13, 800, 300), AREA), None);
        assert_eq!(
            nearest_edge(ScreenRect::new(1755, 200, 800, 300), AREA),
            Some(Edge::Right)
        );
        assert_eq!(
            nearest_edge(ScreenRect::new(5, 200, 800, 300), AREA),
            Some(Edge::Left)
        );
        assert_eq!(
            nearest_edge(ScreenRect::new(100, 1090, 800, 300), AREA),
            Some(Edge::Bottom)
        );
    }

    #[test]
    fn hide_target_leaves_a_five_pixel_strip() {
        let rect = ScreenRect::new(100, 7, 800, 300);
        assert_eq!(
            hide_target(rect, AREA, Edge::Top),
            ScreenRect::new(100, -295, 800, 300)
        );
        assert_eq!(
            hide_target(rect, AREA, Edge::Bottom),
            ScreenRect::new(100, 1387, 800, 300)
        );
        assert_eq!(
            hide_target(rect, AREA, Edge::Left),
            ScreenRect::new(-795, 7, 800, 300)
        );
        assert_eq!(
            hide_target(rect, AREA, Edge::Right),
            ScreenRect::new(2555, 7, 800, 300)
        );
    }

    #[test]
    fn cursor_reveals_only_on_the_hidden_edge_span() {
        let restored = ScreenRect::new(100, 7, 800, 300);
        assert!(cursor_reveals(Edge::Top, restored, AREA, (100, 0)));
        assert!(cursor_reveals(Edge::Top, restored, AREA, (906, 5)));
        assert!(!cursor_reveals(Edge::Top, restored, AREA, (907, 2)));
        assert!(!cursor_reveals(Edge::Top, restored, AREA, (500, 6)));
        assert!(cursor_reveals(
            Edge::Bottom,
            restored,
            AREA,
            (500, 1392 - 5)
        ));
        assert!(!cursor_reveals(
            Edge::Bottom,
            restored,
            AREA,
            (500, 1392 - 6)
        ));
        assert!(cursor_reveals(Edge::Left, restored, AREA, (5, 100)));
        assert!(!cursor_reveals(Edge::Left, restored, AREA, (6, 100)));
        let right_restored = ScreenRect::new(1755, 200, 800, 300);
        assert!(cursor_reveals(
            Edge::Right,
            right_restored,
            AREA,
            (2560 - 5, 250)
        ));
        assert!(!cursor_reveals(
            Edge::Right,
            right_restored,
            AREA,
            (2560 - 6, 250)
        ));
    }

    #[test]
    fn rect_contains_uses_half_open_bounds() {
        let rect = ScreenRect::new(10, 20, 30, 40);
        assert!(rect.contains(10, 20));
        assert!(rect.contains(39, 59));
        assert!(!rect.contains(40, 59));
        assert!(!rect.contains(10, 60));
    }
}
