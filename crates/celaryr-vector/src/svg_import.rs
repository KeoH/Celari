//! Pure-Rust SVG document importer using `roxmltree`, converting SVG primitives, groups,
//! transforms, styles, and gradients into Celaryr [`VectorShape`]s.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use celaryr_model::elements::{
    FillRule, FillStyle, GradientExtend, GradientStop, SerializableBezPath, StrokeCap, StrokeJoin,
    StrokeStyle, VectorShape,
};
use celaryr_model::ids::ElementId;
use celaryr_model::project::{ColorRef, ColorRgba8};
use kurbo::{Affine, BezPath, Ellipse, Point, Rect, RoundedRect, Shape, Vec2};
use roxmltree::{Document, Node};

use crate::error::VectorError;

/// Result of importing an SVG document via [`import_svg`].
#[derive(Debug, Clone)]
pub struct SvgImportResult {
    pub width: f64,
    pub height: f64,
    pub shapes: Vec<VectorShape>,
}

#[derive(Debug, Clone)]
enum SvgGradient {
    Linear {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        stops: Vec<GradientStop>,
        extend: GradientExtend,
        user_space: bool,
    },
    Radial {
        cx: f64,
        cy: f64,
        r: f64,
        stops: Vec<GradientStop>,
        extend: GradientExtend,
        user_space: bool,
    },
}

#[derive(Debug, Clone)]
struct InheritedStyle {
    fill: Option<String>,
    stroke: Option<String>,
    stroke_width: f64,
    stroke_cap: StrokeCap,
    stroke_join: StrokeJoin,
    fill_rule: FillRule,
    opacity: f64,
    fill_opacity: f64,
    stroke_opacity: f64,
}

impl Default for InheritedStyle {
    fn default() -> Self {
        Self {
            fill: Some("#000000".to_string()),
            stroke: None,
            stroke_width: 1.0,
            stroke_cap: StrokeCap::Butt,
            stroke_join: StrokeJoin::Miter,
            fill_rule: FillRule::NonZero,
            opacity: 1.0,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
        }
    }
}

/// Parses an SVG XML string into flat world-space [`VectorShape`]s.
pub fn import_svg(svg: &str) -> Result<SvgImportResult, VectorError> {
    let doc = Document::parse(svg)
        .map_err(|e| VectorError::InvalidInput(format!("SVG parse error: {e}")))?;
    let root = doc.root_element();

    let (width, height) = parse_svg_dimensions(&root);
    let mut gradients: HashMap<String, SvgGradient> = HashMap::new();
    collect_gradients(&root, &mut gradients);

    let mut shapes = Vec::new();
    let root_transform = root
        .attribute("transform")
        .map(parse_transform_list)
        .unwrap_or(Affine::IDENTITY);
    let root_style = apply_node_style(&InheritedStyle::default(), &root);

    for child in root.children().filter(|n| n.is_element()) {
        visit_node(&child, root_transform, &root_style, &gradients, &mut shapes);
    }

    Ok(SvgImportResult {
        width,
        height,
        shapes,
    })
}

fn parse_svg_dimensions(root: &Node<'_, '_>) -> (f64, f64) {
    let vb = root.attribute("viewBox").and_then(|s| {
        let nums = parse_number_list(s);
        (nums.len() == 4).then_some((nums[2], nums[3]))
    });
    let w = root
        .attribute("width")
        .and_then(parse_length)
        .or_else(|| vb.map(|v| v.0))
        .unwrap_or(512.0)
        .max(1.0);
    let h = root
        .attribute("height")
        .and_then(parse_length)
        .or_else(|| vb.map(|v| v.1))
        .unwrap_or(512.0)
        .max(1.0);
    (w, h)
}

fn collect_gradients(node: &Node<'_, '_>, out: &mut HashMap<String, SvgGradient>) {
    let tag = node.tag_name().name();
    if tag == "linearGradient" || tag == "radialGradient" {
        if let Some(id) = node.attribute("id") {
            let mut stops = Vec::new();
            for s in node
                .children()
                .filter(|c| c.is_element() && c.tag_name().name() == "stop")
            {
                let map = parse_inline_style(s.attribute("style").unwrap_or(""));
                let offset_str = s
                    .attribute("offset")
                    .or_else(|| map.get("offset").map(String::as_str))
                    .unwrap_or("0");
                let offset = parse_offset(offset_str);
                let color_str = s
                    .attribute("stop-color")
                    .or_else(|| map.get("stop-color").map(String::as_str))
                    .unwrap_or("#000000");
                let stop_opacity = s
                    .attribute("stop-opacity")
                    .or_else(|| map.get("stop-opacity").map(String::as_str))
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                if let Some(mut c) = parse_color(color_str) {
                    c.a = (f64::from(c.a) * stop_opacity).round().clamp(0.0, 255.0) as u8;
                    stops.push(GradientStop {
                        offset,
                        color: ColorRef::Literal(c),
                    });
                }
            }
            if stops.len() >= 2 {
                let extend = match node.attribute("spreadMethod").unwrap_or("pad") {
                    "repeat" => GradientExtend::Repeat,
                    "reflect" => GradientExtend::Reflect,
                    _ => GradientExtend::Pad,
                };
                let user_space = node.attribute("gradientUnits") == Some("userSpaceOnUse");
                if tag == "linearGradient" {
                    let x1 = node
                        .attribute("x1")
                        .and_then(parse_coord_or_ratio)
                        .unwrap_or(0.0);
                    let y1 = node
                        .attribute("y1")
                        .and_then(parse_coord_or_ratio)
                        .unwrap_or(0.0);
                    let x2 = node
                        .attribute("x2")
                        .and_then(parse_coord_or_ratio)
                        .unwrap_or(1.0);
                    let y2 = node
                        .attribute("y2")
                        .and_then(parse_coord_or_ratio)
                        .unwrap_or(0.0);
                    out.insert(
                        id.to_string(),
                        SvgGradient::Linear {
                            x1,
                            y1,
                            x2,
                            y2,
                            stops,
                            extend,
                            user_space,
                        },
                    );
                } else {
                    let cx = node
                        .attribute("cx")
                        .and_then(parse_coord_or_ratio)
                        .unwrap_or(0.5);
                    let cy = node
                        .attribute("cy")
                        .and_then(parse_coord_or_ratio)
                        .unwrap_or(0.5);
                    let r = node
                        .attribute("r")
                        .and_then(parse_coord_or_ratio)
                        .unwrap_or(0.5);
                    out.insert(
                        id.to_string(),
                        SvgGradient::Radial {
                            cx,
                            cy,
                            r,
                            stops,
                            extend,
                            user_space,
                        },
                    );
                }
            }
        }
        return;
    }

    for child in node.children().filter(|c| c.is_element()) {
        collect_gradients(&child, out);
    }
}

fn visit_node(
    node: &Node<'_, '_>,
    parent_tf: Affine,
    parent_style: &InheritedStyle,
    gradients: &HashMap<String, SvgGradient>,
    out: &mut Vec<VectorShape>,
) {
    let tag = node.tag_name().name();
    if matches!(
        tag,
        "defs" | "linearGradient" | "radialGradient" | "style" | "metadata" | "title" | "desc"
    ) {
        return;
    }
    let local_tf = node
        .attribute("transform")
        .map(parse_transform_list)
        .unwrap_or(Affine::IDENTITY);
    let tf = parent_tf * local_tf;
    let style = apply_node_style(parent_style, node);

    if tag == "g" || tag == "svg" {
        for child in node.children().filter(|c| c.is_element()) {
            visit_node(&child, tf, &style, gradients, out);
        }
        return;
    }

    let local_path = match tag {
        "path" => node.attribute("d").and_then(|d| parse_svg_d(d).ok()),
        "rect" => {
            let x = attr_f64(node, "x", 0.0);
            let y = attr_f64(node, "y", 0.0);
            let w = attr_f64(node, "width", 0.0);
            let h = attr_f64(node, "height", 0.0);
            if w > 0.0 && h > 0.0 {
                let rect = Rect::new(x, y, x + w, y + h);
                let rx = attr_f64(node, "rx", 0.0).max(0.0);
                let ry = attr_f64(node, "ry", rx).max(0.0);
                let r = rx.max(ry).min(0.5 * w.min(h));
                if r > 1e-4 {
                    Some(RoundedRect::from_rect(rect, r).to_path(0.1))
                } else {
                    Some(rect.to_path(0.1))
                }
            } else {
                None
            }
        }
        "circle" => {
            let cx = attr_f64(node, "cx", 0.0);
            let cy = attr_f64(node, "cy", 0.0);
            let r = attr_f64(node, "r", 0.0);
            (r > 0.0).then(|| Ellipse::new(Point::new(cx, cy), Vec2::new(r, r), 0.0).to_path(0.1))
        }
        "ellipse" => {
            let cx = attr_f64(node, "cx", 0.0);
            let cy = attr_f64(node, "cy", 0.0);
            let rx = attr_f64(node, "rx", 0.0);
            let ry = attr_f64(node, "ry", 0.0);
            (rx > 0.0 && ry > 0.0)
                .then(|| Ellipse::new(Point::new(cx, cy), Vec2::new(rx, ry), 0.0).to_path(0.1))
        }
        "line" => {
            let mut p = BezPath::new();
            p.move_to(Point::new(attr_f64(node, "x1", 0.0), attr_f64(node, "y1", 0.0)));
            p.line_to(Point::new(attr_f64(node, "x2", 0.0), attr_f64(node, "y2", 0.0)));
            Some(p)
        }
        "polyline" | "polygon" => node.attribute("points").and_then(|s| {
            let nums = parse_number_list(s);
            if nums.len() < 4 {
                return None;
            }
            let mut p = BezPath::new();
            p.move_to(Point::new(nums[0], nums[1]));
            let mut i = 2;
            while i + 1 < nums.len() {
                p.line_to(Point::new(nums[i], nums[i + 1]));
                i += 2;
            }
            if tag == "polygon" {
                p.close_path();
            }
            Some(p)
        }),
        _ => None,
    };

    let Some(mut path) = local_path else {
        return;
    };
    if path.elements().is_empty() {
        return;
    }
    let local_bbox = path.bounding_box();
    path.apply_affine(tf);

    let fill = style
        .fill
        .as_deref()
        .and_then(|f| resolve_fill_attr(f, local_bbox, tf, style.opacity * style.fill_opacity, gradients));
    let stroke = style.stroke.as_deref().and_then(|s| {
        if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("transparent") {
            return None;
        }
        let mut c = parse_color(s)?;
        c.a = (f64::from(c.a) * style.opacity * style.stroke_opacity)
            .round()
            .clamp(0.0, 255.0) as u8;
        if c.a == 0 || style.stroke_width <= 0.0 {
            return None;
        }
        let mut st = StrokeStyle::new(ColorRef::Literal(c), style.stroke_width);
        st.cap = style.stroke_cap;
        st.join = style.stroke_join;
        Some(st)
    });

    if fill.is_some() || stroke.is_some() {
        out.push(VectorShape {
            id: ElementId::new(),
            path: SerializableBezPath::from(&path),
            fill,
            stroke,
            fill_rule: style.fill_rule,
        });
    }
}

fn resolve_fill_attr(
    val: &str,
    local_bbox: Rect,
    tf: Affine,
    alpha_mul: f64,
    gradients: &HashMap<String, SvgGradient>,
) -> Option<FillStyle> {
    let trimmed = val.trim();
    if trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("transparent") {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("url(#")
        && let Some(id) = rest.strip_suffix(')')
        && let Some(grad) = gradients.get(id.trim())
    {
        return Some(match grad {
            SvgGradient::Linear {
                x1,
                y1,
                x2,
                y2,
                stops,
                extend,
                user_space,
            } => {
                let (p0, p1) = if *user_space {
                    (tf * Point::new(*x1, *y1), tf * Point::new(*x2, *y2))
                } else {
                    let bx = local_bbox.x0;
                    let by = local_bbox.y0;
                    let bw = local_bbox.width().max(1.0);
                    let bh = local_bbox.height().max(1.0);
                    (
                        tf * Point::new(bx + x1 * bw, by + y1 * bh),
                        tf * Point::new(bx + x2 * bw, by + y2 * bh),
                    )
                };
                FillStyle::LinearGradient {
                    start: [p0.x, p0.y],
                    end: [p1.x, p1.y],
                    stops: stops.clone(),
                    extend: *extend,
                }
            }
            SvgGradient::Radial {
                cx,
                cy,
                r,
                stops,
                extend,
                user_space,
            } => {
                let (center, radius) = if *user_space {
                    (tf * Point::new(*cx, *cy), r.max(1.0))
                } else {
                    let bw = local_bbox.width().max(1.0);
                    let bh = local_bbox.height().max(1.0);
                    (
                        tf * Point::new(local_bbox.x0 + cx * bw, local_bbox.y0 + cy * bh),
                        (r * bw.max(bh)).max(1.0),
                    )
                };
                FillStyle::RadialGradient {
                    center: [center.x, center.y],
                    radius,
                    focal_point: None,
                    stops: stops.clone(),
                    extend: *extend,
                }
            }
        });
    }
    let mut c = parse_color(trimmed)?;
    c.a = (f64::from(c.a) * alpha_mul).round().clamp(0.0, 255.0) as u8;
    (c.a > 0).then_some(FillStyle::Solid(ColorRef::Literal(c)))
}

fn apply_node_style(parent: &InheritedStyle, node: &Node<'_, '_>) -> InheritedStyle {
    let mut s = parent.clone();
    let inline = parse_inline_style(node.attribute("style").unwrap_or(""));
    let get = |name: &str| -> Option<&str> {
        inline
            .get(name)
            .map(String::as_str)
            .or_else(|| node.attribute(name))
    };
    if let Some(v) = get("fill") {
        s.fill = Some(v.trim().to_string());
    }
    if let Some(v) = get("stroke") {
        s.stroke = Some(v.trim().to_string());
    }
    if let Some(v) = get("stroke-width").and_then(parse_length) {
        s.stroke_width = v.max(0.0);
    }
    if let Some(v) = get("stroke-linecap") {
        s.stroke_cap = match v.trim() {
            "round" => StrokeCap::Round,
            "square" => StrokeCap::Square,
            _ => StrokeCap::Butt,
        };
    }
    if let Some(v) = get("stroke-linejoin") {
        s.stroke_join = match v.trim() {
            "round" => StrokeJoin::Round,
            "bevel" => StrokeJoin::Bevel,
            _ => StrokeJoin::Miter,
        };
    }
    if let Some(v) = get("fill-rule") {
        s.fill_rule = if v.trim().eq_ignore_ascii_case("evenodd") {
            FillRule::EvenOdd
        } else {
            FillRule::NonZero
        };
    }
    if let Some(v) = get("opacity").and_then(|v| v.trim().parse::<f64>().ok()) {
        s.opacity *= v.clamp(0.0, 1.0);
    }
    if let Some(v) = get("fill-opacity").and_then(|v| v.trim().parse::<f64>().ok()) {
        s.fill_opacity *= v.clamp(0.0, 1.0);
    }
    if let Some(v) = get("stroke-opacity").and_then(|v| v.trim().parse::<f64>().ok()) {
        s.stroke_opacity *= v.clamp(0.0, 1.0);
    }
    s
}

fn parse_inline_style(style: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in style.split(';') {
        if let Some((k, v)) = pair.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn attr_f64(node: &Node<'_, '_>, name: &str, default: f64) -> f64 {
    node.attribute(name)
        .and_then(parse_length)
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

fn parse_length(s: &str) -> Option<f64> {
    let t = s
        .trim()
        .trim_end_matches("px")
        .trim_end_matches("pt")
        .trim();
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_offset(s: &str) -> f32 {
    let t = s.trim();
    if let Some(p) = t.strip_suffix('%') {
        (p.trim().parse::<f32>().unwrap_or(0.0) / 100.0).clamp(0.0, 1.0)
    } else {
        t.parse::<f32>().unwrap_or(0.0).clamp(0.0, 1.0)
    }
}

fn parse_coord_or_ratio(s: &str) -> Option<f64> {
    let t = s.trim();
    if let Some(p) = t.strip_suffix('%') {
        p.trim().parse::<f64>().ok().map(|v| v / 100.0)
    } else {
        parse_length(t)
    }
}

fn parse_color(s: &str) -> Option<ColorRgba8> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix('#') {
        return match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(ColorRgba8::new(r, g, b, 255))
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(ColorRgba8::new(r, g, b, 255))
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(ColorRgba8::new(r, g, b, a))
            }
            _ => None,
        };
    }
    if let Some(inner) = t.strip_prefix("rgb(").and_then(|r| r.strip_suffix(')')) {
        let parts: Vec<f64> = inner
            .split(',')
            .filter_map(|p| p.trim().parse::<f64>().ok())
            .collect();
        if parts.len() == 3 {
            return Some(ColorRgba8::new(
                parts[0].round().clamp(0.0, 255.0) as u8,
                parts[1].round().clamp(0.0, 255.0) as u8,
                parts[2].round().clamp(0.0, 255.0) as u8,
                255,
            ));
        }
    }
    match t.to_ascii_lowercase().as_str() {
        "black" => Some(ColorRgba8::new(0, 0, 0, 255)),
        "white" => Some(ColorRgba8::new(255, 255, 255, 255)),
        "red" => Some(ColorRgba8::new(255, 0, 0, 255)),
        "green" => Some(ColorRgba8::new(0, 128, 0, 255)),
        "lime" => Some(ColorRgba8::new(0, 255, 0, 255)),
        "blue" => Some(ColorRgba8::new(0, 0, 255, 255)),
        "yellow" => Some(ColorRgba8::new(255, 255, 0, 255)),
        "cyan" | "aqua" => Some(ColorRgba8::new(0, 255, 255, 255)),
        "magenta" | "fuchsia" => Some(ColorRgba8::new(255, 0, 255, 255)),
        "orange" => Some(ColorRgba8::new(255, 165, 0, 255)),
        "purple" => Some(ColorRgba8::new(128, 0, 128, 255)),
        "gray" | "grey" => Some(ColorRgba8::new(128, 128, 128, 255)),
        _ => None,
    }
}

fn parse_transform_list(s: &str) -> Affine {
    let mut acc = Affine::IDENTITY;
    let mut rest = s.trim();
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let Some(close) = rest[open + 1..].find(')') else {
            break;
        };
        let args = parse_number_list(&rest[open + 1..open + 1 + close]);
        let tf = match name {
            "matrix" if args.len() == 6 => {
                Affine::new([args[0], args[1], args[2], args[3], args[4], args[5]])
            }
            "translate" if !args.is_empty() => {
                Affine::translate((args[0], args.get(1).copied().unwrap_or(0.0)))
            }
            "scale" if !args.is_empty() => {
                Affine::scale_non_uniform(args[0], args.get(1).copied().unwrap_or(args[0]))
            }
            "rotate" if !args.is_empty() => {
                let rad = args[0].to_radians();
                if args.len() >= 3 {
                    Affine::translate((args[1], args[2]))
                        * Affine::rotate(rad)
                        * Affine::translate((-args[1], -args[2]))
                } else {
                    Affine::rotate(rad)
                }
            }
            "skewX" if !args.is_empty() => Affine::skew(args[0].to_radians().tan(), 0.0),
            "skewY" if !args.is_empty() => Affine::skew(0.0, args[0].to_radians().tan()),
            _ => Affine::IDENTITY,
        };
        acc *= tf;
        rest = &rest[open + 1 + close + 1..];
    }
    acc
}

fn parse_number_list(s: &str) -> Vec<f64> {
    let mut p = SvgDParser::new(s);
    let mut out = Vec::new();
    while let Some(v) = p.next_number() {
        out.push(v);
    }
    out
}

fn parse_svg_d(d: &str) -> Result<BezPath, VectorError> {
    let mut p = SvgDParser::new(d);
    let mut path = BezPath::new();
    let mut cmd = b'\0';
    let mut cur = Point::ZERO;
    let mut start = Point::ZERO;
    let mut last_ctrl: Option<Point> = None;
    let mut last_cmd = b'\0';

    while let Some(ch) = p.peek_non_ws() {
        if ch.is_ascii_alphabetic() {
            cmd = ch;
            p.pos += 1;
        } else if cmd == b'\0' {
            break;
        }

        match cmd {
            b'M' | b'm' => {
                let Some(x) = p.next_number() else { break };
                let Some(y) = p.next_number() else { break };
                let pt = if cmd == b'm' {
                    Point::new(cur.x + x, cur.y + y)
                } else {
                    Point::new(x, y)
                };
                path.move_to(pt);
                cur = pt;
                start = pt;
                last_ctrl = None;
                last_cmd = cmd;
                cmd = if cmd == b'm' { b'l' } else { b'L' };
            }
            b'L' | b'l' => {
                let Some(x) = p.next_number() else { break };
                let Some(y) = p.next_number() else { break };
                let pt = if cmd == b'l' {
                    Point::new(cur.x + x, cur.y + y)
                } else {
                    Point::new(x, y)
                };
                path.line_to(pt);
                cur = pt;
                last_ctrl = None;
                last_cmd = cmd;
            }
            b'H' | b'h' => {
                let Some(x) = p.next_number() else { break };
                let pt = Point::new(if cmd == b'h' { cur.x + x } else { x }, cur.y);
                path.line_to(pt);
                cur = pt;
                last_ctrl = None;
                last_cmd = cmd;
            }
            b'V' | b'v' => {
                let Some(y) = p.next_number() else { break };
                let pt = Point::new(cur.x, if cmd == b'v' { cur.y + y } else { y });
                path.line_to(pt);
                cur = pt;
                last_ctrl = None;
                last_cmd = cmd;
            }
            b'C' | b'c' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    p.next_number(),
                    p.next_number(),
                    p.next_number(),
                    p.next_number(),
                    p.next_number(),
                    p.next_number(),
                ) else {
                    break;
                };
                let (c1, c2, pt) = if cmd == b'c' {
                    (
                        Point::new(cur.x + x1, cur.y + y1),
                        Point::new(cur.x + x2, cur.y + y2),
                        Point::new(cur.x + x, cur.y + y),
                    )
                } else {
                    (Point::new(x1, y1), Point::new(x2, y2), Point::new(x, y))
                };
                path.curve_to(c1, c2, pt);
                last_ctrl = Some(c2);
                cur = pt;
                last_cmd = cmd;
            }
            b'S' | b's' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) = (
                    p.next_number(),
                    p.next_number(),
                    p.next_number(),
                    p.next_number(),
                ) else {
                    break;
                };
                let c1 = if matches!(last_cmd, b'C' | b'c' | b'S' | b's') {
                    last_ctrl
                        .map(|lc| Point::new(2.0 * cur.x - lc.x, 2.0 * cur.y - lc.y))
                        .unwrap_or(cur)
                } else {
                    cur
                };
                let (c2, pt) = if cmd == b's' {
                    (
                        Point::new(cur.x + x2, cur.y + y2),
                        Point::new(cur.x + x, cur.y + y),
                    )
                } else {
                    (Point::new(x2, y2), Point::new(x, y))
                };
                path.curve_to(c1, c2, pt);
                last_ctrl = Some(c2);
                cur = pt;
                last_cmd = cmd;
            }
            b'Q' | b'q' => {
                let (Some(x1), Some(y1), Some(x), Some(y)) = (
                    p.next_number(),
                    p.next_number(),
                    p.next_number(),
                    p.next_number(),
                ) else {
                    break;
                };
                let (c1, pt) = if cmd == b'q' {
                    (
                        Point::new(cur.x + x1, cur.y + y1),
                        Point::new(cur.x + x, cur.y + y),
                    )
                } else {
                    (Point::new(x1, y1), Point::new(x, y))
                };
                path.quad_to(c1, pt);
                last_ctrl = Some(c1);
                cur = pt;
                last_cmd = cmd;
            }
            b'T' | b't' => {
                let (Some(x), Some(y)) = (p.next_number(), p.next_number()) else {
                    break;
                };
                let c1 = if matches!(last_cmd, b'Q' | b'q' | b'T' | b't') {
                    last_ctrl
                        .map(|lc| Point::new(2.0 * cur.x - lc.x, 2.0 * cur.y - lc.y))
                        .unwrap_or(cur)
                } else {
                    cur
                };
                let pt = if cmd == b't' {
                    Point::new(cur.x + x, cur.y + y)
                } else {
                    Point::new(x, y)
                };
                path.quad_to(c1, pt);
                last_ctrl = Some(c1);
                cur = pt;
                last_cmd = cmd;
            }
            b'A' | b'a' => {
                let (Some(rx), Some(ry), Some(xrot), Some(large), Some(sweep), Some(x), Some(y)) = (
                    p.next_number(),
                    p.next_number(),
                    p.next_number(),
                    p.next_flag(),
                    p.next_flag(),
                    p.next_number(),
                    p.next_number(),
                ) else {
                    break;
                };
                let pt = if cmd == b'a' {
                    Point::new(cur.x + x, cur.y + y)
                } else {
                    Point::new(x, y)
                };
                emit_svg_arc(&mut path, cur, pt, rx, ry, xrot, large, sweep);
                cur = pt;
                last_ctrl = None;
                last_cmd = cmd;
            }
            b'Z' | b'z' => {
                path.close_path();
                cur = start;
                last_ctrl = None;
                last_cmd = cmd;
                cmd = b'\0';
            }
            _ => {
                p.pos += 1;
            }
        }
    }

    Ok(path)
}

#[allow(clippy::too_many_arguments)]
fn emit_svg_arc(
    path: &mut BezPath,
    p1: Point,
    p2: Point,
    mut rx: f64,
    mut ry: f64,
    x_rot_deg: f64,
    large_arc: bool,
    sweep: bool,
) {
    if p1.distance(p2) <= 1e-6 {
        return;
    }
    rx = rx.abs();
    ry = ry.abs();
    if rx <= 1e-6 || ry <= 1e-6 {
        path.line_to(p2);
        return;
    }
    let phi = x_rot_deg.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let dx = (p1.x - p2.x) * 0.5;
    let dy = (p1.y - p2.y) * 0.5;
    let x1p = cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;

    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }

    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let den = (rx2 * y1p2 + ry2 * x1p2).max(1e-12);
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let coef = sign * (num / den).sqrt();
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * (-ry * x1p / rx);

    let cx = cos_phi * cxp - sin_phi * cyp + (p1.x + p2.x) * 0.5;
    let cy = sin_phi * cxp + cos_phi * cyp + (p1.y + p2.y) * 0.5;

    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| -> f64 {
        let dot = ux * vx + uy * vy;
        let det = ux * vy - uy * vx;
        det.atan2(dot)
    };
    let u = ((x1p - cxp) / rx, (y1p - cyp) / ry);
    let v = ((-x1p - cxp) / rx, (-y1p - cyp) / ry);
    let theta1 = angle(1.0, 0.0, u.0, u.1);
    let mut dtheta = angle(u.0, u.1, v.0, v.1);
    if !sweep && dtheta > 0.0 {
        dtheta -= TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += TAU;
    }

    let segs = ((dtheta.abs() / (PI * 0.5)).ceil() as usize).max(1);
    let dt = dtheta / segs as f64;
    let alpha = (4.0 / 3.0) * (dt * 0.25).tan();

    let to_pt = |t: f64| -> Point {
        let ex = rx * t.cos();
        let ey = ry * t.sin();
        Point::new(cx + cos_phi * ex - sin_phi * ey, cy + sin_phi * ex + cos_phi * ey)
    };
    let to_deriv = |t: f64| -> Vec2 {
        let dx = -rx * t.sin();
        let dy = ry * t.cos();
        Vec2::new(cos_phi * dx - sin_phi * dy, sin_phi * dx + cos_phi * dy)
    };

    let mut t0 = theta1;
    let mut q0 = to_pt(t0);
    for _ in 0..segs {
        let t1 = t0 + dt;
        let q1 = to_pt(t1);
        let d0 = to_deriv(t0) * alpha;
        let d1 = to_deriv(t1) * alpha;
        path.curve_to(q0 + d0, q1 - d1, q1);
        t0 = t1;
        q0 = q1;
    }
}

struct SvgDParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> SvgDParser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn skip_sep(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n' | b',')
        {
            self.pos += 1;
        }
    }

    fn peek_non_ws(&mut self) -> Option<u8> {
        self.skip_sep();
        self.bytes.get(self.pos).copied()
    }

    fn next_flag(&mut self) -> Option<bool> {
        self.skip_sep();
        let b = *self.bytes.get(self.pos)?;
        if b == b'0' || b == b'1' {
            self.pos += 1;
            Some(b == b'1')
        } else {
            None
        }
    }

    fn next_number(&mut self) -> Option<f64> {
        self.skip_sep();
        let start = self.pos;
        if self.pos >= self.bytes.len() {
            return None;
        }
        if matches!(self.bytes[self.pos], b'+' | b'-') {
            self.pos += 1;
        }
        let mut has_digit = false;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            has_digit = true;
            self.pos += 1;
        }
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                has_digit = true;
                self.pos += 1;
            }
        }
        if !has_digit {
            self.pos = start;
            return None;
        }
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'e' | b'E') {
            let exp_start = self.pos;
            self.pos += 1;
            if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            let mut exp_digits = false;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                exp_digits = true;
                self.pos += 1;
            }
            if !exp_digits {
                self.pos = exp_start;
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        slice.parse::<f64>().ok().filter(|v| v.is_finite())
    }
}
