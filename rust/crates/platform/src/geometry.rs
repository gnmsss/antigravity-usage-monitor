use usage_core::SnapEdge;

use crate::{PanelAnchor, ScreenRect};

/// Computes an onscreen top-left origin `(x, y)` for the frosted detail panel relative
/// to `anchor`, strictly clamped inside `work` (screen work area in top-left coordinates).
/// Shared across Windows, macOS, and Linux so multi-monitor placement behaves identically.
pub fn compute_panel_origin(
    anchor: PanelAnchor,
    work: ScreenRect,
    panel_w: i32,
    panel_h: i32,
    margin: i32,
) -> (i32, i32) {
    let min_x = work.left + margin;
    let max_x = (work.right - panel_w - margin).max(min_x);
    let min_y = work.top + margin;
    let max_y = (work.bottom - panel_h - margin).max(min_y);

    match anchor {
        PanelAnchor::TaskbarDock(rect) => {
            let preferred_x = rect.center_x() - panel_w / 2;
            // Place above a bottom taskbar, or below a top menu bar / panel.
            let preferred_y = if rect.top >= work.bottom - 4 {
                work.bottom - panel_h - margin
            } else if rect.bottom <= work.top + 4 {
                work.top + margin
            } else if rect.center_y() <= work.center_y() {
                rect.bottom + margin
            } else {
                work.bottom - panel_h - margin
            };
            (
                preferred_x.clamp(min_x, max_x),
                preferred_y.clamp(min_y, max_y),
            )
        }
        PanelAnchor::TrayPoint { x, y } => {
            let preferred_x = x - panel_w / 2;
            let preferred_y = if y >= work.center_y() {
                work.bottom - panel_h - margin
            } else {
                work.top + margin
            };
            (
                preferred_x.clamp(min_x, max_x),
                preferred_y.clamp(min_y, max_y),
            )
        }
        PanelAnchor::FloatingWidget(rect) => {
            let gap = margin;
            let space_left = rect.left - gap - work.left;
            let space_right = work.right - (rect.right + gap);

            let prefer_left = rect.center_x() >= work.center_x();
            let raw_x = if prefer_left && space_left >= panel_w {
                rect.left - gap - panel_w
            } else if !prefer_left && space_right >= panel_w {
                rect.right + gap
            } else if space_left >= panel_w {
                rect.left - gap - panel_w
            } else if space_right >= panel_w {
                rect.right + gap
            } else {
                rect.center_x() - panel_w / 2
            };

            let raw_y = if rect.center_y() > work.center_y() {
                rect.bottom - panel_h
            } else {
                rect.top
            };

            (raw_x.clamp(min_x, max_x), raw_y.clamp(min_y, max_y))
        }
    }
}

/// Computes the snapped resting origin and edge after dragging a floating widget inside `work`.
pub fn snap_floating_rect_to_work_area(
    rect: ScreenRect,
    work: ScreenRect,
    snap_threshold: i32,
    margin: i32,
) -> ((i32, i32), SnapEdge) {
    let w = rect.width();
    let h = rect.height();

    let mut final_x = rect
        .left
        .clamp(work.left + margin, (work.right - w - margin).max(work.left));
    let mut final_y = rect
        .top
        .clamp(work.top + margin, (work.bottom - h - margin).max(work.top));

    let dist_left = (rect.left - work.left).abs();
    let dist_right = (work.right - rect.right).abs();
    let dist_top = (rect.top - work.top).abs();

    let edge = if dist_left <= snap_threshold && dist_left <= dist_right {
        final_x = work.left;
        SnapEdge::Left
    } else if dist_right <= snap_threshold {
        final_x = work.right - w;
        SnapEdge::Right
    } else if dist_top <= snap_threshold {
        final_y = work.top;
        SnapEdge::Top
    } else {
        SnapEdge::None
    };

    ((final_x, final_y), edge)
}

/// Computes the tucked (partially hidden off-edge) origin for a snapped floating widget.
pub fn compute_tucked_origin(
    resting_origin: (i32, i32),
    width: i32,
    height: i32,
    edge: SnapEdge,
    work: ScreenRect,
    tucked: bool,
) -> (i32, i32) {
    let (rx, ry) = resting_origin;
    if !tucked {
        return (rx, ry);
    }
    let peek = (width.min(height) / 3).clamp(14, 24);
    match edge {
        SnapEdge::Left => (work.left - width + peek, ry),
        SnapEdge::Right => (work.right - peek, ry),
        SnapEdge::Top => (rx, work.top - height + peek),
        SnapEdge::None => (rx, ry),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_origin_clamps_on_primary_and_negative_x_monitors() {
        let work = ScreenRect::new(0, 0, 3440, 1392);
        let dock = ScreenRect::new(2600, 1392, 2790, 1440);
        let (x, y) = compute_panel_origin(PanelAnchor::TaskbarDock(dock), work, 356, 620, 10);
        assert!(x >= 10 && x + 356 <= 3430);
        assert_eq!(y, 1392 - 620 - 10);

        // macOS / top-bar anchor below top menu bar (centered under item)
        let mac_work = ScreenRect::new(0, 25, 1728, 1080);
        let mac_item = ScreenRect::new(1400, 0, 1520, 24);
        let (mx, my) =
            compute_panel_origin(PanelAnchor::TaskbarDock(mac_item), mac_work, 356, 620, 6);
        assert_eq!(mx, 1460 - 178);
        assert_eq!(my, 25 + 6);

        // macOS / top-bar anchor near right screen edge clamps cleanly inside work area
        let mac_right_item = ScreenRect::new(1580, 0, 1700, 24);
        let (rx, ry) =
            compute_panel_origin(PanelAnchor::TaskbarDock(mac_right_item), mac_work, 356, 620, 6);
        assert_eq!(rx, 1728 - 356 - 6);
        assert_eq!(ry, 25 + 6);

        // Secondary monitor to the left with negative X coordinates
        let left_work = ScreenRect::new(-2048, 0, 0, 1104);
        let widget = ScreenRect::new(-2040, 200, -1984, 256);
        let (wx, wy) =
            compute_panel_origin(PanelAnchor::FloatingWidget(widget), left_work, 356, 620, 10);
        assert_eq!(wx, -1984 + 10);
        assert_eq!(wy, 200);
    }

    #[test]
    fn panel_origin_opens_left_of_right_edge_floating_widget() {
        let work = ScreenRect::new(0, 0, 1920, 1040);
        let widget = ScreenRect::new(1700, 300, 1916, 340);
        let (x, y) = compute_panel_origin(PanelAnchor::FloatingWidget(widget), work, 356, 600, 10);
        assert_eq!(x, 1700 - 10 - 356);
        assert_eq!(y, 300);
    }

    #[test]
    fn floating_edge_snap_and_tuck_math_is_consistent() {
        let work = ScreenRect::new(0, 25, 1920, 1080);
        let near_right = ScreenRect::new(1860, 200, 1912, 252);
        let ((sx, sy), edge) = snap_floating_rect_to_work_area(near_right, work, 28, 6);
        assert_eq!(edge, SnapEdge::Right);
        assert_eq!(sx, 1920 - 52);
        assert_eq!(sy, 200);

        let (tx, ty) = compute_tucked_origin((sx, sy), 52, 52, edge, work, true);
        assert_eq!(tx, 1920 - 17);
        assert_eq!(ty, 200);
    }
}
