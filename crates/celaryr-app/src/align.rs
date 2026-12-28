//! Undoable align, distribute, and horizontal/vertical flip helpers for selected elements.

use celaryr_model::command::ReplaceKeyframeElementsCommand;
use celaryr_model::elements::DisplayElement;
use celaryr_model::ids::ElementId;
use celaryr_model::{CommandHistory, Project};
use kurbo::Rect;

use crate::tools::element_world_bbox;

/// Alignment edge or center mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignMode {
    Left,
    CenterH,
    Right,
    Top,
    CenterV,
    Bottom,
}

/// Even-spacing distribution axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistributeMode {
    Horizontal,
    Vertical,
}

/// Reflection axis for horizontal or vertical element flipping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlipAxis {
    Horizontal,
    Vertical,
}

fn union_world_bbox(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
    project: &Project,
) -> Option<Rect> {
    let mut acc: Option<Rect> = None;
    for el in elements {
        if !selected_ids.contains(&el.id()) {
            continue;
        }
        let bb = element_world_bbox(el, project);
        acc = Some(match acc {
            Some(prev) => prev.union(bb),
            None => bb,
        });
    }
    acc
}

/// Aligns `selected_ids` to either the Stage rectangle (`to_stage || selected_ids.len() == 1`)
/// or the combined bounding box of the selection, committing a single undoable command.
#[allow(clippy::too_many_arguments)]
pub fn apply_align_selection(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
    mode: AlignMode,
    to_stage: bool,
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
    let Some(orig_elements) = layer
        .keyframe_at(frame)
        .and_then(|(_, kf)| kf.content.as_vector())
        .map(|els| els.to_vec())
    else {
        return false;
    };

    let ref_rect = if to_stage || selected_ids.len() == 1 {
        Rect::new(
            0.0,
            0.0,
            f64::from(project.settings.width),
            f64::from(project.settings.height),
        )
    } else if let Some(bb) = union_world_bbox(&orig_elements, selected_ids, project) {
        bb
    } else {
        return false;
    };

    let mut updated = orig_elements.clone();
    let mut changed = false;
    for el in &mut updated {
        if !selected_ids.contains(&el.id()) {
            continue;
        }
        let bb = element_world_bbox(el, project);
        let Some(tr) = el.transform_mut() else {
            continue;
        };
        let (dx, dy) = match mode {
            AlignMode::Left => (ref_rect.x0 - bb.x0, 0.0),
            AlignMode::CenterH => (ref_rect.center().x - bb.center().x, 0.0),
            AlignMode::Right => (ref_rect.x1 - bb.x1, 0.0),
            AlignMode::Top => (0.0, ref_rect.y0 - bb.y0),
            AlignMode::CenterV => (0.0, ref_rect.center().y - bb.center().y),
            AlignMode::Bottom => (0.0, ref_rect.y1 - bb.y1),
        };
        if dx.abs() > 1e-6 || dy.abs() > 1e-6 {
            tr.x += dx;
            tr.y += dy;
            changed = true;
        }
    }

    if !changed {
        return false;
    }
    let cmd = ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
    history.execute(Box::new(cmd), project).is_ok()
}

/// Distributes 3+ selected elements evenly by bounding-box center along `mode`.
pub fn apply_distribute_selection(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
    mode: DistributeMode,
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

    let mut items: Vec<(usize, f64)> = orig_elements
        .iter()
        .enumerate()
        .filter(|(_, el)| selected_ids.contains(&el.id()) && el.transform().is_some())
        .map(|(idx, el)| {
            let c = element_world_bbox(el, project).center();
            let pos = match mode {
                DistributeMode::Horizontal => c.x,
                DistributeMode::Vertical => c.y,
            };
            (idx, pos)
        })
        .collect();

    if items.len() < 3 {
        return false;
    }
    items.sort_by(|a, b| a.1.total_cmp(&b.1));

    let first = items.first().unwrap().1;
    let last = items.last().unwrap().1;
    let step = (last - first) / (items.len() - 1) as f64;

    let mut updated = orig_elements;
    let mut changed = false;
    for (rank, (idx, cur_pos)) in items.iter().enumerate() {
        let target = first + step * rank as f64;
        let delta = target - *cur_pos;
        if delta.abs() <= 1e-6 {
            continue;
        }
        if let Some(tr) = updated[*idx].transform_mut() {
            match mode {
                DistributeMode::Horizontal => tr.x += delta,
                DistributeMode::Vertical => tr.y += delta,
            }
            changed = true;
        }
    }

    if !changed {
        return false;
    }
    let cmd = ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
    history.execute(Box::new(cmd), project).is_ok()
}

/// Mirrors `selected_ids` horizontally or vertically around their combined world bbox center.
pub fn apply_flip_selection(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
    axis: FlipAxis,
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
    let Some(orig_elements) = layer
        .keyframe_at(frame)
        .and_then(|(_, kf)| kf.content.as_vector())
        .map(|els| els.to_vec())
    else {
        return false;
    };

    let Some(union_bb) = union_world_bbox(&orig_elements, selected_ids, project) else {
        return false;
    };
    let pivot = union_bb.center();

    let mut updated = orig_elements;
    let mut changed = false;
    for el in &mut updated {
        if !selected_ids.contains(&el.id()) {
            continue;
        }
        let old_bb = element_world_bbox(el, project);
        let old_center = old_bb.center();
        let Some(tr) = el.transform_mut() else {
            continue;
        };
        match axis {
            FlipAxis::Horizontal => {
                tr.scale_x = -tr.scale_x;
                tr.rotation = -tr.rotation;
                tr.skew_x = -tr.skew_x;
                tr.skew_y = -tr.skew_y;
            }
            FlipAxis::Vertical => {
                tr.scale_y = -tr.scale_y;
                tr.rotation = -tr.rotation;
                tr.skew_x = -tr.skew_x;
                tr.skew_y = -tr.skew_y;
            }
        }
        let new_center = element_world_bbox(el, project).center();
        let (target_cx, target_cy) = match axis {
            FlipAxis::Horizontal => (2.0 * pivot.x - old_center.x, old_center.y),
            FlipAxis::Vertical => (old_center.x, 2.0 * pivot.y - old_center.y),
        };
        if let Some(tr) = el.transform_mut() {
            tr.x += target_cx - new_center.x;
            tr.y += target_cy - new_center.y;
        }
        changed = true;
    }

    if !changed {
        return false;
    }
    let cmd = ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
    history.execute(Box::new(cmd), project).is_ok()
}
