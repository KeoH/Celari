//! Variable-width Brush outline expansion (Audit A-01).
//!
//! Converts pressure-sensitive samples `(x, y, pressure)` into a closed, filled
//! `kurbo::BezPath` contour using a disk-envelope bitangent hull with circular
//! end caps and round outer joins.

use std::f64::consts::PI;

use celaryr_model::FillRule;
use kurbo::{Affine, Arc, BezPath, Circle, PathEl, Point, Shape, Vec2};

use crate::boolean::{BooleanOp, boolean_op, simplify_closed_path};
use crate::geom::segment_intersection;

/// Tip geometry for the Brush tool (`B`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum BrushTipShape {
    #[default]
    Circle,
    Calligraphic {
        angle_rad: f64,
        roundness: f64,
    },
    Square,
}

impl BrushTipShape {
    /// Default calligraphic nib (-30°, 35% roundness).
    pub fn calligraphic_default() -> Self {
        Self::Calligraphic {
            angle_rad: -30.0_f64.to_radians(),
            roundness: 0.35,
        }
    }
}

/// A single pressure-sensitive sample along a Brush stroke.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushSample {
    pub x: f64,
    pub y: f64,
    /// Normalized pen pressure in `0.0..=1.0`.
    pub pressure: f64,
}

impl BrushSample {
    pub const fn new(x: f64, y: f64, pressure: f64) -> Self {
        Self { x, y, pressure }
    }
}

/// Configuration for variable-width brush expansion, stabilization, and cleanup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushConfig {
    /// Minimum stroke diameter at `pressure == 0.0`.
    pub min_width: f64,
    /// Maximum stroke diameter at `pressure == 1.0`.
    pub max_width: f64,
    /// Approximation tolerance used when converting circular caps/joins into cubic Béziers.
    pub arc_tolerance: f64,
    /// Minimum distance between adjacent samples before deduplication.
    pub min_sample_distance: f64,
    /// Nib geometry (`Circle`, `Calligraphic`, or `Square`).
    pub tip_shape: BrushTipShape,
    /// Exponential smoothing factor in `0.0..=0.95`.
    pub smoothing: f64,
    /// Optional lazy-brush deadzone radius in stage units (`0.0` disables).
    pub lazy_radius: f64,
    /// Whether to resolve self-intersections with 2D union/simplify on commit.
    pub clean_self_intersections: bool,
    /// Whether brush diameter is locked to screen pixels (scaled by `1/zoom`).
    pub lock_size_to_zoom: bool,
}

impl Default for BrushConfig {
    fn default() -> Self {
        Self {
            min_width: 2.0,
            max_width: 16.0,
            arc_tolerance: 0.1,
            min_sample_distance: 0.5,
            tip_shape: BrushTipShape::Circle,
            smoothing: 0.35,
            lazy_radius: 0.0,
            clean_self_intersections: true,
            lock_size_to_zoom: false,
        }
    }
}

/// Online exponential + lazy-brush stabilizer over pressure-sensitive [`BrushSample`]s.
#[derive(Debug, Clone)]
pub struct BrushStabilizer {
    smoothing: f64,
    lazy_radius: f64,
    min_distance: f64,
    current_pos: Option<Point>,
    current_pressure: f64,
    last_raw: Option<BrushSample>,
    samples: Vec<BrushSample>,
}

impl BrushStabilizer {
    pub fn new(config: &BrushConfig) -> Self {
        let smoothing = if config.smoothing.is_finite() {
            config.smoothing.clamp(0.0, 0.95)
        } else {
            0.0
        };
        let lazy_radius = if config.lazy_radius.is_finite() {
            config.lazy_radius.max(0.0)
        } else {
            0.0
        };
        let min_distance = if config.min_sample_distance.is_finite() {
            config.min_sample_distance.max(0.25)
        } else {
            0.5
        };
        Self {
            smoothing,
            lazy_radius,
            min_distance,
            current_pos: None,
            current_pressure: 0.5,
            last_raw: None,
            samples: Vec::new(),
        }
    }

    pub fn samples(&self) -> &[BrushSample] {
        &self.samples
    }

    pub fn push(&mut self, sample: BrushSample) -> Option<BrushSample> {
        if !sample.x.is_finite() || !sample.y.is_finite() {
            return None;
        }
        let pressure = if sample.pressure.is_finite() {
            sample.pressure.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let raw = BrushSample::new(sample.x, sample.y, pressure);
        let raw_pt = Point::new(raw.x, raw.y);
        self.last_raw = Some(raw);

        let Some(prev) = self.current_pos else {
            self.current_pos = Some(raw_pt);
            self.current_pressure = pressure;
            self.samples.push(raw);
            return Some(raw);
        };

        let target = if self.lazy_radius > 0.0 {
            let delta = raw_pt - prev;
            let dist = delta.hypot();
            if dist <= self.lazy_radius {
                return None;
            }
            raw_pt - (delta / dist) * self.lazy_radius
        } else {
            raw_pt
        };

        let alpha = 1.0 - self.smoothing;
        let next_pt = prev + (target - prev) * alpha;
        let next_p = self.current_pressure + (pressure - self.current_pressure) * alpha;
        self.current_pos = Some(next_pt);
        self.current_pressure = next_p;

        if let Some(last) = self.samples.last() {
            let last_pt = Point::new(last.x, last.y);
            if last_pt.distance(next_pt) < self.min_distance {
                return None;
            }
        }
        let out = BrushSample::new(next_pt.x, next_pt.y, next_p);
        self.samples.push(out);
        Some(out)
    }

    pub fn finish(&mut self) -> Vec<BrushSample> {
        if self.lazy_radius <= 0.0
            && let (Some(raw), Some(last)) = (self.last_raw, self.samples.last())
        {
            let raw_pt = Point::new(raw.x, raw.y);
            let last_pt = Point::new(last.x, last.y);
            if raw_pt.distance(last_pt) > 1e-4 {
                self.samples.push(raw);
            }
        }
        self.samples.clone()
    }
}

#[derive(Debug, Clone, Copy)]
struct Disk {
    center: Point,
    radius: f64,
}

#[derive(Debug, Clone, Copy)]
struct BitangentSegment {
    left_dir: Vec2,
    right_dir: Vec2,
    left_start: Point,
    left_end: Point,
    right_start: Point,
    right_end: Point,
}

/// Expands a sequence of variable-pressure brush samples into a closed, filled
/// [`kurbo::BezPath`] outline according to `config.tip_shape`.
///
/// Guards against empty inputs, coincident samples, engulfed disks, zero widths,
/// and non-finite (`NaN`/`Inf`) coordinates or pressures.
pub fn expand_brush_stroke(samples: &[BrushSample], config: &BrushConfig) -> BezPath {
    match config.tip_shape {
        BrushTipShape::Circle => expand_circle_brush_stroke(samples, config),
        BrushTipShape::Calligraphic {
            angle_rad,
            roundness,
        } => {
            let r = if roundness.is_finite() {
                roundness.clamp(0.15, 1.0)
            } else {
                0.35
            };
            let a = if angle_rad.is_finite() {
                angle_rad
            } else {
                0.0
            };
            let to_iso = Affine::scale_non_uniform(1.0, 1.0 / r) * Affine::rotate(-a);
            let from_iso = Affine::rotate(a) * Affine::scale_non_uniform(1.0, r);
            let mapped: Vec<BrushSample> = samples
                .iter()
                .filter(|s| s.x.is_finite() && s.y.is_finite())
                .map(|s| {
                    let p = to_iso * Point::new(s.x, s.y);
                    BrushSample::new(p.x, p.y, s.pressure)
                })
                .collect();
            let circle_cfg = BrushConfig {
                tip_shape: BrushTipShape::Circle,
                ..*config
            };
            let mut path = expand_circle_brush_stroke(&mapped, &circle_cfg);
            path.apply_affine(from_iso);
            path
        }
        BrushTipShape::Square => expand_square_brush_stroke(samples, config),
    }
}

/// Expands a brush stroke and, when `config.clean_self_intersections` is enabled, resolves
/// self-intersections cleanly via `i_overlay` simplify.
pub fn expand_brush_stroke_clean(samples: &[BrushSample], config: &BrushConfig) -> BezPath {
    let raw = expand_brush_stroke(samples, config);
    if raw.elements().is_empty() || !config.clean_self_intersections {
        return raw;
    }
    match simplify_closed_path(&raw, FillRule::NonZero, 0.25, 0.45) {
        Ok(clean) if !clean.elements().is_empty() => clean,
        _ => raw,
    }
}

fn expand_square_brush_stroke(samples: &[BrushSample], config: &BrushConfig) -> BezPath {
    let min_w = if config.min_width.is_finite() {
        config.min_width.max(0.0)
    } else {
        0.0
    };
    let max_w = if config.max_width.is_finite() {
        config.max_width.max(min_w)
    } else {
        min_w
    };
    let mut disks: Vec<Disk> = Vec::with_capacity(samples.len());
    for s in samples {
        if !s.x.is_finite() || !s.y.is_finite() {
            continue;
        }
        let p = if s.pressure.is_finite() {
            s.pressure.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let radius = 0.5 * (min_w + (max_w - min_w) * p);
        if radius <= 1e-6 || !radius.is_finite() {
            continue;
        }
        let center = Point::new(s.x, s.y);
        if disks
            .last()
            .is_some_and(|d| d.center.distance(center) < config.min_sample_distance.max(0.25))
        {
            if let Some(last) = disks.last_mut() {
                last.radius = last.radius.max(radius);
            }
            continue;
        }
        disks.push(Disk { center, radius });
    }
    if disks.is_empty() {
        return BezPath::new();
    }
    if disks.len() == 1 {
        return square_path(disks[0]);
    }
    let mut acc = convex_hull_path(&two_square_corners(disks[0], disks[1]));
    for w in disks.windows(2).skip(1) {
        let seg_hull = convex_hull_path(&two_square_corners(w[0], w[1]));
        if let Ok(unioned) = boolean_op(&acc, &seg_hull, BooleanOp::Union, FillRule::NonZero, 0.25, 0.0)
            && !unioned.elements().is_empty()
        {
            acc = unioned;
        }
    }
    acc
}

fn square_path(d: Disk) -> BezPath {
    let mut p = BezPath::new();
    p.move_to((d.center.x - d.radius, d.center.y - d.radius));
    p.line_to((d.center.x + d.radius, d.center.y - d.radius));
    p.line_to((d.center.x + d.radius, d.center.y + d.radius));
    p.line_to((d.center.x - d.radius, d.center.y + d.radius));
    p.close_path();
    p
}

fn two_square_corners(a: Disk, b: Disk) -> [Point; 8] {
    [
        Point::new(a.center.x - a.radius, a.center.y - a.radius),
        Point::new(a.center.x + a.radius, a.center.y - a.radius),
        Point::new(a.center.x + a.radius, a.center.y + a.radius),
        Point::new(a.center.x - a.radius, a.center.y + a.radius),
        Point::new(b.center.x - b.radius, b.center.y - b.radius),
        Point::new(b.center.x + b.radius, b.center.y - b.radius),
        Point::new(b.center.x + b.radius, b.center.y + b.radius),
        Point::new(b.center.x - b.radius, b.center.y + b.radius),
    ]
}

fn convex_hull_path(points: &[Point]) -> BezPath {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));
    let cross = |o: Point, a: Point, b: Point| -> f64 { (a - o).cross(b - o) };
    let mut lower: Vec<Point> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Point> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    let mut path = BezPath::new();
    if let Some(&first) = lower.first() {
        path.move_to(first);
        for &p in &lower[1..] {
            path.line_to(p);
        }
        path.close_path();
    }
    path
}

fn expand_circle_brush_stroke(samples: &[BrushSample], config: &BrushConfig) -> BezPath {
    let min_w = if config.min_width.is_finite() {
        config.min_width.max(0.0)
    } else {
        0.0
    };
    let max_w = if config.max_width.is_finite() {
        config.max_width.max(min_w)
    } else {
        min_w
    };
    let arc_tol = if config.arc_tolerance.is_finite() {
        config.arc_tolerance.clamp(0.01, 2.0)
    } else {
        0.1
    };
    let min_step = if config.min_sample_distance.is_finite() {
        config.min_sample_distance.max(1e-4)
    } else {
        0.5
    };

    // 1. Sanitize inputs into finite disks and deduplicate near-coincident points.
    let mut raw_disks: Vec<Disk> = Vec::with_capacity(samples.len());
    for s in samples {
        if !s.x.is_finite() || !s.y.is_finite() {
            continue;
        }
        let p = if s.pressure.is_finite() {
            s.pressure.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let radius = 0.5 * (min_w + (max_w - min_w) * p);
        if !radius.is_finite() {
            continue;
        }
        let center = Point::new(s.x, s.y);
        if let Some(last) = raw_disks.last_mut() {
            if last.center.distance(center) < min_step {
                last.radius = last.radius.max(radius);
                continue;
            }
        }
        raw_disks.push(Disk { center, radius });
    }

    if raw_disks.is_empty() {
        return BezPath::new();
    }

    // Check if the entire stroke has negligible width.
    if raw_disks.iter().all(|d| d.radius <= 1e-6) {
        return BezPath::new();
    }

    // 2. Prune consecutively engulfed disks so every remaining consecutive pair has
    //    `d > |r_next - r_curr|` (guaranteeing valid external bitangents).
    let mut disks: Vec<Disk> = Vec::with_capacity(raw_disks.len());
    for disk in raw_disks {
        let mut skipped = false;
        while let Some(&prev) = disks.last() {
            let d = prev.center.distance(disk.center);
            if d + disk.radius <= prev.radius + 1e-6 {
                // New disk lies strictly inside `prev`.
                skipped = true;
                break;
            }
            if d + prev.radius <= disk.radius + 1e-6 {
                // New disk strictly engulfs `prev`.
                disks.pop();
            } else {
                break;
            }
        }
        if !skipped {
            disks.push(disk);
        }
    }

    if disks.is_empty() {
        return BezPath::new();
    }

    // Single disk (dot / tap): emit clean closed circle.
    if disks.len() == 1 {
        let d = disks[0];
        if d.radius <= 1e-6 {
            return BezPath::new();
        }
        return Circle::new(d.center, d.radius).to_path(arc_tol);
    }

    // 3. Compute exact external bitangents for every consecutive disk pair.
    let mut segs: Vec<BitangentSegment> = Vec::with_capacity(disks.len() - 1);
    for w in disks.windows(2) {
        let a = w[0];
        let b = w[1];
        let delta = b.center - a.center;
        let dist = delta.hypot();
        if dist <= 1e-9 || dist <= (a.radius - b.radius).abs() + 1e-9 {
            continue;
        }
        let u = delta / dist;
        let n = Vec2::new(-u.y, u.x);
        let cos_phi = ((a.radius - b.radius) / dist).clamp(-0.999_999, 0.999_999);
        let sin_phi = (1.0 - cos_phi * cos_phi).sqrt();

        let left_dir = u * cos_phi + n * sin_phi;
        let right_dir = u * cos_phi - n * sin_phi;

        segs.push(BitangentSegment {
            left_dir,
            right_dir,
            left_start: a.center + left_dir * a.radius,
            left_end: b.center + left_dir * b.radius,
            right_start: a.center + right_dir * a.radius,
            right_end: b.center + right_dir * b.radius,
        });
    }

    if segs.is_empty() {
        let largest = disks
            .iter()
            .copied()
            .max_by(|a, b| a.radius.total_cmp(&b.radius))
            .unwrap();
        if largest.radius <= 1e-6 {
            return BezPath::new();
        }
        return Circle::new(largest.center, largest.radius).to_path(arc_tol);
    }

    // 4. Assemble closed contour: Left side forward -> End cap -> Right side backward -> Start cap.
    let mut path = BezPath::new();
    path.move_to(segs[0].left_start);

    // Left boundary (forward).
    let mut pending_start = segs[0].left_start;
    for i in 0..segs.len() {
        let cur = segs[i];
        if i + 1 < segs.len() {
            let next = segs[i + 1];
            let disk = disks[i + 1];
            let sweep = signed_angle(cur.left_dir, next.left_dir);
            if sweep < -1e-4 && disk.radius > 1e-6 {
                // Outer convex join on left side: clockwise arc around `disk`.
                push_line_if_distinct(&mut path, pending_start, cur.left_end);
                append_clockwise_arc(
                    &mut path,
                    disk.center,
                    disk.radius,
                    cur.left_dir,
                    next.left_dir,
                    arc_tol,
                );
                pending_start = next.left_start;
            } else if sweep > 1e-4 {
                // Inner concave join: trim to intersection if segments cross.
                if let Some(hit) =
                    segment_intersection(pending_start, cur.left_end, next.left_start, next.left_end)
                {
                    push_line_if_distinct(&mut path, pending_start, hit);
                    pending_start = hit;
                } else {
                    push_line_if_distinct(&mut path, pending_start, cur.left_end);
                    push_line_if_distinct(&mut path, cur.left_end, next.left_start);
                    pending_start = next.left_start;
                }
            } else {
                push_line_if_distinct(&mut path, pending_start, cur.left_end);
                push_line_if_distinct(&mut path, cur.left_end, next.left_start);
                pending_start = next.left_start;
            }
        } else {
            push_line_if_distinct(&mut path, pending_start, cur.left_end);
        }
    }

    // End cap around the final disk (clockwise from left_dir through +u to right_dir).
    let last_seg = segs[segs.len() - 1];
    let last_disk = disks[disks.len() - 1];
    if last_disk.radius > 1e-6 {
        append_clockwise_arc(
            &mut path,
            last_disk.center,
            last_disk.radius,
            last_seg.left_dir,
            last_seg.right_dir,
            arc_tol,
        );
    } else {
        push_line_if_distinct(&mut path, last_seg.left_end, last_seg.right_end);
    }

    // Right boundary (backward).
    let mut pending_r_start = last_seg.right_end;
    for i in (0..segs.len()).rev() {
        let cur = segs[i];
        if i > 0 {
            let next = segs[i - 1];
            let disk = disks[i];
            let sweep = signed_angle(cur.right_dir, next.right_dir);
            if sweep < -1e-4 && disk.radius > 1e-6 {
                // Outer convex join on right side (walking backward): clockwise arc around `disk`.
                push_line_if_distinct(&mut path, pending_r_start, cur.right_start);
                append_clockwise_arc(
                    &mut path,
                    disk.center,
                    disk.radius,
                    cur.right_dir,
                    next.right_dir,
                    arc_tol,
                );
                pending_r_start = next.right_end;
            } else if sweep > 1e-4 {
                if let Some(hit) = segment_intersection(
                    pending_r_start,
                    cur.right_start,
                    next.right_end,
                    next.right_start,
                ) {
                    push_line_if_distinct(&mut path, pending_r_start, hit);
                    pending_r_start = hit;
                } else {
                    push_line_if_distinct(&mut path, pending_r_start, cur.right_start);
                    push_line_if_distinct(&mut path, cur.right_start, next.right_end);
                    pending_r_start = next.right_end;
                }
            } else {
                push_line_if_distinct(&mut path, pending_r_start, cur.right_start);
                push_line_if_distinct(&mut path, cur.right_start, next.right_end);
                pending_r_start = next.right_end;
            }
        } else {
            push_line_if_distinct(&mut path, pending_r_start, cur.right_start);
        }
    }

    // Start cap around the initial disk (clockwise from right_dir through -u to left_dir).
    let first_disk = disks[0];
    if first_disk.radius > 1e-6 {
        append_clockwise_arc(
            &mut path,
            first_disk.center,
            first_disk.radius,
            segs[0].right_dir,
            segs[0].left_dir,
            arc_tol,
        );
    } else {
        push_line_if_distinct(&mut path, segs[0].right_start, segs[0].left_start);
    }

    path.close_path();
    path
}

fn signed_angle(from: Vec2, to: Vec2) -> f64 {
    from.cross(to).atan2(from.dot(to))
}

fn push_line_if_distinct(path: &mut BezPath, from: Point, to: Point) {
    if from.distance_squared(to) > 1e-10 {
        path.line_to(to);
    }
}

fn append_clockwise_arc(
    path: &mut BezPath,
    center: Point,
    radius: f64,
    from_dir: Vec2,
    to_dir: Vec2,
    tolerance: f64,
) {
    let start_angle = from_dir.y.atan2(from_dir.x);
    let end_angle = to_dir.y.atan2(to_dir.x);
    let mut sweep = end_angle - start_angle;
    while sweep >= 0.0 {
        sweep -= 2.0 * PI;
    }
    while sweep < -2.0 * PI {
        sweep += 2.0 * PI;
    }
    if sweep.abs() < 1e-5 {
        return;
    }

    let arc = Arc::new(center, Vec2::new(radius, radius), start_angle, sweep, 0.0);
    for el in arc.append_iter(tolerance) {
        if let PathEl::CurveTo(p1, p2, p3) = el {
            path.curve_to(p1, p2, p3);
        }
    }
}
