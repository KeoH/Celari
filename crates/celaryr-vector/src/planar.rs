//! Real Merge Drawing DCEL planar subdivision engine and topological Paint Bucket solver.

use std::collections::{HashMap, HashSet};

use celaryr_model::elements::{
    DisplayElement, FillRule, FillStyle, PlanarShapeGraph, SerializableBezPath, StrokeStyle,
    Transform2D, VectorGroup, VectorShape,
};
use celaryr_model::ids::ElementId;
use kurbo::{BezPath, Line, ParamCurve, ParamCurveArclen, PathEl, PathSeg, Point, Rect, Shape};

use crate::boolean::{BooleanOp, boolean_op};
use crate::error::VectorError;
use crate::geom::{is_finite_point, is_path_closed, point_in_closed_path};
use crate::paint_bucket::{GapCloseSize, PlanarFloodFill};

/// Parameter tolerance when recording interior intersection points along a segment.
const T_EPS: f64 = 0.002;
/// Snap radius in stage units for merging near-coincident DCEL vertices.
const SNAP_EPS: f64 = 1e-2;

/// Splits a list of `(PathSeg, StrokeStyle)` segments at all mutual and self intersections.
/// Coincident overlapping segments are deduplicated with the later stroke style winning.
pub fn split_segments_at_intersections(
    segments: &[(PathSeg, StrokeStyle)],
) -> Vec<(PathSeg, StrokeStyle)> {
    let n = segments.len();
    if n == 0 {
        return Vec::new();
    }

    let bboxes: Vec<Rect> = segments
        .iter()
        .map(|(s, _)| s.bounding_box().inflate(1e-2, 1e-2))
        .collect();
    let mut splits: Vec<Vec<f64>> = vec![vec![0.0, 1.0]; n];

    for i in 0..n {
        for j in (i + 1)..n {
            if !bboxes[i].overlaps(bboxes[j]) {
                continue;
            }
            let hits = intersect_segments(segments[i].0, segments[j].0);
            for (ti, tj) in hits {
                if ti > T_EPS && ti < 1.0 - T_EPS {
                    splits[i].push(ti);
                }
                if tj > T_EPS && tj < 1.0 - T_EPS {
                    splits[j].push(tj);
                }
            }
        }
    }

    let mut pieces: Vec<(PathSeg, StrokeStyle)> = Vec::new();
    let mut seen: HashMap<(i64, i64, i64, i64), usize> = HashMap::new();

    for (idx, (seg, style)) in segments.iter().enumerate() {
        let mut ts = std::mem::take(&mut splits[idx]);
        ts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut dedup: Vec<f64> = Vec::with_capacity(ts.len());
        for t in ts {
            if dedup.last().is_none_or(|prev| (t - prev).abs() > 1e-3) {
                dedup.push(t);
            }
        }
        for pair in dedup.windows(2) {
            let t0 = pair[0];
            let t1 = pair[1];
            if t1 - t0 <= 1e-4 {
                continue;
            }
            let sub = seg.subsegment(t0..t1);
            if sub.start().distance(sub.end()) <= 1e-2 && sub.arclen(0.1) <= 1e-2 {
                continue;
            }
            let key = canonical_seg_key(sub);
            if let Some(&existing_idx) = seen.get(&key) {
                // Later stroke style wins on exact overlap.
                pieces[existing_idx] = (sub, style.clone());
            } else {
                let pi = pieces.len();
                seen.insert(key, pi);
                pieces.push((sub, style.clone()));
            }
        }
    }

    pieces
}

fn quant(v: f64) -> i64 {
    (v / 0.05).round() as i64
}

fn canonical_seg_key(seg: PathSeg) -> (i64, i64, i64, i64) {
    let a = (quant(seg.start().x), quant(seg.start().y));
    let b = (quant(seg.end().x), quant(seg.end().y));
    if a <= b {
        (a.0, a.1, b.0, b.1)
    } else {
        (b.0, b.1, a.0, a.1)
    }
}

fn line_line_intersect(a: Line, b: Line) -> Option<(f64, f64)> {
    let r = a.p1 - a.p0;
    let s = b.p1 - b.p0;
    let denom = r.cross(s);
    if denom.abs() <= 1e-9 {
        return None;
    }
    let qp = b.p0 - a.p0;
    let t = qp.cross(s) / denom;
    let u = qp.cross(r) / denom;
    if (-1e-4..=1.0 + 1e-4).contains(&t) && (-1e-4..=1.0 + 1e-4).contains(&u) {
        Some((t.clamp(0.0, 1.0), u.clamp(0.0, 1.0)))
    } else {
        None
    }
}

fn intersect_segments(a: PathSeg, b: PathSeg) -> Vec<(f64, f64)> {
    if let (PathSeg::Line(la), PathSeg::Line(lb)) = (a, b) {
        return line_line_intersect(la, lb).into_iter().collect();
    }
    let mut hits = Vec::new();
    subdivide_intersect(a, 0.0, 1.0, b, 0.0, 1.0, 0, &mut hits);
    hits
}

#[allow(clippy::too_many_arguments)]
fn subdivide_intersect(
    a: PathSeg,
    at0: f64,
    at1: f64,
    b: PathSeg,
    bt0: f64,
    bt1: f64,
    depth: usize,
    out: &mut Vec<(f64, f64)>,
) {
    let ba = a.bounding_box().inflate(1e-3, 1e-3);
    let bb = b.bounding_box().inflate(1e-3, 1e-3);
    if !ba.overlaps(bb) {
        return;
    }
    let size_a = ba.width().max(ba.height());
    let size_b = bb.width().max(bb.height());
    if (size_a <= 0.15 && size_b <= 0.15) || depth >= 14 {
        let ta = 0.5 * (at0 + at1);
        let tb = 0.5 * (bt0 + bt1);
        if out
            .iter()
            .all(|(oa, ob)| (oa - ta).abs() > 1e-2 || (ob - tb).abs() > 1e-2)
        {
            out.push((ta, tb));
        }
        return;
    }
    if size_a >= size_b {
        let mid = 0.5 * (at0 + at1);
        let a0 = a.subsegment(0.0..0.5);
        let a1 = a.subsegment(0.5..1.0);
        subdivide_intersect(a0, at0, mid, b, bt0, bt1, depth + 1, out);
        subdivide_intersect(a1, mid, at1, b, bt0, bt1, depth + 1, out);
    } else {
        let mid = 0.5 * (bt0 + bt1);
        let b0 = b.subsegment(0.0..0.5);
        let b1 = b.subsegment(0.5..1.0);
        subdivide_intersect(a, at0, at1, b0, bt0, mid, depth + 1, out);
        subdivide_intersect(a, at0, at1, b1, mid, bt1, depth + 1, out);
    }
}

/// Extracts all bounded elementary faces from a set of straight line segments using a
/// DCEL half-edge arrangement (splitting crossings, snapping vertices, pruning degree-1 twigs,
/// and tracing minimal face cycles).
pub fn extract_bounded_faces(segments: &[Line]) -> Vec<BezPath> {
    if segments.len() < 3 {
        return Vec::new();
    }

    // 1. Split crossing line segments.
    let mut splits: Vec<Vec<f64>> = vec![vec![0.0, 1.0]; segments.len()];
    let bboxes: Vec<Rect> = segments
        .iter()
        .map(|l| Rect::from_points(l.p0, l.p1).inflate(1e-2, 1e-2))
        .collect();
    for i in 0..segments.len() {
        for j in (i + 1)..segments.len() {
            if !bboxes[i].overlaps(bboxes[j]) {
                continue;
            }
            if let Some((ti, tj)) = line_line_intersect(segments[i], segments[j]) {
                if ti > 1e-4 && ti < 1.0 - 1e-4 {
                    splits[i].push(ti);
                }
                if tj > 1e-4 && tj < 1.0 - 1e-4 {
                    splits[j].push(tj);
                }
            }
        }
    }

    // 2. Snap vertices and build deduplicated undirected edge graph.
    let mut verts: Vec<Point> = Vec::new();
    let mut find_or_insert = |p: Point| -> usize {
        if let Some((idx, _)) = verts
            .iter()
            .enumerate()
            .find(|(_, v)| v.distance(p) <= SNAP_EPS)
        {
            return idx;
        }
        let idx = verts.len();
        verts.push(p);
        idx
    };

    let mut edge_set: HashSet<(usize, usize)> = HashSet::new();
    for (i, &seg) in segments.iter().enumerate() {
        let mut ts = std::mem::take(&mut splits[i]);
        ts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for pair in ts.windows(2) {
            if pair[1] - pair[0] <= 1e-6 {
                continue;
            }
            let p0 = seg.p0.lerp(seg.p1, pair[0]);
            let p1 = seg.p0.lerp(seg.p1, pair[1]);
            if !is_finite_point(p0) || !is_finite_point(p1) || p0.distance(p1) <= SNAP_EPS {
                continue;
            }
            let u = find_or_insert(p0);
            let v = find_or_insert(p1);
            if u != v {
                let key = if u < v { (u, v) } else { (v, u) };
                edge_set.insert(key);
            }
        }
    }

    if edge_set.len() < 3 {
        return Vec::new();
    }

    // 3. Iteratively prune degree-1 twigs (cannot belong to any closed face boundary).
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); verts.len()];
    for &(u, v) in &edge_set {
        adj[u].push(v);
        adj[v].push(u);
    }
    let mut alive_edges: HashSet<(usize, usize)> = edge_set;
    loop {
        let leaves: Vec<usize> = (0..verts.len())
            .filter(|&v| {
                adj[v]
                    .iter()
                    .filter(|&&nb| {
                        let k = if v < nb { (v, nb) } else { (nb, v) };
                        alive_edges.contains(&k)
                    })
                    .count()
                    == 1
            })
            .collect();
        if leaves.is_empty() {
            break;
        }
        let mut removed = false;
        for u in leaves {
            for &nb in &adj[u] {
                let k = if u < nb { (u, nb) } else { (nb, u) };
                if alive_edges.remove(&k) {
                    removed = true;
                }
            }
        }
        if !removed {
            break;
        }
    }
    if alive_edges.len() < 3 {
        return Vec::new();
    }

    // 4. Build directed half-edges and sort outgoing half-edges at each vertex by angle ascending.
    #[derive(Clone, Copy)]
    struct HalfEdge {
        origin: usize,
        dest: usize,
        twin: usize,
        angle: f64,
    }

    let mut half_edges: Vec<HalfEdge> = Vec::with_capacity(alive_edges.len() * 2);
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); verts.len()];

    for &(u, v) in &alive_edges {
        let pu = verts[u];
        let pv = verts[v];
        let h0 = half_edges.len();
        let h1 = h0 + 1;
        half_edges.push(HalfEdge {
            origin: u,
            dest: v,
            twin: h1,
            angle: (pv.y - pu.y).atan2(pv.x - pu.x),
        });
        half_edges.push(HalfEdge {
            origin: v,
            dest: u,
            twin: h0,
            angle: (pu.y - pv.y).atan2(pu.x - pv.x),
        });
        outgoing[u].push(h0);
        outgoing[v].push(h1);
    }

    for list in &mut outgoing {
        list.sort_by(|&a, &b| {
            half_edges[a]
                .angle
                .partial_cmp(&half_edges[b].angle)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    let mut next_edge: Vec<usize> = vec![0; half_edges.len()];
    for (hi, he) in half_edges.iter().enumerate() {
        let out_list = &outgoing[he.dest];
        let pos = out_list
            .iter()
            .position(|&candidate| candidate == he.twin)
            .unwrap_or(0);
        let next_pos = (pos + out_list.len() - 1) % out_list.len();
        next_edge[hi] = out_list[next_pos];
    }

    // 5. Trace all face cycles and keep strictly bounded faces (signed_area > 1.0).
    let mut visited = vec![false; half_edges.len()];
    let mut faces: Vec<BezPath> = Vec::new();
    for start in 0..half_edges.len() {
        if visited[start] {
            continue;
        }
        let mut cur = start;
        let mut cycle_pts: Vec<Point> = Vec::new();
        let mut guard = 0usize;
        while !visited[cur] && guard <= half_edges.len() + 2 {
            visited[cur] = true;
            cycle_pts.push(verts[half_edges[cur].origin]);
            cur = next_edge[cur];
            guard += 1;
        }
        if cur != start || cycle_pts.len() < 3 {
            continue;
        }
        let area = signed_polygon_area(&cycle_pts);
        if area > 1.0 {
            let mut path = BezPath::new();
            path.move_to(cycle_pts[0]);
            for &p in &cycle_pts[1..] {
                path.line_to(p);
            }
            path.close_path();
            faces.push(path);
        }
    }

    faces
}

fn signed_polygon_area(pts: &[Point]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        sum += a.x * b.y - b.x * a.y;
    }
    0.5 * sum
}

/// Computes the signed area of a closed `BezPath` via flattening.
fn path_signed_area(path: &BezPath) -> f64 {
    let mut pts = Vec::new();
    kurbo::flatten(path.elements().iter().copied(), 0.4, |el| match el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => pts.push(p),
        _ => {}
    });
    if pts.len() >= 2 && pts[0].distance(pts[pts.len() - 1]) <= 1e-4 {
        pts.pop();
    }
    signed_polygon_area(&pts)
}

fn flatten_paths_to_lines(paths: &[BezPath]) -> Vec<Line> {
    let mut out = Vec::new();
    for path in paths {
        let mut start = Point::ZERO;
        let mut last = Point::ZERO;
        let mut has_start = false;
        kurbo::flatten(path.elements().iter().copied(), 0.4, |el| match el {
            PathEl::MoveTo(p) => {
                start = p;
                last = p;
                has_start = true;
            }
            PathEl::LineTo(p) => {
                if has_start && last.distance(p) > SNAP_EPS {
                    out.push(Line::new(last, p));
                }
                last = p;
            }
            PathEl::ClosePath => {
                if has_start && last.distance(start) > SNAP_EPS {
                    out.push(Line::new(last, start));
                }
                last = start;
            }
            _ => {}
        });
    }
    out
}

/// Finds the smallest bounded planar face containing `point`, bridging nearby degree-1 endpoints
/// up to `gap_close` and carving out any smaller island faces nested inside.
pub fn find_minimal_face_at(
    segments: &[Line],
    point: Point,
    gap_close: GapCloseSize,
) -> Option<BezPath> {
    if !is_finite_point(point) || segments.is_empty() {
        return None;
    }

    let mut working = segments.to_vec();
    let max_gap = gap_close.max_gap_px();
    if gap_close != GapCloseSize::None && max_gap > 1.0 {
        let mut verts: Vec<Point> = Vec::new();
        let mut counts: Vec<usize> = Vec::new();
        let mut add_ep = |p: Point| {
            if let Some((idx, _)) = verts
                .iter()
                .enumerate()
                .find(|(_, v)| v.distance(p) <= 0.5)
            {
                counts[idx] += 1;
            } else {
                verts.push(p);
                counts.push(1);
            }
        };
        for &l in &working {
            add_ep(l.p0);
            add_ep(l.p1);
        }
        let open_eps: Vec<Point> = verts
            .into_iter()
            .zip(counts)
            .filter_map(|(p, c)| (c == 1).then_some(p))
            .collect();
        let mut used = vec![false; open_eps.len()];
        for i in 0..open_eps.len() {
            if used[i] {
                continue;
            }
            let mut best: Option<(f64, usize)> = None;
            for j in (i + 1)..open_eps.len() {
                if used[j] {
                    continue;
                }
                let d = open_eps[i].distance(open_eps[j]);
                if d > SNAP_EPS && d <= max_gap && best.is_none_or(|b| d < b.0) {
                    best = Some((d, j));
                }
            }
            if let Some((_, j)) = best {
                working.push(Line::new(open_eps[i], open_eps[j]));
                used[i] = true;
                used[j] = true;
            }
        }
    }

    let faces = extract_bounded_faces(&working);
    let mut containing: Vec<(f64, usize)> = faces
        .iter()
        .enumerate()
        .filter_map(|(idx, f)| {
            point_in_closed_path(f, FillRule::NonZero, point)
                .then_some((path_signed_area(f).abs(), idx))
        })
        .collect();
    if containing.is_empty() {
        return None;
    }
    containing.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let (target_area, target_idx) = containing[0];
    let mut result = faces[target_idx].clone();
    let target_bb = result.bounding_box();

    // Carve out strictly smaller disconnected island faces inside `result`.
    for (idx, f) in faces.iter().enumerate() {
        if idx == target_idx {
            continue;
        }
        let area = path_signed_area(f).abs();
        if area >= target_area - 1.0 || area <= 1.0 {
            continue;
        }
        let fbb = f.bounding_box();
        if !target_bb.overlaps(fbb) {
            continue;
        }
        if let Some(sample) = interior_sample_point(f)
            && point_in_closed_path(&result, FillRule::NonZero, sample)
            && !point_in_closed_path(f, FillRule::NonZero, point)
            && let Ok(diff) = boolean_op(&result, f, BooleanOp::Difference, FillRule::EvenOdd, 0.35, 0.5)
            && !diff.elements().is_empty()
        {
            result = diff;
        }
    }

    Some(result)
}

fn interior_sample_point(path: &BezPath) -> Option<Point> {
    let c = path.bounding_box().center();
    if point_in_closed_path(path, FillRule::NonZero, c) {
        return Some(c);
    }
    let mut pts = Vec::new();
    kurbo::flatten(path.elements().iter().copied(), 0.5, |el| match el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => pts.push(p),
        _ => {}
    });
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let d = b - a;
        let len = d.hypot();
        if len > 1e-3 {
            let n = kurbo::Vec2::new(-d.y / len, d.x / len);
            let mid = a.midpoint(b);
            for offset in [0.5, 1.5, 4.0] {
                let cand = mid + n * offset;
                if point_in_closed_path(path, FillRule::NonZero, cand) {
                    return Some(cand);
                }
                let cand_neg = mid - n * offset;
                if point_in_closed_path(path, FillRule::NonZero, cand_neg) {
                    return Some(cand_neg);
                }
            }
        }
    }
    None
}

/// Real Phase 7 DCEL implementation of [`PlanarFloodFill`] on a [`PlanarShapeGraph`].
#[derive(Debug, Clone, Copy, Default)]
pub struct DcelPlanarFloodFill;

impl PlanarFloodFill for DcelPlanarFloodFill {
    fn flood_fill(
        &self,
        graph: &mut PlanarShapeGraph,
        point: Point,
        fill: FillStyle,
        gap_close: GapCloseSize,
    ) -> Result<Option<ElementId>, VectorError> {
        let mut paths: Vec<BezPath> = graph.edges.iter().map(|s| s.path.to_kurbo()).collect();
        for f in &graph.faces {
            paths.push(f.path.to_kurbo());
        }
        let lines = flatten_paths_to_lines(&paths);
        let Some(face_path) = find_minimal_face_at(&lines, point, gap_close) else {
            return Ok(None);
        };
        let ids = merge_shape_into_planar(graph, &face_path, Some(fill), None);
        Ok(ids.into_iter().next())
    }
}

/// Computes a topological DCEL face region under `world_point` across `groups`.
pub fn topological_paint_bucket_region(
    groups: &[VectorGroup],
    world_point: Point,
    gap_close: GapCloseSize,
) -> Option<(BezPath, usize)> {
    let mut paths = Vec::new();
    let mut insert_idx = groups.len();
    for (gi, g) in groups.iter().enumerate() {
        let affine = g.transform.to_affine();
        for s in &g.shapes {
            if s.stroke.is_some() || s.fill.is_some() {
                let mut p = s.path.to_kurbo();
                p.apply_affine(affine);
                paths.push(p);
                if gi < insert_idx {
                    insert_idx = gi;
                }
            }
        }
    }
    if paths.is_empty() {
        return None;
    }
    let lines = flatten_paths_to_lines(&paths);
    let face = find_minimal_face_at(&lines, world_point, gap_close)?;
    Some((face, insert_idx.min(groups.len())))
}

/// Splits a compound closed `BezPath` into independent connected components (each outer
/// contour grouped with any hole contours strictly inside it).
pub fn split_closed_path_into_components(path: &BezPath) -> Vec<BezPath> {
    let mut contours: Vec<BezPath> = Vec::new();
    let mut cur = BezPath::new();
    let mut has_seg = false;
    for &el in path.elements() {
        match el {
            PathEl::MoveTo(p) => {
                if has_seg {
                    cur.close_path();
                    contours.push(std::mem::take(&mut cur));
                    has_seg = false;
                } else {
                    cur.truncate(0);
                }
                cur.move_to(p);
            }
            PathEl::ClosePath => {
                if has_seg {
                    cur.close_path();
                    contours.push(std::mem::take(&mut cur));
                    has_seg = false;
                }
            }
            other => {
                cur.push(other);
                has_seg = true;
            }
        }
    }
    if has_seg {
        cur.close_path();
        contours.push(cur);
    }

    if contours.len() <= 1 {
        return contours;
    }

    contours.sort_by(|a, b| {
        path_signed_area(b)
            .abs()
            .partial_cmp(&path_signed_area(a).abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut groups: Vec<(BezPath, Vec<BezPath>)> = Vec::new();
    for contour in contours {
        if path_signed_area(&contour).abs() <= 0.5 {
            continue;
        }
        let sample = contour.bounding_box().center();
        let mut depth = 0usize;
        let mut parent: Option<usize> = None;
        for (gi, (outer, holes)) in groups.iter().enumerate() {
            if point_in_closed_path(outer, FillRule::NonZero, sample)
                && holes
                    .iter()
                    .all(|h| !point_in_closed_path(h, FillRule::NonZero, sample))
            {
                depth += 1;
                parent = Some(gi);
            }
        }
        if depth % 2 == 1
            && let Some(pi) = parent
        {
            groups[pi].1.push(contour);
        } else {
            groups.push((contour, Vec::new()));
        }
    }

    groups
        .into_iter()
        .map(|(mut outer, holes)| {
            for h in holes {
                outer.extend(h.elements().iter().copied());
            }
            outer
        })
        .collect()
}

/// Merges a drawn shape (fill and/or stroke) into a [`PlanarShapeGraph`] following Adobe
/// Animate Merge Drawing rules:
/// - Same-color overlapping fills fuse into a single face (`Union`).
/// - Different-color overlapping fills punch out underlying faces (`Difference`).
/// - Intersecting strokes split into independent selectable edge segments.
/// - Strokes crossing filled faces slice them into independent faces.
pub fn merge_shape_into_planar(
    graph: &mut PlanarShapeGraph,
    path: &BezPath,
    fill: Option<FillStyle>,
    stroke: Option<StrokeStyle>,
) -> Vec<ElementId> {
    let mut created_ids = Vec::new();
    let new_bb = path.bounding_box().inflate(1.5, 1.5);

    // 1. Merge Fill (if closed).
    if let Some(new_fill) = fill
        && is_path_closed(path)
    {
        let mut fused = path.clone();
        let mut kept_faces: Vec<VectorShape> = Vec::with_capacity(graph.faces.len());

        for existing in std::mem::take(&mut graph.faces) {
            let ex_path = existing.path.to_kurbo();
            if !ex_path.bounding_box().inflate(1.5, 1.5).overlaps(new_bb) {
                kept_faces.push(existing);
                continue;
            }
            if existing.fill.as_ref() == Some(&new_fill) {
                let touches = boolean_op(
                    &ex_path,
                    &fused,
                    BooleanOp::Intersection,
                    FillRule::EvenOdd,
                    0.35,
                    0.5,
                )
                .map(|p| !p.elements().is_empty())
                .unwrap_or(false);
                if touches
                    && let Ok(merged) =
                        boolean_op(&ex_path, &fused, BooleanOp::Union, FillRule::EvenOdd, 0.35, 0.5)
                    && !merged.elements().is_empty()
                {
                    fused = merged;
                    continue;
                }
                kept_faces.push(existing);
            } else if let Ok(diff) = boolean_op(
                &ex_path,
                &fused,
                BooleanOp::Difference,
                FillRule::EvenOdd,
                0.35,
                0.5,
            ) {
                for comp in split_closed_path_into_components(&diff) {
                    if path_signed_area(&comp).abs() > 0.5 {
                        kept_faces.push(VectorShape {
                            id: ElementId::new(),
                            path: SerializableBezPath::from(&comp),
                            fill: existing.fill.clone(),
                            stroke: None,
                            fill_rule: FillRule::EvenOdd,
                        });
                    }
                }
            } else {
                kept_faces.push(existing);
            }
        }

        graph.faces = kept_faces;
        for comp in split_closed_path_into_components(&fused) {
            if path_signed_area(&comp).abs() > 0.5 {
                let id = ElementId::new();
                created_ids.push(id);
                graph.faces.push(VectorShape {
                    id,
                    path: SerializableBezPath::from(&comp),
                    fill: Some(new_fill.clone()),
                    stroke: None,
                    fill_rule: FillRule::EvenOdd,
                });
            }
        }
    }

    // 2. Split Edges (if stroke is present).
    if let Some(new_stroke) = stroke {
        let mut all_segs: Vec<(PathSeg, StrokeStyle)> = Vec::new();
        for edge in &graph.edges {
            let st = edge.stroke.clone().unwrap_or_else(|| new_stroke.clone());
            for seg in edge.path.to_kurbo().segments() {
                all_segs.push((seg, st.clone()));
            }
        }
        for seg in path.segments() {
            all_segs.push((seg, new_stroke.clone()));
        }
        let split = split_segments_at_intersections(&all_segs);
        let mut new_edges = Vec::with_capacity(split.len());
        for (seg, st) in split {
            let mut ep = BezPath::new();
            match seg {
                PathSeg::Line(l) => {
                    ep.move_to(l.p0);
                    ep.line_to(l.p1);
                }
                PathSeg::Quad(q) => {
                    ep.move_to(q.p0);
                    ep.quad_to(q.p1, q.p2);
                }
                PathSeg::Cubic(c) => {
                    ep.move_to(c.p0);
                    ep.curve_to(c.p1, c.p2, c.p3);
                }
            }
            let id = ElementId::new();
            if ep.bounding_box().inflate(1.0, 1.0).overlaps(new_bb) {
                created_ids.push(id);
            }
            new_edges.push(VectorShape {
                id,
                path: SerializableBezPath::from(&ep),
                fill: None,
                stroke: Some(st),
                fill_rule: FillRule::NonZero,
            });
        }
        graph.edges = new_edges;
    }

    // 3. Slice filled faces by overlapping stroke edges.
    if !graph.edges.is_empty() && !graph.faces.is_empty() {
        let edge_lines = flatten_paths_to_lines(
            &graph
                .edges
                .iter()
                .map(|e| e.path.to_kurbo())
                .collect::<Vec<_>>(),
        );
        let mut sliced_faces: Vec<VectorShape> = Vec::with_capacity(graph.faces.len());
        for face in std::mem::take(&mut graph.faces) {
            let fpath = face.path.to_kurbo();
            let fbb = fpath.bounding_box().inflate(1.0, 1.0);
            let overlapping: Vec<Line> = edge_lines
                .iter()
                .copied()
                .filter(|l| Rect::from_points(l.p0, l.p1).overlaps(fbb))
                .collect();
            if overlapping.is_empty() {
                sliced_faces.push(face);
                continue;
            }
            let mut combined = flatten_paths_to_lines(&[fpath.clone()]);
            combined.extend(overlapping);
            let sub_faces = extract_bounded_faces(&combined);
            let inside: Vec<BezPath> = sub_faces
                .into_iter()
                .filter(|sf| {
                    interior_sample_point(sf)
                        .is_some_and(|p| point_in_closed_path(&fpath, face.fill_rule, p))
                })
                .collect();
            if inside.len() >= 2 {
                for sf in inside {
                    let id = ElementId::new();
                    created_ids.push(id);
                    sliced_faces.push(VectorShape {
                        id,
                        path: SerializableBezPath::from(&sf),
                        fill: face.fill.clone(),
                        stroke: None,
                        fill_rule: FillRule::EvenOdd,
                    });
                }
            } else {
                sliced_faces.push(face);
            }
        }
        graph.faces = sliced_faces;
    }

    created_ids
}

/// Merges a newly drawn shape (world-space `new_path`) directly into a keyframe's
/// `DisplayElement` list, preserving Z-order of all isolated elements (Object Drawings,
/// multi-shape groups, symbols, bitmaps, text).
pub fn merge_shape_into_keyframe_elements(
    elements: &[DisplayElement],
    new_path: &BezPath,
    new_fill: Option<FillStyle>,
    new_stroke: Option<StrokeStyle>,
) -> (Vec<DisplayElement>, Vec<ElementId>, bool) {
    let query_bb = new_path.bounding_box().inflate(2.0, 2.0);
    let mut overlapping_indices: Vec<usize> = Vec::new();

    for (idx, el) in elements.iter().enumerate() {
        let DisplayElement::VectorObject(group) = el else {
            continue;
        };
        if group.is_isolated_from_merge() {
            continue;
        }
        let affine = group.transform.to_affine();
        if let Some(shape) = group.shapes.first() {
            let mut wp = shape.path.to_kurbo();
            wp.apply_affine(affine);
            if wp.bounding_box().inflate(1.0, 1.0).overlaps(query_bb) {
                overlapping_indices.push(idx);
            }
        }
    }

    if overlapping_indices.is_empty() {
        let mut out = elements.to_vec();
        let gid = ElementId::new();
        out.push(DisplayElement::VectorObject(VectorGroup {
            id: gid,
            shapes: vec![VectorShape {
                id: ElementId::new(),
                path: SerializableBezPath::from(new_path),
                fill: new_fill,
                stroke: new_stroke,
                fill_rule: FillRule::NonZero,
            }],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        }));
        return (out, vec![gid], false);
    }

    // Build a temporary PlanarShapeGraph from all overlapping Merge Drawing elements.
    let mut graph = PlanarShapeGraph::default();
    let overlap_set: HashSet<usize> = overlapping_indices.iter().copied().collect();
    let insert_pos = overlapping_indices[0];

    for &idx in &overlapping_indices {
        if let DisplayElement::VectorObject(group) = &elements[idx]
            && let Some(shape) = group.shapes.first()
        {
            let affine = group.transform.to_affine();
            let mut wp = shape.path.to_kurbo();
            wp.apply_affine(affine);
            if let Some(ref f) = shape.fill
                && is_path_closed(&wp)
            {
                graph.faces.push(VectorShape {
                    id: shape.id,
                    path: SerializableBezPath::from(&wp),
                    fill: Some(f.clone()),
                    stroke: None,
                    fill_rule: shape.fill_rule,
                });
            }
            if let Some(ref st) = shape.stroke {
                graph.edges.push(VectorShape {
                    id: ElementId::new(),
                    path: SerializableBezPath::from(&wp),
                    fill: None,
                    stroke: Some(st.clone()),
                    fill_rule: FillRule::NonZero,
                });
            }
        }
    }

    merge_shape_into_planar(&mut graph, new_path, new_fill, new_stroke);

    let mut replacement: Vec<DisplayElement> =
        Vec::with_capacity(graph.faces.len() + graph.edges.len());
    let mut created_ids: Vec<ElementId> = Vec::new();
    for shape in graph.faces.into_iter().chain(graph.edges.into_iter()) {
        let gid = ElementId::new();
        created_ids.push(gid);
        replacement.push(DisplayElement::VectorObject(VectorGroup {
            id: gid,
            shapes: vec![shape],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        }));
    }

    let mut out: Vec<DisplayElement> = Vec::with_capacity(elements.len() + replacement.len());
    for (idx, el) in elements.iter().enumerate() {
        if idx == insert_pos {
            out.extend(replacement.drain(..));
        }
        if !overlap_set.contains(&idx) {
            out.push(el.clone());
        }
    }
    if !replacement.is_empty() {
        out.extend(replacement);
    }

    (out, created_ids, true)
}
