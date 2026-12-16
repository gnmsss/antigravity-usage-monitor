use std::f32::consts::{FRAC_PI_2, TAU};

use gpui::{
    Bounds, Hsla, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, StrokeOptions, canvas, point,
    prelude::*, px,
};
use usage_core::OutputSpeedSample;

use crate::theme::{Palette, hex};

/// Paints a crisp 4-point Antigravity sparkle star via GPUI vector paths.
pub fn four_point_star(size_px: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let bw = f32::from(bounds.size.width);
            let bh = f32::from(bounds.size.height);
            let cx = ox + bw * 0.5;
            let cy = oy + bh * 0.5;
            let r = bw.min(bh) * 0.48;
            let k = r * 0.16;

            let mut builder = PathBuilder::fill();
            builder.move_to(point(px(cx), px(cy - r)));
            builder.curve_to(point(px(cx + r), px(cy)), point(px(cx + k), px(cy - k)));
            builder.curve_to(point(px(cx), px(cy + r)), point(px(cx + k), px(cy + k)));
            builder.curve_to(point(px(cx - r), px(cy)), point(px(cx - k), px(cy + k)));
            builder.curve_to(point(px(cx), px(cy - r)), point(px(cx - k), px(cy - k)));
            builder.close();

            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
}

/// Paints a circular quota progress ring (full subtle track + sweep arc from 12 o'clock).
pub fn quota_ring_canvas(
    size_px: f32,
    stroke_width: f32,
    fraction: f32,
    ring_color: Hsla,
    track_color: Hsla,
) -> impl IntoElement {
    let clamped = fraction.clamp(0.0, 1.0);
    canvas(
        |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let bw = f32::from(bounds.size.width);
            let bh = f32::from(bounds.size.height);
            let cx = ox + bw * 0.5;
            let cy = oy + bh * 0.5;
            let r = (bw.min(bh) - stroke_width) * 0.5;
            if r <= 2.0 {
                return;
            }

            let stroke_opts = StrokeOptions {
                line_width: stroke_width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                miter_limit: 4.0,
            };

            // Background track ring
            if let Ok(track_path) = build_arc_path(cx, cy, r, 0.0, TAU, 48, stroke_opts) {
                window.paint_path(track_path, track_color);
            }

            // Progress sweep starting from 12 o'clock (-PI/2) clockwise
            if clamped > 0.01 {
                let sweep = clamped * TAU;
                let steps = ((clamped * 48.0).ceil() as usize).max(6);
                if let Ok(arc_path) =
                    build_arc_path(cx, cy, r, -FRAC_PI_2, -FRAC_PI_2 + sweep, steps, stroke_opts)
                {
                    window.paint_path(arc_path, ring_color);
                }
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
}

fn build_arc_path(
    cx: f32,
    cy: f32,
    r: f32,
    start_rad: f32,
    end_rad: f32,
    steps: usize,
    stroke: StrokeOptions,
) -> anyhow::Result<gpui::Path> {
    let mut builder = PathBuilder::stroke(px(stroke.line_width)).with_style(PathStyle::Stroke(stroke));
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let angle = start_rad + (end_rad - start_rad) * t;
        let pt = point(px(cx + r * angle.cos()), px(cy + r * angle.sin()));
        if i == 0 {
            builder.move_to(pt);
        } else {
            builder.line_to(pt);
        }
    }
    builder.build()
}

/// Paints the output speed sparkline matching `panel.png` (smooth polyline + glowing blue end dot).
pub fn sparkline_canvas(samples: Vec<f64>, width_px: f32, height_px: f32) -> impl IntoElement {
    sparkline_canvas_themed(samples, width_px, height_px, false)
}

pub fn sparkline_canvas_themed(
    samples: Vec<f64>,
    width_px: f32,
    height_px: f32,
    is_light: bool,
) -> impl IntoElement {
    let stroke_color = if is_light {
        hex(0x141518, 0.44)
    } else {
        Palette::secondary()
    };
    canvas(
        |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            if samples.len() < 2 {
                return;
            }
            let min_v = samples
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min)
                .max(0.0)
                * 0.82;
            let max_v = samples
                .iter()
                .copied()
                .fold(0.0f64, f64::max)
                .max(min_v + 1.0)
                * 1.08;

            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let pad_y = 4.0;
            let span_y = (h - pad_y * 2.0).max(2.0);
            let count = samples.len();

            let mut pts = Vec::with_capacity(count);
            for (i, &val) in samples.iter().enumerate() {
                let x = ox + w * (i as f32 / (count - 1) as f32);
                let norm = ((val - min_v) / (max_v - min_v)).clamp(0.0, 1.0) as f32;
                let y = oy + h - pad_y - norm * span_y;
                pts.push(point(px(x), px(y)));
            }

            let stroke_opts = PathStyle::Stroke(StrokeOptions {
                line_width: 1.6,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                miter_limit: 4.0,
            });
            let mut builder = PathBuilder::stroke(px(1.6)).with_style(stroke_opts);
            for (i, &pt) in pts.iter().enumerate() {
                if i == 0 {
                    builder.move_to(pt);
                } else {
                    builder.line_to(pt);
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, stroke_color);
            }

            // Endpoint Antigravity Blue dot
            if let Some(&last) = pts.last() {
                let lx = f32::from(last.x);
                let ly = f32::from(last.y);
                paint_circle(window, lx, ly, 2.6, Palette::accent());
            }
        },
    )
    .w(px(width_px))
    .h(px(height_px))
    .flex_shrink_0()
}

/// Paints the 1-hour reply speed dot chart matching `OutputSpeedSectionView.swift` & `plugin/ui/src/render.ts`.
pub fn speed_dot_chart_canvas(
    samples: Vec<OutputSpeedSample>,
    now_ms: i64,
    width_px: f32,
    height_px: f32,
    is_light: bool,
) -> impl IntoElement {
    let guide_color = if is_light {
        hex(0x141518, 0.10)
    } else {
        hex(0xFFFFFF, 0.12)
    };
    let dot_rgb: u32 = if is_light { 0x141518 } else { 0xFFFFFF };

    canvas(
        |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let pad_x = 6.0;
            let pad_y = 6.0;
            let span_x = (w - pad_x * 2.0).max(4.0);
            let span_y = (h - pad_y * 2.0).max(4.0);

            // Subtle horizontal guide lines at top / mid / bottom
            for frac in [0.0f32, 0.5, 1.0] {
                let gy = oy + pad_y + span_y * frac;
                let guide_style = PathStyle::Stroke(StrokeOptions {
                    line_width: 0.75,
                    line_cap: LineCap::Butt,
                    line_join: LineJoin::Miter,
                    miter_limit: 4.0,
                });
                let mut line = PathBuilder::stroke(px(0.75)).with_style(guide_style);
                line.move_to(point(px(ox), px(gy)));
                line.line_to(point(px(ox + w), px(gy)));
                if let Ok(p) = line.build() {
                    window.paint_path(p, guide_color);
                }
            }

            if samples.is_empty() {
                return;
            }

            let min_v = samples
                .iter()
                .map(|s| s.tokens_per_sec)
                .fold(f64::INFINITY, f64::min)
                .max(0.0)
                * 0.80;
            let max_v = samples
                .iter()
                .map(|s| s.tokens_per_sec)
                .fold(0.0f64, f64::max)
                .max(min_v + 10.0)
                * 1.10;
            let window_ms = 3_600_000.0f64;
            let last_idx = samples.len().saturating_sub(1);

            for (i, s) in samples.iter().enumerate() {
                let age_ms = (now_ms - s.timestamp_ms).clamp(0, 3_600_000) as f64;
                let x_norm = (1.0 - age_ms / window_ms).clamp(0.0, 1.0) as f32;
                let y_norm = ((s.tokens_per_sec - min_v) / (max_v - min_v)).clamp(0.0, 1.0) as f32;
                let cx = ox + pad_x + x_norm * span_x;
                let cy = oy + h - pad_y - y_norm * span_y;

                // Dot radius scales logarithmically with output tokens (2.0 .. 5.2 px)
                let tok_log = ((s.output_tokens.max(10) as f32).log10() - 1.0).clamp(0.0, 3.2);
                let radius = 2.0 + tok_log * 0.95;
                let is_latest = i == last_idx;
                let color = if is_latest {
                    Palette::accent()
                } else {
                    let alpha = (0.28 + x_norm * 0.52).clamp(0.25, 0.82);
                    hex(dot_rgb, alpha)
                };
                paint_circle(window, cx, cy, radius, color);
            }
        },
    )
    .w(px(width_px))
    .h(px(height_px))
    .flex_shrink_0()
}

fn paint_circle(window: &mut gpui::Window, cx: f32, cy: f32, r: f32, color: Hsla) {
    let mut dot = PathBuilder::fill();
    let segs = 12;
    for i in 0..segs {
        let a = (i as f32 / segs as f32) * TAU;
        let p = point(px(cx + r * a.cos()), px(cy + r * a.sin()));
        if i == 0 {
            dot.move_to(p);
        } else {
            dot.line_to(p);
        }
    }
    dot.close();
    if let Ok(dot_path) = dot.build() {
        window.paint_path(dot_path, color);
    }
}
