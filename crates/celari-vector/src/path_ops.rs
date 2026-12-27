//! Stroke and path post-processing operations: Smooth, Straighten, and Optimize.

use kurbo::{BezPath, PathEl, Point, Shape};

use crate::pencil::fit_polyline_to_bezpath;

/// Result returned by [`optimize_path`] summarizing segment count reduction.
#[derive(Debug, Clone, PartialEq)]
pub struct OptimizeReport {
    pub path: BezPath,
    pub segments_before: usize,
    pub segments_after: usize,
}

#[derive(Debug, Clone)]
struct FlattenedSubpath {
    points: Vec<Point>,
    closed: bool,
}

fn extract_flattened_subpaths(path: &BezPath, tolerance: f64) -> Vec<FlattenedSubpath> {
    let mut subpaths = Vec::new();
    let mut cur: Vec<Point> = Vec::new();
    let mut closed = false;
    let tol = tolerance.clamp(0.05, 4.0);

    kurbo::flatten(path.path_elements(tol), tol, |el| match el {
        PathEl::MoveTo(p) => {
            if !cur.is_empty() {
                flush_subpath(&mut subpaths, &mut cur, closed);
            }
            closed = false;
            if p.x.is_finite() && p.y.is_finite() {
                cur.push(p);
            }
        }
        PathEl::LineTo(p) => {
            if p.x.is_finite() && p.y.is_finite() {
                if cur.last().is_none_or(|&prev| prev.distance_squared(p) > 1e-8) {
                    cur.push(p);
                }
            }
        }
        PathEl::ClosePath => {
            closed = true;
            flush_subpath(&mut subpaths, &mut cur, true);
            closed = false;
        }
        _ => {}
    });

    if !cur.is_empty() {
        flush_subpath(&mut subpaths, &mut cur, closed);
    }
    subpaths
}

fn flush_subpath(out: &mut Vec<FlattenedSubpath>, cur: &mut Vec<Point>, mut closed: bool) {
    let mut pts = std::mem::take(cur);
    if pts.len() >= 2 && pts.first().unwrap().distance_squared(*pts.last().unwrap()) <= 1e-6 {
        pts.pop();
        if pts.len() >= 3 {
            closed = true;
        }
    }
    if pts.len() >= if closed { 3 } else { 2 } {
        out.push(FlattenedSubpath { points: pts, closed });
    }
}

/// Smooths jagged strokes using Laplacian smoothing passes scaled by `strength` (`0.0..=1.0`)
/// and refits clean cubic Bézier curves while preserving open endpoints.
pub fn smooth_path(path: &BezPath, strength: f64) -> BezPath {
    if path.elements().is_empty() {
        return BezPath::new();
    }
    let s = if strength.is_finite() {
        strength.clamp(0.1, 1.0)
    } else {
        0.5
    };
    let passes = (s * 4.0).round().clamp(1.0, 4.0) as usize;
    let alpha = 0.35 + 0.35 * s;
    let fit_acc = 0.6 + 1.4 * s;

    let subpaths = extract_flattened_subpaths(path, 0.35);
    if subpaths.is_empty() {
        return path.clone();
    }

    let mut out = BezPath::new();
    for sp in subpaths {
        let mut pts = sp.points;
        let n = pts.len();
        if n >= 3 {
            for _ in 0..passes {
                let prev = pts.clone();
                if sp.closed {
                    for i in 0..n {
                        let a = prev[(i + n - 1) % n];
                        let b = prev[i];
                        let c = prev[(i + 1) % n];
                        let avg = Point::new(0.5 * (a.x + c.x), 0.5 * (a.y + c.y));
                        pts[i] = b.lerp(avg, alpha);
                    }
                } else {
                    for i in 1..(n - 1) {
                        let a = prev[i - 1];
                        let b = prev[i];
                        let c = prev[i + 1];
                        let avg = Point::new(0.5 * (a.x + c.x), 0.5 * (a.y + c.y));
                        pts[i] = b.lerp(avg, alpha);
                    }
                }
            }
        }

        if sp.closed {
            pts.push(pts[0]);
        }
        let fitted = fit_polyline_to_bezpath(&pts, fit_acc, false);
        if fitted.elements().len() >= 2 {
            out.extend(fitted.elements().iter().copied());
            if sp.closed {
                out.close_path();
            }
        }
    }

    if out.elements().is_empty() {
        path.clone()
    } else {
        out
    }
}

/// Straightens hand-drawn wobbly shapes into crisp line segments by applying Ramer-Douglas-Peucker
/// simplification, merging nearly collinear consecutive edges, and snapping near-axis lines.
pub fn straighten_path(path: &BezPath, angle_tol_deg: f64, chord_tol: f64) -> BezPath {
    if path.elements().is_empty() {
        return BezPath::new();
    }
    let eps = if chord_tol.is_finite() {
        chord_tol.clamp(0.5, 40.0)
    } else {
        4.0
    };
    let ang_tol = if angle_tol_deg.is_finite() {
        angle_tol_deg.clamp(1.0, 45.0).to_radians()
    } else {
        15.0_f64.to_radians()
    };
    let cos_collinear = ang_tol.cos();

    let subpaths = extract_flattened_subpaths(path, 0.35);
    if subpaths.is_empty() {
        return path.clone();
    }

    let mut out = BezPath::new();
    for sp in subpaths {
        let mut pts = if sp.closed {
            simplify_closed_rdp(&sp.points, eps)
        } else {
            rdp(&sp.points, eps)
        };

        // Merge nearly collinear consecutive edges.
        let mut changed = true;
        while changed && pts.len() >= if sp.closed { 4 } else { 3 } {
            changed = false;
            let n = pts.len();
            let mut next = Vec::with_capacity(n);
            for i in 0..n {
                if !sp.closed && (i == 0 || i == n - 1) {
                    next.push(pts[i]);
                    continue;
                }
                let prev = pts[(i + n - 1) % n];
                let curr = pts[i];
                let succ = pts[(i + 1) % n];
                let v0 = curr - prev;
                let v1 = succ - curr;
                let l0 = v0.hypot();
                let l1 = v1.hypot();
                if l0 > 1e-6 && l1 > 1e-6 && (v0.dot(v1) / (l0 * l1)) > cos_collinear {
                    changed = true;
                    continue;
                }
                next.push(curr);
            }
            if next.len() >= if sp.closed { 3 } else { 2 } {
                pts = next;
            } else {
                break;
            }
        }

        // Gentle axis-alignment snap (within 6 degrees of horizontal/vertical).
        let axis_tan = 6.0_f64.to_radians().tan();
        if !sp.closed && pts.len() >= 2 {
            for i in 1..pts.len() {
                let d = pts[i] - pts[i - 1];
                if d.x.abs() > 1e-3 && (d.y.abs() / d.x.abs()) <= axis_tan {
                    pts[i].y = pts[i - 1].y;
                } else if d.y.abs() > 1e-3 && (d.x.abs() / d.y.abs()) <= axis_tan {
                    pts[i].x = pts[i - 1].x;
                }
            }
        }

        if pts.len() >= if sp.closed { 3 } else { 2 } {
            out.move_to(pts[0]);
            for &p in &pts[1..] {
                out.line_to(p);
            }
            if sp.closed {
                out.close_path();
            }
        }
    }

    if out.elements().is_empty() {
        path.clone()
    } else {
        out
    }
}

/// Reduces redundant Bézier segments while staying within `tolerance` stage units.
pub fn optimize_path(path: &BezPath, tolerance: f64) -> OptimizeReport {
    let segments_before = path.segments().count();
    if segments_before <= 2 {
        return OptimizeReport {
            path: path.clone(),
            segments_before,
            segments_after: segments_before,
        };
    }

    let tol = if tolerance.is_finite() {
        tolerance.clamp(0.25, 25.0)
    } else {
        1.5
    };
    let subpaths = extract_flattened_subpaths(path, 0.15);
    if subpaths.is_empty() {
        return OptimizeReport {
            path: path.clone(),
            segments_before,
            segments_after: segments_before,
        };
    }

    let mut candidate = BezPath::new();
    for sp in subpaths {
        let mut pts = sp.points;
        if sp.closed {
            pts.push(pts[0]);
        }
        let fitted = fit_polyline_to_bezpath(&pts, tol, true);
        if fitted.elements().len() >= 2 {
            candidate.extend(fitted.elements().iter().copied());
            if sp.closed {
                candidate.close_path();
            }
        }
    }

    let segments_after = candidate.segments().count();
    if !candidate.elements().is_empty() && segments_after < segments_before {
        OptimizeReport {
            path: candidate,
            segments_before,
            segments_after,
        }
    } else {
        OptimizeReport {
            path: path.clone(),
            segments_before,
            segments_after: segments_before,
        }
    }
}

/// Warps `path` from axis-aligned `src_bbox` onto the arbitrary quad `dst_corners = [TL, TR, BR, BL]`
/// using bilinear interpolation across all anchor and Bézier control points.
pub fn apply_envelope_quad(path: &BezPath, src_bbox: kurbo::Rect, dst_corners: [Point; 4]) -> BezPath {
    let w = src_bbox.width();
    let h = src_bbox.height();
    if w.abs() < 1e-6 || h.abs() < 1e-6 {
        return path.clone();
    }
    let [tl, tr, br, bl] = dst_corners;
    let warp = |p: Point| -> Point {
        let u = (p.x - src_bbox.x0) / w;
        let v = (p.y - src_bbox.y0) / h;
        let top = tl.lerp(tr, u);
        let bot = bl.lerp(br, u);
        top.lerp(bot, v)
    };
    let mut out = BezPath::new();
    for &el in path.elements() {
        match el {
            PathEl::MoveTo(p) => out.move_to(warp(p)),
            PathEl::LineTo(p) => out.line_to(warp(p)),
            PathEl::QuadTo(p1, p2) => out.quad_to(warp(p1), warp(p2)),
            PathEl::CurveTo(p1, p2, p3) => out.curve_to(warp(p1), warp(p2), warp(p3)),
            PathEl::ClosePath => out.close_path(),
        }
    }
    out
}

fn rdp(points: &[Point], epsilon: f64) -> Vec<Point> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let eps_sq = epsilon * epsilon;
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;

    let mut stack = vec![(0usize, points.len() - 1)];
    while let Some((lo, hi)) = stack.pop() {
        if hi <= lo + 1 {
            continue;
        }
        let a = points[lo];
        let b = points[hi];
        let mut max_d2 = -1.0f64;
        let mut max_idx = lo;
        for (i, &p) in points.iter().enumerate().take(hi).skip(lo + 1) {
            let d2 = point_to_segment_dist_sq(p, a, b);
            if d2 > max_d2 {
                max_d2 = d2;
                max_idx = i;
            }
        }
        if max_d2 > eps_sq {
            keep[max_idx] = true;
            stack.push((lo, max_idx));
            stack.push((max_idx, hi));
        }
    }

    points
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| keep[i].then_some(p))
        .collect()
}

fn simplify_closed_rdp(ring: &[Point], epsilon: f64) -> Vec<Point> {
    if ring.len() <= 4 {
        return ring.to_vec();
    }
    let p0 = ring[0];
    let mut far_idx = 1usize;
    let mut far_d2 = 0.0f64;
    for (i, &p) in ring.iter().enumerate().skip(1) {
        let d2 = p0.distance_squared(p);
        if d2 > far_d2 {
            far_d2 = d2;
            far_idx = i;
        }
    }
    let mut part1 = rdp(&ring[..=far_idx], epsilon);
    let mut tail = ring[far_idx..].to_vec();
    tail.push(ring[0]);
    let part2 = rdp(&tail, epsilon);

    part1.pop();
    part1.extend_from_slice(&part2[..part2.len().saturating_sub(1)]);
    if part1.len() >= 3 {
        part1
    } else {
        ring.to_vec()
    }
}

fn point_to_segment_dist_sq(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let len_sq = ab.hypot2();
    if len_sq <= 1e-12 {
        return p.distance_squared(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    p.distance_squared(proj)
}
