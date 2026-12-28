//! Exact Bézier node editing operations: De Casteljau segment subdivision, anchor deletion,
//! Corner / Smooth / Symmetric conversion, and tangent-coupled handle manipulation.

use celaryr_model::{PathElement, SerializableBezPath};
use kurbo::{CubicBez, Line, ParamCurve, Point, QuadBez};

use crate::error::VectorError;

/// Anchor tangent mode for Bézier corner/curve conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeCornerMode {
    Corner,
    Smooth,
    Symmetric,
}

/// Inserts a new anchor vertex on segment `segment_index` at parameter `t` (`0 < t < 1`)
/// using exact De Casteljau subdivision so the geometric curve is preserved identically.
pub fn insert_node_at_segment(
    path: &SerializableBezPath,
    segment_index: usize,
    t: f64,
) -> Result<SerializableBezPath, VectorError> {
    if !t.is_finite() || t <= 0.0 || t >= 1.0 {
        return Err(VectorError::InvalidParameter(t));
    }

    let mut out = Vec::with_capacity(path.elements.len() + 1);
    let mut subpath_start = Point::ZERO;
    let mut cur = Point::ZERO;
    let mut seg_idx = 0usize;
    let mut inserted = false;

    for &el in &path.elements {
        match el {
            PathElement::MoveTo([x, y]) => {
                let p = Point::new(x, y);
                subpath_start = p;
                cur = p;
                out.push(el);
            }
            PathElement::LineTo([x, y]) => {
                let p = Point::new(x, y);
                if seg_idx == segment_index {
                    let mid = Line::new(cur, p).eval(t);
                    out.push(PathElement::LineTo([mid.x, mid.y]));
                    out.push(el);
                    inserted = true;
                } else {
                    out.push(el);
                }
                cur = p;
                seg_idx += 1;
            }
            PathElement::QuadTo([cx, cy], [x, y]) => {
                let c = Point::new(cx, cy);
                let p = Point::new(x, y);
                if seg_idx == segment_index {
                    let q = QuadBez::new(cur, c, p);
                    let q0 = q.subsegment(0.0..t);
                    let q1 = q.subsegment(t..1.0);
                    out.push(PathElement::QuadTo([q0.p1.x, q0.p1.y], [q0.p2.x, q0.p2.y]));
                    out.push(PathElement::QuadTo([q1.p1.x, q1.p1.y], [q1.p2.x, q1.p2.y]));
                    inserted = true;
                } else {
                    out.push(el);
                }
                cur = p;
                seg_idx += 1;
            }
            PathElement::CurveTo([c1x, c1y], [c2x, c2y], [x, y]) => {
                let c1 = Point::new(c1x, c1y);
                let c2 = Point::new(c2x, c2y);
                let p = Point::new(x, y);
                if seg_idx == segment_index {
                    let cb = CubicBez::new(cur, c1, c2, p);
                    let c0 = cb.subsegment(0.0..t);
                    let c1s = cb.subsegment(t..1.0);
                    out.push(PathElement::CurveTo(
                        [c0.p1.x, c0.p1.y],
                        [c0.p2.x, c0.p2.y],
                        [c0.p3.x, c0.p3.y],
                    ));
                    out.push(PathElement::CurveTo(
                        [c1s.p1.x, c1s.p1.y],
                        [c1s.p2.x, c1s.p2.y],
                        [c1s.p3.x, c1s.p3.y],
                    ));
                    inserted = true;
                } else {
                    out.push(el);
                }
                cur = p;
                seg_idx += 1;
            }
            PathElement::ClosePath => {
                if cur.distance_squared(subpath_start) > 1e-8 {
                    if seg_idx == segment_index {
                        let mid = Line::new(cur, subpath_start).eval(t);
                        out.push(PathElement::LineTo([mid.x, mid.y]));
                        inserted = true;
                    }
                    seg_idx += 1;
                }
                cur = subpath_start;
                out.push(PathElement::ClosePath);
            }
        }
    }

    if !inserted {
        return Err(VectorError::InvalidSegmentIndex {
            index: segment_index,
            count: seg_idx,
        });
    }

    Ok(SerializableBezPath::new(out))
}

#[derive(Debug, Clone)]
struct EditableNode {
    source_idx: usize,
    anchor: Point,
    in_handle: Option<Point>,
    out_handle: Option<Point>,
}

#[derive(Debug, Clone)]
struct EditableSubpath {
    nodes: Vec<EditableNode>,
    closed: bool,
}

fn decompose_subpaths(path: &SerializableBezPath) -> Vec<EditableSubpath> {
    let mut subpaths = Vec::new();
    let mut cur_nodes: Vec<EditableNode> = Vec::new();

    for (idx, &el) in path.elements.iter().enumerate() {
        match el {
            PathElement::MoveTo([x, y]) => {
                if !cur_nodes.is_empty() {
                    subpaths.push(EditableSubpath {
                        nodes: std::mem::take(&mut cur_nodes),
                        closed: false,
                    });
                }
                cur_nodes.push(EditableNode {
                    source_idx: idx,
                    anchor: Point::new(x, y),
                    in_handle: None,
                    out_handle: None,
                });
            }
            PathElement::LineTo([x, y]) => {
                cur_nodes.push(EditableNode {
                    source_idx: idx,
                    anchor: Point::new(x, y),
                    in_handle: None,
                    out_handle: None,
                });
            }
            PathElement::QuadTo([cx, cy], [x, y]) => {
                let q1 = Point::new(cx, cy);
                let end = Point::new(x, y);
                if let Some(prev) = cur_nodes.last_mut() {
                    let start = prev.anchor;
                    prev.out_handle = Some(start.lerp(q1, 2.0 / 3.0));
                    cur_nodes.push(EditableNode {
                        source_idx: idx,
                        anchor: end,
                        in_handle: Some(end.lerp(q1, 2.0 / 3.0)),
                        out_handle: None,
                    });
                }
            }
            PathElement::CurveTo([c1x, c1y], [c2x, c2y], [x, y]) => {
                let c1 = Point::new(c1x, c1y);
                let c2 = Point::new(c2x, c2y);
                let end = Point::new(x, y);
                if let Some(prev) = cur_nodes.last_mut()
                    && c1.distance_squared(prev.anchor) > 1e-6
                {
                    prev.out_handle = Some(c1);
                }
                cur_nodes.push(EditableNode {
                    source_idx: idx,
                    anchor: end,
                    in_handle: (c2.distance_squared(end) > 1e-6).then_some(c2),
                    out_handle: None,
                });
            }
            PathElement::ClosePath => {
                if !cur_nodes.is_empty() {
                    // Merge duplicate closing anchor back into node 0 so closed loops stay watertight.
                    if cur_nodes.len() >= 2 {
                        let first_pos = cur_nodes[0].anchor;
                        if cur_nodes.last().unwrap().anchor.distance_squared(first_pos) <= 1e-6 {
                            let last = cur_nodes.pop().unwrap();
                            cur_nodes[0].in_handle = last.in_handle;
                        }
                    }
                    subpaths.push(EditableSubpath {
                        nodes: std::mem::take(&mut cur_nodes),
                        closed: true,
                    });
                }
            }
        }
    }

    if !cur_nodes.is_empty() {
        subpaths.push(EditableSubpath {
            nodes: cur_nodes,
            closed: false,
        });
    }

    subpaths
}

fn emit_subpaths(subpaths: &[EditableSubpath]) -> Option<SerializableBezPath> {
    let mut out = Vec::new();
    for sp in subpaths {
        if sp.nodes.len() < 2 {
            continue;
        }
        out.push(PathElement::MoveTo([sp.nodes[0].anchor.x, sp.nodes[0].anchor.y]));
        for i in 1..sp.nodes.len() {
            push_editable_segment(&mut out, &sp.nodes[i - 1], &sp.nodes[i]);
        }
        if sp.closed && sp.nodes.len() >= 3 {
            let last = sp.nodes.last().unwrap();
            let first = &sp.nodes[0];
            if last.out_handle.is_some() || first.in_handle.is_some() {
                let c1 = last.out_handle.unwrap_or(last.anchor);
                let c2 = first.in_handle.unwrap_or(first.anchor);
                out.push(PathElement::CurveTo(
                    [c1.x, c1.y],
                    [c2.x, c2.y],
                    [first.anchor.x, first.anchor.y],
                ));
            }
            out.push(PathElement::ClosePath);
        }
    }
    if out.len() >= 2 {
        Some(SerializableBezPath::new(out))
    } else {
        None
    }
}

fn push_editable_segment(out: &mut Vec<PathElement>, a: &EditableNode, b: &EditableNode) {
    let out_h = a.out_handle.filter(|h| h.distance_squared(a.anchor) > 1e-6);
    let in_h = b.in_handle.filter(|h| h.distance_squared(b.anchor) > 1e-6);
    if out_h.is_none() && in_h.is_none() {
        out.push(PathElement::LineTo([b.anchor.x, b.anchor.y]));
    } else {
        let c1 = out_h.unwrap_or(a.anchor);
        let c2 = in_h.unwrap_or(b.anchor);
        out.push(PathElement::CurveTo(
            [c1.x, c1.y],
            [c2.x, c2.y],
            [b.anchor.x, b.anchor.y],
        ));
    }
}

/// Deletes anchor nodes matching any `element_index` in `element_indices`.
/// Returns `None` if no valid subpath (`>= 2` anchors) remains.
pub fn delete_anchor_nodes(
    path: &SerializableBezPath,
    element_indices: &[usize],
) -> Option<SerializableBezPath> {
    if element_indices.is_empty() {
        return Some(path.clone());
    }
    let mut subpaths = decompose_subpaths(path);
    let mut removed_any = false;
    for sp in &mut subpaths {
        let before = sp.nodes.len();
        sp.nodes.retain(|n| !element_indices.contains(&n.source_idx));
        if sp.nodes.len() < before {
            removed_any = true;
            if sp.closed && sp.nodes.len() < 3 {
                sp.closed = false;
            }
        }
    }
    subpaths.retain(|sp| sp.nodes.len() >= 2);
    if !removed_any {
        return Some(path.clone());
    }
    emit_subpaths(&subpaths)
}

/// Converts the anchor node at `element_index` to `Corner`, `Smooth`, or `Symmetric`.
pub fn convert_anchor_mode(
    path: &SerializableBezPath,
    element_index: usize,
    mode: NodeCornerMode,
) -> Option<SerializableBezPath> {
    let mut subpaths = decompose_subpaths(path);
    let mut found = false;

    for sp in &mut subpaths {
        let n = sp.nodes.len();
        let Some(pos) = sp.nodes.iter().position(|nd| nd.source_idx == element_index) else {
            continue;
        };
        found = true;
        match mode {
            NodeCornerMode::Corner => {
                sp.nodes[pos].in_handle = None;
                sp.nodes[pos].out_handle = None;
            }
            NodeCornerMode::Smooth | NodeCornerMode::Symmetric => {
                let prev_idx = if pos > 0 {
                    Some(pos - 1)
                } else if sp.closed && n >= 3 {
                    Some(n - 1)
                } else {
                    None
                };
                let next_idx = if pos + 1 < n {
                    Some(pos + 1)
                } else if sp.closed && n >= 3 {
                    Some(0)
                } else {
                    None
                };
                let anchor = sp.nodes[pos].anchor;
                let dir = match (prev_idx, next_idx) {
                    (Some(pi), Some(ni)) => sp.nodes[ni].anchor - sp.nodes[pi].anchor,
                    (Some(pi), None) => anchor - sp.nodes[pi].anchor,
                    (None, Some(ni)) => sp.nodes[ni].anchor - anchor,
                    (None, None) => continue,
                };
                let len = dir.hypot();
                if len <= 1e-6 {
                    continue;
                }
                let u = dir / len;
                let prev_dist = prev_idx
                    .map(|pi| anchor.distance(sp.nodes[pi].anchor))
                    .unwrap_or(40.0);
                let next_dist = next_idx
                    .map(|ni| anchor.distance(sp.nodes[ni].anchor))
                    .unwrap_or(40.0);

                let (in_len, out_len) = match mode {
                    NodeCornerMode::Smooth => {
                        let il = sp.nodes[pos]
                            .in_handle
                            .map(|h| h.distance(anchor))
                            .filter(|&d| d > 1e-3)
                            .unwrap_or(prev_dist * 0.25);
                        let ol = sp.nodes[pos]
                            .out_handle
                            .map(|h| h.distance(anchor))
                            .filter(|&d| d > 1e-3)
                            .unwrap_or(next_dist * 0.25);
                        (il, ol)
                    }
                    NodeCornerMode::Symmetric => {
                        let sym = (prev_dist.min(next_dist) * 0.25).max(4.0);
                        (sym, sym)
                    }
                    NodeCornerMode::Corner => unreachable!(),
                };
                if prev_idx.is_some() {
                    sp.nodes[pos].in_handle = Some(anchor - u * in_len);
                }
                if next_idx.is_some() {
                    sp.nodes[pos].out_handle = Some(anchor + u * out_len);
                }
            }
        }
        break;
    }

    if !found {
        return None;
    }
    emit_subpaths(&subpaths)
}

/// Moves a cubic/quad control handle at `element_index` to `new_pos`.
/// When `break_tangent` is `false` and the opposite handle across the shared anchor was
/// collinear (within ~12°), rotates the opposite handle to remain smooth while keeping its length.
pub fn move_handle_with_symmetry(
    path: &SerializableBezPath,
    element_index: usize,
    is_control1: bool,
    new_pos: Point,
    break_tangent: bool,
) -> Option<SerializableBezPath> {
    let mut subpaths = decompose_subpaths(path);
    let mut found = false;

    for sp in &mut subpaths {
        let n = sp.nodes.len();
        let Some(pos) = sp.nodes.iter().position(|nd| nd.source_idx == element_index) else {
            continue;
        };
        found = true;
        if is_control1 {
            // `Control1` of segment ending at `pos` is `out_handle` of previous node.
            let owner_idx = if pos > 0 {
                pos - 1
            } else if sp.closed && n >= 2 {
                n - 1
            } else {
                return None;
            };
            let anchor = sp.nodes[owner_idx].anchor;
            let old_handle = sp.nodes[owner_idx].out_handle;
            sp.nodes[owner_idx].out_handle = Some(new_pos);

            if !break_tangent
                && let (Some(old_out), Some(opp_in)) = (old_handle, sp.nodes[owner_idx].in_handle)
                && are_handles_opposite(anchor, old_out, opp_in)
            {
                let v = new_pos - anchor;
                let vl = v.hypot();
                if vl > 1e-6 {
                    let opp_len = opp_in.distance(anchor);
                    sp.nodes[owner_idx].in_handle = Some(anchor - (v / vl) * opp_len);
                }
            }
        } else {
            // `Control2` of segment ending at `pos` is `in_handle` of `pos`.
            let anchor = sp.nodes[pos].anchor;
            let old_handle = sp.nodes[pos].in_handle;
            sp.nodes[pos].in_handle = Some(new_pos);

            if !break_tangent
                && let (Some(old_in), Some(opp_out)) = (old_handle, sp.nodes[pos].out_handle)
                && are_handles_opposite(anchor, old_in, opp_out)
            {
                let v = new_pos - anchor;
                let vl = v.hypot();
                if vl > 1e-6 {
                    let opp_len = opp_out.distance(anchor);
                    sp.nodes[pos].out_handle = Some(anchor - (v / vl) * opp_len);
                }
            }
        }
        break;
    }

    if !found {
        return None;
    }
    emit_subpaths(&subpaths)
}

fn are_handles_opposite(anchor: Point, h1: Point, h2: Point) -> bool {
    let v1 = h1 - anchor;
    let v2 = h2 - anchor;
    let l1 = v1.hypot();
    let l2 = v2.hypot();
    if l1 <= 1e-4 || l2 <= 1e-4 {
        return false;
    }
    let cos_angle = (v1.dot(v2) / (l1 * l2)).clamp(-1.0, 1.0);
    cos_angle <= -12.0_f64.to_radians().cos()
}
