//! Deterministic 2D boolean operations, self-intersection cleanup, stroke-to-fill expansion,
//! and closed-path offsetting backed by `i_overlay`.

use std::f64::consts::PI;

use celaryr_model::{FillRule, StrokeCap, StrokeJoin, StrokeStyle};
use i_overlay::core::fill_rule::FillRule as IoFillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::stroke::offset::StrokeOffset;
use i_overlay::mesh::float::style::{
    LineCap as IoLineCap, LineJoin as IoLineJoin, OutlineStyle as IoOutlineStyle,
    StrokeStyle as IoStrokeStyle,
};
use kurbo::{BezPath, PathEl, Point, Shape};

use crate::error::VectorError;
use crate::pencil::fit_polyline_to_bezpath;

/// Supported 2D boolean region operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanOp {
    Union,
    Difference,
    Intersection,
    Xor,
}

fn map_overlay_rule(op: BooleanOp) -> OverlayRule {
    match op {
        BooleanOp::Union => OverlayRule::Union,
        BooleanOp::Difference => OverlayRule::Difference,
        BooleanOp::Intersection => OverlayRule::Intersect,
        BooleanOp::Xor => OverlayRule::Xor,
    }
}

fn map_fill_rule(rule: FillRule) -> IoFillRule {
    match rule {
        FillRule::NonZero => IoFillRule::NonZero,
        FillRule::EvenOdd => IoFillRule::EvenOdd,
    }
}

fn map_line_join(join: StrokeJoin, miter_limit: f64) -> IoLineJoin<f64> {
    match join {
        StrokeJoin::Bevel => IoLineJoin::Bevel,
        StrokeJoin::Round => IoLineJoin::Round(0.18),
        StrokeJoin::Miter => {
            let limit = if miter_limit.is_finite() && miter_limit > 1.0 {
                miter_limit
            } else {
                4.0
            };
            let half_sin = (1.0 / limit).clamp(0.05, 0.99);
            let min_angle = (2.0 * half_sin.asin()).clamp(0.01 * PI, 0.99 * PI);
            IoLineJoin::Miter(min_angle)
        }
    }
}

fn map_line_cap(cap: StrokeCap) -> IoLineCap<[f64; 2]> {
    match cap {
        StrokeCap::Butt => IoLineCap::Butt,
        StrokeCap::Square => IoLineCap::Square,
        StrokeCap::Round => IoLineCap::Round(0.18),
    }
}

fn ensure_finite_path(path: &BezPath) -> Result<(), VectorError> {
    for el in path.elements() {
        let ok = match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => p.x.is_finite() && p.y.is_finite(),
            PathEl::QuadTo(p1, p2) => {
                p1.x.is_finite() && p1.y.is_finite() && p2.x.is_finite() && p2.y.is_finite()
            }
            PathEl::CurveTo(p1, p2, p3) => {
                p1.x.is_finite()
                    && p1.y.is_finite()
                    && p2.x.is_finite()
                    && p2.y.is_finite()
                    && p3.x.is_finite()
                    && p3.y.is_finite()
            }
            PathEl::ClosePath => true,
        };
        if !ok {
            return Err(VectorError::InvalidInput(
                "path contains non-finite coordinates".to_string(),
            ));
        }
    }
    Ok(())
}

fn flatten_subpaths(path: &BezPath, tolerance: f64) -> Result<Vec<(Vec<[f64; 2]>, bool)>, VectorError> {
    ensure_finite_path(path)?;
    let tol = if tolerance.is_finite() {
        tolerance.clamp(0.05, 4.0)
    } else {
        0.25
    };
    let mut subpaths = Vec::new();
    let mut cur: Vec<[f64; 2]> = Vec::new();

    let flush = |out: &mut Vec<(Vec<[f64; 2]>, bool)>, buf: &mut Vec<[f64; 2]>, mut closed: bool| {
        let mut pts = std::mem::take(buf);
        if pts.len() >= 2 {
            let a = pts[0];
            let b = pts[pts.len() - 1];
            let dx = a[0] - b[0];
            let dy = a[1] - b[1];
            if dx * dx + dy * dy <= 1e-6 {
                pts.pop();
                if pts.len() >= 3 {
                    closed = true;
                }
            }
        }
        let min_len = if closed { 3 } else { 2 };
        if pts.len() >= min_len {
            out.push((pts, closed));
        }
    };

    kurbo::flatten(path.path_elements(tol), tol, |el| match el {
        PathEl::MoveTo(p) => {
            if !cur.is_empty() {
                flush(&mut subpaths, &mut cur, false);
            }
            cur.push([p.x, p.y]);
        }
        PathEl::LineTo(p) => {
            if let Some(last) = cur.last() {
                let dx = p.x - last[0];
                let dy = p.y - last[1];
                if dx * dx + dy * dy <= 1e-8 {
                    return;
                }
            }
            cur.push([p.x, p.y]);
        }
        PathEl::ClosePath => {
            if !cur.is_empty() {
                flush(&mut subpaths, &mut cur, true);
            }
        }
        _ => {}
    });

    if !cur.is_empty() {
        flush(&mut subpaths, &mut cur, false);
    }

    Ok(subpaths)
}

fn flatten_closed_contours(path: &BezPath, tolerance: f64) -> Result<Vec<Vec<[f64; 2]>>, VectorError> {
    let subpaths = flatten_subpaths(path, tolerance)?;
    Ok(subpaths
        .into_iter()
        .filter_map(|(pts, _)| (pts.len() >= 3).then_some(pts))
        .collect())
}

fn shapes_to_bezpaths(shapes: Vec<Vec<Vec<[f64; 2]>>>, refit_accuracy: f64) -> Vec<BezPath> {
    let mut out = Vec::with_capacity(shapes.len());
    for shape in shapes {
        let mut path = BezPath::new();
        for contour in shape {
            if contour.len() < 3 {
                continue;
            }
            contour_to_bezpath(&contour, refit_accuracy, &mut path);
        }
        if !path.elements().is_empty() {
            out.push(path);
        }
    }
    out
}

fn combine_bezpaths(paths: Vec<BezPath>) -> BezPath {
    let mut combined = BezPath::new();
    for p in paths {
        combined.extend(p.elements().iter().copied());
    }
    combined
}

/// Converts a closed polygon contour into a clean `BezPath`, preserving sharp corners exactly
/// and refitting curved chains with cubic Béziers when `refit_accuracy > 0.0`.
fn contour_to_bezpath(contour: &[[f64; 2]], refit_accuracy: f64, out: &mut BezPath) {
    let n = contour.len();
    if n < 3 {
        return;
    }

    if !refit_accuracy.is_finite() || refit_accuracy <= 0.0 || n <= 6 {
        out.move_to((contour[0][0], contour[0][1]));
        for p in &contour[1..] {
            out.line_to((p[0], p[1]));
        }
        out.close_path();
        return;
    }

    let pts: Vec<Point> = contour.iter().map(|p| Point::new(p[0], p[1])).collect();
    let cos_corner = 35.0_f64.to_radians().cos();

    // Find sharp corner indices (turn angle > 35° or adjacent to a long straight segment).
    let mut corners: Vec<usize> = Vec::new();
    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let curr = pts[i];
        let next = pts[(i + 1) % n];
        let v0 = curr - prev;
        let v1 = next - curr;
        let l0 = v0.hypot();
        let l1 = v1.hypot();
        if l0 <= 1e-6 || l1 <= 1e-6 {
            continue;
        }
        let cos_theta = (v0.dot(v1) / (l0 * l1)).clamp(-1.0, 1.0);
        if cos_theta < cos_corner || l0 > 12.0 || l1 > 12.0 {
            corners.push(i);
        }
    }

    if corners.is_empty() {
        let mut ring = pts;
        ring.push(ring[0]);
        let fitted = fit_polyline_to_bezpath(&ring, refit_accuracy.clamp(0.1, 8.0), false);
        if fitted.elements().len() >= 2 {
            out.extend(fitted.elements().iter().copied());
            out.close_path();
        }
        return;
    }

    out.move_to(pts[corners[0]]);
    for k in 0..corners.len() {
        let start = corners[k];
        let end = corners[(k + 1) % corners.len()];
        let mut chain = Vec::new();
        let mut idx = start;
        loop {
            chain.push(pts[idx]);
            if idx == end && chain.len() > 1 {
                break;
            }
            idx = (idx + 1) % n;
            if chain.len() > n + 1 {
                break;
            }
        }

        if chain.len() <= 2 {
            out.line_to(pts[end]);
        } else if is_chain_nearly_straight(&chain, (refit_accuracy * 0.4).max(0.15)) {
            out.line_to(pts[end]);
        } else {
            let fitted = fit_polyline_to_bezpath(&chain, refit_accuracy.clamp(0.1, 8.0), false);
            for &el in fitted.elements() {
                if !matches!(el, PathEl::MoveTo(_)) {
                    out.push(el);
                }
            }
        }
    }
    out.close_path();
}

fn is_chain_nearly_straight(chain: &[Point], tol: f64) -> bool {
    let a = chain[0];
    let b = *chain.last().unwrap();
    let ab = b - a;
    let len_sq = ab.hypot2();
    if len_sq <= 1e-12 {
        return true;
    }
    let tol_sq = tol * tol;
    for &p in &chain[1..chain.len() - 1] {
        let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
        let proj = a + ab * t;
        if p.distance_squared(proj) > tol_sq {
            return false;
        }
    }
    true
}

/// Applies a 2D boolean operation between `subject` and `clip`, returning each disconnected
/// output region (outer boundary + holes) as its own closed [`kurbo::BezPath`].
pub fn boolean_op_shapes(
    subject: &BezPath,
    clip: &BezPath,
    op: BooleanOp,
    fill_rule: FillRule,
    flatten_tolerance: f64,
    refit_accuracy: f64,
) -> Result<Vec<BezPath>, VectorError> {
    let subj = flatten_closed_contours(subject, flatten_tolerance)?;
    let clp = flatten_closed_contours(clip, flatten_tolerance)?;
    let shapes = subj.overlay(&clp, map_overlay_rule(op), map_fill_rule(fill_rule));
    Ok(shapes_to_bezpaths(shapes, refit_accuracy))
}

/// Applies a 2D boolean operation between `subject` and `clip`, combining all output regions
/// into a single [`kurbo::BezPath`].
pub fn boolean_op(
    subject: &BezPath,
    clip: &BezPath,
    op: BooleanOp,
    fill_rule: FillRule,
    flatten_tolerance: f64,
    refit_accuracy: f64,
) -> Result<BezPath, VectorError> {
    let shapes = boolean_op_shapes(subject, clip, op, fill_rule, flatten_tolerance, refit_accuracy)?;
    Ok(combine_bezpaths(shapes))
}

/// Resolves self-intersections and cleans degenerate vertices in a closed path.
pub fn simplify_closed_path(
    path: &BezPath,
    fill_rule: FillRule,
    flatten_tolerance: f64,
    refit_accuracy: f64,
) -> Result<BezPath, VectorError> {
    let contours = flatten_closed_contours(path, flatten_tolerance)?;
    if contours.is_empty() {
        return Ok(BezPath::new());
    }
    let shapes = contours.simplify_shape(map_fill_rule(fill_rule));
    Ok(combine_bezpaths(shapes_to_bezpaths(shapes, refit_accuracy)))
}

/// Converts a stroked path into a closed filled outline contour (Convert Lines to Fills).
pub fn stroke_to_fill_outline(
    path: &BezPath,
    stroke: &StrokeStyle,
    flatten_tolerance: f64,
    refit_accuracy: f64,
) -> Result<BezPath, VectorError> {
    if !stroke.width.is_finite() || stroke.width <= 0.0 {
        return Err(VectorError::InvalidInput(
            "stroke width must be finite and > 0".to_string(),
        ));
    }
    let subpaths = flatten_subpaths(path, flatten_tolerance)?;
    if subpaths.is_empty() {
        return Ok(BezPath::new());
    }

    let mut acc_shapes: Vec<Vec<Vec<[f64; 2]>>> = Vec::new();
    for (pts, closed) in subpaths {
        let cap = map_line_cap(stroke.cap);
        let style = IoStrokeStyle::new(stroke.width)
            .start_cap(cap.clone())
            .end_cap(cap)
            .line_join(map_line_join(stroke.join, stroke.miter_limit));
        let out_shapes = pts.stroke(style, closed);
        if acc_shapes.is_empty() {
            acc_shapes = out_shapes;
        } else if !out_shapes.is_empty() {
            acc_shapes = acc_shapes.overlay(&out_shapes, OverlayRule::Union, IoFillRule::NonZero);
        }
    }

    Ok(combine_bezpaths(shapes_to_bezpaths(acc_shapes, refit_accuracy)))
}

/// Expands (`delta > 0`) or insets (`delta < 0`) a closed filled path.
pub fn offset_closed_path(
    path: &BezPath,
    delta: f64,
    join: StrokeJoin,
    flatten_tolerance: f64,
    refit_accuracy: f64,
) -> Result<BezPath, VectorError> {
    if !delta.is_finite() {
        return Err(VectorError::InvalidInput(
            "offset delta must be finite".to_string(),
        ));
    }
    if delta.abs() <= 1e-6 {
        ensure_finite_path(path)?;
        return Ok(path.clone());
    }
    let contours = flatten_closed_contours(path, flatten_tolerance)?;
    if contours.is_empty() {
        return Ok(BezPath::new());
    }
    let style = IoOutlineStyle::new(delta).line_join(map_line_join(join, 4.0));
    let shapes = contours.outline(&style);
    Ok(combine_bezpaths(shapes_to_bezpaths(shapes, refit_accuracy)))
}
