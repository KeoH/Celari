use std::time::Instant;

use celaryr_model::{
    ColorRgba8, ColorRef, ElementId, FillRule, FillStyle, PathElement, PlanarShapeGraph,
    SerializableBezPath, StrokeStyle, Transform2D, VectorGroup, VectorShape,
};
use kurbo::{BezPath, PathEl, Point, Rect, Shape, Vec2};
use proptest::prelude::*;

use celaryr_vector::{
    BrushConfig, BrushSample, CurveDragOptions, EndpointEnd, EraserMode, EraserStroke,
    GapCloseSize, MarqueeMode, Phase3BPlanarFloodFillStub, PlanarFloodFill, SpatialIndex,
    StabilizerConfig, StrokeStabilizer, VectorError, apply_paint_bucket, closest_segment_on_path,
    deform_path_segment, ellipse_in_rect, erase_circle_from_groups, erase_stroke_from_groups,
    eval_segment_at, expand_brush_stroke, find_fill_target, fit_polyline_to_bezpath,
    join_open_vector_groups, line_path, oval_path, rect_path, reverse_open_path,
    rounded_rect_path, stabilize_and_fit, weld_open_paths,
};

fn assert_all_finite(path: &BezPath) {
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => {
                assert!(p.x.is_finite() && p.y.is_finite(), "non-finite point: {p:?}");
            }
            PathEl::QuadTo(p1, p2) => {
                assert!(
                    p1.x.is_finite() && p1.y.is_finite() && p2.x.is_finite() && p2.y.is_finite(),
                    "non-finite quad: {p1:?}, {p2:?}"
                );
            }
            PathEl::CurveTo(p1, p2, p3) => {
                assert!(
                    p1.x.is_finite()
                        && p1.y.is_finite()
                        && p2.x.is_finite()
                        && p2.y.is_finite()
                        && p3.x.is_finite()
                        && p3.y.is_finite(),
                    "non-finite cubic: {p1:?}, {p2:?}, {p3:?}"
                );
            }
            PathEl::ClosePath => {}
        }
    }
}

fn make_shape(path: BezPath, fill: Option<FillStyle>, stroke: Option<StrokeStyle>) -> VectorShape {
    VectorShape {
        id: ElementId::new(),
        path: SerializableBezPath::from(path),
        fill,
        stroke,
        fill_rule: FillRule::NonZero,
    }
}

fn solid_red() -> FillStyle {
    FillStyle::Solid(ColorRef::Literal(ColorRgba8::new(220, 40, 40, 255)))
}

fn solid_blue() -> FillStyle {
    FillStyle::Solid(ColorRef::Literal(ColorRgba8::new(40, 80, 220, 255)))
}

fn black_stroke(width: f64) -> StrokeStyle {
    StrokeStyle::new(ColorRef::Literal(ColorRgba8::BLACK), width)
}

#[test]
fn pencil_stabilizer_and_curve_fit() {
    let mut stab = StrokeStabilizer::new(StabilizerConfig {
        smoothing: 0.6,
        lazy_radius: 0.0,
        min_distance: 1.0,
        fit_accuracy: 0.75,
        use_optimal_fit: true,
    });

    // Feed noisy sine wave + NaN poison sample
    for i in 0..40 {
        let x = i as f64 * 4.0;
        let jitter = if i % 2 == 0 { 2.0 } else { -2.0 };
        let y = (x * 0.05).sin() * 30.0 + jitter;
        stab.push(x, y);
        if i == 15 {
            assert!(stab.push(f64::NAN, 10.0).is_none());
            assert!(stab.push(10.0, f64::INFINITY).is_none());
        }
    }
    let path = stab.finish_to_bezpath();
    assert!(!path.elements().is_empty());
    assert_all_finite(&path);

    // Lazy brush radius holds until pointer leaves the radius
    let mut lazy = StrokeStabilizer::new(StabilizerConfig {
        smoothing: 0.0,
        lazy_radius: 10.0,
        min_distance: 0.5,
        fit_accuracy: 1.0,
        use_optimal_fit: false,
    });
    assert!(lazy.push(0.0, 0.0).is_some());
    assert!(lazy.push(3.0, 4.0).is_none()); // dist 5 <= 10
    assert!(lazy.push(20.0, 0.0).is_some()); // dist 20 > 10
    let pts = lazy.finish();
    assert_eq!(pts.len(), 2);
    assert!((pts[1].x - 10.0).abs() < 1e-6);

    // Edge cases for fit_polyline_to_bezpath
    assert!(fit_polyline_to_bezpath(&[], 1.0, true).is_empty());
    assert_eq!(
        fit_polyline_to_bezpath(&[Point::new(5.0, 6.0)], 1.0, true)
            .elements()
            .len(),
        1
    );
    let sharp = vec![
        Point::new(0.0, 0.0),
        Point::new(50.0, 0.0),
        Point::new(50.0, 50.0),
        Point::new(100.0, 50.0),
    ];
    let fitted = fit_polyline_to_bezpath(&sharp, 0.5, true);
    assert_all_finite(&fitted);
    assert!(fitted.segments().count() >= 2);
}

#[test]
fn brush_expansion_covers_variable_pressure_and_degenerates() {
    let cfg = BrushConfig {
        min_width: 2.0,
        max_width: 20.0,
        arc_tolerance: 0.1,
        min_sample_distance: 0.5,
        ..BrushConfig::default()
    };

    // Empty / zero-width / NaN
    assert!(expand_brush_stroke(&[], &cfg).is_empty());
    assert!(
        expand_brush_stroke(
            &[BrushSample::new(f64::NAN, 0.0, 0.5)],
            &cfg
        )
        .is_empty()
    );
    assert!(
        expand_brush_stroke(
            &[BrushSample::new(0.0, 0.0, 0.5), BrushSample::new(10.0, 0.0, 0.5)],
            &BrushConfig {
                min_width: 0.0,
                max_width: 0.0,
                ..cfg
            }
        )
        .is_empty()
    );

    // Single tap produces closed circle
    let dot = expand_brush_stroke(&[BrushSample::new(50.0, 50.0, 1.0)], &cfg);
    assert_all_finite(&dot);
    assert!(matches!(dot.elements().last(), Some(PathEl::ClosePath)));
    assert_ne!(dot.winding(Point::new(50.0, 50.0)), 0);

    // Variable pressure curved stroke
    let samples = vec![
        BrushSample::new(0.0, 0.0, 0.1),
        BrushSample::new(20.0, 5.0, 0.5),
        BrushSample::new(45.0, 20.0, 1.0),
        BrushSample::new(70.0, 15.0, 0.7),
        BrushSample::new(100.0, 0.0, 0.15),
    ];
    let outline = expand_brush_stroke(&samples, &cfg);
    assert_all_finite(&outline);
    assert!(matches!(outline.elements().last(), Some(PathEl::ClosePath)));
    assert!(outline.area().abs() > 100.0);
    // Center of thick sample should be inside the expanded contour
    assert_ne!(outline.winding(Point::new(45.0, 20.0)), 0);
    assert_eq!(outline.winding(Point::new(45.0, 200.0)), 0);

    // Engulfed disk case: large disk followed by smaller disk inside it
    let engulfed = vec![
        BrushSample::new(0.0, 0.0, 1.0),  // r = 10
        BrushSample::new(2.0, 0.0, 0.0),  // r = 1 (inside r=10)
        BrushSample::new(30.0, 0.0, 0.5), // r = 5.5
    ];
    let engulfed_out = expand_brush_stroke(&engulfed, &cfg);
    assert_all_finite(&engulfed_out);
    assert_ne!(engulfed_out.winding(Point::new(0.0, 0.0)), 0);
}

#[test]
fn primitives_generate_clean_paths() {
    let r = rect_path(Rect::new(10.0, 20.0, 110.0, 70.0), 0.0).unwrap();
    assert_all_finite(&r);
    assert_eq!(r.segments().count(), 4);
    assert_ne!(r.winding(Point::new(50.0, 40.0)), 0);

    let rr = rect_path(Rect::new(0.0, 0.0, 100.0, 80.0), 12.0).unwrap();
    assert_all_finite(&rr);
    assert!(rr.segments().count() >= 4);
    assert_ne!(rr.winding(Point::new(50.0, 40.0)), 0);
    // Corner at (1, 1) should be outside rounded corner of radius 12
    assert_eq!(rr.winding(Point::new(1.0, 1.0)), 0);

    let rrr = rounded_rect_path(
        Rect::new(0.0, 0.0, 50.0, 50.0),
        kurbo::RoundedRectRadii::new(5.0, 10.0, 15.0, 0.0),
    )
    .unwrap();
    assert_all_finite(&rrr);

    let oval = oval_path(Point::new(50.0, 50.0), Vec2::new(30.0, 20.0)).unwrap();
    assert_all_finite(&oval);
    assert_ne!(oval.winding(Point::new(50.0, 50.0)), 0);
    assert_eq!(oval.winding(Point::new(85.0, 50.0)), 0);

    let ein = ellipse_in_rect(Rect::new(0.0, 0.0, 40.0, 20.0)).unwrap();
    assert_all_finite(&ein);
    assert_ne!(ein.winding(Point::new(20.0, 10.0)), 0);

    let line = line_path(Point::new(0.0, 0.0), Point::new(100.0, 50.0)).unwrap();
    assert_all_finite(&line);
    assert_eq!(line.segments().count(), 1);

    assert!(rect_path(Rect::new(f64::NAN, 0.0, 10.0, 10.0), 0.0).is_err());
    assert!(line_path(Point::new(f64::INFINITY, 0.0), Point::ZERO).is_err());
}

#[test]
fn curve_edit_promotes_and_deforms_with_anchored_endpoints() {
    // 1. LineTo promoted to QuadTo
    let line = line_path(Point::new(0.0, 0.0), Point::new(100.0, 0.0)).unwrap();
    let hit = closest_segment_on_path(&line, Point::new(50.0, 4.0), 0.1).unwrap();
    assert_eq!(hit.segment_index, 0);
    assert!((hit.t - 0.5).abs() < 1e-3);

    let delta = Vec2::new(0.0, 25.0);
    let curved = deform_path_segment(&line, 0, 0.5, delta, CurveDragOptions::default()).unwrap();
    assert_all_finite(&curved);
    assert!(matches!(curved.elements()[1], PathEl::QuadTo(_, _)));
    let moved_pt = eval_segment_at(&curved, 0, 0.5).unwrap();
    assert!(moved_pt.distance(Point::new(50.0, 25.0)) < 1e-6);
    assert!(eval_segment_at(&curved, 0, 0.0).unwrap().distance(Point::ZERO) < 1e-9);
    assert!(eval_segment_at(&curved, 0, 1.0).unwrap().distance(Point::new(100.0, 0.0)) < 1e-9);

    // 2. LineTo promoted to CurveTo
    let cubic = deform_path_segment(
        &line,
        0,
        0.5,
        delta,
        CurveDragOptions {
            promote_line_to_cubic: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(cubic.elements()[1], PathEl::CurveTo(_, _, _)));
    assert!(eval_segment_at(&cubic, 0, 0.5).unwrap().distance(Point::new(50.0, 25.0)) < 1e-6);

    // 3. Deform existing CubicBez at t = 0.35
    let t = 0.35;
    let before = eval_segment_at(&cubic, 0, t).unwrap();
    let drag2 = Vec2::new(12.0, -18.0);
    let deformed2 = deform_path_segment(&cubic, 0, t, drag2, CurveDragOptions::default()).unwrap();
    let after = eval_segment_at(&deformed2, 0, t).unwrap();
    assert!((after - before - drag2).hypot() < 1e-6);
    assert!(eval_segment_at(&deformed2, 0, 0.0).unwrap().distance(Point::ZERO) < 1e-9);
    assert!(eval_segment_at(&deformed2, 0, 1.0).unwrap().distance(Point::new(100.0, 0.0)) < 1e-9);

    // 4. Deforming closing segment preserves closure
    let mut tri = BezPath::new();
    tri.move_to((0.0, 0.0));
    tri.line_to((100.0, 0.0));
    tri.line_to((50.0, 80.0));
    tri.close_path();
    let bent_tri = deform_path_segment(&tri, 2, 0.5, Vec2::new(-15.0, 0.0), Default::default()).unwrap();
    assert!(matches!(bent_tri.elements().last(), Some(PathEl::ClosePath)));
    assert_eq!(bent_tri.segments().count(), 3);

    // 5. Error handling
    assert!(matches!(
        deform_path_segment(&line, 5, 0.5, delta, Default::default()),
        Err(VectorError::InvalidSegmentIndex { .. })
    ));
    assert!(matches!(
        deform_path_segment(&line, 0, 1.5, delta, Default::default()),
        Err(VectorError::InvalidParameter(_))
    ));
}

#[test]
fn eraser_modes_split_strokes_and_clear_fills() {
    // Normal mode splits an open stroked line
    let line = line_path(Point::new(0.0, 0.0), Point::new(100.0, 0.0)).unwrap();
    let mut groups = vec![VectorGroup {
        id: ElementId::new(),
        shapes: vec![make_shape(line, None, Some(black_stroke(4.0)))],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    }];
    let rep = erase_circle_from_groups(&mut groups, Point::new(50.0, 0.0), 10.0, EraserMode::Normal);
    assert_eq!(rep.shapes_split, 1);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].shapes.len(), 2);
    for s in &groups[0].shapes {
        assert_all_finite(&s.path.to_kurbo());
    }

    // StrokesOnly vs FillsOnly (carving a hole + full erase) on a shape with both fill and stroke
    let box_path = rect_path(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0).unwrap();
    let mut g_fill_only = vec![VectorGroup {
        id: ElementId::new(),
        shapes: vec![make_shape(
            box_path.clone(),
            Some(solid_red()),
            Some(black_stroke(4.0)),
        )],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    }];
    let rep_fill = erase_circle_from_groups(
        &mut g_fill_only,
        Point::new(50.0, 50.0),
        10.0,
        EraserMode::FillsOnly,
    );
    assert_eq!(rep_fill.fills_carved, 1);
    let carved_path = g_fill_only[0].shapes[0].path.to_kurbo();
    assert_all_finite(&carved_path);
    // Center point is carved out (even winding); corner remains filled (odd winding).
    assert_eq!(carved_path.winding(Point::new(50.0, 50.0)) % 2, 0);
    assert_ne!(carved_path.winding(Point::new(10.0, 10.0)) % 2, 0);
    // Original stroke remains intact on top.
    assert!(g_fill_only[0].shapes.iter().any(|s| s.stroke.is_some()));

    // Full-cover erase clears fill completely while keeping the stroke.
    let mut g_full_clear = vec![VectorGroup {
        id: ElementId::new(),
        shapes: vec![make_shape(
            box_path.clone(),
            Some(solid_red()),
            Some(black_stroke(4.0)),
        )],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    }];
    let rep_clear = erase_circle_from_groups(
        &mut g_full_clear,
        Point::new(50.0, 50.0),
        120.0,
        EraserMode::FillsOnly,
    );
    assert_eq!(rep_clear.fills_cleared, 1);
    assert!(g_full_clear[0].shapes[0].fill.is_none());
    assert!(g_full_clear[0].shapes[0].stroke.is_some());

    let mut g_stroke_only = vec![VectorGroup {
        id: ElementId::new(),
        shapes: vec![make_shape(
            box_path,
            Some(solid_red()),
            Some(black_stroke(4.0)),
        )],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    }];
    let rep_stroke = erase_stroke_from_groups(
        &mut g_stroke_only,
        &EraserStroke::new(vec![Point::new(50.0, -5.0), Point::new(50.0, 15.0)], 8.0),
        EraserMode::StrokesOnly,
    );
    assert_eq!(rep_stroke.strokes_cleared, 1);
    // Original filled shape retained without stroke + remaining stroke contour kept
    assert!(g_stroke_only[0].shapes[0].fill.is_some());
    assert!(g_stroke_only[0].shapes[0].stroke.is_none());
    assert!(g_stroke_only[0].shapes.len() >= 2);
}

#[test]
fn paint_bucket_hits_topmost_closed_shape_and_stub_errors() {
    let bottom = make_shape(
        rect_path(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0).unwrap(),
        Some(solid_red()),
        None,
    );
    let top = make_shape(
        rect_path(Rect::new(25.0, 25.0, 75.0, 75.0), 0.0).unwrap(),
        None,
        Some(black_stroke(2.0)),
    );
    let open = make_shape(
        line_path(Point::new(0.0, 0.0), Point::new(100.0, 100.0)).unwrap(),
        None,
        Some(black_stroke(2.0)),
    );

    let bottom_id = bottom.id;
    let top_id = top.id;

    let mut groups = vec![VectorGroup {
        id: ElementId::new(),
        shapes: vec![bottom, top, open],
        transform: Transform2D {
            x: 10.0,
            y: 20.0,
            ..Transform2D::IDENTITY
        },
        is_drawing_object: false,
    }];

    // Inside both -> hits `top` (respecting translation (10, 20))
    let hit = find_fill_target(&groups, Point::new(60.0, 70.0)).unwrap();
    assert_eq!(hit.shape_id, top_id);

    // Only inside `bottom`
    let hit2 = apply_paint_bucket(&mut groups, Point::new(20.0, 30.0), solid_blue()).unwrap();
    assert_eq!(hit2.shape_id, bottom_id);
    assert_eq!(groups[0].shapes[0].fill, Some(solid_blue()));

    // Outside everything
    assert!(find_fill_target(&groups, Point::new(500.0, 500.0)).is_none());

    // Phase 3B stub returns explicit UnsupportedPlanarOperation
    let mut planar = PlanarShapeGraph::default();
    let stub = Phase3BPlanarFloodFillStub;
    let err = stub
        .flood_fill(&mut planar, Point::ZERO, solid_red(), GapCloseSize::Medium)
        .unwrap_err();
    assert!(matches!(err, VectorError::UnsupportedPlanarOperation(_)));
}

#[test]
fn spatial_index_handles_10000_segments_quickly() {
    // 2,500 rectangles * 4 segments each = 10,000 segments
    let mut shapes = Vec::with_capacity(2_500);
    for row in 0..50 {
        for col in 0..50 {
            let x = col as f64 * 20.0;
            let y = row as f64 * 20.0;
            let r = rect_path(Rect::new(x, y, x + 12.0, y + 12.0), 0.0).unwrap();
            shapes.push(make_shape(r, Some(solid_red()), Some(black_stroke(1.0))));
        }
    }
    let groups = vec![VectorGroup {
        id: ElementId::new(),
        shapes,
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    }];

    let index = SpatialIndex::build(&groups);
    assert_eq!(index.object_count(), 2_500);
    assert_eq!(index.segment_count(), 10_000);

    // Point hit test
    let hits = index.hit_test_point(Point::new(206.0, 306.0), 2.0);
    assert_eq!(hits.len(), 1);

    // Nearest edge query
    let edge = index.nearest_edge(Point::new(200.5, 306.0), 5.0).unwrap();
    assert!(edge.distance < 1.0);

    // Marquee selection (rect starts at -1.0 to account for 0.5px stroke padding on row/col 0)
    let marquee = index.marquee_select(Rect::new(-1.0, -1.0, 35.0, 35.0), MarqueeMode::Contained);
    assert_eq!(marquee.len(), 4); // (0,0), (20,0), (0,20), (20,20)
    let marquee_cross =
        index.marquee_select(Rect::new(5.0, 5.0, 25.0, 25.0), MarqueeMode::Intersecting);
    assert_eq!(marquee_cross.len(), 4);

    // Measure average query latency across 200 queries
    let start = Instant::now();
    for i in 0..200 {
        let p = Point::new((i % 50) as f64 * 20.0 + 6.0, (i / 50) as f64 * 20.0 + 6.0);
        let _ = index.hit_test_point(p, 2.0);
        let _ = index.nearest_edge(p, 10.0);
    }
    let per_query = start.elapsed() / 400;
    // Sanity check: even in debug mode, R-Tree queries on 10k segments are sub-millisecond.
    assert!(
        per_query.as_millis() < 5,
        "spatial query took too long: {per_query:?}"
    );
}

proptest! {
    #[test]
    fn prop_brush_never_panics_or_emits_nan(
        pts in prop::collection::vec(
            (-1000.0f64..1000.0, -1000.0f64..1000.0, -0.5f64..1.5),
            0..40
        ),
        min_w in 0.0f64..10.0,
        max_w in 0.0f64..40.0,
    ) {
        let samples: Vec<BrushSample> = pts
            .into_iter()
            .map(|(x, y, p)| BrushSample::new(x, y, p))
            .collect();
        let cfg = BrushConfig {
            min_width: min_w,
            max_width: max_w,
            ..Default::default()
        };
        let path = expand_brush_stroke(&samples, &cfg);
        assert_all_finite(&path);
        if !path.is_empty() {
            prop_assert!(matches!(path.elements().last(), Some(PathEl::ClosePath)));
        }
    }

    #[test]
    fn prop_pencil_stabilize_and_fit_finite(
        pts in prop::collection::vec((-500.0f64..500.0, -500.0f64..500.0), 0..50),
        smoothing in 0.0f64..1.0,
    ) {
        let cfg = StabilizerConfig {
            smoothing,
            lazy_radius: 0.0,
            min_distance: 1.0,
            fit_accuracy: 1.0,
            use_optimal_fit: false,
        };
        let path = stabilize_and_fit(&pts, &cfg);
        assert_all_finite(&path);
    }

    #[test]
    fn prop_curve_edit_anchors_endpoints_and_stays_finite(
        x0 in -200.0f64..200.0,
        y0 in -200.0f64..200.0,
        x1 in -200.0f64..200.0,
        y1 in -200.0f64..200.0,
        dx in -100.0f64..100.0,
        dy in -100.0f64..100.0,
        t in 0.15f64..0.85,
        to_cubic in any::<bool>(),
    ) {
        let p0 = Point::new(x0, y0);
        let p1 = Point::new(x1, y1);
        let line = line_path(p0, p1).unwrap();
        let deformed = deform_path_segment(
            &line,
            0,
            t,
            Vec2::new(dx, dy),
            CurveDragOptions {
                promote_line_to_cubic: to_cubic,
                ..Default::default()
            },
        ).unwrap();
        assert_all_finite(&deformed);

        let before = eval_segment_at(&line, 0, t).unwrap();
        let after = eval_segment_at(&deformed, 0, t).unwrap();
        prop_assert!((after - before - Vec2::new(dx, dy)).hypot() < 1e-5);
        prop_assert!(eval_segment_at(&deformed, 0, 0.0).unwrap().distance(p0) < 1e-7);
        prop_assert!(eval_segment_at(&deformed, 0, 1.0).unwrap().distance(p1) < 1e-7);
    }

    #[test]
    fn prop_eraser_never_panics_or_emits_nan(
        x0 in -100.0f64..100.0,
        y0 in -100.0f64..100.0,
        x1 in -100.0f64..100.0,
        y1 in -100.0f64..100.0,
        ex in -100.0f64..100.0,
        ey in -100.0f64..100.0,
        radius in 0.5f64..40.0,
        mode_idx in 0usize..3,
    ) {
        let mode = [EraserMode::Normal, EraserMode::FillsOnly, EraserMode::StrokesOnly][mode_idx];
        let mut path = BezPath::new();
        path.move_to((x0, y0));
        path.quad_to(((x0 + x1) * 0.5, y0 + 25.0), (x1, y1));
        let mut groups = vec![VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(path, None, Some(black_stroke(3.0)))],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        }];
        let _ = erase_circle_from_groups(&mut groups, Point::new(ex, ey), radius, mode);
        for g in &groups {
            for s in &g.shapes {
                assert_all_finite(&s.path.to_kurbo());
            }
        }
    }
}

#[test]
fn paint_bucket_resolves_nearly_closed_pencil_loop() {
    use celaryr_vector::{GapCloseSize, PaintBucketAction, resolve_paint_bucket};

    // Open loop drawn with a 10px gap between start (100,100) and end (100,110).
    let mut path = BezPath::new();
    path.move_to((100.0, 100.0));
    path.line_to((220.0, 100.0));
    path.line_to((220.0, 220.0));
    path.line_to((100.0, 220.0));
    path.line_to((100.0, 110.0));

    let shape = make_shape(path, None, Some(black_stroke(3.0)));
    let shape_id = shape.id;
    let groups = vec![VectorGroup {
        id: ElementId::new(),
        shapes: vec![shape],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    }];

    // With GapCloseSize::None (2.5px) the 10px gap stays open.
    assert!(resolve_paint_bucket(&groups, Point::new(160.0, 160.0), GapCloseSize::None).is_none());

    // With GapCloseSize::Small (18px) it closes and fills the shape in place.
    match resolve_paint_bucket(&groups, Point::new(160.0, 160.0), GapCloseSize::Small) {
        Some(PaintBucketAction::CloseAndFillShape {
            hit,
            closed_local_path,
        }) => {
            assert_eq!(hit.shape_id, shape_id);
            assert!(closed_local_path.elements().iter().any(|e| matches!(e, kurbo::PathEl::ClosePath)));
        }
        other => panic!("expected CloseAndFillShape, got {other:?}"),
    }
}

#[test]
fn paint_bucket_flood_fills_multi_stroke_enclosed_region_and_bridges_gaps() {
    use celaryr_vector::{GapCloseSize, PaintBucketAction, resolve_paint_bucket};
    use kurbo::Shape;

    // Four separate line strokes forming a 200x200 box with a 12px gap at the top-right corner.
    let lines = [
        line_path(Point::new(100.0, 100.0), Point::new(288.0, 100.0)).unwrap(),
        line_path(Point::new(300.0, 100.0), Point::new(300.0, 300.0)).unwrap(),
        line_path(Point::new(300.0, 300.0), Point::new(100.0, 300.0)).unwrap(),
        line_path(Point::new(100.0, 300.0), Point::new(100.0, 100.0)).unwrap(),
    ];
    let groups: Vec<VectorGroup> = lines
        .into_iter()
        .map(|p| VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(p, None, Some(black_stroke(3.0)))],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        })
        .collect();

    // Without gap closing, flood fill leaks through the 12px corner gap -> None.
    assert!(resolve_paint_bucket(&groups, Point::new(200.0, 200.0), GapCloseSize::None).is_none());

    // With Small gap closing, it bridges the 12px gap and returns a closed region covering ~200x200.
    match resolve_paint_bucket(&groups, Point::new(200.0, 200.0), GapCloseSize::Small) {
        Some(PaintBucketAction::CreateFillRegion {
            world_path,
            insert_index,
        }) => {
            assert_eq!(insert_index, 0);
            let bb = world_path.bounding_box();
            assert!(bb.contains(Point::new(200.0, 200.0)));
            assert!(bb.width() > 180.0 && bb.width() < 210.0, "width={}", bb.width());
            assert!(bb.height() > 180.0 && bb.height() < 210.0, "height={}", bb.height());
        }
        other => panic!("expected CreateFillRegion, got {other:?}"),
    }

    // Clicking outside the box returns None.
    assert!(resolve_paint_bucket(&groups, Point::new(50.0, 50.0), GapCloseSize::Large).is_none());
}

fn contains_even_odd(path: &BezPath, pt: Point) -> bool {
    kurbo::Shape::winding(path, pt) % 2 != 0
}

#[test]
fn paint_bucket_does_not_create_spurious_bridges_on_interior_detail_strokes() {
    use celaryr_vector::{GapCloseSize, PaintBucketAction, resolve_paint_bucket};

    // Enclosed face outline (200x200 box from 100..300) built from 4 separate strokes.
    let mut paths = vec![
        line_path(Point::new(100.0, 100.0), Point::new(300.0, 100.0)).unwrap(),
        line_path(Point::new(300.0, 100.0), Point::new(300.0, 300.0)).unwrap(),
        line_path(Point::new(300.0, 300.0), Point::new(100.0, 300.0)).unwrap(),
        line_path(Point::new(100.0, 300.0), Point::new(100.0, 100.0)).unwrap(),
        // Floating interior "ear fold" stroke starting on the wall at (140, 200) and ending
        // 15px from the left wall at (115, 190) — well within GapCloseSize::Small (18px)!
        line_path(Point::new(140.0, 200.0), Point::new(115.0, 190.0)).unwrap(),
        // Closed eye outline inside the face.
        rect_path(Rect::new(230.0, 150.0, 270.0, 210.0), 0.0).unwrap(),
        // Floating "eyebrow" stroke whose tip at (220, 145) is ~11px from the eye outline.
        line_path(Point::new(190.0, 130.0), Point::new(220.0, 145.0)).unwrap(),
    ];
    let groups: Vec<VectorGroup> = paths
        .drain(..)
        .map(|p| VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(p, None, Some(black_stroke(3.0)))],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        })
        .collect();

    match resolve_paint_bucket(&groups, Point::new(180.0, 180.0), GapCloseSize::Medium) {
        Some(PaintBucketAction::CreateFillRegion { world_path, .. }) => {
            // Both sides of the floating ear fold stroke must be filled (no spurious bridge slit).
            assert!(
                contains_even_odd(&world_path, Point::new(110.0, 180.0)),
                "above ear fold tip should be filled"
            );
            assert!(
                contains_even_odd(&world_path, Point::new(110.0, 205.0)),
                "below ear fold tip should be filled"
            );
            // Area between eyebrow tip and closed eye must be filled (no trapped triangle).
            assert!(
                contains_even_odd(&world_path, Point::new(225.0, 155.0)),
                "region between eyebrow tip and eye should be filled"
            );
            // Closed eye hole interior must remain UNFILLED.
            assert!(
                !contains_even_odd(&world_path, Point::new(250.0, 180.0)),
                "closed eye interior must remain unfilled"
            );
            // Tight snapping to outer centerline: 1.5px inside wall must be filled.
            assert!(
                contains_even_odd(&world_path, Point::new(101.5, 150.0)),
                "fill should extend tightly to outer stroke centerline"
            );
        }
        other => panic!("expected CreateFillRegion, got {other:?}"),
    }
}

#[test]
fn paint_bucket_prunes_spurious_interior_bridges_when_real_outer_gap_exists() {
    use celaryr_vector::{GapCloseSize, PaintBucketAction, resolve_paint_bucket};

    // Enclosed contour WITH a real 12px outer gap at top-right corner, PLUS a floating
    // interior stroke ending 12px from the left wall.
    let paths = vec![
        line_path(Point::new(100.0, 100.0), Point::new(288.0, 100.0)).unwrap(),
        line_path(Point::new(300.0, 100.0), Point::new(300.0, 300.0)).unwrap(),
        line_path(Point::new(300.0, 300.0), Point::new(100.0, 300.0)).unwrap(),
        line_path(Point::new(100.0, 300.0), Point::new(100.0, 100.0)).unwrap(),
        // Floating interior detail line 12px away from left wall.
        line_path(Point::new(150.0, 200.0), Point::new(112.0, 200.0)).unwrap(),
    ];
    let groups: Vec<VectorGroup> = paths
        .into_iter()
        .map(|p| VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(p, None, Some(black_stroke(3.0)))],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        })
        .collect();

    // Without gap closing, the outer 12px gap leaks -> None.
    assert!(resolve_paint_bucket(&groups, Point::new(180.0, 180.0), GapCloseSize::None).is_none());

    // With Small gap closing, outer gap is bridged while the unnecessary interior bridge is pruned.
    match resolve_paint_bucket(&groups, Point::new(180.0, 180.0), GapCloseSize::Small) {
        Some(PaintBucketAction::CreateFillRegion { world_path, .. }) => {
            assert!(
                contains_even_odd(&world_path, Point::new(106.0, 190.0)),
                "above floating interior line should be filled"
            );
            assert!(
                contains_even_odd(&world_path, Point::new(106.0, 210.0)),
                "below floating interior line should be filled"
            );
            assert!(
                contains_even_odd(&world_path, Point::new(130.0, 200.0)),
                "floating interior stroke should be absorbed underneath without a hollow slit"
            );
        }
        other => panic!("expected CreateFillRegion, got {other:?}"),
    }
}

#[test]
fn path_join_reverse_preserves_lines_quads_and_cubics() {
    use kurbo::ParamCurve;

    let path = SerializableBezPath::new(vec![
        PathElement::MoveTo([0.0, 0.0]),
        PathElement::LineTo([10.0, 0.0]),
        PathElement::QuadTo([20.0, 15.0], [30.0, 0.0]),
        PathElement::CurveTo([35.0, -12.0], [45.0, 20.0], [50.0, 0.0]),
    ]);
    let rev = reverse_open_path(&path).expect("reverse open path");
    let k_orig = path.to_kurbo();
    let k_rev = rev.to_kurbo();
    let orig_segs: Vec<_> = k_orig.segments().collect();
    let rev_segs: Vec<_> = k_rev.segments().collect();
    assert_eq!(orig_segs.len(), rev_segs.len());
    for (i, seg) in orig_segs.iter().enumerate() {
        let rseg = rev_segs[rev_segs.len() - 1 - i];
        for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let p1 = seg.eval(t);
            let p2 = rseg.eval(1.0 - t);
            assert!(
                p1.distance(p2) < 1e-9,
                "mismatch on seg {i} t={t}: {p1:?} vs {p2:?}"
            );
        }
    }
}

#[test]
fn path_join_weld_all_endpoint_combinations_and_auto_close() {
    let seg_a = SerializableBezPath::new(vec![
        PathElement::MoveTo([0.0, 0.0]),
        PathElement::LineTo([100.0, 0.0]),
    ]);
    let seg_b = SerializableBezPath::new(vec![
        PathElement::MoveTo([100.0, 0.0]),
        PathElement::LineTo([50.0, 80.0]),
    ]);
    for (end_a, end_b, a, b, weld_pt) in [
        (
            EndpointEnd::End,
            EndpointEnd::Start,
            seg_a.clone(),
            seg_b.clone(),
            Point::new(100.0, 0.0),
        ),
        (
            EndpointEnd::Start,
            EndpointEnd::Start,
            reverse_open_path(&seg_a).unwrap(),
            seg_b.clone(),
            Point::new(100.0, 0.0),
        ),
        (
            EndpointEnd::End,
            EndpointEnd::End,
            seg_a.clone(),
            reverse_open_path(&seg_b).unwrap(),
            Point::new(100.0, 0.0),
        ),
        (
            EndpointEnd::Start,
            EndpointEnd::End,
            reverse_open_path(&seg_a).unwrap(),
            reverse_open_path(&seg_b).unwrap(),
            Point::new(100.0, 0.0),
        ),
    ] {
        let (merged, closed) =
            weld_open_paths(&a, end_a, &b, end_b, weld_pt, 5.0).expect("weld pair");
        assert!(!closed);
        assert_eq!(merged.elements.len(), 3);
        let seg_c = SerializableBezPath::new(vec![
            PathElement::MoveTo([50.0, 80.0]),
            PathElement::LineTo([0.0, 0.0]),
        ]);
        let (tri, tri_closed) = weld_open_paths(
            &merged,
            EndpointEnd::End,
            &seg_c,
            EndpointEnd::Start,
            Point::new(50.0, 80.0),
            5.0,
        )
        .expect("close triangle");
        assert!(tri_closed);
        assert_eq!(tri.elements.len(), 4);
        assert!(matches!(tri.elements[0], PathElement::MoveTo(_)));
        assert!(matches!(tri.elements[1], PathElement::LineTo(_)));
        assert!(matches!(tri.elements[2], PathElement::LineTo(_)));
        assert!(matches!(tri.elements[3], PathElement::ClosePath));
    }
}

#[test]
fn path_join_groups_square_lens_multi_triangle_and_fallback() {
    let fill = FillStyle::Solid(ColorRef::Literal(ColorRgba8::new(0x11, 0x99, 0x55, 255)));

    // 1. Scrambled, reversed square lines with small corner gaps and a non-identity transform
    let square_groups = vec![
        VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(
                line_path(Point::new(102.0, 99.0), Point::new(0.0, 101.0)).unwrap(),
                None,
                Some(black_stroke(2.0)),
            )],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        },
        VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(
                line_path(Point::new(0.0, 0.0), Point::new(100.0, 1.0)).unwrap(),
                None,
                Some(black_stroke(2.0)),
            )],
            transform: Transform2D {
                x: 0.0,
                y: 0.0,
                ..Transform2D::IDENTITY
            },
            is_drawing_object: false,
        },
        VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(
                line_path(Point::new(-10.0, 100.0), Point::new(-10.0, 2.0)).unwrap(),
                None,
                Some(black_stroke(2.0)),
            )],
            transform: Transform2D {
                x: 10.0,
                y: 0.0,
                ..Transform2D::IDENTITY
            },
            is_drawing_object: false,
        },
        VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(
                line_path(Point::new(101.0, 0.0), Point::new(99.0, 100.0)).unwrap(),
                None,
                Some(black_stroke(2.0)),
            )],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        },
    ];
    let rep = join_open_vector_groups(&square_groups, 10.0, false, Some(fill.clone()))
        .expect("join square");
    assert_eq!(rep.groups.len(), 1);
    assert_eq!(rep.closed_count, 1);
    let sq_shape = &rep.groups[0].shapes[0];
    assert_eq!(sq_shape.path.elements.len(), 5);
    assert!(matches!(sq_shape.path.elements.last(), Some(PathElement::ClosePath)));
    assert_eq!(sq_shape.fill, Some(fill.clone()));

    // 2. Two curved segments forming a closed lens
    let lens_groups = vec![
        VectorGroup {
            id: ElementId::new(),
            shapes: vec![VectorShape {
                id: ElementId::new(),
                path: SerializableBezPath::new(vec![
                    PathElement::MoveTo([0.0, 0.0]),
                    PathElement::CurveTo([30.0, -40.0], [70.0, -40.0], [100.0, 0.0]),
                ]),
                fill: None,
                stroke: Some(black_stroke(2.0)),
                fill_rule: FillRule::NonZero,
            }],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        },
        VectorGroup {
            id: ElementId::new(),
            shapes: vec![VectorShape {
                id: ElementId::new(),
                path: SerializableBezPath::new(vec![
                    PathElement::MoveTo([0.0, 0.0]),
                    PathElement::CurveTo([30.0, 40.0], [70.0, 40.0], [100.0, 0.0]),
                ]),
                fill: None,
                stroke: Some(black_stroke(2.0)),
                fill_rule: FillRule::NonZero,
            }],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        },
    ];
    let lens_rep = join_open_vector_groups(&lens_groups, 5.0, false, Some(fill.clone()))
        .expect("join lens");
    assert_eq!(lens_rep.groups.len(), 1);
    assert_eq!(lens_rep.closed_count, 1);
    let lens_els = &lens_rep.groups[0].shapes[0].path.elements;
    assert_eq!(lens_els.len(), 4);
    assert!(matches!(lens_els[1], PathElement::CurveTo(..)));
    assert!(matches!(lens_els[2], PathElement::CurveTo(..)));
    assert!(matches!(lens_els[3], PathElement::ClosePath));

    // 3. Two separate triangles selected together -> two independent closed triangles
    let make_line = |p0: Point, p1: Point| VectorGroup {
        id: ElementId::new(),
        shapes: vec![make_shape(
            line_path(p0, p1).unwrap(),
            None,
            Some(black_stroke(2.0)),
        )],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    };
    let two_tris = vec![
        make_line(Point::new(0.0, 0.0), Point::new(50.0, 0.0)),
        make_line(Point::new(50.0, 0.0), Point::new(25.0, 40.0)),
        make_line(Point::new(25.0, 40.0), Point::new(0.0, 0.0)),
        make_line(Point::new(300.0, 0.0), Point::new(350.0, 0.0)),
        make_line(Point::new(350.0, 0.0), Point::new(325.0, 40.0)),
        make_line(Point::new(325.0, 40.0), Point::new(300.0, 0.0)),
    ];
    let tri_rep =
        join_open_vector_groups(&two_tris, 8.0, false, Some(fill.clone())).expect("two triangles");
    assert_eq!(tri_rep.groups.len(), 2);
    assert_eq!(tri_rep.closed_count, 2);

    // 4. Two far-apart lines with fallback_weld_closest_pair = true
    let far_lines = vec![
        make_line(Point::new(0.0, 0.0), Point::new(100.0, 0.0)),
        make_line(Point::new(200.0, 0.0), Point::new(300.0, 0.0)),
    ];
    let far_rep =
        join_open_vector_groups(&far_lines, 10.0, true, None).expect("fallback weld");
    assert_eq!(far_rep.groups.len(), 1);
    assert_eq!(far_rep.closed_count, 0);
    assert_eq!(far_rep.groups[0].shapes[0].path.elements.len(), 3);
    assert_eq!(
        far_rep.groups[0].shapes[0].path.elements[1],
        PathElement::LineTo([150.0, 0.0])
    );
}

#[test]
fn boolean_ops_union_difference_intersection_xor_accuracy() {
    use celaryr_vector::{BooleanOp, boolean_op, boolean_op_shapes};

    let a = rect_path(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0).unwrap();
    let b = rect_path(Rect::new(50.0, 0.0, 150.0, 100.0), 0.0).unwrap();

    let u = boolean_op(&a, &b, BooleanOp::Union, FillRule::NonZero, 0.25, 0.4).unwrap();
    assert_all_finite(&u);
    assert_ne!(u.winding(Point::new(25.0, 50.0)) % 2, 0);
    assert_ne!(u.winding(Point::new(75.0, 50.0)) % 2, 0);
    assert_ne!(u.winding(Point::new(125.0, 50.0)) % 2, 0);

    let d = boolean_op(&a, &b, BooleanOp::Difference, FillRule::NonZero, 0.25, 0.4).unwrap();
    assert_all_finite(&d);
    assert_ne!(d.winding(Point::new(25.0, 50.0)) % 2, 0);
    assert_eq!(d.winding(Point::new(75.0, 50.0)) % 2, 0);

    let inter = boolean_op(&a, &b, BooleanOp::Intersection, FillRule::NonZero, 0.25, 0.4).unwrap();
    assert_all_finite(&inter);
    assert_eq!(inter.winding(Point::new(25.0, 50.0)) % 2, 0);
    assert_ne!(inter.winding(Point::new(75.0, 50.0)) % 2, 0);
    assert_eq!(inter.winding(Point::new(125.0, 50.0)) % 2, 0);

    let x = boolean_op(&a, &b, BooleanOp::Xor, FillRule::NonZero, 0.25, 0.4).unwrap();
    assert_all_finite(&x);
    assert_ne!(x.winding(Point::new(25.0, 50.0)) % 2, 0);
    assert_eq!(x.winding(Point::new(75.0, 50.0)) % 2, 0);
    assert_ne!(x.winding(Point::new(125.0, 50.0)) % 2, 0);

    // Slicing a rectangle completely through the middle yields 2 separate shapes.
    let blade = rect_path(Rect::new(40.0, -20.0, 60.0, 120.0), 0.0).unwrap();
    let split = boolean_op_shapes(&a, &blade, BooleanOp::Difference, FillRule::NonZero, 0.25, 0.4)
        .unwrap();
    assert_eq!(split.len(), 2);
}

#[test]
fn boolean_stroke_to_fill_and_offset_expand_inset() {
    use celaryr_model::StrokeJoin;
    use celaryr_vector::{offset_closed_path, stroke_to_fill_outline};

    let line = line_path(Point::new(0.0, 50.0), Point::new(100.0, 50.0)).unwrap();
    let outline = stroke_to_fill_outline(&line, &black_stroke(12.0), 0.25, 0.4).unwrap();
    assert_all_finite(&outline);
    let bb = outline.bounding_box();
    assert!(bb.height() >= 11.0 && bb.height() <= 13.0);
    assert_ne!(outline.winding(Point::new(50.0, 50.0)) % 2, 0);

    let square = rect_path(Rect::new(20.0, 20.0, 80.0, 80.0), 0.0).unwrap();
    let expanded = offset_closed_path(&square, 5.0, StrokeJoin::Miter, 0.25, 0.4).unwrap();
    let inset = offset_closed_path(&square, -5.0, StrokeJoin::Miter, 0.25, 0.4).unwrap();
    assert_all_finite(&expanded);
    assert_all_finite(&inset);
    assert!(expanded.bounding_box().width() > square.bounding_box().width() + 8.0);
    assert!(inset.bounding_box().width() < square.bounding_box().width() - 8.0);
}

#[test]
fn eraser_sculpts_brush_strokes_and_supports_selected_and_inside_modes() {
    use celaryr_vector::erase_stroke_from_groups_with_selection;

    let samples: Vec<BrushSample> = (0..=10)
        .map(|i| BrushSample::new(i as f64 * 12.0, 50.0, 0.9))
        .collect();
    let brush_path = expand_brush_stroke(&samples, &BrushConfig::default());
    let mut groups = vec![VectorGroup {
        id: ElementId::new(),
        shapes: vec![make_shape(brush_path, Some(solid_red()), None)],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    }];
    let rep = erase_stroke_from_groups(
        &mut groups,
        &EraserStroke::new(vec![Point::new(60.0, 10.0), Point::new(60.0, 90.0)], 8.0),
        EraserMode::Normal,
    );
    assert_eq!(rep.fills_carved, 1);
    assert_eq!(rep.shapes_split, 1);
    assert_eq!(groups[0].shapes.len(), 2);

    // SelectedFillsOnly ignores unselected groups.
    let g1_id = ElementId::new();
    let g2_id = ElementId::new();
    let r = rect_path(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0).unwrap();
    let mut two_groups = vec![
        VectorGroup {
            id: g1_id,
            shapes: vec![make_shape(r.clone(), Some(solid_red()), None)],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        },
        VectorGroup {
            id: g2_id,
            shapes: vec![make_shape(r, Some(solid_red()), None)],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        },
    ];
    let rep_sel = erase_stroke_from_groups_with_selection(
        &mut two_groups,
        &EraserStroke::circle(Point::new(50.0, 50.0), 12.0),
        EraserMode::SelectedFillsOnly,
        &[g1_id],
    );
    assert_eq!(rep_sel.fills_carved, 1);
    // g1 has hole at center; g2 is untouched (still filled at center).
    assert_eq!(two_groups[0].shapes[0].path.to_kurbo().winding(Point::new(50.0, 50.0)) % 2, 0);
    assert_ne!(two_groups[1].shapes[0].path.to_kurbo().winding(Point::new(50.0, 50.0)) % 2, 0);

    // Inside mode only carves the topmost filled shape containing the starting point.
    let r_left = rect_path(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0).unwrap();
    let r_right = rect_path(Rect::new(80.0, 0.0, 180.0, 100.0), 0.0).unwrap();
    let mut pair = vec![
        VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(r_left, Some(solid_red()), None)],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        },
        VectorGroup {
            id: ElementId::new(),
            shapes: vec![make_shape(r_right, Some(solid_red()), None)],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        },
    ];
    let rep_in = erase_stroke_from_groups(
        &mut pair,
        &EraserStroke::new(vec![Point::new(20.0, 50.0), Point::new(150.0, 50.0)], 10.0),
        EraserMode::Inside,
    );
    assert_eq!(rep_in.fills_carved, 1);
    assert_ne!(pair[1].shapes[0].path.to_kurbo().winding(Point::new(150.0, 50.0)) % 2, 0);
}

#[test]
fn path_ops_smooth_straighten_and_optimize() {
    use celaryr_vector::{optimize_path, smooth_path, straighten_path};
    use kurbo::ParamCurve;

    // Jagged horizontal zigzag stroke
    let mut zigzag = BezPath::new();
    zigzag.move_to((0.0, 50.0));
    for i in 1..=20 {
        let y = if i % 2 == 0 { 44.0 } else { 56.0 };
        zigzag.line_to((i as f64 * 10.0, y));
    }
    let smoothed = smooth_path(&zigzag, 0.8);
    assert_all_finite(&smoothed);
    // Endpoints pinned for open strokes.
    assert!(smoothed.segments().next().unwrap().start().distance(Point::new(0.0, 50.0)) < 1e-4);

    // Wobbly square straightened to clean lines
    let mut wobbly = BezPath::new();
    wobbly.move_to((0.0, 0.0));
    wobbly.line_to((50.0, 1.5));
    wobbly.line_to((100.0, 0.0));
    wobbly.line_to((101.0, 50.0));
    wobbly.line_to((100.0, 100.0));
    wobbly.line_to((50.0, 99.0));
    wobbly.line_to((0.0, 100.0));
    wobbly.close_path();
    let straight = straighten_path(&wobbly, 15.0, 4.0);
    assert_all_finite(&straight);
    assert!(straight.segments().count() <= 4);

    // Dense straight-ish polyline optimizes down drastically.
    let mut dense = BezPath::new();
    dense.move_to((0.0, 0.0));
    for i in 1..=40 {
        dense.line_to((i as f64 * 5.0, (i as f64 * 0.2).sin()));
    }
    let opt = optimize_path(&dense, 2.0);
    assert_all_finite(&opt.path);
    assert!(opt.segments_after < opt.segments_before);
}

proptest! {
    #[test]
    fn prop_boolean_and_path_ops_never_panic_or_emit_nan(
        dx in -40.0f64..40.0,
        dy in -40.0f64..40.0,
        strength in 0.1f64..1.0,
    ) {
        use celaryr_vector::{BooleanOp, boolean_op, smooth_path, straighten_path};
        let a = rect_path(Rect::new(0.0, 0.0, 80.0, 80.0), 0.0).unwrap();
        let b = rect_path(Rect::new(dx, dy, dx + 80.0, dy + 80.0), 0.0).unwrap();
        let out = boolean_op(&a, &b, BooleanOp::Union, FillRule::NonZero, 0.5, 0.5).unwrap();
        assert_all_finite(&out);
        let sm = smooth_path(&out, strength);
        assert_all_finite(&sm);
        let st = straighten_path(&out, 15.0, 3.0);
        assert_all_finite(&st);
    }
}

#[test]
fn brush_calligraphic_square_stabilizer_and_clean_self_intersections() {
    use celaryr_vector::{BrushStabilizer, BrushTipShape, expand_brush_stroke_clean};

    // 1. Calligraphic nib creates an asymmetric contour (wider along the nib axis).
    let calli_cfg = BrushConfig {
        min_width: 24.0,
        max_width: 24.0,
        tip_shape: BrushTipShape::Calligraphic {
            angle_rad: 0.0,
            roundness: 0.25,
        },
        ..BrushConfig::default()
    };
    let dot = expand_brush_stroke(&[BrushSample::new(100.0, 100.0, 1.0)], &calli_cfg);
    assert_all_finite(&dot);
    let bb = dot.bounding_box();
    assert!(bb.width() > bb.height() * 2.5);

    // 2. Square tip produces sharp finite bounds.
    let sq_cfg = BrushConfig {
        min_width: 10.0,
        max_width: 16.0,
        tip_shape: BrushTipShape::Square,
        ..BrushConfig::default()
    };
    let sq = expand_brush_stroke(
        &[BrushSample::new(0.0, 0.0, 1.0), BrushSample::new(80.0, 0.0, 0.5)],
        &sq_cfg,
    );
    assert_all_finite(&sq);
    assert!(sq.bounding_box().height() >= 15.5);

    // 3. BrushStabilizer smooths jitter while keeping pressures normalized.
    let mut stab = BrushStabilizer::new(&BrushConfig {
        smoothing: 0.7,
        ..BrushConfig::default()
    });
    for i in 0..10 {
        let y = if i % 2 == 0 { 0.0 } else { 20.0 };
        stab.push(BrushSample::new(i as f64 * 10.0, y, 0.3 + i as f64 * 0.05));
    }
    let out = stab.finish();
    assert!(out.len() >= 2);
    assert!(out.iter().all(|s| (0.0..=1.0).contains(&s.pressure)));

    // 4. Clean self-intersection on a loop stroke produces a valid finite closed path.
    let loop_samples: Vec<BrushSample> = (0..=24)
        .map(|i| {
            let t = i as f64 / 24.0 * std::f64::consts::TAU;
            BrushSample::new(100.0 + t.sin() * 40.0, 100.0 + (2.0 * t).sin() * 25.0, 0.8)
        })
        .collect();
    let clean = expand_brush_stroke_clean(&loop_samples, &BrushConfig::default());
    assert_all_finite(&clean);
    assert!(!clean.elements().is_empty());
}

#[test]
fn node_edit_insert_delete_convert_and_handle_symmetry() {
    use celaryr_vector::{
        NodeCornerMode, convert_anchor_mode, delete_anchor_nodes, insert_node_at_segment,
        move_handle_with_symmetry,
    };
    use kurbo::ParamCurve;

    // 1. De Casteljau subdivision preserves curve geometry identically.
    let ser = SerializableBezPath::new(vec![
        PathElement::MoveTo([0.0, 0.0]),
        PathElement::CurveTo([30.0, -80.0], [90.0, 80.0], [120.0, 0.0]),
    ]);
    let orig_seg = ser.to_kurbo().segments().next().unwrap();
    let split = insert_node_at_segment(&ser, 0, 0.35).expect("split cubic");
    assert_eq!(split.to_kurbo().segments().count(), 2);
    let p_mid = orig_seg.eval(0.35);
    let first_end = split.to_kurbo().segments().next().unwrap().end();
    assert!(p_mid.distance(first_end) < 1e-6);

    // 2. Delete anchor from a closed 4-corner rect -> triangle (3 segments).
    let rect_ser = SerializableBezPath::from(&rect_path(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0).unwrap());
    let tri = delete_anchor_nodes(&rect_ser, &[2]).expect("rect minus corner");
    assert!(matches!(tri.elements.last(), Some(PathElement::ClosePath)));
    assert_eq!(tri.to_kurbo().segments().count(), 3);

    // 3. Convert corner anchor to Smooth & back to Corner.
    let smooth = convert_anchor_mode(&tri, 1, NodeCornerMode::Smooth).expect("smooth");
    assert!(
        smooth
            .elements
            .iter()
            .any(|el| matches!(el, PathElement::CurveTo(..)))
    );
    let back_corner = convert_anchor_mode(&smooth, 1, NodeCornerMode::Corner).expect("corner");
    assert!(
        back_corner
            .elements
            .iter()
            .all(|el| !matches!(el, PathElement::CurveTo(..)))
    );

    // 4. Symmetric handle drag mirrors opposite handle when break_tangent=false, leaves it alone when true.
    let wave = SerializableBezPath::new(vec![
        PathElement::MoveTo([0.0, 0.0]),
        PathElement::CurveTo([30.0, 0.0], [70.0, 0.0], [100.0, 0.0]),
        PathElement::CurveTo([130.0, 0.0], [170.0, 0.0], [200.0, 0.0]),
    ]);
    let coupled = move_handle_with_symmetry(&wave, 2, true, Point::new(130.0, 30.0), false)
        .expect("coupled handle drag");
    let PathElement::CurveTo(_, c2_coupled, _) = coupled.elements[1] else {
        panic!("expected CurveTo");
    };
    assert!(c2_coupled[1] < -10.0, "opposite handle should tilt down: {c2_coupled:?}");

    let broken = move_handle_with_symmetry(&wave, 2, true, Point::new(130.0, 30.0), true)
        .expect("broken handle drag");
    let PathElement::CurveTo(_, c2_broken, _) = broken.elements[1] else {
        panic!("expected CurveTo");
    };
    assert!(c2_broken[1].abs() < 1e-6, "broken tangent must not move opposite handle: {c2_broken:?}");
}

#[test]
fn polystar_and_oval_arc_and_envelope_quad_geometry() {
    use celaryr_vector::{
        OvalArcOptions, PolystarOptions, PolystarStyle, apply_envelope_quad, oval_arc_path,
        polystar_path,
    };

    // 5-point star has 10 segments; hexagon has 6 segments.
    let star = polystar_path(
        Point::new(100.0, 100.0),
        50.0,
        PolystarOptions {
            style: PolystarStyle::Star,
            sides: 5,
            star_point_size: 0.45,
            rotation_rad: 0.0,
        },
    )
    .expect("star");
    assert_eq!(star.segments().count(), 10);

    let hex = polystar_path(
        Point::new(100.0, 100.0),
        50.0,
        PolystarOptions {
            style: PolystarStyle::Polygon,
            sides: 6,
            star_point_size: 0.5,
            rotation_rad: 0.0,
        },
    )
    .expect("hex");
    assert_eq!(hex.segments().count(), 6);

    // Full donut emits 2 closed subpaths; partial pie slice emits non-empty closed wedge.
    let donut = oval_arc_path(
        Rect::new(0.0, 0.0, 100.0, 100.0),
        OvalArcOptions {
            start_angle_deg: 0.0,
            end_angle_deg: 360.0,
            inner_radius_ratio: 0.5,
            close_path: true,
        },
    )
    .expect("donut");
    let close_count = donut
        .elements()
        .iter()
        .filter(|e| matches!(e, kurbo::PathEl::ClosePath))
        .count();
    assert_eq!(close_count, 2);

    let pie = oval_arc_path(
        Rect::new(0.0, 0.0, 100.0, 100.0),
        OvalArcOptions {
            start_angle_deg: 0.0,
            end_angle_deg: 120.0,
            inner_radius_ratio: 0.0,
            close_path: true,
        },
    )
    .expect("pie");
    assert!(pie.elements().len() >= 4);

    // Envelope quad maps unit square corners onto trapezoid corners.
    let sq = rect_path(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0).expect("rect");
    let warped = apply_envelope_quad(
        &sq,
        Rect::new(0.0, 0.0, 100.0, 100.0),
        [
            Point::new(20.0, 10.0),
            Point::new(80.0, 10.0),
            Point::new(110.0, 100.0),
            Point::new(-10.0, 100.0),
        ],
    );
    let bb = warped.bounding_box();
    assert!((bb.x0 - (-10.0)).abs() < 1e-4);
    assert!((bb.x1 - 110.0).abs() < 1e-4);
    assert!((bb.y0 - 10.0).abs() < 1e-4);
    assert!((bb.y1 - 100.0).abs() < 1e-4);
}

#[test]
fn text_layout_outlines_glyphs_and_bbox() {
    use celaryr_model::elements::{TextAlignment, TextElement};
    use celaryr_vector::{layout_text_to_glyphs, layout_text_to_path, text_local_bbox};

    let el = TextElement {
        id: ElementId::new(),
        text: "Hi\nCelaryr".to_string(),
        font_family: "Sans".to_string(),
        font_size: 40.0,
        color: ColorRef::Literal(ColorRgba8::BLACK),
        alignment: TextAlignment::Center,
        max_width: None,
        transform: Transform2D::IDENTITY,
    };
    let glyphs = layout_text_to_glyphs(&el);
    assert_eq!(glyphs.len(), 9);
    let path = layout_text_to_path(&el);
    assert!(!path.elements().is_empty());
    let bb = text_local_bbox(&el);
    assert!(bb.width() > 20.0 && bb.height() > 40.0);
    assert!(bb.x0.is_finite() && bb.y0.is_finite() && bb.x1.is_finite() && bb.y1.is_finite());
}

#[test]
fn svg_import_parses_groups_transforms_shapes_and_gradients() {
    use celaryr_vector::import_svg;

    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="150" viewBox="0 0 200 150">
        <defs>
            <linearGradient id="g1" x1="0%" y1="0%" x2="100%" y2="0%">
                <stop offset="0%" stop-color="#ff5500" />
                <stop offset="100%" stop-color="#0055ff" />
            </linearGradient>
        </defs>
        <g transform="translate(10, 20) scale(2)">
            <rect x="0" y="0" width="30" height="20" rx="4" fill="url(#g1)" />
            <circle cx="50" cy="10" r="8" style="fill:#22aa44;stroke:#111;stroke-width:2" />
            <path d="M 0 30 Q 10 10 20 30 Z" fill="orange" />
        </g>
    </svg>"##;

    let res = import_svg(svg).expect("import_svg");
    assert!((res.width - 200.0).abs() < 1e-6);
    assert!((res.height - 150.0).abs() < 1e-6);
    assert_eq!(res.shapes.len(), 3);
    assert!(matches!(res.shapes[0].fill, Some(FillStyle::LinearGradient { .. })));
    assert!(res.shapes[1].fill.is_some() && res.shapes[1].stroke.is_some());
    assert!(res.shapes[2].fill.is_some());
    let rect_bb = res.shapes[0].path.to_kurbo().bounding_box();
    // translate(10,20) scale(2) maps [0..30, 0..20] -> [10..70, 20..60]
    assert!((rect_bb.x0 - 10.0).abs() < 1e-2);
    assert!((rect_bb.y0 - 20.0).abs() < 1e-2);
    assert!((rect_bb.x1 - 70.0).abs() < 1e-2);
    assert!((rect_bb.y1 - 60.0).abs() < 1e-2);
}

#[test]
fn planar_merge_fuses_same_color_punches_different_color_splits_edges_and_slices_fills() {
    use celaryr_vector::merge_shape_into_planar;

    let mut graph = PlanarShapeGraph::default();
    let r1 = rect_path(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0).unwrap();
    let r2 = rect_path(Rect::new(60.0, 0.0, 160.0, 100.0), 0.0).unwrap();

    // 1. Same-color overlapping fills fuse into a single face spanning [0..160].
    merge_shape_into_planar(&mut graph, &r1, Some(solid_red()), None);
    merge_shape_into_planar(&mut graph, &r2, Some(solid_red()), None);
    assert_eq!(graph.faces.len(), 1);
    let bb = graph.faces[0].path.to_kurbo().bounding_box();
    assert!((bb.x0 - 0.0).abs() < 1.0 && (bb.x1 - 160.0).abs() < 1.0);

    // 2. Different-color fill punches out the underlying red fill.
    let punch = rect_path(Rect::new(40.0, 20.0, 120.0, 80.0), 0.0).unwrap();
    merge_shape_into_planar(&mut graph, &punch, Some(solid_blue()), None);
    assert_eq!(graph.faces.len(), 2);

    // 3. Two crossing lines split into 4 independent edge segments.
    let mut edge_graph = PlanarShapeGraph::default();
    let l1 = line_path(Point::new(0.0, 50.0), Point::new(100.0, 50.0)).unwrap();
    let l2 = line_path(Point::new(50.0, 0.0), Point::new(50.0, 100.0)).unwrap();
    merge_shape_into_planar(&mut edge_graph, &l1, None, Some(black_stroke(2.0)));
    merge_shape_into_planar(&mut edge_graph, &l2, None, Some(black_stroke(2.0)));
    assert_eq!(edge_graph.edges.len(), 4);

    // 4. A stroke crossing through a filled rectangle slices it into 2 faces.
    let mut slice_graph = PlanarShapeGraph::default();
    let box_p = rect_path(Rect::new(0.0, 0.0, 100.0, 100.0), 0.0).unwrap();
    let cut = line_path(Point::new(50.0, -10.0), Point::new(50.0, 110.0)).unwrap();
    merge_shape_into_planar(&mut slice_graph, &box_p, Some(solid_red()), None);
    merge_shape_into_planar(&mut slice_graph, &cut, None, Some(black_stroke(2.0)));
    assert_eq!(slice_graph.faces.len(), 2);
}

#[test]
fn dcel_planar_flood_fill_fills_enclosed_face_with_gaps_and_holes() {
    use celaryr_vector::DcelPlanarFloodFill;

    let mut graph = PlanarShapeGraph::default();
    // Square with an 8 px gap on the top edge (bridged by GapCloseSize::Small = 18 px).
    let segs = [
        (Point::new(0.0, 0.0), Point::new(46.0, 0.0)),
        (Point::new(54.0, 0.0), Point::new(100.0, 0.0)),
        (Point::new(100.0, 0.0), Point::new(100.0, 100.0)),
        (Point::new(100.0, 100.0), Point::new(0.0, 100.0)),
        (Point::new(0.0, 100.0), Point::new(0.0, 0.0)),
    ];
    for (a, b) in segs {
        graph.edges.push(VectorShape {
            id: ElementId::new(),
            path: SerializableBezPath::from(&line_path(a, b).unwrap()),
            fill: None,
            stroke: Some(black_stroke(2.0)),
            fill_rule: FillRule::NonZero,
        });
    }

    let solver = DcelPlanarFloodFill;
    let filled_id = solver
        .flood_fill(&mut graph, Point::new(50.0, 50.0), solid_blue(), GapCloseSize::Small)
        .expect("flood fill ok");
    assert!(filled_id.is_some());
    assert!(!graph.faces.is_empty());
    let fbb = graph.faces[0].path.to_kurbo().bounding_box();
    assert!((fbb.width() - 100.0).abs() < 2.0);
    assert!((fbb.height() - 100.0).abs() < 2.0);
}

#[test]
fn list_system_font_families_returns_non_empty_sorted_unique_list() {
    let families = celaryr_vector::list_system_font_families();
    assert!(!families.is_empty());
    for pair in families.windows(2) {
        let a = pair[0].to_lowercase();
        let b = pair[1].to_lowercase();
        assert!(a <= b, "font list not sorted: {} > {}", pair[0], pair[1]);
        assert!(
            !pair[0].eq_ignore_ascii_case(&pair[1]),
            "duplicate font family: {}",
            pair[0]
        );
    }
}
