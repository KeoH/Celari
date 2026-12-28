use std::time::{SystemTime, UNIX_EPOCH};

use celaryr_model::DisplayElement;
use celaryr_model::project::{ColorRef, ColorRgba8};
use celaryr_vector::EraserMode;
use egui::{Color32, Key, Modifiers, Pos2, Rect, Vec2};
use kurbo::Point;

use crate::app::CelaryrApp;
use crate::coords::StageViewportTransform;
use crate::shortcuts::{ShortcutAction, ToolKind, resolve_key_shortcut};
use crate::theme::{ThemeMode, ThemeTokens};

fn temp_test_dir(name: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("celaryr_app_test_{name}_{nanos}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn make_synthetic_wav(sample_rate: u32, num_frames: u32) -> Vec<u8> {
    let channels: u16 = 1;
    let bits_per_sample: u16 = 16;
    let data_bytes = num_frames * u32::from(channels) * u32::from(bits_per_sample / 8);
    let riff_size = 36 + data_bytes;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample / 8);
    out.extend_from_slice(&byte_rate.to_le_bytes());
    let block_align = channels * (bits_per_sample / 8);
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for i in 0..num_frames {
        let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32 / sample_rate as f32);
        let s = (phase.sin() * 16000.0) as i16;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[test]
fn theme_tokens_match_spec_and_toggle_cleanly() {
    let dark = ThemeTokens::grafito_suave();
    assert_eq!(dark.bg_canvas, Color32::from_rgb(0x13, 0x15, 0x1A));
    assert_eq!(dark.bg_panel, Color32::from_rgb(0x1B, 0x1E, 0x25));
    assert_eq!(dark.bg_elevated, Color32::from_rgb(0x23, 0x27, 0x30));
    assert_eq!(dark.bg_hover, Color32::from_rgb(0x2B, 0x30, 0x3B));
    assert_eq!(dark.text_primary, Color32::from_rgb(0xE7, 0xE9, 0xEE));
    assert_eq!(dark.text_secondary, Color32::from_rgb(0x9C, 0xA3, 0xB2));
    assert_eq!(dark.text_muted, Color32::from_rgb(0x66, 0x6E, 0x7F));
    assert_eq!(dark.accent, Color32::from_rgb(0xE5, 0x90, 0x4D));
    assert_eq!(dark.audio_wave, Color32::from_rgb(0x4D, 0xB6, 0xAC));
    assert_eq!(dark.onion_prev, Color32::from_rgb(0xE0, 0x5A, 0x6D));
    assert_eq!(dark.onion_next, Color32::from_rgb(0x34, 0xB3, 0x8A));

    let dark_vis = dark.to_visuals();
    assert!(dark_vis.dark_mode);
    assert_eq!(dark_vis.panel_fill, dark.bg_panel);

    let same_mode = ThemeMode::GrafitoSuave.toggle();
    assert_eq!(same_mode, ThemeMode::GrafitoSuave);
    assert!(same_mode.tokens().to_visuals().dark_mode);
}

#[test]
fn coords_hidpi_roundtrip_and_cursor_centered_zoom() {
    let mut vp = StageViewportTransform::new(1920, 1080);
    vp.update_metrics(
        Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(800.0, 600.0)),
        2.0,
        1920,
        1080,
    );
    vp.fit_stage(20.0);

    let stage_pt = Point::new(420.0, 315.0);
    let screen_pt = vp.stage_to_screen(stage_pt);
    let back_stage = vp.screen_to_stage(screen_pt);
    assert!((back_stage.x - stage_pt.x).abs() < 1e-4);
    assert!((back_stage.y - stage_pt.y).abs() < 1e-4);

    // Physical pixel roundtrip under 2.0 HiDPI scale.
    let phys = vp.stage_to_physical(stage_pt);
    let from_phys = vp.physical_to_stage(phys);
    assert!((from_phys.x - stage_pt.x).abs() < 1e-4);
    assert!((from_phys.y - stage_pt.y).abs() < 1e-4);
    assert_eq!(vp.viewport_physical_size(), [1600, 1200]);

    // Cursor-centered zoom must keep the world point under `cursor` fixed.
    let cursor = Pos2::new(612.0, 275.0);
    let world_before = vp.screen_to_stage(cursor);
    vp.zoom_at_screen_pos(1.75, cursor);
    let world_after = vp.screen_to_stage(cursor);
    assert!((world_before.x - world_after.x).abs() < 1e-4);
    assert!((world_before.y - world_after.y).abs() < 1e-4);

    // Pan by screen delta.
    let before_center = vp.center_stage;
    vp.pan_by_screen_delta(Vec2::new(100.0, -50.0));
    assert!(vp.center_stage.x < before_center.x);
    assert!(vp.center_stage.y > before_center.y);
}

#[test]
fn shortcuts_enforce_audit_c03_and_flash_keymap() {
    let none = Modifiers::NONE;
    // Audit C-03: Enter = Play/Pause, Space MUST NOT trigger Play/Pause.
    assert_eq!(
        resolve_key_shortcut(Key::Enter, none, false),
        Some(ShortcutAction::PlayPause)
    );
    assert_eq!(resolve_key_shortcut(Key::Space, none, false), None);

    assert_eq!(
        resolve_key_shortcut(Key::Comma, none, false),
        Some(ShortcutAction::PrevFrame)
    );
    assert_eq!(
        resolve_key_shortcut(Key::Period, none, false),
        Some(ShortcutAction::NextFrame)
    );
    assert_eq!(
        resolve_key_shortcut(Key::F5, none, false),
        Some(ShortcutAction::InsertFrame)
    );
    assert_eq!(
        resolve_key_shortcut(Key::F6, none, false),
        Some(ShortcutAction::InsertKeyframe)
    );
    assert_eq!(
        resolve_key_shortcut(Key::F7, none, false),
        Some(ShortcutAction::InsertBlankKeyframe)
    );
    assert_eq!(
        resolve_key_shortcut(Key::F8, none, false),
        Some(ShortcutAction::ConvertToSymbol)
    );
    assert_eq!(
        resolve_key_shortcut(Key::Tab, none, false),
        Some(ShortcutAction::ToggleFocusMode)
    );

    let alt = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };
    assert_eq!(
        resolve_key_shortcut(Key::O, alt, false),
        Some(ShortcutAction::ToggleOnionSkin)
    );

    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    assert_eq!(
        resolve_key_shortcut(Key::Z, ctrl, false),
        Some(ShortcutAction::Undo)
    );
    assert_eq!(
        resolve_key_shortcut(Key::Y, ctrl, false),
        Some(ShortcutAction::Redo)
    );
    assert_eq!(
        resolve_key_shortcut(Key::S, ctrl, false),
        Some(ShortcutAction::SaveProject)
    );
    assert_eq!(
        resolve_key_shortcut(Key::J, ctrl, false),
        Some(ShortcutAction::DocumentSettings)
    );
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::NONE
    };
    assert_eq!(
        resolve_key_shortcut(Key::J, ctrl_shift, false),
        Some(ShortcutAction::JoinPaths)
    );
    assert_eq!(resolve_key_shortcut(Key::J, ctrl_shift, true), None);
    assert_eq!(
        resolve_key_shortcut(Key::ArrowUp, ctrl, false),
        Some(ShortcutAction::BringForward)
    );
    assert_eq!(
        resolve_key_shortcut(Key::ArrowDown, ctrl, false),
        Some(ShortcutAction::SendBackward)
    );
    assert_eq!(
        resolve_key_shortcut(Key::ArrowUp, ctrl_shift, false),
        Some(ShortcutAction::BringToFront)
    );
    assert_eq!(
        resolve_key_shortcut(Key::ArrowDown, ctrl_shift, false),
        Some(ShortcutAction::SendToBack)
    );
    assert_eq!(resolve_key_shortcut(Key::ArrowUp, ctrl, true), None);
    assert_eq!(resolve_key_shortcut(Key::ArrowDown, ctrl, true), None);
    assert_eq!(resolve_key_shortcut(Key::ArrowUp, ctrl_shift, true), None);
    assert_eq!(resolve_key_shortcut(Key::ArrowDown, ctrl_shift, true), None);

    // Suppress tool keys when editing text.
    assert_eq!(resolve_key_shortcut(Key::V, none, true), None);
    assert_eq!(
        resolve_key_shortcut(Key::V, none, false),
        Some(ShortcutAction::SelectTool(ToolKind::Selection))
    );
}

#[test]
fn headless_app_tools_curve_bend_paint_eraser_symbol_and_clr_roundtrip() {
    let mut app = CelaryrApp::new_headless();

    // 1. Draw a Rectangle (`R`)
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
    app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools.on_pointer_drag(
        Point::new(300.0, 260.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.1,
    );
    let committed = app
        .tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("rect commit");
    assert!(committed);
    assert_eq!(app.tools.selected_ids.len(), 1);

    // 2. Direct curve edge bending (`A` Subselection on top edge x=200, y=100)
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Subselection));
    app.tools.on_pointer_down(
        Point::new(200.0, 100.0),
        false,
        12.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    app.tools.on_pointer_drag(
        Point::new(200.0, 60.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.3,
    );
    let bent = app
        .tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("curve bend");
    assert!(bent);

    // Verify Undo restores and Redo reapplies.
    app.handle_shortcut(ShortcutAction::Undo);
    app.handle_shortcut(ShortcutAction::Redo);

    // 3. Paint Bucket (`K`) fill recoloring inside the rectangle
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::PaintBucket));
    let new_fill = ColorRgba8::new(0x4D, 0xB6, 0xAC, 255);
    app.tools.settings.fill_color = ColorRef::Literal(new_fill);
    app.tools.on_pointer_down(
        Point::new(200.0, 180.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.4,
    );

    // 4. Draw Pencil (`Y`) and Brush (`B`) strokes
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Pencil));
    app.tools.on_pointer_down(
        Point::new(400.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.5,
    );
    app.tools.on_pointer_drag(
        Point::new(450.0, 150.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.55,
    );
    app.tools.on_pointer_drag(
        Point::new(500.0, 110.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.6,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("pencil")
    );

    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Brush));
    app.tools.on_pointer_down(
        Point::new(600.0, 120.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.7,
    );
    app.tools.on_pointer_drag(
        Point::new(640.0, 180.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.75,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("brush")
    );

    // 5. Eraser (`E`) over the Pencil stroke
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Eraser));
    app.tools.settings.eraser_mode = EraserMode::Normal;
    app.tools.settings.eraser_radius = 25.0;
    app.tools.on_pointer_down(
        Point::new(450.0, 140.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.8,
    );
    app.tools.on_pointer_drag(
        Point::new(460.0, 145.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.85,
    );
    let erased = app
        .tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("eraser");
    assert!(erased);

    // 6. Focus Mode toggle (`Tab`) & Onion Skin toggle (`Alt+O`) & Timeline F5/F6/F7
    app.handle_shortcut(ShortcutAction::ToggleFocusMode);
    assert!(app.focus_mode);
    app.handle_shortcut(ShortcutAction::ToggleOnionSkin);
    assert!(app.onion_skin.enabled);
    app.handle_shortcut(ShortcutAction::InsertFrame);
    app.handle_shortcut(ShortcutAction::NextFrame);
    assert_eq!(app.current_frame, 1);
    app.handle_shortcut(ShortcutAction::InsertKeyframe);
    app.handle_shortcut(ShortcutAction::NextFrame);
    app.handle_shortcut(ShortcutAction::InsertBlankKeyframe);
    let els_at_2 = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(2)
        .unwrap()
        .1
        .content
        .as_vector();
    assert!(els_at_2.is_none());

    // 7. Import synthetic WAV audio and verify waveform + master clock sync
    let wav = make_synthetic_wav(48_000, 48_000);
    let audio_id = app
        .import_audio_bytes("tone.wav", Some("wav"), wav)
        .expect("import wav");
    assert!(app.waveforms.contains_key(&audio_id));
    assert!(app.audio_sources.contains_key(&audio_id));
    app.seek_and_scrub(12);
    assert_eq!(app.audio_engine.current_frame(), 12);

    // Verify Layer 0 at frame 0 still has vector elements (remember audio layer was inserted at index 0).
    let vec_layer = &app.project.scenes[0].timeline.layers[1];
    let vec_els = vec_layer.keyframe_at(0).unwrap().1.content.as_vector().unwrap();
    assert!(vec_els.iter().any(|e| matches!(e, DisplayElement::VectorObject(_))));

    // 8. Save and reload `.clr` project atomically
    let dir = temp_test_dir("roundtrip");
    let clr_path = dir.join("scene.clr");
    app.save_to_path(&clr_path).expect("save clr");
    assert!(!app.history.is_dirty());

    let mut app2 = CelaryrApp::new_headless();
    app2.load_from_path(&clr_path).expect("load clr");
    assert_eq!(app2.project.scenes[0].timeline.layers.len(), 2);
    assert!(app2.waveforms.contains_key(&audio_id));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn headless_free_transform_subselection_and_convert_to_symbol() {
    let mut app = CelaryrApp::new_headless();

    // Draw an Oval (`O`)
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Oval));
    app.tools.on_pointer_down(
        Point::new(200.0, 200.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools.on_pointer_drag(
        Point::new(320.0, 280.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.1,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("oval")
    );
    let oval_id = app.tools.selected_ids[0];

    // Free Transform (`Q`): move body
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::FreeTransform));
    app.tools.on_pointer_down(
        Point::new(260.0, 240.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    app.tools.on_pointer_drag(
        Point::new(300.0, 270.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.3,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("free transform")
    );

    // Subselection (`A`): inspect nodes
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Subselection));
    let ov = app.tools.build_overlay(&app.project, 0, 0, 0);
    assert!(!ov.subselection_nodes.is_empty());

    // F8 Convert to Symbol via Command
    let scene_id = app.project.scenes[0].id;
    let layer_id = app.project.scenes[0].timeline.layers[0].id;
    let cmd = celaryr_model::ConvertSelectionToSymbolCommand::new(
        scene_id,
        layer_id,
        0,
        vec![oval_id],
        "Bola",
        celaryr_model::elements::SymbolKind::Graphic,
        [260.0, 240.0],
    );
    let sym_id = cmd.symbol_id();
    app.history
        .execute(Box::new(cmd), &mut app.project)
        .expect("F8 convert to symbol");
    assert!(app.project.library.symbols.contains_key(&sym_id));
}

#[test]
fn export_dialog_defaults_to_transparent_background_and_tracks_current_frame() {
    let mut app = CelaryrApp::new_headless();
    assert!(app.export_dialog.transparent_background);

    app.current_frame = 12;
    app.export_dialog
        .open_for_project_at_frame(&app.project, app.scene_idx, app.current_frame);
    assert!(app.export_dialog.open);
    assert_eq!(app.export_dialog.target_frame, 12);
    assert!(app.export_dialog.transparent_background);
}

#[test]
fn app_icon_data_has_valid_rgba_buffer_and_brand_colors() {
    let icon = crate::icons::app_icon_data();
    assert_eq!(icon.width, 64);
    assert_eq!(icon.height, 64);
    assert_eq!(icon.rgba.len(), (64 * 64 * 4) as usize);

    // Center area should be opaque (inside the rounded dark squircle)
    let center_idx = ((32 * 64 + 32) * 4) as usize;
    assert_eq!(icon.rgba[center_idx + 3], 255);

    // Extreme corner (0, 0) should be transparent outside the rounded rect
    assert_eq!(icon.rgba[3], 0);
}

#[test]
fn panel_visibility_toggles_and_reset_layout_work_cleanly() {
    let mut app = CelaryrApp::new_headless();
    assert!(app.show_toolbar);
    assert!(app.show_timeline);
    assert!(app.show_properties);
    assert!(app.show_library);
    assert!(app.is_right_panel_visible());
    assert!(app.dock_state.find_tab(&crate::app::DockTab::Timeline).is_some());

    // Hide timeline cleanly
    app.set_timeline_visible(false);
    assert!(!app.show_timeline);
    assert!(app.dock_state.find_tab(&crate::app::DockTab::Timeline).is_none());
    assert!(app.dock_state.find_tab(&crate::app::DockTab::Stage).is_some());

    // Restore timeline cleanly
    app.set_timeline_visible(true);
    assert!(app.show_timeline);
    assert!(app.dock_state.find_tab(&crate::app::DockTab::Timeline).is_some());

    // Independent right panel toggles (Propiedades / Biblioteca)
    app.show_properties = false;
    assert!(app.is_right_panel_visible());
    app.show_library = false;
    assert!(!app.is_right_panel_visible());

    app.toggle_right_panel();
    assert!(app.show_properties);
    assert!(app.show_library);
    assert!(app.is_right_panel_visible());

    // Reset restores everything
    app.show_toolbar = false;
    app.set_timeline_visible(false);
    app.focus_mode = true;
    app.reset_panel_layout();
    assert!(app.show_toolbar);
    assert!(app.show_timeline);
    assert!(app.show_properties);
    assert!(app.show_library);
    assert!(!app.focus_mode);
    assert!(app.dock_state.find_tab(&crate::app::DockTab::Timeline).is_some());
}

#[test]
fn character_fill_workflow_pencil_autoclose_and_multi_stroke_paint_bucket() {
    let mut app = CelaryrApp::new_headless();
    let fill_col = ColorRef::Literal(ColorRgba8::new(0x44, 0xAA, 0xEE, 255));
    app.tools.settings.fill_color = fill_col;
    app.tools.settings.use_fill = true;

    // 1. Draw a loop with Pencil (`Y`) ending within auto-close snap distance of start.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Pencil));
    let loop_pts = [
        Point::new(100.0, 100.0),
        Point::new(200.0, 100.0),
        Point::new(200.0, 200.0),
        Point::new(100.0, 200.0),
        Point::new(105.0, 106.0),
    ];
    app.tools.on_pointer_down(
        loop_pts[0],
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    for (i, &p) in loop_pts.iter().enumerate().skip(1) {
        app.tools
            .on_pointer_drag(p, false, &mut app.project, 0, 0, 0, i as f64 * 0.05);
    }
    let committed = app
        .tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("pencil commit");
    assert!(committed);

    {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        assert_eq!(els.len(), 1);
        let DisplayElement::VectorObject(g) = &els[0] else {
            panic!("expected VectorObject");
        };
        assert_eq!(
            g.shapes[0].fill,
            Some(celaryr_model::FillStyle::Solid(fill_col)),
            "auto-closed pencil loop should be filled"
        );
    }

    // 2. Draw 4 separate Line strokes forming an enclosed square at (400..560, 100..260).
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Line));
    let segs = [
        (Point::new(400.0, 100.0), Point::new(560.0, 100.0)),
        (Point::new(560.0, 100.0), Point::new(560.0, 260.0)),
        (Point::new(560.0, 260.0), Point::new(400.0, 260.0)),
        (Point::new(400.0, 260.0), Point::new(400.0, 100.0)),
    ];
    for (a, b) in segs {
        app.tools.on_pointer_down(
            a,
            false,
            5.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            0.0,
        );
        app.tools
            .on_pointer_drag(b, false, &mut app.project, 0, 0, 0, 0.1);
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("line commit");
    }

    // 3. Click inside the 4 lines with Paint Bucket (`K`) to flood-fill the enclosed region.
    let bucket_col = ColorRef::Literal(ColorRgba8::new(0xFF, 0x66, 0x33, 255));
    app.tools.settings.fill_color = bucket_col;
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::PaintBucket));
    let filled = app.tools.on_pointer_down(
        Point::new(480.0, 180.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    assert!(filled, "paint bucket should fill multi-stroke enclosed region");

    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    // 1 pencil loop + 4 lines + 1 new fill region = 6 elements, fill placed at bottom (index 0).
    assert_eq!(els.len(), 6);
    let DisplayElement::VectorObject(fill_group) = &els[0] else {
        panic!("expected fill VectorObject at index 0");
    };
    assert_eq!(
        fill_group.shapes[0].fill,
        Some(celaryr_model::FillStyle::Solid(bucket_col))
    );
}

#[test]
fn character_symbol_create_hit_test_duplicate_and_break_apart() {
    let mut app = CelaryrApp::new_headless();

    // 1. Draw an off-center Oval at (200, 160)..(320, 280), center = (260, 220).
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Oval));
    app.tools.on_pointer_down(
        Point::new(200.0, 160.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools.on_pointer_drag(
        Point::new(320.0, 280.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.1,
    );
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("oval commit");
    assert_eq!(app.tools.selected_ids.len(), 1);

    // 2. Convert selection to Symbol using selection_world_bbox center as pivot.
    let bb = crate::tools::selection_world_bbox(&app.project, 0, 0, 0, &app.tools.selected_ids)
        .expect("selection bbox");
    assert!((bb.center().x - 260.0).abs() < 1.0);
    assert!((bb.center().y - 220.0).abs() < 1.0);

    let scene_id = app.project.scenes[0].id;
    let layer_id = app.project.scenes[0].timeline.layers[0].id;
    let cmd = celaryr_model::ConvertSelectionToSymbolCommand::new(
        scene_id,
        layer_id,
        0,
        app.tools.selected_ids.clone(),
        "Ojo",
        celaryr_model::SymbolKind::Graphic,
        [bb.center().x, bb.center().y],
    );
    let sym_id = cmd.symbol_id();
    let inst_id = cmd.instance_id();
    app.history
        .execute(Box::new(cmd), &mut app.project)
        .expect("convert to symbol");

    // 3. Clear selection and click directly on (260, 220) with Selection (`V`) — MUST hit the SymbolInstance!
    app.tools.clear_selection();
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Selection));
    app.tools.on_pointer_down(
        Point::new(260.0, 220.0),
        false,
        6.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    assert_eq!(
        app.tools.selected_ids,
        vec![inst_id],
        "clicking on symbol artwork must select the SymbolInstance"
    );

    // 4. Duplicate (`Ctrl+D`) to reuse the symbol shape.
    app.handle_shortcut(ShortcutAction::DuplicateSelection);
    assert_eq!(app.tools.selected_ids.len(), 1);
    let dup_id = app.tools.selected_ids[0];
    assert_ne!(dup_id, inst_id);
    {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        assert_eq!(els.len(), 2);
        let DisplayElement::SymbolInstance(dup_inst) =
            els.iter().find(|e| e.id() == dup_id).unwrap()
        else {
            panic!("expected duplicated SymbolInstance");
        };
        assert_eq!(dup_inst.symbol_id, sym_id);
        assert!((dup_inst.transform.x - 284.0).abs() < 1.0);
        assert!((dup_inst.transform.y - 244.0).abs() < 1.0);
    }

    // 5. Break apart (`Ctrl+B`) the duplicate back into an editable VectorObject, and verify Undo.
    app.handle_shortcut(ShortcutAction::BreakApartSymbol);
    {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        assert_eq!(els.len(), 2);
        assert!(matches!(els[0], DisplayElement::SymbolInstance(_)));
        assert!(matches!(els[1], DisplayElement::VectorObject(_)));
    }
    app.handle_shortcut(ShortcutAction::Undo);
    {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        assert!(matches!(els[1], DisplayElement::SymbolInstance(_)));
    }
}

#[test]
fn library_symbol_thumbnail_renders_symbol_fill_and_context_menu_actions_work() {
    use crate::stage::StageContextAction;

    let mut app = CelaryrApp::new_headless();
    app.tools.settings.object_drawing = true;
    let bright_green = ColorRgba8::new(0x22, 0xCC, 0x55, 255);
    app.tools.settings.fill_color = ColorRef::Literal(bright_green);
    app.tools.settings.use_fill = true;

    // 1. Draw two overlapping rectangles (rect1 at bottom, rect2 on top).
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
    for &(x0, y0, x1, y1) in &[
        (100.0, 100.0, 220.0, 220.0),
        (140.0, 140.0, 260.0, 260.0),
    ] {
        app.tools.on_pointer_down(
            Point::new(x0, y0),
            false,
            5.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            0.0,
        );
        app.tools
            .on_pointer_drag(Point::new(x1, y1), false, &mut app.project, 0, 0, 0, 0.1);
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("rect commit");
    }

    let (id1, id2) = {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        assert_eq!(els.len(), 2);
        (els[0].id(), els[1].id())
    };

    // 2. Context menu: Bring rect1 to front, then Send it back.
    app.tools.select_only(id1);
    app.handle_stage_context_action(StageContextAction::BringToFront);
    {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        assert_eq!(els[1].id(), id1);
    }
    app.handle_stage_context_action(StageContextAction::SendToBack);
    {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        assert_eq!(els[0].id(), id1);
    }

    // 3. Context menu: Clear fill, then Fill with current color.
    app.tools.select_only(id2);
    app.handle_stage_context_action(StageContextAction::ClearSelectionFill);
    {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        let DisplayElement::VectorObject(g) = &els[1] else {
            panic!("expected VectorObject");
        };
        assert!(g.shapes[0].fill.is_none());
    }
    app.handle_stage_context_action(StageContextAction::FillSelectionWithCurrentColor);
    {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        let DisplayElement::VectorObject(g) = &els[1] else {
            panic!("expected VectorObject");
        };
        assert_eq!(
            g.shapes[0].fill,
            Some(celaryr_model::FillStyle::Solid(ColorRef::Literal(bright_green)))
        );
    }

    // 4. Convert rect2 to a Symbol and verify Library thumbnail renders non-background green pixels.
    let scene_id = app.project.scenes[0].id;
    let layer_id = app.project.scenes[0].timeline.layers[0].id;
    let cmd = celaryr_model::ConvertSelectionToSymbolCommand::new(
        scene_id,
        layer_id,
        0,
        vec![id2],
        "CajaVerde",
        celaryr_model::SymbolKind::Graphic,
        [200.0, 200.0],
    );
    let sym_id = cmd.symbol_id();
    app.history
        .execute(Box::new(cmd), &mut app.project)
        .expect("convert");

    let thumb_bg = ColorRgba8::new(0x13, 0x15, 0x1A, 255);
    let thumb = crate::inspector::render_symbol_thumbnail(
        &app.project,
        sym_id,
        &app.bitmaps,
        64,
        48,
        thumb_bg,
    )
    .expect("thumbnail rendered");
    assert_eq!(thumb.size, [64, 48]);
    let has_green = thumb
        .pixels
        .iter()
        .any(|p| p.g() > 160 && p.r() < 80 && p.b() < 120);
    assert!(has_green, "symbol thumbnail should contain the green fill");

    // 5. Context menu on empty canvas: InstantiateSymbolAt places instance at exact world point.
    app.handle_stage_context_action(StageContextAction::InstantiateSymbolAt {
        symbol_id: sym_id,
        world_pos: Point::new(512.0, 333.0),
    });
    assert_eq!(app.tools.selected_ids.len(), 1);
    let placed_id = app.tools.selected_ids[0];
    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    let DisplayElement::SymbolInstance(inst) = els.iter().find(|e| e.id() == placed_id).unwrap()
    else {
        panic!("expected SymbolInstance");
    };
    assert_eq!(inst.symbol_id, sym_id);
    assert!((inst.transform.x - 512.0).abs() < 1e-6);
    assert!((inst.transform.y - 333.0).abs() < 1e-6);

    // 6. Drag-and-drop from Library preview onto Stage (Symbol + Bitmap centered at drop point).
    app.drop_library_item_at(
        crate::inspector::LibraryDragItem::Symbol {
            symbol_id: sym_id,
            name: "CajaVerde".to_string(),
            tex_id: None,
        },
        Point::new(700.0, 420.0),
    );
    let dropped_sym_id = app.tools.selected_ids[0];
    let bmp_asset_id = celaryr_model::BitmapAssetId::new();
    app.drop_library_item_at(
        crate::inspector::LibraryDragItem::Bitmap {
            asset_id: bmp_asset_id,
            name: "Fondo.bmp".to_string(),
            width: 100,
            height: 60,
            tex_id: None,
        },
        Point::new(300.0, 200.0),
    );
    let dropped_bmp_id = app.tools.selected_ids[0];
    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    let DisplayElement::SymbolInstance(ds) =
        els.iter().find(|e| e.id() == dropped_sym_id).unwrap()
    else {
        panic!("expected dropped SymbolInstance");
    };
    assert!((ds.transform.x - 700.0).abs() < 1e-6);
    assert!((ds.transform.y - 420.0).abs() < 1e-6);
    let DisplayElement::BitmapInstance(db) =
        els.iter().find(|e| e.id() == dropped_bmp_id).unwrap()
    else {
        panic!("expected dropped BitmapInstance");
    };
    assert!((db.transform.x - 250.0).abs() < 1e-6);
    assert!((db.transform.y - 170.0).abs() < 1e-6);
}

#[test]
fn document_settings_dialog_presets_aspect_and_undoable_resize() {
    use celaryr_model::command::{StageResizeAnchor, UpdateDocumentSettingsCommand};
    use celaryr_model::project::{ColorRgba8, FrameRate, ProjectMetadata, StageSettings};
    use crate::document_dialog::{
        DocumentSettingsDialog, GAME_PRESETS, format_aspect_ratio,
    };

    // 1. Ctrl+J opens DocumentSettingsDialog
    let mut app = CelaryrApp::new_headless();
    assert_eq!(
        resolve_key_shortcut(
            egui::Key::J,
            egui::Modifiers {
                ctrl: true,
                ..Default::default()
            },
            false,
        ),
        Some(ShortcutAction::DocumentSettings)
    );
    app.handle_shortcut(ShortcutAction::DocumentSettings);
    assert!(app.document_dialog.open);

    // 2. Game sprite preset sets square transparent canvas + 12 fps
    let mut dlg = DocumentSettingsDialog::new();
    dlg.open_for_project(&app.project, false);
    dlg.apply_preset(&GAME_PRESETS[2]); // Sprite 256x256
    assert_eq!(dlg.width, 256);
    assert_eq!(dlg.height, 256);
    assert!(dlg.transparent_bg);
    assert_eq!(dlg.background_color.a, 0);
    assert_eq!(format_aspect_ratio(1920, 1080), "16:9 (1.78:1)");
    assert_eq!(format_aspect_ratio(256, 256), "1:1 (1.00:1)");

    // 3. Draw an element at (100, 100), resize stage with Center anchor -> shifts by (+50, +50)
    app.project.settings.width = 200;
    app.project.settings.height = 200;
    app.tools.active_tool = ToolKind::Rectangle;
    app.tools.on_pointer_down(
        Point::new(80.0, 80.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools
        .on_pointer_drag(Point::new(120.0, 120.0), false, &mut app.project, 0, 0, 0, 0.1);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("rect commit");

    let orig_pos = {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        let tr = els[0].transform().unwrap();
        (tr.x, tr.y)
    };

    let cmd = UpdateDocumentSettingsCommand::new(
        StageSettings {
            width: 300,
            height: 300,
            fps: FrameRate::from_f64(23.976).unwrap(),
            background_color: ColorRgba8::TRANSPARENT,
            audio_sample_rate: 44_100,
        },
        ProjectMetadata {
            title: "Hero Sprite".to_string(),
            author: "Studio".to_string(),
            description: "Walk cycle".to_string(),
            ..ProjectMetadata::default()
        },
        StageResizeAnchor::Center,
        false,
    );
    app.history
        .execute(Box::new(cmd), &mut app.project)
        .expect("update doc settings");
    assert_eq!(app.project.settings.width, 300);
    assert_eq!(app.project.settings.fps, FrameRate::FPS_23_976);
    assert_eq!(app.project.metadata.description, "Walk cycle");

    let shifted_pos = {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        let tr = els[0].transform().unwrap();
        (tr.x, tr.y)
    };
    assert!((shifted_pos.0 - (orig_pos.0 + 50.0)).abs() < 1e-6);
    assert!((shifted_pos.1 - (orig_pos.1 + 50.0)).abs() < 1e-6);

    // 4. Undo restores exact dimensions, metadata, and artwork position
    app.history.undo(&mut app.project).expect("undo");
    assert_eq!(app.project.settings.width, 200);
    assert_eq!(app.project.metadata.description, "");
    let restored_pos = {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        let tr = els[0].transform().unwrap();
        (tr.x, tr.y)
    };
    assert!((restored_pos.0 - orig_pos.0).abs() < 1e-6);
    assert!((restored_pos.1 - orig_pos.1).abs() < 1e-6);
}

#[test]
fn scene_panel_management_and_undo_redo_work_end_to_end() {
    use crate::scene_panel::ScenePanelAction;

    // 1. Shift+F2 toggles ScenePanel
    assert_eq!(
        resolve_key_shortcut(
            egui::Key::F2,
            egui::Modifiers {
                shift: true,
                ..Default::default()
            },
            false,
        ),
        Some(ShortcutAction::ToggleScenesPanel)
    );

    let mut app = CelaryrApp::new_headless();
    assert!(!app.scene_panel.open);
    app.handle_shortcut(ShortcutAction::ToggleScenesPanel);
    assert!(app.scene_panel.open);

    // 2. Add a second scene, rename it, duplicate it, reorder, and delete
    assert_eq!(app.project.scenes.len(), 1);
    app.handle_scene_action(ScenePanelAction::AddScene);
    assert_eq!(app.project.scenes.len(), 2);
    assert_eq!(app.scene_idx, 1);

    app.handle_scene_action(ScenePanelAction::RenameScene {
        index: 1,
        new_name: "Intro".to_string(),
    });
    assert_eq!(app.project.scenes[1].name, "Intro");

    app.handle_scene_action(ScenePanelAction::DuplicateScene(1));
    assert_eq!(app.project.scenes.len(), 3);
    assert_eq!(app.project.scenes[2].name, "Intro (copy)");

    app.handle_scene_action(ScenePanelAction::ReorderScene { from: 2, to: 0 });
    assert_eq!(app.project.scenes[0].name, "Intro (copy)");
    assert_eq!(app.scene_idx, 0);

    app.handle_scene_action(ScenePanelAction::DeleteScene(0));
    assert_eq!(app.project.scenes.len(), 2);

    // Undo deletion restores 3 scenes
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(app.project.scenes.len(), 3);
}

#[test]
fn external_master_library_import_sync_unlink_and_clr_roundtrip() {
    use celaryr_model::ids::ColorSwatchId;
    use celaryr_model::project::{ColorRef, ColorRgba8, ColorSwatch};
    use celaryr_model::AddSwatchCommand;

    let tmp_dir = std::env::temp_dir().join(format!(
        "celaryr_ext_lib_test_{}",
        celaryr_model::ids::SceneId::new()
    ));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let master_path = tmp_dir.join("Personajes_Master.clrlib");
    let episode_path = tmp_dir.join("Capitulo_01.clr");

    // 1. Author a master library with a linked swatch and a character symbol using it.
    let mut master_app = CelaryrApp::new_headless();
    master_app.project.metadata.title = "Personajes Master".to_string();
    let skin_id = ColorSwatchId::new();
    master_app
        .history
        .execute(
            Box::new(AddSwatchCommand::new(ColorSwatch {
                id: skin_id,
                name: "Piel Heroe".to_string(),
                color: ColorRgba8::from_rgb(240, 190, 150),
                source_link: None,
            })),
            &mut master_app.project,
        )
        .unwrap();

    master_app.tools.settings.fill_color = ColorRef::Swatch(skin_id);
    master_app.tools.active_tool = ToolKind::Rectangle;
    master_app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        5.0,
        &mut master_app.project,
        &mut master_app.history,
        0,
        0,
        0,
        0.0,
    );
    master_app.tools.on_pointer_drag(
        Point::new(220.0, 220.0),
        false,
        &mut master_app.project,
        0,
        0,
        0,
        0.1,
    );
    master_app
        .tools
        .on_pointer_up(false, &mut master_app.project, &mut master_app.history, 0, 0, 0)
        .unwrap();

    // Convert drawn shape into symbol "Heroe"
    let sid = master_app.project.scenes[0].id;
    let lid = master_app.project.scenes[0].timeline.layers[0].id;
    let conv_cmd = celaryr_model::ConvertSelectionToSymbolCommand::new(
        sid,
        lid,
        0,
        master_app.tools.selected_ids.clone(),
        "Heroe",
        celaryr_model::elements::SymbolKind::Graphic,
        [160.0, 160.0],
    );
    let master_sym_id = conv_cmd.symbol_id();
    master_app
        .history
        .execute(Box::new(conv_cmd), &mut master_app.project)
        .expect("convert to symbol");

    master_app
        .save_library_master_to_path(&master_path)
        .expect("save master .clrlib");

    // 2. Episode opens the master library, imports "Heroe" linked + instantiates on stage.
    let mut ep_app = CelaryrApp::new_headless();
    ep_app.project_path = Some(episode_path.clone());
    let ext_lib_id = ep_app
        .open_external_library_from_path(&master_path)
        .expect("open external lib");
    let local_sym_id = ep_app
        .import_external_symbol(ext_lib_id, master_sym_id, true, true)
        .expect("import external symbol");

    assert!(
        ep_app.project.library.symbols[&local_sym_id]
            .source_link
            .is_some()
    );
    assert_eq!(ep_app.project.library.symbols[&local_sym_id].name, "Heroe");

    // Save & reload episode .clr to verify external library link persists.
    ep_app.save_to_path(&episode_path).expect("save episode");
    let mut reloaded = CelaryrApp::new_headless();
    reloaded
        .load_from_path(&episode_path)
        .expect("reload episode");
    assert_eq!(reloaded.project.library.external_libraries.len(), 1);
    assert!(
        reloaded.project.library.symbols[&local_sym_id]
            .source_link
            .is_some()
    );

    // 3. Update master library (rename symbol to "Heroe v2" and change swatch color) and re-save.
    master_app
        .project
        .library
        .symbols
        .get_mut(&master_sym_id)
        .unwrap()
        .name = "Heroe v2".to_string();
    master_app
        .project
        .library
        .swatches
        .get_mut(&skin_id)
        .unwrap()
        .color = ColorRgba8::from_rgb(100, 200, 255);
    master_app
        .save_library_master_to_path(&master_path)
        .expect("resave master .clrlib");

    // 4. Sync in episode -> updates local symbol & swatch in place preserving local SymbolId.
    let (syms_updated, sws_updated) = reloaded
        .sync_external_libraries(None)
        .expect("sync linked libraries");
    assert!(syms_updated >= 1);
    assert!(sws_updated >= 1);
    assert_eq!(
        reloaded.project.library.symbols[&local_sym_id].name,
        "Heroe v2"
    );
    let updated_skin = reloaded
        .project
        .library
        .swatches
        .values()
        .find(|sw| sw.name == "Piel Heroe")
        .expect("linked swatch present");
    assert_eq!(updated_skin.color, ColorRgba8::from_rgb(100, 200, 255));

    // 5. Undo sync restores previous name & color.
    reloaded.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(reloaded.project.library.symbols[&local_sym_id].name, "Heroe");

    // 6. Unlink clears source_link.
    reloaded.unlink_symbol(local_sym_id);
    assert!(
        reloaded.project.library.symbols[&local_sym_id]
            .source_link
            .is_none()
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn language_defaults_to_english_switches_to_spanish_and_persists_preferences() {
    use crate::i18n::{Language, load_preferences_from, save_preferences_to};
    use crate::scene_panel::ScenePanelAction;

    let mut app = CelaryrApp::new_headless();
    assert_eq!(app.language, Language::English);
    assert_eq!(ToolKind::Selection.label_for(app.language), "Selection");
    assert_eq!(ToolKind::PaintBucket.label_for(app.language), "Paint Bucket");
    assert_eq!(
        ThemeMode::GrafitoSuave.label_for(app.language),
        "Soft Graphite"
    );

    // Switch to Spanish and verify labels & scene actions follow the selected language.
    app.set_language(Language::Spanish);
    assert_eq!(app.language, Language::Spanish);
    assert_eq!(ToolKind::Selection.label_for(app.language), "Selección");
    assert_eq!(
        ToolKind::PaintBucket.label_for(app.language),
        "Bote de Pintura"
    );
    assert_eq!(
        ThemeMode::GrafitoSuave.label_for(app.language),
        "Grafito Suave"
    );

    app.handle_scene_action(ScenePanelAction::AddScene);
    assert_eq!(app.project.scenes[1].name, "Escena 2");

    // Verify code parsing & native names.
    assert_eq!(Language::from_code("en"), Some(Language::English));
    assert_eq!(Language::from_code("ES"), Some(Language::Spanish));
    assert_eq!(Language::from_code("es-ES"), Some(Language::Spanish));
    assert_eq!(Language::from_code("unknown"), None);
    assert_eq!(Language::English.native_name(), "English");
    assert_eq!(Language::Spanish.native_name(), "Español");

    // Verify preferences persistence roundtrip on disk.
    let tmp_dir = std::env::temp_dir().join(format!(
        "celaryr_prefs_test_{}",
        celaryr_model::ElementId::new()
    ));
    let prefs_path = tmp_dir.join("preferences.json");
    assert_eq!(load_preferences_from(&prefs_path).language, Language::English);

    let prefs = crate::i18n::AppPreferences {
        language: Language::Spanish,
        ..crate::i18n::AppPreferences::default()
    };
    save_preferences_to(&prefs_path, &prefs).expect("save preferences");
    assert_eq!(load_preferences_from(&prefs_path), prefs);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

fn make_solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("write png header");
        let pixels = rgba.repeat((width * height) as usize);
        writer.write_image_data(&pixels).expect("write png pixels");
    }
    out
}

#[test]
fn compute_image_stage_transform_all_fit_modes() {
    use crate::app::{ImageFitMode, compute_image_stage_transform};

    // Landscape 400x200 image on 1000x1000 stage.
    let contain = compute_image_stage_transform(400, 200, 1000, 1000, ImageFitMode::Contain);
    assert!((contain.scale_x - 2.5).abs() < 1e-6);
    assert!((contain.scale_y - 2.5).abs() < 1e-6);
    assert!((contain.x - 0.0).abs() < 1e-6);
    assert!((contain.y - 250.0).abs() < 1e-6);

    let cover = compute_image_stage_transform(400, 200, 1000, 1000, ImageFitMode::Cover);
    assert!((cover.scale_x - 5.0).abs() < 1e-6);
    assert!((cover.scale_y - 5.0).abs() < 1e-6);
    assert!((cover.x - (-500.0)).abs() < 1e-6);
    assert!((cover.y - 0.0).abs() < 1e-6);

    let stretch = compute_image_stage_transform(400, 200, 1000, 1000, ImageFitMode::Stretch);
    assert!((stretch.scale_x - 2.5).abs() < 1e-6);
    assert!((stretch.scale_y - 5.0).abs() < 1e-6);
    assert!((stretch.x - 0.0).abs() < 1e-6);
    assert!((stretch.y - 0.0).abs() < 1e-6);

    let orig = compute_image_stage_transform(400, 200, 1000, 1000, ImageFitMode::OriginalCentered);
    assert!((orig.scale_x - 1.0).abs() < 1e-6);
    assert!((orig.scale_y - 1.0).abs() < 1e-6);
    assert!((orig.x - 300.0).abs() < 1e-6);
    assert!((orig.y - 400.0).abs() < 1e-6);

    // Portrait 200x400 image on 1920x1080 stage.
    let p_contain = compute_image_stage_transform(200, 400, 1920, 1080, ImageFitMode::Contain);
    assert!((p_contain.scale_x - 2.7).abs() < 1e-6);
    assert!((p_contain.scale_y - 2.7).abs() < 1e-6);
    assert!((p_contain.x - (1920.0 - 540.0) * 0.5).abs() < 1e-6);
    assert!((p_contain.y - 0.0).abs() < 1e-6);
}

#[test]
fn import_png_as_background_and_guide_end_to_end() {
    use celaryr_model::timeline::LayerKind;
    use celaryr_model::{load_project, save_project};
    use celaryr_render::{CpuRenderer, StageRenderOptions};
    use celaryr_timeline::evaluate_scene;

    use crate::app::{ImageFitMode, ImagePlacementRole};

    let mut app = CelaryrApp::new_headless();
    app.project.settings.width = 400;
    app.project.settings.height = 200;

    // 1. Import solid red PNG and place as Background (Cover).
    let bg_png = make_solid_png(200, 200, [255, 0, 0, 255]);
    let bg_id = app
        .import_bitmap_bytes("bg.png".to_string(), Some("png"), bg_png)
        .expect("import bg png");
    let bg_layer_id = app
        .place_bitmap_as_role(bg_id, ImagePlacementRole::Background, ImageFitMode::Cover)
        .expect("place bg");

    assert_eq!(app.project.scenes[0].timeline.layers.len(), 2);
    let bg_layer = &app.project.scenes[0].timeline.layers[0];
    assert_eq!(bg_layer.id, bg_layer_id);
    assert_eq!(bg_layer.kind, LayerKind::Normal);
    assert!(bg_layer.locked);
    assert!((bg_layer.opacity - 1.0).abs() < 1e-6);
    // Active layer focus stayed on the unlocked normal drawing layer (now at index 1).
    assert_eq!(app.timeline_panel.active_layer_idx, 1);
    assert!(!app.project.scenes[0].timeline.layers[1].locked);

    let bg_el = &bg_layer.keyframe_at(0).unwrap().1.content.as_vector().unwrap()[0];
    let DisplayElement::BitmapInstance(bg_bmp) = bg_el else {
        panic!("expected BitmapInstance on background layer");
    };
    assert!((bg_bmp.transform.scale_x - 2.0).abs() < 1e-6);
    assert!((bg_bmp.transform.y - (-100.0)).abs() < 1e-6);

    // Undo/redo background insertion.
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(app.project.scenes[0].timeline.layers.len(), 1);
    app.handle_shortcut(ShortcutAction::Redo);
    assert_eq!(app.project.scenes[0].timeline.layers.len(), 2);
    app.timeline_panel.active_layer_idx = 1;

    // 2. Import solid blue PNG and place as Guide (Contain).
    let guide_png = make_solid_png(100, 200, [0, 0, 255, 255]);
    let guide_id = app
        .import_bitmap_bytes("sketch.png".to_string(), Some("png"), guide_png)
        .expect("import guide png");
    let guide_layer_id = app
        .place_bitmap_as_role(guide_id, ImagePlacementRole::Guide, ImageFitMode::Contain)
        .expect("place guide");

    // Layers must be ordered: [0] Background, [1] Guide, [2] Layer 1 (active drawing layer).
    let layers = &app.project.scenes[0].timeline.layers;
    assert_eq!(layers.len(), 3);
    assert_eq!(layers[0].id, bg_layer_id);
    assert_eq!(layers[1].id, guide_layer_id);
    assert_eq!(layers[1].kind, LayerKind::Guide);
    assert!(layers[1].locked);
    assert!((layers[1].opacity - 0.40).abs() < 1e-5);
    assert_eq!(layers[2].kind, LayerKind::Normal);
    assert!(!layers[2].locked);
    assert_eq!(app.timeline_panel.active_layer_idx, 2);

    // Verify Contain transform centers the 100x200 image at x=150, y=0, scale=1.0.
    let guide_el = &layers[1].keyframe_at(0).unwrap().1.content.as_vector().unwrap()[0];
    let DisplayElement::BitmapInstance(guide_bmp) = guide_el else {
        panic!("expected BitmapInstance on guide layer");
    };
    assert!((guide_bmp.transform.scale_x - 1.0).abs() < 1e-6);
    assert!((guide_bmp.transform.x - 150.0).abs() < 1e-6);
    assert!((guide_bmp.transform.y - 0.0).abs() < 1e-6);

    // 3. Save to .clr and reload verifying both PNG bitmaps roundtrip cleanly.
    let dir = temp_test_dir("bg_guide_png");
    let path = dir.join("scene_bg_guide.clr");
    save_project(&path, &app.project, &app.assets).expect("save .clr");

    let (reloaded_project, reloaded_assets) = load_project(&path).expect("load .clr");
    let mut reloaded = CelaryrApp::new_headless();
    reloaded.project = reloaded_project;
    reloaded.assets = reloaded_assets;
    reloaded.rebuild_runtime_caches();

    assert_eq!(reloaded.bitmaps.len(), 2);
    assert_eq!(reloaded.bitmaps[&bg_id].width, 200);
    assert_eq!(reloaded.bitmaps[&guide_id].width, 100);

    // 4. Render with CpuRenderer: editor shows blended guide, export excludes guide.
    let eval = evaluate_scene(&reloaded.project, 0, 0).expect("evaluate scene");
    let mut cpu = CpuRenderer::new(400, 200).expect("cpu renderer");

    let editor_px = cpu
        .render_to_premul_rgba8(
            &eval,
            None,
            Some(&reloaded.bitmaps),
            &StageRenderOptions::editor_default(),
        )
        .expect("render editor");
    let export_px = cpu
        .render_to_premul_rgba8(
            &eval,
            None,
            Some(&reloaded.bitmaps),
            &StageRenderOptions::export(false),
        )
        .expect("render export");

    let idx = (100 * 400 + 200) * 4; // center of stage (200, 100)
    assert!(
        editor_px[idx + 2] > 60 && editor_px[idx] < 200,
        "expected blue guide blended over red bg in editor, got {:?}",
        &editor_px[idx..idx + 4]
    );
    assert_eq!(
        &export_px[idx..idx + 4],
        &[255, 0, 0, 255],
        "expected pure red background with guide excluded in export"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn line_tool_curved_with_subselection_promotes_to_cubic_with_handles_and_undo() {
    use celaryr_model::elements::{PathElement, StrokeCap, StrokeJoin};
    use kurbo::{CubicBez, ParamCurve};

    use crate::tools::NodePointKind;

    let mut app = CelaryrApp::new_headless();
    app.tools.settings.stroke_width = 10.0;
    app.tools.settings.stroke_cap = StrokeCap::Square;
    app.tools.settings.stroke_join = StrokeJoin::Bevel;

    // 1. Draw a horizontal line with the Line tool.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Line));
    app.tools.on_pointer_down(
        Point::new(100.0, 200.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools.on_pointer_drag(
        Point::new(400.0, 200.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.1,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("commit line")
    );

    let get_shape = |p: &celaryr_model::Project| match &p.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
    {
        DisplayElement::VectorObject(g) => g.shapes[0].clone(),
        _ => panic!("expected VectorObject"),
    };

    let line_shape = get_shape(&app.project);
    let st = line_shape.stroke.as_ref().expect("line stroke");
    assert_eq!(st.width, 10.0);
    assert_eq!(st.cap, StrokeCap::Square);
    assert_eq!(st.join, StrokeJoin::Bevel);
    assert_eq!(
        line_shape.path.elements,
        vec![
            PathElement::MoveTo([100.0, 200.0]),
            PathElement::LineTo([400.0, 200.0]),
        ]
    );

    // 2. Switch to Subselection (A): verify 2 anchors and 1 bendable midpoint cue.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Subselection));
    let ov = app.tools.build_overlay(&app.project, 0, 0, 0);
    assert_eq!(ov.subselection_nodes.len(), 2);
    assert_eq!(ov.subselection_line_midpoints.len(), 1);
    assert!((ov.subselection_line_midpoints[0].x - 250.0).abs() < 1e-6);
    assert!((ov.subselection_line_midpoints[0].y - 200.0).abs() < 1e-6);

    // Hover on the thick stroke body registers hovered_edge.
    app.tools
        .on_hover(Point::new(250.0, 204.0), 8.0, &app.project, 0, 0, 0);
    assert!(app.tools.hovered_edge.is_some());

    // 3. Pull line downward from midpoint to bend into a cubic Bezier curve.
    app.tools.on_pointer_down(
        Point::new(250.0, 200.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    app.tools.on_pointer_drag(
        Point::new(250.0, 280.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.3,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("commit bend")
    );

    let bent_shape = get_shape(&app.project);
    let [p0, c1, c2, p3] = match bent_shape.path.elements.as_slice() {
        [PathElement::MoveTo(p0), PathElement::CurveTo(c1, c2, p3)] => [*p0, *c1, *c2, *p3],
        other => panic!("expected MoveTo + CurveTo after Subselection bend, got {other:?}"),
    };
    assert_eq!(p0, [100.0, 200.0]);
    assert_eq!(p3, [400.0, 200.0]);
    let mid_eval = CubicBez::new(
        (p0[0], p0[1]),
        (c1[0], c1[1]),
        (c2[0], c2[1]),
        (p3[0], p3[1]),
    )
    .eval(0.5);
    assert!(
        mid_eval.y > 265.0,
        "expected curved midpoint near y=280, got {}",
        mid_eval.y
    );

    let ov_bent = app.tools.build_overlay(&app.project, 0, 0, 0);
    assert_eq!(ov_bent.subselection_nodes.len(), 4);
    assert!(ov_bent.subselection_line_midpoints.is_empty());

    // 4. Drag Control1 handle to create an S-curve.
    let ctrl1_node = ov_bent
        .subselection_nodes
        .iter()
        .find(|n| n.node_ref.kind == NodePointKind::Control1)
        .expect("Control1 handle")
        .world_pos;
    app.tools.on_pointer_down(
        ctrl1_node,
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.4,
    );
    app.tools.on_pointer_drag(
        Point::new(180.0, 120.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.5,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("commit handle drag")
    );

    let s_shape = get_shape(&app.project);
    match s_shape.path.elements.as_slice() {
        [PathElement::MoveTo(_), PathElement::CurveTo(nc1, _, _)] => {
            assert!((nc1[0] - 180.0).abs() < 1e-6);
            assert!((nc1[1] - 120.0).abs() < 1e-6);
        }
        other => panic!("expected cubic after Control1 drag, got {other:?}"),
    }

    // 5. Drag start anchor by (+20, +10): outgoing handle c1 must move with it.
    app.tools.on_pointer_down(
        Point::new(100.0, 200.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.6,
    );
    app.tools.on_pointer_drag(
        Point::new(120.0, 210.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.7,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("commit anchor drag")
    );

    let moved_shape = get_shape(&app.project);
    match moved_shape.path.elements.as_slice() {
        [PathElement::MoveTo(np0), PathElement::CurveTo(nc1, _, _)] => {
            assert!((np0[0] - 120.0).abs() < 1e-6);
            assert!((np0[1] - 210.0).abs() < 1e-6);
            assert!((nc1[0] - 200.0).abs() < 1e-6);
            assert!((nc1[1] - 130.0).abs() < 1e-6);
        }
        other => panic!("expected cubic after anchor drag, got {other:?}"),
    }

    // 6. Undo 3 times reverts cleanly to the original straight line.
    app.handle_shortcut(ShortcutAction::Undo);
    app.handle_shortcut(ShortcutAction::Undo);
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(
        get_shape(&app.project).path.elements,
        vec![
            PathElement::MoveTo([100.0, 200.0]),
            PathElement::LineTo([400.0, 200.0]),
        ]
    );
}

#[test]
fn line_polyline_mode_draw_close_and_bend_segments_with_subselection() {
    use celaryr_model::elements::{PathElement, StrokeJoin};
    use crate::tools::LineMode;

    let mut app = CelaryrApp::new_headless();
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Line));
    app.tools.settings.line_mode = LineMode::Polyline;
    app.tools.settings.stroke_width = 6.0;
    app.tools.settings.stroke_join = StrokeJoin::Miter;

    let click = |app: &mut CelaryrApp, x: f64, y: f64, t: f64| {
        app.tools.on_pointer_down(
            Point::new(x, y),
            false,
            8.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            t,
        )
    };

    // 1. Open 3-segment polyline + Backspace vertex undo + Enter finish.
    click(&mut app, 50.0, 100.0, 0.0);
    click(&mut app, 200.0, 100.0, 0.5);
    click(&mut app, 300.0, 220.0, 1.0);
    click(&mut app, 420.0, 180.0, 1.5);
    assert!(app.tools.has_active_polyline());
    assert_eq!(app.tools.active_polyline_vertex_count(), 4);

    // Backspace pops last vertex instead of deleting canvas elements.
    app.handle_shortcut(ShortcutAction::DeleteSelection);
    assert_eq!(app.tools.active_polyline_vertex_count(), 3);

    click(&mut app, 350.0, 100.0, 2.0);
    assert_eq!(app.tools.active_polyline_vertex_count(), 4);

    // Enter finishes polyline without toggling playback.
    app.handle_shortcut(ShortcutAction::PlayPause);
    assert!(!app.is_playing);
    assert!(!app.tools.has_active_polyline());

    let get_shape = |p: &celaryr_model::Project, idx: usize| match &p.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[idx]
    {
        DisplayElement::VectorObject(g) => g.shapes[0].clone(),
        _ => panic!("expected VectorObject"),
    };

    let s0 = get_shape(&app.project, 0);
    assert!(s0.fill.is_none());
    assert_eq!(s0.stroke.as_ref().unwrap().join, StrokeJoin::Miter);
    assert_eq!(
        s0.path.elements,
        vec![
            PathElement::MoveTo([50.0, 100.0]),
            PathElement::LineTo([200.0, 100.0]),
            PathElement::LineTo([300.0, 220.0]),
            PathElement::LineTo([350.0, 100.0]),
        ]
    );

    // 2. Edit individual segments with Subselection (A).
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Subselection));
    let ov0 = app.tools.build_overlay(&app.project, 0, 0, 0);
    assert_eq!(ov0.subselection_nodes.len(), 4);
    assert_eq!(ov0.subselection_line_midpoints.len(), 3);

    // Bend segment 0 from (125, 100) down to (125, 160).
    click(&mut app, 125.0, 100.0, 2.5);
    app.tools
        .on_pointer_drag(Point::new(125.0, 160.0), false, &mut app.project, 0, 0, 0, 2.6);
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("bend seg 0")
    );
    let ov1 = app.tools.build_overlay(&app.project, 0, 0, 0);
    assert_eq!(ov1.subselection_line_midpoints.len(), 2);
    assert!(matches!(
        get_shape(&app.project, 0).path.elements[1],
        PathElement::CurveTo(_, _, _)
    ));

    // Bend segment 1 from (250, 160) to (280, 120).
    click(&mut app, 250.0, 160.0, 3.0);
    app.tools
        .on_pointer_drag(Point::new(280.0, 120.0), false, &mut app.project, 0, 0, 0, 3.1);
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("bend seg 1")
    );
    let ov2 = app.tools.build_overlay(&app.project, 0, 0, 0);
    assert_eq!(ov2.subselection_line_midpoints.len(), 1);
    let before_move = get_shape(&app.project, 0).path.elements;
    let (old_c2, old_c1) = match (&before_move[1], &before_move[2]) {
        (PathElement::CurveTo(_, c2, _), PathElement::CurveTo(c1, _, _)) => (*c2, *c1),
        other => panic!("expected two CurveTo segments, got {other:?}"),
    };

    // Drag shared vertex (200, 100) by (+15, -10): both tangent handles shift with it.
    click(&mut app, 200.0, 100.0, 3.5);
    app.tools
        .on_pointer_drag(Point::new(215.0, 90.0), false, &mut app.project, 0, 0, 0, 3.6);
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("drag shared vertex")
    );
    let after_move = get_shape(&app.project, 0).path.elements;
    match (&after_move[1], &after_move[2]) {
        (PathElement::CurveTo(_, nc2, p1), PathElement::CurveTo(nc1, _, _)) => {
            assert!((p1[0] - 215.0).abs() < 1e-6);
            assert!((p1[1] - 90.0).abs() < 1e-6);
            assert!((nc2[0] - (old_c2[0] + 15.0)).abs() < 1e-6);
            assert!((nc2[1] - (old_c2[1] - 10.0)).abs() < 1e-6);
            assert!((nc1[0] - (old_c1[0] + 15.0)).abs() < 1e-6);
            assert!((nc1[1] - (old_c1[1] - 10.0)).abs() < 1e-6);
        }
        other => panic!("expected two CurveTo segments after vertex drag, got {other:?}"),
    }

    // Undo restores before vertex move.
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(get_shape(&app.project, 0).path.elements, before_move);

    // 3. Closed polyline (click start vertex to close + fill).
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Line));
    click(&mut app, 500.0, 100.0, 4.0);
    click(&mut app, 650.0, 100.0, 4.5);
    click(&mut app, 575.0, 220.0, 5.0);
    let closed_committed = click(&mut app, 502.0, 101.0, 5.5);
    assert!(closed_committed);
    assert!(!app.tools.has_active_polyline());
    let closed_shape = get_shape(&app.project, 1);
    assert!(matches!(closed_shape.path.elements.last(), Some(PathElement::ClosePath)));
    assert!(closed_shape.fill.is_some());

    // 4. Switching tools auto-commits an in-progress polyline and exposes Subselection nodes.
    click(&mut app, 10.0, 10.0, 6.0);
    click(&mut app, 90.0, 10.0, 6.5);
    click(&mut app, 90.0, 90.0, 7.0);
    assert!(app.tools.has_active_polyline());
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Subselection));
    assert!(!app.tools.has_active_polyline());
    let ov_auto = app.tools.build_overlay(&app.project, 0, 0, 0);
    assert_eq!(ov_auto.subselection_nodes.len(), 3);
    assert_eq!(ov_auto.subselection_line_midpoints.len(), 2);
}

#[test]
fn recent_projects_store_records_deduplicates_orders_and_persists() {
    use crate::recent_projects::{MAX_RECENT_PROJECTS, RecentProjectsStore};
    use celaryr_model::Project;

    let dir = temp_test_dir("recents");
    let store_path = dir.join("recent_projects.json");
    let mut store = RecentProjectsStore::load_from(store_path.clone());
    assert!(store.entries().is_empty());

    let mut p1 = Project::new_default();
    p1.metadata.title = "Alpha".to_string();
    p1.settings.width = 1280;
    p1.settings.height = 720;

    let mut p2 = Project::new_default();
    p2.metadata.title = "Beta".to_string();

    let path1 = dir.join("alpha.clr");
    let path2 = dir.join("beta.clr");

    store.record_project_at(&path1, &p1, 100);
    store.record_project_at(&path2, &p2, 200);
    assert_eq!(store.entries().len(), 2);
    assert_eq!(store.entries()[0].title, "Beta");
    assert_eq!(store.entries()[1].title, "Alpha");

    // Re-recording path1 updates metadata, deduplicates, and moves to top.
    p1.metadata.title = "Alpha v2".to_string();
    store.record_project_at(&path1, &p1, 300);
    assert_eq!(store.entries().len(), 2);
    assert_eq!(store.entries()[0].title, "Alpha v2");
    assert_eq!(store.entries()[0].last_opened_at, 300);

    // Persistence roundtrip.
    let reloaded = RecentProjectsStore::load_from(store_path.clone());
    assert_eq!(reloaded.entries().len(), 2);
    assert_eq!(reloaded.entries()[0].title, "Alpha v2");
    assert_eq!(reloaded.entries()[1].title, "Beta");

    // Cap at MAX_RECENT_PROJECTS.
    for i in 0..(MAX_RECENT_PROJECTS + 5) {
        let mut p = Project::new_default();
        p.metadata.title = format!("Project {i}");
        store.record_project_at(&dir.join(format!("p_{i}.clr")), &p, 1000 + i as u64);
    }
    assert_eq!(store.entries().len(), MAX_RECENT_PROJECTS);
    assert_eq!(
        store.entries()[0].title,
        format!("Project {}", MAX_RECENT_PROJECTS + 4)
    );

    // Remove & clear.
    let first_path = store.entries()[0].path.clone();
    store.remove_by_path(&first_path);
    assert_eq!(store.entries().len(), MAX_RECENT_PROJECTS - 1);
    store.clear();
    assert!(store.entries().is_empty());

    let reloaded_empty = RecentProjectsStore::load_from(store_path);
    assert!(reloaded_empty.entries().is_empty());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn format_recent_directory_and_fps() {
    use crate::recent_projects::{format_fps_compact, format_recent_directory_with_home};
    use std::path::Path;

    assert_eq!(
        format_recent_directory_with_home(
            Path::new("/home/alice/projects/demo/scene.clr"),
            Some("/home/alice"),
        ),
        "~/projects/demo"
    );
    assert_eq!(
        format_recent_directory_with_home(
            Path::new("/home/alice/scene.clr"),
            Some("/home/alice"),
        ),
        "~"
    );
    assert_eq!(
        format_recent_directory_with_home(
            Path::new("/opt/studio/shot01.clr"),
            Some("/home/alice"),
        ),
        "/opt/studio"
    );
    assert_eq!(
        format_recent_directory_with_home(
            Path::new("/Users/bob/art/clip.clr"),
            None,
        ),
        "~/art"
    );

    assert_eq!(format_fps_compact(24, 1), "24 fps");
    assert_eq!(format_fps_compact(60, 1), "60 fps");
    assert_eq!(format_fps_compact(24_000, 1001), "23.98 fps");
    assert_eq!(format_fps_compact(30_000, 1001), "29.97 fps");
    assert_eq!(format_fps_compact(0, 1), "— fps");
}

#[test]
fn welcome_screen_startup_and_project_transitions() {
    use crate::app::PendingProjectTransition;
    use celaryr_model::project::{FrameRate, ProjectMetadata, StageSettings};

    let mut app = CelaryrApp::new_headless_welcome();
    assert!(!app.has_active_project);

    // Editor shortcuts are ignored while rendering the Welcome screen UI.
    let ctx = egui::Context::default();
    let mut raw = egui::RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0)));
    raw.events.push(egui::Event::Key {
        key: Key::F5,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    raw.events.push(egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    raw.events.push(egui::Event::Key {
        key: Key::B,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    let mut out = ctx.run_ui(raw, |ui| {
        app.show_ui(ui);
    });
    out.textures_delta.clear();
    assert!(!app.is_playing);
    assert_eq!(app.tools.active_tool, ToolKind::Selection);
    assert_eq!(app.scene_total_frames(), 1);

    // create_project_with_settings activates the editor with the chosen settings.
    let settings = StageSettings {
        width: 800,
        height: 600,
        fps: FrameRate::FPS_30,
        background_color: ColorRgba8::new(0x10, 0x20, 0x30, 0xFF),
        audio_sample_rate: 48_000,
    };
    let meta = ProjectMetadata {
        title: "Custom Shot".to_string(),
        author: "Tester".to_string(),
        description: String::new(),
        created_at: String::new(),
        modified_at: String::new(),
    };
    app.create_project_with_settings(settings, meta, true);
    assert!(app.has_active_project);
    assert_eq!(app.project.metadata.title, "Custom Shot");
    assert_eq!(app.project.settings.width, 800);
    assert_eq!(app.project.settings.height, 600);
    assert!(app.stage.clip_to_stage);

    // Saving and loading record into recent_projects and activate the project.
    let dir = temp_test_dir("welcome_transitions");
    let file_path = dir.join("custom_shot.clr");
    app.save_to_path(&file_path).expect("save project");
    assert_eq!(app.recent_projects.entries().len(), 1);
    assert_eq!(app.recent_projects.entries()[0].title, "Custom Shot");

    // Clean GoWelcome transition returns immediately.
    app.request_project_transition(PendingProjectTransition::GoWelcome);
    assert!(!app.has_active_project);
    assert!(app.pending_transition.is_none());

    // Loading restores active state.
    app.load_from_path(&file_path).expect("load project");
    assert!(app.has_active_project);

    // Dirty project queues pending_transition instead of closing immediately.
    app.handle_shortcut(ShortcutAction::InsertFrame);
    assert!(app.history.is_dirty());
    app.request_project_transition(PendingProjectTransition::GoWelcome);
    assert!(app.has_active_project);
    assert_eq!(
        app.pending_transition,
        Some(PendingProjectTransition::GoWelcome)
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn demo_project_is_valid_and_evaluates_all_frames() {
    use crate::i18n::Language;
    use crate::welcome::build_demo_project;
    use celaryr_timeline::evaluate_scene;

    for lang in Language::ALL {
        let project = build_demo_project(lang);
        project
            .validate_invariants()
            .expect("demo project invariants must hold");
        assert_eq!(project.scenes[0].timeline.total_frames(), 24);
        assert_eq!(project.settings.width, 1280);
        assert_eq!(project.settings.height, 720);

        for frame in [0, 6, 12, 18, 23] {
            let eval = evaluate_scene(&project, 0, frame).expect("evaluate demo frame");
            assert_eq!(eval.layers.len(), 3);
        }
    }
}

#[test]
fn welcome_screen_renders_cleanly_in_egui_dark_and_light() {
    use crate::i18n::Language;
    use crate::welcome::RecoveryCandidate;
    use celaryr_model::Project;

    let mut populated = Project::new_default();
    populated.metadata.title = "Episode 01 — Opening Sequence".to_string();

    for theme in [ThemeMode::GrafitoSuave] {
        for is_populated in [false, true] {
            let mut app = CelaryrApp::new_headless_welcome();
            app.theme_mode = theme;
            app.language = if is_populated {
                Language::Spanish
            } else {
                Language::English
            };
            if is_populated {
                for i in 0..12 {
                    let mut p = populated.clone();
                    p.metadata.title = format!("Project {i} — Animation");
                    app.recent_projects.record_project_at(
                        &std::path::PathBuf::from(format!("/home/user/animations/proj_{i}.clr")),
                        &p,
                        1000 + i as u64,
                    );
                }
                app.welcome_state.pending_recovery = Some(RecoveryCandidate {
                    path: std::path::PathBuf::from("/tmp/celaryr_recovery/demo_recovery.clr"),
                    title: "Recovered Scene".to_string(),
                    width: 1920,
                    height: 1080,
                    modified_secs: Some(1_700_000_000),
                });
            }

            let ctx = egui::Context::default();
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)));
            let mut out = ctx.run_ui(raw, |ui| {
                app.show_ui(ui);
            });
            out.textures_delta.clear();
            assert!(!out.shapes.is_empty());
        }
    }
}

#[test]
fn arrange_z_order_step_by_step_multi_select_locked_and_undo() {
    use crate::stage::StageContextAction;

    let mut app = CelaryrApp::new_headless();
    app.tools.settings.object_drawing = true;
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
    for i in 0..4 {
        let offset = i as f64 * 20.0;
        app.tools.on_pointer_down(
            Point::new(100.0 + offset, 100.0 + offset),
            false,
            5.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            0.0,
        );
        app.tools.on_pointer_drag(
            Point::new(200.0 + offset, 200.0 + offset),
            false,
            &mut app.project,
            0,
            0,
            0,
            0.1,
        );
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("rect commit");
    }

    let ids = |app: &CelaryrApp| -> Vec<_> {
        app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .iter()
            .map(|e| e.id())
            .collect()
    };

    let initial = ids(&app);
    assert_eq!(initial.len(), 4);
    let [id0, id1, id2, id3] = [initial[0], initial[1], initial[2], initial[3]];

    // Single-selection step forward / backward / front / back
    app.tools.select_only(id0);
    app.handle_shortcut(ShortcutAction::BringForward);
    assert_eq!(ids(&app), vec![id1, id0, id2, id3]);

    app.handle_stage_context_action(StageContextAction::BringForward);
    assert_eq!(ids(&app), vec![id1, id2, id0, id3]);

    app.handle_shortcut(ShortcutAction::SendBackward);
    assert_eq!(ids(&app), vec![id1, id0, id2, id3]);

    app.handle_stage_context_action(StageContextAction::SendBackward);
    assert_eq!(ids(&app), vec![id0, id1, id2, id3]);

    // Boundary no-ops when already at back must NOT push undo entries
    let undo_before = app.history.undo_len();
    app.handle_shortcut(ShortcutAction::SendBackward);
    app.handle_shortcut(ShortcutAction::SendToBack);
    assert_eq!(app.history.undo_len(), undo_before);
    assert_eq!(ids(&app), vec![id0, id1, id2, id3]);

    // Bring to front + boundary no-ops at front
    app.handle_shortcut(ShortcutAction::BringToFront);
    assert_eq!(ids(&app), vec![id1, id2, id3, id0]);
    let undo_before = app.history.undo_len();
    app.handle_shortcut(ShortcutAction::BringForward);
    app.handle_shortcut(ShortcutAction::BringToFront);
    assert_eq!(app.history.undo_len(), undo_before);

    // Send back to [id0, id1, id2, id3]
    app.handle_shortcut(ShortcutAction::SendToBack);
    assert_eq!(ids(&app), vec![id0, id1, id2, id3]);

    // Multi-selection [id0, id2]: preserve relative order across step and extreme moves
    app.tools.selected_ids = vec![id0, id2];
    app.handle_shortcut(ShortcutAction::BringForward);
    assert_eq!(ids(&app), vec![id1, id0, id3, id2]);

    app.handle_shortcut(ShortcutAction::SendBackward);
    assert_eq!(ids(&app), vec![id0, id1, id2, id3]);

    app.handle_shortcut(ShortcutAction::BringToFront);
    assert_eq!(ids(&app), vec![id1, id3, id0, id2]);

    let before_undo = ids(&app);
    app.handle_shortcut(ShortcutAction::SendToBack);
    assert_eq!(ids(&app), vec![id0, id2, id1, id3]);

    // Locked layer blocks arrangement and does not push undo entries
    app.project.scenes[0].timeline.layers[0].locked = true;
    let undo_before_lock = app.history.undo_len();
    app.handle_shortcut(ShortcutAction::BringToFront);
    app.handle_stage_context_action(StageContextAction::BringForward);
    assert_eq!(app.history.undo_len(), undo_before_lock);
    assert_eq!(ids(&app), vec![id0, id2, id1, id3]);

    // Unlock and verify Undo / Redo restore exact order
    app.project.scenes[0].timeline.layers[0].locked = false;
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(ids(&app), before_undo);
    app.handle_shortcut(ShortcutAction::Redo);
    assert_eq!(ids(&app), vec![id0, id2, id1, id3]);
}

#[test]
fn join_paths_and_subselection_drag_to_weld_end_to_end() {
    use celaryr_model::PathElement;

    let draw_line = |app: &mut CelaryrApp, p0: Point, p1: Point| -> celaryr_model::ElementId {
        app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Line));
        app.tools.on_pointer_down(
            p0,
            false,
            5.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            0.0,
        );
        app.tools
            .on_pointer_drag(p1, false, &mut app.project, 0, 0, 0, 0.1);
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("line commit");
        app.tools.selected_ids[0]
    };

    // 1. Batch JoinPaths (Ctrl+Shift+J) on 3 separate lines forming a triangle with small gaps
    let mut app = CelaryrApp::new_headless();
    app.tools.settings.object_drawing = true;
    let l1 = draw_line(&mut app, Point::new(100.0, 100.0), Point::new(220.0, 100.0));
    let l2 = draw_line(&mut app, Point::new(224.0, 103.0), Point::new(160.0, 210.0));
    let l3 = draw_line(&mut app, Point::new(157.0, 206.0), Point::new(103.0, 104.0));
    app.tools.selected_ids = vec![l1, l2, l3];
    app.handle_shortcut(ShortcutAction::JoinPaths);

    {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        assert_eq!(els.len(), 1);
        let DisplayElement::VectorObject(g) = &els[0] else {
            panic!("expected VectorObject");
        };
        assert_eq!(g.shapes.len(), 1);
        assert!(matches!(
            g.shapes[0].path.elements.last(),
            Some(PathElement::ClosePath)
        ));
        assert!(g.shapes[0].fill.is_some());
        assert_eq!(app.tools.selected_ids, vec![g.id]);
    }

    // Undo restores all 3 separate lines cleanly
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(
        app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        3
    );

    // 2. Subselection drag-to-weld between 2 lines, then weld 3rd line to auto-close
    let mut app = CelaryrApp::new_headless();
    app.tools.settings.object_drawing = true;
    let a = draw_line(&mut app, Point::new(100.0, 100.0), Point::new(220.0, 100.0));
    let b = draw_line(&mut app, Point::new(260.0, 120.0), Point::new(160.0, 220.0));
    let _ = a;
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Subselection));
    app.tools.select_only(b);

    // Drag start of line `b` (260,120) onto end of line `a` (220,100)
    app.tools.on_pointer_down(
        Point::new(260.0, 120.0),
        false,
        10.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools.on_pointer_drag(
        Point::new(223.0, 102.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.1,
    );
    let overlay = app.tools.build_overlay(&app.project, 0, 0, 0);
    assert!(
        overlay.live_weld_snap.is_some(),
        "expected magnetic weld snap indicator during drag"
    );
    let welded = app
        .tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("weld commit");
    assert!(welded);

    let merged_id = {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        assert_eq!(els.len(), 1);
        let DisplayElement::VectorObject(g) = &els[0] else {
            panic!("expected VectorObject");
        };
        assert_eq!(g.shapes[0].path.elements.len(), 3);
        g.id
    };

    // Undo restores both lines cleanly
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(
        app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        2
    );
    app.handle_shortcut(ShortcutAction::Redo);

    // Draw a 3rd line starting at (160, 220) and ending at (120, 125), then drag its end onto (100, 100)
    let c = draw_line(&mut app, Point::new(160.0, 220.0), Point::new(120.0, 125.0));
    let _ = merged_id;
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Subselection));
    app.tools.select_only(c);
    app.tools.on_pointer_down(
        Point::new(120.0, 125.0),
        false,
        10.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools.on_pointer_drag(
        Point::new(102.0, 101.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.1,
    );
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("auto-close weld commit");

    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(els.len(), 1);
    let DisplayElement::VectorObject(g) = &els[0] else {
        panic!("expected VectorObject");
    };
    assert!(matches!(
        g.shapes[0].path.elements.last(),
        Some(PathElement::ClosePath)
    ));
    assert!(g.shapes[0].fill.is_some());
}

#[test]
fn selection_tool_moves_unfilled_shapes_without_bending_strokes() {
    let mut app = CelaryrApp::new_headless();
    app.tools.settings.use_fill = false;
    app.tools.settings.use_stroke = true;
    app.tools.settings.stroke_width = 4.0;

    // 1. Draw an unfilled rectangle (100,100)-(300,220)
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
    app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools.on_pointer_drag(
        Point::new(300.0, 220.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.1,
    );
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("rect commit");
    let rect_id = app.tools.selected_ids[0];

    let rect_snapshot = |app: &CelaryrApp| {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        let DisplayElement::VectorObject(g) = els.iter().find(|e| e.id() == rect_id).unwrap()
        else {
            panic!("expected VectorObject");
        };
        (g.transform, g.shapes[0].path.elements.clone())
    };
    let (rect_tr0, rect_path0) = rect_snapshot(&app);

    // 2. Draw a line (400,100)-(550,200)
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Line));
    app.tools.on_pointer_down(
        Point::new(400.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    app.tools.on_pointer_drag(
        Point::new(550.0, 200.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.3,
    );
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("line commit");
    let line_id = app.tools.selected_ids[0];

    let line_snapshot = |app: &CelaryrApp| {
        let els = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap();
        let DisplayElement::VectorObject(g) = els.iter().find(|e| e.id() == line_id).unwrap()
        else {
            panic!("expected VectorObject");
        };
        (g.transform, g.shapes[0].path.elements.clone())
    };
    let (line_tr0, line_path0) = line_snapshot(&app);

    // 3. Selection tool (Animate-style): hovering an UNSELECTED single-shape edge DOES highlight
    // edge bend, and dragging it bends the curve directly without moving the object.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Selection));
    app.tools.clear_selection();
    app.tools
        .on_hover(Point::new(200.0, 100.0), 8.0, &app.project, 0, 0, 0);
    assert!(app.tools.hovered_edge.is_some());

    // Clicking on the unselected line's stroke (no drag) selects it without bending.
    app.tools.on_pointer_down(
        Point::new(475.0, 150.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.35,
    );
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .expect("click selects line");
    assert_eq!(app.tools.selected_ids, vec![line_id]);
    assert_eq!(line_snapshot(&app).1, line_path0);

    // Dragging on the ALREADY SELECTED line's stroke translates the whole line cleanly without bending.
    app.tools.on_pointer_down(
        Point::new(475.0, 150.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.4,
    );
    app.tools.on_pointer_drag(
        Point::new(455.0, 190.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.5,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("move selected line")
    );
    let (line_tr1, line_path1) = line_snapshot(&app);
    assert!((line_tr1.x - (line_tr0.x - 20.0)).abs() < 1e-6);
    assert!((line_tr1.y - (line_tr0.y + 40.0)).abs() < 1e-6);
    assert_eq!(line_path1, line_path0);

    // Dragging an UNSELECTED unfilled rectangle's top edge bends it directly into a CurveTo.
    app.tools.clear_selection();
    app.tools.on_pointer_down(
        Point::new(200.0, 100.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.6,
    );
    app.tools.on_pointer_drag(
        Point::new(200.0, 60.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.7,
    );
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("bend unselected rect edge")
    );
    let (rect_tr1, rect_path1) = rect_snapshot(&app);
    assert!((rect_tr1.x - rect_tr0.x).abs() < 1e-6);
    assert!((rect_tr1.y - rect_tr0.y).abs() < 1e-6);
    assert_ne!(rect_path1, rect_path0);
    assert!(
        rect_path1
            .iter()
            .any(|el| matches!(el, celaryr_model::elements::PathElement::CurveTo(..)))
    );

    // 4. Subselection tool: hovering on the stroke STILL highlights hovered_edge for path editing
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Subselection));
    app.tools
        .on_hover(Point::new(455.0, 190.0), 8.0, &app.project, 0, 0, 0);
    assert!(app.tools.hovered_edge.is_some());
}

#[test]
fn project_custom_colors_appear_in_palette_and_survive_clr_reload() {
    use crate::inspector::{InspectorTab, collect_project_custom_colors};
    use celaryr_model::ids::ColorSwatchId;
    use celaryr_model::project::{ColorRef, ColorRgba8, ColorSwatch};
    use celaryr_model::{AddSwatchCommand, AssetStore, load_project, save_project};

    let c_blue = ColorRgba8::from_hex("#3A86FF").unwrap();
    let c_pink = ColorRgba8::from_hex("#FF006E").unwrap();
    let c_purple = ColorRgba8::from_hex("#8338EC").unwrap();

    let mut app = CelaryrApp::new_headless();
    app.tools.settings.use_fill = true;
    app.tools.settings.use_stroke = true;
    app.tools.settings.stroke_width = 2.0;

    let draw_rect = |app: &mut CelaryrApp,
                     x0: f64,
                     y0: f64,
                     x1: f64,
                     y1: f64,
                     fill: ColorRgba8,
                     stroke: ColorRgba8|
     -> celaryr_model::ElementId {
        app.tools.settings.fill_color = ColorRef::Literal(fill);
        app.tools.settings.stroke_color = ColorRef::Literal(stroke);
        app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
        app.tools.on_pointer_down(
            Point::new(x0, y0),
            false,
            5.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            0.0,
        );
        app.tools.on_pointer_drag(
            Point::new(x1, y1),
            false,
            &mut app.project,
            0,
            0,
            0,
            0.1,
        );
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .expect("rect commit");
        app.tools.selected_ids[0]
    };

    // Draw shapes with #3A86FF, #FF006E, duplicate #3A86FF, and #8338EC (converted to symbol).
    let _r1 = draw_rect(&mut app, 20.0, 20.0, 100.0, 100.0, c_blue, c_blue);
    let r2 = draw_rect(&mut app, 120.0, 20.0, 200.0, 100.0, c_pink, c_blue);
    let _r3 = draw_rect(&mut app, 220.0, 20.0, 300.0, 100.0, c_blue, c_blue);
    let r_sym = draw_rect(&mut app, 320.0, 20.0, 400.0, 100.0, c_purple, c_blue);

    let (sid, lid) = (app.project.scenes[0].id, app.project.scenes[0].timeline.layers[0].id);
    app.history
        .execute(
            Box::new(celaryr_model::ConvertSelectionToSymbolCommand::new(
                sid,
                lid,
                0,
                vec![r_sym],
                "PurpleSym".to_string(),
                celaryr_model::SymbolKind::Graphic,
                [360.0, 60.0],
            )),
            &mut app.project,
        )
        .expect("convert to symbol");

    // 1. Exact deduplicated extraction including colors inside symbols.
    assert_eq!(
        collect_project_custom_colors(&app.project),
        vec![c_blue, c_pink, c_purple]
    );

    // 2. Save .clr and reload fresh — all 3 custom colors survive reload.
    let tmp = std::env::temp_dir().join(format!(
        "celaryr_custom_colors_{}.clr",
        celaryr_model::ElementId::new().0
    ));
    save_project(&tmp, &app.project, &AssetStore::default()).expect("save .clr");
    let (reloaded, _) = load_project(&tmp).expect("load .clr");
    let _ = std::fs::remove_file(&tmp);
    assert_eq!(
        collect_project_custom_colors(&reloaded),
        vec![c_blue, c_pink, c_purple]
    );

    // 3. Promoting #3A86FF into a saved linked swatch removes it from "in use" duplicates.
    app.history
        .execute(
            Box::new(AddSwatchCommand::new(ColorSwatch {
                id: ColorSwatchId::new(),
                name: "#3A86FF".to_string(),
                color: c_blue,
                source_link: None,
            })),
            &mut app.project,
        )
        .expect("add swatch");
    assert_eq!(
        collect_project_custom_colors(&app.project),
        vec![c_pink, c_purple]
    );

    // 4. Removing the shape using #FF006E removes it from "in use" automatically.
    app.tools.select_only(r2);
    app.handle_shortcut(ShortcutAction::DeleteSelection);
    assert_eq!(collect_project_custom_colors(&app.project), vec![c_purple]);

    // 5. Headless UI render of both Propiedades and Biblioteca tabs succeeds cleanly.
    for tab in [InspectorTab::Propiedades, InspectorTab::Biblioteca] {
        app.inspector_panel.active_tab = tab;
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)));
        let mut out = ctx.run_ui(raw, |ui| {
            app.show_ui(ui);
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
    }
}


#[test]
fn timeline_and_inspector_layer_rename_with_undo_redo() {
    let mut app = CelaryrApp::new_headless();
    let layer_id = app.project.scenes[0].timeline.layers[0].id;
    let original_name = app.project.scenes[0].timeline.layers[0].name.clone();

    // 1. Blank / whitespace-only rename is ignored and does not push undo
    let undo_before = app.history.undo_len();
    app.timeline_panel
        .start_layer_rename(layer_id, &original_name, 0);
    app.timeline_panel.rename_buf = "   ".to_string();
    assert!(
        !app.timeline_panel
            .commit_layer_rename(&mut app.project, &mut app.history, 0)
    );
    assert_eq!(app.project.scenes[0].timeline.layers[0].name, original_name);
    assert_eq!(app.history.undo_len(), undo_before);

    // 2. Valid rename updates layer name, supports Undo/Redo
    app.timeline_panel
        .start_layer_rename(layer_id, &original_name, 0);
    app.timeline_panel.rename_buf = "  Background Sketch  ".to_string();
    assert!(
        app.timeline_panel
            .commit_layer_rename(&mut app.project, &mut app.history, 0)
    );
    assert_eq!(
        app.project.scenes[0].timeline.layers[0].name,
        "Background Sketch"
    );

    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(app.project.scenes[0].timeline.layers[0].name, original_name);
    app.handle_shortcut(ShortcutAction::Redo);
    assert_eq!(
        app.project.scenes[0].timeline.layers[0].name,
        "Background Sketch"
    );

    // 3. Headless egui render pass with inline rename active does not panic
    app.timeline_panel
        .start_layer_rename(layer_id, "Background Sketch", 0);
    let ctx = egui::Context::default();
    let mut raw = egui::RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)));
    let mut out = ctx.run_ui(raw, |ui| {
        app.show_ui(ui);
    });
    out.textures_delta.clear();
    assert!(!out.shapes.is_empty());
}

#[test]
fn stroke_color_multi_shape_segments_transparent_and_inspector_ui() {
    use crate::inspector::{InspectorTab, apply_swatch_to_selection, collect_project_custom_colors};
    use crate::stage::StageContextAction;
    use crate::tools::SelectedSegmentRef;
    use celaryr_model::{
        AddElementCommand, ElementId, FillRule, FillStyle, PathElement, SerializableBezPath,
        StrokeStyle, Transform2D, VectorGroup, VectorShape,
    };

    let mut app = CelaryrApp::new_headless();
    let scene_id = app.project.scenes[0].id;
    let layer_id = app.project.scenes[0].timeline.layers[0].id;

    let fill_a = ColorRef::Literal(ColorRgba8::new(0xFF, 0xAA, 0x00, 255));
    let fill_b = ColorRef::Literal(ColorRgba8::new(0x00, 0xAA, 0xFF, 255));
    let seg_custom = ColorRgba8::new(0x11, 0xEE, 0x77, 255);
    let new_stroke_col = ColorRef::Literal(ColorRgba8::new(0xDD, 0x22, 0x44, 255));

    // Group 1 with TWO shapes to verify stroke updates hit ALL shapes in a group.
    let g1_id = ElementId::new();
    let s1a_id = ElementId::new();
    let s1b_id = ElementId::new();
    let g1 = VectorGroup {
        id: g1_id,
        shapes: vec![
            VectorShape {
                id: s1a_id,
                path: SerializableBezPath::new(vec![
                    PathElement::MoveTo([50.0, 50.0]),
                    PathElement::LineTo([150.0, 50.0]),
                    PathElement::LineTo([150.0, 150.0]),
                    PathElement::LineTo([50.0, 150.0]),
                    PathElement::ClosePath,
                ]),
                fill: Some(FillStyle::Solid(fill_a)),
                stroke: Some(StrokeStyle::new(ColorRef::Literal(ColorRgba8::BLACK), 4.0)),
                fill_rule: FillRule::NonZero,
            },
            VectorShape {
                id: s1b_id,
                path: SerializableBezPath::new(vec![
                    PathElement::MoveTo([180.0, 50.0]),
                    PathElement::LineTo([260.0, 50.0]),
                ]),
                fill: None,
                stroke: Some(StrokeStyle::new(ColorRef::Literal(ColorRgba8::BLACK), 3.0)),
                fill_rule: FillRule::NonZero,
            },
        ],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    };

    // Group 2 with a distinct fill to verify stroke updates do not clobber fills.
    let g2_id = ElementId::new();
    let s2_id = ElementId::new();
    let g2 = VectorGroup {
        id: g2_id,
        shapes: vec![VectorShape {
            id: s2_id,
            path: SerializableBezPath::new(vec![
                PathElement::MoveTo([300.0, 50.0]),
                PathElement::LineTo([400.0, 50.0]),
                PathElement::LineTo([400.0, 150.0]),
                PathElement::ClosePath,
            ]),
            fill: Some(FillStyle::Solid(fill_b)),
            stroke: Some(StrokeStyle::new(ColorRef::Literal(ColorRgba8::BLACK), 2.0)),
            fill_rule: FillRule::NonZero,
        }],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    };

    app.history
        .execute(
            Box::new(AddElementCommand::new(
                scene_id,
                layer_id,
                0,
                DisplayElement::VectorObject(g1),
            )),
            &mut app.project,
        )
        .unwrap();
    app.history
        .execute(
            Box::new(AddElementCommand::new(
                scene_id,
                layer_id,
                0,
                DisplayElement::VectorObject(g2),
            )),
            &mut app.project,
        )
        .unwrap();

    // Select both groups and apply a new stroke color via apply_swatch_to_selection.
    app.tools.selected_ids = vec![g1_id, g2_id];
    apply_swatch_to_selection(
        &mut app.project,
        &mut app.history,
        &app.tools,
        0,
        0,
        0,
        new_stroke_col,
        false,
    );

    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    let DisplayElement::VectorObject(out_g1) = &els[0] else {
        panic!("expected g1");
    };
    let DisplayElement::VectorObject(out_g2) = &els[1] else {
        panic!("expected g2");
    };
    assert_eq!(out_g1.shapes[0].stroke.as_ref().unwrap().color, new_stroke_col);
    assert_eq!(out_g1.shapes[1].stroke.as_ref().unwrap().color, new_stroke_col);
    assert_eq!(out_g2.shapes[0].stroke.as_ref().unwrap().color, new_stroke_col);
    // Distinct fills must be preserved!
    assert_eq!(out_g1.shapes[0].fill, Some(FillStyle::Solid(fill_a)));
    assert_eq!(out_g1.shapes[1].fill, None);
    assert_eq!(out_g2.shapes[0].fill, Some(FillStyle::Solid(fill_b)));

    // Select a single segment on g1.shapes[0] and apply a swatch -> only that segment changes.
    let seg_ref = SelectedSegmentRef {
        group_id: g1_id,
        shape_id: s1a_id,
        segment_index: 1,
    };
    app.tools.select_only(g1_id);
    app.tools.selected_segment = Some(seg_ref);
    apply_swatch_to_selection(
        &mut app.project,
        &mut app.history,
        &app.tools,
        0,
        0,
        0,
        ColorRef::Literal(seg_custom),
        false,
    );
    assert!(collect_project_custom_colors(&app.project).contains(&seg_custom));

    // Use StageContextAction to make segment 2 transparent and then reset segment 1.
    app.handle_stage_context_action(StageContextAction::SetSegmentStrokeColor {
        target: SelectedSegmentRef {
            group_id: g1_id,
            shape_id: s1a_id,
            segment_index: 2,
        },
        color: ColorRef::Literal(ColorRgba8::TRANSPARENT),
    });
    app.handle_stage_context_action(StageContextAction::ResetSegmentStrokeColor {
        target: seg_ref,
    });

    let check_g1 = |p: &celaryr_model::Project| match &p.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
    {
        DisplayElement::VectorObject(g) => g.shapes[0].stroke.clone().unwrap(),
        _ => panic!("expected g1"),
    };
    let st = check_g1(&app.project);
    assert_eq!(st.color_for_segment(1), new_stroke_col);
    assert_eq!(
        st.color_for_segment(2),
        ColorRef::Literal(ColorRgba8::TRANSPARENT)
    );
    // Base stroke color remains intact.
    assert_eq!(st.color, new_stroke_col);

    // Undo restores segment 1 custom color.
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(
        check_g1(&app.project).color_for_segment(1),
        ColorRef::Literal(seg_custom)
    );

    // Headless UI render of Propiedades (with selected shape + segment) and Biblioteca passes cleanly.
    app.tools.selected_segment = Some(SelectedSegmentRef {
        group_id: g1_id,
        shape_id: s1a_id,
        segment_index: 2,
    });
    for tab in [InspectorTab::Propiedades, InspectorTab::Biblioteca] {
        app.inspector_panel.active_tab = tab;
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)));
        let mut out = ctx.run_ui(raw, |ui| {
            app.show_ui(ui);
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
    }
}

#[test]
fn coords_rotation_and_flip_roundtrip_zoom_and_pan() {
    let mut vp = StageViewportTransform::new(1280, 720);
    vp.update_metrics(
        Rect::from_min_size(Pos2::new(40.0, 30.0), Vec2::new(900.0, 600.0)),
        2.0,
        1280,
        720,
    );
    vp.fit_stage(20.0);
    vp.rotate_by(35.0_f64.to_radians());
    vp.toggle_flip_x();

    let stage_pt = Point::new(310.0, 240.0);
    let screen_pt = vp.stage_to_screen(stage_pt);
    let back = vp.screen_to_stage(screen_pt);
    assert!((back.x - stage_pt.x).abs() < 1e-3);
    assert!((back.y - stage_pt.y).abs() < 1e-3);

    let phys = vp.stage_to_physical(stage_pt);
    let back_phys = vp.physical_to_stage(phys);
    assert!((back_phys.x - stage_pt.x).abs() < 1e-3);
    assert!((back_phys.y - stage_pt.y).abs() < 1e-3);

    // Zoom centered under rotated + flipped cursor keeps world point pinned.
    let cursor = Pos2::new(620.0, 290.0);
    let before = vp.screen_to_stage(cursor);
    vp.zoom_at_screen_pos(1.6, cursor);
    let after = vp.screen_to_stage(cursor);
    assert!((before.x - after.x).abs() < 1e-3);
    assert!((before.y - after.y).abs() < 1e-3);

    // Panning by screen delta moves the visible stage point by exact +delta on screen.
    let probe = vp.center_stage;
    let s_before = vp.stage_to_screen(probe);
    vp.pan_by_screen_delta(Vec2::new(50.0, -30.0));
    let s_after = vp.stage_to_screen(probe);
    assert!((s_after.x - (s_before.x + 50.0)).abs() < 0.25);
    assert!((s_after.y - (s_before.y - 30.0)).abs() < 0.25);

    vp.reset_view();
    assert_eq!(vp.rotation_rad, 0.0);
    assert!(!vp.flip_x);
    assert_eq!(vp.zoom, 1.0);
}

#[test]
fn clipboard_copy_cut_paste_and_paste_in_place_across_frames() {
    let mut app = CelaryrApp::new_headless();
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
    app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools
        .on_pointer_drag(Point::new(200.0, 180.0), false, &mut app.project, 0, 0, 0, 0.1);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let orig_id = app.tools.selected_ids[0];

    // Copy + Paste on same frame -> cascades by (24, 24) with fresh ElementId.
    app.handle_shortcut(ShortcutAction::CopySelection);
    assert!(app.clipboard.has_content());
    let json = app.clipboard.to_json().expect("clipboard json");
    assert!(app.clipboard.load_from_json(&json));

    app.handle_shortcut(ShortcutAction::Paste);
    let pasted_id = app.tools.selected_ids[0];
    assert_ne!(pasted_id, orig_id);
    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(els.len(), 2);
    let t0 = *els[0].transform().unwrap();
    let t1 = *els[1].transform().unwrap();
    assert!((t1.x - (t0.x + 24.0)).abs() < 1e-6);
    assert!((t1.y - (t0.y + 24.0)).abs() < 1e-6);

    // Cut removes in 1 undo step; Undo restores.
    app.handle_shortcut(ShortcutAction::CutSelection);
    assert_eq!(
        app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        1
    );
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(
        app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        2
    );

    // Paste in Place onto a blank keyframe at frame 5 preserves exact coordinates.
    app.current_frame = 5;
    app.handle_shortcut(ShortcutAction::InsertBlankKeyframe);
    app.handle_shortcut(ShortcutAction::PasteInPlace);
    let f5_els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(5)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(f5_els.len(), 1);
    let t5 = f5_els[0].transform().unwrap();
    assert!((t5.x - t1.x).abs() < 1e-6);
    assert!((t5.y - t1.y).abs() < 1e-6);
}

#[test]
fn snap_point_and_rect_delta_cover_grid_guides_stage_and_objects() {
    use crate::snap::{SnapSettings, snap_point, snap_rect_delta};

    let mut snap = SnapSettings::default();
    snap.snap_to_grid = true;
    snap.grid_size = 32.0;
    snap.guides_x.push(250.0);
    let stage = (1280.0, 720.0);
    let other = [kurbo::Rect::new(400.0, 100.0, 500.0, 200.0)];

    // Snaps to vertical guide at x=250 and stage horizontal center y=360.
    let res = snap_point(Point::new(253.0, 356.0), &snap, stage, &other, 8.0);
    assert!(res.snapped_x);
    assert!(res.snapped_y);
    assert!((res.point.x - 250.0).abs() < 1e-6);
    assert!((res.point.y - 360.0).abs() < 1e-6);
    assert_eq!(res.guide_lines.len(), 2);

    // Moving rect snaps its right edge cleanly to neighbor's left edge x=400.
    let moving = kurbo::Rect::new(200.0, 100.0, 300.0, 180.0);
    let (delta, lines) =
        snap_rect_delta(moving, kurbo::Vec2::new(97.0, 2.0), &snap, stage, &other, 8.0);
    assert!((delta.x - 100.0).abs() < 1e-6);
    assert!((delta.y - 0.0).abs() < 1e-6);
    assert!(!lines.is_empty());

    // Pure grid snap when guides/stage/objects are disabled.
    snap.snap_to_guides = false;
    snap.snap_to_stage = false;
    snap.snap_to_objects = false;
    let g_res = snap_point(Point::new(66.0, 93.0), &snap, stage, &other, 8.0);
    assert!((g_res.point.x - 64.0).abs() < 1e-6);
    assert!((g_res.point.y - 96.0).abs() < 1e-6);
}

#[test]
fn align_distribute_flip_and_group_ungroup_work_with_undo() {
    use crate::align::{
        AlignMode, DistributeMode, FlipAxis, apply_align_selection, apply_distribute_selection,
        apply_flip_selection,
    };
    use crate::tools::element_world_bbox;

    let mut app = CelaryrApp::new_headless();
    app.tools.settings.object_drawing = true;
    let draw_rect = |app: &mut CelaryrApp, x0: f64, y0: f64, x1: f64, y1: f64| {
        app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
        app.tools.on_pointer_down(
            Point::new(x0, y0),
            false,
            5.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            0.0,
        );
        app.tools
            .on_pointer_drag(Point::new(x1, y1), false, &mut app.project, 0, 0, 0, 0.1);
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .unwrap();
        app.tools.selected_ids[0]
    };

    let r1 = draw_rect(&mut app, 100.0, 100.0, 150.0, 150.0);
    let r2 = draw_rect(&mut app, 180.0, 200.0, 230.0, 250.0);
    let r3 = draw_rect(&mut app, 500.0, 300.0, 550.0, 350.0);
    let ids = vec![r1, r2, r3];

    // Align Top across selection -> all share y0 = 100.
    assert!(apply_align_selection(
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        &ids,
        AlignMode::Top,
        false
    ));
    for id in &ids {
        let el = app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .iter()
            .find(|e| e.id() == *id)
            .unwrap();
        assert!((element_world_bbox(el, &app.project).y0 - 100.0).abs() < 1e-4);
    }

    // Distribute horizontally -> r2 center becomes midpoint of r1 (125) and r3 (525) = 325.
    assert!(apply_distribute_selection(
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        &ids,
        DistributeMode::Horizontal
    ));
    let r2_el = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()
        .iter()
        .find(|e| e.id() == r2)
        .unwrap();
    assert!((element_world_bbox(r2_el, &app.project).center().x - 325.0).abs() < 1e-4);

    // Flip horizontal mirrors r1 and r3 around group center X=325.
    assert!(apply_flip_selection(
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        &ids,
        FlipAxis::Horizontal
    ));
    let r1_after = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()
        .iter()
        .find(|e| e.id() == r1)
        .unwrap();
    assert!((element_world_bbox(r1_after, &app.project).center().x - 525.0).abs() < 1e-4);
    assert!(r1_after.transform().unwrap().scale_x < 0.0);

    // Group -> 1 VectorObject with 3 shapes; Ungroup -> back to 3 objects.
    app.tools.selected_ids = ids.clone();
    app.handle_shortcut(ShortcutAction::GroupSelection);
    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(els.len(), 1);
    let DisplayElement::VectorObject(grp) = &els[0] else {
        panic!("expected grouped VectorObject");
    };
    assert_eq!(grp.shapes.len(), 3);

    app.handle_shortcut(ShortcutAction::UngroupSelection);
    assert_eq!(
        app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn boolean_combine_sculpting_eraser_and_path_actions_undo_cleanly() {
    use crate::path_actions::{
        apply_boolean_combine, apply_convert_lines_to_fills, apply_offset_fill_selection,
        apply_optimize_selection, apply_smooth_selection, apply_straighten_selection,
    };
    use crate::tools::element_world_bbox;
    use celaryr_vector::BooleanOp;

    let mut app = CelaryrApp::new_headless();
    app.tools.settings.object_drawing = true;
    let draw_rect = |app: &mut CelaryrApp, x0: f64, y0: f64, x1: f64, y1: f64| {
        app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
        app.tools.on_pointer_down(
            Point::new(x0, y0),
            false,
            5.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            0.0,
        );
        app.tools
            .on_pointer_drag(Point::new(x1, y1), false, &mut app.project, 0, 0, 0, 0.1);
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .unwrap();
        app.tools.selected_ids[0]
    };

    let r1 = draw_rect(&mut app, 100.0, 100.0, 220.0, 220.0);
    let r2 = draw_rect(&mut app, 160.0, 100.0, 280.0, 220.0);
    let mut sel = vec![r1, r2];

    // Boolean Union merges 2 overlapping rects into 1 covering [100..280].
    assert!(apply_boolean_combine(
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        &mut sel,
        BooleanOp::Union
    ));
    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(els.len(), 1);
    let bb = element_world_bbox(&els[0], &app.project);
    assert!((bb.x0 - 100.0).abs() < 1.0 && (bb.x1 - 280.0).abs() < 1.0);

    // Undo restores both original rectangles; test Punch (Difference), Intersect, Xor.
    app.handle_shortcut(ShortcutAction::Undo);
    assert_eq!(
        app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        2
    );
    for op in [BooleanOp::Difference, BooleanOp::Intersection, BooleanOp::Xor] {
        let mut s = vec![r1, r2];
        assert!(apply_boolean_combine(
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            &mut s,
            op
        ));
        app.handle_shortcut(ShortcutAction::Undo);
    }

    // Smooth, Straighten, Optimize, Convert Lines to Fills, and Offset Fill on r1.
    let single = vec![r1];
    assert!(apply_smooth_selection(
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        &single,
        0.6
    ));
    assert!(apply_straighten_selection(
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        &single
    ));
    let _ = apply_optimize_selection(
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        &single,
        2.0,
    );
    assert!(apply_offset_fill_selection(
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        &single,
        4.0
    ));
    assert!(apply_convert_lines_to_fills(
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        &single
    ));

    // Sculpting Eraser across a Brush stroke keeps the carved shape(s) instead of deleting all.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Brush));
    app.tools.settings.brush_config.min_width = 18.0;
    app.tools.settings.brush_config.max_width = 24.0;
    app.tools.on_pointer_down(
        Point::new(350.0, 400.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    for i in 1..=8 {
        app.tools.on_pointer_drag(
            Point::new(350.0 + i as f64 * 20.0, 400.0),
            false,
            &mut app.project,
            0,
            0,
            0,
            i as f64 * 0.05,
        );
    }
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let brush_id = app.tools.selected_ids[0];

    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Eraser));
    app.tools.settings.eraser_mode = EraserMode::Normal;
    app.tools.settings.eraser_radius = 10.0;
    app.tools.on_pointer_down(
        Point::new(430.0, 360.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        1.0,
    );
    app.tools
        .on_pointer_drag(Point::new(430.0, 440.0), false, &mut app.project, 0, 0, 0, 1.1);
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .unwrap()
    );
    let brush_after = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()
        .iter()
        .find(|e| e.id() == brush_id)
        .expect("brush group remains after sculpting");
    let DisplayElement::VectorObject(bg) = brush_after else {
        panic!("expected VectorObject");
    };
    assert_eq!(bg.shapes.len(), 2, "brush stroke should be split into 2 carved halves");
}

#[test]
fn tablet_pressure_curves_external_stylus_and_eraser_tip_auto_switch() {
    use crate::tablet::{PressureCurve, StylusSample};
    use crate::tools::element_world_bbox;

    // Curve ordering & monotonicity
    assert!(PressureCurve::Soft.apply(0.5) > PressureCurve::Linear.apply(0.5));
    assert!(PressureCurve::Linear.apply(0.5) > PressureCurve::Firm.apply(0.5));

    let mut app = CelaryrApp::new_headless();
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Brush));
    app.tools.settings.brush_config.min_width = 2.0;
    app.tools.settings.brush_config.max_width = 28.0;
    app.tools.settings.brush_config.smoothing = 0.0;

    // Low pressure stroke
    app.tools.tablet.feed_external_stylus(StylusSample {
        pressure: Some(0.1),
        ..Default::default()
    });
    app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools
        .on_pointer_drag(Point::new(220.0, 100.0), false, &mut app.project, 0, 0, 0, 0.1);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let thin_id = app.tools.selected_ids[0];

    // High pressure stroke
    app.tools.tablet.feed_external_stylus(StylusSample {
        pressure: Some(1.0),
        ..Default::default()
    });
    app.tools.on_pointer_down(
        Point::new(100.0, 220.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    app.tools
        .on_pointer_drag(Point::new(220.0, 220.0), false, &mut app.project, 0, 0, 0, 0.3);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let thick_id = app.tools.selected_ids[0];

    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    let thin_h = element_world_bbox(els.iter().find(|e| e.id() == thin_id).unwrap(), &app.project).height();
    let thick_h = element_world_bbox(els.iter().find(|e| e.id() == thick_id).unwrap(), &app.project).height();
    assert!(thick_h > thin_h * 3.0, "expected thick={thick_h} >> thin={thin_h}");

    // Flipping stylus to eraser tip while Brush is active automatically erases.
    app.tools.tablet.feed_external_stylus(StylusSample {
        pressure: Some(1.0),
        is_eraser_tip: true,
        ..Default::default()
    });
    app.tools.settings.eraser_radius = 12.0;
    app.tools.on_pointer_down(
        Point::new(160.0, 180.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.4,
    );
    app.tools
        .on_pointer_drag(Point::new(160.0, 260.0), false, &mut app.project, 0, 0, 0, 0.5);
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .unwrap()
    );
    app.tools.tablet.clear_hardware_stylus();
}

#[test]
fn brush_paint_modes_inside_behind_selection_and_zoom_lock() {
    use crate::tools::{BrushPaintMode, element_world_bbox};

    let mut app = CelaryrApp::new_headless();
    // Base filled rectangle [100..250, 100..250]
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
    app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools
        .on_pointer_drag(Point::new(250.0, 250.0), false, &mut app.project, 0, 0, 0, 0.1);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let base_id = app.tools.selected_ids[0];

    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Brush));
    app.tools.settings.brush_config.min_width = 16.0;
    app.tools.settings.brush_config.max_width = 16.0;
    app.tools.settings.brush_config.smoothing = 0.0;

    // 1. Paint Inside starting inside rect and dragging far right -> clipped to x <= 251.
    app.tools.settings.brush_paint_mode = BrushPaintMode::Inside;
    app.tools.on_pointer_down(
        Point::new(150.0, 150.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    app.tools
        .on_pointer_drag(Point::new(400.0, 150.0), false, &mut app.project, 0, 0, 0, 0.3);
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .unwrap()
    );
    let inside_id = app.tools.selected_ids[0];
    let inside_bb = element_world_bbox(
        app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .iter()
            .find(|e| e.id() == inside_id)
            .unwrap(),
        &app.project,
    );
    assert!(inside_bb.x1 <= 251.0, "Paint Inside leaked right: {inside_bb:?}");
    app.handle_shortcut(ShortcutAction::Undo);

    // 2. Paint Behind inserts at index 0 behind the base rect.
    app.tools.settings.brush_paint_mode = BrushPaintMode::Behind;
    app.tools.on_pointer_down(
        Point::new(50.0, 150.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.4,
    );
    app.tools
        .on_pointer_drag(Point::new(300.0, 150.0), false, &mut app.project, 0, 0, 0, 0.5);
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .unwrap()
    );
    let els_behind = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(els_behind[0].id(), app.tools.selected_ids[0]);
    assert_eq!(els_behind[1].id(), base_id);
    app.handle_shortcut(ShortcutAction::Undo);

    // 3. Paint Selection clips strictly to selected base rect.
    app.tools.select_only(base_id);
    app.tools.settings.brush_paint_mode = BrushPaintMode::Selection;
    app.tools.on_pointer_down(
        Point::new(20.0, 180.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.6,
    );
    app.tools
        .on_pointer_drag(Point::new(350.0, 180.0), false, &mut app.project, 0, 0, 0, 0.7);
    assert!(
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .unwrap()
    );
    let sel_els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    let clipped_bb = element_world_bbox(sel_els.last().unwrap(), &app.project);
    assert!(clipped_bb.x0 >= 99.0 && clipped_bb.x1 <= 251.0);
    app.handle_shortcut(ShortcutAction::Undo);

    // 4. Lock size to zoom scales world width by 1 / zoom.
    app.tools.settings.brush_paint_mode = BrushPaintMode::Normal;
    app.tools.settings.brush_config.lock_size_to_zoom = true;
    app.tools.viewport_zoom = 1.0;
    app.tools.on_pointer_down(
        Point::new(100.0, 400.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.8,
    );
    app.tools
        .on_pointer_drag(Point::new(200.0, 400.0), false, &mut app.project, 0, 0, 0, 0.9);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let z1_id = app.tools.selected_ids[0];

    app.tools.viewport_zoom = 2.0;
    app.tools.on_pointer_down(
        Point::new(100.0, 500.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        1.0,
    );
    app.tools
        .on_pointer_drag(Point::new(200.0, 500.0), false, &mut app.project, 0, 0, 0, 1.1);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let z2_id = app.tools.selected_ids[0];

    let zels = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    let h1 = element_world_bbox(zels.iter().find(|e| e.id() == z1_id).unwrap(), &app.project).height();
    let h2 = element_world_bbox(zels.iter().find(|e| e.id() == z2_id).unwrap(), &app.project).height();
    assert!((h1 / h2 - 2.0).abs() < 0.25, "expected h1={h1} ~= 2*h2={h2}");
}

#[test]
fn phase4_shortcuts_pen_lasso_eyedropper_and_ink_bottle() {
    use crate::tools::LassoMode;

    let none = Modifiers::NONE;
    assert_eq!(
        resolve_key_shortcut(Key::P, none, false),
        Some(ShortcutAction::SelectTool(ToolKind::Pen))
    );
    assert_eq!(
        resolve_key_shortcut(Key::L, none, false),
        Some(ShortcutAction::SelectTool(ToolKind::Lasso))
    );
    assert_eq!(
        resolve_key_shortcut(Key::I, none, false),
        Some(ShortcutAction::SelectTool(ToolKind::Eyedropper))
    );
    assert_eq!(
        resolve_key_shortcut(Key::S, none, false),
        Some(ShortcutAction::SelectTool(ToolKind::InkBottle))
    );
    // Ctrl+S MUST remain SaveProject!
    assert_eq!(
        resolve_key_shortcut(Key::S, Modifiers::CTRL, false),
        Some(ShortcutAction::SaveProject)
    );

    let mut app = CelaryrApp::new_headless();
    // 1. Pen draws a closed curved triangle with Bezier handles.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Pen));
    app.tools.settings.fill_color = ColorRef::Literal(ColorRgba8::new(0x11, 0x88, 0xCC, 255));
    app.tools.settings.stroke_color = ColorRef::Literal(ColorRgba8::new(0x22, 0x22, 0x22, 255));
    app.tools.settings.stroke_width = 5.0;

    for (x, y, dx, dy, t) in [
        (100.0, 100.0, 20.0, -25.0, 0.0),
        (240.0, 100.0, 20.0, 25.0, 0.2),
        (170.0, 230.0, -20.0, 0.0, 0.4),
    ] {
        app.tools.on_pointer_down(
            Point::new(x, y),
            false,
            8.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            t,
        );
        app.tools
            .on_pointer_drag(Point::new(x + dx, y + dy), false, &mut app.project, 0, 0, 0, t + 0.05);
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .unwrap();
    }
    // Click near start node to close.
    assert!(app.tools.on_pointer_down(
        Point::new(102.0, 101.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.6,
    ));
    let pen_id = app.tools.selected_ids[0];
    assert_eq!(app.tools.active_pen_node_count(), 0);

    // 2. Eyedropper samples the pen shape's fill and stroke width.
    app.tools.settings.fill_color = ColorRef::Literal(ColorRgba8::new(0xFF, 0x00, 0x00, 255));
    app.tools.settings.stroke_width = 1.0;
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Eyedropper));
    app.tools.on_pointer_down(
        Point::new(170.0, 140.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.8,
    );
    assert_eq!(
        app.tools.settings.fill_color,
        ColorRef::Literal(ColorRgba8::new(0x11, 0x88, 0xCC, 255))
    );
    assert!((app.tools.settings.stroke_width - 5.0).abs() < 1e-6);

    // 3. Ink Bottle updates stroke color/width without altering fill.
    let new_stroke = ColorRef::Literal(ColorRgba8::new(0xEE, 0x55, 0x22, 255));
    app.tools.settings.stroke_color = new_stroke;
    app.tools.settings.stroke_width = 9.0;
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::InkBottle));
    assert!(app.tools.on_pointer_down(
        Point::new(170.0, 140.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.9,
    ));
    let DisplayElement::VectorObject(g) = &app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
    else {
        panic!("expected VectorObject");
    };
    assert_eq!(g.shapes[0].stroke.as_ref().unwrap().color, new_stroke);
    assert!((g.shapes[0].stroke.as_ref().unwrap().width - 9.0).abs() < 1e-6);
    assert!(g.shapes[0].fill.is_some());

    // 4. Lasso selects the shape inside its freehand loop.
    app.tools.clear_selection();
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Lasso));
    app.tools.settings.lasso_mode = LassoMode::Freehand;
    app.tools.on_pointer_down(
        Point::new(50.0, 50.0),
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        1.0,
    );
    for (x, y) in [(320.0, 50.0), (320.0, 300.0), (50.0, 300.0)] {
        app.tools
            .on_pointer_drag(Point::new(x, y), false, &mut app.project, 0, 0, 0, 1.05);
    }
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    assert_eq!(app.tools.selected_ids, vec![pen_id]);
}

#[test]
fn subselection_multi_node_marquee_and_delete_nodes() {
    let mut app = CelaryrApp::new_headless();
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
    app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools
        .on_pointer_drag(Point::new(220.0, 220.0), false, &mut app.project, 0, 0, 0, 0.1);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();

    // Subselection node marquee captures only top edge anchors (2 nodes).
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Subselection));
    app.tools.on_pointer_down(
        Point::new(80.0, 80.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    app.tools
        .on_pointer_drag(Point::new(240.0, 130.0), false, &mut app.project, 0, 0, 0, 0.3);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    assert_eq!(app.tools.selected_nodes.len(), 2);

    // Deleting 1 selected node turns the 4-corner rect into a triangle.
    app.tools.selected_nodes.truncate(1);
    app.handle_shortcut(ShortcutAction::DeleteSelection);
    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    let DisplayElement::VectorObject(g) = &els[0] else {
        panic!("expected VectorObject");
    };
    assert_eq!(g.shapes[0].path.to_kurbo().segments().count(), 3);
}

#[test]
fn phase5_gradient_transform_width_tool_and_symbol_color_effects() {
    use crate::tools::FillKind;
    use celaryr_model::{
        ColorEffect, DisplayElement, ElementId, FillStyle, Project, Symbol, SymbolInstance,
        SymbolKind, SymbolPlayback, Timeline, Transform2D, UpdateElementAppearanceCommand,
    };

    // 1. Shortcuts F & U select GradientTransform & WidthTool.
    assert_eq!(
        resolve_key_shortcut(Key::F, Modifiers::NONE, false),
        Some(ShortcutAction::SelectTool(ToolKind::GradientTransform))
    );
    assert_eq!(
        resolve_key_shortcut(Key::U, Modifiers::NONE, false),
        Some(ShortcutAction::SelectTool(ToolKind::WidthTool))
    );

    let mut app = CelaryrApp::new_headless();
    app.tools.settings.fill_kind = FillKind::LinearGradient;
    app.tools.settings.lock_fill = false;

    // 2. Draw a rectangle with a LinearGradient fill & stroke.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
    app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools
        .on_pointer_drag(Point::new(300.0, 200.0), false, &mut app.project, 0, 0, 0, 0.1);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();

    let rect_id = app.tools.selected_ids[0];
    let get_shape = |p: &Project| match &p.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
    {
        DisplayElement::VectorObject(g) => g.shapes[0].clone(),
        _ => panic!("expected VectorObject"),
    };
    let s0 = get_shape(&app.project);
    let orig_end = match &s0.fill {
        Some(FillStyle::LinearGradient { end, .. }) => end,
        other => panic!("expected LinearGradient, got {other:?}"),
    };
    assert!((orig_end[0] - 300.0).abs() < 1e-6);

    // 3. GradientTransform (F): drag End handle to (360, 180) and verify commit + undo.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::GradientTransform));
    let overlay = app.tools.build_overlay(&app.project, 0, 0, 0);
    assert!(overlay.gradient_gizmo.is_some());
    app.tools.on_pointer_down(
        Point::new(orig_end[0], orig_end[1]),
        false,
        10.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    app.tools
        .on_pointer_drag(Point::new(360.0, 180.0), false, &mut app.project, 0, 0, 0, 0.3);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    match &get_shape(&app.project).fill {
        Some(FillStyle::LinearGradient { end, .. }) => {
            assert!((end[0] - 360.0).abs() < 1e-6);
            assert!((end[1] - 180.0).abs() < 1e-6);
        }
        other => panic!("expected LinearGradient after drag, got {other:?}"),
    }
    app.history.undo(&mut app.project).unwrap();
    match &get_shape(&app.project).fill {
        Some(FillStyle::LinearGradient { end, .. }) => {
            assert!((end[0] - orig_end[0]).abs() < 1e-6);
        }
        other => panic!("expected LinearGradient after undo, got {other:?}"),
    }

    // 4. WidthTool (U): drag top edge midpoint symmetrically and verify width_profile + undo.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::WidthTool));
    app.tools.select_only(rect_id);
    app.tools.alt_held = false;
    app.tools.on_pointer_down(
        Point::new(200.0, 100.0),
        false,
        12.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.4,
    );
    app.tools
        .on_pointer_drag(Point::new(200.0, 88.0), false, &mut app.project, 0, 0, 0, 0.5);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let widened = get_shape(&app.project).stroke.unwrap();
    assert!(!widened.width_profile.is_empty());
    assert!(widened.width_profile[0].left_ratio > 1.5);
    assert!(
        (widened.width_profile[0].left_ratio - widened.width_profile[0].right_ratio).abs() < 1e-6
    );
    app.history.undo(&mut app.project).unwrap();
    assert!(get_shape(&app.project).stroke.unwrap().width_profile.is_empty());

    // 5. SymbolInstance ColorEffect (Tint + Alpha) + BlendMode via UpdateElementAppearanceCommand.
    let sym_id = celaryr_model::SymbolId::new();
    app.project.library.symbols.insert(
        sym_id,
        Symbol {
            id: sym_id,
            name: "FxSym".to_string(),
            kind: SymbolKind::Graphic,
            timeline: Timeline::default(),
            pivot: [0.0, 0.0],
            folder_id: None,
            source_link: None,
        },
    );
    let inst_id = ElementId::new();
    let scene_id = app.project.scenes[0].id;
    let layer_id = app.project.scenes[0].timeline.layers[0].id;
    app.history
        .execute(
            Box::new(celaryr_model::AddElementCommand::new(
                scene_id,
                layer_id,
                0,
                DisplayElement::SymbolInstance(SymbolInstance {
                    id: inst_id,
                    symbol_id: sym_id,
                    transform: Transform2D::IDENTITY,
                    color_effect: ColorEffect::default(),
                    playback: SymbolPlayback::Loop,
                    first_frame: 0,
                    blend_mode: celaryr_model::BlendMode::Normal,
                }),
            )),
            &mut app.project,
        )
        .unwrap();
    let fx = ColorEffect {
        alpha: 0.6,
        brightness: 0.15,
        tint_color: Some(ColorRef::Literal(ColorRgba8::new(255, 60, 60, 255))),
        tint_amount: 0.5,
    };
    app.history
        .execute(
            Box::new(UpdateElementAppearanceCommand::new(
                scene_id,
                layer_id,
                0,
                inst_id,
                fx,
                celaryr_model::BlendMode::Screen,
            )),
            &mut app.project,
        )
        .unwrap();
    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    let DisplayElement::SymbolInstance(inst) = els.iter().find(|e| e.id() == inst_id).unwrap()
    else {
        panic!("expected SymbolInstance");
    };
    assert_eq!(inst.color_effect, fx);
    assert_eq!(inst.blend_mode, celaryr_model::BlendMode::Screen);
}

#[test]
fn phase6_polystar_text_break_apart_free_transform_skew_multi_symbol_edit_and_svg_import() {
    use crate::tools::FreeTransformMode;
    use celaryr_model::{
        DisplayElement, ElementId, TextElement, UpdateTextElementCommand,
    };

    // 1. Shortcuts G & T select Polystar & Text.
    assert_eq!(
        resolve_key_shortcut(Key::G, Modifiers::NONE, false),
        Some(ShortcutAction::SelectTool(ToolKind::Polystar))
    );
    assert_eq!(
        resolve_key_shortcut(Key::T, Modifiers::NONE, false),
        Some(ShortcutAction::SelectTool(ToolKind::Text))
    );

    let mut app = CelaryrApp::new_headless();

    // 2. Draw a Polystar and an Oval donut arc.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Polystar));
    app.tools.on_pointer_down(
        Point::new(150.0, 150.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools
        .on_pointer_drag(Point::new(210.0, 150.0), false, &mut app.project, 0, 0, 0, 0.1);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let star_id = app.tools.selected_ids[0];

    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Oval));
    app.tools.settings.oval_start_angle_deg = 0.0;
    app.tools.settings.oval_end_angle_deg = 270.0;
    app.tools.settings.oval_inner_radius = 0.4;
    app.tools.on_pointer_down(
        Point::new(300.0, 100.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.2,
    );
    app.tools
        .on_pointer_drag(Point::new(400.0, 200.0), false, &mut app.project, 0, 0, 0, 0.3);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let oval_id = app.tools.selected_ids[0];

    // 3. Create Text element, edit via UpdateTextElementCommand, Break Apart (Ctrl+B), then Undo.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Text));
    app.tools.on_pointer_down(
        Point::new(500.0, 200.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.4,
    );
    let text_id = app.tools.selected_ids[0];
    let scene_id = app.project.scenes[0].id;
    let layer_id = app.project.scenes[0].timeline.layers[0].id;
    let orig_text = match app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()
        .iter()
        .find(|e| e.id() == text_id)
        .unwrap()
    {
        DisplayElement::Text(t) => t.clone(),
        other => panic!("expected Text, got {other:?}"),
    };
    let mut edited_text = orig_text;
    edited_text.text = "AB".to_string();
    app.history
        .execute(
            Box::new(UpdateTextElementCommand::new(
                scene_id,
                layer_id,
                0,
                text_id,
                edited_text,
            )),
            &mut app.project,
        )
        .unwrap();
    app.handle_shortcut(ShortcutAction::BreakApartSymbol);
    let outlined_id = app.tools.selected_ids[0];
    match app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()
        .iter()
        .find(|e| e.id() == outlined_id)
        .unwrap()
    {
        DisplayElement::VectorObject(g) => assert_eq!(g.shapes.len(), 2),
        other => panic!("expected outlined VectorObject, got {other:?}"),
    }
    app.history.undo(&mut app.project).unwrap();
    assert!(
        app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .iter()
            .any(|e| matches!(e, DisplayElement::Text(t) if t.text == "AB"))
    );
    let _: fn() -> ElementId = ElementId::new;
    let _ = std::mem::size_of::<TextElement>();

    // 4. FreeTransform (Q): edge skew, multi-select transform, and Envelope warp.
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::FreeTransform));
    app.tools.select_only(star_id);
    // Drag along the top edge (not midpoint) to skew_x.
    let star_ov = app.tools.build_overlay(&app.project, 0, 0, 0).free_transform.unwrap();
    let skew_grab = star_ov.corners_world[0].lerp(star_ov.edge_mids_world[0], 0.45);
    app.tools.on_pointer_down(
        skew_grab,
        false,
        6.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.5,
    );
    app.tools.on_pointer_drag(
        skew_grab + kurbo::Vec2::new(30.0, 0.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.6,
    );
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let skewed_t = *app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()
        .iter()
        .find(|e| e.id() == star_id)
        .unwrap()
        .transform()
        .unwrap();
    assert!(skewed_t.skew_x.abs() > 0.1, "expected skew_x change, got {}", skewed_t.skew_x);

    // Multi-selection drag moves both star & oval together.
    app.tools.selected_ids = vec![star_id, oval_id];
    let multi_ov = app.tools.build_overlay(&app.project, 0, 0, 0).free_transform.unwrap();
    let multi_center = multi_ov.pivot_world;
    app.tools.on_pointer_down(
        multi_center,
        false,
        6.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.7,
    );
    app.tools.on_pointer_drag(
        multi_center + kurbo::Vec2::new(40.0, 20.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        0.8,
    );
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    let star_after = *app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()
        .iter()
        .find(|e| e.id() == star_id)
        .unwrap()
        .transform()
        .unwrap();
    assert!((star_after.x - (skewed_t.x + 40.0)).abs() < 1.0);
    app.history.undo(&mut app.project).unwrap();

    // Envelope warp distorts corner of oval shape.
    app.tools.select_only(oval_id);
    app.tools.settings.free_transform_mode = FreeTransformMode::Envelope;
    let env_ov = app.tools.build_overlay(&app.project, 0, 0, 0).free_transform.unwrap();
    assert!(env_ov.envelope_mode);
    app.tools.on_pointer_down(
        env_ov.corners_world[0],
        false,
        8.0,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.9,
    );
    app.tools.on_pointer_drag(
        env_ov.corners_world[0] + kurbo::Vec2::new(-25.0, -15.0),
        false,
        &mut app.project,
        0,
        0,
        0,
        1.0,
    );
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();
    app.history.undo(&mut app.project).unwrap();

    // 5. In-place Symbol editing with scratch scene cleanup + isolated Undo history.
    let conv_cmd = celaryr_model::ConvertSelectionToSymbolCommand::new(
        scene_id,
        layer_id,
        0,
        vec![star_id],
        "StarSym",
        celaryr_model::elements::SymbolKind::Graphic,
        [150.0, 150.0],
    );
    app.history
        .execute(Box::new(conv_cmd), &mut app.project)
        .expect("convert star to symbol");
    let sym_inst = match app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()
        .iter()
        .find_map(|e| match e {
            DisplayElement::SymbolInstance(s) => Some(s.clone()),
            _ => None,
        })
    {
        Some(s) => s,
        None => panic!("expected SymbolInstance after F8"),
    };
    let orig_sym_len = app.project.library.symbols[&sym_inst.symbol_id].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()
        .len();
    app.enter_symbol_edit(sym_inst.symbol_id, sym_inst.transform);
    assert!(app.is_editing_symbol());
    assert_eq!(app.project.scenes.len(), 2);
    // Draw a rectangle inside the symbol edit scratch scene.
    app.tools.settings.object_drawing = true;
    app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
    app.tools.on_pointer_down(
        Point::new(0.0, 0.0),
        false,
        5.0,
        &mut app.project,
        &mut app.history,
        app.scene_idx,
        0,
        0,
        1.1,
    );
    app.tools.on_pointer_drag(
        Point::new(40.0, 40.0),
        false,
        &mut app.project,
        app.scene_idx,
        0,
        0,
        1.2,
    );
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, app.scene_idx, 0, 0)
        .unwrap();
    app.sync_active_symbol_edit();
    let clean = app.clean_project_for_serialization();
    assert_eq!(clean.scenes.len(), 1);
    assert_eq!(
        clean.library.symbols[&sym_inst.symbol_id].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        orig_sym_len + 1
    );
    app.exit_symbol_edit_to_depth(0);
    assert!(!app.is_editing_symbol());
    assert_eq!(app.project.scenes.len(), 1);
    // Undo on parent history reverts symbol timeline cleanly without dangling scratch_scene_id!
    app.history.undo(&mut app.project).unwrap();
    assert_eq!(
        app.project.library.symbols[&sym_inst.symbol_id].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .len(),
        orig_sym_len
    );

    // 6. SVG import adds a VectorGroup and undoes cleanly.
    let imported = app
        .import_svg_str(
            r##"<svg width="100" height="80"><rect x="0" y="0" width="50" height="40" fill="#ff0000"/></svg>"##,
            "test.svg",
        )
        .expect("import_svg_str");
    assert_eq!(imported, 1);
    let svg_id = app.tools.selected_ids[0];
    app.history.undo(&mut app.project).unwrap();
    assert!(
        !app.project.scenes[0].timeline.layers[0]
            .keyframe_at(0)
            .unwrap()
            .1
            .content
            .as_vector()
            .unwrap()
            .iter()
            .any(|e| e.id() == svg_id)
    );
}

#[test]
fn phase7_merge_drawing_default_object_toggle_j_and_close_unsaved_confirmation() {
    use crate::app::PendingProjectTransition;
    use celaryr_model::DisplayElement;

    let mut app = CelaryrApp::new_headless();
    // 1. Merge Drawing is the default; J toggles Object Drawing.
    assert!(!app.tools.settings.object_drawing);
    assert_eq!(
        resolve_key_shortcut(Key::J, Modifiers::NONE, false),
        Some(ShortcutAction::ToggleObjectDrawing)
    );
    app.handle_shortcut(ShortcutAction::ToggleObjectDrawing);
    assert!(app.tools.settings.object_drawing);
    app.handle_shortcut(ShortcutAction::ToggleObjectDrawing);
    assert!(!app.tools.settings.object_drawing);

    // 2. Two overlapping same-color rectangles fuse in Merge Drawing mode.
    let draw_rect = |app: &mut CelaryrApp, x0: f64, y0: f64, x1: f64, y1: f64| {
        app.handle_shortcut(ShortcutAction::SelectTool(ToolKind::Rectangle));
        app.tools.on_pointer_down(
            Point::new(x0, y0),
            false,
            5.0,
            &mut app.project,
            &mut app.history,
            0,
            0,
            0,
            0.0,
        );
        app.tools
            .on_pointer_drag(Point::new(x1, y1), false, &mut app.project, 0, 0, 0, 0.1);
        app.tools
            .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
            .unwrap();
    };
    app.tools.settings.use_stroke = false;
    app.tools.settings.use_fill = true;
    app.tools.settings.fill_color = ColorRef::Literal(ColorRgba8::new(220, 80, 50, 255));
    draw_rect(&mut app, 100.0, 100.0, 200.0, 200.0);
    draw_rect(&mut app, 160.0, 100.0, 260.0, 200.0);
    let els = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(els.len(), 1, "same-color merge rects must fuse into 1 element");

    // 3. Different-color Object Drawing stays isolated until Break Apart (Ctrl+B).
    app.handle_shortcut(ShortcutAction::ToggleObjectDrawing);
    app.tools.settings.fill_color = ColorRef::Literal(ColorRgba8::new(50, 120, 220, 255));
    draw_rect(&mut app, 140.0, 120.0, 220.0, 180.0);
    let obj_id = app.tools.selected_ids[0];
    let els2 = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert_eq!(els2.len(), 2);
    assert!(matches!(&els2[1], DisplayElement::VectorObject(g) if g.is_drawing_object));
    app.tools.select_only(obj_id);
    app.handle_shortcut(ShortcutAction::BreakApartSymbol);
    let els3 = app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap();
    assert!(els3.iter().all(|e| match e {
        DisplayElement::VectorObject(g) => !g.is_drawing_object,
        _ => true,
    }));

    // 4. Unsaved changes confirmation guards quitting / closing the window.
    assert!(app.has_unsaved_changes());
    let ctx = egui::Context::default();
    app.request_quit(&ctx);
    assert_eq!(app.pending_transition, Some(PendingProjectTransition::QuitApp));
    assert!(!app.allow_close);
    // Once saved/clean, request_quit allows immediate close.
    app.pending_transition = None;
    app.history.mark_saved();
    assert!(!app.has_unsaved_changes());
    app.request_quit(&ctx);
    assert!(app.allow_close);
    assert!(app.pending_transition.is_none());
}

#[test]
fn preferences_legacy_json_loads_with_defaults_and_full_roundtrip() {
    use crate::i18n::{Language, load_preferences_from, save_preferences_to};
    use crate::tablet::PressureCurve;

    let dir = temp_test_dir("legacy_prefs");
    let path = dir.join("preferences.json");
    std::fs::write(&path, r#"{"language":"Spanish"}"#).expect("write legacy prefs");

    let loaded = load_preferences_from(&path);
    assert_eq!(loaded.language, Language::Spanish);
    assert_eq!(loaded.theme_mode, ThemeMode::GrafitoSuave);
    assert!((loaded.ui_scale - 1.0).abs() < 1e-6);
    assert!((loaded.inspector_width - 288.0).abs() < 1e-6);
    assert_eq!(loaded.undo_limit, 200);
    assert_eq!(loaded.tablet_curve, PressureCurve::Linear);
    assert!(loaded.inspector_sections.style);
    assert!(loaded.inspector_sections.transform);
    assert!(!loaded.inspector_sections.align_order);

    let mut modified = loaded.clone();
    modified.ui_scale = 1.15;
    modified.inspector_width = 320.0;
    modified.default_object_drawing = true;
    modified.tablet_curve = PressureCurve::Firm;
    modified.invert_zoom_wheel = true;
    modified.snap_tolerance_px = 12.0;
    modified.onion_prev_frames = 4;
    modified.onion_outlines_only = true;
    modified.default_export_format = "webm".to_string();
    modified.inspector_sections.align_order = true;

    save_preferences_to(&path, &modified).expect("save full prefs");
    let roundtrip = load_preferences_from(&path);
    assert_eq!(roundtrip, modified);

    // Legacy light-mode preference falls back cleanly to dark mode.
    std::fs::write(&path, r#"{"theme_mode":"ModoClaroNeutro"}"#).expect("write light prefs");
    assert_eq!(load_preferences_from(&path).theme_mode, ThemeMode::GrafitoSuave);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preferences_persist_theme_ui_scale_and_drawing_defaults() {
    use crate::i18n::{AppPreferences, Language};
    use crate::tablet::PressureCurve;

    let mut app = CelaryrApp::new_headless();
    let mut prefs = AppPreferences::default();
    prefs.language = Language::Spanish;
    prefs.ui_scale = 1.2;
    prefs.undo_limit = 75;
    prefs.default_object_drawing = true;
    prefs.tablet_curve = PressureCurve::Soft;
    prefs.default_pencil_smoothing = 0.72;
    prefs.default_grid_size = 64.0;
    prefs.snap_tolerance_px = 14.0;
    prefs.invert_zoom_wheel = true;
    prefs.onion_prev_frames = 5;
    prefs.onion_outlines_only = true;
    prefs.default_export_format = "png-seq".to_string();

    app.apply_preferences(prefs.clone());
    assert_eq!(app.language, Language::Spanish);
    assert_eq!(app.theme_mode, ThemeMode::GrafitoSuave);
    assert!((app.prefs.ui_scale - 1.2).abs() < 1e-6);
    assert_eq!(app.history.max_undo(), Some(75));
    assert!(app.tools.settings.object_drawing);
    assert_eq!(app.tools.settings.tablet_settings.pressure_curve, PressureCurve::Soft);
    assert!((app.tools.settings.pencil_config.smoothing - 0.72).abs() < 1e-6);
    assert!((app.tools.snap.grid_size - 64.0).abs() < 1e-6);
    assert!((app.stage.snap_tolerance_px - 14.0).abs() < 1e-6);
    assert!(app.stage.invert_zoom_wheel);
    assert_eq!(app.onion_skin.prev_frames, 5);
    assert!(app.onion_skin.outlines_only);
    assert_eq!(
        app.export_dialog.mode,
        crate::export_dialog::ExportModeChoice::PngSequenceWav
    );

    // CommandHistory limit trimming keeps dirty state intact.
    use celaryr_model::AddLayerCommand;
    use celaryr_model::timeline::Layer;
    app.history.set_max_undo(Some(2));
    app.history.mark_saved();
    let scene_id = app.project.scenes[0].id;
    for i in 0..4u8 {
        let layer = Layer::new_default(format!("Layer {i}"));
        let cmd = AddLayerCommand::new(scene_id, layer, None);
        app.history.execute(Box::new(cmd), &mut app.project).unwrap();
    }
    assert_eq!(app.history.undo_len(), 2);
    assert!(app.history.is_dirty());
}

#[test]
fn shortcuts_catalog_search_filters_by_action_and_key() {
    use crate::i18n::Language;
    use crate::shortcuts::filter_shortcuts;

    let by_key = filter_shortcuts("Ctrl+B", Language::Spanish);
    assert!(by_key.iter().any(|e| e.keys == "Ctrl+B"));

    let by_es = filter_shortcuts("degradado", Language::Spanish);
    assert!(by_es.iter().any(|e| e.keys == "F"));

    let by_j = filter_shortcuts("J", Language::English);
    assert!(by_j.iter().any(|e| e.keys == "J"));
    assert!(by_j.iter().any(|e| e.keys == "Ctrl+J"));

    let empty = filter_shortcuts("no_such_shortcut_xyz", Language::English);
    assert!(empty.is_empty());
}

#[test]
fn blend_mode_label_returns_localized_strings_for_all_variants() {
    use crate::i18n::Language;
    use crate::inspector::blend_mode_label;
    use celaryr_model::project::BlendMode;

    for mode in [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Add,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
    ] {
        let en = blend_mode_label(mode, Language::English);
        let es = blend_mode_label(mode, Language::Spanish);
        assert!(!en.is_empty());
        assert!(!es.is_empty());
        if mode != BlendMode::Normal {
            assert_ne!(en, es, "expected localized Spanish label for {mode:?}");
        }
    }
    assert_eq!(blend_mode_label(BlendMode::Multiply, Language::Spanish), "Multiplicar");
    assert_eq!(blend_mode_label(BlendMode::Screen, Language::Spanish), "Trama");
    assert_eq!(blend_mode_label(BlendMode::Overlay, Language::Spanish), "Superponer");
}

#[test]
fn inspector_transform_wh_aspect_lock_and_skew_update_with_undo() {
    use crate::inspector::apply_transform_wh_update;
    use celaryr_model::elements::Transform2D;
    use celaryr_model::{UpdateElementTransformCommand};

    let mut tr = Transform2D::IDENTITY;
    let local_bb = kurbo::Rect::new(-50.0, -25.0, 50.0, 25.0); // 100×50

    // Locked aspect: doubling W doubles H too.
    apply_transform_wh_update(&mut tr, local_bb, Some(200.0), None, true);
    assert!((tr.scale_x - 2.0).abs() < 1e-6);
    assert!((tr.scale_y - 2.0).abs() < 1e-6);

    // Unlocked aspect: changing H leaves scale_x untouched.
    apply_transform_wh_update(&mut tr, local_bb, None, Some(150.0), false);
    assert!((tr.scale_x - 2.0).abs() < 1e-6);
    assert!((tr.scale_y - 3.0).abs() < 1e-6);

    // Skew & Undo via UpdateElementTransformCommand on a real shape.
    let mut app = CelaryrApp::new_headless();
    app.tools.active_tool = ToolKind::Rectangle;
    let tol = 4.0;
    app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        tol,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools.on_pointer_drag(Point::new(200.0, 150.0), false, &mut app.project, 0, 0, 0, 0.05);
    app.tools.on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0).unwrap();

    let id = app.tools.selected_ids[0];
    let scene_id = app.project.scenes[0].id;
    let layer_id = app.project.scenes[0].timeline.layers[0].id;
    let orig_tr = *app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
        .transform()
        .unwrap();

    let mut next_tr = orig_tr;
    next_tr.scale_x = 1.5;
    next_tr.skew_x = 15.0_f64.to_radians().tan();
    app.history
        .execute(
            Box::new(UpdateElementTransformCommand::new(scene_id, layer_id, 0, id, next_tr)),
            &mut app.project,
        )
        .unwrap();

    let after_tr = *app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
        .transform()
        .unwrap();
    assert!((after_tr.skew_x.atan().to_degrees() - 15.0).abs() < 1e-4);

    app.history.undo(&mut app.project).unwrap();
    let undone_tr = *app.project.scenes[0].timeline.layers[0]
        .keyframe_at(0)
        .unwrap()
        .1
        .content
        .as_vector()
        .unwrap()[0]
        .transform()
        .unwrap();
    assert!(undone_tr.skew_x.abs() < 1e-6);
}

#[test]
fn merge_selection_double_click_selects_connected_edges() {
    use celaryr_model::elements::{
        FillRule, FillStyle, SerializableBezPath, StrokeStyle, Transform2D, VectorGroup,
        VectorShape,
    };
    use celaryr_model::{AddElementCommand, ElementId};
    use kurbo::BezPath;

    let mut app = CelaryrApp::new_headless();
    let scene_id = app.project.scenes[0].id;
    let layer_id = app.project.scenes[0].timeline.layers[0].id;

    let add_stroke = |app: &mut CelaryrApp, p0: Point, p1: Point| -> ElementId {
        let mut bp = BezPath::new();
        bp.move_to(p0);
        bp.line_to(p1);
        let id = ElementId::new();
        let g = VectorGroup {
            id,
            shapes: vec![VectorShape {
                id: ElementId::new(),
                path: SerializableBezPath::from(&bp),
                fill: None,
                stroke: Some(StrokeStyle::new(
                    ColorRef::Literal(ColorRgba8::BLACK),
                    3.0,
                )),
                fill_rule: FillRule::NonZero,
            }],
            transform: Transform2D::IDENTITY,
            is_drawing_object: false,
        };
        app.history
            .execute(
                Box::new(AddElementCommand::new(
                    scene_id,
                    layer_id,
                    0,
                    DisplayElement::VectorObject(g),
                )),
                &mut app.project,
            )
            .unwrap();
        id
    };

    // Connected chain of 3 strokes + 1 disconnected stroke far away.
    let s1 = add_stroke(&mut app, Point::new(100.0, 100.0), Point::new(200.0, 100.0));
    let s2 = add_stroke(&mut app, Point::new(200.0, 100.0), Point::new(200.0, 200.0));
    let s3 = add_stroke(&mut app, Point::new(200.0, 200.0), Point::new(100.0, 200.0));
    let s_far = add_stroke(&mut app, Point::new(500.0, 500.0), Point::new(600.0, 500.0));

    let hit = app
        .tools
        .select_merge_connected_at(Point::new(150.0, 100.0), 8.0, &app.project, 0, 0, 0);
    assert!(hit);
    assert!(app.tools.selected_ids.contains(&s1));
    assert!(app.tools.selected_ids.contains(&s2));
    assert!(app.tools.selected_ids.contains(&s3));
    assert!(!app.tools.selected_ids.contains(&s_far));
    assert_eq!(app.tools.selected_ids.len(), 3);

    // Add a filled Merge rect touching the 3 strokes; double-clicking fill selects fill + touching strokes.
    let mut rect_bp = BezPath::new();
    rect_bp.move_to(Point::new(100.0, 100.0));
    rect_bp.line_to(Point::new(200.0, 100.0));
    rect_bp.line_to(Point::new(200.0, 200.0));
    rect_bp.line_to(Point::new(100.0, 200.0));
    rect_bp.close_path();
    let fill_id = ElementId::new();
    let fill_g = VectorGroup {
        id: fill_id,
        shapes: vec![VectorShape {
            id: ElementId::new(),
            path: SerializableBezPath::from(&rect_bp),
            fill: Some(FillStyle::Solid(ColorRef::Literal(ColorRgba8::new(
                220, 120, 60, 255,
            )))),
            stroke: None,
            fill_rule: FillRule::NonZero,
        }],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    };
    app.history
        .execute(
            Box::new(AddElementCommand::new(
                scene_id,
                layer_id,
                0,
                DisplayElement::VectorObject(fill_g),
            )),
            &mut app.project,
        )
        .unwrap();

    let hit_fill = app
        .tools
        .select_merge_connected_at(Point::new(150.0, 150.0), 8.0, &app.project, 0, 0, 0);
    assert!(hit_fill);
    assert!(app.tools.selected_ids.contains(&fill_id));
    assert!(app.tools.selected_ids.contains(&s1));
    assert!(app.tools.selected_ids.contains(&s2));
    assert!(app.tools.selected_ids.contains(&s3));
    assert!(!app.tools.selected_ids.contains(&s_far));
}

#[test]
fn stage_cursor_hint_reflects_active_tool_and_handles() {
    use crate::tools::StageCursorHint;

    let mut app = CelaryrApp::new_headless();
    let tol = 8.0;

    // Text tool -> TextBeam cursor.
    app.tools.active_tool = ToolKind::Text;
    assert_eq!(
        app.tools
            .hover_cursor_hint(Point::new(50.0, 50.0), tol, &app.project, 0, 0, 0),
        StageCursorHint::TextBeam
    );

    // Draw a rectangle (100,100)-(200,150) and keep it selected.
    app.tools.active_tool = ToolKind::Rectangle;
    app.tools.on_pointer_down(
        Point::new(100.0, 100.0),
        false,
        tol,
        &mut app.project,
        &mut app.history,
        0,
        0,
        0,
        0.0,
    );
    app.tools
        .on_pointer_drag(Point::new(200.0, 150.0), false, &mut app.project, 0, 0, 0, 0.05);
    app.tools
        .on_pointer_up(false, &mut app.project, &mut app.history, 0, 0, 0)
        .unwrap();

    // Selection over selected shape interior -> Move cursor.
    app.tools.active_tool = ToolKind::Selection;
    assert_eq!(
        app.tools
            .hover_cursor_hint(Point::new(150.0, 125.0), tol, &app.project, 0, 0, 0),
        StageCursorHint::Move
    );

    // FreeTransform over rotate / corner handles.
    app.tools.active_tool = ToolKind::FreeTransform;
    let ov = app.tools.build_overlay(&app.project, 0, 0, 0);
    let ft = ov.free_transform.expect("free transform overlay");
    assert_eq!(
        app.tools
            .hover_cursor_hint(ft.rotate_handle_world, tol, &app.project, 0, 0, 0),
        StageCursorHint::Rotate
    );
    assert_eq!(
        app.tools
            .hover_cursor_hint(ft.corners_world[0], tol, &app.project, 0, 0, 0),
        StageCursorHint::ResizeNwSe
    );
    assert_eq!(
        app.tools
            .hover_cursor_hint(ft.corners_world[1], tol, &app.project, 0, 0, 0),
        StageCursorHint::ResizeNeSw
    );
}

#[test]
fn settings_dialog_renders_all_tabs_within_expected_bounds() {
    use crate::app::SettingsTab;
    use crate::i18n::Language;

    let mut app = CelaryrApp::new_headless();
    app.language = Language::Spanish;
    app.settings_open = true;

    let tabs = [
        SettingsTab::General,
        SettingsTab::Drawing,
        SettingsTab::Stage,
        SettingsTab::Animation,
        SettingsTab::Performance,
        SettingsTab::Shortcuts,
    ];

    for tab in tabs {
        app.settings_tab = tab;
        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0))),
            ..Default::default()
        };
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw_input.clone(), |ui| {
                app.show_ui(ui);
            });
            out.textures_delta.clear();
        }
        let area_rect = ctx.memory(|m| m.area_rect(egui::Id::NULL.with("celaryr_settings_window")));
        if let Some(rect) = area_rect {
            assert!(
                (600.0..=720.0).contains(&rect.width()),
                "Settings tab {tab:?} rendered with unexpected width {:.1} (expected 600..=720)",
                rect.width()
            );
        }
    }
}
