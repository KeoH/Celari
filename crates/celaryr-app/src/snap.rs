//! Grid, rulers, draggable guides, and smart snapping calculations in Stage world coordinates.

use kurbo::{Point, Rect, Vec2};

/// User-configurable snapping, grid, ruler, and guide state.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapSettings {
    pub show_grid: bool,
    pub grid_size: f64,
    pub snap_to_grid: bool,
    pub show_rulers: bool,
    pub show_guides: bool,
    pub snap_to_guides: bool,
    pub snap_to_objects: bool,
    pub snap_to_stage: bool,
    pub guides_x: Vec<f64>,
    pub guides_y: Vec<f64>,
}

impl Default for SnapSettings {
    fn default() -> Self {
        Self {
            show_grid: false,
            grid_size: 32.0,
            snap_to_grid: false,
            show_rulers: false,
            show_guides: true,
            snap_to_guides: true,
            snap_to_objects: true,
            snap_to_stage: true,
            guides_x: Vec::new(),
            guides_y: Vec::new(),
        }
    }
}

impl SnapSettings {
    pub fn clear_guides(&mut self) {
        self.guides_x.clear();
        self.guides_y.clear();
    }

    pub fn any_snap_enabled(&self) -> bool {
        self.snap_to_grid || self.snap_to_guides || self.snap_to_objects || self.snap_to_stage
    }
}

/// Visual smart guide segment emitted during an interactive snap (in Stage world coordinates).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmartGuideLine {
    pub a: Point,
    pub b: Point,
}

/// Result of snapping a single world point.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapResult {
    pub point: Point,
    pub snapped_x: bool,
    pub snapped_y: bool,
    pub guide_lines: Vec<SmartGuideLine>,
}

#[derive(Debug, Clone, Copy)]
struct AxisCandidate {
    dist: f64,
    delta: f64,
    target: f64,
    line_span: Option<(f64, f64)>,
}

/// Snaps a single Stage world point independently on X and Y against guides, stage bounds/center,
/// neighbor object bboxes, and grid.
pub fn snap_point(
    pt: Point,
    settings: &SnapSettings,
    stage_size: (f64, f64),
    object_bboxes: &[Rect],
    tolerance_world: f64,
) -> SnapResult {
    if !settings.any_snap_enabled() || !tolerance_world.is_finite() || tolerance_world <= 0.0 {
        return SnapResult {
            point: pt,
            snapped_x: false,
            snapped_y: false,
            guide_lines: Vec::new(),
        };
    }

    let (w, h) = stage_size;
    let best_x = best_axis_snap_for_values(
        &[pt.x],
        pt.y,
        pt.y,
        true,
        settings,
        (w, h),
        object_bboxes,
        tolerance_world,
    );
    let best_y = best_axis_snap_for_values(
        &[pt.y],
        pt.x,
        pt.x,
        false,
        settings,
        (w, h),
        object_bboxes,
        tolerance_world,
    );

    let mut out = pt;
    let mut guide_lines = Vec::new();
    let snapped_x = if let Some(cx) = best_x {
        out.x += cx.delta;
        if let Some((y0, y1)) = cx.line_span {
            guide_lines.push(SmartGuideLine {
                a: Point::new(cx.target, y0),
                b: Point::new(cx.target, y1),
            });
        }
        true
    } else {
        false
    };

    let snapped_y = if let Some(cy) = best_y {
        out.y += cy.delta;
        if let Some((x0, x1)) = cy.line_span {
            guide_lines.push(SmartGuideLine {
                a: Point::new(x0, cy.target),
                b: Point::new(x1, cy.target),
            });
        }
        true
    } else {
        false
    };

    SnapResult {
        point: out,
        snapped_x,
        snapped_y,
        guide_lines,
    }
}

/// Adjusts `raw_delta` so the edges or center of `initial_bbox + raw_delta` snap cleanly to the
/// closest guide, stage edge/center, neighbor object bbox, or grid line.
pub fn snap_rect_delta(
    initial_bbox: Rect,
    raw_delta: Vec2,
    settings: &SnapSettings,
    stage_size: (f64, f64),
    other_bboxes: &[Rect],
    tolerance_world: f64,
) -> (Vec2, Vec<SmartGuideLine>) {
    if !settings.any_snap_enabled() || !tolerance_world.is_finite() || tolerance_world <= 0.0 {
        return (raw_delta, Vec::new());
    }

    let moved = Rect::new(
        initial_bbox.x0 + raw_delta.x,
        initial_bbox.y0 + raw_delta.y,
        initial_bbox.x1 + raw_delta.x,
        initial_bbox.y1 + raw_delta.y,
    );
    let moved_center = moved.center();

    let xs = [moved.x0, moved_center.x, moved.x1];
    let ys = [moved.y0, moved_center.y, moved.y1];

    let best_x = best_axis_snap_for_values(
        &xs,
        moved.y0,
        moved.y1,
        true,
        settings,
        stage_size,
        other_bboxes,
        tolerance_world,
    );
    let best_y = best_axis_snap_for_values(
        &ys,
        moved.x0,
        moved.x1,
        false,
        settings,
        stage_size,
        other_bboxes,
        tolerance_world,
    );

    let mut delta = raw_delta;
    let mut guides = Vec::new();

    if let Some(cx) = best_x {
        delta.x += cx.delta;
        if let Some((y0, y1)) = cx.line_span {
            guides.push(SmartGuideLine {
                a: Point::new(cx.target, y0),
                b: Point::new(cx.target, y1),
            });
        }
    }
    if let Some(cy) = best_y {
        delta.y += cy.delta;
        if let Some((x0, x1)) = cy.line_span {
            guides.push(SmartGuideLine {
                a: Point::new(x0, cy.target),
                b: Point::new(x1, cy.target),
            });
        }
    }

    (delta, guides)
}

#[allow(clippy::too_many_arguments)]
fn best_axis_snap_for_values(
    queries: &[f64],
    span_min: f64,
    span_max: f64,
    is_x: bool,
    settings: &SnapSettings,
    stage_size: (f64, f64),
    object_bboxes: &[Rect],
    tolerance: f64,
) -> Option<AxisCandidate> {
    let mut best: Option<AxisCandidate> = None;
    let mut consider = |query: f64, target: f64, line_span: Option<(f64, f64)>| {
        let d = (target - query).abs();
        if d <= tolerance && best.is_none_or(|b| d < b.dist) {
            best = Some(AxisCandidate {
                dist: d,
                delta: target - query,
                target,
                line_span,
            });
        }
    };

    let (w, h) = stage_size;
    let perp_len = if is_x { h } else { w };

    if settings.snap_to_guides {
        let list = if is_x {
            &settings.guides_x
        } else {
            &settings.guides_y
        };
        for &g in list {
            for &q in queries {
                consider(q, g, Some((0.0, perp_len)));
            }
        }
    }

    if settings.snap_to_stage {
        let axis_len = if is_x { w } else { h };
        for target in [0.0, axis_len * 0.5, axis_len] {
            for &q in queries {
                consider(q, target, Some((0.0, perp_len)));
            }
        }
    }

    if settings.snap_to_objects {
        for bb in object_bboxes {
            let (t0, tc, t1, o_min, o_max) = if is_x {
                (bb.x0, bb.center().x, bb.x1, bb.y0, bb.y1)
            } else {
                (bb.y0, bb.center().y, bb.y1, bb.x0, bb.x1)
            };
            let lo = span_min.min(o_min);
            let hi = span_max.max(o_max);
            for target in [t0, tc, t1] {
                for &q in queries {
                    consider(q, target, Some((lo, hi)));
                }
            }
        }
    }

    if settings.snap_to_grid && settings.grid_size.is_finite() && settings.grid_size >= 1.0 {
        let step = settings.grid_size;
        for &q in queries {
            let target = (q / step).round() * step;
            consider(q, target, None);
        }
    }

    best
}

/// Computes an uncluttered ruler tick step (in Stage units) for the active viewport zoom.
pub fn ruler_tick_step(zoom: f64) -> f64 {
    let target_stage = 80.0 / zoom.max(0.05);
    for step in [10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0] {
        if step >= target_stage {
            return step;
        }
    }
    2000.0
}
