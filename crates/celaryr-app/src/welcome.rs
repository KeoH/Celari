//! Spritarium-inspired Welcome & Recent Projects screen for Celaryr Studio.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use celaryr_model::elements::{
    DisplayElement, FillRule, FillStyle, GradientExtend, GradientStop, SerializableBezPath,
    StrokeCap, StrokeJoin, StrokeStyle, Transform2D, TweenConfig, VectorGroup, VectorShape,
};
use celaryr_model::ids::{ColorSwatchId, ElementId};
use celaryr_model::load_project;
use celaryr_model::project::{
    ColorRef, ColorRgba8, ColorSwatch, FrameRate, Project, ProjectMetadata, StageSettings,
};
use celaryr_model::timeline::{Keyframe, KeyframeContent, Layer, LayerKind};
use celaryr_vector::{ellipse_in_rect, line_path, rect_path};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui,
    pos2, vec2,
};
use kurbo::{Point, Rect as KRect};

use crate::i18n::Language;
use crate::icons::{
    paint_celaryr_brand_mark, paint_file_plus_icon, paint_folder_icon, paint_history_icon,
    paint_sparkles_icon, paint_window_close_icon,
};
use crate::recent_projects::{
    DEFAULT_VISIBLE_RECENTS, RecentProjectEntry, format_fps_compact, format_recent_directory,
};
use crate::theme::{ThemeMode, ThemeTokens};

/// Crash-recovery snapshot discovered on disk at startup.
#[derive(Debug, Clone)]
pub struct RecoveryCandidate {
    pub path: PathBuf,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub modified_secs: Option<u64>,
}

/// Inline error message displayed on the Welcome screen.
#[derive(Debug, Clone, Default)]
pub struct WelcomeError {
    pub message: String,
    pub failed_path: Option<PathBuf>,
}

/// Persistent UI state for the Welcome screen.
#[derive(Debug, Clone, Default)]
pub struct WelcomeScreenState {
    pub show_all_recents: bool,
    pub error: Option<WelcomeError>,
    pub pending_recovery: Option<RecoveryCandidate>,
}

/// User actions emitted by one frame of [`show_welcome_screen`].
#[derive(Debug, Clone, Default)]
pub struct WelcomeActions {
    pub new_project: bool,
    pub open_project: bool,
    pub open_demo: bool,
    pub open_recent: Option<PathBuf>,
    pub remove_recent: Option<PathBuf>,
    pub clear_recents: bool,
    pub restore_recovery: Option<PathBuf>,
    pub discard_recovery: Option<PathBuf>,
}

/// Scans `recovery_dir` for the most recent valid `*_recovery.clr` snapshot.
pub fn scan_recovery_snapshot(recovery_dir: &Path) -> Option<RecoveryCandidate> {
    let entries = std::fs::read_dir(recovery_dir).ok()?;
    let mut best: Option<(u64, PathBuf)> = None;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with("_recovery.clr") {
            continue;
        }
        let modified_secs = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if best.as_ref().is_none_or(|(ts, _)| modified_secs > *ts) {
            best = Some((modified_secs, path));
        }
    }

    let (modified_secs, path) = best?;
    let (project, _) = load_project(&path).ok()?;
    let title = if project.metadata.title.trim().is_empty() {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_string())
    } else {
        project.metadata.title
    };

    Some(RecoveryCandidate {
        path,
        title,
        width: project.settings.width,
        height: project.settings.height,
        modified_secs: (modified_secs > 0).then_some(modified_secs),
    })
}

/// Builds a self-contained, invariant-valid 24-frame bouncing-ball demo project.
pub fn build_demo_project(lang: Language) -> Project {
    let title = lang.t("Bouncing Ball Demo", "Demo Pelota Rebotando");
    let mut project = Project::new_default();
    project.metadata = ProjectMetadata {
        title: title.to_string(),
        author: "Celaryr Studio".to_string(),
        description: lang
            .t(
                "24-frame classic tween bouncing ball demo",
                "Demo de pelota rebotando con interpolación clásica (24 fotogramas)",
            )
            .to_string(),
        created_at: String::new(),
        modified_at: String::new(),
    };
    project.settings = StageSettings {
        width: 1280,
        height: 720,
        fps: FrameRate::FPS_24,
        background_color: ColorRgba8::new(0xEE, 0xF4, 0xFA, 0xFF),
        audio_sample_rate: 48_000,
    };

    // Linked palette swatches
    let ball_swatch_id = ColorSwatchId::new();
    let ink_swatch_id = ColorSwatchId::new();
    project.library.swatches.insert(
        ball_swatch_id,
        ColorSwatch {
            id: ball_swatch_id,
            name: lang.t("Ball Orange", "Naranja Pelota").to_string(),
            color: ColorRgba8::new(0xE5, 0x90, 0x4D, 0xFF),
            source_link: None,
        },
    );
    project.library.swatches.insert(
        ink_swatch_id,
        ColorSwatch {
            id: ink_swatch_id,
            name: lang.t("Ink Dark", "Tinta Oscura").to_string(),
            color: ColorRgba8::new(0x18, 0x1B, 0x22, 0xFF),
            source_link: None,
        },
    );

    let ink_stroke = |width: f64| StrokeStyle {
        color: ColorRef::Swatch(ink_swatch_id),
        width,
        cap: StrokeCap::Round,
        join: StrokeJoin::Round,
        miter_limit: 4.0,
        segment_colors: Default::default(),
        width_profile: Vec::new(),
        dash_pattern: Vec::new(),
        dash_offset: 0.0,
    };

    // Layer 0: Background (sky gradient + floor band + ground line)
    let mut bg_layer = Layer::new_empty(lang.t("Background", "Fondo"), LayerKind::Normal);
    let sky_path = rect_path(KRect::new(0.0, 0.0, 1280.0, 580.0), 0.0).expect("sky rect");
    let floor_path = rect_path(KRect::new(0.0, 580.0, 1280.0, 720.0), 0.0).expect("floor rect");
    let ground_bez = line_path(Point::new(120.0, 580.0), Point::new(1160.0, 580.0))
        .expect("ground line");
    let sky = DisplayElement::VectorObject(VectorGroup {
        id: ElementId::new(),
        shapes: vec![VectorShape {
            id: ElementId::new(),
            path: SerializableBezPath::from(&sky_path),
            fill: Some(FillStyle::LinearGradient {
                start: [640.0, 0.0],
                end: [640.0, 580.0],
                stops: vec![
                    GradientStop {
                        offset: 0.0,
                        color: ColorRef::Literal(ColorRgba8::new(0xCF, 0xE4, 0xF7, 0xFF)),
                    },
                    GradientStop {
                        offset: 1.0,
                        color: ColorRef::Literal(ColorRgba8::new(0xF5, 0xF1, 0xE6, 0xFF)),
                    },
                ],
                extend: GradientExtend::Pad,
            }),
            stroke: None,
            fill_rule: FillRule::NonZero,
        }],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    });
    let floor = DisplayElement::VectorObject(VectorGroup {
        id: ElementId::new(),
        shapes: vec![VectorShape {
            id: ElementId::new(),
            path: SerializableBezPath::from(&floor_path),
            fill: Some(FillStyle::Solid(ColorRef::Literal(ColorRgba8::new(
                0xDC, 0xE3, 0xEC, 0xFF,
            )))),
            stroke: None,
            fill_rule: FillRule::NonZero,
        }],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    });
    let ground_line = DisplayElement::VectorObject(VectorGroup {
        id: ElementId::new(),
        shapes: vec![VectorShape {
            id: ElementId::new(),
            path: SerializableBezPath::from(&ground_bez),
            fill: None,
            stroke: Some(ink_stroke(4.0)),
            fill_rule: FillRule::NonZero,
        }],
        transform: Transform2D::IDENTITY,
        is_drawing_object: false,
    });
    bg_layer.keyframes.insert(
        0,
        Keyframe {
            duration: 24,
            label: None,
            content: KeyframeContent::Vector(vec![sky, floor, ground_line]),
            tween: None,
        },
    );

    // Layer 1: Shadow (scales across 0 -> 12 -> 23 with Classic Tweens)
    let shadow_id = ElementId::new();
    let shadow_shape_id = ElementId::new();
    let shadow_bez = ellipse_in_rect(KRect::new(-55.0, -14.0, 55.0, 14.0)).expect("shadow oval");
    let shadow_path = SerializableBezPath::from(&shadow_bez);
    let make_shadow = |sx: f64, sy: f64| {
        vec![DisplayElement::VectorObject(VectorGroup {
            id: shadow_id,
            shapes: vec![VectorShape {
                id: shadow_shape_id,
                path: shadow_path.clone(),
                fill: Some(FillStyle::Solid(ColorRef::Literal(ColorRgba8::new(
                    0x18, 0x1B, 0x22, 0x33,
                )))),
                stroke: None,
                fill_rule: FillRule::NonZero,
            }],
            transform: Transform2D {
                x: 640.0,
                y: 586.0,
                scale_x: sx,
                scale_y: sy,
                ..Transform2D::IDENTITY
            },
            is_drawing_object: false,
        })]
    };
    let mut shadow_layer = Layer::new_empty(lang.t("Shadow", "Sombra"), LayerKind::Normal);
    shadow_layer.keyframes.insert(
        0,
        Keyframe {
            duration: 12,
            label: None,
            content: KeyframeContent::Vector(make_shadow(0.55, 0.55)),
            tween: Some(TweenConfig::ease_in()),
        },
    );
    shadow_layer.keyframes.insert(
        12,
        Keyframe {
            duration: 11,
            label: None,
            content: KeyframeContent::Vector(make_shadow(1.25, 1.0)),
            tween: Some(TweenConfig::ease_out()),
        },
    );
    shadow_layer.keyframes.insert(
        23,
        Keyframe {
            duration: 1,
            label: None,
            content: KeyframeContent::Vector(make_shadow(0.55, 0.55)),
            tween: None,
        },
    );

    // Layer 2: Ball + specular highlight (bouncing with squash & stretch across 0 -> 12 -> 23)
    let ball_group_id = ElementId::new();
    let ball_shape_id = ElementId::new();
    let highlight_shape_id = ElementId::new();
    let ball_bez = ellipse_in_rect(KRect::new(-54.0, -54.0, 54.0, 54.0)).expect("ball oval");
    let highlight_bez =
        ellipse_in_rect(KRect::new(-28.0, -34.0, -2.0, -14.0)).expect("highlight oval");
    let ball_path = SerializableBezPath::from(&ball_bez);
    let highlight_path = SerializableBezPath::from(&highlight_bez);
    let make_ball = |y: f64, sx: f64, sy: f64| {
        vec![DisplayElement::VectorObject(VectorGroup {
            id: ball_group_id,
            shapes: vec![
                VectorShape {
                    id: ball_shape_id,
                    path: ball_path.clone(),
                    fill: Some(FillStyle::Solid(ColorRef::Swatch(ball_swatch_id))),
                    stroke: Some(ink_stroke(4.5)),
                    fill_rule: FillRule::NonZero,
                },
                VectorShape {
                    id: highlight_shape_id,
                    path: highlight_path.clone(),
                    fill: Some(FillStyle::Solid(ColorRef::Literal(ColorRgba8::new(
                        0xFF, 0xFF, 0xFF, 0x66,
                    )))),
                    stroke: None,
                    fill_rule: FillRule::NonZero,
                },
            ],
            transform: Transform2D {
                x: 640.0,
                y,
                scale_x: sx,
                scale_y: sy,
                ..Transform2D::IDENTITY
            },
            is_drawing_object: false,
        })]
    };
    let mut ball_layer = Layer::new_empty(lang.t("Ball", "Pelota"), LayerKind::Normal);
    ball_layer.keyframes.insert(
        0,
        Keyframe {
            duration: 12,
            label: None,
            content: KeyframeContent::Vector(make_ball(180.0, 1.0, 1.0)),
            tween: Some(TweenConfig::ease_in()),
        },
    );
    ball_layer.keyframes.insert(
        12,
        Keyframe {
            duration: 11,
            label: None,
            content: KeyframeContent::Vector(make_ball(544.0, 1.24, 0.76)),
            tween: Some(TweenConfig::ease_out()),
        },
    );
    ball_layer.keyframes.insert(
        23,
        Keyframe {
            duration: 1,
            label: None,
            content: KeyframeContent::Vector(make_ball(180.0, 1.0, 1.0)),
            tween: None,
        },
    );

    let scene = &mut project.scenes[0];
    scene.name = lang.t("Scene 1", "Escena 1").to_string();
    scene.timeline.layers = vec![bg_layer, shadow_layer, ball_layer];

    project
}

/// Renders the Spritarium-inspired Welcome & Recent Projects screen.
pub fn show_welcome_screen(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    recents: &[RecentProjectEntry],
    state: &mut WelcomeScreenState,
) -> WelcomeActions {
    let mut actions = WelcomeActions::default();
    let total_rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(total_rect, CornerRadius::ZERO, tokens.bg_canvas);

    let avail_h = total_rect.height().max(200.0);
    let top_pad = (avail_h * 0.09).clamp(36.0, 96.0);
    let side_pad = (total_rect.width() * 0.06).clamp(24.0, 64.0);

    egui::ScrollArea::vertical()
        .id_salt("celaryr_welcome_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let scroll_w = ui.available_width();
            let content_w = (scroll_w - side_pad * 2.0).clamp(280.0, 860.0);
            let left_margin = ((scroll_w - content_w) * 0.5).max(side_pad);

            ui.add_space(top_pad);
            ui.horizontal(|ui| {
                ui.add_space(left_margin);
                ui.vertical(|ui| {
                    ui.set_width(content_w);

                    // 1. Header: Celaryr logo + title + subtitle
                    show_header(ui, tokens, lang);

                    // 2. Optional crash recovery card
                    if let Some(recovery) = state.pending_recovery.clone() {
                        ui.add_space(28.0);
                        show_recovery_card(ui, tokens, lang, &recovery, &mut actions);
                    }

                    ui.add_space(34.0);

                    // 3. Responsive two-column Start / Recent projects layout
                    if content_w >= 620.0 {
                        let start_w = 240.0;
                        let gap = 56.0;
                        let recent_w = (content_w - start_w - gap).max(260.0);
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.allocate_ui_with_layout(
                                vec2(start_w, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(start_w);
                                    show_start_column(ui, tokens, lang, &mut actions);
                                },
                            );
                            ui.add_space(gap);
                            ui.allocate_ui_with_layout(
                                vec2(recent_w, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(recent_w);
                                    show_recent_column(
                                        ui,
                                        tokens,
                                        lang,
                                        recents,
                                        state,
                                        &mut actions,
                                    );
                                },
                            );
                        });
                    } else {
                        show_start_column(ui, tokens, lang, &mut actions);
                        ui.add_space(28.0);
                        show_recent_column(ui, tokens, lang, recents, state, &mut actions);
                    }

                    ui.add_space(40.0);
                });
            });
        });

    actions
}

fn show_header(ui: &mut Ui, tokens: &ThemeTokens, lang: Language) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let (logo_rect, _) = ui.allocate_exact_size(vec2(42.0, 42.0), Sense::hover());
        paint_celaryr_brand_mark(
            &ui.painter_at(logo_rect),
            logo_rect.center(),
            40.0,
            tokens,
        );

        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(
                RichText::new("Celaryr")
                    .size(28.0)
                    .color(tokens.text_primary),
            );
            ui.label(
                RichText::new(lang.t(
                    "2D Vector Animation Studio",
                    "Estudio de Animación Vectorial 2D",
                ))
                .size(13.5)
                .color(tokens.text_secondary),
            );
        });
    });
}

fn show_recovery_card(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    recovery: &RecoveryCandidate,
    actions: &mut WelcomeActions,
) {
    let is_dark = tokens.mode == ThemeMode::GrafitoSuave;
    let card_fill = if is_dark {
        Color32::from_rgba_unmultiplied(229, 144, 77, 26)
    } else {
        Color32::from_rgba_unmultiplied(217, 119, 54, 24)
    };
    let card_stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(tokens.accent.r(), tokens.accent.g(), tokens.accent.b(), 120),
    );

    egui::Frame::NONE
        .fill(card_fill)
        .stroke(card_stroke)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        let (dot_rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                        ui.painter()
                            .circle_filled(dot_rect.center(), 4.0, tokens.accent);
                        ui.label(
                            RichText::new(lang.t("UNSAVED SESSION", "SESIÓN SIN GUARDAR"))
                                .size(10.5)
                                .strong()
                                .color(tokens.accent),
                        );
                    });
                    ui.label(
                        RichText::new(match lang {
                            Language::English => format!(
                                "Recovery snapshot available: {} ({}×{})",
                                recovery.title, recovery.width, recovery.height
                            ),
                            Language::Spanish => format!(
                                "Copia de recuperación disponible: {} ({}×{})",
                                recovery.title, recovery.width, recovery.height
                            ),
                        })
                        .size(13.0)
                        .color(tokens.text_primary),
                    );
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(lang.t("Discard", "Descartar"))
                                    .size(12.5)
                                    .color(tokens.text_secondary),
                            )
                            .fill(tokens.bg_panel)
                            .stroke(Stroke::new(1.0, tokens.divider_color()))
                            .corner_radius(CornerRadius::same(6))
                            .min_size(vec2(0.0, 30.0)),
                        )
                        .clicked()
                    {
                        actions.discard_recovery = Some(recovery.path.clone());
                    }

                    let restore_resp = ui.add(
                        egui::Button::new(
                            RichText::new(format!("   {}", lang.t("Restore", "Restaurar")))
                                .size(12.5)
                                .strong()
                                .color(if is_dark {
                                    Color32::from_rgb(0x13, 0x15, 0x1A)
                                } else {
                                    Color32::WHITE
                                }),
                        )
                        .fill(tokens.accent)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(vec2(0.0, 30.0)),
                    );
                    let icon_center = pos2(restore_resp.rect.left() + 14.0, restore_resp.rect.center().y);
                    paint_history_icon(
                        &ui.painter_at(restore_resp.rect),
                        icon_center,
                        if is_dark {
                            Color32::from_rgb(0x13, 0x15, 0x1A)
                        } else {
                            Color32::WHITE
                        },
                    );
                    if restore_resp.clicked() {
                        actions.restore_recovery = Some(recovery.path.clone());
                    }
                });
            });
        });
}

fn show_start_column(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    actions: &mut WelcomeActions,
) {
    ui.label(
        RichText::new(lang.t("Start", "Iniciar"))
            .size(16.5)
            .color(tokens.text_primary),
    );
    ui.add_space(10.0);

    if welcome_action_row(
        ui,
        tokens,
        lang.t("New project...", "Nuevo proyecto..."),
        tokens.accent,
        tokens.accent,
        paint_file_plus_icon,
    ) {
        actions.new_project = true;
    }

    ui.add_space(2.0);
    if welcome_action_row(
        ui,
        tokens,
        lang.t("Open project...", "Abrir proyecto..."),
        tokens.accent,
        tokens.accent,
        paint_folder_icon,
    ) {
        actions.open_project = true;
    }

    ui.add_space(10.0);
    let div_y = ui.cursor().top();
    let div_rect = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [pos2(div_rect.left(), div_y), pos2(div_rect.right(), div_y)],
        Stroke::new(1.0, tokens.divider_color()),
    );
    ui.add_space(10.0);

    if welcome_action_row(
        ui,
        tokens,
        lang.t("Open demo project", "Abrir proyecto demo"),
        tokens.text_secondary,
        tokens.text_primary,
        paint_sparkles_icon,
    ) {
        actions.open_demo = true;
    }
}

fn welcome_action_row(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    label: &str,
    base_color: Color32,
    hover_color: Color32,
    draw_icon: fn(&egui::Painter, Pos2, Color32),
) -> bool {
    let width = ui.available_width().max(160.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    let hovered = resp.hovered();
    let fg = if hovered { hover_color } else { base_color };

    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), tokens.bg_elevated);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let icon_center = pos2(rect.left() + 14.0, rect.center().y);
    draw_icon(&ui.painter_at(rect), icon_center, fg);

    ui.painter().text(
        pos2(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        fg,
    );

    resp.clicked()
}

fn show_recent_column(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    recents: &[RecentProjectEntry],
    state: &mut WelcomeScreenState,
    actions: &mut WelcomeActions,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(lang.t("Recent projects", "Proyectos recientes"))
                .size(16.5)
                .color(tokens.text_primary),
        );
        if !recents.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let clear_resp = ui.add(
                    egui::Label::new(
                        RichText::new(lang.t("Clear", "Limpiar"))
                            .size(12.0)
                            .color(tokens.text_muted),
                    )
                    .sense(Sense::click()),
                );
                if clear_resp.hovered() {
                    let pill = clear_resp.rect.expand2(vec2(6.0, 2.0));
                    ui.painter()
                        .rect_filled(pill, CornerRadius::same(4), tokens.bg_elevated);
                    ui.painter().text(
                        clear_resp.rect.center(),
                        Align2::CENTER_CENTER,
                        lang.t("Clear", "Limpiar"),
                        FontId::proportional(12.0),
                        tokens.text_secondary,
                    );
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if clear_resp.clicked() {
                    actions.clear_recents = true;
                    state.error = None;
                    state.show_all_recents = false;
                }
            });
        }
    });
    ui.add_space(10.0);

    // Inline error banner
    if let Some(err) = state.error.clone() {
        show_error_banner(ui, tokens, lang, &err, state, actions);
        ui.add_space(10.0);
    }

    if recents.is_empty() {
        ui.add_space(2.0);
        ui.label(
            RichText::new(lang.t(
                "No recent projects yet.",
                "Aún no hay proyectos recientes.",
            ))
            .size(13.5)
            .color(tokens.text_secondary),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(
                RichText::new(lang.t(
                    "Create a new project or open a",
                    "Crea un nuevo proyecto o abre un archivo",
                ))
                .size(12.5)
                .color(tokens.text_muted),
            );
            egui::Frame::NONE
                .fill(tokens.bg_elevated)
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(5, 1))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(".clr")
                            .monospace()
                            .size(11.5)
                            .color(tokens.text_secondary),
                    );
                });
            ui.label(
                RichText::new(lang.t("file to get started.", "para empezar."))
                    .size(12.5)
                    .color(tokens.text_muted),
            );
        });
        return;
    }

    let visible_count = if state.show_all_recents {
        recents.len()
    } else {
        recents.len().min(DEFAULT_VISIBLE_RECENTS)
    };

    for entry in &recents[..visible_count] {
        match show_recent_row(ui, tokens, lang, entry) {
            RecentRowAction::None => {}
            RecentRowAction::Open => actions.open_recent = Some(entry.path.clone()),
            RecentRowAction::Remove => actions.remove_recent = Some(entry.path.clone()),
        }
    }

    if recents.len() > DEFAULT_VISIBLE_RECENTS {
        ui.add_space(4.0);
        let remaining = recents.len() - DEFAULT_VISIBLE_RECENTS;
        let toggle_text = if state.show_all_recents {
            lang.t("Show less", "Mostrar menos").to_string()
        } else {
            format!("{} ({remaining})", lang.t("More…", "Más…"))
        };
        let (rect, resp) = ui.allocate_exact_size(vec2(140.0, 26.0), Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let text_galley = ui.painter().layout_no_wrap(
            toggle_text,
            FontId::proportional(13.0),
            tokens.accent,
        );
        let text_pos = pos2(rect.left() + 8.0, rect.center().y - text_galley.size().y * 0.5);
        let text_w = text_galley.size().x;
        let text_h = text_galley.size().y;
        ui.painter().galley(text_pos, text_galley, tokens.accent);
        if resp.hovered() {
            let uy = text_pos.y + text_h + 1.0;
            ui.painter().line_segment(
                [pos2(text_pos.x, uy), pos2(text_pos.x + text_w, uy)],
                Stroke::new(1.0, tokens.accent),
            );
        }
        if resp.clicked() {
            state.show_all_recents = !state.show_all_recents;
        }
    }
}

fn show_error_banner(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    err: &WelcomeError,
    state: &mut WelcomeScreenState,
    actions: &mut WelcomeActions,
) {
    let is_dark = tokens.mode == ThemeMode::GrafitoSuave;
    let fill = Color32::from_rgba_unmultiplied(224, 90, 109, if is_dark { 36 } else { 26 });
    let stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(
            tokens.onion_prev.r(),
            tokens.onion_prev.g(),
            tokens.onion_prev.b(),
            120,
        ),
    );
    let fg = if is_dark {
        Color32::from_rgb(0xFE, 0xCA, 0xCA)
    } else {
        Color32::from_rgb(0x99, 0x1B, 0x1B)
    };

    egui::Frame::NONE
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&err.message).size(12.0).color(fg));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (close_rect, close_resp) =
                        ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                    if close_resp.hovered() {
                        ui.painter().rect_filled(
                            close_rect,
                            CornerRadius::same(4),
                            Color32::from_rgba_unmultiplied(224, 90, 109, 64),
                        );
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    paint_window_close_icon(&ui.painter_at(close_rect), close_rect.center(), fg);
                    if close_resp.clicked() {
                        state.error = None;
                    }

                    if let Some(failed_path) = &err.failed_path {
                        let rm_btn = egui::Button::new(
                            RichText::new(lang.t("Remove from recents", "Quitar de recientes"))
                                .size(11.5)
                                .color(fg),
                        )
                        .fill(Color32::from_rgba_unmultiplied(224, 90, 109, 32))
                        .stroke(Stroke::new(1.0, fg.linear_multiply(0.35)))
                        .corner_radius(CornerRadius::same(4));
                        if ui.add(rm_btn).clicked() {
                            actions.remove_recent = Some(failed_path.clone());
                            state.error = None;
                        }
                    }
                });
            });
        });
}

enum RecentRowAction {
    None,
    Open,
    Remove,
}

fn show_recent_row(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    entry: &RecentProjectEntry,
) -> RecentRowAction {
    let row_w = ui.available_width().max(220.0);
    let row_h = 30.0;
    let (row_rect, _) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::hover());

    let remove_rect = Rect::from_center_size(
        pos2(row_rect.right() - 16.0, row_rect.center().y),
        vec2(22.0, 22.0),
    );
    let open_rect = Rect::from_min_max(
        row_rect.left_top(),
        pos2((remove_rect.left() - 4.0).max(row_rect.left() + 40.0), row_rect.bottom()),
    );

    let open_id = ui.make_persistent_id(("celaryr_recent_open", &entry.path));
    let remove_id = ui.make_persistent_id(("celaryr_recent_rm", &entry.path));
    let open_resp = ui.interact(open_rect, open_id, Sense::click());
    let remove_resp = ui.interact(remove_rect, remove_id, Sense::click());

    let row_hovered = open_resp.hovered() || remove_resp.hovered();
    if row_hovered {
        ui.painter()
            .rect_filled(row_rect, CornerRadius::same(6), tokens.bg_elevated);
    }
    if open_resp.hovered() || remove_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let painter = ui.painter_at(row_rect);
    let fps_str = format_fps_compact(entry.fps_num, entry.fps_den);
    let meta_str = format!("{}×{} · {fps_str}", entry.width, entry.height);
    let meta_galley =
        painter.layout_no_wrap(meta_str.clone(), FontId::monospace(11.0), tokens.text_muted);
    let meta_w = meta_galley.size().x;
    let meta_pos = pos2(
        open_rect.right() - 6.0 - meta_w,
        row_rect.center().y - meta_galley.size().y * 0.5,
    );
    painter.galley(meta_pos, meta_galley, tokens.text_muted);

    // Title (left, accent, max 46% of available content width)
    let text_left = open_rect.left() + 8.0;
    let content_avail = (meta_pos.x - 10.0 - text_left).max(40.0);
    let max_title_w = (content_avail * 0.46).max(60.0);

    let title_str = ellipsize_text(&painter, &entry.title, FontId::proportional(13.5), max_title_w);
    let title_galley =
        painter.layout_no_wrap(title_str, FontId::proportional(13.5), tokens.accent);
    let title_w = title_galley.size().x;
    let title_h = title_galley.size().y;
    let title_pos = pos2(text_left, row_rect.center().y - title_h * 0.5);
    painter.galley(title_pos, title_galley, tokens.accent);

    if open_resp.hovered() {
        let uy = title_pos.y + title_h + 0.5;
        painter.line_segment(
            [pos2(title_pos.x, uy), pos2(title_pos.x + title_w, uy)],
            Stroke::new(1.0, tokens.accent),
        );
    }

    // Parent directory path between title and metadata
    let dir_left = text_left + title_w + 12.0;
    let dir_avail = meta_pos.x - 10.0 - dir_left;
    if dir_avail > 24.0 {
        let dir_raw = format_recent_directory(&entry.path);
        let dir_str = ellipsize_text(&painter, &dir_raw, FontId::proportional(12.0), dir_avail);
        let dir_galley =
            painter.layout_no_wrap(dir_str, FontId::proportional(12.0), tokens.text_secondary);
        let dir_pos = pos2(dir_left, row_rect.center().y - dir_galley.size().y * 0.5);
        painter.galley(dir_pos, dir_galley, tokens.text_secondary);
    }

    // Remove button (visible on row hover, subtle fade when idle)
    if remove_resp.hovered() {
        painter.rect_filled(remove_rect, CornerRadius::same(4), tokens.bg_hover);
        paint_window_close_icon(&painter, remove_rect.center(), tokens.text_primary);
    } else if row_hovered {
        paint_window_close_icon(&painter, remove_rect.center(), tokens.text_muted);
    }

    let tooltip = format!(
        "{} ({}×{} · {fps_str})\n{}",
        entry.title,
        entry.width,
        entry.height,
        entry.path.display()
    );
    let open_resp = open_resp.on_hover_text(tooltip);
    let remove_resp = remove_resp.on_hover_text(lang.t("Remove from recents", "Quitar de recientes"));

    if remove_resp.clicked() {
        RecentRowAction::Remove
    } else if open_resp.clicked() {
        RecentRowAction::Open
    } else {
        RecentRowAction::None
    }
}

fn ellipsize_text(painter: &egui::Painter, text: &str, font: FontId, max_width: f32) -> String {
    if max_width <= 8.0 {
        return String::new();
    }
    let full = painter.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE);
    if full.size().x <= max_width {
        return text.to_string();
    }
    let ellipsis = "…";
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>() + ellipsis;
        let g = painter.layout_no_wrap(candidate.clone(), font.clone(), Color32::WHITE);
        if g.size().x <= max_width {
            return candidate;
        }
    }
    ellipsis.to_string()
}
