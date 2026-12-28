//! Paint Bucket fill tool (Audit C-02).
//!
//! Supports three tiers of deterministic CPU fill resolution:
//! 1. **Exact Closed Object Recolor**: point-in-closed-shape hit-testing returning the topmost
//!    closed [`VectorShape`] / [`VectorGroup`] under the cursor.
//! 2. **Nearly-Closed Single Shape**: closes an open shape whose endpoints lie within the active
//!    [`GapCloseSize`] threshold and fills it in place.
//! 3. **Multi-Stroke Enclosed Region Flood Fill**: rasterizes visible strokes (with optional
//!    gap-closing bridges) onto a compact deterministic grid, flood-fills the enclosed interior,
//!    traces exact boundary loops, simplifies them with Ramer-Douglas-Peucker, and returns a
//!    closed vector [`BezPath`] ready to insert beneath the enclosing strokes.

use std::collections::{HashMap, VecDeque};

use celaryr_model::{ElementId, FillStyle, PlanarShapeGraph, VectorGroup};
use kurbo::{BezPath, PathEl, Point, Rect, Vec2};

use crate::error::VectorError;
use crate::geom::{affine_max_scale, inverse_affine, is_finite_point, is_path_closed, point_in_closed_path};

/// Result of a Paint Bucket hit-test against Object Drawing groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaintBucketHit {
    /// ID of the containing [`VectorGroup`].
    pub group_id: ElementId,
    /// ID of the target [`VectorShape`] inside that group.
    pub shape_id: ElementId,
    /// Index of the group within the input slice.
    pub group_index: usize,
    /// Index of the shape within `group.shapes`.
    pub shape_index: usize,
}

/// Gap-closing threshold preset for Paint Bucket flood-fill and nearly-closed path detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GapCloseSize {
    None,
    #[default]
    Small,
    Medium,
    Large,
}

impl GapCloseSize {
    /// Maximum gap distance in Stage pixels that will be bridged when filling.
    pub fn max_gap_px(self) -> f64 {
        match self {
            Self::None => 2.5,
            Self::Small => 18.0,
            Self::Medium => 42.0,
            Self::Large => 90.0,
        }
    }

    /// Human-readable Spanish label for UI controls.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Sin cierre",
            Self::Small => "Pequeño",
            Self::Medium => "Mediano",
            Self::Large => "Grande",
        }
    }
}

/// Resolved action returned by [`resolve_paint_bucket`].
#[derive(Debug, Clone)]
pub enum PaintBucketAction {
    /// Recolor an existing closed shape in place.
    RecolorShape(PaintBucketHit),
    /// Close a nearly-closed open shape and apply the fill in place.
    CloseAndFillShape {
        hit: PaintBucketHit,
        closed_local_path: BezPath,
    },
    /// Create a new filled shape tracing a multi-stroke enclosed region in world space.
    CreateFillRegion {
        world_path: BezPath,
        /// Recommended group index to insert the fill beneath the enclosing strokes.
        insert_index: usize,
    },
}

/// Hook trait for Phase 3B Merge Drawing planar flood-fill on a [`PlanarShapeGraph`].
pub trait PlanarFloodFill {
    /// Attempts to flood-fill the planar face containing `point`, closing gaps up to `gap_close`.
    fn flood_fill(
        &self,
        graph: &mut PlanarShapeGraph,
        point: Point,
        fill: FillStyle,
        gap_close: GapCloseSize,
    ) -> Result<Option<ElementId>, VectorError>;
}

/// Phase 1 stub implementation of [`PlanarFloodFill`] documenting the Phase 3B extension point.
///
/// Phase 3B will replace this with a DCEL half-edge planar subdivision solver and
/// gap-closing ray bridge generator.
#[derive(Debug, Clone, Copy, Default)]
pub struct Phase3BPlanarFloodFillStub;

impl PlanarFloodFill for Phase3BPlanarFloodFillStub {
    fn flood_fill(
        &self,
        _graph: &mut PlanarShapeGraph,
        _point: Point,
        _fill: FillStyle,
        _gap_close: GapCloseSize,
    ) -> Result<Option<ElementId>, VectorError> {
        Err(VectorError::UnsupportedPlanarOperation(
            "PlanarFloodFill requires Phase 3B Merge Drawing DCEL subdivision",
        ))
    }
}

/// Finds the topmost closed [`VectorShape`] containing `world_point` across `groups`.
///
/// Follows Celaryr's Z-order convention where `0` is bottom and `len - 1` is top,
/// searching from top to bottom so the frontmost visible closed shape wins.
pub fn find_fill_target(groups: &[VectorGroup], world_point: Point) -> Option<PaintBucketHit> {
    if !is_finite_point(world_point) {
        return None;
    }

    for (group_index, group) in groups.iter().enumerate().rev() {
        let Some(inv) = inverse_affine(&group.transform) else {
            continue;
        };
        let local_point = inv * world_point;
        for (shape_index, shape) in group.shapes.iter().enumerate().rev() {
            let path = shape.path.to_kurbo();
            if point_in_closed_path(&path, shape.fill_rule, local_point) {
                return Some(PaintBucketHit {
                    group_id: group.id,
                    shape_id: shape.id,
                    group_index,
                    shape_index,
                });
            }
        }
    }

    None
}

/// Applies `new_fill` to the topmost closed shape under `world_point`, returning the hit metadata.
pub fn apply_paint_bucket(
    groups: &mut [VectorGroup],
    world_point: Point,
    new_fill: FillStyle,
) -> Option<PaintBucketHit> {
    let hit = find_fill_target(groups, world_point)?;
    groups[hit.group_index].shapes[hit.shape_index].fill = Some(new_fill);
    Some(hit)
}

/// Resolves a Paint Bucket click at `world_point` across `groups` using all three tiers:
/// 1. Existing closed shape recolor
/// 2. Nearly-closed single open shape (within `gap_close`)
/// 3. Multi-stroke enclosed region flood-fill (with optional gap bridging)
pub fn resolve_paint_bucket(
    groups: &[VectorGroup],
    world_point: Point,
    gap_close: GapCloseSize,
) -> Option<PaintBucketAction> {
    if !is_finite_point(world_point) || groups.is_empty() {
        return None;
    }

    // Tier 1: Exact closed shape under cursor.
    if let Some(hit) = find_fill_target(groups, world_point) {
        return Some(PaintBucketAction::RecolorShape(hit));
    }

    // Tier 2: Single open shape whose start/end are within `gap_close` and encloses `world_point`.
    let gap_px = gap_close.max_gap_px();
    for (group_index, group) in groups.iter().enumerate().rev() {
        let Some(inv) = inverse_affine(&group.transform) else {
            continue;
        };
        let scale = affine_max_scale(group.transform.to_affine()).max(1e-4);
        let local_gap = gap_px / scale;
        let local_point = inv * world_point;

        for (shape_index, shape) in group.shapes.iter().enumerate().rev() {
            let path = shape.path.to_kurbo();
            if is_path_closed(&path) {
                continue;
            }
            if let Some((start, end, segs)) = single_open_subpath_endpoints(&path)
                && segs >= 2
                && start.distance(end) <= local_gap
            {
                let mut closed = path;
                closed.close_path();
                if point_in_closed_path(&closed, shape.fill_rule, local_point) {
                    return Some(PaintBucketAction::CloseAndFillShape {
                        hit: PaintBucketHit {
                            group_id: group.id,
                            shape_id: shape.id,
                            group_index,
                            shape_index,
                        },
                        closed_local_path: closed,
                    });
                }
            }
        }
    }

    // Tier 3: Topological DCEL face region first, with deterministic raster flood-fill fallback.
    if let Some((world_path, insert_index)) =
        crate::planar::topological_paint_bucket_region(groups, world_point, gap_close)
    {
        return Some(PaintBucketAction::CreateFillRegion {
            world_path,
            insert_index,
        });
    }
    flood_fill_enclosed_region(groups, world_point, gap_close)
}

fn single_open_subpath_endpoints(path: &BezPath) -> Option<(Point, Point, usize)> {
    let mut start: Option<Point> = None;
    let mut current: Option<Point> = None;
    let mut segs = 0usize;
    let mut move_count = 0usize;

    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                move_count += 1;
                if move_count > 1 {
                    return None;
                }
                start = Some(p);
                current = Some(p);
            }
            PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => {
                current = Some(p);
                segs += 1;
            }
            PathEl::ClosePath => return None,
        }
    }

    Some((start?, current?, segs))
}

struct WorldPolyline {
    points: Vec<Point>,
    closed: bool,
}

fn flatten_groups_to_polylines(groups: &[VectorGroup]) -> (Vec<WorldPolyline>, Option<Rect>) {
    let mut polylines = Vec::new();
    let mut bbox: Option<Rect> = None;

    for group in groups {
        let affine = group.transform.to_affine();
        for shape in &group.shapes {
            let mut world_path = shape.path.to_kurbo();
            world_path.apply_affine(affine);

            let mut cur: Vec<Point> = Vec::new();
            let mut closed = false;
            kurbo::flatten(&world_path, 0.25, |el| match el {
                PathEl::MoveTo(p) => {
                    if cur.len() >= 2 {
                        polylines.push(WorldPolyline {
                            points: std::mem::take(&mut cur),
                            closed,
                        });
                    } else {
                        cur.clear();
                    }
                    closed = false;
                    cur.push(p);
                }
                PathEl::LineTo(p) => {
                    cur.push(p);
                }
                PathEl::ClosePath => {
                    if let Some(&first) = cur.first()
                        && cur.last().is_some_and(|&last| last.distance_squared(first) > 1e-6)
                    {
                        cur.push(first);
                    }
                    closed = true;
                }
                _ => {}
            });
            if cur.len() >= 2 {
                polylines.push(WorldPolyline {
                    points: cur,
                    closed,
                });
            }
        }
    }

    for poly in &polylines {
        for &p in &poly.points {
            if !is_finite_point(p) {
                continue;
            }
            bbox = Some(match bbox {
                Some(r) => r.union_pt(p),
                None => Rect::from_points(p, p),
            });
        }
    }

    (polylines, bbox)
}

fn flood_fill_enclosed_region(
    groups: &[VectorGroup],
    world_point: Point,
    gap_close: GapCloseSize,
) -> Option<PaintBucketAction> {
    let (polylines, Some(bbox)) = flatten_groups_to_polylines(groups) else {
        return None;
    };
    if polylines.is_empty() || !bbox.contains(world_point) {
        return None;
    }

    let max_dim = bbox.width().max(bbox.height()).max(1.0);
    const MAX_GRID: usize = 768;
    const MARGIN: usize = 3;
    let cell_size = (max_dim / (MAX_GRID - MARGIN * 2) as f64).max(0.5);
    let grid_w = ((bbox.width() / cell_size).ceil() as usize + MARGIN * 2 + 1).min(MAX_GRID);
    let grid_h = ((bbox.height() / cell_size).ceil() as usize + MARGIN * 2 + 1).min(MAX_GRID);
    if grid_w < 5 || grid_h < 5 {
        return None;
    }

    let ox = bbox.x0 - MARGIN as f64 * cell_size;
    let oy = bbox.y0 - MARGIN as f64 * cell_size;

    let to_cell = |p: Point| -> (i32, i32) {
        (
            ((p.x - ox) / cell_size).floor() as i32,
            ((p.y - oy) / cell_size).floor() as i32,
        )
    };

    let (sx, sy) = to_cell(world_point);
    if sx <= 0 || sy <= 0 || sx >= (grid_w as i32 - 1) || sy >= (grid_h as i32 - 1) {
        return None;
    }
    let sx_u = sx as usize;
    let sy_u = sy as usize;

    // 1. Rasterize all stroke polylines with supercover lines so 4-connected BFS never leaks.
    let mut stroke_barrier = vec![false; grid_w * grid_h];
    for poly in &polylines {
        for seg in poly.points.windows(2) {
            let (x0, y0) = to_cell(seg[0]);
            let (x1, y1) = to_cell(seg[1]);
            rasterize_supercover(&mut stroke_barrier, grid_w, grid_h, x0, y0, x1, y1);
        }
    }

    // 2. Two-pass enclosing: try ZERO synthetic bridges first so already-enclosed regions
    //    never get sliced by spurious interior walls from floating detail strokes.
    let (mut filled, active_barrier, active_bridges) =
        if let Some((f, _)) = run_enclosed_bfs(&stroke_barrier, grid_w, grid_h, sx_u, sy_u) {
            (f, stroke_barrier, Vec::new())
        } else if gap_close == GapCloseSize::None {
            return None;
        } else {
            let max_allowed = gap_close.max_gap_px();
            let candidates = [GapCloseSize::Small, GapCloseSize::Medium, GapCloseSize::Large];
            let mut resolved: Option<(Vec<bool>, Vec<bool>, Vec<(Point, Point)>)> = None;

            for preset in candidates {
                let threshold = preset.max_gap_px();
                if threshold > max_allowed + 1e-6 {
                    continue;
                }
                let bridges = collect_gap_bridges(&polylines, threshold);
                let mut trial_barrier = stroke_barrier.clone();
                for &(a, b) in &bridges {
                    let (x0, y0) = to_cell(a);
                    let (x1, y1) = to_cell(b);
                    rasterize_supercover(&mut trial_barrier, grid_w, grid_h, x0, y0, x1, y1);
                }

                let Some((initial_filled, _)) =
                    run_enclosed_bfs(&trial_barrier, grid_w, grid_h, sx_u, sy_u)
                else {
                    continue;
                };

                // Filter to bridges that actually border the filled region.
                let mut kept: Vec<(Point, Point)> = bridges
                    .into_iter()
                    .filter(|&(a, b)| {
                        let (x0, y0) = to_cell(a);
                        let (x1, y1) = to_cell(b);
                        bridge_touches_filled(&initial_filled, grid_w, grid_h, x0, y0, x1, y1)
                    })
                    .collect();

                // Prune any bridge that is not actually required to keep the region enclosed.
                if kept.len() <= 24 {
                    let mut i = 0usize;
                    while i < kept.len() {
                        let mut test_barrier = stroke_barrier.clone();
                        for (j, &(a, b)) in kept.iter().enumerate() {
                            if j == i {
                                continue;
                            }
                            let (x0, y0) = to_cell(a);
                            let (x1, y1) = to_cell(b);
                            rasterize_supercover(&mut test_barrier, grid_w, grid_h, x0, y0, x1, y1);
                        }
                        if run_enclosed_bfs(&test_barrier, grid_w, grid_h, sx_u, sy_u).is_some() {
                            kept.remove(i);
                        } else {
                            i += 1;
                        }
                    }
                }

                let mut final_barrier = stroke_barrier.clone();
                for &(a, b) in &kept {
                    let (x0, y0) = to_cell(a);
                    let (x1, y1) = to_cell(b);
                    rasterize_supercover(&mut final_barrier, grid_w, grid_h, x0, y0, x1, y1);
                }
                if let Some((final_filled, _)) =
                    run_enclosed_bfs(&final_barrier, grid_w, grid_h, sx_u, sy_u)
                {
                    resolved = Some((final_filled, final_barrier, kept));
                    break;
                }
            }

            resolved?
        };

    // 3. Absorb interior floating barrier strokes (ear folds, eyebrows, detail lines) into
    //    `filled` so no hollow slit remains underneath them, while strictly preserving outer
    //    walls and closed interior holes (which touch unfilled empty 8-neighbors).
    for _ in 0..3 {
        let mut to_absorb = Vec::new();
        for y in 1..(grid_h - 1) {
            for x in 1..(grid_w - 1) {
                let idx = y * grid_w + x;
                if filled[idx] || !active_barrier[idx] {
                    continue;
                }
                let touches_filled_4 = filled[idx - 1]
                    || filled[idx + 1]
                    || filled[idx - grid_w]
                    || filled[idx + grid_w];
                if !touches_filled_4 {
                    continue;
                }
                let mut touches_empty_8 = false;
                'nbr: for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let ni = (y as i32 + dy) as usize * grid_w + (x as i32 + dx) as usize;
                        if !filled[ni] && !active_barrier[ni] {
                            touches_empty_8 = true;
                            break 'nbr;
                        }
                    }
                }
                if !touches_empty_8 {
                    to_absorb.push(idx);
                }
            }
        }
        if to_absorb.is_empty() {
            break;
        }
        for idx in to_absorb {
            filled[idx] = true;
        }
    }

    // 4. Extract exact closed boundary loops on the dual vertex grid, snap outward to the
    //    exact vector centerline via a spatial tile index, and simplify tightly.
    let loops = extract_boundary_loops(&filled, grid_w, grid_h);
    if loops.is_empty() {
        return None;
    }

    let mut all_segments: Vec<(Point, Point)> = Vec::new();
    for poly in &polylines {
        for seg in poly.points.windows(2) {
            if is_finite_point(seg[0]) && is_finite_point(seg[1]) {
                all_segments.push((seg[0], seg[1]));
            }
        }
    }
    for &(a, b) in &active_bridges {
        if is_finite_point(a) && is_finite_point(b) {
            all_segments.push((a, b));
        }
    }

    const TILE_CELLS: usize = 8;
    let tiles_w = grid_w.div_ceil(TILE_CELLS);
    let tiles_h = grid_h.div_ceil(TILE_CELLS);
    let tile_size = cell_size * TILE_CELLS as f64;
    let mut tile_buckets: Vec<Vec<usize>> = vec![Vec::new(); tiles_w * tiles_h];
    for (seg_idx, &(a, b)) in all_segments.iter().enumerate() {
        let min_x = a.x.min(b.x) - cell_size;
        let max_x = a.x.max(b.x) + cell_size;
        let min_y = a.y.min(b.y) - cell_size;
        let max_y = a.y.max(b.y) + cell_size;
        let tx0 = ((min_x - ox) / tile_size).floor().clamp(0.0, (tiles_w - 1) as f64) as usize;
        let tx1 = ((max_x - ox) / tile_size).floor().clamp(0.0, (tiles_w - 1) as f64) as usize;
        let ty0 = ((min_y - oy) / tile_size).floor().clamp(0.0, (tiles_h - 1) as f64) as usize;
        let ty1 = ((max_y - oy) / tile_size).floor().clamp(0.0, (tiles_h - 1) as f64) as usize;
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                tile_buckets[ty * tiles_w + tx].push(seg_idx);
            }
        }
    }

    let snap_max_dist = cell_size * 1.85;
    let snap_max_dist_sq = snap_max_dist * snap_max_dist;
    let min_dedup_sq = (cell_size * 0.15).powi(2);
    let rdp_epsilon = (cell_size * 0.35).clamp(0.25, 0.75);

    let mut world_path = BezPath::new();
    for raw_loop in loops {
        let world_pts: Vec<Point> = raw_loop
            .into_iter()
            .map(|(vx, vy)| Point::new(ox + vx as f64 * cell_size, oy + vy as f64 * cell_size))
            .collect();
        let n = world_pts.len();
        if n < 3 {
            continue;
        }

        let mut snapped: Vec<Point> = Vec::with_capacity(n);
        for i in 0..n {
            let prev = world_pts[(i + n - 1) % n];
            let curr = world_pts[i];
            let next = world_pts[(i + 1) % n];
            let e1 = curr - prev;
            let e2 = next - curr;
            let n1 = Vec2::new(e1.y, -e1.x);
            let n2 = Vec2::new(e2.y, -e2.x);
            let l1 = n1.hypot();
            let l2 = n2.hypot();
            let mut out_n = Vec2::ZERO;
            if l1 > 1e-6 {
                out_n += n1 / l1;
            }
            if l2 > 1e-6 {
                out_n += n2 / l2;
            }
            let out_len = out_n.hypot();
            let has_normal = out_len > 1e-6;
            if has_normal {
                out_n /= out_len;
            }

            let tcx = ((curr.x - ox) / tile_size).floor().clamp(0.0, (tiles_w - 1) as f64) as i32;
            let tcy = ((curr.y - oy) / tile_size).floor().clamp(0.0, (tiles_h - 1) as f64) as i32;
            let mut best: Option<(f64, Point)> = None;
            for dty in -1..=1 {
                let ty = tcy + dty;
                if ty < 0 || ty >= tiles_h as i32 {
                    continue;
                }
                for dtx in -1..=1 {
                    let tx = tcx + dtx;
                    if tx < 0 || tx >= tiles_w as i32 {
                        continue;
                    }
                    for &seg_idx in &tile_buckets[ty as usize * tiles_w + tx as usize] {
                        let (a, b) = all_segments[seg_idx];
                        let (q, d2) = nearest_point_on_segment(curr, a, b);
                        if d2 <= snap_max_dist_sq {
                            if has_normal && (q - curr).dot(out_n) < -cell_size * 0.35 {
                                continue;
                            }
                            if best.is_none_or(|(bd, _)| d2 < bd) {
                                best = Some((d2, q));
                            }
                        }
                    }
                }
            }
            snapped.push(best.map_or(curr, |(_, q)| q));
        }

        let mut dedup: Vec<Point> = Vec::with_capacity(snapped.len());
        for p in snapped {
            if dedup.last().is_none_or(|&last| last.distance_squared(p) > min_dedup_sq) {
                dedup.push(p);
            }
        }
        while dedup.len() > 2 && dedup.last().unwrap().distance_squared(dedup[0]) <= min_dedup_sq {
            dedup.pop();
        }
        if dedup.len() < 3 {
            continue;
        }

        let simplified = simplify_closed_ring(&dedup, rdp_epsilon);
        if simplified.len() < 3 {
            continue;
        }
        world_path.move_to(simplified[0]);
        for &p in &simplified[1..] {
            world_path.line_to(p);
        }
        world_path.close_path();
    }

    if world_path.elements().is_empty() {
        return None;
    }

    Some(PaintBucketAction::CreateFillRegion {
        world_path,
        insert_index: 0,
    })
}

fn run_enclosed_bfs(
    barrier: &[bool],
    grid_w: usize,
    grid_h: usize,
    sx: usize,
    sy: usize,
) -> Option<(Vec<bool>, usize)> {
    let start_idx = sy * grid_w + sx;
    if barrier[start_idx] {
        return None;
    }

    let mut filled = vec![false; grid_w * grid_h];
    let mut queue = VecDeque::new();
    filled[start_idx] = true;
    queue.push_back((sx, sy));
    let mut filled_count = 0usize;

    while let Some((x, y)) = queue.pop_front() {
        filled_count += 1;
        if x == 0 || y == 0 || x == grid_w - 1 || y == grid_h - 1 {
            return None;
        }
        for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
            let nidx = ny * grid_w + nx;
            if !barrier[nidx] && !filled[nidx] {
                filled[nidx] = true;
                queue.push_back((nx, ny));
            }
        }
    }

    (filled_count >= 4).then_some((filled, filled_count))
}

fn collect_gap_bridges(polylines: &[WorldPolyline], max_gap: f64) -> Vec<(Point, Point)> {
    let max_gap_sq = max_gap * max_gap;
    let mut bridges: Vec<(Point, Point)> = Vec::new();

    for (i, poly) in polylines.iter().enumerate() {
        if poly.closed || poly.points.len() < 2 {
            continue;
        }
        let endpoints = [poly.points[0], *poly.points.last().unwrap()];
        for ep in endpoints {
            let mut best: Option<(f64, Point)> = None;
            for (j, other) in polylines.iter().enumerate() {
                if i == j {
                    if other.points.len() >= 4 {
                        let opposite = if ep == poly.points[0] {
                            *poly.points.last().unwrap()
                        } else {
                            poly.points[0]
                        };
                        let d2 = ep.distance_squared(opposite);
                        if d2 <= max_gap_sq && d2 > 1e-6 && best.is_none_or(|(b, _)| d2 < b) {
                            best = Some((d2, opposite));
                        }
                    }
                    continue;
                }
                for seg in other.points.windows(2) {
                    let (q, d2) = nearest_point_on_segment(ep, seg[0], seg[1]);
                    if d2 <= max_gap_sq && d2 > 1e-6 && best.is_none_or(|(b, _)| d2 < b) {
                        best = Some((d2, q));
                    }
                }
            }
            if let Some((_, target)) = best {
                bridges.push((ep, target));
            }
        }
    }

    bridges
}

fn bridge_touches_filled(
    filled: &[bool],
    w: usize,
    h: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
) -> bool {
    let mut touches = false;
    visit_supercover_cells(x0, y0, x1, y1, w, h, |x, y| {
        if touches {
            return;
        }
        if (x > 0 && filled[y * w + (x - 1)])
            || (x + 1 < w && filled[y * w + (x + 1)])
            || (y > 0 && filled[(y - 1) * w + x])
            || (y + 1 < h && filled[(y + 1) * w + x])
        {
            touches = true;
        }
    });
    touches
}

fn visit_supercover_cells(
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    w: usize,
    h: usize,
    mut f: impl FnMut(usize, usize),
) {
    let mut emit = |x: i32, y: i32| {
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            f(x as usize, y as usize);
        }
    };

    let dx = (x1 - x0).abs();
    let dy = (y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut x = x0;
    let mut y = y0;
    let mut err = dx - dy;

    emit(x, y);
    while x != x1 || y != y1 {
        let e2 = 2 * err;
        let step_x = e2 > -dy;
        let step_y = e2 < dx;
        if step_x && step_y {
            emit(x + sx, y);
            err -= dy;
            err += dx;
            x += sx;
            y += sy;
        } else if step_x {
            err -= dy;
            x += sx;
        } else if step_y {
            err += dx;
            y += sy;
        }
        emit(x, y);
    }
}

fn nearest_point_on_segment(p: Point, a: Point, b: Point) -> (Point, f64) {
    let ab = b - a;
    let len_sq = ab.hypot2();
    if len_sq <= 1e-12 {
        return (a, p.distance_squared(a));
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    (proj, p.distance_squared(proj))
}

/// Supercover Bresenham line rasterization: guarantees 4-connected barrier continuity.
fn rasterize_supercover(
    grid: &mut [bool],
    w: usize,
    h: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
) {
    visit_supercover_cells(x0, y0, x1, y1, w, h, |x, y| {
        grid[y * w + x] = true;
    });
}

/// Extracts all closed boundary loops of a 4-connected filled pixel mask via directed edge walking.
fn extract_boundary_loops(filled: &[bool], w: usize, h: usize) -> Vec<Vec<(usize, usize)>> {
    let is_filled = |x: i32, y: i32| -> bool {
        if x < 0 || y < 0 || (x as usize) >= w || (y as usize) >= h {
            return false;
        }
        filled[y as usize * w + x as usize]
    };

    let mut outgoing: HashMap<(usize, usize), Vec<(usize, usize)>> = HashMap::new();
    for y in 0..h {
        for x in 0..w {
            if !filled[y * w + x] {
                continue;
            }
            let xi = x as i32;
            let yi = y as i32;
            if !is_filled(xi, yi - 1) {
                outgoing.entry((x, y)).or_default().push((x + 1, y));
            }
            if !is_filled(xi + 1, yi) {
                outgoing.entry((x + 1, y)).or_default().push((x + 1, y + 1));
            }
            if !is_filled(xi, yi + 1) {
                outgoing.entry((x + 1, y + 1)).or_default().push((x, y + 1));
            }
            if !is_filled(xi - 1, yi) {
                outgoing.entry((x, y + 1)).or_default().push((x, y));
            }
        }
    }

    let mut loops = Vec::new();
    let mut keys: Vec<(usize, usize)> = outgoing.keys().copied().collect();
    keys.sort_unstable();

    for start in keys {
        while let Some(next_first) = outgoing.get_mut(&start).and_then(|v| v.pop()) {
            let mut ring = vec![start];
            let mut prev = start;
            let mut cur = next_first;

            while cur != start {
                ring.push(cur);
                let dx = cur.0 as i32 - prev.0 as i32;
                let dy = cur.1 as i32 - prev.1 as i32;
                let Some(cands) = outgoing.get_mut(&cur) else {
                    break;
                };
                if cands.is_empty() {
                    break;
                }
                let pick_idx = if cands.len() == 1 {
                    0
                } else {
                    // Prefer right turn in Y-down coordinates: (-dy, dx).
                    let right_dir = (-dy, dx);
                    cands
                        .iter()
                        .position(|&cand| {
                            (cand.0 as i32 - cur.0 as i32, cand.1 as i32 - cur.1 as i32)
                                == right_dir
                        })
                        .unwrap_or(0)
                };
                let next = cands.swap_remove(pick_idx);
                prev = cur;
                cur = next;
            }

            if ring.len() >= 3 {
                loops.push(ring);
            }
        }
    }

    loops
}

fn simplify_closed_ring(pts: &[Point], epsilon: f64) -> Vec<Point> {
    if pts.len() <= 4 {
        return pts.to_vec();
    }
    // Split ring at two farthest points so Ramer-Douglas-Peucker simplifies both halves cleanly.
    let mut farthest_idx = 1usize;
    let mut best_d2 = -1.0;
    for (i, &p) in pts.iter().enumerate().skip(1) {
        let d2 = pts[0].distance_squared(p);
        if d2 > best_d2 {
            best_d2 = d2;
            farthest_idx = i;
        }
    }
    let mut half1 = rdp(&pts[0..=farthest_idx], epsilon);
    let mut second_slice = Vec::with_capacity(pts.len() - farthest_idx + 1);
    second_slice.extend_from_slice(&pts[farthest_idx..]);
    second_slice.push(pts[0]);
    let half2 = rdp(&second_slice, epsilon);

    // Combine without duplicating the seam endpoints.
    half1.pop();
    half1.extend_from_slice(&half2[..half2.len().saturating_sub(1)]);
    half1
}

fn rdp(pts: &[Point], epsilon: f64) -> Vec<Point> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let first = pts[0];
    let last = *pts.last().unwrap();
    let eps_sq = epsilon * epsilon;

    let mut max_d2 = -1.0;
    let mut split_idx = 0usize;
    for (i, &p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
        let (_, d2) = nearest_point_on_segment(p, first, last);
        if d2 > max_d2 {
            max_d2 = d2;
            split_idx = i;
        }
    }

    if max_d2 > eps_sq {
        let mut left = rdp(&pts[..=split_idx], epsilon);
        let right = rdp(&pts[split_idx..], epsilon);
        left.pop();
        left.extend(right);
        left
    } else {
        vec![first, last]
    }
}
