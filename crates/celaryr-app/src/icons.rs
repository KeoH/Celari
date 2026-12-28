//! Crisp vector UI icons, refined toolbar icons, and rasterized window icon for Celaryr Studio.

use std::f32::consts::PI;

use egui::epaint::StrokeKind;
use egui::{Color32, CornerRadius, IconData, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use crate::shortcuts::ToolKind;
use crate::theme::ThemeTokens;

/// Generates a crisp 64×64 anti-aliased RGBA window icon matching `assets/celaryr.svg`.
pub fn app_icon_data() -> IconData {
    const SIZE: u32 = 64;
    const SAMPLES: u32 = 4;

    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    let bg = [0x1Bu8, 0x1E, 0x25];
    let accent = [0xE5u8, 0x90, 0x4D];
    let fg = [0xE7u8, 0xE9, 0xEE];

    // SVG coordinate space is 0..36.
    // Arc: M23.5 12.2 A7.8 7.8 0 1 0 23.5 23.8 -> center (18.0, 18.0), r = 7.8,
    // gap on the right around angle 0, endpoints at +/- atan2(5.8, 5.5).
    let arc_cx = 18.0f32;
    let arc_cy = 18.0f32;
    let arc_r = 7.8f32;
    let arc_half_w = 1.35f32; // stroke-width 2.6..2.7
    let gap_half_angle = 5.8f32.atan2(5.5); // ~0.812 rad (~46.5 deg)
    let cap_top = (arc_cx + arc_r * gap_half_angle.cos(), arc_cy - arc_r * gap_half_angle.sin());
    let cap_bot = (arc_cx + arc_r * gap_half_angle.cos(), arc_cy + arc_r * gap_half_angle.sin());

    let dot_cx = 24.0f32;
    let dot_cy = 18.0f32;
    let dot_r = 2.8f32;

    let inv_total = 1.0 / (SAMPLES * SAMPLES) as f32;

    for py in 0..SIZE {
        for px in 0..SIZE {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let u = (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32) * (36.0 / SIZE as f32);
                    let v = (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32) * (36.0 / SIZE as f32);

                    // Signed distance to rounded rect centered at (18, 18), half-size 16, corner r = 8.
                    let qx = (u - 18.0).abs() - 8.0;
                    let qy = (v - 18.0).abs() - 8.0;
                    let sdf_rect = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - 8.0;

                    // Outer border ends at sdf_rect = +1.0 (stroke-width 2 centered on rect edge).
                    if sdf_rect > 1.0 {
                        continue;
                    }

                    // Base layer: orange border if within [-1.0, +1.0], else dark slate background.
                    let mut rgb = if sdf_rect >= -1.0 { accent } else { bg };

                    // C-arc distance
                    let dx = u - arc_cx;
                    let dy = v - arc_cy;
                    let dist_center = dx.hypot(dy);
                    let angle = dy.atan2(dx); // -PI..PI, 0 is +X
                    let in_arc_span = angle.abs() >= gap_half_angle;
                    let d_arc = if in_arc_span {
                        (dist_center - arc_r).abs()
                    } else {
                        let d1 = (u - cap_top.0).hypot(v - cap_top.1);
                        let d2 = (u - cap_bot.0).hypot(v - cap_bot.1);
                        d1.min(d2)
                    };
                    if d_arc <= arc_half_w {
                        rgb = fg;
                    }

                    // Accent dot
                    let d_dot = (u - dot_cx).hypot(v - dot_cy);
                    if d_dot <= dot_r {
                        rgb = accent;
                    }

                    acc_r += rgb[0] as f32;
                    acc_g += rgb[1] as f32;
                    acc_b += rgb[2] as f32;
                    acc_a += 255.0;
                }
            }

            let idx = ((py * SIZE + px) * 4) as usize;
            let a = (acc_a * inv_total).round().clamp(0.0, 255.0) as u8;
            if a > 0 {
                let scale = 255.0 / acc_a;
                rgba[idx] = (acc_r * scale).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (acc_g * scale).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (acc_b * scale).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = a;
            }
        }
    }

    IconData {
        rgba,
        width: SIZE,
        height: SIZE,
    }
}

/// Paints the miniature Celaryr brand mark in the integrated titlebar and welcome header (matches `celaryr.svg`).
pub fn paint_celaryr_brand_mark(painter: &Painter, center: Pos2, size: f32, tokens: &ThemeTokens) {
    let half = size * 0.5;
    let rect = Rect::from_center_size(center, vec2(size, size));
    let rounding = CornerRadius::same((size * 0.24).round() as u8);
    let border_w = (size * 0.058).max(1.1);
    let arc_w = (size * 0.095).max(1.7);

    painter.rect_filled(rect, rounding, tokens.bg_elevated);
    painter.rect_stroke(
        rect,
        rounding,
        Stroke::new(border_w, tokens.accent),
        StrokeKind::Inside,
    );

    // Smooth open C-arc
    let r = half * 0.46;
    let start_angle = 0.82f32;
    let end_angle = 2.0 * PI - 0.82f32;
    let steps = 24;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start_angle + t * (end_angle - start_angle);
        pts.push(pos2(center.x + r * a.cos(), center.y + r * a.sin()));
    }
    painter.add(Shape::line(pts, Stroke::new(arc_w, tokens.text_primary)));

    // Warm orange accent dot
    painter.circle_filled(
        pos2(center.x + half * 0.34, center.y),
        (size * 0.085).max(1.5),
        tokens.accent,
    );
}

/// Document outline with folded corner and plus sign (for "New project...").
pub fn paint_file_plus_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.4, color);
    let outline = vec![
        pos2(c.x - 4.8, c.y - 6.5),
        pos2(c.x + 1.4, c.y - 6.5),
        pos2(c.x + 4.8, c.y - 3.1),
        pos2(c.x + 4.8, c.y + 6.5),
        pos2(c.x - 4.8, c.y + 6.5),
        pos2(c.x - 4.8, c.y - 6.5),
    ];
    painter.add(Shape::line(outline, s));
    // Folded corner
    painter.add(Shape::line(
        vec![
            pos2(c.x + 1.4, c.y - 6.5),
            pos2(c.x + 1.4, c.y - 3.1),
            pos2(c.x + 4.8, c.y - 3.1),
        ],
        s,
    ));
    // Plus sign inside page
    let py = c.y + 1.6;
    painter.line_segment([pos2(c.x - 2.3, py), pos2(c.x + 2.3, py)], s);
    painter.line_segment([pos2(c.x, py - 2.3), pos2(c.x, py + 2.3)], s);
}

/// Clean folder silhouette icon (for "Open project...").
pub fn paint_folder_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.4, color);
    let pts = vec![
        pos2(c.x - 6.2, c.y - 3.8),
        pos2(c.x - 6.2, c.y - 4.8),
        pos2(c.x - 1.5, c.y - 4.8),
        pos2(c.x - 0.1, c.y - 3.1),
        pos2(c.x + 6.2, c.y - 3.1),
        pos2(c.x + 6.2, c.y + 5.0),
        pos2(c.x - 6.2, c.y + 5.0),
        pos2(c.x - 6.2, c.y - 3.8),
    ];
    painter.add(Shape::line(pts, s));
}

/// Four-point star plus small secondary sparkle (for "Open demo project").
pub fn paint_sparkles_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    // Main star slightly left-down
    let mc = pos2(c.x - 1.2, c.y + 0.8);
    let ro = 5.4;
    let ri = 1.6;
    let main_pts = vec![
        pos2(mc.x, mc.y - ro),
        pos2(mc.x + ri, mc.y - ri),
        pos2(mc.x + ro, mc.y),
        pos2(mc.x + ri, mc.y + ri),
        pos2(mc.x, mc.y + ro),
        pos2(mc.x - ri, mc.y + ri),
        pos2(mc.x - ro, mc.y),
        pos2(mc.x - ri, mc.y - ri),
        pos2(mc.x, mc.y - ro),
    ];
    painter.add(Shape::line(main_pts, s));
    // Secondary tiny sparkle top-right
    let sc = pos2(c.x + 4.8, c.y - 4.4);
    let sr = 2.2;
    painter.line_segment([pos2(sc.x - sr, sc.y), pos2(sc.x + sr, sc.y)], s);
    painter.line_segment([pos2(sc.x, sc.y - sr), pos2(sc.x, sc.y + sr)], s);
}

/// Circular history / recovery clock icon (for crash recovery card).
pub fn paint_history_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.4, color);
    let r = 5.2;
    let steps = 18;
    let start = 0.65f32;
    let end = 2.0 * PI - 0.15f32;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start + t * (end - start);
        pts.push(pos2(c.x + r * a.cos(), c.y + r * a.sin()));
    }
    painter.add(Shape::line(pts, s));
    // Arrowhead at the top-left gap
    painter.add(Shape::line(
        vec![
            pos2(c.x + 1.5, c.y - r - 1.2),
            pos2(c.x + 4.9, c.y - 1.2),
            pos2(c.x + 2.0, c.y + 0.5),
        ],
        Stroke::new(1.2, color),
    ));
    // Clock hands
    painter.line_segment([c, pos2(c.x, c.y - 2.6)], s);
    painter.line_segment([c, pos2(c.x + 2.1, c.y + 1.2)], s);
}

/// Sleek curved Undo arrow (`1.4 px` stroke).
pub fn paint_undo_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.4, color);
    // Arrowhead pointing left-up
    painter.add(Shape::line(
        vec![
            pos2(c.x - 1.5, c.y - 4.5),
            pos2(c.x - 5.0, c.y - 1.5),
            pos2(c.x - 1.5, c.y + 1.5),
        ],
        s,
    ));
    // Curved tail sweeping right and down
    painter.add(Shape::line(
        vec![
            pos2(c.x - 4.5, c.y - 1.5),
            pos2(c.x + 1.8, c.y - 1.5),
            pos2(c.x + 4.5, c.y + 0.3),
            pos2(c.x + 4.5, c.y + 3.0),
            pos2(c.x + 2.0, c.y + 4.5),
        ],
        s,
    ));
}

/// Sleek curved Redo arrow (`1.4 px` stroke).
pub fn paint_redo_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.4, color);
    // Arrowhead pointing right-up
    painter.add(Shape::line(
        vec![
            pos2(c.x + 1.5, c.y - 4.5),
            pos2(c.x + 5.0, c.y - 1.5),
            pos2(c.x + 1.5, c.y + 1.5),
        ],
        s,
    ));
    // Curved tail sweeping left and down
    painter.add(Shape::line(
        vec![
            pos2(c.x + 4.5, c.y - 1.5),
            pos2(c.x - 1.8, c.y - 1.5),
            pos2(c.x - 4.5, c.y + 0.3),
            pos2(c.x - 4.5, c.y + 3.0),
            pos2(c.x - 2.0, c.y + 4.5),
        ],
        s,
    ));
}

/// Antigravity-style left sidebar panel toggle icon.
pub fn paint_panel_left_icon(painter: &Painter, c: Pos2, color: Color32, active: bool) {
    let r = Rect::from_center_size(c, vec2(13.0, 11.0));
    let s = Stroke::new(1.25, color);
    if active {
        let left_pane = Rect::from_min_max(r.left_top(), pos2(r.left() + 4.2, r.bottom()));
        painter.rect_filled(left_pane, CornerRadius::same(1), color);
    }
    painter.rect_stroke(r, CornerRadius::same(2), s, StrokeKind::Middle);
    painter.line_segment(
        [pos2(r.left() + 4.2, r.top()), pos2(r.left() + 4.2, r.bottom())],
        s,
    );
}

/// Antigravity-style bottom panel (Timeline) toggle icon.
pub fn paint_panel_bottom_icon(painter: &Painter, c: Pos2, color: Color32, active: bool) {
    let r = Rect::from_center_size(c, vec2(13.0, 11.0));
    let s = Stroke::new(1.25, color);
    if active {
        let bottom_pane = Rect::from_min_max(pos2(r.left(), r.bottom() - 3.8), r.right_bottom());
        painter.rect_filled(bottom_pane, CornerRadius::same(1), color);
    }
    painter.rect_stroke(r, CornerRadius::same(2), s, StrokeKind::Middle);
    painter.line_segment(
        [
            pos2(r.left(), r.bottom() - 3.8),
            pos2(r.right(), r.bottom() - 3.8),
        ],
        s,
    );
}

/// Antigravity-style right sidebar (Inspector / Library) toggle icon.
pub fn paint_panel_right_icon(painter: &Painter, c: Pos2, color: Color32, active: bool) {
    let r = Rect::from_center_size(c, vec2(13.0, 11.0));
    let s = Stroke::new(1.25, color);
    if active {
        let right_pane = Rect::from_min_max(pos2(r.right() - 4.2, r.top()), r.right_bottom());
        painter.rect_filled(right_pane, CornerRadius::same(1), color);
    }
    painter.rect_stroke(r, CornerRadius::same(2), s, StrokeKind::Middle);
    painter.line_segment(
        [
            pos2(r.right() - 4.2, r.top()),
            pos2(r.right() - 4.2, r.bottom()),
        ],
        s,
    );
}

/// Overlapping rings icon for Onion Skin (Papel Cebolla).
pub fn paint_onion_skin_icon(painter: &Painter, c: Pos2, color: Color32, active: bool) {
    let s = Stroke::new(1.3, color);
    let faded = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), if active { 150 } else { 110 });
    painter.circle_stroke(pos2(c.x - 2.6, c.y), 4.0, Stroke::new(1.2, faded));
    painter.circle_stroke(pos2(c.x + 2.6, c.y), 4.0, s);
    if active {
        painter.circle_filled(
            pos2(c.x + 2.6, c.y),
            1.6,
            color,
        );
    }
}

/// Four-corner frame icon for Fit Stage to Window.
pub fn paint_fit_view_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    let d = 5.5;
    let arm = 3.0;
    // Top-left
    painter.add(Shape::line(
        vec![
            pos2(c.x - d, c.y - d + arm),
            pos2(c.x - d, c.y - d),
            pos2(c.x - d + arm, c.y - d),
        ],
        s,
    ));
    // Top-right
    painter.add(Shape::line(
        vec![
            pos2(c.x + d - arm, c.y - d),
            pos2(c.x + d, c.y - d),
            pos2(c.x + d, c.y - d + arm),
        ],
        s,
    ));
    // Bottom-right
    painter.add(Shape::line(
        vec![
            pos2(c.x + d, c.y + d - arm),
            pos2(c.x + d, c.y + d),
            pos2(c.x + d - arm, c.y + d),
        ],
        s,
    ));
    // Bottom-left
    painter.add(Shape::line(
        vec![
            pos2(c.x - d + arm, c.y + d),
            pos2(c.x - d, c.y + d),
            pos2(c.x - d, c.y + d - arm),
        ],
        s,
    ));
}

/// Minimal crisp gear/sliders icon for Settings (Configuración).
pub fn paint_settings_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    // Clean 2-slider equalizer / preferences glyph (crisp at 14px without pixel-aliasing gear teeth)
    // Top slider
    painter.line_segment([pos2(c.x - 5.5, c.y - 3.0), pos2(c.x + 5.5, c.y - 3.0)], s);
    painter.circle_filled(pos2(c.x - 2.0, c.y - 3.0), 2.1, color);
    // Bottom slider
    painter.line_segment([pos2(c.x - 5.5, c.y + 3.0), pos2(c.x + 5.5, c.y + 3.0)], s);
    painter.circle_filled(pos2(c.x + 2.0, c.y + 3.0), 2.1, color);
}

/// Minimalist window Minimize glyph (`—`).
pub fn paint_window_minimize_icon(painter: &Painter, c: Pos2, color: Color32) {
    painter.line_segment(
        [pos2(c.x - 5.0, c.y + 0.5), pos2(c.x + 5.0, c.y + 0.5)],
        Stroke::new(1.25, color),
    );
}

/// Minimalist window Maximize glyph (`□`).
pub fn paint_window_maximize_icon(painter: &Painter, c: Pos2, color: Color32) {
    let r = Rect::from_center_size(c, vec2(9.0, 9.0));
    painter.rect_stroke(r, CornerRadius::same(1), Stroke::new(1.25, color), StrokeKind::Middle);
}

/// Minimalist window Restore (unmaximize) glyph (overlapping squares).
pub fn paint_window_restore_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.2, color);
    let front = Rect::from_center_size(pos2(c.x - 1.2, c.y + 1.2), vec2(7.5, 7.5));
    painter.rect_stroke(front, CornerRadius::same(1), s, StrokeKind::Middle);
    // Back top-right corner
    painter.add(Shape::line(
        vec![
            pos2(front.left() + 2.5, front.top()),
            pos2(front.left() + 2.5, front.top() - 2.4),
            pos2(front.right() + 2.4, front.top() - 2.4),
            pos2(front.right() + 2.4, front.bottom() - 2.5),
            pos2(front.right(), front.bottom() - 2.5),
        ],
        s,
    ));
}

/// Minimalist window Close glyph (`×`).
pub fn paint_window_close_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    let d = 4.5;
    painter.line_segment([pos2(c.x - d, c.y - d), pos2(c.x + d, c.y + d)], s);
    painter.line_segment([pos2(c.x + d, c.y - d), pos2(c.x - d, c.y + d)], s);
}

/// Draws refined, crisp `1.5–1.7 px` vector icons for the left drawing toolbar.
pub fn paint_tool_vector_icon(painter: &Painter, c: Pos2, tool: ToolKind, color: Color32) {
    let s = Stroke::new(1.55, color);
    match tool {
        ToolKind::Selection => {
            let pts = vec![
                pos2(c.x - 4.5, c.y - 6.5),
                pos2(c.x + 5.5, c.y + 1.2),
                pos2(c.x + 0.8, c.y + 1.8),
                pos2(c.x - 1.8, c.y + 6.5),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        ToolKind::Subselection => {
            let pts = vec![
                pos2(c.x - 4.5, c.y - 6.5),
                pos2(c.x + 5.5, c.y + 1.2),
                pos2(c.x + 0.8, c.y + 1.8),
                pos2(c.x - 1.8, c.y + 6.5),
                pos2(c.x - 4.5, c.y - 6.5),
            ];
            painter.add(Shape::line(pts, s));
        }
        ToolKind::FreeTransform => {
            let r = Rect::from_center_size(c, vec2(11.0, 11.0));
            painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.3, color), StrokeKind::Middle);
            for pt in [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()] {
                let h = Rect::from_center_size(pt, vec2(3.4, 3.4));
                painter.rect_filled(h, CornerRadius::same(1), color);
            }
        }
        ToolKind::Lasso => {
            let loop_pts = vec![
                pos2(c.x - 1.5, c.y + 3.0),
                pos2(c.x - 5.5, c.y + 0.5),
                pos2(c.x - 5.2, c.y - 3.8),
                pos2(c.x - 0.5, c.y - 5.8),
                pos2(c.x + 5.0, c.y - 3.8),
                pos2(c.x + 5.5, c.y + 0.5),
                pos2(c.x + 1.5, c.y + 3.2),
                pos2(c.x - 1.5, c.y + 3.0),
            ];
            painter.add(Shape::line(loop_pts, s));
            painter.circle_stroke(pos2(c.x - 1.5, c.y + 4.4), 1.5, s);
            painter.line_segment([pos2(c.x - 0.2, c.y + 5.4), pos2(c.x + 2.8, c.y + 6.8)], s);
        }
        ToolKind::Pen => {
            // Classic Bézier fountain-pen nib
            let nib = vec![
                pos2(c.x, c.y - 6.8),
                pos2(c.x + 4.8, c.y + 0.8),
                pos2(c.x + 2.8, c.y + 5.8),
                pos2(c.x - 2.8, c.y + 5.8),
                pos2(c.x - 4.8, c.y + 0.8),
                pos2(c.x, c.y - 6.8),
            ];
            painter.add(Shape::line(nib, s));
            painter.line_segment([pos2(c.x, c.y - 6.5), pos2(c.x, c.y + 0.2)], s);
            painter.circle_stroke(pos2(c.x, c.y + 1.4), 1.4, s);
        }
        ToolKind::InkBottle => {
            // Ink bottle body + narrow neck + droplet
            let neck = Rect::from_center_size(pos2(c.x - 0.8, c.y - 4.8), vec2(5.2, 2.5));
            painter.rect_stroke(neck, CornerRadius::same(1), s, StrokeKind::Middle);
            let body = vec![
                pos2(c.x - 3.4, c.y - 3.5),
                pos2(c.x + 1.8, c.y - 3.5),
                pos2(c.x + 3.8, c.y + 0.2),
                pos2(c.x + 3.2, c.y + 5.6),
                pos2(c.x - 4.8, c.y + 5.6),
                pos2(c.x - 5.4, c.y + 0.2),
                pos2(c.x - 3.4, c.y - 3.5),
            ];
            painter.add(Shape::line(body, s));
            painter.circle_filled(pos2(c.x + 5.6, c.y + 3.4), 1.6, color);
        }
        ToolKind::Eyedropper => {
            let body = vec![
                pos2(c.x - 5.5, c.y + 5.5),
                pos2(c.x - 3.8, c.y + 1.8),
                pos2(c.x + 1.8, c.y - 3.8),
                pos2(c.x + 3.8, c.y - 1.8),
                pos2(c.x - 1.8, c.y + 3.8),
                pos2(c.x - 5.5, c.y + 5.5),
            ];
            painter.add(Shape::line(body, s));
            painter.circle_filled(pos2(c.x + 4.4, c.y - 4.4), 2.3, color);
        }
        ToolKind::GradientTransform => {
            let box_rect = Rect::from_center_size(c, vec2(11.0, 9.0));
            painter.rect_stroke(box_rect, CornerRadius::same(1), s, StrokeKind::Middle);
            painter.line_segment(
                [pos2(c.x - 5.5, c.y), pos2(c.x + 5.5, c.y)],
                Stroke::new(1.1, color),
            );
            painter.circle_filled(pos2(c.x - 3.0, c.y), 1.9, color);
            painter.circle_stroke(pos2(c.x + 3.0, c.y), 1.9, s);
            painter.line_segment([pos2(c.x - 1.0, c.y - 4.5), pos2(c.x - 1.0, c.y + 4.5)], Stroke::new(0.9, color));
            painter.line_segment([pos2(c.x + 1.8, c.y - 4.5), pos2(c.x + 1.8, c.y + 4.5)], Stroke::new(0.9, color));
        }
        ToolKind::WidthTool => {
            // Tapered variable-width ribbon + cross handle bar
            let top = vec![
                pos2(c.x - 6.0, c.y + 0.2),
                pos2(c.x - 2.0, c.y - 3.2),
                pos2(c.x + 2.0, c.y - 3.2),
                pos2(c.x + 6.0, c.y + 0.2),
            ];
            let bot = vec![
                pos2(c.x - 6.0, c.y + 0.8),
                pos2(c.x - 2.0, c.y + 4.2),
                pos2(c.x + 2.0, c.y + 4.2),
                pos2(c.x + 6.0, c.y + 0.8),
            ];
            painter.add(Shape::line(top, s));
            painter.add(Shape::line(bot, s));
            painter.line_segment(
                [pos2(c.x, c.y - 5.5), pos2(c.x, c.y + 6.5)],
                Stroke::new(1.1, color),
            );
            painter.circle_filled(pos2(c.x, c.y - 5.2), 1.5, color);
            painter.circle_filled(pos2(c.x, c.y + 6.2), 1.5, color);
        }
        ToolKind::Pencil => {
            // Angled pencil body + pointed tip
            let pts = vec![
                pos2(c.x - 6.0, c.y + 6.0),
                pos2(c.x - 4.5, c.y + 1.5),
                pos2(c.x + 3.0, c.y - 6.0),
                pos2(c.x + 6.0, c.y - 3.0),
                pos2(c.x - 1.5, c.y + 4.5),
                pos2(c.x - 6.0, c.y + 6.0),
            ];
            painter.add(Shape::line(pts, s));
            painter.line_segment([pos2(c.x + 1.2, c.y - 4.2), pos2(c.x + 4.2, c.y - 1.2)], s);
        }
        ToolKind::Brush => {
            // Smooth calligraphic S-stroke
            let pts = vec![
                pos2(c.x - 6.0, c.y + 4.5),
                pos2(c.x - 3.5, c.y - 0.5),
                pos2(c.x - 0.5, c.y - 3.5),
                pos2(c.x + 2.5, c.y + 1.5),
                pos2(c.x + 5.0, c.y + 0.5),
                pos2(c.x + 6.5, c.y - 3.5),
            ];
            painter.add(Shape::line(pts, Stroke::new(2.1, color)));
        }
        ToolKind::Line => {
            painter.line_segment([pos2(c.x - 6.0, c.y + 5.5), pos2(c.x + 6.0, c.y - 5.5)], s);
            painter.circle_filled(pos2(c.x - 6.0, c.y + 5.5), 1.8, color);
            painter.circle_filled(pos2(c.x + 6.0, c.y - 5.5), 1.8, color);
        }
        ToolKind::Oval => {
            painter.circle_stroke(c, 6.2, s);
        }
        ToolKind::Rectangle => {
            painter.rect_stroke(
                Rect::from_center_size(c, vec2(12.5, 9.5)),
                CornerRadius::same(2),
                s,
                StrokeKind::Middle,
            );
        }
        ToolKind::Polystar => {
            let mut pts = Vec::with_capacity(11);
            for i in 0..=10 {
                let r = if i % 2 == 0 { 6.5 } else { 3.0 };
                let a = (i as f32 * std::f32::consts::PI / 5.0) - std::f32::consts::FRAC_PI_2;
                pts.push(pos2(c.x + r * a.cos(), c.y + r * a.sin()));
            }
            painter.add(Shape::line(pts, s));
        }
        ToolKind::Text => {
            let ts = Stroke::new(1.8, color);
            painter.line_segment([pos2(c.x - 5.2, c.y - 5.2), pos2(c.x + 5.2, c.y - 5.2)], ts);
            painter.line_segment([pos2(c.x, c.y - 5.2), pos2(c.x, c.y + 5.8)], ts);
            painter.line_segment([pos2(c.x - 2.4, c.y + 5.8), pos2(c.x + 2.4, c.y + 5.8)], s);
        }
        ToolKind::PaintBucket => {
            // Tilted bucket polygon + paint drop
            let pts = vec![
                pos2(c.x - 5.5, c.y - 0.5),
                pos2(c.x - 0.5, c.y - 5.5),
                pos2(c.x + 4.5, c.y - 0.5),
                pos2(c.x - 0.5, c.y + 4.5),
                pos2(c.x - 5.5, c.y - 0.5),
            ];
            painter.add(Shape::line(pts, s));
            // Drop on right
            painter.circle_filled(pos2(c.x + 5.5, c.y + 4.0), 2.1, color);
        }
        ToolKind::Eraser => {
            // Angled two-part eraser
            let pts = vec![
                pos2(c.x - 5.5, c.y + 2.5),
                pos2(c.x + 1.0, c.y - 4.5),
                pos2(c.x + 6.0, c.y + 0.2),
                pos2(c.x + 1.5, c.y + 5.0),
                pos2(c.x - 3.2, c.y + 5.0),
                pos2(c.x - 5.5, c.y + 2.5),
            ];
            painter.add(Shape::line(pts, s));
            painter.line_segment([pos2(c.x - 2.2, c.y - 0.8), pos2(c.x + 2.6, c.y + 3.8)], s);
        }
    }
}

/// Compact vector eye icon for layer visibility toggles (`~12×7 px`).
pub fn paint_eye_icon(painter: &Painter, c: Pos2, color: Color32, visible: bool) {
    let s = Stroke::new(1.25, color);
    let top = vec![
        pos2(c.x - 5.8, c.y),
        pos2(c.x - 3.2, c.y - 2.9),
        pos2(c.x, c.y - 3.7),
        pos2(c.x + 3.2, c.y - 2.9),
        pos2(c.x + 5.8, c.y),
    ];
    let bot = vec![
        pos2(c.x - 5.8, c.y),
        pos2(c.x - 3.2, c.y + 2.9),
        pos2(c.x, c.y + 3.7),
        pos2(c.x + 3.2, c.y + 2.9),
        pos2(c.x + 5.8, c.y),
    ];
    painter.add(Shape::line(top, s));
    painter.add(Shape::line(bot, s));
    if visible {
        painter.circle_filled(c, 1.8, color);
    } else {
        painter.line_segment(
            [pos2(c.x - 5.0, c.y + 4.5), pos2(c.x + 5.0, c.y - 4.5)],
            Stroke::new(1.35, color),
        );
    }
}

/// Compact vector padlock icon for layer lock toggles.
pub fn paint_lock_icon(painter: &Painter, c: Pos2, color: Color32, locked: bool) {
    let s = Stroke::new(1.25, color);
    let body = Rect::from_center_size(pos2(c.x, c.y + 2.0), vec2(8.5, 6.2));
    let rounding = CornerRadius::same(1);

    if locked {
        painter.rect_filled(body, rounding, color);
        let shackle = vec![
            pos2(c.x - 2.5, body.top()),
            pos2(c.x - 2.5, c.y - 2.6),
            pos2(c.x - 1.5, c.y - 4.2),
            pos2(c.x, c.y - 4.6),
            pos2(c.x + 1.5, c.y - 4.2),
            pos2(c.x + 2.5, c.y - 2.6),
            pos2(c.x + 2.5, body.top()),
        ];
        painter.add(Shape::line(shackle, s));
    } else {
        painter.rect_stroke(body, rounding, s, StrokeKind::Middle);
        let shackle = vec![
            pos2(c.x - 2.5, body.top()),
            pos2(c.x - 2.5, c.y - 3.0),
            pos2(c.x - 1.5, c.y - 4.6),
            pos2(c.x, c.y - 5.0),
            pos2(c.x + 1.5, c.y - 4.6),
            pos2(c.x + 2.5, c.y - 3.4),
        ];
        painter.add(Shape::line(shackle, s));
    }
}

/// Compact vector outline square icon for layer outline-mode toggles (`9×9 px`).
pub fn paint_outline_icon(painter: &Painter, c: Pos2, color: Color32, active: bool) {
    let r = Rect::from_center_size(c, vec2(9.0, 9.0));
    let stroke_w = if active { 1.6 } else { 1.3 };
    painter.rect_stroke(
        r,
        CornerRadius::same(1),
        Stroke::new(stroke_w, color),
        StrokeKind::Middle,
    );
    if active {
        let inner = Rect::from_center_size(c, vec2(4.2, 4.2));
        painter.rect_stroke(
            inner,
            CornerRadius::same(1),
            Stroke::new(1.0, color),
            StrokeKind::Middle,
        );
    }
}

/// Brings selected element to the very front of the layer stack.
pub fn paint_bring_to_front_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    painter.line_segment([pos2(c.x - 5.0, c.y - 5.0), pos2(c.x + 5.0, c.y - 5.0)], s);
    painter.line_segment([pos2(c.x, c.y + 5.5), pos2(c.x, c.y - 2.5)], s);
    painter.add(Shape::line(
        vec![
            pos2(c.x - 3.6, c.y + 1.0),
            pos2(c.x, c.y - 2.8),
            pos2(c.x + 3.6, c.y + 1.0),
        ],
        s,
    ));
}

/// Brings selected element one step forward.
pub fn paint_bring_forward_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    painter.line_segment([pos2(c.x, c.y + 5.0), pos2(c.x, c.y - 4.0)], s);
    painter.add(Shape::line(
        vec![
            pos2(c.x - 4.0, c.y),
            pos2(c.x, c.y - 4.2),
            pos2(c.x + 4.0, c.y),
        ],
        s,
    ));
}

/// Sends selected element one step backward.
pub fn paint_send_backward_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    painter.line_segment([pos2(c.x, c.y - 5.0), pos2(c.x, c.y + 4.0)], s);
    painter.add(Shape::line(
        vec![
            pos2(c.x - 4.0, c.y),
            pos2(c.x, c.y + 4.2),
            pos2(c.x + 4.0, c.y),
        ],
        s,
    ));
}

/// Sends selected element to the very back of the layer stack.
pub fn paint_send_to_back_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    painter.line_segment([pos2(c.x - 5.0, c.y + 5.0), pos2(c.x + 5.0, c.y + 5.0)], s);
    painter.line_segment([pos2(c.x, c.y - 5.5), pos2(c.x, c.y + 2.5)], s);
    painter.add(Shape::line(
        vec![
            pos2(c.x - 3.6, c.y - 1.0),
            pos2(c.x, c.y + 2.8),
            pos2(c.x + 3.6, c.y - 1.0),
        ],
        s,
    ));
}

/// Align Left edges icon.
pub fn paint_align_left_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    painter.line_segment([pos2(c.x - 5.5, c.y - 5.5), pos2(c.x - 5.5, c.y + 5.5)], s);
    painter.rect_filled(Rect::from_min_size(pos2(c.x - 3.0, c.y - 4.0), vec2(8.5, 3.0)), CornerRadius::same(1), color);
    painter.rect_filled(Rect::from_min_size(pos2(c.x - 3.0, c.y + 1.0), vec2(5.5, 3.0)), CornerRadius::same(1), color);
}

/// Align Center Horizontally icon.
pub fn paint_align_center_h_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.2, color);
    painter.line_segment([pos2(c.x, c.y - 6.0), pos2(c.x, c.y + 6.0)], s);
    painter.rect_filled(Rect::from_center_size(pos2(c.x, c.y - 2.5), vec2(10.0, 3.0)), CornerRadius::same(1), color);
    painter.rect_filled(Rect::from_center_size(pos2(c.x, c.y + 2.5), vec2(6.5, 3.0)), CornerRadius::same(1), color);
}

/// Align Right edges icon.
pub fn paint_align_right_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    painter.line_segment([pos2(c.x + 5.5, c.y - 5.5), pos2(c.x + 5.5, c.y + 5.5)], s);
    painter.rect_filled(Rect::from_min_size(pos2(c.x - 5.5, c.y - 4.0), vec2(8.5, 3.0)), CornerRadius::same(1), color);
    painter.rect_filled(Rect::from_min_size(pos2(c.x - 2.5, c.y + 1.0), vec2(5.5, 3.0)), CornerRadius::same(1), color);
}

/// Align Top edges icon.
pub fn paint_align_top_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    painter.line_segment([pos2(c.x - 5.5, c.y - 5.5), pos2(c.x + 5.5, c.y - 5.5)], s);
    painter.rect_filled(Rect::from_min_size(pos2(c.x - 4.0, c.y - 3.0), vec2(3.0, 8.5)), CornerRadius::same(1), color);
    painter.rect_filled(Rect::from_min_size(pos2(c.x + 1.0, c.y - 3.0), vec2(3.0, 5.5)), CornerRadius::same(1), color);
}

/// Align Center Vertically icon.
pub fn paint_align_center_v_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.2, color);
    painter.line_segment([pos2(c.x - 6.0, c.y), pos2(c.x + 6.0, c.y)], s);
    painter.rect_filled(Rect::from_center_size(pos2(c.x - 2.5, c.y), vec2(3.0, 10.0)), CornerRadius::same(1), color);
    painter.rect_filled(Rect::from_center_size(pos2(c.x + 2.5, c.y), vec2(3.0, 6.5)), CornerRadius::same(1), color);
}

/// Align Bottom edges icon.
pub fn paint_align_bottom_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    painter.line_segment([pos2(c.x - 5.5, c.y + 5.5), pos2(c.x + 5.5, c.y + 5.5)], s);
    painter.rect_filled(Rect::from_min_size(pos2(c.x - 4.0, c.y - 5.5), vec2(3.0, 8.5)), CornerRadius::same(1), color);
    painter.rect_filled(Rect::from_min_size(pos2(c.x + 1.0, c.y - 2.5), vec2(3.0, 5.5)), CornerRadius::same(1), color);
}

/// Distribute Horizontally icon.
pub fn paint_distribute_h_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.2, color);
    painter.line_segment([pos2(c.x - 5.5, c.y - 5.5), pos2(c.x - 5.5, c.y + 5.5)], s);
    painter.line_segment([pos2(c.x + 5.5, c.y - 5.5), pos2(c.x + 5.5, c.y + 5.5)], s);
    painter.rect_filled(Rect::from_center_size(c, vec2(3.6, 8.0)), CornerRadius::same(1), color);
}

/// Distribute Vertically icon.
pub fn paint_distribute_v_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.2, color);
    painter.line_segment([pos2(c.x - 5.5, c.y - 5.5), pos2(c.x + 5.5, c.y - 5.5)], s);
    painter.line_segment([pos2(c.x - 5.5, c.y + 5.5), pos2(c.x + 5.5, c.y + 5.5)], s);
    painter.rect_filled(Rect::from_center_size(c, vec2(8.0, 3.6)), CornerRadius::same(1), color);
}

/// Flip Horizontally icon.
pub fn paint_flip_h_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.2, color);
    painter.line_segment([pos2(c.x, c.y - 5.5), pos2(c.x, c.y + 5.5)], s);
    let left_tri = vec![
        pos2(c.x - 2.0, c.y - 4.0),
        pos2(c.x - 2.0, c.y + 4.0),
        pos2(c.x - 6.0, c.y + 4.0),
    ];
    painter.add(Shape::convex_polygon(left_tri, color, Stroke::NONE));
    let right_tri = vec![
        pos2(c.x + 2.0, c.y - 4.0),
        pos2(c.x + 2.0, c.y + 4.0),
        pos2(c.x + 6.0, c.y + 4.0),
        pos2(c.x + 2.0, c.y - 4.0),
    ];
    painter.add(Shape::line(right_tri, s));
}

/// Flip Vertically icon.
pub fn paint_flip_v_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.2, color);
    painter.line_segment([pos2(c.x - 5.5, c.y), pos2(c.x + 5.5, c.y)], s);
    let top_tri = vec![
        pos2(c.x - 4.0, c.y - 2.0),
        pos2(c.x + 4.0, c.y - 2.0),
        pos2(c.x + 4.0, c.y - 6.0),
    ];
    painter.add(Shape::convex_polygon(top_tri, color, Stroke::NONE));
    let bot_tri = vec![
        pos2(c.x - 4.0, c.y + 2.0),
        pos2(c.x + 4.0, c.y + 2.0),
        pos2(c.x + 4.0, c.y + 6.0),
        pos2(c.x - 4.0, c.y + 2.0),
    ];
    painter.add(Shape::line(bot_tri, s));
}

/// Swap Fill / Stroke colors double-arrow icon.
pub fn paint_swap_colors_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.25, color);
    painter.line_segment([pos2(c.x - 5.0, c.y - 2.5), pos2(c.x + 5.0, c.y - 2.5)], s);
    painter.add(Shape::line(
        vec![
            pos2(c.x + 2.4, c.y - 5.0),
            pos2(c.x + 5.2, c.y - 2.5),
            pos2(c.x + 2.4, c.y),
        ],
        s,
    ));
    painter.line_segment([pos2(c.x + 5.0, c.y + 2.5), pos2(c.x - 5.0, c.y + 2.5)], s);
    painter.add(Shape::line(
        vec![
            pos2(c.x - 2.4, c.y),
            pos2(c.x - 5.2, c.y + 2.5),
            pos2(c.x - 2.4, c.y + 5.0),
        ],
        s,
    ));
}

/// Boolean Union icon (two overlapping filled squares).
pub fn paint_bool_union_icon(painter: &Painter, c: Pos2, color: Color32) {
    let r1 = Rect::from_min_size(pos2(c.x - 5.5, c.y - 5.5), vec2(7.5, 7.5));
    let r2 = Rect::from_min_size(pos2(c.x - 2.0, c.y - 2.0), vec2(7.5, 7.5));
    painter.rect_filled(r1, CornerRadius::same(1), color);
    painter.rect_filled(r2, CornerRadius::same(1), color);
}

/// Boolean Difference / Punch icon.
pub fn paint_bool_difference_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.2, color);
    let r1 = Rect::from_min_size(pos2(c.x - 5.5, c.y - 5.5), vec2(7.5, 7.5));
    let r2 = Rect::from_min_size(pos2(c.x - 2.0, c.y - 2.0), vec2(7.5, 7.5));
    painter.rect_filled(r1, CornerRadius::same(1), color);
    painter.rect_stroke(r2, CornerRadius::same(1), s, StrokeKind::Middle);
    painter.rect_filled(r2.shrink(1.2), CornerRadius::ZERO, Color32::from_rgba_unmultiplied(20, 22, 28, 220));
}

/// Boolean Intersection icon.
pub fn paint_bool_intersect_icon(painter: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.15, color);
    let r1 = Rect::from_min_size(pos2(c.x - 5.5, c.y - 5.5), vec2(7.5, 7.5));
    let r2 = Rect::from_min_size(pos2(c.x - 2.0, c.y - 2.0), vec2(7.5, 7.5));
    painter.rect_stroke(r1, CornerRadius::same(1), s, StrokeKind::Middle);
    painter.rect_stroke(r2, CornerRadius::same(1), s, StrokeKind::Middle);
    painter.rect_filled(r1.intersect(r2), CornerRadius::ZERO, color);
}

/// Boolean XOR / Exclude icon.
pub fn paint_bool_xor_icon(painter: &Painter, c: Pos2, color: Color32) {
    let r1 = Rect::from_min_size(pos2(c.x - 5.5, c.y - 5.5), vec2(7.5, 7.5));
    let r2 = Rect::from_min_size(pos2(c.x - 2.0, c.y - 2.0), vec2(7.5, 7.5));
    painter.rect_filled(r1, CornerRadius::same(1), color);
    painter.rect_filled(r2, CornerRadius::same(1), color);
    painter.rect_filled(r1.intersect(r2), CornerRadius::ZERO, Color32::from_rgba_unmultiplied(20, 22, 28, 230));
}
