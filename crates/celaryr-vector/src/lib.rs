//! Celaryr Vector: Bézier geometry, stroke stabilization, variable-width brush expansion,
//! primitives, direct curve deformation, vector eraser, paint bucket, and spatial indexing.

pub mod boolean;
pub mod brush;
pub mod curve_edit;
pub mod eraser;
pub mod error;
pub(crate) mod geom;
pub mod node_edit;
pub mod paint_bucket;
pub mod path_join;
pub mod path_ops;
pub mod pencil;
pub mod planar;
pub mod primitives;
pub mod spatial;
pub mod svg_import;
pub mod text;

pub use boolean::{
    BooleanOp, boolean_op, boolean_op_shapes, offset_closed_path, simplify_closed_path,
    stroke_to_fill_outline,
};
pub use brush::{
    BrushConfig, BrushSample, BrushStabilizer, BrushTipShape, expand_brush_stroke,
    expand_brush_stroke_clean,
};
pub use celaryr_model;
pub use curve_edit::{
    CurveDragOptions, PathHit, closest_segment_on_path, deform_path_segment, eval_segment_at,
};
pub use eraser::{
    EraseReport, EraserMode, EraserStroke, erase_circle_from_groups, erase_stroke_from_group,
    erase_stroke_from_groups, erase_stroke_from_groups_with_selection,
};
pub use error::VectorError;
pub use node_edit::{
    NodeCornerMode, convert_anchor_mode, delete_anchor_nodes, insert_node_at_segment,
    move_handle_with_symmetry,
};
pub use paint_bucket::{
    GapCloseSize, PaintBucketAction, PaintBucketHit, Phase3BPlanarFloodFillStub, PlanarFloodFill,
    apply_paint_bucket, find_fill_target, resolve_paint_bucket,
};
pub use path_join::{
    EndpointEnd, JoinPathsReport, OpenPathEndpoints, can_close_open_subpath,
    close_open_path_welding_ends, join_open_vector_groups, open_subpath_endpoints,
    reverse_open_path, transform_serializable_path, weld_open_paths,
};
pub use path_ops::{
    OptimizeReport, apply_envelope_quad, optimize_path, smooth_path, straighten_path,
};
pub use pencil::{
    RawSample, StabilizerConfig, StrokeStabilizer, fit_polyline_to_bezpath, stabilize_and_fit,
};
pub use planar::{
    DcelPlanarFloodFill, extract_bounded_faces, find_minimal_face_at,
    merge_shape_into_keyframe_elements, merge_shape_into_planar,
    split_closed_path_into_components, split_segments_at_intersections,
    topological_paint_bucket_region,
};
pub use primitives::{
    OvalArcOptions, PolystarOptions, PolystarStyle, ellipse_in_rect, line_path, oval_arc_path,
    oval_path, polystar_path, rect_path, rounded_rect_path,
};
pub use spatial::{
    EdgeHit, HitObject, IndexedObject, IndexedSegment, MarqueeMode, SpatialIndex, hit_test_group,
};
pub use svg_import::{SvgImportResult, import_svg};
pub use text::{
    OutlinedGlyph, layout_text_to_glyphs, layout_text_to_path, list_system_font_families,
    text_local_bbox,
};
