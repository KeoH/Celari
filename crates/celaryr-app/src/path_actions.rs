//! Undoable 2D boolean combine, stroke-to-fill expansion, offset fill, and path
//! Smooth / Straighten / Optimize actions dispatched through `CommandHistory`.

use std::collections::HashSet;

use celaryr_model::command::ReplaceKeyframeElementsCommand;
use celaryr_model::elements::{
    DisplayElement, FillRule, FillStyle, SerializableBezPath, StrokeJoin, Transform2D, VectorGroup,
    VectorShape,
};
use celaryr_model::ids::ElementId;
use celaryr_model::{CommandHistory, Project};
use celaryr_vector::{
    BooleanOp, boolean_op, boolean_op_shapes, offset_closed_path, optimize_path, smooth_path,
    straighten_path, stroke_to_fill_outline,
};
use kurbo::{Affine, BezPath, Point, Rect, Shape};

/// Combines 2+ selected `VectorObject`s using `op` (Union, Difference/Punch, Intersection, Xor).
///
/// Follows Adobe Animate Z-order semantics: the bottom-most selected object acts as the
/// `subject` (providing the output fill style), and higher selected objects act as `clip`s.
pub fn apply_boolean_combine(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &mut Vec<ElementId>,
    op: BooleanOp,
) -> bool {
    let Some(scene) = project.scenes.get(scene_idx) else {
        return false;
    };
    let Some(layer) = scene.timeline.layers.get(layer_idx) else {
        return false;
    };
    if layer.locked {
        return false;
    }
    let scene_id = scene.id;
    let layer_id = layer.id;
    let Some(orig_elements) = layer
        .keyframe_at(frame)
        .and_then(|(_, kf)| kf.content.as_vector())
        .map(|els| els.to_vec())
    else {
        return false;
    };

    let mut selected_indices = Vec::new();
    let mut selected_paths: Vec<(BezPath, FillRule, Option<FillStyle>, Option<celaryr_model::StrokeStyle>)> =
        Vec::new();
    for (idx, el) in orig_elements.iter().enumerate() {
        if !selected_ids.contains(&el.id()) {
            continue;
        }
        let DisplayElement::VectorObject(group) = el else {
            continue;
        };
        let affine = group.transform.to_affine();
        let mut combined_path = BezPath::new();
        let mut fill_rule = FillRule::NonZero;
        let mut first_fill = None;
        let mut first_stroke = None;
        for shape in &group.shapes {
            let mut wp = shape.path.to_kurbo();
            wp.apply_affine(affine);
            if combined_path.elements().is_empty() {
                fill_rule = shape.fill_rule;
            }
            if first_fill.is_none() {
                first_fill = shape.fill.clone();
            }
            if first_stroke.is_none() {
                first_stroke = shape.stroke.clone();
            }
            combined_path.extend(wp.elements().iter().copied());
        }
        if !combined_path.elements().is_empty() {
            selected_indices.push(idx);
            selected_paths.push((combined_path, fill_rule, first_fill, first_stroke));
        }
    }

    if selected_paths.len() < 2 {
        return false;
    }

    let insert_pos = *selected_indices.last().unwrap();
    let (mut acc, base_rule, base_fill, base_stroke) = selected_paths[0].clone();
    let output_fill = base_fill.or_else(|| {
        selected_paths.iter().find_map(|(_, _, f, _)| f.clone())
    });

    let last_idx = selected_paths.len() - 1;
    let mut result_shapes: Vec<BezPath> = Vec::new();
    for (i, (clip_path, _, _, _)) in selected_paths.iter().enumerate().skip(1) {
        if i == last_idx {
            let Ok(shapes) =
                boolean_op_shapes(&acc, clip_path, op, base_rule, 0.25, 0.45)
            else {
                return false;
            };
            result_shapes = shapes;
        } else {
            let Ok(next) = boolean_op(&acc, clip_path, op, base_rule, 0.25, 0.45) else {
                return false;
            };
            acc = next;
        }
    }

    let selected_set: HashSet<ElementId> = selected_indices
        .iter()
        .map(|&idx| orig_elements[idx].id())
        .collect();

    let mut new_elements = Vec::with_capacity(orig_elements.len());
    let mut new_ids = Vec::new();
    let mut inserted = false;

    for (idx, el) in orig_elements.iter().enumerate() {
        if !selected_set.contains(&el.id()) {
            new_elements.push(el.clone());
        }
        if !inserted && idx == insert_pos {
            inserted = true;
            for mut piece in result_shapes.drain(..) {
                let bb = piece.bounding_box();
                let center = if bb.area() > 0.0 || bb.width() > 0.0 || bb.height() > 0.0 {
                    bb.center()
                } else {
                    Point::ZERO
                };
                piece.apply_affine(Affine::translate((-center.x, -center.y)));
                let gid = ElementId::new();
                new_ids.push(gid);
                new_elements.push(DisplayElement::VectorObject(VectorGroup {
                    id: gid,
                    shapes: vec![VectorShape {
                        id: ElementId::new(),
                        path: SerializableBezPath::from(&piece),
                        fill: output_fill.clone(),
                        stroke: base_stroke.clone(),
                        fill_rule: FillRule::EvenOdd,
                    }],
                    transform: Transform2D {
                        x: center.x,
                        y: center.y,
                        ..Transform2D::IDENTITY
                    },
                    is_drawing_object: false,
                }));
            }
        }
    }

    let cmd = ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, new_elements);
    if history.execute(Box::new(cmd), project).is_ok() {
        *selected_ids = new_ids;
        true
    } else {
        false
    }
}

/// Applies Laplacian smoothing + cubic Bézier refitting to selected `VectorObject`s.
pub fn apply_smooth_selection(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
    strength: f64,
) -> bool {
    mutate_selected_shapes(project, history, scene_idx, layer_idx, frame, selected_ids, |shape| {
        let orig = shape.path.to_kurbo();
        let next = smooth_path(&orig, strength);
        if next != orig {
            shape.path = SerializableBezPath::from(&next);
            true
        } else {
            false
        }
    })
}

/// Straightens selected `VectorObject` paths into crisp polygons/lines.
pub fn apply_straighten_selection(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
) -> bool {
    mutate_selected_shapes(project, history, scene_idx, layer_idx, frame, selected_ids, |shape| {
        let orig = shape.path.to_kurbo();
        let next = straighten_path(&orig, 15.0, 4.0);
        if next != orig {
            shape.path = SerializableBezPath::from(&next);
            true
        } else {
            false
        }
    })
}

/// Optimizes selected `VectorObject` paths by reducing redundant Bézier segments.
/// Returns `Some((segments_before, segments_after))` if any reduction occurred.
pub fn apply_optimize_selection(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
    tolerance: f64,
) -> Option<(usize, usize)> {
    let mut total_before = 0usize;
    let mut total_after = 0usize;
    let changed =
        mutate_selected_shapes(project, history, scene_idx, layer_idx, frame, selected_ids, |shape| {
            let orig = shape.path.to_kurbo();
            let rep = optimize_path(&orig, tolerance);
            total_before += rep.segments_before;
            total_after += rep.segments_after;
            if rep.segments_after < rep.segments_before {
                shape.path = SerializableBezPath::from(&rep.path);
                true
            } else {
                false
            }
        });
    changed.then_some((total_before, total_after))
}

/// Converts stroked shapes in selected `VectorObject`s into closed filled contours
/// (Adobe Animate "Convert Lines to Fills").
pub fn apply_convert_lines_to_fills(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
) -> bool {
    if selected_ids.is_empty() {
        return false;
    }
    let Some(scene) = project.scenes.get(scene_idx) else {
        return false;
    };
    let Some(layer) = scene.timeline.layers.get(layer_idx) else {
        return false;
    };
    if layer.locked {
        return false;
    }
    let scene_id = scene.id;
    let layer_id = layer.id;
    let Some(mut updated) = layer
        .keyframe_at(frame)
        .and_then(|(_, kf)| kf.content.as_vector())
        .map(|els| els.to_vec())
    else {
        return false;
    };

    let mut changed = false;
    for el in &mut updated {
        if !selected_ids.contains(&el.id()) {
            continue;
        }
        let DisplayElement::VectorObject(group) = el else {
            continue;
        };
        let mut next_shapes = Vec::with_capacity(group.shapes.len());
        for mut shape in group.shapes.drain(..) {
            if let Some(st) = shape.stroke.take()
                && let Ok(outline) = stroke_to_fill_outline(&shape.path.to_kurbo(), &st, 0.25, 0.4)
                && !outline.elements().is_empty()
            {
                changed = true;
                let fill_shape = VectorShape {
                    id: if shape.fill.is_some() {
                        ElementId::new()
                    } else {
                        shape.id
                    },
                    path: SerializableBezPath::from(&outline),
                    fill: Some(FillStyle::Solid(st.color)),
                    stroke: None,
                    fill_rule: FillRule::EvenOdd,
                };
                if shape.fill.is_some() {
                    next_shapes.push(shape);
                }
                next_shapes.push(fill_shape);
            } else {
                next_shapes.push(shape);
            }
        }
        group.shapes = next_shapes;
    }

    if !changed {
        return false;
    }
    let cmd = ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
    history.execute(Box::new(cmd), project).is_ok()
}

/// Expands (`delta > 0`) or insets (`delta < 0`) closed shapes in selected `VectorObject`s.
pub fn apply_offset_fill_selection(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
    delta: f64,
) -> bool {
    mutate_selected_shapes(project, history, scene_idx, layer_idx, frame, selected_ids, |shape| {
        if shape.fill.is_none() {
            return false;
        }
        let join = shape
            .stroke
            .as_ref()
            .map(|s| s.join)
            .unwrap_or(StrokeJoin::Round);
        let orig = shape.path.to_kurbo();
        if let Ok(offset) = offset_closed_path(&orig, delta, join, 0.25, 0.4)
            && !offset.elements().is_empty()
            && offset != orig
        {
            shape.path = SerializableBezPath::from(&offset);
            shape.fill_rule = FillRule::EvenOdd;
            true
        } else {
            false
        }
    })
}

fn mutate_selected_shapes(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
    mut f: impl FnMut(&mut VectorShape) -> bool,
) -> bool {
    if selected_ids.is_empty() {
        return false;
    }
    let Some(scene) = project.scenes.get(scene_idx) else {
        return false;
    };
    let Some(layer) = scene.timeline.layers.get(layer_idx) else {
        return false;
    };
    if layer.locked {
        return false;
    }
    let scene_id = scene.id;
    let layer_id = layer.id;
    let Some(mut updated) = layer
        .keyframe_at(frame)
        .and_then(|(_, kf)| kf.content.as_vector())
        .map(|els| els.to_vec())
    else {
        return false;
    };

    let mut changed = false;
    for el in &mut updated {
        if !selected_ids.contains(&el.id()) {
            continue;
        }
        if let DisplayElement::VectorObject(group) = el {
            for shape in &mut group.shapes {
                changed |= f(shape);
            }
        }
    }

    if !changed {
        return false;
    }
    let _ = Rect::ZERO;
    let cmd = ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
    history.execute(Box::new(cmd), project).is_ok()
}
