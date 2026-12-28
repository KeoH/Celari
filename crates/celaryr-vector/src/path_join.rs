//! Path endpoint welding, reversal, and multi-path joining for open vector shapes.

use celaryr_model::{
    ElementId, FillStyle, PathElement, SerializableBezPath, Transform2D, VectorGroup, VectorShape,
};
use kurbo::{Affine, Point};

/// Which end of an open single-subpath curve is being referenced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointEnd {
    Start,
    End,
}

/// World- or local-space summary of an open single-subpath shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpenPathEndpoints {
    pub start: Point,
    pub end: Point,
    pub segment_count: usize,
    pub has_curves: bool,
}

/// Result of joining open vector shapes across one or more [`VectorGroup`]s.
#[derive(Debug, Clone)]
pub struct JoinPathsReport {
    /// Resulting groups replacing the input groups (untouched + merged/closed chains).
    pub groups: Vec<VectorGroup>,
    /// IDs of groups that participated in at least one weld or self-close.
    pub merged_group_ids: Vec<ElementId>,
    /// Total number of vertex welds (including self-closes) performed.
    pub welds_performed: usize,
    /// Number of chains closed into watertight loops.
    pub closed_count: usize,
}

/// Applies `affine` to every point and control point in `path`, preserving `ClosePath`.
pub fn transform_serializable_path(
    path: &SerializableBezPath,
    affine: Affine,
) -> SerializableBezPath {
    let elements = path
        .elements
        .iter()
        .map(|&el| match el {
            PathElement::MoveTo([x, y]) => {
                let p = affine * Point::new(x, y);
                PathElement::MoveTo([p.x, p.y])
            }
            PathElement::LineTo([x, y]) => {
                let p = affine * Point::new(x, y);
                PathElement::LineTo([p.x, p.y])
            }
            PathElement::QuadTo([cx, cy], [x, y]) => {
                let c = affine * Point::new(cx, cy);
                let p = affine * Point::new(x, y);
                PathElement::QuadTo([c.x, c.y], [p.x, p.y])
            }
            PathElement::CurveTo([c1x, c1y], [c2x, c2y], [x, y]) => {
                let c1 = affine * Point::new(c1x, c1y);
                let c2 = affine * Point::new(c2x, c2y);
                let p = affine * Point::new(x, y);
                PathElement::CurveTo([c1.x, c1.y], [c2.x, c2.y], [p.x, p.y])
            }
            PathElement::ClosePath => PathElement::ClosePath,
        })
        .collect();
    SerializableBezPath::new(elements)
}

/// Returns endpoint info if `path` is a single open subpath (no `ClosePath`, no extra `MoveTo`).
pub fn open_subpath_endpoints(
    path: &SerializableBezPath,
    affine: Affine,
) -> Option<OpenPathEndpoints> {
    if path.elements.len() < 2 {
        return None;
    }
    let PathElement::MoveTo([sx, sy]) = path.elements[0] else {
        return None;
    };
    let mut last_anchor = [sx, sy];
    let mut has_curves = false;
    for &el in &path.elements[1..] {
        match el {
            PathElement::MoveTo(_) | PathElement::ClosePath => return None,
            PathElement::LineTo(p) => last_anchor = p,
            PathElement::QuadTo(_, p) => {
                last_anchor = p;
                has_curves = true;
            }
            PathElement::CurveTo(_, _, p) => {
                last_anchor = p;
                has_curves = true;
            }
        }
    }
    Some(OpenPathEndpoints {
        start: affine * Point::new(sx, sy),
        end: affine * Point::new(last_anchor[0], last_anchor[1]),
        segment_count: path.elements.len() - 1,
        has_curves,
    })
}

/// Returns `true` if `path` is an open single subpath with enough segments to form a closed shape.
pub fn can_close_open_subpath(path: &SerializableBezPath) -> bool {
    open_subpath_endpoints(path, Affine::IDENTITY)
        .is_some_and(|ep| ep.segment_count >= 3 || (ep.segment_count >= 2 && ep.has_curves))
}

/// Reverses the direction of an open single subpath, preserving `QuadTo` and swapping `CurveTo` handles.
pub fn reverse_open_path(path: &SerializableBezPath) -> Option<SerializableBezPath> {
    open_subpath_endpoints(path, Affine::IDENTITY)?;
    let PathElement::MoveTo(start) = path.elements[0] else {
        return None;
    };
    let mut segs: Vec<([f64; 2], PathElement)> = Vec::with_capacity(path.elements.len() - 1);
    let mut cur = start;
    for &el in &path.elements[1..] {
        match el {
            PathElement::LineTo(p) => {
                segs.push((cur, el));
                cur = p;
            }
            PathElement::QuadTo(_, p) => {
                segs.push((cur, el));
                cur = p;
            }
            PathElement::CurveTo(_, _, p) => {
                segs.push((cur, el));
                cur = p;
            }
            PathElement::MoveTo(_) | PathElement::ClosePath => return None,
        }
    }

    let mut out = Vec::with_capacity(path.elements.len());
    out.push(PathElement::MoveTo(cur));
    for (seg_start, el) in segs.into_iter().rev() {
        let rev = match el {
            PathElement::LineTo(_) => PathElement::LineTo(seg_start),
            PathElement::QuadTo(c, _) => PathElement::QuadTo(c, seg_start),
            PathElement::CurveTo(c1, c2, _) => PathElement::CurveTo(c2, c1, seg_start),
            PathElement::MoveTo(_) | PathElement::ClosePath => return None,
        };
        out.push(rev);
    }
    Some(SerializableBezPath::new(out))
}

fn move_start_to(elements: &mut [PathElement], new_pt: Point) {
    let Some(PathElement::MoveTo(start)) = elements.first_mut() else {
        return;
    };
    let dx = new_pt.x - start[0];
    let dy = new_pt.y - start[1];
    *start = [new_pt.x, new_pt.y];
    if let Some(PathElement::CurveTo(c1, _, _)) = elements.get_mut(1) {
        c1[0] += dx;
        c1[1] += dy;
    }
}

fn move_end_to(elements: &mut [PathElement], new_pt: Point) {
    let Some(last) = elements.last_mut() else {
        return;
    };
    match last {
        PathElement::LineTo(p) | PathElement::QuadTo(_, p) => {
            *p = [new_pt.x, new_pt.y];
        }
        PathElement::CurveTo(_, c2, p) => {
            let dx = new_pt.x - p[0];
            let dy = new_pt.y - p[1];
            *p = [new_pt.x, new_pt.y];
            c2[0] += dx;
            c2[1] += dy;
        }
        PathElement::MoveTo(_) | PathElement::ClosePath => {}
    }
}

/// Closes an open single subpath by welding both endpoints at `weld_pt`.
///
/// If the trailing segment is a `LineTo`, it is popped before emitting `ClosePath` so the
/// closing edge does not leave a redundant duplicate vertex at `weld_pt`.
pub fn close_open_path_welding_ends(
    path: &SerializableBezPath,
    weld_pt: Point,
) -> Option<SerializableBezPath> {
    if !can_close_open_subpath(path) {
        return None;
    }
    let mut els = path.elements.clone();
    move_start_to(&mut els, weld_pt);
    match els.last() {
        Some(PathElement::LineTo(_)) => {
            els.pop();
        }
        Some(PathElement::QuadTo(_, _)) | Some(PathElement::CurveTo(_, _, _)) => {
            move_end_to(&mut els, weld_pt);
        }
        _ => return None,
    }
    els.push(PathElement::ClosePath);
    Some(SerializableBezPath::new(els))
}

/// Welds two open single subpaths at `(end_a, end_b)` using `weld_pt`.
///
/// Returns `(merged_path, was_auto_closed)`. When `auto_close_tolerance > 0.0` and the
/// resulting open chain has enough segments with its free ends within `auto_close_tolerance`,
/// it is automatically closed at their midpoint.
pub fn weld_open_paths(
    path_a: &SerializableBezPath,
    end_a: EndpointEnd,
    path_b: &SerializableBezPath,
    end_b: EndpointEnd,
    weld_pt: Point,
    auto_close_tolerance: f64,
) -> Option<(SerializableBezPath, bool)> {
    open_subpath_endpoints(path_a, Affine::IDENTITY)?;
    open_subpath_endpoints(path_b, Affine::IDENTITY)?;

    let mut a = match end_a {
        EndpointEnd::End => path_a.clone(),
        EndpointEnd::Start => reverse_open_path(path_a)?,
    };
    let mut b = match end_b {
        EndpointEnd::Start => path_b.clone(),
        EndpointEnd::End => reverse_open_path(path_b)?,
    };

    move_end_to(&mut a.elements, weld_pt);
    move_start_to(&mut b.elements, weld_pt);

    let mut elements = a.elements;
    elements.extend_from_slice(&b.elements[1..]);
    let merged = SerializableBezPath::new(elements);

    if auto_close_tolerance > 0.0
        && can_close_open_subpath(&merged)
        && let Some(ep) = open_subpath_endpoints(&merged, Affine::IDENTITY)
        && ep.start.distance(ep.end) <= auto_close_tolerance
        && let Some(closed) = close_open_path_welding_ends(&merged, ep.start.lerp(ep.end, 0.5))
    {
        return Some((closed, true));
    }

    Some((merged, false))
}

#[derive(Clone)]
struct OpenChain {
    source_group_idx: usize,
    shape: VectorShape,
    touched: bool,
}

/// Joins open single-subpath vector shapes across `groups` in world space by greedily welding
/// the closest endpoint pairs within `tolerance` and auto-closing loops.
///
/// Returns `None` if no welds or closures occur.
pub fn join_open_vector_groups(
    groups: &[VectorGroup],
    tolerance: f64,
    fallback_weld_closest_pair: bool,
    fill_on_close: Option<FillStyle>,
) -> Option<JoinPathsReport> {
    let mut open_chains: Vec<OpenChain> = Vec::new();
    let mut closed_chains: Vec<OpenChain> = Vec::new();
    let mut untouched_per_group: Vec<Vec<VectorShape>> = vec![Vec::new(); groups.len()];

    for (g_idx, group) in groups.iter().enumerate() {
        let affine = group.transform.to_affine();
        for shape in &group.shapes {
            if open_subpath_endpoints(&shape.path, Affine::IDENTITY).is_some() {
                let mut world_shape = shape.clone();
                world_shape.path = transform_serializable_path(&shape.path, affine);
                open_chains.push(OpenChain {
                    source_group_idx: g_idx,
                    shape: world_shape,
                    touched: false,
                });
            } else {
                untouched_per_group[g_idx].push(shape.clone());
            }
        }
    }

    if open_chains.is_empty() {
        return None;
    }

    let mut welds_performed = 0usize;
    let mut closed_count = 0usize;

    enum Candidate {
        Pair {
            i: usize,
            end_a: EndpointEnd,
            p_a: Point,
            j: usize,
            end_b: EndpointEnd,
            p_b: Point,
            dist: f64,
        },
        SelfClose {
            i: usize,
            p_start: Point,
            p_end: Point,
            dist: f64,
        },
    }

    let find_best_candidate = |chains: &[OpenChain], max_dist: f64, allow_self: bool| -> Option<Candidate> {
        let mut best: Option<Candidate> = None;
        let best_dist = |cand: &Option<Candidate>| match cand {
            Some(Candidate::Pair { dist, .. }) | Some(Candidate::SelfClose { dist, .. }) => *dist,
            None => max_dist,
        };

        let eps: Vec<OpenPathEndpoints> = chains
            .iter()
            .filter_map(|c| open_subpath_endpoints(&c.shape.path, Affine::IDENTITY))
            .collect();
        if eps.len() != chains.len() {
            return None;
        }

        for i in 0..chains.len() {
            if allow_self && can_close_open_subpath(&chains[i].shape.path) {
                let d = eps[i].start.distance(eps[i].end);
                if d <= best_dist(&best) && (best.is_none() || d < best_dist(&best)) {
                    best = Some(Candidate::SelfClose {
                        i,
                        p_start: eps[i].start,
                        p_end: eps[i].end,
                        dist: d,
                    });
                }
            }
            for j in (i + 1)..chains.len() {
                for (end_a, p_a) in [
                    (EndpointEnd::Start, eps[i].start),
                    (EndpointEnd::End, eps[i].end),
                ] {
                    for (end_b, p_b) in [
                        (EndpointEnd::Start, eps[j].start),
                        (EndpointEnd::End, eps[j].end),
                    ] {
                        let d = p_a.distance(p_b);
                        if d <= best_dist(&best) && (best.is_none() || d < best_dist(&best)) {
                            best = Some(Candidate::Pair {
                                i,
                                end_a,
                                p_a,
                                j,
                                end_b,
                                p_b,
                                dist: d,
                            });
                        }
                    }
                }
            }
        }
        best
    };

    let apply_pair_weld = |chains: &mut Vec<OpenChain>,
                           i: usize,
                           end_a: EndpointEnd,
                           p_a: Point,
                           j: usize,
                           end_b: EndpointEnd,
                           p_b: Point,
                           closed_out: &mut Vec<OpenChain>,
                           welds: &mut usize,
                           closed_n: &mut usize|
     -> bool {
        let weld_pt = p_a.lerp(p_b, 0.5);
        let Some((merged_path, was_closed)) = weld_open_paths(
            &chains[i].shape.path,
            end_a,
            &chains[j].shape.path,
            end_b,
            weld_pt,
            tolerance,
        ) else {
            return false;
        };
        let other = chains.remove(j);
        let mut chain = std::mem::replace(
            &mut chains[i],
            OpenChain {
                source_group_idx: 0,
                shape: other.shape.clone(),
                touched: false,
            },
        );
        chain.shape.path = merged_path;
        if chain.shape.stroke.is_none() {
            chain.shape.stroke = other.shape.stroke;
        }
        if chain.shape.fill.is_none() {
            chain.shape.fill = other.shape.fill;
        }
        chain.touched = true;
        *welds += 1;
        if was_closed {
            if chain.shape.fill.is_none() {
                chain.shape.fill = fill_on_close.clone();
            }
            *closed_n += 1;
            closed_out.push(chain);
            chains.remove(i);
        } else {
            chains[i] = chain;
        }
        true
    };

    while let Some(cand) = find_best_candidate(&open_chains, tolerance, true) {
        match cand {
            Candidate::Pair {
                i,
                end_a,
                p_a,
                j,
                end_b,
                p_b,
                ..
            } => {
                if !apply_pair_weld(
                    &mut open_chains,
                    i,
                    end_a,
                    p_a,
                    j,
                    end_b,
                    p_b,
                    &mut closed_chains,
                    &mut welds_performed,
                    &mut closed_count,
                ) {
                    break;
                }
            }
            Candidate::SelfClose {
                i, p_start, p_end, ..
            } => {
                let weld_pt = p_start.lerp(p_end, 0.5);
                let Some(closed_path) =
                    close_open_path_welding_ends(&open_chains[i].shape.path, weld_pt)
                else {
                    break;
                };
                let mut chain = open_chains.remove(i);
                chain.shape.path = closed_path;
                if chain.shape.fill.is_none() {
                    chain.shape.fill = fill_on_close.clone();
                }
                chain.touched = true;
                welds_performed += 1;
                closed_count += 1;
                closed_chains.push(chain);
            }
        }
    }

    if welds_performed == 0 && fallback_weld_closest_pair && open_chains.len() >= 2
        && let Some(Candidate::Pair {
            i,
            end_a,
            p_a,
            j,
            end_b,
            p_b,
            ..
        }) = find_best_candidate(&open_chains, f64::INFINITY, false)
    {
        apply_pair_weld(
            &mut open_chains,
            i,
            end_a,
            p_a,
            j,
            end_b,
            p_b,
            &mut closed_chains,
            &mut welds_performed,
            &mut closed_count,
        );
    }

    if welds_performed == 0 {
        return None;
    }

    let mut out_groups = Vec::new();
    let mut merged_group_ids = Vec::new();
    let mut used_ids = std::collections::HashSet::new();

    for (g_idx, untouched_shapes) in untouched_per_group.into_iter().enumerate() {
        if !untouched_shapes.is_empty() {
            let gid = groups[g_idx].id;
            used_ids.insert(gid);
            out_groups.push(VectorGroup {
                id: gid,
                shapes: untouched_shapes,
                transform: groups[g_idx].transform,
                is_drawing_object: false,
            });
        }
    }

    for chain in closed_chains.into_iter().chain(open_chains.into_iter()) {
        let candidate_id = groups[chain.source_group_idx].id;
        let gid = if used_ids.insert(candidate_id) {
            candidate_id
        } else {
            let new_id = ElementId::new();
            used_ids.insert(new_id);
            new_id
        };
        if chain.touched {
            merged_group_ids.push(gid);
        }
        out_groups.push(VectorGroup {
            id: gid,
            shapes: vec![chain.shape],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        });
    }

    Some(JoinPathsReport {
        groups: out_groups,
        merged_group_ids,
        welds_performed,
        closed_count,
    })
}
