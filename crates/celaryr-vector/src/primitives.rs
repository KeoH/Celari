//! Clean `kurbo::BezPath` generators for vector drawing primitives.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use kurbo::{Arc, BezPath, Ellipse, Line, Point, Rect, RoundedRect, RoundedRectRadii, Shape, Vec2};

use crate::error::VectorError;
use crate::geom::is_finite_point;

/// Generates a closed [`kurbo::BezPath`] for a rectangle with an optional uniform corner radius.
///
/// When `corner_radius <= 0.0`, generates sharp 90-degree corners (`MoveTo` + 3 `LineTo` + `ClosePath`).
/// When `corner_radius > 0.0`, clamps the radius to half the shorter side and emits rounded corners.
pub fn rect_path(rect: Rect, corner_radius: f64) -> Result<BezPath, VectorError> {
    if !rect.x0.is_finite()
        || !rect.y0.is_finite()
        || !rect.x1.is_finite()
        || !rect.y1.is_finite()
        || !corner_radius.is_finite()
    {
        return Err(VectorError::InvalidInput(
            "rectangle coordinates and corner radius must be finite".into(),
        ));
    }

    let normalized = Rect::new(
        rect.x0.min(rect.x1),
        rect.y0.min(rect.y1),
        rect.x0.max(rect.x1),
        rect.y0.max(rect.y1),
    );
    let max_r = 0.5 * normalized.width().min(normalized.height());
    let r = corner_radius.max(0.0).min(max_r);

    if r <= 1e-9 {
        Ok(normalized.to_path(0.1))
    } else {
        Ok(RoundedRect::from_rect(normalized, r).to_path(0.1))
    }
}

/// Generates a closed [`kurbo::BezPath`] for a rectangle with independent per-corner radii.
pub fn rounded_rect_path(rect: Rect, radii: RoundedRectRadii) -> Result<BezPath, VectorError> {
    if !rect.x0.is_finite()
        || !rect.y0.is_finite()
        || !rect.x1.is_finite()
        || !rect.y1.is_finite()
        || !radii.top_left.is_finite()
        || !radii.top_right.is_finite()
        || !radii.bottom_right.is_finite()
        || !radii.bottom_left.is_finite()
    {
        return Err(VectorError::InvalidInput(
            "rounded rectangle coordinates and radii must be finite".into(),
        ));
    }

    let normalized = Rect::new(
        rect.x0.min(rect.x1),
        rect.y0.min(rect.y1),
        rect.x0.max(rect.x1),
        rect.y0.max(rect.y1),
    );
    Ok(RoundedRect::from_rect(normalized, radii).to_path(0.1))
}

/// Generates a closed [`kurbo::BezPath`] for an axis-aligned oval/ellipse centered at `center`
/// with semi-axes `radii` (`(rx, ry)`).
pub fn oval_path(center: Point, radii: Vec2) -> Result<BezPath, VectorError> {
    if !is_finite_point(center) || !radii.x.is_finite() || !radii.y.is_finite() {
        return Err(VectorError::InvalidInput(
            "oval center and radii must be finite".into(),
        ));
    }
    let rx = radii.x.abs();
    let ry = radii.y.abs();
    Ok(Ellipse::new(center, Vec2::new(rx, ry), 0.0).to_path(0.1))
}

/// Generates a closed [`kurbo::BezPath`] for an ellipse inscribed inside `rect`.
pub fn ellipse_in_rect(rect: Rect) -> Result<BezPath, VectorError> {
    if !rect.x0.is_finite()
        || !rect.y0.is_finite()
        || !rect.x1.is_finite()
        || !rect.y1.is_finite()
    {
        return Err(VectorError::InvalidInput(
            "ellipse bounding rect must have finite coordinates".into(),
        ));
    }
    let center = rect.center();
    let radii = Vec2::new(0.5 * rect.width().abs(), 0.5 * rect.height().abs());
    Ok(Ellipse::new(center, radii, 0.0).to_path(0.1))
}

/// Generates an open [`kurbo::BezPath`] for a straight line from `p0` to `p1`.
pub fn line_path(p0: Point, p1: Point) -> Result<BezPath, VectorError> {
    if !is_finite_point(p0) || !is_finite_point(p1) {
        return Err(VectorError::InvalidInput(
            "line endpoints must be finite".into(),
        ));
    }
    let mut path = BezPath::new();
    let line = Line::new(p0, p1);
    path.move_to(line.p0);
    path.line_to(line.p1);
    Ok(path)
}

/// Geometry mode for [`polystar_path`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PolystarStyle {
    Polygon,
    #[default]
    Star,
}

/// Parameters controlling [`polystar_path`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolystarOptions {
    pub style: PolystarStyle,
    pub sides: u32,
    /// Inner-to-outer radius ratio for stars (`0.05..=0.95`).
    pub star_point_size: f64,
    /// Rotation angle in radians (`0.0` places the first vertex pointing straight up).
    pub rotation_rad: f64,
}

impl Default for PolystarOptions {
    fn default() -> Self {
        Self {
            style: PolystarStyle::Star,
            sides: 5,
            star_point_size: 0.5,
            rotation_rad: 0.0,
        }
    }
}

/// Generates a closed regular polygon or star [`kurbo::BezPath`] centered at `center`.
pub fn polystar_path(
    center: Point,
    outer_radius: f64,
    opts: PolystarOptions,
) -> Result<BezPath, VectorError> {
    if !is_finite_point(center)
        || !outer_radius.is_finite()
        || !opts.star_point_size.is_finite()
        || !opts.rotation_rad.is_finite()
    {
        return Err(VectorError::InvalidInput(
            "polystar parameters must be finite".into(),
        ));
    }
    if outer_radius <= 0.0 {
        return Err(VectorError::InvalidInput(
            "polystar outer_radius must be > 0".into(),
        ));
    }
    let sides = opts.sides.clamp(3, 32);
    let base_angle = opts.rotation_rad - FRAC_PI_2;
    let mut path = BezPath::new();

    match opts.style {
        PolystarStyle::Polygon => {
            let step = TAU / f64::from(sides);
            for i in 0..sides {
                let a = base_angle + f64::from(i) * step;
                let p = Point::new(
                    center.x + outer_radius * a.cos(),
                    center.y + outer_radius * a.sin(),
                );
                if i == 0 {
                    path.move_to(p);
                } else {
                    path.line_to(p);
                }
            }
        }
        PolystarStyle::Star => {
            let inner_radius = outer_radius * opts.star_point_size.clamp(0.05, 0.95);
            let total = sides * 2;
            let step = PI / f64::from(sides);
            for i in 0..total {
                let r = if i % 2 == 0 {
                    outer_radius
                } else {
                    inner_radius
                };
                let a = base_angle + f64::from(i) * step;
                let p = Point::new(center.x + r * a.cos(), center.y + r * a.sin());
                if i == 0 {
                    path.move_to(p);
                } else {
                    path.line_to(p);
                }
            }
        }
    }
    path.close_path();
    Ok(path)
}

/// Parameters controlling [`oval_arc_path`] (Adobe Animate Oval Primitive arcs & donuts).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OvalArcOptions {
    pub start_angle_deg: f64,
    pub end_angle_deg: f64,
    /// Ratio of inner hole radius to outer radius (`0.0..=0.95`).
    pub inner_radius_ratio: f64,
    pub close_path: bool,
}

impl Default for OvalArcOptions {
    fn default() -> Self {
        Self {
            start_angle_deg: 0.0,
            end_angle_deg: 360.0,
            inner_radius_ratio: 0.0,
            close_path: true,
        }
    }
}

/// Generates an ellipse, ring/donut, pie slice, or open/closed arc inscribed in `rect`.
pub fn oval_arc_path(rect: Rect, opts: OvalArcOptions) -> Result<BezPath, VectorError> {
    if !rect.x0.is_finite()
        || !rect.y0.is_finite()
        || !rect.x1.is_finite()
        || !rect.y1.is_finite()
        || !opts.start_angle_deg.is_finite()
        || !opts.end_angle_deg.is_finite()
        || !opts.inner_radius_ratio.is_finite()
    {
        return Err(VectorError::InvalidInput(
            "oval arc parameters must be finite".into(),
        ));
    }

    let normalized = Rect::new(
        rect.x0.min(rect.x1),
        rect.y0.min(rect.y1),
        rect.x0.max(rect.x1),
        rect.y0.max(rect.y1),
    );
    let center = normalized.center();
    let rx = (0.5 * normalized.width()).abs();
    let ry = (0.5 * normalized.height()).abs();
    let inner_ratio = opts.inner_radius_ratio.clamp(0.0, 0.95);
    let sweep_deg = (opts.end_angle_deg - opts.start_angle_deg).clamp(-360.0, 360.0);

    if sweep_deg.abs() <= 1e-4 {
        return ellipse_in_rect(normalized);
    }

    if sweep_deg.abs() >= 359.99 {
        if inner_ratio <= 1e-4 {
            return ellipse_in_rect(normalized);
        }
        // Full donut / ring: outer arc CW + inner arc CCW so NonZero carves the center hole.
        let mut path = BezPath::new();
        let outer = Arc::new(center, Vec2::new(rx, ry), 0.0, TAU, 0.0).to_path(0.1);
        path.extend(outer.elements().iter().copied());
        path.close_path();

        let inner = Arc::new(
            center,
            Vec2::new(rx * inner_ratio, ry * inner_ratio),
            0.0,
            -TAU,
            0.0,
        )
        .to_path(0.1);
        path.extend(inner.elements().iter().copied());
        path.close_path();
        return Ok(path);
    }

    let start_rad = opts.start_angle_deg.to_radians();
    let sweep_rad = sweep_deg.to_radians();
    let outer_arc = Arc::new(center, Vec2::new(rx, ry), start_rad, sweep_rad, 0.0).to_path(0.1);
    let mut path = BezPath::new();
    path.extend(outer_arc.elements().iter().copied());

    if inner_ratio > 1e-4 {
        let inner_arc = Arc::new(
            center,
            Vec2::new(rx * inner_ratio, ry * inner_ratio),
            start_rad + sweep_rad,
            -sweep_rad,
            0.0,
        )
        .to_path(0.1);
        for (i, &el) in inner_arc.elements().iter().enumerate() {
            match (i, el) {
                (0, kurbo::PathEl::MoveTo(p)) => path.line_to(p),
                (_, other) => path.push(other),
            }
        }
        path.close_path();
    } else if opts.close_path {
        path.line_to(center);
        path.close_path();
    }

    Ok(path)
}
