//! Alpha 1 interactive vector & transform toolset dispatching mutations through `CommandHistory`.

use std::collections::HashSet;

use celaryr_model::{
    AddElementCommand, ColorRef, ColorRgba8, CommandHistory, DisplayElement, ElementId, FillRule,
    FillStyle, GradientExtend, GradientStop, LayerId, PathElement, Project,
    ReplaceKeyframeElementsCommand, SceneId, SerializableBezPath, StrokeCap, StrokeJoin,
    StrokeStyle, StrokeWidthPoint, SymbolId, SymbolPlayback, TextAlignment, TextElement,
    Transform2D, UpdateElementTransformCommand, UpdateShapeStyleCommand, VectorGroup, VectorShape,
};
use celaryr_vector::{
    BooleanOp, BrushConfig, BrushSample, BrushStabilizer, BrushTipShape, CurveDragOptions,
    DcelPlanarFloodFill, EdgeHit, EndpointEnd, EraserMode, EraserStroke, GapCloseSize,
    MarqueeMode, NodeCornerMode, OvalArcOptions, PaintBucketAction, PlanarFloodFill,
    PolystarOptions, SpatialIndex, StabilizerConfig, StrokeStabilizer, apply_envelope_quad,
    boolean_op, can_close_open_subpath, close_open_path_welding_ends, convert_anchor_mode,
    deform_path_segment, delete_anchor_nodes, erase_stroke_from_groups_with_selection,
    expand_brush_stroke, expand_brush_stroke_clean, insert_node_at_segment, line_path,
    merge_shape_into_keyframe_elements, move_handle_with_symmetry, open_subpath_endpoints,
    oval_arc_path, polystar_path, rect_path, resolve_paint_bucket, rounded_rect_path,
    text_local_bbox, transform_serializable_path, weld_open_paths,
};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, RoundedRectRadii, Shape, Vec2};

use crate::shortcuts::ToolKind;
use crate::snap::{SmartGuideLine, SnapSettings, snap_point, snap_rect_delta};
use crate::tablet::{TabletInputState, TabletSettings};

/// Paint mode for the Brush tool (`B`), matching Adobe Animate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrushPaintMode {
    #[default]
    Normal,
    Behind,
    Fills,
    Selection,
    Inside,
}

/// Selection mode for the `Lasso` tool (`L`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LassoMode {
    #[default]
    Freehand,
    Polygon,
}

/// Drawing mode for the `Line` tool (`N`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineMode {
    #[default]
    Single,
    Polyline,
}

/// Fill mode for newly drawn shapes and Paint Bucket fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FillKind {
    #[default]
    Solid,
    LinearGradient,
    RadialGradient,
}

/// Sub-mode for the Free Transform (`Q`) tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FreeTransformMode {
    #[default]
    Standard,
    Envelope,
}

/// Shared configurable tool parameters edited in the Inspector and applied when drawing.
#[derive(Debug, Clone)]
pub struct ToolSettings {
    pub stroke_color: ColorRef,
    pub fill_color: ColorRef,
    pub fill_kind: FillKind,
    pub gradient_stops: Vec<GradientStop>,
    pub gradient_extend: GradientExtend,
    pub lock_fill: bool,
    pub use_stroke: bool,
    pub use_fill: bool,
    /// When `false` (default, matching Adobe Animate), shapes merge via planar DCEL.
    /// When `true` (toggled with `J`), shapes are created as isolated Object Drawings.
    pub object_drawing: bool,
    pub stroke_width: f64,
    pub stroke_cap: StrokeCap,
    pub stroke_join: StrokeJoin,
    pub stroke_dash_pattern: Vec<f64>,
    pub stroke_width_profile: Vec<StrokeWidthPoint>,
    pub line_mode: LineMode,
    pub lasso_mode: LassoMode,
    pub free_transform_mode: FreeTransformMode,
    pub eyedropper_auto_switch_bucket: bool,
    pub pencil_config: StabilizerConfig,
    pub brush_config: BrushConfig,
    pub brush_paint_mode: BrushPaintMode,
    pub tablet_settings: TabletSettings,
    pub rect_corner_radius: f64,
    pub rect_corner_radii: [f64; 4],
    pub rect_lock_corners: bool,
    pub oval_start_angle_deg: f64,
    pub oval_end_angle_deg: f64,
    pub oval_inner_radius: f64,
    pub polystar: PolystarOptions,
    pub text_font_family: String,
    pub text_font_size: f64,
    pub text_alignment: TextAlignment,
    pub eraser_mode: EraserMode,
    pub eraser_radius: f64,
    pub gap_close: GapCloseSize,
    pub auto_close_pencil: bool,
    pub pencil_close_distance: f64,
}

impl Default for ToolSettings {
    fn default() -> Self {
        Self {
            stroke_color: ColorRef::Literal(ColorRgba8::new(0x18, 0x1B, 0x22, 255)),
            fill_color: ColorRef::Literal(ColorRgba8::new(0xE5, 0x90, 0x4D, 255)),
            fill_kind: FillKind::Solid,
            gradient_stops: vec![
                GradientStop {
                    offset: 0.0,
                    color: ColorRef::Literal(ColorRgba8::new(0xE5, 0x90, 0x4D, 255)),
                },
                GradientStop {
                    offset: 1.0,
                    color: ColorRef::Literal(ColorRgba8::new(0x3A, 0x5B, 0xA0, 255)),
                },
            ],
            gradient_extend: GradientExtend::Pad,
            lock_fill: false,
            use_stroke: true,
            use_fill: true,
            object_drawing: false,
            stroke_width: 4.0,
            stroke_cap: StrokeCap::Round,
            stroke_join: StrokeJoin::Round,
            stroke_dash_pattern: Vec::new(),
            stroke_width_profile: Vec::new(),
            line_mode: LineMode::Single,
            lasso_mode: LassoMode::Freehand,
            free_transform_mode: FreeTransformMode::Standard,
            eyedropper_auto_switch_bucket: false,
            pencil_config: StabilizerConfig::default(),
            brush_config: BrushConfig::default(),
            brush_paint_mode: BrushPaintMode::Normal,
            tablet_settings: TabletSettings::default(),
            rect_corner_radius: 0.0,
            rect_corner_radii: [0.0; 4],
            rect_lock_corners: true,
            oval_start_angle_deg: 0.0,
            oval_end_angle_deg: 360.0,
            oval_inner_radius: 0.0,
            polystar: PolystarOptions::default(),
            text_font_family: "Sans".to_string(),
            text_font_size: 48.0,
            text_alignment: TextAlignment::Left,
            eraser_mode: EraserMode::Normal,
            eraser_radius: 14.0,
            gap_close: GapCloseSize::Small,
            auto_close_pencil: true,
            pencil_close_distance: 18.0,
        }
    }
}

impl ToolSettings {
    pub fn build_stroke(&self) -> Option<StrokeStyle> {
        if !self.use_stroke || self.stroke_width <= 0.0 {
            return None;
        }
        Some(StrokeStyle {
            color: self.stroke_color,
            width: self.stroke_width,
            cap: self.stroke_cap,
            join: self.stroke_join,
            miter_limit: 4.0,
            segment_colors: Default::default(),
            width_profile: self.stroke_width_profile.clone(),
            dash_pattern: self.stroke_dash_pattern.clone(),
            dash_offset: 0.0,
        })
    }

    pub fn build_fill(&self) -> Option<FillStyle> {
        self.build_fill_for_bounds(
            Rect::new(0.0, 0.0, 100.0, 100.0),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        )
    }

    /// Builds a fill style sized to `bounds` (or `stage_bounds` when `lock_fill` is enabled).
    pub fn build_fill_for_bounds(&self, bounds: Rect, stage_bounds: Rect) -> Option<FillStyle> {
        if !self.use_fill {
            return None;
        }
        let target = if self.lock_fill { stage_bounds } else { bounds };
        let stops = if self.gradient_stops.len() >= 2 {
            let mut s = self.gradient_stops.clone();
            s.sort_by(|a, b| a.offset.partial_cmp(&b.offset).unwrap_or(std::cmp::Ordering::Equal));
            s
        } else {
            vec![
                GradientStop {
                    offset: 0.0,
                    color: self.fill_color,
                },
                GradientStop {
                    offset: 1.0,
                    color: ColorRef::Literal(ColorRgba8::new(0x3A, 0x5B, 0xA0, 255)),
                },
            ]
        };
        match self.fill_kind {
            FillKind::Solid => Some(FillStyle::Solid(self.fill_color)),
            FillKind::LinearGradient => {
                let mid_y = (target.y0 + target.y1) * 0.5;
                let (x0, x1) = if target.width() > 1.0 {
                    (target.x0, target.x1)
                } else {
                    (target.x0 - 50.0, target.x0 + 50.0)
                };
                Some(FillStyle::LinearGradient {
                    start: [x0, mid_y],
                    end: [x1, mid_y],
                    stops,
                    extend: self.gradient_extend,
                })
            }
            FillKind::RadialGradient => {
                let cx = (target.x0 + target.x1) * 0.5;
                let cy = (target.y0 + target.y1) * 0.5;
                let radius = (target.width().max(target.height()) * 0.5).max(16.0);
                Some(FillStyle::RadialGradient {
                    center: [cx, cy],
                    radius,
                    focal_point: None,
                    stops,
                    extend: self.gradient_extend,
                })
            }
        }
    }
}

/// Which control point of a `PathElement` is being inspected or dragged by Subselection (`A`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodePointKind {
    Anchor,
    Control1,
    Control2,
}

/// Identifies a single Bezier anchor or handle inside a `VectorShape`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubselectionNodeRef {
    pub group_id: ElementId,
    pub shape_id: ElementId,
    pub element_index: usize,
    pub kind: NodePointKind,
}

/// Identifies a single stroke segment inside a `VectorShape` (`kurbo::BezPath::segments()` index).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedSegmentRef {
    pub group_id: ElementId,
    pub shape_id: ElementId,
    pub segment_index: usize,
}

/// Visual subselection node data projected in Stage coordinates.
#[derive(Debug, Clone, Copy)]
pub struct SubselectionNodeOverlay {
    pub node_ref: SubselectionNodeRef,
    pub world_pos: Point,
    pub anchor_world_pos: Option<Point>,
}

/// Handle kinds on the Free Transform (`Q`) bounding box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformHandle {
    TopLeft,
    TopCenter,
    TopRight,
    MidLeft,
    MidRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
    SkewTop,
    SkewBottom,
    SkewLeft,
    SkewRight,
    Rotate,
    Pivot,
    Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimitiveKind {
    Line,
    Oval,
    Rectangle,
    Polystar,
}

/// Snap candidate when dragging an open path endpoint in Subselection (`A`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeldSnapTarget {
    pub group_id: ElementId,
    pub shape_id: ElementId,
    pub end: EndpointEnd,
    pub world_pos: Point,
}

/// Draggable handle kind on the Gradient Transform (`F`) overlay gizmo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradientHandleKind {
    Start,
    End,
    Center,
    Radius,
    Focal,
}

/// Overlay geometry for the Gradient Transform (`F`) tool.
#[derive(Debug, Clone)]
pub struct GradientGizmoOverlay {
    pub is_radial: bool,
    pub start_world: Point,
    pub end_world: Point,
    pub radius_world: Option<Point>,
    pub focal_world: Option<Point>,
}

/// Overlay geometry for a single variable-width handle on the Width Tool (`U`).
#[derive(Debug, Clone, Copy)]
pub struct WidthHandleOverlay {
    pub t: f64,
    pub spine_world: Point,
    pub left_world: Point,
    pub right_world: Point,
    pub group_id: ElementId,
    pub shape_id: ElementId,
}

/// Contextual cursor hint computed by `ToolController::hover_cursor_hint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StageCursorHint {
    #[default]
    Default,
    Move,
    Grab,
    Grabbing,
    Crosshair,
    ResizeNwSe,
    ResizeNeSw,
    ResizeHorizontal,
    ResizeVertical,
    Rotate,
    Skew,
    BendCurve,
    MoveVertex,
    AddPoint,
    TextBeam,
}

/// Overlay geometry passed from `ToolController` to `StageViewport` for crisp 2D drawing.
#[derive(Debug, Clone, Default)]
pub struct ToolOverlayData {
    pub hovered_edge: Option<EdgeHit>,
    pub hovered_vertex: Option<Point>,
    pub live_smart_guides: Vec<SmartGuideLine>,
    pub marquee_rect: Option<Rect>,
    pub live_stroke_points: Vec<Point>,
    pub live_pencil_close_snap: Option<Point>,
    pub live_preview_path: Option<BezPath>,
    pub live_preview_filled: bool,
    pub live_eraser_points: Vec<Point>,
    pub live_eraser_radius: f64,
    pub selection_bounds: Vec<Rect>,
    pub merge_selected_fills: Vec<BezPath>,
    pub merge_selected_strokes: Vec<BezPath>,
    pub free_transform: Option<FreeTransformOverlay>,
    pub subselection_nodes: Vec<SubselectionNodeOverlay>,
    pub selected_nodes: Vec<SubselectionNodeRef>,
    pub subselection_line_midpoints: Vec<Point>,
    pub selected_segment_path: Option<BezPath>,
    pub transparent_segment_paths: Vec<BezPath>,
    pub live_weld_snap: Option<Point>,
    pub live_polyline_points: Vec<Point>,
    pub live_polyline_close_snap: Option<Point>,
    pub live_lasso_points: Vec<Point>,
    pub live_pen_nodes: Vec<(Point, Option<Point>, Option<Point>)>,
    pub live_pen_close_snap: Option<Point>,
    pub pen_hover_cue: Option<(Point, bool)>,
    pub gradient_gizmo: Option<GradientGizmoOverlay>,
    pub width_handles: Vec<WidthHandleOverlay>,
}

#[derive(Debug, Clone)]
pub struct FreeTransformOverlay {
    pub corners_world: [Point; 4],
    pub edge_mids_world: [Point; 4],
    pub pivot_world: Point,
    pub rotate_handle_world: Point,
    pub envelope_mode: bool,
}

#[derive(Debug, Clone)]
enum ActiveDrag {
    MoveElements {
        start_world: Point,
        initial: Vec<(ElementId, Transform2D)>,
        initial_bbox: Option<Rect>,
        other_bboxes: Vec<Rect>,
        current_delta: Vec2,
    },
    BendCurve {
        group_id: ElementId,
        shape_id: ElementId,
        segment_index: usize,
        t: f64,
        start_world: Point,
        original_local_path: BezPath,
        inv_linear: Affine,
        promote_line_to_cubic: bool,
        select_on_click: Option<ElementId>,
    },
    Marquee {
        start_world: Point,
        current_world: Point,
    },
    NodeMarquee {
        start_world: Point,
        current_world: Point,
    },
    Lasso {
        points: Vec<Point>,
    },
    PenHandle {
        node_idx: usize,
        anchor: Point,
    },
    SubselectNode {
        target: SubselectionNodeRef,
        initial_elements: Vec<PathElement>,
        inv_affine: Affine,
        dragged_end: Option<EndpointEnd>,
        snap_tolerance_world: f64,
        weld_target: Option<WeldSnapTarget>,
        select_on_click: Option<ElementId>,
    },
    FreeTransform {
        element_id: ElementId,
        handle: TransformHandle,
        initial: Transform2D,
        local_bbox: Rect,
        start_world: Point,
    },
    FreeTransformMulti {
        initials: Vec<(ElementId, Transform2D)>,
        union_bbox: Rect,
        pivot_world: Point,
        handle: TransformHandle,
        start_world: Point,
    },
    EnvelopeWarp {
        group_id: ElementId,
        initial_shapes: Vec<VectorShape>,
        local_bbox: Rect,
        initial_corners_local: [Point; 4],
        corner_idx: usize,
        inv_affine: Affine,
    },
    Pencil {
        stabilizer: StrokeStabilizer,
        start_world: Point,
        last_raw: Point,
        sample_count: usize,
    },
    Brush {
        stabilizer: BrushStabilizer,
        effective_config: BrushConfig,
        last_pos: Point,
        last_time: f64,
        inside_target: Option<(usize, BezPath, FillRule)>,
    },
    Primitive {
        kind: PrimitiveKind,
        start_world: Point,
        current_world: Point,
        shift: bool,
    },
    GradientTransform {
        group_id: ElementId,
        shape_id: ElementId,
        handle: GradientHandleKind,
        initial_fill: FillStyle,
        inv_affine: Affine,
    },
    WidthEdit {
        group_id: ElementId,
        shape_id: ElementId,
        t: f64,
        spine_local: Point,
        normal_local: Vec2,
        base_width: f64,
        initial_stroke: StrokeStyle,
        /// `0` = both sides symmetric, `1` = left only, `-1` = right only (Alt).
        side: i8,
        inv_affine: Affine,
    },
    Eraser {
        points: Vec<Point>,
    },
}

#[derive(Debug, Clone)]
struct ActivePolyline {
    points: Vec<Point>,
    cursor_world: Point,
    shift_constrained: bool,
    snap_to_close: bool,
    last_click_time: f64,
    last_click_pos: Point,
}

#[derive(Debug, Clone, Copy)]
struct PenNode {
    anchor: Point,
    handle_in: Option<Point>,
    handle_out: Option<Point>,
}

#[derive(Debug, Clone)]
struct ActivePenPath {
    nodes: Vec<PenNode>,
    cursor_world: Point,
    snap_to_close: bool,
}

/// Stateful controller managing active tool, selection, hover hit-testing, and drag gestures.
#[derive(Debug)]
pub struct ToolController {
    pub active_tool: ToolKind,
    pub settings: ToolSettings,
    pub snap: SnapSettings,
    pub tablet: TabletInputState,
    pub viewport_zoom: f64,
    pub alt_held: bool,
    pub selected_ids: Vec<ElementId>,
    pub selected_nodes: Vec<SubselectionNodeRef>,
    pub selected_segment: Option<SelectedSegmentRef>,
    pub hovered_edge: Option<EdgeHit>,
    pub hovered_vertex: Option<Point>,
    pub pen_hover_cue: Option<(Point, bool)>,
    pub live_smart_guides: Vec<SmartGuideLine>,
    drag: Option<ActiveDrag>,
    active_polyline: Option<ActivePolyline>,
    active_pen: Option<ActivePenPath>,
    active_poly_lasso: Option<Vec<Point>>,
    last_node_click: Option<(f64, SubselectionNodeRef)>,
    last_poly_lasso_click: Option<(f64, Point)>,
}

impl Default for ToolController {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolController {
    pub fn new() -> Self {
        Self {
            active_tool: ToolKind::Selection,
            settings: ToolSettings::default(),
            snap: SnapSettings::default(),
            tablet: TabletInputState::new(),
            viewport_zoom: 1.0,
            alt_held: false,
            selected_ids: Vec::new(),
            selected_nodes: Vec::new(),
            selected_segment: None,
            hovered_edge: None,
            hovered_vertex: None,
            pen_hover_cue: None,
            live_smart_guides: Vec::new(),
            drag: None,
            active_polyline: None,
            active_pen: None,
            active_poly_lasso: None,
            last_node_click: None,
            last_poly_lasso_click: None,
        }
    }

    pub fn has_active_pen(&self) -> bool {
        self.active_pen.is_some()
    }

    pub fn active_pen_node_count(&self) -> usize {
        self.active_pen.as_ref().map_or(0, |p| p.nodes.len())
    }

    pub fn cancel_pen(&mut self) {
        self.active_pen = None;
    }

    pub fn pop_pen_node(&mut self) -> bool {
        if let Some(ref mut pen) = self.active_pen {
            pen.nodes.pop();
            if pen.nodes.is_empty() {
                self.active_pen = None;
            }
            true
        } else {
            false
        }
    }

    pub fn update_pen_cursor(&mut self, world_pt: Point, tolerance_world: f64) {
        if let Some(ref mut pen) = self.active_pen {
            if pen.nodes.len() >= 2
                && world_pt.distance(pen.nodes[0].anchor) <= tolerance_world * 1.6
            {
                pen.cursor_world = pen.nodes[0].anchor;
                pen.snap_to_close = true;
            } else {
                pen.cursor_world = world_pt;
                pen.snap_to_close = false;
            }
        }
    }

    pub fn finish_pen(
        &mut self,
        close: bool,
        project: &mut Project,
        history: &mut CommandHistory,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> Result<bool, String> {
        let Some(pen) = self.active_pen.take() else {
            return Ok(false);
        };
        if pen.nodes.len() < 2 {
            return Ok(false);
        }
        let Some((scene_id, layer_id, locked)) = layer_ids(project, scene_idx, layer_idx) else {
            return Ok(false);
        };
        if locked {
            return Ok(false);
        }
        let closed = close && pen.nodes.len() >= 2;
        let path = build_pen_bezpath(&pen.nodes, closed);
        let stroke = self
            .settings
            .build_stroke()
            .unwrap_or_else(|| StrokeStyle::new(self.settings.stroke_color, 3.0));
        let fill = if closed {
            let stage_bounds = Rect::new(
                0.0,
                0.0,
                f64::from(project.settings.width),
                f64::from(project.settings.height),
            );
            self.settings
                .build_fill_for_bounds(path.bounding_box(), stage_bounds)
        } else {
            None
        };
        let _ = (scene_id, layer_id, locked);
        self.commit_drawn_shape(
            project,
            history,
            scene_idx,
            layer_idx,
            frame,
            path,
            fill,
            Some(stroke),
            FillRule::NonZero,
        )
    }

    /// Commits a newly drawn shape using either **Merge Drawing** (default) or
    /// **Object Drawing** (`self.settings.object_drawing == true`, toggled with `J`).
    #[allow(clippy::too_many_arguments)]
    pub fn commit_drawn_shape(
        &mut self,
        project: &mut Project,
        history: &mut CommandHistory,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
        path: BezPath,
        fill: Option<FillStyle>,
        stroke: Option<StrokeStyle>,
        fill_rule: FillRule,
    ) -> Result<bool, String> {
        let Some((scene_id, layer_id, locked)) = layer_ids(project, scene_idx, layer_idx) else {
            return Ok(false);
        };
        if locked || (fill.is_none() && stroke.is_none()) || path.elements().is_empty() {
            return Ok(false);
        }

        if self.settings.object_drawing {
            let group = VectorGroup {
                id: ElementId::new(),
                shapes: vec![VectorShape {
                    id: ElementId::new(),
                    path: SerializableBezPath::from(&path),
                    fill,
                    stroke,
                    fill_rule,
                }],
                transform: Transform2D::IDENTITY,
                is_drawing_object: true,
            };
            let group_id = group.id;
            let cmd = AddElementCommand::new(
                scene_id,
                layer_id,
                frame,
                DisplayElement::VectorObject(group),
            );
            history
                .execute(Box::new(cmd), project)
                .map_err(|e| e.to_string())?;
            self.select_only(group_id);
            return Ok(true);
        }

        let existing = active_elements(project, scene_idx, layer_idx, frame)
            .map(|els| els.to_vec())
            .unwrap_or_default();
        let (updated, created_ids, merged) =
            merge_shape_into_keyframe_elements(&existing, &path, fill.clone(), stroke.clone());
        if merged {
            let cmd = ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
            history
                .execute(Box::new(cmd), project)
                .map_err(|e| e.to_string())?;
            self.selected_ids = created_ids;
        } else {
            let gid = created_ids.first().copied().unwrap_or_else(ElementId::new);
            let group = VectorGroup {
                id: gid,
                shapes: vec![VectorShape {
                    id: ElementId::new(),
                    path: SerializableBezPath::from(&path),
                    fill,
                    stroke,
                    fill_rule,
                }],
                transform: Transform2D::IDENTITY,
                is_drawing_object: false,
            };
            let cmd = AddElementCommand::new(
                scene_id,
                layer_id,
                frame,
                DisplayElement::VectorObject(group),
            );
            history
                .execute(Box::new(cmd), project)
                .map_err(|e| e.to_string())?;
            self.select_only(gid);
        }
        Ok(true)
    }

    pub fn has_active_poly_lasso(&self) -> bool {
        self.active_poly_lasso.is_some()
    }

    pub fn cancel_poly_lasso(&mut self) {
        self.active_poly_lasso = None;
        self.last_poly_lasso_click = None;
    }

    pub fn finish_poly_lasso(
        &mut self,
        shift: bool,
        project: &Project,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) {
        let Some(pts) = self.active_poly_lasso.take() else {
            return;
        };
        self.last_poly_lasso_click = None;
        if pts.len() >= 3 {
            select_elements_in_lasso(&mut self.selected_ids, &pts, shift, project, scene_idx, layer_idx, frame);
        }
    }

    /// Deletes all currently selected anchor nodes in `Subselection (A)` as a single undo step.
    pub fn delete_selected_nodes(
        &mut self,
        project: &mut Project,
        history: &mut CommandHistory,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> bool {
        if self.selected_nodes.is_empty() {
            return false;
        }
        let Some((scene_id, layer_id, locked)) = layer_ids(project, scene_idx, layer_idx) else {
            return false;
        };
        if locked {
            return false;
        }
        let Some(mut updated) =
            active_elements(project, scene_idx, layer_idx, frame).map(|els| els.to_vec())
        else {
            return false;
        };

        let mut changed = false;
        for el in &mut updated {
            let DisplayElement::VectorObject(g) = el else {
                continue;
            };
            let mut next_shapes = Vec::with_capacity(g.shapes.len());
            for mut s in g.shapes.drain(..) {
                let indices: Vec<usize> = self
                    .selected_nodes
                    .iter()
                    .filter(|n| {
                        n.group_id == g.id
                            && n.shape_id == s.id
                            && n.kind == NodePointKind::Anchor
                    })
                    .map(|n| n.element_index)
                    .collect();
                if indices.is_empty() {
                    next_shapes.push(s);
                } else {
                    changed = true;
                    if let Some(new_path) = delete_anchor_nodes(&s.path, &indices) {
                        s.path = new_path;
                        next_shapes.push(s);
                    }
                }
            }
            g.shapes = next_shapes;
        }
        updated.retain(|el| !matches!(el, DisplayElement::VectorObject(g) if g.shapes.is_empty()));

        if !changed {
            return false;
        }
        self.selected_nodes.clear();
        let cmd = ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
        history.execute(Box::new(cmd), project).is_ok()
    }

    /// Converts all currently selected anchor nodes to `mode` (`Corner`/`Smooth`/`Symmetric`).
    pub fn convert_selected_nodes(
        &mut self,
        mode: NodeCornerMode,
        project: &mut Project,
        history: &mut CommandHistory,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> bool {
        if self.selected_nodes.is_empty() {
            return false;
        }
        let Some((scene_id, layer_id, locked)) = layer_ids(project, scene_idx, layer_idx) else {
            return false;
        };
        if locked {
            return false;
        }
        let Some(mut updated) =
            active_elements(project, scene_idx, layer_idx, frame).map(|els| els.to_vec())
        else {
            return false;
        };
        let mut changed = false;
        for nr in &self.selected_nodes {
            if nr.kind != NodePointKind::Anchor {
                continue;
            }
            if let Some(shape) = find_shape_mut(&mut updated, nr.group_id, nr.shape_id)
                && let Some(next_path) = convert_anchor_mode(&shape.path, nr.element_index, mode)
                && next_path != shape.path
            {
                shape.path = next_path;
                changed = true;
            }
        }
        if !changed {
            return false;
        }
        let cmd = ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
        history.execute(Box::new(cmd), project).is_ok()
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn has_active_polyline(&self) -> bool {
        self.active_polyline.is_some()
    }

    pub fn active_polyline_vertex_count(&self) -> usize {
        self.active_polyline.as_ref().map_or(0, |p| p.points.len())
    }

    pub fn cancel_polyline(&mut self) {
        self.active_polyline = None;
    }

    pub fn pop_polyline_vertex(&mut self) -> bool {
        if let Some(ref mut poly) = self.active_polyline {
            poly.points.pop();
            if poly.points.is_empty() {
                self.active_polyline = None;
            }
            true
        } else {
            false
        }
    }

    pub fn update_polyline_cursor(
        &mut self,
        world_pt: Point,
        shift: bool,
        tolerance_world: f64,
    ) {
        if let Some(ref mut poly) = self.active_polyline {
            let close_dist = tolerance_world * 1.6;
            if poly.points.len() >= 3 && world_pt.distance(poly.points[0]) <= close_dist {
                poly.cursor_world = poly.points[0];
                poly.snap_to_close = true;
                poly.shift_constrained = false;
            } else {
                let last = *poly.points.last().expect("non-empty polyline");
                poly.cursor_world = constrain_line_endpoint(last, world_pt, shift);
                poly.snap_to_close = false;
                poly.shift_constrained = shift;
            }
        }
    }

    pub fn finish_polyline(
        &mut self,
        close: bool,
        project: &mut Project,
        history: &mut CommandHistory,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> Result<bool, String> {
        let Some(poly) = self.active_polyline.take() else {
            return Ok(false);
        };
        if poly.points.len() < 2 {
            return Ok(false);
        }
        let Some((scene_id, layer_id, locked)) = layer_ids(project, scene_idx, layer_idx) else {
            return Ok(false);
        };
        if locked {
            return Ok(false);
        }

        let mut path = BezPath::new();
        path.move_to(poly.points[0]);
        for &pt in &poly.points[1..] {
            path.line_to(pt);
        }
        let closed = close && poly.points.len() >= 3;
        if closed {
            path.close_path();
        }

        let stroke = self
            .settings
            .build_stroke()
            .unwrap_or_else(|| StrokeStyle::new(self.settings.stroke_color, 3.0));
        let fill = if closed {
            let stage_bounds = Rect::new(
                0.0,
                0.0,
                f64::from(project.settings.width),
                f64::from(project.settings.height),
            );
            self.settings
                .build_fill_for_bounds(path.bounding_box(), stage_bounds)
        } else {
            None
        };
        let _ = (scene_id, layer_id, locked);
        self.commit_drawn_shape(
            project,
            history,
            scene_idx,
            layer_idx,
            frame,
            path,
            fill,
            Some(stroke),
            FillRule::NonZero,
        )
    }

    pub fn clear_selection(&mut self) {
        self.selected_ids.clear();
        self.selected_nodes.clear();
        self.selected_segment = None;
    }

    pub fn select_only(&mut self, id: ElementId) {
        if self.selected_segment.is_some_and(|s| s.group_id != id) {
            self.selected_segment = None;
        }
        self.selected_nodes.retain(|n| n.group_id == id);
        self.selected_ids.clear();
        self.selected_ids.push(id);
    }

    pub fn select_all(&mut self, project: &Project, scene_idx: usize, layer_idx: usize, frame: u32) {
        self.selected_ids.clear();
        self.selected_segment = None;
        if let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) {
            self.selected_ids.extend(elements.iter().map(|e| e.id()));
        }
    }

    /// Hit-tests the topmost element at `world_pt` without starting a drag (used for right-click context menu).
    pub fn hit_test_at(
        &self,
        world_pt: Point,
        tolerance_world: f64,
        project: &Project,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> Option<ElementId> {
        let elements = active_elements(project, scene_idx, layer_idx, frame)?;
        let groups = collect_groups(elements);
        let index = SpatialIndex::build(&groups);
        hit_test_any_element(elements, &index, project, world_pt, tolerance_world)
    }

    /// Hit-tests the nearest vector edge segment at `world_pt` within stroke-aware tolerance.
    pub fn hit_test_edge_at(
        &self,
        world_pt: Point,
        tolerance_world: f64,
        project: &Project,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> Option<SelectedSegmentRef> {
        let elements = active_elements(project, scene_idx, layer_idx, frame)?;
        let groups = collect_groups(elements);
        if groups.is_empty() {
            return None;
        }
        let index = SpatialIndex::build(&groups);
        let edge = nearest_edge_with_stroke_tolerance(&index, &groups, world_pt, tolerance_world)?;
        Some(SelectedSegmentRef {
            group_id: edge.group_id,
            shape_id: edge.shape_id,
            segment_index: edge.segment_index,
        })
    }

    /// Cancels any active drag and restores temporary mutations on `project`.
    pub fn cancel_drag(
        &mut self,
        project: &mut Project,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) {
        self.live_smart_guides.clear();
        let Some(drag) = self.drag.take() else {
            return;
        };
        restore_drag_initial(drag, project, scene_idx, layer_idx, frame);
    }

    /// Updates hover feedback (Animate-style edge/vertex hover in `Selection` and curve hover in `Subselection`).
    pub fn on_hover(
        &mut self,
        world_pt: Point,
        tolerance_world: f64,
        project: &Project,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) {
        if self.drag.is_some() {
            return;
        }
        if self.active_polyline.is_some() {
            self.update_polyline_cursor(world_pt, false, tolerance_world);
            return;
        }
        if self.active_pen.is_some() {
            self.update_pen_cursor(world_pt, tolerance_world);
            self.pen_hover_cue = None;
            return;
        }
        self.hovered_edge = None;
        self.hovered_vertex = None;
        self.pen_hover_cue = None;

        let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) else {
            return;
        };

        if self.active_tool == ToolKind::Pen {
            let nodes = collect_subselection_nodes(elements, &[]);
            if let Some(node) = nodes.iter().find(|n| {
                n.node_ref.kind == NodePointKind::Anchor
                    && n.world_pos.distance(world_pt) <= tolerance_world * 1.15
            }) {
                self.pen_hover_cue = Some((node.world_pos, false));
                return;
            }
            let groups = collect_groups(elements);
            if !groups.is_empty() {
                let index = SpatialIndex::build(&groups);
                if let Some(edge) =
                    nearest_edge_with_stroke_tolerance(&index, &groups, world_pt, tolerance_world)
                {
                    self.pen_hover_cue = Some((edge.point, true));
                }
            }
            return;
        }

        if self.active_tool == ToolKind::Selection {
            // If cursor is on an already-selected element, prioritize moving over bending.
            if !self.selected_ids.is_empty()
                && hit_test_selected_elements(elements, &self.selected_ids, project, world_pt, tolerance_world)
                    .is_some()
            {
                return;
            }
            let bendable_ids: Vec<ElementId> = elements
                .iter()
                .filter(|el| is_bendable_in_selection(el, &self.selected_ids))
                .map(|el| el.id())
                .collect();
            if bendable_ids.is_empty() {
                return;
            }
            let bendable_nodes = collect_subselection_nodes(elements, &bendable_ids);
            if let Some(node) = bendable_nodes.iter().find(|n| {
                n.node_ref.kind == NodePointKind::Anchor
                    && n.world_pos.distance(world_pt) <= tolerance_world * 1.15
            }) {
                self.hovered_vertex = Some(node.world_pos);
                return;
            }
            let bendable_groups: Vec<VectorGroup> = elements
                .iter()
                .filter(|el| is_bendable_in_selection(el, &self.selected_ids))
                .filter_map(|el| match el {
                    DisplayElement::VectorObject(g) => Some(g.clone()),
                    _ => None,
                })
                .collect();
            let index = SpatialIndex::build(&bendable_groups);
            if let Some(edge) = nearest_edge_with_stroke_tolerance(
                &index,
                &bendable_groups,
                world_pt,
                tolerance_world,
            ) {
                self.hovered_edge = Some(edge);
            }
            return;
        }

        if self.active_tool != ToolKind::Subselection {
            return;
        }
        let nodes = collect_subselection_nodes(elements, &self.selected_ids);
        if nodes
            .iter()
            .any(|n| n.world_pos.distance(world_pt) <= tolerance_world * 1.25)
        {
            return;
        }
        let groups = collect_groups(elements);
        if groups.is_empty() {
            return;
        }
        let index = SpatialIndex::build(&groups);
        if let Some(edge) =
            nearest_edge_with_stroke_tolerance(&index, &groups, world_pt, tolerance_world)
        {
            self.hovered_edge = Some(edge);
        }
    }

    /// Handles pointer press in Stage world coordinates.
    /// Returns `true` if the project was immediately mutated (e.g. Paint Bucket click).
    #[allow(clippy::too_many_arguments)]
    pub fn on_pointer_down(
        &mut self,
        world_pt: Point,
        shift: bool,
        tolerance_world: f64,
        project: &mut Project,
        history: &mut CommandHistory,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
        now_secs: f64,
    ) -> bool {
        self.drag = None;
        let Some((scene_id, layer_id, locked)) = layer_ids(project, scene_idx, layer_idx) else {
            return false;
        };
        if locked {
            return false;
        }

        match self.active_tool {
            ToolKind::Selection => {
                let elements = active_elements(project, scene_idx, layer_idx, frame)
                    .unwrap_or(&[])
                    .to_vec();
                let groups = collect_groups(&elements);
                let index = SpatialIndex::build(&groups);

                // Priority 1 (without Shift): dragging an already-selected element moves the selection.
                if !shift
                    && !self.selected_ids.is_empty()
                    && hit_test_selected_elements(
                        &elements,
                        &self.selected_ids,
                        project,
                        world_pt,
                        tolerance_world,
                    )
                    .is_some()
                {
                    let initial: Vec<(ElementId, Transform2D)> = elements
                        .iter()
                        .filter(|el| self.selected_ids.contains(&el.id()))
                        .filter_map(|el| el.transform().copied().map(|t| (el.id(), t)))
                        .collect();
                    if !initial.is_empty() {
                        let (initial_bbox, other_bboxes) =
                            selection_and_other_bboxes(&elements, &self.selected_ids, project);
                        self.drag = Some(ActiveDrag::MoveElements {
                            start_world: world_pt,
                            initial,
                            initial_bbox,
                            other_bboxes,
                            current_delta: Vec2::ZERO,
                        });
                        return false;
                    }
                }

                // Priority 2 & 3 (Animate-style, without Shift): dragging an unselected single-shape
                // vertex or edge directly moves the vertex / bends the curve without selecting first.
                // A plain click (no drag) selects the object on pointer_up.
                if !shift {
                    let bendable_ids: Vec<ElementId> = elements
                        .iter()
                        .filter(|el| is_bendable_in_selection(el, &self.selected_ids))
                        .map(|el| el.id())
                        .collect();
                    if !bendable_ids.is_empty() {
                        let bendable_nodes = collect_subselection_nodes(&elements, &bendable_ids);
                        if let Some(node) = bendable_nodes.iter().find(|n| {
                            n.node_ref.kind == NodePointKind::Anchor
                                && n.world_pos.distance(world_pt) <= tolerance_world * 1.15
                        }) && let Some(group) = find_group(&elements, node.node_ref.group_id)
                            && let Some(shape) =
                                group.shapes.iter().find(|s| s.id == node.node_ref.shape_id)
                        {
                            let inv_affine = group.transform.to_affine().inverse();
                            let dragged_end =
                                if open_subpath_endpoints(&shape.path, Affine::IDENTITY).is_some() {
                                    if node.node_ref.element_index == 0 {
                                        Some(EndpointEnd::Start)
                                    } else if node.node_ref.element_index + 1
                                        == shape.path.elements.len()
                                    {
                                        Some(EndpointEnd::End)
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                };
                            self.drag = Some(ActiveDrag::SubselectNode {
                                target: node.node_ref,
                                initial_elements: shape.path.elements.clone(),
                                inv_affine,
                                dragged_end,
                                snap_tolerance_world: tolerance_world * 1.5,
                                weld_target: None,
                                select_on_click: Some(group.id),
                            });
                            return false;
                        }

                        let bendable_groups: Vec<VectorGroup> = elements
                            .iter()
                            .filter(|el| is_bendable_in_selection(el, &self.selected_ids))
                            .filter_map(|el| match el {
                                DisplayElement::VectorObject(g) => Some(g.clone()),
                                _ => None,
                            })
                            .collect();
                        let b_index = SpatialIndex::build(&bendable_groups);
                        if let Some(edge) = nearest_edge_with_stroke_tolerance(
                            &b_index,
                            &bendable_groups,
                            world_pt,
                            tolerance_world,
                        ) && let Some(group) =
                            bendable_groups.iter().find(|g| g.id == edge.group_id)
                            && let Some(shape) = group.shapes.iter().find(|s| s.id == edge.shape_id)
                        {
                            let inv = group.transform.to_affine().inverse();
                            let inv_linear = linear_only(inv);
                            self.drag = Some(ActiveDrag::BendCurve {
                                group_id: edge.group_id,
                                shape_id: edge.shape_id,
                                segment_index: edge.segment_index,
                                t: edge.t,
                                start_world: world_pt,
                                original_local_path: shape.path.to_kurbo(),
                                inv_linear,
                                promote_line_to_cubic: true,
                                select_on_click: Some(group.id),
                            });
                            return false;
                        }
                    }
                }

                // Priority 4: hit-test filled/stroked body, grouped multi-shape, symbol, or bitmap.
                let hit_id =
                    hit_test_any_element(&elements, &index, project, world_pt, tolerance_world);
                if let Some(id) = hit_id {
                    if shift {
                        if let Some(pos) = self.selected_ids.iter().position(|x| *x == id) {
                            self.selected_ids.remove(pos);
                        } else {
                            self.selected_ids.push(id);
                        }
                    } else if !self.selected_ids.contains(&id) {
                        self.select_only(id);
                    }

                    let initial: Vec<(ElementId, Transform2D)> = elements
                        .iter()
                        .filter(|el| self.selected_ids.contains(&el.id()))
                        .filter_map(|el| el.transform().copied().map(|t| (el.id(), t)))
                        .collect();
                    if !initial.is_empty() {
                        let (initial_bbox, other_bboxes) =
                            selection_and_other_bboxes(&elements, &self.selected_ids, project);
                        self.drag = Some(ActiveDrag::MoveElements {
                            start_world: world_pt,
                            initial,
                            initial_bbox,
                            other_bboxes,
                            current_delta: Vec2::ZERO,
                        });
                    }
                } else {
                    if !shift {
                        self.clear_selection();
                    }
                    self.drag = Some(ActiveDrag::Marquee {
                        start_world: world_pt,
                        current_world: world_pt,
                    });
                }
            }
            ToolKind::Subselection => {
                let elements = active_elements(project, scene_idx, layer_idx, frame)
                    .unwrap_or(&[])
                    .to_vec();
                let nodes = collect_subselection_nodes(&elements, &self.selected_ids);
                if let Some(node) = nodes
                    .iter()
                    .find(|n| n.world_pos.distance(world_pt) <= tolerance_world * 1.25)
                    && let Some(group) = find_group(&elements, node.node_ref.group_id)
                    && let Some(shape) = group.shapes.iter().find(|s| s.id == node.node_ref.shape_id)
                {
                    if node.node_ref.kind == NodePointKind::Anchor {
                        // Double-click toggles Corner <-> Smooth.
                        if let Some((prev_t, prev_ref)) = self.last_node_click
                            && (now_secs - prev_t) <= 0.35
                            && prev_ref == node.node_ref
                        {
                            self.last_node_click = None;
                            let has_handles = shape
                                .path
                                .elements
                                .get(node.node_ref.element_index)
                                .is_some_and(|el| {
                                    matches!(el, PathElement::CurveTo(..) | PathElement::QuadTo(..))
                                });
                            let mode = if has_handles {
                                NodeCornerMode::Corner
                            } else {
                                NodeCornerMode::Smooth
                            };
                            let mut updated = elements;
                            if let Some(sh) =
                                find_shape_mut(&mut updated, node.node_ref.group_id, node.node_ref.shape_id)
                                && let Some(next_path) =
                                    convert_anchor_mode(&sh.path, node.node_ref.element_index, mode)
                            {
                                sh.path = next_path;
                                let cmd = ReplaceKeyframeElementsCommand::new(
                                    scene_id, layer_id, frame, updated,
                                );
                                return history.execute(Box::new(cmd), project).is_ok();
                            }
                            return false;
                        }
                        self.last_node_click = Some((now_secs, node.node_ref));
                        if shift {
                            if let Some(pos) =
                                self.selected_nodes.iter().position(|n| *n == node.node_ref)
                            {
                                self.selected_nodes.remove(pos);
                            } else {
                                self.selected_nodes.push(node.node_ref);
                            }
                        } else if !self.selected_nodes.contains(&node.node_ref) {
                            self.selected_nodes.clear();
                            self.selected_nodes.push(node.node_ref);
                        }
                    }

                    let inv_affine = group.transform.to_affine().inverse();
                    let dragged_end = if node.node_ref.kind == NodePointKind::Anchor
                        && open_subpath_endpoints(&shape.path, Affine::IDENTITY).is_some()
                    {
                        if node.node_ref.element_index == 0 {
                            Some(EndpointEnd::Start)
                        } else if node.node_ref.element_index + 1 == shape.path.elements.len() {
                            Some(EndpointEnd::End)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    self.drag = Some(ActiveDrag::SubselectNode {
                        target: node.node_ref,
                        initial_elements: shape.path.elements.clone(),
                        inv_affine,
                        dragged_end,
                        snap_tolerance_world: tolerance_world * 1.5,
                        weld_target: None,
                        select_on_click: None,
                    });
                    return false;
                }

                let groups = collect_groups(&elements);
                let index = SpatialIndex::build(&groups);
                // Priority 2: pull any line/curve segment directly to bend it into a cubic Bezier.
                if !shift
                    && let Some(edge) = nearest_edge_with_stroke_tolerance(
                        &index,
                        &groups,
                        world_pt,
                        tolerance_world,
                    )
                    && let Some(group) = groups.iter().find(|g| g.id == edge.group_id)
                    && let Some(shape) = group.shapes.iter().find(|s| s.id == edge.shape_id)
                {
                    let inv = group.transform.to_affine().inverse();
                    let inv_linear = linear_only(inv);
                    self.select_only(group.id);
                    self.selected_segment = Some(SelectedSegmentRef {
                        group_id: edge.group_id,
                        shape_id: edge.shape_id,
                        segment_index: edge.segment_index,
                    });
                    self.drag = Some(ActiveDrag::BendCurve {
                        group_id: edge.group_id,
                        shape_id: edge.shape_id,
                        segment_index: edge.segment_index,
                        t: edge.t,
                        start_world: world_pt,
                        original_local_path: shape.path.to_kurbo(),
                        inv_linear,
                        promote_line_to_cubic: true,
                        select_on_click: None,
                    });
                    return false;
                }
                // Priority 3: fallback body selection.
                if let Some(id) =
                    hit_test_any_element(&elements, &index, project, world_pt, tolerance_world)
                {
                    if shift {
                        if let Some(pos) = self.selected_ids.iter().position(|x| *x == id) {
                            self.selected_ids.remove(pos);
                            if self.selected_segment.is_some_and(|s| s.group_id == id) {
                                self.selected_segment = None;
                            }
                        } else {
                            self.selected_ids.push(id);
                            self.selected_segment = None;
                        }
                    } else {
                        self.select_only(id);
                        self.selected_segment = None;
                    }
                } else {
                    if !shift {
                        self.clear_selection();
                    }
                    self.drag = Some(ActiveDrag::NodeMarquee {
                        start_world: world_pt,
                        current_world: world_pt,
                    });
                }
            }
            ToolKind::Lasso => {
                match self.settings.lasso_mode {
                    LassoMode::Freehand => {
                        self.drag = Some(ActiveDrag::Lasso {
                            points: vec![world_pt],
                        });
                    }
                    LassoMode::Polygon => {
                        if let Some(mut pts) = self.active_poly_lasso.take() {
                            let is_close = pts.len() >= 3
                                && world_pt.distance(pts[0]) <= tolerance_world * 1.6;
                            let is_dbl = self.last_poly_lasso_click.is_some_and(|(t, p)| {
                                (now_secs - t) <= 0.35 && world_pt.distance(p) <= tolerance_world * 1.5
                            });
                            if (is_close || is_dbl) && pts.len() >= 3 {
                                self.active_poly_lasso = Some(pts);
                                self.finish_poly_lasso(shift, project, scene_idx, layer_idx, frame);
                                return false;
                            }
                            pts.push(world_pt);
                            self.last_poly_lasso_click = Some((now_secs, world_pt));
                            self.active_poly_lasso = Some(pts);
                        } else {
                            self.last_poly_lasso_click = Some((now_secs, world_pt));
                            self.active_poly_lasso = Some(vec![world_pt]);
                        }
                    }
                }
            }
            ToolKind::Pen => {
                if let Some(mut pen) = self.active_pen.take() {
                    if pen.nodes.len() >= 2
                        && world_pt.distance(pen.nodes[0].anchor) <= tolerance_world * 1.6
                    {
                        self.active_pen = Some(pen);
                        return self
                            .finish_pen(true, project, history, scene_idx, layer_idx, frame)
                            .unwrap_or(false);
                    }
                    let stage_size = (
                        f64::from(project.settings.width),
                        f64::from(project.settings.height),
                    );
                    let pt = if self.snap.any_snap_enabled() {
                        snap_point(world_pt, &self.snap, stage_size, &[], tolerance_world).point
                    } else {
                        world_pt
                    };
                    let idx = pen.nodes.len();
                    pen.nodes.push(PenNode {
                        anchor: pt,
                        handle_in: None,
                        handle_out: None,
                    });
                    pen.cursor_world = pt;
                    pen.snap_to_close = false;
                    self.active_pen = Some(pen);
                    self.drag = Some(ActiveDrag::PenHandle {
                        node_idx: idx,
                        anchor: pt,
                    });
                    return false;
                }

                // No active Pen path yet: click anchor to delete (-), click segment to insert (+), or start new path.
                let elements = active_elements(project, scene_idx, layer_idx, frame)
                    .unwrap_or(&[])
                    .to_vec();
                let nodes = collect_subselection_nodes(&elements, &[]);
                if let Some(node) = nodes.iter().find(|n| {
                    n.node_ref.kind == NodePointKind::Anchor
                        && n.world_pos.distance(world_pt) <= tolerance_world * 1.15
                }) {
                    let mut updated = elements;
                    if let Some(shape) =
                        find_shape_mut(&mut updated, node.node_ref.group_id, node.node_ref.shape_id)
                        && let Some(new_path) =
                            delete_anchor_nodes(&shape.path, &[node.node_ref.element_index])
                    {
                        shape.path = new_path;
                        let cmd = ReplaceKeyframeElementsCommand::new(
                            scene_id, layer_id, frame, updated,
                        );
                        return history.execute(Box::new(cmd), project).is_ok();
                    }
                    return false;
                }

                let groups = collect_groups(&elements);
                if !groups.is_empty() {
                    let index = SpatialIndex::build(&groups);
                    if let Some(edge) = nearest_edge_with_stroke_tolerance(
                        &index,
                        &groups,
                        world_pt,
                        tolerance_world,
                    ) {
                        let t_clamped = edge.t.clamp(0.05, 0.95);
                        let mut updated = elements;
                        if let Some(shape) =
                            find_shape_mut(&mut updated, edge.group_id, edge.shape_id)
                            && let Ok(new_path) =
                                insert_node_at_segment(&shape.path, edge.segment_index, t_clamped)
                        {
                            shape.path = new_path;
                            self.select_only(edge.group_id);
                            let cmd = ReplaceKeyframeElementsCommand::new(
                                scene_id, layer_id, frame, updated,
                            );
                            return history.execute(Box::new(cmd), project).is_ok();
                        }
                    }
                }

                let stage_size = (
                    f64::from(project.settings.width),
                    f64::from(project.settings.height),
                );
                let pt = if self.snap.any_snap_enabled() {
                    snap_point(world_pt, &self.snap, stage_size, &[], tolerance_world).point
                } else {
                    world_pt
                };
                self.active_pen = Some(ActivePenPath {
                    nodes: vec![PenNode {
                        anchor: pt,
                        handle_in: None,
                        handle_out: None,
                    }],
                    cursor_world: pt,
                    snap_to_close: false,
                });
                self.drag = Some(ActiveDrag::PenHandle {
                    node_idx: 0,
                    anchor: pt,
                });
            }
            ToolKind::Eyedropper => {
                let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) else {
                    return false;
                };
                let groups = collect_groups(elements);
                if groups.is_empty() {
                    return false;
                }
                let index = SpatialIndex::build(&groups);
                if let Some(hit) = index.hit_test_point(world_pt, tolerance_world).first()
                    && let Some(group) = groups.iter().find(|g| g.id == hit.group_id)
                    && let Some(shape) = group.shapes.iter().find(|s| s.id == hit.shape_id)
                {
                    let mut sampled_fill = false;
                    if let Some(FillStyle::Solid(c)) = shape.fill {
                        self.settings.fill_color = c;
                        self.settings.use_fill = true;
                        sampled_fill = true;
                    }
                    if let Some(ref st) = shape.stroke {
                        self.settings.stroke_color = st.color;
                        self.settings.stroke_width = st.width;
                        self.settings.stroke_cap = st.cap;
                        self.settings.stroke_join = st.join;
                        self.settings.use_stroke = true;
                    }
                    if sampled_fill && self.settings.eyedropper_auto_switch_bucket {
                        self.active_tool = ToolKind::PaintBucket;
                    }
                }
                return false;
            }
            ToolKind::InkBottle => {
                let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) else {
                    return false;
                };
                let groups = collect_groups(elements);
                if groups.is_empty() {
                    return false;
                }
                let index = SpatialIndex::build(&groups);
                if let Some(hit) = index.hit_test_point(world_pt, tolerance_world).first()
                    && let Some(group) = groups.iter().find(|g| g.id == hit.group_id)
                {
                    let new_stroke = Some(self.settings.build_stroke().unwrap_or_else(|| {
                        StrokeStyle::new(
                            self.settings.stroke_color,
                            self.settings.stroke_width.max(1.0),
                        )
                    }));
                    let mut changed = false;
                    for shape in &group.shapes {
                        let cmd = UpdateShapeStyleCommand::new(
                            scene_id,
                            layer_id,
                            frame,
                            group.id,
                            shape.id,
                            shape.fill.clone(),
                            new_stroke.clone(),
                        );
                        if history.execute(Box::new(cmd), project).is_ok() {
                            changed = true;
                        }
                    }
                    if changed {
                        self.select_only(group.id);
                        return true;
                    }
                }
                return false;
            }
            ToolKind::FreeTransform => {
                let elements = active_elements(project, scene_idx, layer_idx, frame)
                    .unwrap_or(&[])
                    .to_vec();
                if self.selected_ids.len() > 1 {
                    let initials: Vec<(ElementId, Transform2D)> = elements
                        .iter()
                        .filter(|e| self.selected_ids.contains(&e.id()))
                        .filter_map(|e| e.transform().copied().map(|t| (e.id(), t)))
                        .collect();
                    if let Some(union_bbox) =
                        selection_world_bbox(project, scene_idx, layer_idx, frame, &self.selected_ids)
                        && !initials.is_empty()
                    {
                        if let Some(handle) = hit_test_transform_handles(
                            Transform2D::IDENTITY,
                            union_bbox,
                            world_pt,
                            tolerance_world,
                        ) {
                            self.drag = Some(ActiveDrag::FreeTransformMulti {
                                initials,
                                union_bbox,
                                pivot_world: union_bbox.center(),
                                handle,
                                start_world: world_pt,
                            });
                            return false;
                        }
                    }
                } else if let Some(primary_id) = self.selected_ids.first().copied()
                    && let Some(el) = elements.iter().find(|e| e.id() == primary_id)
                    && let Some(transform) = el.transform().copied()
                {
                    let local_bbox = element_local_bbox(el, project);
                    if let Some(handle) =
                        hit_test_transform_handles(transform, local_bbox, world_pt, tolerance_world)
                    {
                        let corner_idx = match handle {
                            TransformHandle::TopLeft => Some(0),
                            TransformHandle::TopRight => Some(1),
                            TransformHandle::BottomRight => Some(2),
                            TransformHandle::BottomLeft => Some(3),
                            _ => None,
                        };
                        if self.settings.free_transform_mode == FreeTransformMode::Envelope
                            && let Some(ci) = corner_idx
                            && let DisplayElement::VectorObject(group) = el
                        {
                            let corners_local = [
                                Point::new(local_bbox.x0, local_bbox.y0),
                                Point::new(local_bbox.x1, local_bbox.y0),
                                Point::new(local_bbox.x1, local_bbox.y1),
                                Point::new(local_bbox.x0, local_bbox.y1),
                            ];
                            self.drag = Some(ActiveDrag::EnvelopeWarp {
                                group_id: group.id,
                                initial_shapes: group.shapes.clone(),
                                local_bbox,
                                initial_corners_local: corners_local,
                                corner_idx: ci,
                                inv_affine: transform.to_affine().inverse(),
                            });
                            return false;
                        }
                        self.drag = Some(ActiveDrag::FreeTransform {
                            element_id: primary_id,
                            handle,
                            initial: transform,
                            local_bbox,
                            start_world: world_pt,
                        });
                        return false;
                    }
                }

                let groups = collect_groups(&elements);
                let index = SpatialIndex::build(&groups);
                if let Some(id) =
                    hit_test_any_element(&elements, &index, project, world_pt, tolerance_world)
                {
                    self.select_only(id);
                    if let Some(el) = elements.iter().find(|e| e.id() == id)
                        && let Some(transform) = el.transform().copied()
                    {
                        let local_bbox = element_local_bbox(el, project);
                        self.drag = Some(ActiveDrag::FreeTransform {
                            element_id: id,
                            handle: TransformHandle::Body,
                            initial: transform,
                            local_bbox,
                            start_world: world_pt,
                        });
                    }
                } else {
                    self.clear_selection();
                }
            }
            ToolKind::Pencil => {
                if self.tablet.is_eraser_tip_active() {
                    self.drag = Some(ActiveDrag::Eraser {
                        points: vec![world_pt],
                    });
                    return false;
                }
                let mut stabilizer = StrokeStabilizer::new(self.settings.pencil_config);
                stabilizer.push(world_pt.x, world_pt.y);
                self.drag = Some(ActiveDrag::Pencil {
                    stabilizer,
                    start_world: world_pt,
                    last_raw: world_pt,
                    sample_count: 1,
                });
            }
            ToolKind::Brush => {
                if self.tablet.is_eraser_tip_active() {
                    self.drag = Some(ActiveDrag::Eraser {
                        points: vec![world_pt],
                    });
                    return false;
                }
                let mut effective_config = self.settings.brush_config;
                if effective_config.lock_size_to_zoom {
                    let inv_z = 1.0 / self.viewport_zoom.max(0.1);
                    effective_config.min_width *= inv_z;
                    effective_config.max_width *= inv_z;
                    effective_config.lazy_radius *= inv_z;
                }
                if self.settings.tablet_settings.use_tilt
                    && let BrushTipShape::Calligraphic { roundness, .. } =
                        effective_config.tip_shape
                {
                    let (tx, ty) = self.tablet.current_tilt();
                    if tx.abs() > 1e-3 || ty.abs() > 1e-3 {
                        effective_config.tip_shape = BrushTipShape::Calligraphic {
                            angle_rad: ty.atan2(tx),
                            roundness,
                        };
                    }
                }
                let pressure = self
                    .tablet
                    .resolve_pressure(&self.settings.tablet_settings, 0.0);
                let mut stabilizer = BrushStabilizer::new(&effective_config);
                stabilizer.push(BrushSample::new(world_pt.x, world_pt.y, pressure));

                let inside_target = if self.settings.brush_paint_mode == BrushPaintMode::Inside {
                    active_elements(project, scene_idx, layer_idx, frame)
                        .and_then(|els| find_topmost_filled_element(els, world_pt))
                } else {
                    None
                };

                self.drag = Some(ActiveDrag::Brush {
                    stabilizer,
                    effective_config,
                    last_pos: world_pt,
                    last_time: now_secs,
                    inside_target,
                });
            }
            ToolKind::Line => {
                let stage_size = (
                    f64::from(project.settings.width),
                    f64::from(project.settings.height),
                );
                let snapped_pt = if self.snap.any_snap_enabled() {
                    snap_point(world_pt, &self.snap, stage_size, &[], tolerance_world).point
                } else {
                    world_pt
                };
                if self.settings.line_mode == LineMode::Polyline {
                    if let Some(mut poly) = self.active_polyline.take() {
                        let last = *poly.points.last().expect("non-empty polyline");
                        let close_dist = tolerance_world * 1.6;
                        if poly.points.len() >= 3
                            && world_pt.distance(poly.points[0]) <= close_dist
                        {
                            self.active_polyline = Some(poly);
                            return self
                                .finish_polyline(true, project, history, scene_idx, layer_idx, frame)
                                .unwrap_or(false);
                        }
                        let is_double_click = (now_secs - poly.last_click_time) <= 0.35
                            && world_pt.distance(poly.last_click_pos) <= tolerance_world * 1.5;
                        let clicked_last = world_pt.distance(last) <= tolerance_world * 0.6;
                        if (is_double_click || clicked_last) && poly.points.len() >= 2 {
                            self.active_polyline = Some(poly);
                            return self
                                .finish_polyline(
                                    false, project, history, scene_idx, layer_idx, frame,
                                )
                                .unwrap_or(false);
                        }
                        let next_pt = constrain_line_endpoint(last, snapped_pt, shift);
                        if next_pt.distance(last) >= 1.5 {
                            poly.points.push(next_pt);
                            poly.cursor_world = next_pt;
                            poly.last_click_time = now_secs;
                            poly.last_click_pos = next_pt;
                        }
                        self.active_polyline = Some(poly);
                        return false;
                    }
                    self.active_polyline = Some(ActivePolyline {
                        points: vec![snapped_pt],
                        cursor_world: snapped_pt,
                        shift_constrained: shift,
                        snap_to_close: false,
                        last_click_time: now_secs,
                        last_click_pos: snapped_pt,
                    });
                    return false;
                }
                self.drag = Some(ActiveDrag::Primitive {
                    kind: PrimitiveKind::Line,
                    start_world: snapped_pt,
                    current_world: snapped_pt,
                    shift,
                });
            }
            ToolKind::Oval => {
                let stage_size = (
                    f64::from(project.settings.width),
                    f64::from(project.settings.height),
                );
                let snapped_pt = if self.snap.any_snap_enabled() {
                    snap_point(world_pt, &self.snap, stage_size, &[], tolerance_world).point
                } else {
                    world_pt
                };
                self.drag = Some(ActiveDrag::Primitive {
                    kind: PrimitiveKind::Oval,
                    start_world: snapped_pt,
                    current_world: snapped_pt,
                    shift,
                });
            }
            ToolKind::Rectangle => {
                let stage_size = (
                    f64::from(project.settings.width),
                    f64::from(project.settings.height),
                );
                let snapped_pt = if self.snap.any_snap_enabled() {
                    snap_point(world_pt, &self.snap, stage_size, &[], tolerance_world).point
                } else {
                    world_pt
                };
                self.drag = Some(ActiveDrag::Primitive {
                    kind: PrimitiveKind::Rectangle,
                    start_world: snapped_pt,
                    current_world: snapped_pt,
                    shift,
                });
            }
            ToolKind::Polystar => {
                let stage_size = (
                    f64::from(project.settings.width),
                    f64::from(project.settings.height),
                );
                let snapped_pt = if self.snap.any_snap_enabled() {
                    snap_point(world_pt, &self.snap, stage_size, &[], tolerance_world).point
                } else {
                    world_pt
                };
                self.drag = Some(ActiveDrag::Primitive {
                    kind: PrimitiveKind::Polystar,
                    start_world: snapped_pt,
                    current_world: snapped_pt,
                    shift,
                });
            }
            ToolKind::Text => {
                if let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) {
                    for el in elements.iter().rev() {
                        if matches!(el, DisplayElement::Text(_))
                            && element_world_bbox(el, project)
                                .inflate(tolerance_world, tolerance_world)
                                .contains(world_pt)
                        {
                            self.select_only(el.id());
                            return false;
                        }
                    }
                }
                let text_id = ElementId::new();
                let mut tr = Transform2D::IDENTITY;
                tr.x = world_pt.x;
                tr.y = world_pt.y;
                let text_el = TextElement {
                    id: text_id,
                    text: "Text".to_string(),
                    font_family: self.settings.text_font_family.clone(),
                    font_size: self.settings.text_font_size,
                    color: self.settings.fill_color,
                    alignment: self.settings.text_alignment,
                    max_width: None,
                    transform: tr,
                };
                let cmd = AddElementCommand::new(
                    scene_id,
                    layer_id,
                    frame,
                    DisplayElement::Text(text_el),
                );
                if history.execute(Box::new(cmd), project).is_ok() {
                    self.select_only(text_id);
                    return true;
                }
                return false;
            }
            ToolKind::PaintBucket => {
                let Some(elements) =
                    active_elements(project, scene_idx, layer_idx, frame).map(|e| e.to_vec())
                else {
                    return false;
                };
                let stage_bounds = Rect::new(
                    0.0,
                    0.0,
                    f64::from(project.settings.width),
                    f64::from(project.settings.height),
                );
                // Tier 0: Fill directly inside any existing PlanarCanvas via DCEL flood-fill.
                for (el_idx, el) in elements.iter().enumerate().rev() {
                    if let DisplayElement::PlanarCanvas(graph) = el {
                        let mut updated_graph = graph.clone();
                        let fill = self
                            .settings
                            .build_fill_for_bounds(stage_bounds, stage_bounds)
                            .unwrap_or(FillStyle::Solid(self.settings.fill_color));
                        if let Ok(Some(_face_id)) = DcelPlanarFloodFill.flood_fill(
                            &mut updated_graph,
                            world_pt,
                            fill,
                            self.settings.gap_close,
                        ) {
                            let mut updated = elements.clone();
                            updated[el_idx] = DisplayElement::PlanarCanvas(updated_graph);
                            let cmd = ReplaceKeyframeElementsCommand::new(
                                scene_id, layer_id, frame, updated,
                            );
                            if history.execute(Box::new(cmd), project).is_ok() {
                                self.select_only(graph.id);
                                return true;
                            }
                        }
                    }
                }
                let groups = collect_groups(&elements);
                let Some(action) =
                    resolve_paint_bucket(&groups, world_pt, self.settings.gap_close)
                else {
                    return false;
                };
                match action {
                    PaintBucketAction::RecolorShape(hit) => {
                        let group = &groups[hit.group_index];
                        let shape = &group.shapes[hit.shape_index];
                        let existing_stroke = shape.stroke.clone();
                        let inv = group.transform.to_affine().inverse();
                        let local_stage = Rect::from_points(
                            inv * Point::new(stage_bounds.x0, stage_bounds.y0),
                            inv * Point::new(stage_bounds.x1, stage_bounds.y1),
                        );
                        let new_fill = self.settings.build_fill_for_bounds(
                            shape.path.to_kurbo().bounding_box(),
                            local_stage,
                        );
                        let cmd = UpdateShapeStyleCommand::new(
                            scene_id,
                            layer_id,
                            frame,
                            hit.group_id,
                            hit.shape_id,
                            new_fill,
                            existing_stroke,
                        );
                        if history.execute(Box::new(cmd), project).is_ok() {
                            self.select_only(hit.group_id);
                            return true;
                        }
                    }
                    PaintBucketAction::CloseAndFillShape {
                        hit,
                        closed_local_path,
                    } => {
                        let group = &groups[hit.group_index];
                        let inv = group.transform.to_affine().inverse();
                        let local_stage = Rect::from_points(
                            inv * Point::new(stage_bounds.x0, stage_bounds.y0),
                            inv * Point::new(stage_bounds.x1, stage_bounds.y1),
                        );
                        let new_fill = self
                            .settings
                            .build_fill_for_bounds(closed_local_path.bounding_box(), local_stage);
                        let mut updated = elements;
                        if let Some(shape) = find_shape_mut(&mut updated, hit.group_id, hit.shape_id)
                        {
                            shape.path = SerializableBezPath::from(&closed_local_path);
                            shape.fill = new_fill;
                        }
                        let cmd =
                            ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
                        if history.execute(Box::new(cmd), project).is_ok() {
                            self.select_only(hit.group_id);
                            return true;
                        }
                    }
                    PaintBucketAction::CreateFillRegion {
                        world_path,
                        insert_index,
                    } => {
                        let new_fill = self
                            .settings
                            .build_fill_for_bounds(world_path.bounding_box(), stage_bounds);
                        let fill_shape = VectorShape {
                            id: ElementId::new(),
                            path: SerializableBezPath::from(&world_path),
                            fill: new_fill,
                            stroke: None,
                            fill_rule: FillRule::EvenOdd,
                        };
                        let fill_group = VectorGroup {
                            id: ElementId::new(),
                            shapes: vec![fill_shape],
                            transform: Transform2D::IDENTITY,
                            is_drawing_object: false,
                        };
                        let fill_group_id = fill_group.id;
                        let mut updated = elements;
                        let pos = insert_index.min(updated.len());
                        updated.insert(pos, DisplayElement::VectorObject(fill_group));
                        let cmd =
                            ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
                        if history.execute(Box::new(cmd), project).is_ok() {
                            self.select_only(fill_group_id);
                            return true;
                        }
                    }
                }
            }
            ToolKind::GradientTransform => {
                let elements = active_elements(project, scene_idx, layer_idx, frame)
                    .unwrap_or(&[])
                    .to_vec();
                if let Some((group_id, shape_id, fill, affine)) =
                    find_selected_gradient_shape(&elements, &self.selected_ids)
                {
                    let gizmo = build_gradient_gizmo(&fill, affine);
                    if let Some(handle) =
                        hit_test_gradient_handle(&gizmo, world_pt, tolerance_world)
                    {
                        self.drag = Some(ActiveDrag::GradientTransform {
                            group_id,
                            shape_id,
                            handle,
                            initial_fill: fill,
                            inv_affine: affine.inverse(),
                        });
                        return false;
                    }
                }
                let groups = collect_groups(&elements);
                let index = SpatialIndex::build(&groups);
                if let Some(hit) = index.hit_test_point(world_pt, tolerance_world).first() {
                    self.select_only(hit.group_id);
                } else {
                    self.clear_selection();
                }
            }
            ToolKind::WidthTool => {
                let elements = active_elements(project, scene_idx, layer_idx, frame)
                    .unwrap_or(&[])
                    .to_vec();
                let existing = collect_width_handles(&elements, &self.selected_ids);
                for h in &existing {
                    if (h.left_world.distance(world_pt) <= tolerance_world
                        || h.right_world.distance(world_pt) <= tolerance_world
                        || h.spine_world.distance(world_pt) <= tolerance_world)
                        && let Some(group) = find_group(&elements, h.group_id)
                        && let Some(shape) = group.shapes.iter().find(|s| s.id == h.shape_id)
                        && let Some(stroke) = &shape.stroke
                        && let Some((spine_local, normal_local)) =
                            sample_path_at_t(&shape.path.to_kurbo(), h.t)
                    {
                        let side = if self.alt_held {
                            if h.left_world.distance(world_pt) <= h.right_world.distance(world_pt) {
                                1
                            } else {
                                -1
                            }
                        } else {
                            0
                        };
                        self.drag = Some(ActiveDrag::WidthEdit {
                            group_id: h.group_id,
                            shape_id: h.shape_id,
                            t: h.t,
                            spine_local,
                            normal_local,
                            base_width: stroke.width.max(1.0),
                            initial_stroke: stroke.clone(),
                            side,
                            inv_affine: group.transform.to_affine().inverse(),
                        });
                        return false;
                    }
                }
                let groups = collect_groups(&elements);
                let mut best: Option<(
                    f64,
                    ElementId,
                    ElementId,
                    f64,
                    Point,
                    Vec2,
                    StrokeStyle,
                    Affine,
                )> = None;
                for group in &groups {
                    let affine = group.transform.to_affine();
                    let inv = affine.inverse();
                    let local_pt = inv * world_pt;
                    for shape in &group.shapes {
                        let Some(stroke) = &shape.stroke else {
                            continue;
                        };
                        if stroke.width <= 0.0 {
                            continue;
                        }
                        let kurbo_path = shape.path.to_kurbo();
                        if let Some((t, spine, normal, _dist_local)) =
                            nearest_point_on_path_with_t(&kurbo_path, local_pt)
                        {
                            let dist_world = (affine * spine).distance(world_pt);
                            let threshold = (tolerance_world * 1.4).max(stroke.width * 0.6);
                            if dist_world <= threshold
                                && best.as_ref().is_none_or(|b| dist_world < b.0)
                            {
                                best = Some((
                                    dist_world,
                                    group.id,
                                    shape.id,
                                    t,
                                    spine,
                                    normal,
                                    stroke.clone(),
                                    inv,
                                ));
                            }
                        }
                    }
                }
                if let Some((
                    _,
                    group_id,
                    shape_id,
                    t,
                    spine_local,
                    normal_local,
                    initial_stroke,
                    inv_affine,
                )) = best
                {
                    self.select_only(group_id);
                    let side = if self.alt_held {
                        let d_local = inv_affine * world_pt - spine_local;
                        if d_local.dot(normal_local) >= 0.0 {
                            1
                        } else {
                            -1
                        }
                    } else {
                        0
                    };
                    self.drag = Some(ActiveDrag::WidthEdit {
                        group_id,
                        shape_id,
                        t,
                        spine_local,
                        normal_local,
                        base_width: initial_stroke.width.max(1.0),
                        initial_stroke,
                        side,
                        inv_affine,
                    });
                } else {
                    self.clear_selection();
                }
            }
            ToolKind::Eraser => {
                self.drag = Some(ActiveDrag::Eraser {
                    points: vec![world_pt],
                });
            }
        }
        false
    }

    /// Handles pointer movement while dragging.
    #[allow(clippy::too_many_arguments)]
    pub fn on_pointer_drag(
        &mut self,
        world_pt: Point,
        shift: bool,
        project: &mut Project,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
        now_secs: f64,
    ) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };

        match &mut drag {
            ActiveDrag::MoveElements {
                start_world,
                initial,
                initial_bbox,
                other_bboxes,
                current_delta,
            } => {
                let raw_delta = world_pt - *start_world;
                let (delta, guides) = if let Some(bb) = *initial_bbox {
                    let stage_size = (
                        f64::from(project.settings.width),
                        f64::from(project.settings.height),
                    );
                    snap_rect_delta(bb, raw_delta, &self.snap, stage_size, other_bboxes, 8.0)
                } else {
                    (raw_delta, Vec::new())
                };
                self.live_smart_guides = guides;
                *current_delta = delta;
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame) {
                    for (id, init_t) in initial.iter() {
                        if let Some(el) = elements.iter_mut().find(|e| e.id() == *id)
                            && let Some(t) = el.transform_mut()
                        {
                            *t = *init_t;
                            t.x += delta.x;
                            t.y += delta.y;
                        }
                    }
                }
            }
            ActiveDrag::BendCurve {
                group_id,
                shape_id,
                segment_index,
                t,
                start_world,
                original_local_path,
                inv_linear,
                promote_line_to_cubic,
                ..
            } => {
                let world_delta = world_pt - *start_world;
                let local_delta = (*inv_linear * world_delta.to_point()).to_vec2();
                if let Ok(deformed) = deform_path_segment(
                    original_local_path,
                    *segment_index,
                    *t,
                    local_delta,
                    CurveDragOptions {
                        promote_line_to_cubic: *promote_line_to_cubic,
                        ..CurveDragOptions::default()
                    },
                ) && let Some(elements) =
                    active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(shape) = find_shape_mut(elements, *group_id, *shape_id)
                {
                    shape.path = SerializableBezPath::from(&deformed);
                }
            }
            ActiveDrag::Marquee { current_world, .. }
            | ActiveDrag::NodeMarquee { current_world, .. } => {
                *current_world = world_pt;
            }
            ActiveDrag::Lasso { points } => {
                if points.last().is_none_or(|p| p.distance(world_pt) >= 2.0) {
                    points.push(world_pt);
                }
            }
            ActiveDrag::PenHandle { node_idx, anchor } => {
                if let Some(ref mut pen) = self.active_pen
                    && let Some(node) = pen.nodes.get_mut(*node_idx)
                {
                    let v = world_pt - *anchor;
                    if v.hypot() >= 2.0 {
                        node.handle_out = Some(*anchor + v);
                        if !self.alt_held {
                            node.handle_in = Some(*anchor - v);
                        }
                    }
                }
            }
            ActiveDrag::SubselectNode {
                target,
                initial_elements,
                inv_affine,
                dragged_end,
                snap_tolerance_world,
                weld_target,
                ..
            } => {
                *weld_target = None;
                self.live_smart_guides.clear();
                let mut effective_world_pt = world_pt;
                if let Some(my_end) = *dragged_end
                    && let Some(elements) = active_elements(project, scene_idx, layer_idx, frame)
                {
                    let can_self_close =
                        can_close_open_subpath(&SerializableBezPath::new(initial_elements.clone()));
                    let mut best: Option<(f64, WeldSnapTarget)> = None;
                    for el in elements {
                        let DisplayElement::VectorObject(g) = el else {
                            continue;
                        };
                        let affine = g.transform.to_affine();
                        for s in &g.shapes {
                            let Some(ep) = open_subpath_endpoints(&s.path, affine) else {
                                continue;
                            };
                            for (cand_end, cand_pt) in [
                                (EndpointEnd::Start, ep.start),
                                (EndpointEnd::End, ep.end),
                            ] {
                                if g.id == target.group_id && s.id == target.shape_id {
                                    if cand_end == my_end || !can_self_close {
                                        continue;
                                    }
                                }
                                let dist = cand_pt.distance(world_pt);
                                if dist <= *snap_tolerance_world
                                    && best.is_none_or(|(bd, _)| dist < bd)
                                {
                                    best = Some((
                                        dist,
                                        WeldSnapTarget {
                                            group_id: g.id,
                                            shape_id: s.id,
                                            end: cand_end,
                                            world_pos: cand_pt,
                                        },
                                    ));
                                }
                            }
                        }
                    }
                    if let Some((_, wt)) = best {
                        *weld_target = Some(wt);
                        effective_world_pt = wt.world_pos;
                    }
                }
                if weld_target.is_none() && self.snap.any_snap_enabled() {
                    let stage_size = (
                        f64::from(project.settings.width),
                        f64::from(project.settings.height),
                    );
                    let res = snap_point(effective_world_pt, &self.snap, stage_size, &[], 8.0);
                    effective_world_pt = res.point;
                    self.live_smart_guides = res.guide_lines;
                }
                let local_pt = *inv_affine * effective_world_pt;
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(shape) = find_shape_mut(elements, target.group_id, target.shape_id)
                {
                    shape.path.elements = initial_elements.clone();
                    let pt = [local_pt.x, local_pt.y];
                    match target.kind {
                        NodePointKind::Control1 => {
                            let orig_ser = SerializableBezPath::new(initial_elements.clone());
                            if let Some(moved) = move_handle_with_symmetry(
                                &orig_ser,
                                target.element_index,
                                true,
                                local_pt,
                                self.alt_held,
                            ) {
                                shape.path = moved;
                            } else if let Some(path_el) =
                                shape.path.elements.get_mut(target.element_index)
                            {
                                match path_el {
                                    PathElement::QuadTo(c1, _)
                                    | PathElement::CurveTo(c1, _, _) => *c1 = pt,
                                    _ => {}
                                }
                            }
                        }
                        NodePointKind::Control2 => {
                            let orig_ser = SerializableBezPath::new(initial_elements.clone());
                            if let Some(moved) = move_handle_with_symmetry(
                                &orig_ser,
                                target.element_index,
                                false,
                                local_pt,
                                self.alt_held,
                            ) {
                                shape.path = moved;
                            } else if let Some(PathElement::CurveTo(_, c2, _)) =
                                shape.path.elements.get_mut(target.element_index)
                            {
                                *c2 = pt;
                            }
                        }
                        NodePointKind::Anchor => {
                            let old_anchor = initial_elements
                                .get(target.element_index)
                                .and_then(|el| match *el {
                                    PathElement::MoveTo(p)
                                    | PathElement::LineTo(p)
                                    | PathElement::QuadTo(_, p)
                                    | PathElement::CurveTo(_, _, p) => Some(p),
                                    PathElement::ClosePath => None,
                                });
                            if let Some(old_a) = old_anchor {
                                let dx = pt[0] - old_a[0];
                                let dy = pt[1] - old_a[1];
                                // Translate all selected anchors belonging to this shape together.
                                let mut move_indices: Vec<usize> = self
                                    .selected_nodes
                                    .iter()
                                    .filter(|n| {
                                        n.group_id == target.group_id
                                            && n.shape_id == target.shape_id
                                            && n.kind == NodePointKind::Anchor
                                    })
                                    .map(|n| n.element_index)
                                    .collect();
                                if !move_indices.contains(&target.element_index) {
                                    move_indices.push(target.element_index);
                                }
                                let is_closed =
                                    matches!(initial_elements.last(), Some(PathElement::ClosePath));
                                for m_idx in move_indices {
                                    let Some(orig_pos) = initial_elements.get(m_idx).and_then(|el| {
                                        match *el {
                                            PathElement::MoveTo(p)
                                            | PathElement::LineTo(p)
                                            | PathElement::QuadTo(_, p)
                                            | PathElement::CurveTo(_, _, p) => Some(p),
                                            PathElement::ClosePath => None,
                                        }
                                    }) else {
                                        continue;
                                    };
                                    let next_p = [orig_pos[0] + dx, orig_pos[1] + dy];
                                    if let Some(path_el) = shape.path.elements.get_mut(m_idx) {
                                        match path_el {
                                            PathElement::MoveTo(p)
                                            | PathElement::LineTo(p)
                                            | PathElement::QuadTo(_, p) => *p = next_p,
                                            PathElement::CurveTo(_, c2, p) => {
                                                *p = next_p;
                                                c2[0] += dx;
                                                c2[1] += dy;
                                            }
                                            PathElement::ClosePath => {}
                                        }
                                    }
                                    if let Some(PathElement::CurveTo(c1, _, _)) =
                                        shape.path.elements.get_mut(m_idx + 1)
                                    {
                                        c1[0] += dx;
                                        c1[1] += dy;
                                    }
                                    // Keep closed-loop seam watertight if anchor 0 moves.
                                    if m_idx == 0 && is_closed && initial_elements.len() >= 3 {
                                        let closing_idx = initial_elements.len() - 2;
                                        let matches_start = |p: [f64; 2]| {
                                            (p[0] - orig_pos[0]).abs() < 1e-4
                                                && (p[1] - orig_pos[1]).abs() < 1e-4
                                        };
                                        match shape.path.elements.get_mut(closing_idx) {
                                            Some(PathElement::CurveTo(_, c2, p))
                                                if matches_start(*p) =>
                                            {
                                                *p = next_p;
                                                c2[0] += dx;
                                                c2[1] += dy;
                                            }
                                            Some(PathElement::QuadTo(_, p))
                                            | Some(PathElement::LineTo(p))
                                                if matches_start(*p) =>
                                            {
                                                *p = next_p;
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            ActiveDrag::FreeTransform {
                element_id,
                handle,
                initial,
                local_bbox,
                start_world,
            } => {
                let updated = compute_free_transform(
                    *initial,
                    *local_bbox,
                    *handle,
                    *start_world,
                    world_pt,
                    shift,
                );
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(el) = elements.iter_mut().find(|e| e.id() == *element_id)
                    && let Some(t) = el.transform_mut()
                {
                    *t = updated;
                }
            }
            ActiveDrag::FreeTransformMulti {
                initials,
                union_bbox,
                pivot_world,
                handle,
                start_world,
            } => {
                let base_init = Transform2D {
                    x: pivot_world.x,
                    y: pivot_world.y,
                    pivot_x: pivot_world.x,
                    pivot_y: pivot_world.y,
                    ..Transform2D::IDENTITY
                };
                let delta_t = compute_free_transform(
                    base_init,
                    *union_bbox,
                    *handle,
                    *start_world,
                    world_pt,
                    shift,
                );
                let delta_affine = delta_t.to_affine() * base_init.to_affine().inverse();
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame) {
                    for (id, init_t) in initials.iter() {
                        if let Some(el) = elements.iter_mut().find(|e| e.id() == *id)
                            && let Some(t) = el.transform_mut()
                        {
                            *t = apply_affine_to_transform_2d(*init_t, delta_affine);
                        }
                    }
                }
            }
            ActiveDrag::EnvelopeWarp {
                group_id,
                initial_shapes,
                local_bbox,
                initial_corners_local,
                corner_idx,
                inv_affine,
            } => {
                let mut corners = *initial_corners_local;
                corners[*corner_idx] = *inv_affine * world_pt;
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(DisplayElement::VectorObject(group)) =
                        elements.iter_mut().find(|e| e.id() == *group_id)
                {
                    for (shape, orig) in group.shapes.iter_mut().zip(initial_shapes.iter()) {
                        let warped = apply_envelope_quad(&orig.path.to_kurbo(), *local_bbox, corners);
                        shape.path = SerializableBezPath::from(&warped);
                    }
                }
            }
            ActiveDrag::Pencil {
                stabilizer,
                last_raw,
                sample_count,
                ..
            } => {
                stabilizer.push(world_pt.x, world_pt.y);
                *last_raw = world_pt;
                *sample_count += 1;
            }
            ActiveDrag::Brush {
                stabilizer,
                last_pos,
                last_time,
                ..
            } => {
                let dt = (now_secs - *last_time).max(1e-3);
                let dist = last_pos.distance(world_pt);
                if dist >= 0.75 {
                    let speed = dist / dt;
                    let pressure = self
                        .tablet
                        .resolve_pressure(&self.settings.tablet_settings, speed);
                    stabilizer.push(BrushSample::new(world_pt.x, world_pt.y, pressure));
                    *last_pos = world_pt;
                    *last_time = now_secs;
                }
            }
            ActiveDrag::Primitive {
                current_world,
                shift: drag_shift,
                ..
            } => {
                let stage_size = (
                    f64::from(project.settings.width),
                    f64::from(project.settings.height),
                );
                let snapped = snap_point(world_pt, &self.snap, stage_size, &[], 8.0);
                *current_world = snapped.point;
                self.live_smart_guides = snapped.guide_lines;
                *drag_shift = shift;
            }
            ActiveDrag::GradientTransform {
                group_id,
                shape_id,
                handle,
                initial_fill,
                inv_affine,
            } => {
                let local_pt = *inv_affine * world_pt;
                let updated_fill = apply_gradient_handle_drag(initial_fill, *handle, local_pt);
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(shape) = find_shape_mut(elements, *group_id, *shape_id)
                {
                    shape.fill = Some(updated_fill);
                }
            }
            ActiveDrag::WidthEdit {
                group_id,
                shape_id,
                t,
                spine_local,
                normal_local,
                base_width,
                initial_stroke,
                side,
                inv_affine,
            } => {
                let local_pt = *inv_affine * world_pt;
                let proj = (local_pt - *spine_local).dot(*normal_local);
                let ratio = ((proj.abs() * 2.0) / (*base_width).max(1.0)).clamp(0.05, 6.0);
                let (mut l_ratio, mut r_ratio) =
                    sample_width_profile_app(&initial_stroke.width_profile, *t);
                if *side == 0 {
                    l_ratio = ratio;
                    r_ratio = ratio;
                } else if *side > 0 {
                    l_ratio = ratio;
                } else {
                    r_ratio = ratio;
                }
                let mut updated = initial_stroke.clone();
                updated.upsert_width_point(StrokeWidthPoint {
                    t: *t,
                    left_ratio: l_ratio,
                    right_ratio: r_ratio,
                });
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(shape) = find_shape_mut(elements, *group_id, *shape_id)
                {
                    shape.stroke = Some(updated);
                }
            }
            ActiveDrag::Eraser { points } => {
                if points
                    .last()
                    .is_none_or(|p| p.distance(world_pt) >= 1.5)
                {
                    points.push(world_pt);
                }
            }
        }

        self.drag = Some(drag);
    }

    /// Commits the finished drag gesture as an Undoable `Command` into `CommandHistory`.
    #[allow(clippy::too_many_arguments)]
    pub fn on_pointer_up(
        &mut self,
        shift: bool,
        project: &mut Project,
        history: &mut CommandHistory,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> Result<bool, String> {
        self.live_smart_guides.clear();
        let Some(drag) = self.drag.take() else {
            return Ok(false);
        };
        let Some((scene_id, layer_id, locked)) = layer_ids(project, scene_idx, layer_idx) else {
            return Ok(false);
        };
        if locked {
            return Ok(false);
        }

        match drag {
            ActiveDrag::MoveElements {
                initial,
                current_delta,
                ..
            } => {
                if current_delta.hypot() < 1e-4 {
                    return Ok(false);
                }
                // Restore initial transforms, then execute clean undoable commands.
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame) {
                    for (id, init_t) in &initial {
                        if let Some(el) = elements.iter_mut().find(|e| e.id() == *id)
                            && let Some(t) = el.transform_mut()
                        {
                            *t = *init_t;
                        }
                    }
                }
                for (id, init_t) in initial {
                    let mut final_t = init_t;
                    final_t.x += current_delta.x;
                    final_t.y += current_delta.y;
                    let cmd = UpdateElementTransformCommand::new(
                        scene_id, layer_id, frame, id, final_t,
                    );
                    history
                        .execute(Box::new(cmd), project)
                        .map_err(|e| e.to_string())?;
                }
                Ok(true)
            }
            ActiveDrag::BendCurve {
                group_id,
                shape_id,
                original_local_path,
                select_on_click,
                ..
            } => {
                let Some(mut updated_elements) =
                    active_elements(project, scene_idx, layer_idx, frame).map(|s| s.to_vec())
                else {
                    return Ok(false);
                };
                let new_ser = find_shape(&updated_elements, group_id, shape_id)
                    .map(|s| s.path.clone());
                let orig_ser = SerializableBezPath::from(&original_local_path);
                if new_ser.as_ref() == Some(&orig_ser) {
                    if let Some(id) = select_on_click {
                        self.select_only(id);
                    }
                    return Ok(false);
                }
                // Restore original path in project before executing ReplaceKeyframeElementsCommand
                // so Undo reverts back to `original_local_path`.
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(shape) = find_shape_mut(elements, group_id, shape_id)
                {
                    shape.path = orig_ser;
                }
                let cmd = ReplaceKeyframeElementsCommand::new(
                    scene_id,
                    layer_id,
                    frame,
                    std::mem::take(&mut updated_elements),
                );
                history
                    .execute(Box::new(cmd), project)
                    .map_err(|e| e.to_string())?;
                Ok(true)
            }
            ActiveDrag::Marquee {
                start_world,
                current_world,
            } => {
                let rect = Rect::from_points(start_world, current_world);
                if rect.width() < 2.0 && rect.height() < 2.0 {
                    return Ok(false);
                }
                if let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) {
                    let groups = collect_groups(elements);
                    let index = SpatialIndex::build(&groups);
                    let hits = index.marquee_select(rect, MarqueeMode::Intersecting);
                    let mut seen: HashSet<ElementId> = if shift {
                        self.selected_ids.iter().copied().collect()
                    } else {
                        self.selected_ids.clear();
                        HashSet::new()
                    };
                    for h in hits {
                        if seen.insert(h.group_id) {
                            self.selected_ids.push(h.group_id);
                        }
                    }
                    // Also include SymbolInstance / BitmapInstance whose world bbox intersects marquee.
                    for el in elements {
                        if !matches!(el, DisplayElement::VectorObject(_))
                            && element_world_bbox(el, project).intersect(rect).area() > 0.0
                            && seen.insert(el.id())
                        {
                            self.selected_ids.push(el.id());
                        }
                    }
                }
                Ok(false)
            }
            ActiveDrag::NodeMarquee {
                start_world,
                current_world,
            } => {
                let rect = Rect::from_points(start_world, current_world);
                if rect.width() < 2.0 && rect.height() < 2.0 {
                    return Ok(false);
                }
                if let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) {
                    let nodes = collect_subselection_nodes(elements, &self.selected_ids);
                    if !shift {
                        self.selected_nodes.clear();
                    }
                    for n in nodes {
                        if n.node_ref.kind == NodePointKind::Anchor
                            && rect.contains(n.world_pos)
                            && !self.selected_nodes.contains(&n.node_ref)
                        {
                            self.selected_nodes.push(n.node_ref);
                        }
                    }
                }
                Ok(false)
            }
            ActiveDrag::Lasso { points } => {
                if points.len() >= 3 {
                    select_elements_in_lasso(
                        &mut self.selected_ids,
                        &points,
                        shift,
                        project,
                        scene_idx,
                        layer_idx,
                        frame,
                    );
                }
                Ok(false)
            }
            ActiveDrag::PenHandle { .. } => Ok(false),
            ActiveDrag::SubselectNode {
                target,
                initial_elements,
                inv_affine,
                dragged_end,
                weld_target,
                select_on_click,
                ..
            } => {
                let Some(mut updated_elements) =
                    active_elements(project, scene_idx, layer_idx, frame).map(|s| s.to_vec())
                else {
                    return Ok(false);
                };
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(shape) = find_shape_mut(elements, target.group_id, target.shape_id)
                {
                    shape.path.elements = initial_elements.clone();
                }

                if let (Some(wt), Some(my_end)) = (weld_target, dragged_end) {
                    let mut merged_elements =
                        active_elements(project, scene_idx, layer_idx, frame)
                            .map(|s| s.to_vec())
                            .unwrap_or_default();
                    let fill_on_close = self.settings.build_fill();
                    let welded = if wt.group_id == target.group_id && wt.shape_id == target.shape_id
                    {
                        if let Some(shape) =
                            find_shape_mut(&mut merged_elements, target.group_id, target.shape_id)
                        {
                            let local_weld = inv_affine * wt.world_pos;
                            if let Some(closed) =
                                close_open_path_welding_ends(&shape.path, local_weld)
                            {
                                shape.path = closed;
                                if shape.fill.is_none() {
                                    shape.fill = fill_on_close;
                                }
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        let dragged_pos = merged_elements
                            .iter()
                            .position(|e| e.id() == target.group_id);
                        let target_pos = merged_elements.iter().position(|e| e.id() == wt.group_id);
                        match (dragged_pos, target_pos) {
                            (Some(d_idx), Some(t_idx)) => {
                                let (dragged_aff, dragged_shape) =
                                    if let DisplayElement::VectorObject(g) = &merged_elements[d_idx]
                                    {
                                        (
                                            g.transform.to_affine(),
                                            g.shapes.iter().find(|s| s.id == target.shape_id).cloned(),
                                        )
                                    } else {
                                        (Affine::IDENTITY, None)
                                    };
                                let (target_aff, target_shape) =
                                    if let DisplayElement::VectorObject(g) = &merged_elements[t_idx]
                                    {
                                        (
                                            g.transform.to_affine(),
                                            g.shapes.iter().find(|s| s.id == wt.shape_id).cloned(),
                                        )
                                    } else {
                                        (Affine::IDENTITY, None)
                                    };
                                if let (Some(ds), Some(ts)) = (dragged_shape, target_shape) {
                                    let d_world =
                                        transform_serializable_path(&ds.path, dragged_aff);
                                    let t_world = transform_serializable_path(&ts.path, target_aff);
                                    if let Some((merged_path, auto_closed)) = weld_open_paths(
                                        &d_world,
                                        my_end,
                                        &t_world,
                                        wt.end,
                                        wt.world_pos,
                                        2.0,
                                    ) {
                                        let mut merged_shape = VectorShape {
                                            id: ds.id,
                                            path: merged_path,
                                            fill: ds.fill.or(ts.fill),
                                            stroke: ds.stroke.or(ts.stroke),
                                            fill_rule: ds.fill_rule,
                                        };
                                        if auto_closed && merged_shape.fill.is_none() {
                                            merged_shape.fill = fill_on_close;
                                        }
                                        if d_idx == t_idx {
                                            if let DisplayElement::VectorObject(g) =
                                                &mut merged_elements[d_idx]
                                            {
                                                let mut next_shapes = vec![merged_shape];
                                                for s in &g.shapes {
                                                    if s.id != target.shape_id
                                                        && s.id != wt.shape_id
                                                    {
                                                        let mut ws = s.clone();
                                                        ws.path = transform_serializable_path(
                                                            &ws.path,
                                                            dragged_aff,
                                                        );
                                                        next_shapes.push(ws);
                                                    }
                                                }
                                                g.shapes = next_shapes;
                                                g.transform = Transform2D::IDENTITY;
                                            }
                                        } else {
                                            let mut extra_shapes = Vec::new();
                                            if let DisplayElement::VectorObject(tg) =
                                                &merged_elements[t_idx]
                                            {
                                                for s in &tg.shapes {
                                                    if s.id != wt.shape_id {
                                                        let mut ws = s.clone();
                                                        ws.path = transform_serializable_path(
                                                            &ws.path, target_aff,
                                                        );
                                                        extra_shapes.push(ws);
                                                    }
                                                }
                                            }
                                            if let DisplayElement::VectorObject(dg) =
                                                &mut merged_elements[d_idx]
                                            {
                                                let mut next_shapes = vec![merged_shape];
                                                for s in &dg.shapes {
                                                    if s.id != target.shape_id {
                                                        let mut ws = s.clone();
                                                        ws.path = transform_serializable_path(
                                                            &ws.path,
                                                            dragged_aff,
                                                        );
                                                        next_shapes.push(ws);
                                                    }
                                                }
                                                next_shapes.extend(extra_shapes);
                                                dg.shapes = next_shapes;
                                                dg.transform = Transform2D::IDENTITY;
                                            }
                                            merged_elements.remove(t_idx);
                                        }
                                        self.select_only(target.group_id);
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            }
                            _ => false,
                        }
                    };

                    if welded {
                        let cmd = ReplaceKeyframeElementsCommand::new(
                            scene_id,
                            layer_id,
                            frame,
                            merged_elements,
                        );
                        history
                            .execute(Box::new(cmd), project)
                            .map_err(|e| e.to_string())?;
                        return Ok(true);
                    }
                }

                let changed = active_elements(project, scene_idx, layer_idx, frame)
                    .and_then(|els| {
                        find_group(els, target.group_id)
                            .and_then(|g| g.shapes.iter().find(|s| s.id == target.shape_id))
                    })
                    .is_some_and(|s| s.path.elements != initial_elements);
                // Recompute changed against `updated_elements` since we restored `project`.
                let _ = changed;
                let unchanged = find_group(&updated_elements, target.group_id)
                    .and_then(|g| g.shapes.iter().find(|s| s.id == target.shape_id))
                    .is_some_and(|s| s.path.elements == initial_elements);
                if unchanged {
                    if let Some(id) = select_on_click {
                        self.select_only(id);
                    }
                    return Ok(false);
                }
                let cmd = ReplaceKeyframeElementsCommand::new(
                    scene_id,
                    layer_id,
                    frame,
                    std::mem::take(&mut updated_elements),
                );
                history
                    .execute(Box::new(cmd), project)
                    .map_err(|e| e.to_string())?;
                Ok(true)
            }
            ActiveDrag::FreeTransform {
                element_id,
                initial,
                ..
            } => {
                let Some(final_t) = active_elements(project, scene_idx, layer_idx, frame)
                    .and_then(|els| els.iter().find(|e| e.id() == element_id))
                    .and_then(|el| el.transform().copied())
                else {
                    return Ok(false);
                };
                if final_t == initial {
                    return Ok(false);
                }
                if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(el) = elements.iter_mut().find(|e| e.id() == element_id)
                    && let Some(t) = el.transform_mut()
                {
                    *t = initial;
                }
                let cmd = UpdateElementTransformCommand::new(
                    scene_id, layer_id, frame, element_id, final_t,
                );
                history
                    .execute(Box::new(cmd), project)
                    .map_err(|e| e.to_string())?;
                Ok(true)
            }
            ActiveDrag::FreeTransformMulti { initials, .. } => {
                let Some(mut updated_els) =
                    active_elements(project, scene_idx, layer_idx, frame).map(|s| s.to_vec())
                else {
                    return Ok(false);
                };
                if let Some(els) = active_elements_mut(project, scene_idx, layer_idx, frame) {
                    for (id, init_t) in initials {
                        if let Some(el) = els.iter_mut().find(|e| e.id() == id)
                            && let Some(t) = el.transform_mut()
                        {
                            *t = init_t;
                        }
                    }
                }
                let _ = &mut updated_els;
                let cmd = ReplaceKeyframeElementsCommand::new(
                    scene_id,
                    layer_id,
                    frame,
                    updated_els,
                );
                history
                    .execute(Box::new(cmd), project)
                    .map_err(|e| e.to_string())?;
                Ok(true)
            }
            ActiveDrag::EnvelopeWarp {
                group_id,
                initial_shapes,
                ..
            } => {
                let Some(updated_els) =
                    active_elements(project, scene_idx, layer_idx, frame).map(|s| s.to_vec())
                else {
                    return Ok(false);
                };
                if let Some(els) = active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(DisplayElement::VectorObject(g)) =
                        els.iter_mut().find(|e| e.id() == group_id)
                {
                    g.shapes = initial_shapes;
                }
                let cmd = ReplaceKeyframeElementsCommand::new(
                    scene_id,
                    layer_id,
                    frame,
                    updated_els,
                );
                history
                    .execute(Box::new(cmd), project)
                    .map_err(|e| e.to_string())?;
                Ok(true)
            }
            ActiveDrag::Pencil {
                mut stabilizer,
                start_world,
                last_raw,
                sample_count,
            } => {
                let auto_closed = self.settings.auto_close_pencil
                    && sample_count >= 4
                    && start_world.distance(last_raw) <= self.settings.pencil_close_distance;
                let mut bez = stabilizer.finish_to_bezpath();
                if bez.elements().len() < 2 {
                    return Ok(false);
                }
                if auto_closed {
                    bez.close_path();
                }
                let stroke = self
                    .settings
                    .build_stroke()
                    .unwrap_or_else(|| StrokeStyle::new(self.settings.stroke_color, 3.0));
                let fill = if auto_closed {
                    let stage_bounds = Rect::new(
                        0.0,
                        0.0,
                        f64::from(project.settings.width),
                        f64::from(project.settings.height),
                    );
                    self.settings
                        .build_fill_for_bounds(bez.bounding_box(), stage_bounds)
                } else {
                    None
                };
                self.commit_drawn_shape(
                    project,
                    history,
                    scene_idx,
                    layer_idx,
                    frame,
                    bez,
                    fill,
                    Some(stroke),
                    FillRule::NonZero,
                )
            }
            ActiveDrag::Brush {
                mut stabilizer,
                effective_config,
                inside_target,
                ..
            } => {
                let samples = stabilizer.finish();
                let mut contour = expand_brush_stroke_clean(&samples, &effective_config);
                if contour.elements().is_empty() {
                    return Ok(false);
                }
                let fill_color = if self.settings.use_fill {
                    self.settings.fill_color
                } else {
                    self.settings.stroke_color
                };

                let mode = self.settings.brush_paint_mode;
                let existing = active_elements(project, scene_idx, layer_idx, frame)
                    .unwrap_or(&[])
                    .to_vec();

                let mut insert_idx: Option<usize> = None;
                let mut fill_rule = FillRule::NonZero;

                match mode {
                    BrushPaintMode::Normal => {}
                    BrushPaintMode::Behind => {
                        if let Some(all_fills) = union_all_filled_paths(&existing, None)
                            && let Ok(diff) = boolean_op(
                                &contour,
                                &all_fills,
                                BooleanOp::Difference,
                                FillRule::NonZero,
                                0.25,
                                0.45,
                            )
                        {
                            contour = diff;
                            fill_rule = FillRule::EvenOdd;
                        }
                        insert_idx = Some(0);
                    }
                    BrushPaintMode::Fills => {
                        let first_stroke_idx = existing.iter().position(|el| {
                            matches!(el, DisplayElement::VectorObject(g) if g.shapes.iter().any(|s| s.stroke.is_some()))
                        });
                        if let Some(idx) = first_stroke_idx {
                            insert_idx = Some(idx);
                        }
                    }
                    BrushPaintMode::Selection => {
                        let Some(sel_fills) =
                            union_all_filled_paths(&existing, Some(&self.selected_ids))
                        else {
                            return Ok(false);
                        };
                        let Ok(clipped) = boolean_op(
                            &contour,
                            &sel_fills,
                            BooleanOp::Intersection,
                            FillRule::NonZero,
                            0.25,
                            0.45,
                        ) else {
                            return Ok(false);
                        };
                        contour = clipped;
                        fill_rule = FillRule::EvenOdd;
                    }
                    BrushPaintMode::Inside => {
                        if let Some((target_idx, target_world_path, target_rule)) = inside_target {
                            let Ok(clipped) = boolean_op(
                                &contour,
                                &target_world_path,
                                BooleanOp::Intersection,
                                target_rule,
                                0.25,
                                0.45,
                            ) else {
                                return Ok(false);
                            };
                            contour = clipped;
                            fill_rule = FillRule::EvenOdd;
                            insert_idx = Some((target_idx + 1).min(existing.len()));
                        } else {
                            // Animate rule: starting Paint Inside on empty stage behaves like Paint Behind.
                            if let Some(all_fills) = union_all_filled_paths(&existing, None)
                                && let Ok(diff) = boolean_op(
                                    &contour,
                                    &all_fills,
                                    BooleanOp::Difference,
                                    FillRule::NonZero,
                                    0.25,
                                    0.45,
                                )
                            {
                                contour = diff;
                                fill_rule = FillRule::EvenOdd;
                            }
                            insert_idx = Some(0);
                        }
                    }
                }

                if contour.elements().is_empty() {
                    return Ok(false);
                }

                let shape = VectorShape {
                    id: ElementId::new(),
                    path: SerializableBezPath::from(&contour),
                    fill: Some(FillStyle::Solid(fill_color)),
                    stroke: None,
                    fill_rule,
                };
                if let Some(pos) = insert_idx {
                    let group = VectorGroup {
                        id: ElementId::new(),
                        shapes: vec![shape],
                        transform: Transform2D::IDENTITY,
                        is_drawing_object: self.settings.object_drawing,
                    };
                    let group_id = group.id;
                    let mut updated = existing;
                    updated.insert(pos.min(updated.len()), DisplayElement::VectorObject(group));
                    let cmd =
                        ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, updated);
                    history
                        .execute(Box::new(cmd), project)
                        .map_err(|e| e.to_string())?;
                    if mode != BrushPaintMode::Selection {
                        self.select_only(group_id);
                    }
                    Ok(true)
                } else {
                    let committed = self.commit_drawn_shape(
                        project,
                        history,
                        scene_idx,
                        layer_idx,
                        frame,
                        contour,
                        Some(FillStyle::Solid(fill_color)),
                        None,
                        fill_rule,
                    )?;
                    if mode == BrushPaintMode::Selection {
                        self.clear_selection();
                    }
                    Ok(committed)
                }
            }
            ActiveDrag::Primitive {
                kind,
                start_world,
                current_world,
                shift: drag_shift,
            } => {
                if start_world.distance(current_world) < 2.0 {
                    return Ok(false);
                }
                let (path, is_line) = build_primitive_path(
                    kind,
                    start_world,
                    current_world,
                    drag_shift,
                    &self.settings,
                )?;
                let fill = if is_line {
                    None
                } else {
                    let stage_bounds = Rect::new(
                        0.0,
                        0.0,
                        f64::from(project.settings.width),
                        f64::from(project.settings.height),
                    );
                    self.settings
                        .build_fill_for_bounds(path.bounding_box(), stage_bounds)
                };
                let stroke = if is_line {
                    Some(
                        self.settings
                            .build_stroke()
                            .unwrap_or_else(|| StrokeStyle::new(self.settings.stroke_color, 3.0)),
                    )
                } else {
                    self.settings.build_stroke()
                };
                if fill.is_none() && stroke.is_none() {
                    return Ok(false);
                }
                self.commit_drawn_shape(
                    project,
                    history,
                    scene_idx,
                    layer_idx,
                    frame,
                    path,
                    fill,
                    stroke,
                    FillRule::NonZero,
                )
            }
            ActiveDrag::GradientTransform {
                group_id,
                shape_id,
                initial_fill,
                ..
            } => {
                let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) else {
                    return Ok(false);
                };
                let Some(group) = find_group(elements, group_id) else {
                    return Ok(false);
                };
                let Some(shape) = group.shapes.iter().find(|s| s.id == shape_id) else {
                    return Ok(false);
                };
                let final_fill = shape.fill.clone();
                let existing_stroke = shape.stroke.clone();
                if final_fill.as_ref() == Some(&initial_fill) {
                    return Ok(false);
                }
                if let Some(elements_mut) =
                    active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(shape_mut) = find_shape_mut(elements_mut, group_id, shape_id)
                {
                    shape_mut.fill = Some(initial_fill);
                }
                let cmd = UpdateShapeStyleCommand::new(
                    scene_id,
                    layer_id,
                    frame,
                    group_id,
                    shape_id,
                    final_fill,
                    existing_stroke,
                );
                history
                    .execute(Box::new(cmd), project)
                    .map_err(|e| e.to_string())?;
                Ok(true)
            }
            ActiveDrag::WidthEdit {
                group_id,
                shape_id,
                initial_stroke,
                ..
            } => {
                let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) else {
                    return Ok(false);
                };
                let Some(group) = find_group(elements, group_id) else {
                    return Ok(false);
                };
                let Some(shape) = group.shapes.iter().find(|s| s.id == shape_id) else {
                    return Ok(false);
                };
                let final_stroke = shape.stroke.clone();
                let existing_fill = shape.fill.clone();
                if final_stroke.as_ref() == Some(&initial_stroke) {
                    return Ok(false);
                }
                if let Some(elements_mut) =
                    active_elements_mut(project, scene_idx, layer_idx, frame)
                    && let Some(shape_mut) = find_shape_mut(elements_mut, group_id, shape_id)
                {
                    shape_mut.stroke = Some(initial_stroke);
                }
                let cmd = UpdateShapeStyleCommand::new(
                    scene_id,
                    layer_id,
                    frame,
                    group_id,
                    shape_id,
                    existing_fill,
                    final_stroke,
                );
                history
                    .execute(Box::new(cmd), project)
                    .map_err(|e| e.to_string())?;
                Ok(true)
            }
            ActiveDrag::Eraser { points } => {
                let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) else {
                    return Ok(false);
                };
                let mut groups = collect_groups(elements);
                if groups.is_empty() {
                    return Ok(false);
                }
                let eraser = EraserStroke::new(points, self.settings.eraser_radius);
                let report = erase_stroke_from_groups_with_selection(
                    &mut groups,
                    &eraser,
                    self.settings.eraser_mode,
                    &self.selected_ids,
                );
                if !report.changed() {
                    return Ok(false);
                }
                let mut new_elements: Vec<DisplayElement> = groups
                    .into_iter()
                    .map(DisplayElement::VectorObject)
                    .collect();
                for el in elements {
                    if !matches!(el, DisplayElement::VectorObject(_)) {
                        new_elements.push(el.clone());
                    }
                }
                let valid_ids: HashSet<ElementId> = new_elements.iter().map(|e| e.id()).collect();
                self.selected_ids.retain(|id| valid_ids.contains(id));

                let cmd =
                    ReplaceKeyframeElementsCommand::new(scene_id, layer_id, frame, new_elements);
                history
                    .execute(Box::new(cmd), project)
                    .map_err(|e| e.to_string())?;
                Ok(true)
            }
        }
    }

    /// Computes the contextual Stage cursor hint for the active tool at `world_pt`.
    pub fn hover_cursor_hint(
        &self,
        world_pt: Point,
        tol: f64,
        project: &Project,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> StageCursorHint {
        if self.is_dragging() {
            return match self.drag {
                Some(ActiveDrag::MoveElements { .. }) => StageCursorHint::Grabbing,
                Some(ActiveDrag::FreeTransform { handle, .. }) => match handle {
                    TransformHandle::TopLeft | TransformHandle::BottomRight => {
                        StageCursorHint::ResizeNwSe
                    }
                    TransformHandle::TopRight | TransformHandle::BottomLeft => {
                        StageCursorHint::ResizeNeSw
                    }
                    TransformHandle::TopCenter | TransformHandle::BottomCenter => {
                        StageCursorHint::ResizeVertical
                    }
                    TransformHandle::MidLeft | TransformHandle::MidRight => {
                        StageCursorHint::ResizeHorizontal
                    }
                    TransformHandle::SkewTop
                    | TransformHandle::SkewRight
                    | TransformHandle::SkewBottom
                    | TransformHandle::SkewLeft => StageCursorHint::Skew,
                    TransformHandle::Rotate => StageCursorHint::Rotate,
                    TransformHandle::Pivot => StageCursorHint::Crosshair,
                    TransformHandle::Body => StageCursorHint::Grabbing,
                },
                _ => StageCursorHint::Crosshair,
            };
        }

        let elements = active_elements(project, scene_idx, layer_idx, frame).unwrap_or(&[]);

        match self.active_tool {
            ToolKind::Selection => {
                if self.hovered_vertex.is_some() {
                    return StageCursorHint::MoveVertex;
                }
                if self.hovered_edge.is_some() {
                    return StageCursorHint::BendCurve;
                }
                if let Some(id) = self.hit_test_at(world_pt, tol, project, scene_idx, layer_idx, frame)
                    && self.selected_ids.contains(&id)
                {
                    return StageCursorHint::Move;
                }
                StageCursorHint::Default
            }
            ToolKind::Subselection => {
                if self.hovered_edge.is_some() {
                    StageCursorHint::BendCurve
                } else {
                    StageCursorHint::Default
                }
            }
            ToolKind::FreeTransform => {
                if self.selected_ids.len() > 1 {
                    if let Some(union_bbox) =
                        selection_world_bbox(project, scene_idx, layer_idx, frame, &self.selected_ids)
                    {
                        let c = union_bbox.center();
                        let tr = Transform2D {
                            x: c.x,
                            y: c.y,
                            pivot_x: c.x,
                            pivot_y: c.y,
                            ..Transform2D::IDENTITY
                        };
                        if let Some(h) = hit_test_transform_handles(tr, union_bbox, world_pt, tol) {
                            return transform_handle_cursor_hint(h);
                        }
                        if union_bbox.contains(world_pt) {
                            return StageCursorHint::Move;
                        }
                    }
                } else if let Some(primary_id) = self.selected_ids.first().copied()
                    && let Some(el) = elements.iter().find(|e| e.id() == primary_id)
                    && let Some(tr) = el.transform().copied()
                {
                    let local_bb = element_local_bbox(el, project);
                    if let Some(h) = hit_test_transform_handles(tr, local_bb, world_pt, tol) {
                        return transform_handle_cursor_hint(h);
                    }
                    if element_world_bbox(el, project).contains(world_pt) {
                        return StageCursorHint::Move;
                    }
                }
                StageCursorHint::Default
            }
            ToolKind::GradientTransform => {
                if let Some((_, _, fill, affine)) =
                    find_selected_gradient_shape(elements, &self.selected_ids)
                {
                    let gizmo = build_gradient_gizmo(&fill, affine);
                    if hit_test_gradient_handle(&gizmo, world_pt, tol * 1.4).is_some() {
                        return StageCursorHint::Grab;
                    }
                }
                StageCursorHint::Default
            }
            ToolKind::WidthTool => {
                let handles = collect_width_handles(elements, &self.selected_ids);
                for h in handles {
                    if h.left_world.distance(world_pt) <= tol * 1.4
                        || h.right_world.distance(world_pt) <= tol * 1.4
                        || h.spine_world.distance(world_pt) <= tol * 1.4
                    {
                        return StageCursorHint::Grab;
                    }
                }
                if self.hit_test_edge_at(world_pt, tol * 1.2, project, scene_idx, layer_idx, frame).is_some() {
                    return StageCursorHint::AddPoint;
                }
                StageCursorHint::Crosshair
            }
            ToolKind::Text => StageCursorHint::TextBeam,
            ToolKind::Pen
            | ToolKind::Pencil
            | ToolKind::Brush
            | ToolKind::Line
            | ToolKind::Oval
            | ToolKind::Rectangle
            | ToolKind::Polystar
            | ToolKind::Lasso
            | ToolKind::Eraser
            | ToolKind::Eyedropper
            | ToolKind::PaintBucket
            | ToolKind::InkBottle => StageCursorHint::Crosshair,
        }
    }

    /// Animate-style double-click on a Merge Drawing:
    /// - On a stroke-only shape: BFS-selects the full chain of connected Merge strokes.
    /// - On a filled shape: selects the fill plus all Merge strokes touching its boundary.
    pub fn select_merge_connected_at(
        &mut self,
        world_pt: Point,
        tol: f64,
        project: &Project,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> bool {
        let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) else {
            return false;
        };
        let Some(hit_id) = self.hit_test_at(world_pt, tol, project, scene_idx, layer_idx, frame)
        else {
            return false;
        };
        let Some(DisplayElement::VectorObject(hit_group)) =
            elements.iter().find(|e| e.id() == hit_id)
        else {
            return false;
        };
        if hit_group.is_drawing_object || hit_group.shapes.is_empty() {
            return false;
        }
        let hit_shape = &hit_group.shapes[0];
        let connect_tol = tol.max(3.5);

        let path_endpoints = |g: &VectorGroup| -> Vec<Point> {
            let mut pts = Vec::new();
            let aff = g.transform.to_affine();
            for s in &g.shapes {
                let bp = s.path.to_kurbo();
                if let Some(first) = bp.elements().first() {
                    match *first {
                        kurbo::PathEl::MoveTo(p) => pts.push(aff * p),
                        _ => {}
                    }
                }
                let mut last_pt: Option<Point> = None;
                for el in bp.elements() {
                    match *el {
                        kurbo::PathEl::MoveTo(p)
                        | kurbo::PathEl::LineTo(p)
                        | kurbo::PathEl::QuadTo(_, p)
                        | kurbo::PathEl::CurveTo(_, _, p) => last_pt = Some(aff * p),
                        kurbo::PathEl::ClosePath => {}
                    }
                }
                if let Some(lp) = last_pt {
                    pts.push(lp);
                }
            }
            pts
        };

        let sample_boundary = |g: &VectorGroup| -> Vec<Point> {
            let mut out = Vec::new();
            let aff = g.transform.to_affine();
            for s in &g.shapes {
                let mut bp = s.path.to_kurbo();
                bp.apply_affine(aff);
                kurbo::flatten(bp.elements().iter().copied(), 2.0, |el| match el {
                    kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => out.push(p),
                    kurbo::PathEl::QuadTo(_, p) | kurbo::PathEl::CurveTo(_, _, p) => out.push(p),
                    kurbo::PathEl::ClosePath => {}
                });
            }
            out
        };

        let merge_groups: Vec<&VectorGroup> = elements
            .iter()
            .filter_map(|e| match e {
                DisplayElement::VectorObject(g) if !g.is_drawing_object && !g.shapes.is_empty() => {
                    Some(g)
                }
                _ => None,
            })
            .collect();

        if hit_shape.fill.is_none() && hit_shape.stroke.is_some() {
            // BFS over connected stroke-only Merge shapes sharing endpoints within connect_tol.
            let stroke_groups: Vec<(&VectorGroup, Vec<Point>)> = merge_groups
                .into_iter()
                .filter(|g| g.shapes[0].fill.is_none() && g.shapes[0].stroke.is_some())
                .map(|g| (g, path_endpoints(g)))
                .collect();

            let mut visited = std::collections::HashSet::new();
            let mut queue = std::collections::VecDeque::new();
            visited.insert(hit_id);
            queue.push_back(hit_id);

            while let Some(cur_id) = queue.pop_front() {
                let Some((_, cur_pts)) = stroke_groups.iter().find(|(g, _)| g.id == cur_id) else {
                    continue;
                };
                for (cand_g, cand_pts) in &stroke_groups {
                    if visited.contains(&cand_g.id) {
                        continue;
                    }
                    let connected = cur_pts
                        .iter()
                        .any(|a| cand_pts.iter().any(|b| a.distance(*b) <= connect_tol));
                    if connected {
                        visited.insert(cand_g.id);
                        queue.push_back(cand_g.id);
                    }
                }
            }
            self.selected_ids = stroke_groups
                .iter()
                .filter(|(g, _)| visited.contains(&g.id))
                .map(|(g, _)| g.id)
                .collect();
            true
        } else if hit_shape.fill.is_some() {
            let boundary = sample_boundary(hit_group);
            let mut selected = vec![hit_id];
            for g in merge_groups {
                if g.id == hit_id {
                    continue;
                }
                if g.shapes[0].fill.is_none() && g.shapes[0].stroke.is_some() {
                    let pts = sample_boundary(g);
                    let touches = pts
                        .iter()
                        .any(|p| boundary.iter().any(|b| p.distance(*b) <= connect_tol));
                    if touches {
                        selected.push(g.id);
                    }
                }
            }
            self.selected_ids = selected;
            true
        } else {
            false
        }
    }

    /// Computes live overlay geometry (selection bounds, pivots, handles, live stroke preview).
    pub fn build_overlay(
        &self,
        project: &Project,
        scene_idx: usize,
        layer_idx: usize,
        frame: u32,
    ) -> ToolOverlayData {
        let mut overlay = ToolOverlayData {
            hovered_edge: self.hovered_edge,
            hovered_vertex: self.hovered_vertex,
            pen_hover_cue: self.pen_hover_cue,
            selected_nodes: self.selected_nodes.clone(),
            live_smart_guides: self.live_smart_guides.clone(),
            ..ToolOverlayData::default()
        };

        let elements = active_elements(project, scene_idx, layer_idx, frame).unwrap_or(&[]);

        if !self.selected_ids.is_empty() {
            for el in elements {
                if !self.selected_ids.contains(&el.id()) {
                    continue;
                }
                if let DisplayElement::VectorObject(group) = el
                    && !group.is_drawing_object
                    && group.shapes.len() == 1
                {
                    let shape = &group.shapes[0];
                    let mut wp = shape.path.to_kurbo();
                    wp.apply_affine(group.transform.to_affine());
                    if shape.fill.is_some() {
                        overlay.merge_selected_fills.push(wp.clone());
                    }
                    if shape.stroke.is_some() {
                        overlay.merge_selected_strokes.push(wp);
                    }
                    continue;
                }
                overlay
                    .selection_bounds
                    .push(element_world_bbox(el, project));
            }
        }

        if self.active_tool == ToolKind::Subselection {
            overlay.subselection_nodes = collect_subselection_nodes(elements, &self.selected_ids);
            overlay.subselection_line_midpoints =
                collect_subselection_line_midpoints(elements, &self.selected_ids);
        }

        if self.active_tool == ToolKind::GradientTransform
            && let Some((_, _, fill, affine)) =
                find_selected_gradient_shape(elements, &self.selected_ids)
        {
            overlay.gradient_gizmo = Some(build_gradient_gizmo(&fill, affine));
        }

        if self.active_tool == ToolKind::WidthTool {
            overlay.width_handles = collect_width_handles(elements, &self.selected_ids);
        }

        if let Some(seg_ref) = self.selected_segment
            && self.selected_ids.contains(&seg_ref.group_id)
            && let Some(group) = find_group(elements, seg_ref.group_id)
            && let Some(shape) = group.shapes.iter().find(|s| s.id == seg_ref.shape_id)
            && let Some(seg) = shape.path.to_kurbo().segments().nth(seg_ref.segment_index)
        {
            let mut seg_path = BezPath::new();
            match seg {
                kurbo::PathSeg::Line(l) => {
                    seg_path.move_to(l.p0);
                    seg_path.line_to(l.p1);
                }
                kurbo::PathSeg::Quad(q) => {
                    seg_path.move_to(q.p0);
                    seg_path.quad_to(q.p1, q.p2);
                }
                kurbo::PathSeg::Cubic(c) => {
                    seg_path.move_to(c.p0);
                    seg_path.curve_to(c.p1, c.p2, c.p3);
                }
            }
            seg_path.apply_affine(group.transform.to_affine());
            overlay.selected_segment_path = Some(seg_path);
        }

        if self.active_tool == ToolKind::Subselection || self.selected_segment.is_some() {
            for el in elements {
                let DisplayElement::VectorObject(group) = el else {
                    continue;
                };
                if !self.selected_ids.contains(&group.id) {
                    continue;
                }
                let affine = group.transform.to_affine();
                for shape in &group.shapes {
                    let Some(stroke) = &shape.stroke else {
                        continue;
                    };
                    if stroke.segment_colors.is_empty() {
                        continue;
                    }
                    let kurbo_path = shape.path.to_kurbo();
                    for (idx, seg) in kurbo_path.segments().enumerate() {
                        let resolved = stroke
                            .color_for_segment(idx)
                            .resolve(&project.library.swatches);
                        if resolved.a == 0 {
                            let mut seg_path = BezPath::new();
                            match seg {
                                kurbo::PathSeg::Line(l) => {
                                    seg_path.move_to(l.p0);
                                    seg_path.line_to(l.p1);
                                }
                                kurbo::PathSeg::Quad(q) => {
                                    seg_path.move_to(q.p0);
                                    seg_path.quad_to(q.p1, q.p2);
                                }
                                kurbo::PathSeg::Cubic(c) => {
                                    seg_path.move_to(c.p0);
                                    seg_path.curve_to(c.p1, c.p2, c.p3);
                                }
                            }
                            seg_path.apply_affine(affine);
                            overlay.transparent_segment_paths.push(seg_path);
                        }
                    }
                }
            }
        }

        if self.active_tool == ToolKind::FreeTransform {
            if self.selected_ids.len() > 1 {
                if let Some(union_bbox) =
                    selection_world_bbox(project, scene_idx, layer_idx, frame, &self.selected_ids)
                {
                    let c = union_bbox.center();
                    let tr = Transform2D {
                        x: c.x,
                        y: c.y,
                        pivot_x: c.x,
                        pivot_y: c.y,
                        ..Transform2D::IDENTITY
                    };
                    let mut ov = build_free_transform_overlay(ElementId::new(), tr, union_bbox);
                    ov.envelope_mode = false;
                    overlay.free_transform = Some(ov);
                }
            } else if let Some(primary_id) = self.selected_ids.first().copied()
                && let Some(el) = elements.iter().find(|e| e.id() == primary_id)
                && let Some(transform) = el.transform().copied()
            {
                let mut ov = build_free_transform_overlay(
                    primary_id,
                    transform,
                    element_local_bbox(el, project),
                );
                ov.envelope_mode = self.settings.free_transform_mode == FreeTransformMode::Envelope
                    && matches!(el, DisplayElement::VectorObject(_));
                overlay.free_transform = Some(ov);
            }
        }

        if let Some(ref poly) = self.active_polyline {
            let mut pts = poly.points.clone();
            if let Some(&last) = poly.points.last()
                && (poly.cursor_world.distance(last) > 0.5 || poly.snap_to_close)
            {
                pts.push(poly.cursor_world);
            }
            overlay.live_polyline_points = pts;
            if poly.snap_to_close {
                overlay.live_polyline_close_snap = Some(poly.points[0]);
            }
        }

        if let Some(ref pen) = self.active_pen {
            overlay.live_pen_nodes = pen
                .nodes
                .iter()
                .map(|n| (n.anchor, n.handle_in, n.handle_out))
                .collect();
            if pen.snap_to_close && !pen.nodes.is_empty() {
                overlay.live_pen_close_snap = Some(pen.nodes[0].anchor);
            }
            if pen.nodes.len() >= 1 {
                let mut preview_nodes = pen.nodes.clone();
                if !pen.snap_to_close {
                    preview_nodes.push(PenNode {
                        anchor: pen.cursor_world,
                        handle_in: None,
                        handle_out: None,
                    });
                }
                overlay.live_preview_path = Some(build_pen_bezpath(
                    &preview_nodes,
                    pen.snap_to_close && pen.nodes.len() >= 2,
                ));
                overlay.live_preview_filled = false;
            }
        }

        if let Some(ref pts) = self.active_poly_lasso {
            overlay.live_lasso_points = pts.clone();
        }

        if let Some(drag) = &self.drag {
            match drag {
                ActiveDrag::Marquee {
                    start_world,
                    current_world,
                }
                | ActiveDrag::NodeMarquee {
                    start_world,
                    current_world,
                } => {
                    overlay.marquee_rect = Some(Rect::from_points(*start_world, *current_world));
                }
                ActiveDrag::Lasso { points } => {
                    overlay.live_lasso_points = points.clone();
                }
                ActiveDrag::Pencil {
                    stabilizer,
                    start_world,
                    last_raw,
                    sample_count,
                } => {
                    let pts = stabilizer.points().to_vec();
                    if self.settings.auto_close_pencil
                        && *sample_count >= 4
                        && start_world.distance(*last_raw) <= self.settings.pencil_close_distance
                    {
                        overlay.live_pencil_close_snap = Some(*start_world);
                    }
                    overlay.live_stroke_points = pts;
                }
                ActiveDrag::Brush {
                    stabilizer,
                    effective_config,
                    ..
                } => {
                    let contour = expand_brush_stroke(stabilizer.samples(), effective_config);
                    if !contour.elements().is_empty() {
                        overlay.live_preview_path = Some(contour);
                        overlay.live_preview_filled = true;
                    }
                }
                ActiveDrag::Primitive {
                    kind,
                    start_world,
                    current_world,
                    shift,
                } => {
                    if let Ok((path, is_line)) = build_primitive_path(
                        *kind,
                        *start_world,
                        *current_world,
                        *shift,
                        &self.settings,
                    ) {
                        overlay.live_preview_path = Some(path);
                        overlay.live_preview_filled = !is_line && self.settings.use_fill;
                    }
                }
                ActiveDrag::Eraser { points } => {
                    overlay.live_eraser_points = points.clone();
                    overlay.live_eraser_radius = self.settings.eraser_radius;
                }
                ActiveDrag::SubselectNode {
                    weld_target: Some(wt),
                    ..
                } => {
                    overlay.live_weld_snap = Some(wt.world_pos);
                }
                _ => {}
            }
        }

        overlay
    }
}

fn restore_drag_initial(
    drag: ActiveDrag,
    project: &mut Project,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
) {
    match drag {
        ActiveDrag::MoveElements { initial, .. } => {
            if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame) {
                for (id, init_t) in initial {
                    if let Some(el) = elements.iter_mut().find(|e| e.id() == id)
                        && let Some(t) = el.transform_mut()
                    {
                        *t = init_t;
                    }
                }
            }
        }
        ActiveDrag::BendCurve {
            group_id,
            shape_id,
            original_local_path,
            ..
        } => {
            if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                && let Some(shape) = find_shape_mut(elements, group_id, shape_id)
            {
                shape.path = SerializableBezPath::from(&original_local_path);
            }
        }
        ActiveDrag::SubselectNode {
            target,
            initial_elements,
            ..
        } => {
            if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                && let Some(shape) = find_shape_mut(elements, target.group_id, target.shape_id)
            {
                shape.path.elements = initial_elements;
            }
        }
        ActiveDrag::FreeTransform {
            element_id,
            initial,
            ..
        } => {
            if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                && let Some(el) = elements.iter_mut().find(|e| e.id() == element_id)
                && let Some(t) = el.transform_mut()
            {
                *t = initial;
            }
        }
        ActiveDrag::FreeTransformMulti { initials, .. } => {
            if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame) {
                for (id, init_t) in initials {
                    if let Some(el) = elements.iter_mut().find(|e| e.id() == id)
                        && let Some(t) = el.transform_mut()
                    {
                        *t = init_t;
                    }
                }
            }
        }
        ActiveDrag::EnvelopeWarp {
            group_id,
            initial_shapes,
            ..
        } => {
            if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                && let Some(DisplayElement::VectorObject(g)) =
                    elements.iter_mut().find(|e| e.id() == group_id)
            {
                g.shapes = initial_shapes;
            }
        }
        ActiveDrag::GradientTransform {
            group_id,
            shape_id,
            initial_fill,
            ..
        } => {
            if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                && let Some(shape) = find_shape_mut(elements, group_id, shape_id)
            {
                shape.fill = Some(initial_fill);
            }
        }
        ActiveDrag::WidthEdit {
            group_id,
            shape_id,
            initial_stroke,
            ..
        } => {
            if let Some(elements) = active_elements_mut(project, scene_idx, layer_idx, frame)
                && let Some(shape) = find_shape_mut(elements, group_id, shape_id)
            {
                shape.stroke = Some(initial_stroke);
            }
        }
        _ => {}
    }
}

fn find_selected_gradient_shape(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
) -> Option<(ElementId, ElementId, FillStyle, Affine)> {
    for el in elements {
        let DisplayElement::VectorObject(group) = el else {
            continue;
        };
        if !selected_ids.contains(&group.id) {
            continue;
        }
        for shape in &group.shapes {
            if matches!(
                shape.fill,
                Some(FillStyle::LinearGradient { .. } | FillStyle::RadialGradient { .. })
            ) {
                return Some((
                    group.id,
                    shape.id,
                    shape.fill.clone().unwrap(),
                    group.transform.to_affine(),
                ));
            }
        }
    }
    None
}

fn build_gradient_gizmo(fill: &FillStyle, affine: Affine) -> GradientGizmoOverlay {
    match fill {
        FillStyle::LinearGradient { start, end, .. } => GradientGizmoOverlay {
            is_radial: false,
            start_world: affine * Point::new(start[0], start[1]),
            end_world: affine * Point::new(end[0], end[1]),
            radius_world: None,
            focal_world: None,
        },
        FillStyle::RadialGradient {
            center,
            radius,
            focal_point,
            ..
        } => {
            let c = Point::new(center[0], center[1]);
            let r_pt = Point::new(center[0] + *radius, center[1]);
            GradientGizmoOverlay {
                is_radial: true,
                start_world: affine * c,
                end_world: affine * r_pt,
                radius_world: Some(affine * r_pt),
                focal_world: focal_point.map(|f| affine * Point::new(f[0], f[1])),
            }
        }
        FillStyle::Solid(_) => GradientGizmoOverlay {
            is_radial: false,
            start_world: affine * Point::ZERO,
            end_world: affine * Point::new(100.0, 0.0),
            radius_world: None,
            focal_world: None,
        },
    }
}

fn hit_test_gradient_handle(
    gizmo: &GradientGizmoOverlay,
    world_pt: Point,
    tol: f64,
) -> Option<GradientHandleKind> {
    if gizmo.is_radial {
        if let Some(fp) = gizmo.focal_world
            && fp.distance(world_pt) <= tol
        {
            return Some(GradientHandleKind::Focal);
        }
        if let Some(rp) = gizmo.radius_world
            && rp.distance(world_pt) <= tol
        {
            return Some(GradientHandleKind::Radius);
        }
        if gizmo.start_world.distance(world_pt) <= tol {
            return Some(GradientHandleKind::Center);
        }
        None
    } else if gizmo.start_world.distance(world_pt) <= tol {
        Some(GradientHandleKind::Start)
    } else if gizmo.end_world.distance(world_pt) <= tol {
        Some(GradientHandleKind::End)
    } else {
        None
    }
}

fn apply_gradient_handle_drag(
    initial: &FillStyle,
    handle: GradientHandleKind,
    local_pt: Point,
) -> FillStyle {
    match initial {
        FillStyle::LinearGradient {
            start,
            end,
            stops,
            extend,
        } => {
            let (mut s, mut e) = (*start, *end);
            match handle {
                GradientHandleKind::Start => s = [local_pt.x, local_pt.y],
                GradientHandleKind::End => e = [local_pt.x, local_pt.y],
                _ => {}
            }
            FillStyle::LinearGradient {
                start: s,
                end: e,
                stops: stops.clone(),
                extend: *extend,
            }
        }
        FillStyle::RadialGradient {
            center,
            radius,
            focal_point,
            stops,
            extend,
        } => {
            let mut c = *center;
            let mut r = *radius;
            let mut f = *focal_point;
            match handle {
                GradientHandleKind::Center => {
                    let dx = local_pt.x - c[0];
                    let dy = local_pt.y - c[1];
                    c = [local_pt.x, local_pt.y];
                    if let Some(fp) = f {
                        f = Some([fp[0] + dx, fp[1] + dy]);
                    }
                }
                GradientHandleKind::Radius => {
                    r = Point::new(c[0], c[1]).distance(local_pt).max(2.0);
                }
                GradientHandleKind::Focal => {
                    f = Some([local_pt.x, local_pt.y]);
                }
                _ => {}
            }
            FillStyle::RadialGradient {
                center: c,
                radius: r,
                focal_point: f,
                stops: stops.clone(),
                extend: *extend,
            }
        }
        other => other.clone(),
    }
}

fn sample_width_profile_app(profile: &[StrokeWidthPoint], t: f64) -> (f64, f64) {
    if profile.is_empty() {
        return (1.0, 1.0);
    }
    let t = t.clamp(0.0, 1.0);
    if t <= profile[0].t {
        return (profile[0].left_ratio, profile[0].right_ratio);
    }
    let last = profile[profile.len() - 1];
    if t >= last.t {
        return (last.left_ratio, last.right_ratio);
    }
    for pair in profile.windows(2) {
        let a = pair[0];
        let b = pair[1];
        if t >= a.t && t <= b.t {
            let span = b.t - a.t;
            if span <= 1e-9 {
                return (b.left_ratio, b.right_ratio);
            }
            let u = ((t - a.t) / span).clamp(0.0, 1.0);
            let s = u * u * (3.0 - 2.0 * u);
            return (
                a.left_ratio + (b.left_ratio - a.left_ratio) * s,
                a.right_ratio + (b.right_ratio - a.right_ratio) * s,
            );
        }
    }
    (last.left_ratio, last.right_ratio)
}

fn flatten_first_subpath(path: &BezPath) -> (Vec<Point>, bool) {
    let mut pts: Vec<Point> = Vec::new();
    let mut closed = false;
    kurbo::flatten(path.elements().iter().copied(), 0.5, |el| match el {
        PathEl::MoveTo(p) => {
            if pts.is_empty() {
                pts.push(p);
            }
        }
        PathEl::LineTo(p) => {
            if pts.last().is_none_or(|prev| prev.distance(p) > 1e-4) {
                pts.push(p);
            }
        }
        PathEl::ClosePath => closed = true,
        _ => {}
    });
    if closed && pts.len() >= 2 && pts[0].distance(pts[pts.len() - 1]) <= 1e-4 {
        pts.pop();
    }
    (pts, closed)
}

fn sample_path_at_t(path: &BezPath, t: f64) -> Option<(Point, Vec2)> {
    let (pts, closed) = flatten_first_subpath(path);
    let n = pts.len();
    if n < 2 {
        return None;
    }
    let seg_count = if closed { n } else { n - 1 };
    let mut cum = vec![0.0; seg_count + 1];
    for i in 0..seg_count {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        cum[i + 1] = cum[i] + a.distance(b);
    }
    let total = cum[seg_count];
    if total <= 1e-6 {
        return None;
    }
    let target = t.clamp(0.0, 1.0) * total;
    for i in 0..seg_count {
        if target <= cum[i + 1] || i + 1 == seg_count {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            let seg_len = (cum[i + 1] - cum[i]).max(1e-9);
            let frac = ((target - cum[i]) / seg_len).clamp(0.0, 1.0);
            let p = a.lerp(b, frac);
            let dir = b - a;
            let len = dir.hypot();
            let tan = if len > 1e-9 {
                dir / len
            } else {
                Vec2::new(1.0, 0.0)
            };
            return Some((p, Vec2::new(-tan.y, tan.x)));
        }
    }
    None
}

fn nearest_point_on_path_with_t(path: &BezPath, local_pt: Point) -> Option<(f64, Point, Vec2, f64)> {
    let (pts, closed) = flatten_first_subpath(path);
    let n = pts.len();
    if n < 2 {
        return None;
    }
    let seg_count = if closed { n } else { n - 1 };
    let mut cum = vec![0.0; seg_count + 1];
    for i in 0..seg_count {
        cum[i + 1] = cum[i] + pts[i].distance(pts[(i + 1) % n]);
    }
    let total = cum[seg_count];
    if total <= 1e-6 {
        return None;
    }
    let mut best: Option<(f64, f64, Point, Vec2)> = None;
    for i in 0..seg_count {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        let ab = b - a;
        let ab_len2 = ab.hypot2();
        let frac = if ab_len2 > 1e-9 {
            ((local_pt - a).dot(ab) / ab_len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let proj = a + ab * frac;
        let dist = proj.distance(local_pt);
        if best.is_none_or(|b| dist < b.0) {
            let len = ab_len2.sqrt();
            let tan = if len > 1e-9 {
                ab / len
            } else {
                Vec2::new(1.0, 0.0)
            };
            let t = ((cum[i] + (cum[i + 1] - cum[i]) * frac) / total).clamp(0.0, 1.0);
            best = Some((dist, t, proj, Vec2::new(-tan.y, tan.x)));
        }
    }
    best.map(|(dist, t, p, normal)| (t, p, normal, dist))
}

fn collect_width_handles(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
) -> Vec<WidthHandleOverlay> {
    let mut out = Vec::new();
    for el in elements {
        let DisplayElement::VectorObject(group) = el else {
            continue;
        };
        if !selected_ids.contains(&group.id) {
            continue;
        }
        let affine = group.transform.to_affine();
        for shape in &group.shapes {
            let Some(stroke) = &shape.stroke else {
                continue;
            };
            if stroke.width <= 0.0 {
                continue;
            }
            let kurbo_path = shape.path.to_kurbo();
            let half = stroke.width * 0.5;
            if stroke.width_profile.is_empty() {
                for &t in &[0.0, 0.5, 1.0] {
                    if let Some((spine, normal)) = sample_path_at_t(&kurbo_path, t) {
                        out.push(WidthHandleOverlay {
                            t,
                            spine_world: affine * spine,
                            left_world: affine * (spine + normal * half),
                            right_world: affine * (spine - normal * half),
                            group_id: group.id,
                            shape_id: shape.id,
                        });
                    }
                }
            } else {
                for pt in &stroke.width_profile {
                    if let Some((spine, normal)) = sample_path_at_t(&kurbo_path, pt.t) {
                        out.push(WidthHandleOverlay {
                            t: pt.t,
                            spine_world: affine * spine,
                            left_world: affine * (spine + normal * (half * pt.left_ratio)),
                            right_world: affine * (spine - normal * (half * pt.right_ratio)),
                            group_id: group.id,
                            shape_id: shape.id,
                        });
                    }
                }
            }
        }
    }
    out
}

fn layer_ids(
    project: &Project,
    scene_idx: usize,
    layer_idx: usize,
) -> Option<(SceneId, LayerId, bool)> {
    let scene = project.scenes.get(scene_idx)?;
    let layer = scene.timeline.layers.get(layer_idx)?;
    Some((scene.id, layer.id, layer.locked))
}

fn active_elements(
    project: &Project,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
) -> Option<&[DisplayElement]> {
    let scene = project.scenes.get(scene_idx)?;
    let layer = scene.timeline.layers.get(layer_idx)?;
    let (_, kf) = layer.keyframe_at(frame)?;
    kf.content.as_vector()
}

fn active_elements_mut(
    project: &mut Project,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
) -> Option<&mut Vec<DisplayElement>> {
    let scene = project.scenes.get_mut(scene_idx)?;
    let layer = scene.timeline.layers.get_mut(layer_idx)?;
    let (_, kf) = layer.keyframe_at_mut(frame)?;
    kf.content.as_vector_mut()
}

fn collect_groups(elements: &[DisplayElement]) -> Vec<VectorGroup> {
    elements
        .iter()
        .filter_map(|el| match el {
            DisplayElement::VectorObject(g) => Some(g.clone()),
            _ => None,
        })
        .collect()
}

fn find_group(elements: &[DisplayElement], group_id: ElementId) -> Option<&VectorGroup> {
    elements.iter().find_map(|el| match el {
        DisplayElement::VectorObject(g) if g.id == group_id => Some(g),
        _ => None,
    })
}

fn find_shape<'a>(
    elements: &'a [DisplayElement],
    group_id: ElementId,
    shape_id: ElementId,
) -> Option<&'a VectorShape> {
    find_group(elements, group_id)?
        .shapes
        .iter()
        .find(|s| s.id == shape_id)
}

fn find_shape_mut<'a>(
    elements: &'a mut [DisplayElement],
    group_id: ElementId,
    shape_id: ElementId,
) -> Option<&'a mut VectorShape> {
    for el in elements {
        if let DisplayElement::VectorObject(g) = el
            && g.id == group_id
        {
            return g.shapes.iter_mut().find(|s| s.id == shape_id);
        }
    }
    None
}

fn linear_only(affine: Affine) -> Affine {
    let c = affine.as_coeffs();
    Affine::new([c[0], c[1], c[2], c[3], 0.0, 0.0])
}

fn max_affine_scale(affine: Affine) -> f64 {
    let c = affine.as_coeffs();
    let sx = c[0].hypot(c[1]);
    let sy = c[2].hypot(c[3]);
    sx.max(sy)
}

fn nearest_edge_with_stroke_tolerance(
    index: &SpatialIndex,
    groups: &[VectorGroup],
    world_pt: Point,
    tolerance_world: f64,
) -> Option<EdgeHit> {
    let edge = index.nearest_edge(world_pt, f64::INFINITY)?;
    let stroke_half_width = groups
        .iter()
        .find(|g| g.id == edge.group_id)
        .and_then(|g| {
            let s = g.shapes.iter().find(|s| s.id == edge.shape_id)?;
            let w = s.stroke.as_ref()?.width.max(0.0);
            Some(0.5 * w * max_affine_scale(g.transform.to_affine()))
        })
        .unwrap_or(0.0);
    if edge.distance <= tolerance_world + stroke_half_width {
        Some(edge)
    } else {
        None
    }
}

fn collect_subselection_line_midpoints(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
) -> Vec<Point> {
    let mut midpoints = Vec::new();
    for el in elements {
        let DisplayElement::VectorObject(group) = el else {
            continue;
        };
        if !selected_ids.is_empty() && !selected_ids.contains(&group.id) {
            continue;
        }
        let affine = group.transform.to_affine();
        for shape in &group.shapes {
            let mut subpath_start = Point::ZERO;
            let mut cur = Point::ZERO;
            for path_el in &shape.path.elements {
                match *path_el {
                    PathElement::MoveTo([x, y]) => {
                        let p = Point::new(x, y);
                        subpath_start = p;
                        cur = p;
                    }
                    PathElement::LineTo([x, y]) => {
                        let p = Point::new(x, y);
                        if cur.distance(p) > 1e-4 {
                            midpoints.push(affine * cur.midpoint(p));
                        }
                        cur = p;
                    }
                    PathElement::QuadTo(_, [x, y]) | PathElement::CurveTo(_, _, [x, y]) => {
                        cur = Point::new(x, y);
                    }
                    PathElement::ClosePath => {
                        if cur.distance(subpath_start) > 1e-4 {
                            midpoints.push(affine * cur.midpoint(subpath_start));
                        }
                        cur = subpath_start;
                    }
                }
            }
        }
    }
    midpoints
}

fn hit_test_any_element(
    elements: &[DisplayElement],
    index: &SpatialIndex,
    project: &Project,
    world_pt: Point,
    tolerance_world: f64,
) -> Option<ElementId> {
    if let Some(hit) = index.hit_test_point(world_pt, tolerance_world).first() {
        return Some(hit.group_id);
    }
    for el in elements.iter().rev() {
        if !matches!(el, DisplayElement::VectorObject(_))
            && element_world_bbox(el, project)
                .inflate(tolerance_world, tolerance_world)
                .contains(world_pt)
        {
            return Some(el.id());
        }
    }
    None
}

fn is_bendable_in_selection(el: &DisplayElement, selected_ids: &[ElementId]) -> bool {
    matches!(el, DisplayElement::VectorObject(g) if g.shapes.len() == 1 && !selected_ids.contains(&g.id))
}

fn hit_test_selected_elements(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
    project: &Project,
    world_pt: Point,
    tolerance_world: f64,
) -> Option<ElementId> {
    let selected_groups: Vec<VectorGroup> = elements
        .iter()
        .filter(|el| selected_ids.contains(&el.id()))
        .filter_map(|el| match el {
            DisplayElement::VectorObject(g) => Some(g.clone()),
            _ => None,
        })
        .collect();
    if !selected_groups.is_empty() {
        let index = SpatialIndex::build(&selected_groups);
        if let Some(hit) = index.hit_test_point(world_pt, tolerance_world).first() {
            return Some(hit.group_id);
        }
    }
    for el in elements.iter().rev() {
        if selected_ids.contains(&el.id())
            && !matches!(el, DisplayElement::VectorObject(_))
            && element_world_bbox(el, project)
                .inflate(tolerance_world, tolerance_world)
                .contains(world_pt)
        {
            return Some(el.id());
        }
    }
    None
}

fn selection_and_other_bboxes(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
    project: &Project,
) -> (Option<Rect>, Vec<Rect>) {
    let mut sel_bb: Option<Rect> = None;
    let mut others = Vec::new();
    for el in elements {
        let bb = element_world_bbox(el, project);
        if selected_ids.contains(&el.id()) {
            sel_bb = Some(match sel_bb {
                Some(prev) => prev.union(bb),
                None => bb,
            });
        } else {
            others.push(bb);
        }
    }
    (sel_bb, others)
}

/// Computes local-space bounding box for an element (used for Free Transform & selection bounds).
/// Resolves actual geometry bounds for `SymbolInstance` (recursively with cycle guard) and
/// `BitmapInstance` dimensions from `project.library`.
pub fn element_local_bbox(el: &DisplayElement, project: &Project) -> Rect {
    let mut visited = HashSet::new();
    element_local_bbox_inner(el, project, &mut visited)
}

fn element_local_bbox_inner(
    el: &DisplayElement,
    project: &Project,
    visited: &mut HashSet<SymbolId>,
) -> Rect {
    match el {
        DisplayElement::VectorObject(g) => {
            let mut acc: Option<Rect> = None;
            for shape in &g.shapes {
                let bb = shape.path.to_kurbo().bounding_box();
                acc = Some(match acc {
                    Some(prev) => prev.union(bb),
                    None => bb,
                });
            }
            acc.unwrap_or_else(|| Rect::new(-24.0, -24.0, 24.0, 24.0))
        }
        DisplayElement::SymbolInstance(inst) => {
            let sym_frame = match inst.playback {
                SymbolPlayback::SingleFrame { frame } => frame,
                SymbolPlayback::Loop | SymbolPlayback::PlayOnce => inst.first_frame,
            };
            symbol_local_bbox_inner(inst.symbol_id, sym_frame, project, visited)
                .unwrap_or_else(|| Rect::new(-32.0, -32.0, 32.0, 32.0))
        }
        DisplayElement::BitmapInstance(bmp) => project
            .library
            .bitmap_assets
            .get(&bmp.asset_id)
            .map(|m| Rect::new(0.0, 0.0, f64::from(m.width), f64::from(m.height)))
            .unwrap_or_else(|| Rect::new(-64.0, -64.0, 64.0, 64.0)),
        DisplayElement::Text(t) => text_local_bbox(t),
        DisplayElement::PlanarCanvas(planar) => {
            let mut acc: Option<Rect> = None;
            for shape in planar.faces.iter().chain(planar.edges.iter()) {
                let bb = shape.path.to_kurbo().bounding_box();
                acc = Some(match acc {
                    Some(prev) => prev.union(bb),
                    None => bb,
                });
            }
            acc.unwrap_or_else(|| Rect::new(0.0, 0.0, 100.0, 100.0))
        }
    }
}

fn symbol_local_bbox_inner(
    symbol_id: SymbolId,
    frame: u32,
    project: &Project,
    visited: &mut HashSet<SymbolId>,
) -> Option<Rect> {
    if !visited.insert(symbol_id) {
        return None;
    }
    let symbol = project.library.symbols.get(&symbol_id)?;
    let mut acc: Option<Rect> = None;
    for layer in &symbol.timeline.layers {
        if !layer.visible
            || matches!(
                layer.kind,
                celaryr_model::timeline::LayerKind::Audio | celaryr_model::timeline::LayerKind::Folder
            )
        {
            continue;
        }
        let Some((_, kf)) = layer.keyframe_at(frame).or_else(|| layer.keyframe_at(0)) else {
            continue;
        };
        let Some(els) = kf.content.as_vector() else {
            continue;
        };
        for child in els {
            let child_bb = element_world_bbox_inner(child, project, visited);
            acc = Some(match acc {
                Some(prev) => prev.union(child_bb),
                None => child_bb,
            });
        }
    }
    visited.remove(&symbol_id);
    acc
}

/// Computes world-space axis-aligned bounding box for an element.
pub fn element_world_bbox(el: &DisplayElement, project: &Project) -> Rect {
    let mut visited = HashSet::new();
    element_world_bbox_inner(el, project, &mut visited)
}

fn element_world_bbox_inner(
    el: &DisplayElement,
    project: &Project,
    visited: &mut HashSet<SymbolId>,
) -> Rect {
    let local = element_local_bbox_inner(el, project, visited);
    let affine = el
        .transform()
        .map(|t| t.to_affine())
        .unwrap_or(Affine::IDENTITY);
    let corners = [
        affine * Point::new(local.x0, local.y0),
        affine * Point::new(local.x1, local.y0),
        affine * Point::new(local.x1, local.y1),
        affine * Point::new(local.x0, local.y1),
    ];
    let mut bb = Rect::from_points(corners[0], corners[2]);
    for &p in &corners {
        bb = bb.union_pt(p);
    }
    bb
}

/// Computes the union world bounding box of all currently selected elements on the active layer.
pub fn selection_world_bbox(
    project: &Project,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
    selected_ids: &[ElementId],
) -> Option<Rect> {
    let elements = active_elements(project, scene_idx, layer_idx, frame)?;
    let mut acc: Option<Rect> = None;
    for el in elements {
        if selected_ids.contains(&el.id()) {
            let bb = element_world_bbox(el, project);
            acc = Some(match acc {
                Some(prev) => prev.union(bb),
                None => bb,
            });
        }
    }
    acc
}

fn build_free_transform_overlay(
    _element_id: ElementId,
    transform: Transform2D,
    local_bbox: Rect,
) -> FreeTransformOverlay {
    let affine = transform.to_affine();
    let tl = affine * Point::new(local_bbox.x0, local_bbox.y0);
    let tr = affine * Point::new(local_bbox.x1, local_bbox.y0);
    let br = affine * Point::new(local_bbox.x1, local_bbox.y1);
    let bl = affine * Point::new(local_bbox.x0, local_bbox.y1);

    let tc = tl.midpoint(tr);
    let mr = tr.midpoint(br);
    let bc = br.midpoint(bl);
    let ml = bl.midpoint(tl);

    let pivot_world = affine * Point::new(transform.pivot_x, transform.pivot_y);
    let up_dir = (tc - bc).normalize();
    let rotate_handle_world = if up_dir.x.is_finite() && up_dir.y.is_finite() {
        tc + up_dir * 24.0
    } else {
        tc + Vec2::new(0.0, -24.0)
    };

    FreeTransformOverlay {
        corners_world: [tl, tr, br, bl],
        edge_mids_world: [tc, mr, bc, ml],
        pivot_world,
        rotate_handle_world,
        envelope_mode: false,
    }
}

fn dist_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let len2 = ab.hypot2();
    if len2 <= 1e-9 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn apply_affine_to_transform_2d(init: Transform2D, delta_world: Affine) -> Transform2D {
    let composed = delta_world * init.to_affine();
    let coeffs = composed.as_coeffs();
    let (a, b, c, d, tx, ty) = (coeffs[0], coeffs[1], coeffs[2], coeffs[3], coeffs[4], coeffs[5]);
    let pivot = Point::new(init.pivot_x, init.pivot_y);
    let rotation = b.atan2(a);
    let (sin_r, cos_r) = (-rotation).sin_cos();
    let ra = cos_r * a - sin_r * b;
    let rb = sin_r * a + cos_r * b;
    let rc = cos_r * c - sin_r * d;
    let rd = sin_r * c + cos_r * d;
    let _ = rb;
    let scale_x = if ra.abs() > 1e-4 { ra } else { init.scale_x };
    let scale_y = if rd.abs() > 1e-4 { rd } else { init.scale_y };
    let skew_x = if scale_y.abs() > 1e-4 {
        (rc / scale_y).clamp(-4.0, 4.0)
    } else {
        init.skew_x
    };
    let mut out = Transform2D {
        x: 0.0,
        y: 0.0,
        pivot_x: pivot.x,
        pivot_y: pivot.y,
        scale_x,
        scale_y,
        skew_x,
        skew_y: 0.0,
        rotation,
    };
    let p_mapped = out.to_affine() * pivot;
    let p_target = composed * pivot;
    out.x = p_target.x - p_mapped.x;
    out.y = p_target.y - p_mapped.y;
    let _ = (tx, ty);
    out
}

fn transform_handle_cursor_hint(handle: TransformHandle) -> StageCursorHint {
    match handle {
        TransformHandle::TopLeft | TransformHandle::BottomRight => StageCursorHint::ResizeNwSe,
        TransformHandle::TopRight | TransformHandle::BottomLeft => StageCursorHint::ResizeNeSw,
        TransformHandle::TopCenter | TransformHandle::BottomCenter => {
            StageCursorHint::ResizeVertical
        }
        TransformHandle::MidLeft | TransformHandle::MidRight => StageCursorHint::ResizeHorizontal,
        TransformHandle::SkewTop
        | TransformHandle::SkewRight
        | TransformHandle::SkewBottom
        | TransformHandle::SkewLeft => StageCursorHint::Skew,
        TransformHandle::Rotate => StageCursorHint::Rotate,
        TransformHandle::Pivot => StageCursorHint::Crosshair,
        TransformHandle::Body => StageCursorHint::Move,
    }
}

fn hit_test_transform_handles(
    transform: Transform2D,
    local_bbox: Rect,
    world_pt: Point,
    tolerance: f64,
) -> Option<TransformHandle> {
    let ov = build_free_transform_overlay(ElementId::new(), transform, local_bbox);
    let tol = tolerance * 1.4;
    if ov.pivot_world.distance(world_pt) <= tol {
        return Some(TransformHandle::Pivot);
    }
    if ov.rotate_handle_world.distance(world_pt) <= tol {
        return Some(TransformHandle::Rotate);
    }
    let corner_handles = [
        (ov.corners_world[0], TransformHandle::TopLeft),
        (ov.corners_world[1], TransformHandle::TopRight),
        (ov.corners_world[2], TransformHandle::BottomRight),
        (ov.corners_world[3], TransformHandle::BottomLeft),
    ];
    for (pos, h) in corner_handles {
        if pos.distance(world_pt) <= tol {
            return Some(h);
        }
    }
    let mid_handles = [
        (ov.edge_mids_world[0], TransformHandle::TopCenter),
        (ov.edge_mids_world[1], TransformHandle::MidRight),
        (ov.edge_mids_world[2], TransformHandle::BottomCenter),
        (ov.edge_mids_world[3], TransformHandle::MidLeft),
    ];
    for (pos, h) in mid_handles {
        if pos.distance(world_pt) <= tol {
            return Some(h);
        }
    }

    // Skew handles along the 4 edges (outside the exact midpoint scale handle).
    let edge_tol = tol * 0.9;
    let skew_edges = [
        (ov.corners_world[0], ov.corners_world[1], TransformHandle::SkewTop),
        (ov.corners_world[1], ov.corners_world[2], TransformHandle::SkewRight),
        (ov.corners_world[2], ov.corners_world[3], TransformHandle::SkewBottom),
        (ov.corners_world[3], ov.corners_world[0], TransformHandle::SkewLeft),
    ];
    for (a, b, h) in skew_edges {
        if dist_to_segment(world_pt, a, b) <= edge_tol {
            return Some(h);
        }
    }

    let inv = transform.to_affine().inverse();
    let local_pt = inv * world_pt;
    if local_bbox.inflate(tolerance, tolerance).contains(local_pt) {
        return Some(TransformHandle::Body);
    }
    None
}

fn compute_free_transform(
    initial: Transform2D,
    local_bbox: Rect,
    handle: TransformHandle,
    start_world: Point,
    world_pt: Point,
    shift: bool,
) -> Transform2D {
    let mut out = initial;
    let init_affine = initial.to_affine();
    let pivot_world = init_affine * Point::new(initial.pivot_x, initial.pivot_y);

    match handle {
        TransformHandle::Body => {
            let delta = world_pt - start_world;
            out.x += delta.x;
            out.y += delta.y;
        }
        TransformHandle::Pivot => {
            // Move pivot in local space while adjusting translation so world geometry stays pinned.
            let inv = init_affine.inverse();
            let new_local_pivot = inv * world_pt;
            out.pivot_x = new_local_pivot.x;
            out.pivot_y = new_local_pivot.y;
            let new_world_of_old_origin = out.to_affine() * Point::ZERO;
            let old_world_of_old_origin = init_affine * Point::ZERO;
            let drift = old_world_of_old_origin - new_world_of_old_origin;
            out.x += drift.x;
            out.y += drift.y;
        }
        TransformHandle::SkewTop | TransformHandle::SkewBottom => {
            let inv = init_affine.inverse();
            let local_start = inv * start_world;
            let local_cur = inv * world_pt;
            let h = local_bbox.height().abs().max(1.0);
            let sign = if matches!(handle, TransformHandle::SkewTop) {
                -1.0
            } else {
                1.0
            };
            out.skew_x = (initial.skew_x + sign * (local_cur.x - local_start.x) / h)
                .clamp(-3.0, 3.0);
        }
        TransformHandle::SkewLeft | TransformHandle::SkewRight => {
            let inv = init_affine.inverse();
            let local_start = inv * start_world;
            let local_cur = inv * world_pt;
            let w = local_bbox.width().abs().max(1.0);
            let sign = if matches!(handle, TransformHandle::SkewLeft) {
                -1.0
            } else {
                1.0
            };
            out.skew_y = (initial.skew_y + sign * (local_cur.y - local_start.y) / w)
                .clamp(-3.0, 3.0);
        }
        TransformHandle::Rotate => {
            let v0 = start_world - pivot_world;
            let v1 = world_pt - pivot_world;
            if v0.hypot() > 1e-4 && v1.hypot() > 1e-4 {
                let mut d_angle = v1.atan2() - v0.atan2();
                if shift {
                    let step = std::f64::consts::FRAC_PI_4;
                    d_angle = ((initial.rotation + d_angle) / step).round() * step - initial.rotation;
                }
                out.rotation = initial.rotation + d_angle;
            }
        }
        _ => {
            let inv = init_affine.inverse();
            let local_start = inv * start_world;
            let local_cur = inv * world_pt;
            let ref_x = match handle {
                TransformHandle::TopLeft | TransformHandle::MidLeft | TransformHandle::BottomLeft => {
                    local_bbox.x0 - initial.pivot_x
                }
                TransformHandle::TopRight | TransformHandle::MidRight | TransformHandle::BottomRight => {
                    local_bbox.x1 - initial.pivot_x
                }
                _ => 0.0,
            };
            let ref_y = match handle {
                TransformHandle::TopLeft | TransformHandle::TopCenter | TransformHandle::TopRight => {
                    local_bbox.y0 - initial.pivot_y
                }
                TransformHandle::BottomLeft
                | TransformHandle::BottomCenter
                | TransformHandle::BottomRight => local_bbox.y1 - initial.pivot_y,
                _ => 0.0,
            };

            let dx = local_cur.x - local_start.x;
            let dy = local_cur.y - local_start.y;
            let sx_factor = if ref_x.abs() > 1e-3 {
                ((ref_x + dx) / ref_x).clamp(-10.0, 10.0)
            } else {
                1.0
            };
            let sy_factor = if ref_y.abs() > 1e-3 {
                ((ref_y + dy) / ref_y).clamp(-10.0, 10.0)
            } else {
                1.0
            };

            match handle {
                TransformHandle::MidLeft | TransformHandle::MidRight => {
                    if sx_factor.abs() > 0.05 {
                        out.scale_x = initial.scale_x * sx_factor;
                    }
                }
                TransformHandle::TopCenter | TransformHandle::BottomCenter => {
                    if sy_factor.abs() > 0.05 {
                        out.scale_y = initial.scale_y * sy_factor;
                    }
                }
                _ => {
                    let (fx, fy) = if shift {
                        let uniform = if sx_factor.abs() > sy_factor.abs() {
                            sx_factor
                        } else {
                            sy_factor
                        };
                        (uniform, uniform)
                    } else {
                        (sx_factor, sy_factor)
                    };
                    if fx.abs() > 0.05 {
                        out.scale_x = initial.scale_x * fx;
                    }
                    if fy.abs() > 0.05 {
                        out.scale_y = initial.scale_y * fy;
                    }
                }
            }
        }
    }

    out
}

fn collect_subselection_nodes(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
) -> Vec<SubselectionNodeOverlay> {
    let mut nodes = Vec::new();
    for el in elements {
        let DisplayElement::VectorObject(group) = el else {
            continue;
        };
        if !selected_ids.is_empty() && !selected_ids.contains(&group.id) {
            continue;
        }
        let affine = group.transform.to_affine();
        for shape in &group.shapes {
            let mut prev_anchor = Point::ZERO;
            for (idx, path_el) in shape.path.elements.iter().enumerate() {
                match *path_el {
                    PathElement::MoveTo([x, y]) => {
                        let p = affine * Point::new(x, y);
                        prev_anchor = p;
                        nodes.push(SubselectionNodeOverlay {
                            node_ref: SubselectionNodeRef {
                                group_id: group.id,
                                shape_id: shape.id,
                                element_index: idx,
                                kind: NodePointKind::Anchor,
                            },
                            world_pos: p,
                            anchor_world_pos: None,
                        });
                    }
                    PathElement::LineTo([x, y]) => {
                        let p = affine * Point::new(x, y);
                        prev_anchor = p;
                        nodes.push(SubselectionNodeOverlay {
                            node_ref: SubselectionNodeRef {
                                group_id: group.id,
                                shape_id: shape.id,
                                element_index: idx,
                                kind: NodePointKind::Anchor,
                            },
                            world_pos: p,
                            anchor_world_pos: None,
                        });
                    }
                    PathElement::QuadTo([cx, cy], [x, y]) => {
                        let c = affine * Point::new(cx, cy);
                        let p = affine * Point::new(x, y);
                        nodes.push(SubselectionNodeOverlay {
                            node_ref: SubselectionNodeRef {
                                group_id: group.id,
                                shape_id: shape.id,
                                element_index: idx,
                                kind: NodePointKind::Control1,
                            },
                            world_pos: c,
                            anchor_world_pos: Some(prev_anchor),
                        });
                        nodes.push(SubselectionNodeOverlay {
                            node_ref: SubselectionNodeRef {
                                group_id: group.id,
                                shape_id: shape.id,
                                element_index: idx,
                                kind: NodePointKind::Anchor,
                            },
                            world_pos: p,
                            anchor_world_pos: None,
                        });
                        prev_anchor = p;
                    }
                    PathElement::CurveTo([c1x, c1y], [c2x, c2y], [x, y]) => {
                        let c1 = affine * Point::new(c1x, c1y);
                        let c2 = affine * Point::new(c2x, c2y);
                        let p = affine * Point::new(x, y);
                        nodes.push(SubselectionNodeOverlay {
                            node_ref: SubselectionNodeRef {
                                group_id: group.id,
                                shape_id: shape.id,
                                element_index: idx,
                                kind: NodePointKind::Control1,
                            },
                            world_pos: c1,
                            anchor_world_pos: Some(prev_anchor),
                        });
                        nodes.push(SubselectionNodeOverlay {
                            node_ref: SubselectionNodeRef {
                                group_id: group.id,
                                shape_id: shape.id,
                                element_index: idx,
                                kind: NodePointKind::Control2,
                            },
                            world_pos: c2,
                            anchor_world_pos: Some(p),
                        });
                        nodes.push(SubselectionNodeOverlay {
                            node_ref: SubselectionNodeRef {
                                group_id: group.id,
                                shape_id: shape.id,
                                element_index: idx,
                                kind: NodePointKind::Anchor,
                            },
                            world_pos: p,
                            anchor_world_pos: None,
                        });
                        prev_anchor = p;
                    }
                    PathElement::ClosePath => {}
                }
            }
        }
    }
    nodes
}

fn build_pen_bezpath(nodes: &[PenNode], closed: bool) -> BezPath {
    let mut path = BezPath::new();
    let Some(first) = nodes.first() else {
        return path;
    };
    path.move_to(first.anchor);
    for w in nodes.windows(2) {
        let a = w[0];
        let b = w[1];
        if a.handle_out.is_none() && b.handle_in.is_none() {
            path.line_to(b.anchor);
        } else {
            let c1 = a.handle_out.unwrap_or(a.anchor);
            let c2 = b.handle_in.unwrap_or(b.anchor);
            path.curve_to(c1, c2, b.anchor);
        }
    }
    if closed && nodes.len() >= 2 {
        let last = nodes.last().unwrap();
        if last.handle_out.is_some() || first.handle_in.is_some() {
            let c1 = last.handle_out.unwrap_or(last.anchor);
            let c2 = first.handle_in.unwrap_or(first.anchor);
            path.curve_to(c1, c2, first.anchor);
        }
        path.close_path();
    }
    path
}

fn select_elements_in_lasso(
    selected_ids: &mut Vec<ElementId>,
    lasso_pts: &[Point],
    shift: bool,
    project: &Project,
    scene_idx: usize,
    layer_idx: usize,
    frame: u32,
) {
    if lasso_pts.len() < 3 {
        return;
    }
    let mut poly = BezPath::new();
    poly.move_to(lasso_pts[0]);
    for &p in &lasso_pts[1..] {
        poly.line_to(p);
    }
    poly.close_path();
    if !shift {
        selected_ids.clear();
    }
    let Some(elements) = active_elements(project, scene_idx, layer_idx, frame) else {
        return;
    };
    for el in elements {
        let bb = element_world_bbox(el, project);
        let mut inside = poly.winding(bb.center()) != 0;
        if !inside && let DisplayElement::VectorObject(g) = el {
            let aff = g.transform.to_affine();
            'outer: for s in &g.shapes {
                for path_el in &s.path.elements {
                    let pt = match *path_el {
                        PathElement::MoveTo([x, y])
                        | PathElement::LineTo([x, y])
                        | PathElement::QuadTo(_, [x, y])
                        | PathElement::CurveTo(_, _, [x, y]) => Some(aff * Point::new(x, y)),
                        PathElement::ClosePath => None,
                    };
                    if let Some(p) = pt
                        && poly.winding(p) != 0
                    {
                        inside = true;
                        break 'outer;
                    }
                }
            }
        }
        if inside && !selected_ids.contains(&el.id()) {
            selected_ids.push(el.id());
        }
    }
}

fn find_topmost_filled_element(
    elements: &[DisplayElement],
    world_pt: Point,
) -> Option<(usize, BezPath, FillRule)> {
    for (idx, el) in elements.iter().enumerate().rev() {
        let DisplayElement::VectorObject(group) = el else {
            continue;
        };
        let affine = group.transform.to_affine();
        for shape in group.shapes.iter().rev() {
            if shape.fill.is_none() {
                continue;
            }
            let mut wp = shape.path.to_kurbo();
            wp.apply_affine(affine);
            let winding = wp.winding(world_pt);
            let inside = match shape.fill_rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => winding % 2 != 0,
            };
            if inside {
                return Some((idx, wp, shape.fill_rule));
            }
        }
    }
    None
}

fn union_all_filled_paths(
    elements: &[DisplayElement],
    only_ids: Option<&[ElementId]>,
) -> Option<BezPath> {
    let mut acc: Option<BezPath> = None;
    for el in elements {
        if let Some(ids) = only_ids
            && !ids.contains(&el.id())
        {
            continue;
        }
        let DisplayElement::VectorObject(group) = el else {
            continue;
        };
        let affine = group.transform.to_affine();
        for shape in &group.shapes {
            if shape.fill.is_none() {
                continue;
            }
            let mut wp = shape.path.to_kurbo();
            wp.apply_affine(affine);
            acc = Some(match acc {
                Some(prev) => boolean_op(
                    &prev,
                    &wp,
                    BooleanOp::Union,
                    FillRule::NonZero,
                    0.25,
                    0.45,
                )
                .unwrap_or(prev),
                None => wp,
            });
        }
    }
    acc
}

fn constrain_line_endpoint(start: Point, end: Point, shift: bool) -> Point {
    if !shift {
        return end;
    }
    let d = end - start;
    let len = d.hypot();
    let step = std::f64::consts::FRAC_PI_4;
    let angle = (d.atan2() / step).round() * step;
    start + Vec2::new(angle.cos() * len, angle.sin() * len)
}

fn build_primitive_path(
    kind: PrimitiveKind,
    start: Point,
    end: Point,
    shift: bool,
    settings: &ToolSettings,
) -> Result<(BezPath, bool), String> {
    let constrained_end = if shift {
        match kind {
            PrimitiveKind::Line => constrain_line_endpoint(start, end, true),
            PrimitiveKind::Oval | PrimitiveKind::Rectangle | PrimitiveKind::Polystar => {
                let dx = end.x - start.x;
                let dy = end.y - start.y;
                let side = dx.abs().max(dy.abs());
                Point::new(
                    start.x + side * dx.signum(),
                    start.y + side * dy.signum(),
                )
            }
        }
    } else {
        end
    };

    match kind {
        PrimitiveKind::Line => line_path(start, constrained_end)
            .map(|p| (p, true))
            .map_err(|e| e.to_string()),
        PrimitiveKind::Oval => oval_arc_path(
            Rect::from_points(start, constrained_end),
            OvalArcOptions {
                start_angle_deg: settings.oval_start_angle_deg,
                end_angle_deg: settings.oval_end_angle_deg,
                inner_radius_ratio: settings.oval_inner_radius,
                close_path: true,
            },
        )
        .map(|p| (p, false))
        .map_err(|e| e.to_string()),
        PrimitiveKind::Rectangle => {
            let rect = Rect::from_points(start, constrained_end);
            if settings.rect_lock_corners {
                rect_path(rect, settings.rect_corner_radius)
                    .map(|p| (p, false))
                    .map_err(|e| e.to_string())
            } else {
                let [tl, tr, br, bl] = settings.rect_corner_radii;
                rounded_rect_path(rect, RoundedRectRadii::new(tl, tr, br, bl))
                    .map(|p| (p, false))
                    .map_err(|e| e.to_string())
            }
        }
        PrimitiveKind::Polystar => {
            let radius = start.distance(constrained_end).max(1.0);
            polystar_path(start, radius, settings.polystar)
                .map(|p| (p, false))
                .map_err(|e| e.to_string())
        }
    }
}

/// Converts a `kurbo::BezPath` into flattened screen points for crisp live preview painting.
pub fn flatten_bezpath_for_preview(path: &BezPath, tolerance: f64) -> Vec<Vec<Point>> {
    let mut subpaths = Vec::new();
    let mut current = Vec::new();
    kurbo::flatten(path.path_elements(tolerance), tolerance, |el| match el {
        PathEl::MoveTo(p) => {
            if !current.is_empty() {
                subpaths.push(std::mem::take(&mut current));
            }
            current.push(p);
        }
        PathEl::LineTo(p) => current.push(p),
        PathEl::ClosePath => {
            if let Some(&first) = current.first() {
                current.push(first);
            }
            subpaths.push(std::mem::take(&mut current));
        }
        _ => {}
    });
    if !current.is_empty() {
        subpaths.push(current);
    }
    subpaths
}
