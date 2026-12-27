use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::{
    AudioAssetId, BitmapAssetId, ClipId, ElementId, ExternalLibraryId, FolderId, SymbolId,
};
use crate::project::{BlendMode, ColorRef};
use crate::timeline::Timeline;

/// Individual path command matching `kurbo::PathEl`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PathElement {
    MoveTo([f64; 2]),
    LineTo([f64; 2]),
    QuadTo([f64; 2], [f64; 2]),
    CurveTo([f64; 2], [f64; 2], [f64; 2]),
    ClosePath,
}

/// Serde-serializable representation of a [`kurbo::BezPath`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SerializableBezPath {
    pub elements: Vec<PathElement>,
}

impl SerializableBezPath {
    pub fn new(elements: Vec<PathElement>) -> Self {
        Self { elements }
    }

    /// Converts this path into a [`kurbo::BezPath`].
    pub fn to_kurbo(&self) -> kurbo::BezPath {
        let mut path = kurbo::BezPath::new();
        for el in &self.elements {
            match *el {
                PathElement::MoveTo([x, y]) => path.move_to((x, y)),
                PathElement::LineTo([x, y]) => path.line_to((x, y)),
                PathElement::QuadTo([x1, y1], [x2, y2]) => path.quad_to((x1, y1), (x2, y2)),
                PathElement::CurveTo([x1, y1], [x2, y2], [x3, y3]) => {
                    path.curve_to((x1, y1), (x2, y2), (x3, y3))
                }
                PathElement::ClosePath => path.close_path(),
            }
        }
        path
    }
}

impl From<&kurbo::BezPath> for SerializableBezPath {
    fn from(path: &kurbo::BezPath) -> Self {
        let elements = path
            .elements()
            .iter()
            .map(|el| match *el {
                kurbo::PathEl::MoveTo(p) => PathElement::MoveTo([p.x, p.y]),
                kurbo::PathEl::LineTo(p) => PathElement::LineTo([p.x, p.y]),
                kurbo::PathEl::QuadTo(p1, p2) => PathElement::QuadTo([p1.x, p1.y], [p2.x, p2.y]),
                kurbo::PathEl::CurveTo(p1, p2, p3) => {
                    PathElement::CurveTo([p1.x, p1.y], [p2.x, p2.y], [p3.x, p3.y])
                }
                kurbo::PathEl::ClosePath => PathElement::ClosePath,
            })
            .collect();
        Self { elements }
    }
}

impl From<kurbo::BezPath> for SerializableBezPath {
    fn from(path: kurbo::BezPath) -> Self {
        Self::from(&path)
    }
}

/// Stroke endpoint cap style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StrokeCap {
    Butt,
    #[default]
    Round,
    Square,
}

/// Stroke corner join style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StrokeJoin {
    Miter,
    #[default]
    Round,
    Bevel,
}

/// Control point along a stroke's normalized arc-length width profile.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrokeWidthPoint {
    /// Normalized position along the subpath in `[0.0, 1.0]`.
    pub t: f64,
    /// Width multiplier on the left side of the path normal (default `1.0`).
    pub left_ratio: f64,
    /// Width multiplier on the right side of the path normal (default `1.0`).
    pub right_ratio: f64,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

/// Vector stroke styling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrokeStyle {
    pub color: ColorRef,
    pub width: f64,
    pub cap: StrokeCap,
    pub join: StrokeJoin,
    pub miter_limit: f64,
    /// Optional per-segment color overrides keyed by 0-based `kurbo::BezPath::segments()` index.
    /// A color resolving to alpha `0` (such as `ColorRgba8::TRANSPARENT`) hides that segment.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub segment_colors: BTreeMap<usize, ColorRef>,
    /// Optional variable-width profile control points sorted by `t`. Empty means uniform width.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub width_profile: Vec<StrokeWidthPoint>,
    /// Optional dash/gap pattern in stage units. Empty means solid stroke.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dash_pattern: Vec<f64>,
    /// Starting phase offset into `dash_pattern`.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub dash_offset: f64,
}

impl StrokeStyle {
    pub fn new(color: impl Into<ColorRef>, width: f64) -> Self {
        Self {
            color: color.into(),
            width,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            miter_limit: 4.0,
            segment_colors: BTreeMap::new(),
            width_profile: Vec::new(),
            dash_pattern: Vec::new(),
            dash_offset: 0.0,
        }
    }

    /// Spindle width profile: narrow at both ends, full width in the middle.
    pub fn profile_taper_both() -> Vec<StrokeWidthPoint> {
        vec![
            StrokeWidthPoint {
                t: 0.0,
                left_ratio: 0.1,
                right_ratio: 0.1,
            },
            StrokeWidthPoint {
                t: 0.5,
                left_ratio: 1.0,
                right_ratio: 1.0,
            },
            StrokeWidthPoint {
                t: 1.0,
                left_ratio: 0.1,
                right_ratio: 0.1,
            },
        ]
    }

    /// Width profile tapering from full width at the start to a point at the end.
    pub fn profile_taper_end() -> Vec<StrokeWidthPoint> {
        vec![
            StrokeWidthPoint {
                t: 0.0,
                left_ratio: 1.0,
                right_ratio: 1.0,
            },
            StrokeWidthPoint {
                t: 1.0,
                left_ratio: 0.08,
                right_ratio: 0.08,
            },
        ]
    }

    /// Width profile tapering from a point at the start to full width at the end.
    pub fn profile_taper_start() -> Vec<StrokeWidthPoint> {
        vec![
            StrokeWidthPoint {
                t: 0.0,
                left_ratio: 0.08,
                right_ratio: 0.08,
            },
            StrokeWidthPoint {
                t: 1.0,
                left_ratio: 1.0,
                right_ratio: 1.0,
            },
        ]
    }

    /// Inserts or updates a width profile control point, merging points within `|Δt| <= 0.03`.
    pub fn upsert_width_point(&mut self, pt: StrokeWidthPoint) {
        let clamped = StrokeWidthPoint {
            t: pt.t.clamp(0.0, 1.0),
            left_ratio: pt.left_ratio.clamp(0.05, 6.0),
            right_ratio: pt.right_ratio.clamp(0.05, 6.0),
        };
        if let Some(existing) = self
            .width_profile
            .iter_mut()
            .find(|p| (p.t - clamped.t).abs() <= 0.03)
        {
            *existing = clamped;
        } else {
            self.width_profile.push(clamped);
        }
        self.width_profile
            .sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
    }

    /// Returns the effective color reference for `segment_index`, falling back to `self.color`.
    pub fn color_for_segment(&self, segment_index: usize) -> ColorRef {
        self.segment_colors
            .get(&segment_index)
            .copied()
            .unwrap_or(self.color)
    }

    /// Sets an explicit color override for `segment_index`.
    pub fn set_segment_color(&mut self, segment_index: usize, color: ColorRef) {
        self.segment_colors.insert(segment_index, color);
    }

    /// Removes any color override for `segment_index`, restoring the base stroke color.
    pub fn clear_segment_color(&mut self, segment_index: usize) {
        self.segment_colors.remove(&segment_index);
    }

    /// Removes all per-segment color overrides.
    pub fn clear_all_segment_colors(&mut self) {
        self.segment_colors.clear();
    }
}

/// Color stop along a gradient.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    pub offset: f32,
    pub color: ColorRef,
}

/// How a gradient behaves outside its `[0, 1]` range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum GradientExtend {
    #[default]
    Pad,
    Repeat,
    Reflect,
}

/// Fill rule for closed vector paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

/// Vector fill styling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FillStyle {
    Solid(ColorRef),
    LinearGradient {
        start: [f64; 2],
        end: [f64; 2],
        stops: Vec<GradientStop>,
        #[serde(default)]
        extend: GradientExtend,
    },
    RadialGradient {
        center: [f64; 2],
        radius: f64,
        focal_point: Option<[f64; 2]>,
        stops: Vec<GradientStop>,
        #[serde(default)]
        extend: GradientExtend,
    },
}

/// A single styled vector path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VectorShape {
    pub id: ElementId,
    pub path: SerializableBezPath,
    pub fill: Option<FillStyle>,
    pub stroke: Option<StrokeStyle>,
    #[serde(default)]
    pub fill_rule: FillRule,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Grouped vector drawing object (Object Drawing mode) or single raw Merge Drawing piece.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VectorGroup {
    pub id: ElementId,
    pub shapes: Vec<VectorShape>,
    pub transform: Transform2D,
    /// When `true`, this group is an Object Drawing (`J` mode) isolated from Merge Drawing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_drawing_object: bool,
}

impl VectorGroup {
    /// Returns `true` if this element must stay isolated from Merge Drawing operations.
    pub fn is_isolated_from_merge(&self) -> bool {
        self.is_drawing_object || self.shapes.len() > 1
    }
}

/// Serializable placeholder for Phase 3B Merge Drawing planar subdivision graph.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PlanarShapeGraph {
    pub id: ElementId,
    pub faces: Vec<VectorShape>,
    pub edges: Vec<VectorShape>,
}

/// Classification of a reusable library symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SymbolKind {
    #[default]
    Graphic,
    MovieClip,
}

/// Link pointing a local [`Symbol`] back to its master definition in an external library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolSourceLink {
    pub library_id: ExternalLibraryId,
    pub source_symbol_id: SymbolId,
}

/// Reusable animated or static symbol stored in the project library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Symbol {
    pub id: SymbolId,
    pub name: String,
    pub kind: SymbolKind,
    pub timeline: Timeline,
    pub pivot: [f64; 2],
    pub folder_id: Option<FolderId>,
    #[serde(default)]
    pub source_link: Option<SymbolSourceLink>,
}

/// Playback mode for an instance of a graphic symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SymbolPlayback {
    #[default]
    Loop,
    PlayOnce,
    SingleFrame {
        frame: u32,
    },
}

/// Instance of a [`Symbol`] placed on a timeline keyframe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolInstance {
    pub id: ElementId,
    pub symbol_id: SymbolId,
    pub transform: Transform2D,
    pub color_effect: ColorEffect,
    pub playback: SymbolPlayback,
    pub first_frame: u32,
    #[serde(default)]
    pub blend_mode: BlendMode,
}

/// Instance of a raster bitmap asset placed on a timeline keyframe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BitmapInstance {
    pub id: ElementId,
    pub asset_id: BitmapAssetId,
    pub transform: Transform2D,
    pub color_effect: ColorEffect,
    #[serde(default)]
    pub blend_mode: BlendMode,
}

/// Text alignment within a [`TextElement`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextAlignment {
    #[default]
    Left,
    Center,
    Right,
}

/// Vector text element placed on a timeline keyframe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextElement {
    pub id: ElementId,
    pub text: String,
    pub font_family: String,
    pub font_size: f64,
    pub color: ColorRef,
    pub alignment: TextAlignment,
    pub max_width: Option<f64>,
    pub transform: Transform2D,
}

/// Any drawable item residing inside a vector keyframe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DisplayElement {
    VectorObject(VectorGroup),
    PlanarCanvas(PlanarShapeGraph),
    SymbolInstance(SymbolInstance),
    BitmapInstance(BitmapInstance),
    Text(TextElement),
}

impl DisplayElement {
    /// Returns the element's unique [`ElementId`].
    pub fn id(&self) -> ElementId {
        match self {
            Self::VectorObject(v) => v.id,
            Self::PlanarCanvas(p) => p.id,
            Self::SymbolInstance(s) => s.id,
            Self::BitmapInstance(b) => b.id,
            Self::Text(t) => t.id,
        }
    }

    /// Returns a reference to the element's transform, if applicable.
    pub fn transform(&self) -> Option<&Transform2D> {
        match self {
            Self::VectorObject(v) => Some(&v.transform),
            Self::PlanarCanvas(_) => None,
            Self::SymbolInstance(s) => Some(&s.transform),
            Self::BitmapInstance(b) => Some(&b.transform),
            Self::Text(t) => Some(&t.transform),
        }
    }

    /// Returns a mutable reference to the element's transform, if applicable.
    pub fn transform_mut(&mut self) -> Option<&mut Transform2D> {
        match self {
            Self::VectorObject(v) => Some(&mut v.transform),
            Self::PlanarCanvas(_) => None,
            Self::SymbolInstance(s) => Some(&mut s.transform),
            Self::BitmapInstance(b) => Some(&mut b.transform),
            Self::Text(t) => Some(&mut t.transform),
        }
    }
}

/// Decomposed 2D transform for clean tween interpolation without matrix collapse.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform2D {
    pub x: f64,
    pub y: f64,
    pub pivot_x: f64,
    pub pivot_y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub skew_x: f64,
    pub skew_y: f64,
    pub rotation: f64,
}

impl Transform2D {
    pub const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        pivot_x: 0.0,
        pivot_y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        skew_x: 0.0,
        skew_y: 0.0,
        rotation: 0.0,
    };

    /// Composes `M = T(x, y) * R(theta) * K(kx, ky) * S(sx, sy) * T(-px, -py)`.
    pub fn to_affine(&self) -> kurbo::Affine {
        kurbo::Affine::translate((self.x, self.y))
            * kurbo::Affine::rotate(self.rotation)
            * kurbo::Affine::skew(self.skew_x, self.skew_y)
            * kurbo::Affine::scale_non_uniform(self.scale_x, self.scale_y)
            * kurbo::Affine::translate((-self.pivot_x, -self.pivot_y))
    }
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// Non-destructive color effect applied to an instance.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColorEffect {
    pub alpha: f32,
    pub brightness: f32,
    pub tint_color: Option<ColorRef>,
    pub tint_amount: f32,
}

impl Default for ColorEffect {
    fn default() -> Self {
        Self {
            alpha: 1.0,
            brightness: 0.0,
            tint_color: None,
            tint_amount: 0.0,
        }
    }
}

/// Classic tween configuration with cubic Bézier easing control points `p1` and `p2`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TweenConfig {
    pub p1: [f64; 2],
    pub p2: [f64; 2],
    pub extra_rotations: i32,
}

impl TweenConfig {
    pub fn linear() -> Self {
        Self {
            p1: [0.0, 0.0],
            p2: [1.0, 1.0],
            extra_rotations: 0,
        }
    }

    pub fn ease_in() -> Self {
        Self {
            p1: [0.42, 0.0],
            p2: [1.0, 1.0],
            extra_rotations: 0,
        }
    }

    pub fn ease_out() -> Self {
        Self {
            p1: [0.0, 0.0],
            p2: [0.58, 1.0],
            extra_rotations: 0,
        }
    }

    pub fn ease_in_out() -> Self {
        Self {
            p1: [0.42, 0.0],
            p2: [0.58, 1.0],
            extra_rotations: 0,
        }
    }
}

impl Default for TweenConfig {
    fn default() -> Self {
        Self::linear()
    }
}

/// Audio synchronization mode matching Flash Stream/Event/Stop semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AudioSyncMode {
    #[default]
    Stream,
    Event,
    Stop,
}

/// Audio clip reference placed inside an audio keyframe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioClipPlacement {
    pub id: ClipId,
    pub asset_id: AudioAssetId,
    pub sync_mode: AudioSyncMode,
    pub trim_start_samples: u64,
    pub trim_end_samples: Option<u64>,
    pub volume_db: f32,
    pub pan: f32,
    pub fade_in_samples: u64,
    pub fade_out_samples: u64,
    pub loop_count: u32,
}

/// Content payload for an audio layer keyframe.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AudioKeyframeContent {
    pub clips: Vec<AudioClipPlacement>,
}
