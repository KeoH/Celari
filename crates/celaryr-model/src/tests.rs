use std::collections::BTreeMap;
use std::f64::consts::FRAC_PI_2;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

use proptest::prelude::*;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::*;

fn temp_test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("celaryr_test_{}_{}", name, uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_rect_element(x: f64, y: f64) -> DisplayElement {
    let mut path = kurbo::BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((100.0, 0.0));
    path.line_to((100.0, 50.0));
    path.line_to((0.0, 50.0));
    path.close_path();

    DisplayElement::VectorObject(VectorGroup {
        id: ElementId::new(),
        shapes: vec![VectorShape {
            id: ElementId::new(),
            path: SerializableBezPath::from(&path),
            fill: Some(FillStyle::Solid(ColorRef::Literal(ColorRgba8::from_rgb(
                229, 144, 77,
            )))),
            stroke: Some(StrokeStyle::new(ColorRgba8::BLACK, 2.0)),
            fill_rule: FillRule::NonZero,
        }],
        transform: Transform2D {
            x,
            y,
            ..Transform2D::IDENTITY
        },
        is_drawing_object: false,
    })
}

#[test]
fn framerate_sample_math_is_exact_and_drift_free() {
    assert!(FrameRate::new(0, 1).is_err());
    assert!(FrameRate::new(24, 0).is_err());

    let sr = 48_000;
    assert_eq!(FrameRate::FPS_24.frame_to_sample(0, sr), 0);
    assert_eq!(FrameRate::FPS_24.frame_to_sample(1, sr), 2_000);
    assert_eq!(FrameRate::FPS_24.frame_to_sample(24, sr), 48_000);
    // 30 minutes at 24 FPS = 43_200 frames = 1800 * 48000 = 86_400_000 samples exact.
    assert_eq!(FrameRate::FPS_24.frame_to_sample(43_200, sr), 86_400_000);

    // 23.976 FPS (24000/1001) at 48 kHz: 1 frame = 2002 samples exact, 24000 frames = 48_048_000 exact.
    assert_eq!(FrameRate::FPS_23_976.frame_to_sample(1, sr), 2_002);
    assert_eq!(
        FrameRate::FPS_23_976.frame_to_sample(24_000, sr),
        48_048_000
    );
    assert!((FrameRate::FPS_23_976.as_f64() - (24000.0 / 1001.0)).abs() < 1e-12);

    // Nearest rounding check for non-integer samples/frame (44100 Hz @ 24 FPS = 1837.5 samples/frame).
    assert_eq!(FrameRate::FPS_24.frame_to_sample(1, 44_100), 1_838);
    assert_eq!(FrameRate::FPS_24.frame_to_sample(2, 44_100), 3_675);

    // sample_to_frame floor semantics.
    assert_eq!(FrameRate::FPS_24.sample_to_frame(0, sr), 0);
    assert_eq!(FrameRate::FPS_24.sample_to_frame(1_999, sr), 0);
    assert_eq!(FrameRate::FPS_24.sample_to_frame(2_000, sr), 1);
    assert_eq!(FrameRate::FPS_24.sample_to_frame(86_399_999, sr), 43_199);
    assert_eq!(FrameRate::FPS_24.sample_to_frame(86_400_000, sr), 43_200);
}

#[test]
fn color_rgba8_and_swatch_resolution() {
    assert_eq!(
        ColorRgba8::from_hex("#E5904D").unwrap(),
        ColorRgba8::new(0xE5, 0x90, 0x4D, 255)
    );
    assert_eq!(
        ColorRgba8::from_hex("13151A80").unwrap(),
        ColorRgba8::new(0x13, 0x15, 0x1A, 0x80)
    );
    assert_eq!(
        ColorRgba8::from_hex("#F08").unwrap(),
        ColorRgba8::new(0xFF, 0x00, 0x88, 255)
    );
    assert_eq!(
        ColorRgba8::from_hex("#F08C").unwrap(),
        ColorRgba8::new(0xFF, 0x00, 0x88, 0xCC)
    );
    assert!(ColorRgba8::from_hex("#12345").is_err());

    let c = ColorRgba8::new(255, 0, 128, 255);
    assert_eq!(c.to_hex(), "#FF0080FF");
    assert_eq!(c.to_hex_rgb(), "#FF0080");
    assert_eq!(ColorRgba8::from_f32_array(c.to_f32_array()), c);

    let lib = Library::with_basic_swatches();
    assert!(!lib.swatches.is_empty());
    let first_swatch = lib.swatches.values().next().unwrap();
    let cref = ColorRef::Swatch(first_swatch.id);
    assert_eq!(cref.resolve(&lib.swatches), first_swatch.color);

    let missing = ColorRef::Swatch(ColorSwatchId::new());
    assert_eq!(missing.try_resolve(&lib.swatches), None);
    assert_eq!(missing.resolve(&lib.swatches), ColorRgba8::BLACK);
}

#[test]
fn transform2d_composition_matches_spec_and_preserves_pivot() {
    assert_eq!(Transform2D::IDENTITY.to_affine(), kurbo::Affine::IDENTITY);

    let t = Transform2D {
        x: 300.0,
        y: 200.0,
        pivot_x: 50.0,
        pivot_y: 25.0,
        scale_x: 2.0,
        scale_y: 3.0,
        skew_x: 0.5,
        skew_y: 0.0,
        rotation: FRAC_PI_2,
    };

    let affine = t.to_affine();
    // Pivot point (50, 25) must map exactly to (300, 200).
    let mapped_pivot = affine * kurbo::Point::new(50.0, 25.0);
    assert!((mapped_pivot.x - 300.0).abs() < 1e-9);
    assert!((mapped_pivot.y - 200.0).abs() < 1e-9);

    // Offset (1, 0) from pivot -> S: (2, 0) -> K: (2, 0) -> R(pi/2): (0, 2) -> T: (300, 202).
    let mapped_dx = affine * kurbo::Point::new(51.0, 25.0);
    assert!((mapped_dx.x - 300.0).abs() < 1e-9);
    assert!((mapped_dx.y - 202.0).abs() < 1e-9);

    // Offset (0, 1) from pivot -> S: (0, 3) -> K(0.5, 0): (1.5, 3) -> R(pi/2): (-3, 1.5) -> T: (297, 201.5).
    let mapped_dy = affine * kurbo::Point::new(50.0, 26.0);
    assert!((mapped_dy.x - 297.0).abs() < 1e-9);
    assert!((mapped_dy.y - 201.5).abs() < 1e-9);
}

#[test]
fn serializable_bezpath_roundtrips_all_elements() {
    let mut path = kurbo::BezPath::new();
    path.move_to((10.0, 20.0));
    path.line_to((30.0, 40.0));
    path.quad_to((50.0, 60.0), (70.0, 80.0));
    path.curve_to((90.0, 100.0), (110.0, 120.0), (130.0, 140.0));
    path.close_path();

    let ser = SerializableBezPath::from(&path);
    let json = serde_json::to_string(&ser).unwrap();
    let de: SerializableBezPath = serde_json::from_str(&json).unwrap();
    assert_eq!(de.to_kurbo().elements(), path.elements());
}

#[test]
fn timeline_invariants_and_operations() {
    let mut layer = Layer::new_default("Draw");
    assert_eq!(layer.total_frames(), 1);
    assert!(layer.keyframe_at(0).is_some());
    assert!(layer.keyframe_at(1).is_none());

    // Put a shape in frame 0.
    layer
        .keyframes
        .get_mut(&0)
        .unwrap()
        .content
        .ensure_vector_mut()
        .unwrap()
        .push(make_rect_element(10.0, 20.0));

    // Extend frame 0 four times (F5) -> duration 5 covering [0, 5).
    for _ in 0..4 {
        layer.insert_frame(0).unwrap();
    }
    assert_eq!(layer.total_frames(), 5);
    assert_eq!(layer.keyframe_at(4).unwrap().0, 0);
    assert!(layer.keyframe_at(5).is_none());

    // Insert keyframe at frame 2 (F6): splits [0, 2) and [2, 5) with cloned shape.
    layer.insert_keyframe(2).unwrap();
    assert_eq!(layer.keyframes[&0].duration, 2);
    assert_eq!(layer.keyframes[&2].duration, 3);
    assert_eq!(layer.keyframes[&2].content.as_vector().unwrap().len(), 1);

    // Insert blank keyframe at frame 8 (F7): creates explicit gap [5, 8) and blank keyframe at 8.
    layer.insert_blank_keyframe(8).unwrap();
    assert_eq!(layer.total_frames(), 9);
    assert!(layer.keyframe_at(5).is_none());
    assert!(layer.keyframe_at(7).is_none());
    assert_eq!(layer.keyframe_at(8).unwrap().0, 8);
    assert!(layer.keyframe_at(8).unwrap().1.content.is_empty());

    // Move keyframe from 8 to 6 (inside gap [5, ...)): valid.
    layer.move_keyframe(8, 6).unwrap();
    assert!(layer.keyframes.contains_key(&6));
    assert!(!layer.keyframes.contains_key(&8));

    // Attempt invalid overlapping move from 2 (duration 3) to 4 -> overlaps keyframe at 6.
    let err = layer.move_keyframe(2, 4).unwrap_err();
    assert!(matches!(err, ModelError::KeyframeOverlap { .. }));
    assert!(layer.keyframes.contains_key(&2));

    // Set tween on frame 3 (inside keyframe 2).
    layer.set_tween(3, Some(TweenConfig::ease_in_out())).unwrap();
    assert!(layer.keyframes[&2].tween.is_some());
    assert!(layer.set_tween(5, Some(TweenConfig::linear())).is_err());

    // Remove frame in gap (frame 5) pulls keyframe 6 -> 5.
    layer.remove_frame(5).unwrap();
    assert!(layer.keyframes.contains_key(&5));
    assert_eq!(layer.total_frames(), 6);

    // Remove frame inside keyframe 0 shrinks duration and pulls later keys left.
    layer.remove_frame(1).unwrap();
    assert_eq!(layer.keyframes[&0].duration, 1);
    assert!(layer.keyframes.contains_key(&1));
    assert!(layer.keyframes.contains_key(&4));

    // Detect explicit invariant violations.
    let mut bad_layer = Layer::new_default("Bad");
    bad_layer.keyframes.insert(0, Keyframe::blank(3));
    bad_layer.keyframes.insert(2, Keyframe::blank(1));
    assert!(bad_layer.validate_invariants().is_err());

    bad_layer.keyframes.clear();
    bad_layer.keyframes.insert(
        0,
        Keyframe {
            duration: 0,
            content: KeyframeContent::Empty,
            tween: None,
            label: None,
        },
    );
    assert!(bad_layer.validate_invariants().is_err());
}

proptest! {
    #[test]
    fn proptest_timeline_mutations_preserve_invariants(
        ops in prop::collection::vec(
            (0u8..5, 0u32..40, 0u32..40),
            1..80
        )
    ) {
        let mut layer = Layer::new_default("PropLayer");
        for (kind, f1, f2) in ops {
            match kind {
                0 => { let _ = layer.insert_frame(f1); }
                1 => { let _ = layer.remove_frame(f1); }
                2 => { let _ = layer.insert_keyframe(f1); }
                3 => { let _ = layer.insert_blank_keyframe(f1); }
                _ => { let _ = layer.move_keyframe(f1, f2); }
            }
            prop_assert!(layer.validate_invariants().is_ok());
        }
    }
}

#[test]
fn command_history_and_alpha1_commands() {
    let mut project = Project::new_default();
    let scene_id = project.scenes[0].id;
    let layer_id = project.scenes[0].timeline.layers[0].id;
    let mut history = CommandHistory::new();
    assert!(!history.is_dirty());

    // 1. Add element.
    let elem = make_rect_element(50.0, 60.0);
    let elem_id = elem.id();
    let shape_id = match &elem {
        DisplayElement::VectorObject(g) => g.shapes[0].id,
        _ => unreachable!(),
    };
    history
        .execute(
            Box::new(AddElementCommand::new(scene_id, layer_id, 0, elem)),
            &mut project,
        )
        .unwrap();
    assert!(history.is_dirty());
    assert_eq!(
        project.scenes[0].timeline.layers[0].keyframes[&0]
            .content
            .as_vector()
            .unwrap()
            .len(),
        1
    );

    // Undo restores clean state and reverts empty keyframe.
    assert!(history.undo(&mut project).unwrap());
    assert!(!history.is_dirty());
    assert!(matches!(
        project.scenes[0].timeline.layers[0].keyframes[&0].content,
        KeyframeContent::Empty
    ));
    assert!(history.redo(&mut project).unwrap());
    assert!(history.is_dirty());

    // 2. Update transform & style.
    let new_tf = Transform2D {
        x: 120.0,
        y: 80.0,
        rotation: 0.5,
        ..Transform2D::IDENTITY
    };
    history
        .execute(
            Box::new(UpdateElementTransformCommand::new(
                scene_id, layer_id, 0, elem_id, new_tf,
            )),
            &mut project,
        )
        .unwrap();
    assert_eq!(
        project.scenes[0].timeline.layers[0].keyframes[&0]
            .content
            .as_vector()
            .unwrap()[0]
            .transform()
            .unwrap()
            .x,
        120.0
    );

    history
        .execute(
            Box::new(UpdateShapeStyleCommand::new(
                scene_id,
                layer_id,
                0,
                elem_id,
                shape_id,
                Some(FillStyle::Solid(ColorRef::Literal(ColorRgba8::from_rgb(
                    10, 20, 30,
                )))),
                None,
            )),
            &mut project,
        )
        .unwrap();

    // 3. F8 Convert selection to symbol + Undo.
    let f8_cmd = ConvertSelectionToSymbolCommand::new(
        scene_id,
        layer_id,
        0,
        vec![elem_id],
        "HeroBox",
        SymbolKind::Graphic,
        [100.0, 80.0],
    );
    let sym_id = f8_cmd.symbol_id();
    let inst_id = f8_cmd.instance_id();
    history.execute(Box::new(f8_cmd), &mut project).unwrap();
    assert!(project.library.symbols.contains_key(&sym_id));
    let kf_elems = project.scenes[0].timeline.layers[0].keyframes[&0]
        .content
        .as_vector()
        .unwrap();
    assert_eq!(kf_elems.len(), 1);
    assert_eq!(kf_elems[0].id(), inst_id);
    // Symbol internal element had transform shifted by -pivot: (120 - 100, 80 - 80) = (20, 0).
    let sym_inner_tf = project.library.symbols[&sym_id].timeline.layers[0].keyframes[&0]
        .content
        .as_vector()
        .unwrap()[0]
        .transform()
        .unwrap();
    assert_eq!(sym_inner_tf.x, 20.0);
    assert_eq!(sym_inner_tf.y, 0.0);

    // Undo F8 restores original element and removes symbol from library.
    history.undo(&mut project).unwrap();
    assert!(!project.library.symbols.contains_key(&sym_id));
    assert_eq!(
        project.scenes[0].timeline.layers[0].keyframes[&0]
            .content
            .as_vector()
            .unwrap()[0]
            .id(),
        elem_id
    );

    // 4. Layer commands (add, reorder, toggle state, remove).
    let layer2 = Layer::new_default("Foreground");
    let layer2_id = layer2.id;
    history
        .execute(
            Box::new(AddLayerCommand::new(scene_id, layer2, None)),
            &mut project,
        )
        .unwrap();
    assert_eq!(project.scenes[0].timeline.layers.len(), 2);
    assert_eq!(project.scenes[0].timeline.layers[1].id, layer2_id);

    history
        .execute(
            Box::new(ReorderLayerCommand::new(scene_id, 1, 0)),
            &mut project,
        )
        .unwrap();
    assert_eq!(project.scenes[0].timeline.layers[0].id, layer2_id);

    history
        .execute(
            Box::new(UpdateLayerStateCommand::new(
                scene_id,
                layer2_id,
                LayerStateChange::Visible(false),
            )),
            &mut project,
        )
        .unwrap();
    assert!(!project.scenes[0].timeline.layers[0].visible);

    // 5. Swatch commands + mark_saved branching dirty behavior.
    history.mark_saved();
    assert!(!history.is_dirty());

    let swatch_id = ColorSwatchId::new();
    history
        .execute(
            Box::new(AddSwatchCommand::new(ColorSwatch {
                id: swatch_id,
                name: "Jacket".to_string(),
                color: ColorRgba8::from_rgb(200, 50, 50),
                source_link: None,
            })),
            &mut project,
        )
        .unwrap();
    assert!(history.is_dirty());

    history
        .execute(
            Box::new(UpdateSwatchCommand::new(ColorSwatch {
                id: swatch_id,
                name: "Jacket v2".to_string(),
                color: ColorRgba8::from_rgb(50, 200, 50),
                source_link: None,
            })),
            &mut project,
        )
        .unwrap();
    assert_eq!(
        project.library.swatches[&swatch_id].color,
        ColorRgba8::from_rgb(50, 200, 50)
    );

    // Undo back to saved state -> clean.
    history.undo(&mut project).unwrap();
    history.undo(&mut project).unwrap();
    assert!(!history.is_dirty());

    // Undo past saved state, then branch -> saved_depth invalidated.
    history.undo(&mut project).unwrap();
    assert!(history.is_dirty());
    history
        .execute(
            Box::new(InsertFrameCommand::new(scene_id, layer_id, 0)),
            &mut project,
        )
        .unwrap();
    assert!(history.is_dirty());

    // Timeline commands + RemoveElementCommand + ReplaceKeyframeElementsCommand.
    history
        .execute(
            Box::new(InsertKeyframeCommand::new(scene_id, layer_id, 1)),
            &mut project,
        )
        .unwrap();
    history
        .execute(
            Box::new(SetTweenCommand::new(
                scene_id,
                layer_id,
                0,
                Some(TweenConfig::ease_in()),
            )),
            &mut project,
        )
        .unwrap();
    history
        .execute(
            Box::new(RemoveElementCommand::new(scene_id, layer_id, 0, elem_id)),
            &mut project,
        )
        .unwrap();
    assert!(
        project.scenes[0]
            .timeline
            .layer(layer_id)
            .unwrap()
            .keyframes[&0]
            .content
            .as_vector()
            .unwrap()
            .is_empty()
    );
    history.undo(&mut project).unwrap();
    assert_eq!(
        project.scenes[0]
            .timeline
            .layer(layer_id)
            .unwrap()
            .keyframes[&0]
            .content
            .as_vector()
            .unwrap()
            .len(),
        1
    );

    history
        .execute(
            Box::new(ReplaceKeyframeElementsCommand::new(
                scene_id,
                layer_id,
                0,
                vec![make_rect_element(1.0, 2.0)],
            )),
            &mut project,
        )
        .unwrap();
    assert_eq!(
        project.scenes[0]
            .timeline
            .layer(layer_id)
            .unwrap()
            .keyframes[&0]
            .content
            .as_vector()
            .unwrap()[0]
            .transform()
            .unwrap()
            .x,
        1.0
    );
    history.undo(&mut project).unwrap();
    assert_eq!(
        project.scenes[0]
            .timeline
            .layer(layer_id)
            .unwrap()
            .keyframes[&0]
            .content
            .as_vector()
            .unwrap()[0]
            .id(),
        elem_id
    );

    history
        .execute(
            Box::new(RemoveLayerCommand::new(scene_id, layer2_id)),
            &mut project,
        )
        .unwrap();
    assert_eq!(project.scenes[0].timeline.layers.len(), 1);
    history.undo(&mut project).unwrap();
    assert_eq!(project.scenes[0].timeline.layers.len(), 2);
}

#[test]
fn clr_save_load_roundtrip_and_version_check() {
    let dir = temp_test_dir("clr_io");
    let clr_path = dir.join("episode_01.clr");

    let mut project = Project::new_default();
    project.metadata.title = "Episode 1".to_string();
    project.metadata.author = "Animator".to_string();
    project.settings.fps = FrameRate::FPS_23_976;

    // Add a symbol, audio asset, bitmap asset, camera track, and rich elements.
    let sym_id = SymbolId::new();
    let mut sym_layer = Layer::new_default("Mouth");
    sym_layer
        .keyframes
        .get_mut(&0)
        .unwrap()
        .content
        .ensure_vector_mut()
        .unwrap()
        .push(make_rect_element(5.0, 10.0));
    project.library.symbols.insert(
        sym_id,
        Symbol {
            id: sym_id,
            name: "MouthSym".to_string(),
            kind: SymbolKind::Graphic,
            timeline: Timeline {
                layers: vec![sym_layer],
            },
            pivot: [0.0, 0.0],
            folder_id: None,
            source_link: None,
        },
    );

    let audio_id = AudioAssetId::new();
    project.library.audio_assets.insert(
        audio_id,
        AudioAssetMeta {
            id: audio_id,
            name: "voice.wav".to_string(),
            archive_path: "assets/audio/voice.wav".to_string(),
            format: "wav".to_string(),
            sample_rate: 48_000,
            channels: 2,
            total_samples: 48_000,
            duration_secs: 1.0,
            folder_id: None,
        },
    );

    let bitmap_id = BitmapAssetId::new();
    project.library.bitmap_assets.insert(
        bitmap_id,
        BitmapAssetMeta {
            id: bitmap_id,
            name: "bg.png".to_string(),
            archive_path: "assets/images/bg.png".to_string(),
            format: "png".to_string(),
            width: 1920,
            height: 1080,
            folder_id: None,
        },
    );

    let scene = &mut project.scenes[0];
    scene.camera = Some(CameraTrack {
        enabled: true,
        keyframes: BTreeMap::from([(
            0,
            CameraKeyframe {
                position: [960.0, 540.0],
                zoom: 1.25,
                rotation: 0.05,
                duration: 24,
                tween: Some(TweenConfig::ease_out()),
            },
        )]),
    });

    let elems = scene.timeline.layers[0]
        .keyframes
        .get_mut(&0)
        .unwrap()
        .content
        .ensure_vector_mut()
        .unwrap();
    elems.push(DisplayElement::SymbolInstance(SymbolInstance {
        id: ElementId::new(),
        symbol_id: sym_id,
        transform: Transform2D::IDENTITY,
        color_effect: ColorEffect::default(),
        playback: SymbolPlayback::SingleFrame { frame: 0 },
        first_frame: 0,
        blend_mode: BlendMode::Multiply,
    }));
    elems.push(DisplayElement::BitmapInstance(BitmapInstance {
        id: ElementId::new(),
        asset_id: bitmap_id,
        transform: Transform2D::IDENTITY,
        color_effect: ColorEffect::default(),
        blend_mode: BlendMode::Normal,
    }));

    let mut audio_layer = Layer::new_empty("Dialogue", LayerKind::Audio);
    audio_layer.keyframes.insert(
        0,
        Keyframe {
            duration: 24,
            content: KeyframeContent::Audio(AudioKeyframeContent {
                clips: vec![AudioClipPlacement {
                    id: ClipId::new(),
                    asset_id: audio_id,
                    sync_mode: AudioSyncMode::Stream,
                    trim_start_samples: 0,
                    trim_end_samples: None,
                    volume_db: -3.0,
                    pan: 0.0,
                    fade_in_samples: 128,
                    fade_out_samples: 256,
                    loop_count: 0,
                }],
            }),
            tween: None,
            label: Some("Line 1".to_string()),
        },
    );
    scene.timeline.layers.push(audio_layer);

    let mut assets = AssetStore::new();
    assets.audio.insert(audio_id, vec![1, 2, 3, 4, 5, 6]);
    assets.images.insert(bitmap_id, vec![137, 80, 78, 71]);

    save_project(&clr_path, &project, &assets).unwrap();
    assert!(clr_path.exists());
    assert!(!dir.join("episode_01.clr.tmp").exists());

    // Inspect ZIP compression methods directly.
    {
        let f = File::open(&clr_path).unwrap();
        let mut zip = ZipArchive::new(f).unwrap();
        assert_eq!(
            zip.by_name("manifest.json").unwrap().compression(),
            CompressionMethod::Deflated
        );
        assert_eq!(
            zip.by_name("library.json").unwrap().compression(),
            CompressionMethod::Deflated
        );
        assert_eq!(
            zip.by_name("assets/audio/voice.wav").unwrap().compression(),
            CompressionMethod::Stored
        );
        assert_eq!(
            zip.by_name("assets/images/bg.png").unwrap().compression(),
            CompressionMethod::Stored
        );
    }

    // Load back and verify lossless roundtrip.
    let (loaded_project, loaded_assets) = load_project(&clr_path).unwrap();
    assert_eq!(loaded_project, project);
    assert_eq!(loaded_assets, assets);

    // Verify recovery snapshot creation.
    let recovery_dir = dir.join("recovery");
    let rec_path =
        write_recovery_snapshot(&recovery_dir, "Episode 01!", &project, &assets).unwrap();
    assert!(rec_path.exists());
    let (rec_project, rec_assets) = load_project(&rec_path).unwrap();
    assert_eq!(rec_project, project);
    assert_eq!(rec_assets, assets);

    // Verify unsupported format_version rejection.
    let bad_version_path = dir.join("future.clr");
    {
        let f = File::create(&bad_version_path).unwrap();
        let mut zip = ZipWriter::new(f);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(br#"{"format_version":999,"metadata":{"title":"","author":"","created_at":"","modified_at":""},"settings":{"width":1920,"height":1080,"fps":{"num":24,"den":1},"background_color":{"r":255,"g":255,"b":255,"a":255},"audio_sample_rate":48000},"scenes":[]}"#).unwrap();
        zip.finish().unwrap();
    }
    let err = load_project(&bad_version_path).unwrap_err();
    assert!(matches!(
        err,
        ModelError::UnsupportedFormatVersion {
            found: 999,
            max_supported: 1
        }
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn layer_kind_extend_and_element_appearance_commands_roundtrip() {
    let mut project = Project::new_default();
    let mut history = CommandHistory::new();
    let scene_id = project.scenes[0].id;
    let layer_id = project.scenes[0].timeline.layers[0].id;

    // 1. Toggle LayerKind Normal -> Guide -> Normal via Undo/Redo.
    assert_eq!(project.scenes[0].timeline.layers[0].kind, LayerKind::Normal);
    history
        .execute(
            Box::new(UpdateLayerStateCommand::new(
                scene_id,
                layer_id,
                LayerStateChange::Kind(LayerKind::Guide),
            )),
            &mut project,
        )
        .unwrap();
    assert_eq!(project.scenes[0].timeline.layers[0].kind, LayerKind::Guide);
    history.undo(&mut project).unwrap();
    assert_eq!(project.scenes[0].timeline.layers[0].kind, LayerKind::Normal);
    history.redo(&mut project).unwrap();
    assert_eq!(project.scenes[0].timeline.layers[0].kind, LayerKind::Guide);

    // 2. ExtendLayerToFrameCommand extends last keyframe and undoes cleanly.
    assert_eq!(project.scenes[0].timeline.layers[0].total_frames(), 1);
    history
        .execute(
            Box::new(ExtendLayerToFrameCommand::new(scene_id, layer_id, 24)),
            &mut project,
        )
        .unwrap();
    assert_eq!(project.scenes[0].timeline.layers[0].total_frames(), 24);
    history.undo(&mut project).unwrap();
    assert_eq!(project.scenes[0].timeline.layers[0].total_frames(), 1);
    history.redo(&mut project).unwrap();
    assert_eq!(project.scenes[0].timeline.layers[0].total_frames(), 24);

    // 3. UpdateElementAppearanceCommand updates BitmapInstance ColorEffect + BlendMode.
    let asset_id = BitmapAssetId::new();
    let bmp_id = ElementId::new();
    let bmp = BitmapInstance {
        id: bmp_id,
        asset_id,
        transform: Transform2D::IDENTITY,
        color_effect: ColorEffect::default(),
        blend_mode: BlendMode::Normal,
    };
    history
        .execute(
            Box::new(AddElementCommand::new(
                scene_id,
                layer_id,
                0,
                DisplayElement::BitmapInstance(bmp),
            )),
            &mut project,
        )
        .unwrap();

    let new_effect = ColorEffect {
        alpha: 0.45,
        brightness: -0.2,
        tint_color: None,
        tint_amount: 0.0,
    };
    history
        .execute(
            Box::new(UpdateElementAppearanceCommand::new(
                scene_id,
                layer_id,
                0,
                bmp_id,
                new_effect,
                BlendMode::Multiply,
            )),
            &mut project,
        )
        .unwrap();

    let check = |p: &Project| match &p.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
    {
        DisplayElement::BitmapInstance(b) => (b.color_effect, b.blend_mode),
        _ => panic!("expected BitmapInstance"),
    };
    assert_eq!(check(&project), (new_effect, BlendMode::Multiply));

    history.undo(&mut project).unwrap();
    assert_eq!(check(&project), (ColorEffect::default(), BlendMode::Normal));

    history.redo(&mut project).unwrap();
    assert_eq!(check(&project), (new_effect, BlendMode::Multiply));
}

#[test]
fn stroke_segment_colors_serde_legacy_and_command_undo() {
    // Empty segment_colors should be omitted when serialized.
    let plain = StrokeStyle::new(ColorRef::Literal(ColorRgba8::BLACK), 2.0);
    let plain_json = serde_json::to_string(&plain).unwrap();
    assert!(!plain_json.contains("segment_colors"));

    // Legacy JSON without `segment_colors` deserializes cleanly.
    let legacy = r#"{"color":{"Literal":{"r":0,"g":0,"b":0,"a":255}},"width":3.0,"cap":"Round","join":"Round","miter_limit":4.0}"#;
    let parsed: StrokeStyle = serde_json::from_str(legacy).unwrap();
    assert!(parsed.segment_colors.is_empty());
    assert_eq!(
        parsed.color_for_segment(0),
        ColorRef::Literal(ColorRgba8::BLACK)
    );

    // Populated segment_colors roundtrips accurately, including transparent & swatch refs.
    let sw_id = ColorSwatchId::new();
    let mut styled = StrokeStyle::new(ColorRef::Literal(ColorRgba8::BLACK), 4.0);
    styled.set_segment_color(1, ColorRef::Literal(ColorRgba8::TRANSPARENT));
    styled.set_segment_color(2, ColorRef::Swatch(sw_id));
    let rt: StrokeStyle = serde_json::from_str(&serde_json::to_string(&styled).unwrap()).unwrap();
    assert_eq!(rt.segment_colors.len(), 2);
    assert_eq!(rt.color_for_segment(0), ColorRef::Literal(ColorRgba8::BLACK));
    assert_eq!(
        rt.color_for_segment(1),
        ColorRef::Literal(ColorRgba8::TRANSPARENT)
    );
    assert_eq!(rt.color_for_segment(2), ColorRef::Swatch(sw_id));

    // UpdateShapeStyleCommand undoes and redoes segment color edits.
    let mut project = Project::new_default();
    let scene_id = project.scenes[0].id;
    let layer_id = project.scenes[0].timeline.layers[0].id;
    let group_id = ElementId::new();
    let shape_id = ElementId::new();
    let shape = VectorShape {
        id: shape_id,
        path: SerializableBezPath::new(vec![
            PathElement::MoveTo([0.0, 0.0]),
            PathElement::LineTo([100.0, 0.0]),
            PathElement::LineTo([100.0, 100.0]),
            PathElement::ClosePath,
        ]),
        fill: None,
        stroke: Some(plain.clone()),
        fill_rule: FillRule::NonZero,
    };
    let mut history = CommandHistory::new();
    history
        .execute(
            Box::new(AddElementCommand::new(
                scene_id,
                layer_id,
                0,
                DisplayElement::VectorObject(VectorGroup {
                    id: group_id,
                    shapes: vec![shape],
                    transform: Transform2D::IDENTITY,
                    is_drawing_object: false,
                }),
            )),
            &mut project,
        )
        .unwrap();

    history
        .execute(
            Box::new(UpdateShapeStyleCommand::new(
                scene_id,
                layer_id,
                0,
                group_id,
                shape_id,
                None,
                Some(styled.clone()),
            )),
            &mut project,
        )
        .unwrap();

    let get_stroke = |p: &Project| match &p.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
    {
        DisplayElement::VectorObject(g) => g.shapes[0].stroke.clone().unwrap(),
        _ => panic!("expected VectorObject"),
    };
    assert_eq!(get_stroke(&project).segment_colors.len(), 2);

    history.undo(&mut project).unwrap();
    assert!(get_stroke(&project).segment_colors.is_empty());

    history.redo(&mut project).unwrap();
    assert_eq!(get_stroke(&project).segment_colors.len(), 2);
}

#[test]
fn external_library_import_remaps_segment_stroke_swatches() {
    let mut master = Project::new_default();
    let sw_id = ColorSwatchId::new();
    master.library.swatches.insert(
        sw_id,
        ColorSwatch {
            id: sw_id,
            name: "SegAccent".to_string(),
            color: ColorRgba8::new(0x22, 0xAA, 0xEE, 255),
            source_link: None,
        },
    );
    let mut st = StrokeStyle::new(ColorRef::Literal(ColorRgba8::BLACK), 3.0);
    st.set_segment_color(0, ColorRef::Swatch(sw_id));
    let sym_id = SymbolId::new();
    let mut sym_layer = Layer::new_default("Layer 1");
    sym_layer.keyframes.get_mut(&0).unwrap().content =
        KeyframeContent::Vector(vec![DisplayElement::VectorObject(VectorGroup {
            id: ElementId::new(),
            shapes: vec![VectorShape {
                id: ElementId::new(),
                path: SerializableBezPath::new(vec![
                    PathElement::MoveTo([0.0, 0.0]),
                    PathElement::LineTo([50.0, 0.0]),
                ]),
                fill: None,
                stroke: Some(st),
                fill_rule: FillRule::NonZero,
            }],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        })]);
    master.library.symbols.insert(
        sym_id,
        Symbol {
            id: sym_id,
            name: "SegSym".to_string(),
            kind: SymbolKind::Graphic,
            timeline: Timeline {
                layers: vec![sym_layer],
            },
            pivot: [0.0, 0.0],
            folder_id: None,
            source_link: None,
        },
    );

    let mut target = Project::new_default();
    let lib_ref = ExternalLibraryRef {
        id: ExternalLibraryId::new(),
        name: "Master".to_string(),
        path: "master.clrlib".to_string(),
    };
    let mut history = CommandHistory::new();
    history
        .execute(
            Box::new(ImportExternalSymbolCommand::new(
                lib_ref,
                master.library.clone(),
                sym_id,
                true,
            )),
            &mut target,
        )
        .unwrap();

    let imported_sym = target.library.symbols.values().next().unwrap();
    let DisplayElement::VectorObject(g) = &imported_sym.timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
    else {
        panic!("expected VectorObject");
    };
    let ColorRef::Swatch(remapped_sw) = g.shapes[0].stroke.as_ref().unwrap().color_for_segment(0)
    else {
        panic!("expected remapped swatch ColorRef");
    };
    assert!(
        target.library.swatches.contains_key(&remapped_sw),
        "remapped segment swatch must exist in target library"
    );
    assert_eq!(
        target.library.swatches[&remapped_sw].color,
        ColorRgba8::new(0x22, 0xAA, 0xEE, 255)
    );
}

#[test]
fn group_and_ungroup_elements_command_preserve_world_geometry_and_undo() {
    use kurbo::Shape;

    let mut project = Project::new_default();
    let scene_id = project.scenes[0].id;
    let layer_id = project.scenes[0].timeline.layers[0].id;
    let mut history = CommandHistory::new();

    let make_rect = |x: f64, y: f64| {
        let mut path = kurbo::BezPath::new();
        path.move_to((-10.0, -10.0));
        path.line_to((10.0, -10.0));
        path.line_to((10.0, 10.0));
        path.line_to((-10.0, 10.0));
        path.close_path();
        DisplayElement::VectorObject(VectorGroup {
            id: ElementId::new(),
            shapes: vec![VectorShape {
                id: ElementId::new(),
                path: SerializableBezPath::from(&path),
                fill: Some(FillStyle::Solid(ColorRgba8::new(0xAA, 0x44, 0x22, 255).into())),
                stroke: None,
                fill_rule: FillRule::NonZero,
            }],
            transform: Transform2D {
                x,
                y,
                ..Transform2D::IDENTITY
            },
            is_drawing_object: false,
        })
    };

    let e1 = make_rect(100.0, 100.0);
    let e2 = make_rect(200.0, 150.0);
    let id1 = e1.id();
    let id2 = e2.id();
    history
        .execute(
            Box::new(AddElementCommand::new(scene_id, layer_id, 0, e1)),
            &mut project,
        )
        .unwrap();
    history
        .execute(
            Box::new(AddElementCommand::new(scene_id, layer_id, 0, e2)),
            &mut project,
        )
        .unwrap();

    let gcmd = GroupElementsCommand::new(scene_id, layer_id, 0, vec![id1, id2]);
    let gid = gcmd.grouped_id();
    history.execute(Box::new(gcmd), &mut project).unwrap();

    let els = project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(els.len(), 1);
    let DisplayElement::VectorObject(grp) = &els[0] else {
        panic!("expected VectorObject");
    };
    assert_eq!(grp.id, gid);
    assert_eq!(grp.shapes.len(), 2);
    // Combined bbox spans [90..210, 90..160] -> center (150, 125).
    assert!((grp.transform.x - 150.0).abs() < 1e-6);
    assert!((grp.transform.y - 125.0).abs() < 1e-6);
    let s0_world = {
        let mut p = grp.shapes[0].path.to_kurbo();
        p.apply_affine(grp.transform.to_affine());
        p.bounding_box()
    };
    assert!((s0_world.x0 - 90.0).abs() < 1e-6);
    assert!((s0_world.x1 - 110.0).abs() < 1e-6);

    // Ungroup restores 2 separate VectorObjects at identical world positions.
    let ucmd = UngroupElementsCommand::new(scene_id, layer_id, 0, vec![gid]);
    history.execute(Box::new(ucmd), &mut project).unwrap();
    assert_eq!(
        project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        2
    );

    // Undo ungroup -> back to 1 group; undo group -> back to original 2 objects.
    history.undo(&mut project).unwrap();
    assert_eq!(
        project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        1
    );
    history.undo(&mut project).unwrap();
    let orig_els = project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(orig_els.len(), 2);
    assert_eq!(orig_els[0].id(), id1);
    assert_eq!(orig_els[1].id(), id2);
}

#[test]
fn stroke_width_profile_and_dash_serde_backwards_compat() {
    // Default stroke omits new fields for backwards-compatible JSON.
    let plain = StrokeStyle::new(ColorRef::Literal(ColorRgba8::BLACK), 4.0);
    let plain_json = serde_json::to_string(&plain).unwrap();
    assert!(!plain_json.contains("width_profile"));
    assert!(!plain_json.contains("dash_pattern"));
    assert!(!plain_json.contains("dash_offset"));

    // Legacy JSON without Phase 5 fields loads cleanly with empty defaults.
    let legacy = r#"{"color":{"Literal":{"r":0,"g":0,"b":0,"a":255}},"width":3.0,"cap":"Round","join":"Round","miter_limit":4.0}"#;
    let parsed: StrokeStyle = serde_json::from_str(legacy).unwrap();
    assert!(parsed.width_profile.is_empty());
    assert!(parsed.dash_pattern.is_empty());
    assert_eq!(parsed.dash_offset, 0.0);

    // Populated width profile & dash pattern roundtrip cleanly and upsert merges/clamps/sorts.
    let mut styled = StrokeStyle::new(ColorRef::Literal(ColorRgba8::BLACK), 8.0);
    styled.width_profile = StrokeStyle::profile_taper_both();
    styled.upsert_width_point(StrokeWidthPoint {
        t: 0.51,
        left_ratio: 2.0,
        right_ratio: 1.5,
    });
    assert_eq!(styled.width_profile.len(), 3);
    assert!((styled.width_profile[1].left_ratio - 2.0).abs() < 1e-6);
    styled.upsert_width_point(StrokeWidthPoint {
        t: 0.25,
        left_ratio: 99.0,
        right_ratio: -1.0,
    });
    assert_eq!(styled.width_profile.len(), 4);
    assert!((styled.width_profile[1].left_ratio - 6.0).abs() < 1e-6);
    assert!((styled.width_profile[1].right_ratio - 0.05).abs() < 1e-6);
    styled.dash_pattern = vec![12.0, 6.0];
    styled.dash_offset = 3.0;

    let rt: StrokeStyle = serde_json::from_str(&serde_json::to_string(&styled).unwrap()).unwrap();
    assert_eq!(rt, styled);
}
