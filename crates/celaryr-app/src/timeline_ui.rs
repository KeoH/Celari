//! Dockable Timeline panel (`egui_dock 0.22`) with inverted Z-order layer list (Audit C-04),
//! transport controls, Onion Skin settings, tween bands, audio waveforms, and playhead scrubbing.

use std::collections::HashMap;

use celaryr_audio::WaveformPeaks;
use celaryr_model::eval_types::OnionSkinConfig;
use celaryr_model::ids::{AudioAssetId, LayerId};
use celaryr_model::project::{BlendMode, Project};
use celaryr_model::timeline::{KeyframeContent, Layer, LayerKind};
use celaryr_model::{
    AddLayerCommand, CommandHistory, ExtendLayerToFrameCommand, InsertBlankKeyframeCommand,
    InsertFrameCommand, InsertKeyframeCommand, LayerStateChange, RemoveFrameCommand,
    RemoveLayerCommand, ReorderLayerCommand, SetTweenCommand, TweenConfig, UpdateLayerStateCommand,
};
use egui::epaint::StrokeKind;
use egui::{Color32, CornerRadius, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use crate::i18n::Language;
use crate::icons::{paint_eye_icon, paint_lock_icon, paint_outline_icon};
use crate::theme::ThemeTokens;

const LAYER_HEADER_WIDTH: f32 = 264.0;
const LAYER_ICON_COL_WIDTH: f32 = 22.0;
const LAYER_ICONS_RIGHT_PAD: f32 = 6.0;
const LAYER_ICONS_TOTAL_WIDTH: f32 = LAYER_ICON_COL_WIDTH * 3.0 + LAYER_ICONS_RIGHT_PAD;
const FRAME_CELL_WIDTH: f32 = 14.0;
const LAYER_ROW_HEIGHT: f32 = 26.0;
const RULER_HEIGHT: f32 = 24.0;

/// Events emitted from the Timeline panel to the main app controller.
#[derive(Debug, Clone, Default)]
pub struct TimelineUiActions {
    pub toggle_play: bool,
    pub scrub_to_frame: Option<u32>,
    pub request_import_audio: bool,
    pub request_import_background: bool,
    pub request_import_guide: bool,
}

/// Interactive Timeline UI state.
#[derive(Debug)]
pub struct TimelinePanel {
    pub active_layer_idx: usize,
    pub loop_playback: bool,
    pub min_visible_frames: u32,
    pub renaming_layer_id: Option<LayerId>,
    pub rename_buf: String,
    rename_request_focus: bool,
}

impl Default for TimelinePanel {
    fn default() -> Self {
        Self::new()
    }
}

impl TimelinePanel {
    pub fn new() -> Self {
        Self {
            active_layer_idx: 0,
            loop_playback: true,
            min_visible_frames: 72,
            renaming_layer_id: None,
            rename_buf: String::new(),
            rename_request_focus: false,
        }
    }

    /// Begins inline renaming for `layer_id` in the Timeline layer header list.
    pub fn start_layer_rename(
        &mut self,
        layer_id: LayerId,
        current_name: &str,
        layer_idx: usize,
    ) {
        self.active_layer_idx = layer_idx;
        self.renaming_layer_id = Some(layer_id);
        self.rename_buf = current_name.to_string();
        self.rename_request_focus = true;
    }

    /// Commits the pending inline layer rename as an undoable `UpdateLayerStateCommand`.
    /// Returns `true` if the layer name changed.
    pub fn commit_layer_rename(
        &mut self,
        project: &mut Project,
        history: &mut CommandHistory,
        scene_idx: usize,
    ) -> bool {
        let Some(layer_id) = self.renaming_layer_id.take() else {
            return false;
        };
        let trimmed = self.rename_buf.trim().to_string();
        if trimmed.is_empty() {
            return false;
        }
        let Some(scene) = project.scenes.get(scene_idx) else {
            return false;
        };
        let Some(layer) = scene.timeline.layers.iter().find(|l| l.id == layer_id) else {
            return false;
        };
        if layer.name == trimmed {
            return false;
        }
        let cmd = UpdateLayerStateCommand::new(
            scene.id,
            layer_id,
            LayerStateChange::Name(trimmed),
        );
        history.execute(Box::new(cmd), project).is_ok()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        tokens: &ThemeTokens,
        lang: Language,
        project: &mut Project,
        history: &mut CommandHistory,
        scene_idx: usize,
        current_frame: &mut u32,
        is_playing: bool,
        onion_skin: &mut OnionSkinConfig,
        waveforms: &HashMap<AudioAssetId, WaveformPeaks>,
    ) -> TimelineUiActions {
        let mut actions = TimelineUiActions::default();

        let Some(scene) = project.scenes.get(scene_idx) else {
            ui.label(lang.t("No active scene", "Sin escena activa"));
            return actions;
        };
        let scene_id = scene.id;
        let total_frames = scene.timeline.total_frames().max(1);
        let layer_count = scene.timeline.layers.len();
        if layer_count > 0 && self.active_layer_idx >= layer_count {
            self.active_layer_idx = layer_count - 1;
        }
        let fps_f64 = project.settings.fps.as_f64().max(1.0);
        let secs = f64::from(*current_frame) / fps_f64;

        // 1. Transport & Quick Action Bar (40 px)
        egui::Frame::NONE
            .fill(tokens.bg_panel)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .button(if is_playing {
                            lang.t("⏸ Pause", "⏸ Pausa")
                        } else {
                            lang.t("▶ Play", "▶ Play")
                        })
                        .on_hover_text(lang.t("Play / Pause (Enter)", "Reproducir / Pausar (Enter)"))
                        .clicked()
                    {
                        actions.toggle_play = true;
                    }
                    if ui
                        .button("⏮")
                        .on_hover_text(lang.t("Go to frame 1", "Ir al fotograma 1"))
                        .clicked()
                    {
                        *current_frame = 0;
                        actions.scrub_to_frame = Some(0);
                    }
                    ui.toggle_value(&mut self.loop_playback, lang.t("Loop", "Loop"))
                        .on_hover_text(lang.t("Loop playback", "Reproducción en bucle"));

                    ui.separator();
                    let counter = format!(
                        "{:02} / {:02} · {:.2}s",
                        current_frame.saturating_add(1),
                        total_frames,
                        secs
                    );
                    ui.label(
                        RichText::new(counter)
                            .monospace()
                            .size(12.0)
                            .color(tokens.text_primary),
                    );

                    ui.separator();
                    let onion_btn = ui
                        .selectable_label(onion_skin.enabled, lang.t("Onion", "Cebolla"))
                        .on_hover_text(lang.t("Onion Skin (Alt+O)", "Papel Cebolla (Alt+O)"));
                    if onion_btn.clicked() {
                        onion_skin.enabled = !onion_skin.enabled;
                    }
                    if onion_skin.enabled {
                        ui.add(
                            egui::DragValue::new(&mut onion_skin.prev_frames)
                                .range(0..=8)
                                .prefix("-"),
                        );
                        ui.add(
                            egui::DragValue::new(&mut onion_skin.next_frames)
                                .range(0..=8)
                                .prefix("+"),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("+ Audio")
                            .on_hover_text(lang.t("Import audio track", "Importar pista de audio"))
                            .clicked()
                        {
                            actions.request_import_audio = true;
                        }
                        if ui
                            .button(lang.t("+ Guide", "+ Guía"))
                            .on_hover_text(lang.t(
                                "Add guide layer (visible in editor, excluded from export)",
                                "Añadir capa guía (visible en el editor, no se exporta)",
                            ))
                            .clicked()
                            && let Some(scene) = project.scenes.get(scene_idx)
                        {
                            let num = scene
                                .timeline
                                .layers
                                .iter()
                                .filter(|l| l.kind == LayerKind::Guide)
                                .count()
                                + 1;
                            let mut layer = Layer::new_empty(
                                format!("{} {num}", lang.t("Guide", "Guía")),
                                LayerKind::Guide,
                            );
                            layer.opacity = 0.45;
                            layer.keyframes.insert(
                                0,
                                celaryr_model::timeline::Keyframe::blank(total_frames.max(1)),
                            );
                            let cmd = AddLayerCommand::new(scene_id, layer, None);
                            if history.execute(Box::new(cmd), project).is_ok() {
                                self.active_layer_idx =
                                    project.scenes[scene_idx].timeline.layers.len() - 1;
                            }
                        }
                        if ui
                            .button(lang.t("+ Layer", "+ Capa"))
                            .on_hover_text(lang.t("Add normal layer", "Añadir capa normal"))
                            .clicked()
                            && let Some(scene) = project.scenes.get(scene_idx)
                        {
                            let num = scene.timeline.layers.len() + 1;
                            let layer = Layer::new_default(format!(
                                "{} {num}",
                                lang.t("Layer", "Capa")
                            ));
                            let cmd = AddLayerCommand::new(scene_id, layer, None);
                            if history.execute(Box::new(cmd), project).is_ok() {
                                self.active_layer_idx =
                                    project.scenes[scene_idx].timeline.layers.len() - 1;
                            }
                        }
                        if ui
                            .button(lang.t("Blank F7", "Vacío F7"))
                            .on_hover_text(lang.t("Insert blank keyframe (F7)", "Insertar fotograma clave vacío (F7)"))
                            .clicked()
                            && let Some(layer_id) = active_layer_id(project, scene_idx, self.active_layer_idx)
                        {
                            let cmd = InsertBlankKeyframeCommand::new(
                                scene_id,
                                layer_id,
                                *current_frame,
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                        if ui
                            .button(lang.t("Key F6", "Clave F6"))
                            .on_hover_text(lang.t("Insert keyframe (F6)", "Insertar fotograma clave (F6)"))
                            .clicked()
                            && let Some(layer_id) = active_layer_id(project, scene_idx, self.active_layer_idx)
                        {
                            let cmd =
                                InsertKeyframeCommand::new(scene_id, layer_id, *current_frame);
                            let _ = history.execute(Box::new(cmd), project);
                        }
                        if ui
                            .button("F5")
                            .on_hover_text(lang.t("Extend frame (F5)", "Extender fotograma (F5)"))
                            .clicked()
                            && let Some(layer_id) = active_layer_id(project, scene_idx, self.active_layer_idx)
                        {
                            let cmd = InsertFrameCommand::new(scene_id, layer_id, *current_frame);
                            let _ = history.execute(Box::new(cmd), project);
                        }
                    });
                });
            });

        let divider = tokens.divider_color();
        ui.separator();

        // 2. Split Timeline Body: Inverted Layer Stack (left) + Frame Grid (right)
        let grid_frames = total_frames.max(self.min_visible_frames).max(*current_frame + 12);
        let layers_snapshot: Vec<Layer> = project.scenes[scene_idx].timeline.layers.clone();
        if let Some(rid) = self.renaming_layer_id
            && !layers_snapshot.iter().any(|l| l.id == rid)
        {
            self.renaming_layer_id = None;
        }
        let fps = project.settings.fps;
        let sample_rate = project.settings.audio_sample_rate;

        egui::ScrollArea::vertical()
            .id_salt("timeline_vertical_scroll")
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    // Left column: Layer headers (visually inverted relative to Z-order 0..len, audit C-04).
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.set_width(LAYER_HEADER_WIDTH);

                        let (hdr_rect, _) = ui.allocate_exact_size(
                            vec2(LAYER_HEADER_WIDTH, RULER_HEIGHT),
                            Sense::hover(),
                        );
                        let hdr_painter = ui.painter_at(hdr_rect);
                        hdr_painter.rect_filled(hdr_rect, CornerRadius::ZERO, tokens.bg_panel);
                        hdr_painter.text(
                            hdr_rect.left_center() + vec2(8.0, 0.0),
                            egui::Align2::LEFT_CENTER,
                            lang.t("LAYERS", "CAPAS"),
                            egui::FontId::proportional(11.0),
                            tokens.text_muted,
                        );
                        let icons_left = hdr_rect.right() - LAYER_ICONS_TOTAL_WIDTH;
                        let hdr_vis_rect = Rect::from_min_size(
                            pos2(icons_left, hdr_rect.top()),
                            vec2(LAYER_ICON_COL_WIDTH, RULER_HEIGHT),
                        );
                        let hdr_lock_rect = Rect::from_min_size(
                            pos2(icons_left + LAYER_ICON_COL_WIDTH, hdr_rect.top()),
                            vec2(LAYER_ICON_COL_WIDTH, RULER_HEIGHT),
                        );
                        let hdr_out_rect = Rect::from_min_size(
                            pos2(icons_left + LAYER_ICON_COL_WIDTH * 2.0, hdr_rect.top()),
                            vec2(LAYER_ICON_COL_WIDTH, RULER_HEIGHT),
                        );
                        paint_eye_icon(
                            &hdr_painter,
                            hdr_vis_rect.center(),
                            tokens.text_muted,
                            true,
                        );
                        paint_lock_icon(
                            &hdr_painter,
                            hdr_lock_rect.center(),
                            tokens.text_muted,
                            true,
                        );
                        paint_outline_icon(
                            &hdr_painter,
                            hdr_out_rect.center(),
                            tokens.text_muted,
                            false,
                        );
                        ui.interact(
                            hdr_vis_rect,
                            ui.scope_id().with("timeline_hdr_vis"),
                            Sense::hover(),
                        )
                        .on_hover_text(lang.t("Visibility", "Visibilidad"));
                        ui.interact(
                            hdr_lock_rect,
                            ui.scope_id().with("timeline_hdr_lock"),
                            Sense::hover(),
                        )
                        .on_hover_text(lang.t("Lock", "Bloqueo"));
                        ui.interact(
                            hdr_out_rect,
                            ui.scope_id().with("timeline_hdr_outline"),
                            Sense::hover(),
                        )
                        .on_hover_text(lang.t("Outline mode", "Modo contorno"));

                        hdr_painter.line_segment(
                            [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
                            Stroke::new(1.0, divider),
                        );
                        hdr_painter.line_segment(
                            [hdr_rect.right_top(), hdr_rect.right_bottom()],
                            Stroke::new(1.0, divider),
                        );

                        for (z_idx, layer) in layers_snapshot.iter().enumerate().rev() {
                            let is_active = z_idx == self.active_layer_idx;
                            let row_bg = if is_active {
                                tokens.bg_elevated
                            } else {
                                tokens.bg_panel
                            };

                            let (row_rect, _) = ui.allocate_exact_size(
                                vec2(LAYER_HEADER_WIDTH, LAYER_ROW_HEIGHT),
                                Sense::hover(),
                            );
                            let row_icons_left = row_rect.right() - LAYER_ICONS_TOTAL_WIDTH;
                            let name_zone = Rect::from_min_max(
                                row_rect.min,
                                pos2(row_icons_left - 2.0, row_rect.bottom()),
                            );
                            let is_renaming = self.renaming_layer_id == Some(layer.id);
                            let name_resp = if is_renaming {
                                None
                            } else {
                                Some(ui.interact(
                                    name_zone,
                                    ui.scope_id().with(("layer_row_name", layer.id)),
                                    Sense::click(),
                                ))
                            };

                            let row_painter = ui.painter_at(row_rect);
                            row_painter.rect_filled(row_rect, CornerRadius::ZERO, row_bg);
                            if !is_active
                                && name_resp.as_ref().is_some_and(|r| r.hovered())
                            {
                                row_painter.rect_filled(
                                    name_zone,
                                    CornerRadius::ZERO,
                                    tokens.bg_hover,
                                );
                            }
                            if is_active {
                                let strip = Rect::from_min_size(
                                    row_rect.min,
                                    vec2(2.5, LAYER_ROW_HEIGHT),
                                );
                                row_painter.rect_filled(strip, CornerRadius::ZERO, tokens.accent);
                            }

                            // Kind indicator glyph (strictly left of the name text rect).
                            let kind_color = match layer.kind {
                                LayerKind::Audio => tokens.audio_wave,
                                LayerKind::Guide => tokens.onion_next,
                                _ if is_active => tokens.accent,
                                _ => tokens.text_secondary,
                            };
                            let kind_tooltip = match layer.kind {
                                LayerKind::Guide => lang.t(
                                    "Guide layer (visible in editor, excluded from export)",
                                    "Capa guía (visible en el editor, no se exporta)",
                                ),
                                LayerKind::Audio => lang.t("Audio layer", "Capa de audio"),
                                LayerKind::Mask => lang.t("Mask layer", "Capa máscara"),
                                LayerKind::Masked { .. } => lang.t("Masked layer", "Capa enmascarada"),
                                LayerKind::Folder => lang.t("Folder layer", "Carpeta de capas"),
                                LayerKind::Normal => lang.t("Normal layer", "Capa normal"),
                            };
                            let kind_center = pos2(name_zone.left() + 12.0, name_zone.center().y);
                            match layer.kind {
                                LayerKind::Normal => {
                                    row_painter.circle_filled(kind_center, 3.5, kind_color);
                                }
                                LayerKind::Audio => {
                                    row_painter.text(
                                        kind_center,
                                        egui::Align2::CENTER_CENTER,
                                        "♪",
                                        egui::FontId::proportional(12.0),
                                        kind_color,
                                    );
                                }
                                LayerKind::Guide => {
                                    row_painter.text(
                                        kind_center,
                                        egui::Align2::CENTER_CENTER,
                                        "G",
                                        egui::FontId::proportional(11.0),
                                        kind_color,
                                    );
                                }
                                LayerKind::Mask => {
                                    row_painter.text(
                                        kind_center,
                                        egui::Align2::CENTER_CENTER,
                                        "M",
                                        egui::FontId::proportional(11.0),
                                        kind_color,
                                    );
                                }
                                LayerKind::Masked { .. } => {
                                    row_painter.text(
                                        kind_center,
                                        egui::Align2::CENTER_CENTER,
                                        "↳",
                                        egui::FontId::proportional(11.0),
                                        kind_color,
                                    );
                                }
                                LayerKind::Folder => {
                                    row_painter.text(
                                        kind_center,
                                        egui::Align2::CENTER_CENTER,
                                        "▸",
                                        egui::FontId::proportional(11.0),
                                        kind_color,
                                    );
                                }
                            }

                            // Display name with optional opacity & non-Normal blend tag, clipped cleanly.
                            let mut display_name = layer.name.clone();
                            if layer.opacity < 0.999 {
                                display_name.push_str(&format!(
                                    " ({}%)",
                                    (layer.opacity.clamp(0.0, 1.0) * 100.0).round() as u32
                                ));
                            }
                            if layer.blend_mode != BlendMode::Normal {
                                display_name
                                    .push_str(&format!(" · {}", blend_short(layer.blend_mode)));
                            }
                            let text_rect = Rect::from_min_max(
                                pos2(name_zone.left() + 22.0, name_zone.top()),
                                pos2(name_zone.right() - 4.0, name_zone.bottom()),
                            );
                            if is_renaming {
                                let edit_rect = text_rect.shrink2(vec2(0.0, 2.0));
                                let te = ui.put(
                                    edit_rect,
                                    egui::TextEdit::singleline(&mut self.rename_buf)
                                        .font(egui::FontId::proportional(12.0))
                                        .margin(egui::Margin::symmetric(4, 2)),
                                );
                                let just_focused = self.rename_request_focus;
                                if just_focused {
                                    te.request_focus();
                                    self.rename_request_focus = false;
                                }
                                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    && (te.has_focus() || te.lost_focus());
                                if esc {
                                    self.renaming_layer_id = None;
                                } else if enter || (!just_focused && te.lost_focus()) {
                                    self.commit_layer_rename(project, history, scene_idx);
                                }
                            } else {
                                let name_color = if !layer.visible {
                                    tokens.text_muted
                                } else if is_active {
                                    tokens.text_primary
                                } else {
                                    tokens.text_secondary
                                };
                                let text_painter = ui.painter_at(text_rect);
                                let font = egui::FontId::proportional(12.0);
                                let truncated = truncate_text_to_width(
                                    &text_painter,
                                    &display_name,
                                    &font,
                                    text_rect.width(),
                                );
                                text_painter.text(
                                    pos2(text_rect.left(), text_rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    truncated,
                                    font,
                                    name_color,
                                );

                                let mut tooltip = format!("{} ({})", layer.name, kind_tooltip);
                                if layer.opacity < 0.999 {
                                    tooltip.push_str(&format!(
                                        "\n{}: {}%",
                                        lang.t("Opacity", "Opacidad"),
                                        (layer.opacity.clamp(0.0, 1.0) * 100.0).round() as u32
                                    ));
                                }
                                if layer.blend_mode != BlendMode::Normal {
                                    tooltip.push_str(&format!(
                                        "\n{}: {:?}",
                                        lang.t("Blend mode", "Modo de fusión"),
                                        layer.blend_mode
                                    ));
                                }
                                tooltip.push_str(&format!(
                                    "\n{}",
                                    lang.t(
                                        "Double-click to rename · Right-click for more options",
                                        "Doble clic para renombrar · Clic derecho para más opciones",
                                    )
                                ));
                                let name_resp = name_resp
                                    .expect("name_resp present when not renaming")
                                    .on_hover_text(tooltip);
                                if name_resp.clicked() {
                                    self.active_layer_idx = z_idx;
                                }
                                if name_resp.double_clicked() {
                                    self.start_layer_rename(layer.id, &layer.name, z_idx);
                                }
                                name_resp.context_menu(|ui| {
                                    if ui
                                        .button(lang.t("Rename Layer", "Renombrar capa"))
                                        .clicked()
                                    {
                                        self.start_layer_rename(layer.id, &layer.name, z_idx);
                                        ui.close();
                                    }
                                    ui.separator();
                                    let is_guide = layer.kind == LayerKind::Guide;
                                if matches!(layer.kind, LayerKind::Normal | LayerKind::Guide) {
                                    let mut guide_checked = is_guide;
                                    if ui
                                        .checkbox(
                                            &mut guide_checked,
                                            lang.t(
                                                "Guide Layer (not exported)",
                                                "Capa guía (no se exporta)",
                                            ),
                                        )
                                        .clicked()
                                    {
                                        let next_kind = if guide_checked {
                                            LayerKind::Guide
                                        } else {
                                            LayerKind::Normal
                                        };
                                        let cmd = UpdateLayerStateCommand::new(
                                            scene_id,
                                            layer.id,
                                            LayerStateChange::Kind(next_kind),
                                        );
                                        let _ = history.execute(Box::new(cmd), project);
                                        ui.close();
                                    }
                                    ui.menu_button(lang.t("Opacity", "Opacidad"), |ui| {
                                        for pct in [25u32, 40, 60, 100] {
                                            let val = pct as f32 / 100.0;
                                            let selected = (layer.opacity - val).abs() < 0.02;
                                            if ui
                                                .selectable_label(selected, format!("{pct}%"))
                                                .clicked()
                                            {
                                                let cmd = UpdateLayerStateCommand::new(
                                                    scene_id,
                                                    layer.id,
                                                    LayerStateChange::Opacity(val),
                                                );
                                                let _ = history.execute(Box::new(cmd), project);
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                ui.menu_button(lang.t("Blend Mode", "Modo de fusión"), |ui| {
                                    for mode in [
                                        BlendMode::Normal,
                                        BlendMode::Multiply,
                                        BlendMode::Screen,
                                        BlendMode::Add,
                                        BlendMode::Overlay,
                                        BlendMode::Darken,
                                        BlendMode::Lighten,
                                    ] {
                                        if ui
                                            .selectable_label(
                                                layer.blend_mode == mode,
                                                format!("{mode:?}"),
                                            )
                                            .clicked()
                                        {
                                            let cmd = UpdateLayerStateCommand::new(
                                                scene_id,
                                                layer.id,
                                                LayerStateChange::BlendMode(mode),
                                            );
                                            let _ = history.execute(Box::new(cmd), project);
                                            ui.close();
                                        }
                                    }
                                });
                                let mut outline_checked = layer.outline_mode;
                                if ui
                                    .checkbox(
                                        &mut outline_checked,
                                        lang.t("Outline Mode", "Modo contorno"),
                                    )
                                    .clicked()
                                {
                                    let cmd = UpdateLayerStateCommand::new(
                                        scene_id,
                                        layer.id,
                                        LayerStateChange::OutlineMode(outline_checked),
                                    );
                                    let _ = history.execute(Box::new(cmd), project);
                                    ui.close();
                                }
                                if layer.total_frames() < total_frames
                                    && ui
                                        .button(lang.t(
                                            "Extend to Scene End",
                                            "Extender a toda la escena",
                                        ))
                                        .clicked()
                                {
                                    let cmd = ExtendLayerToFrameCommand::new(
                                        scene_id,
                                        layer.id,
                                        total_frames,
                                    );
                                    let _ = history.execute(Box::new(cmd), project);
                                    ui.close();
                                }
                                ui.separator();
                                if z_idx + 1 < layers_snapshot.len()
                                    && ui
                                        .button(lang.t("Move Layer Up", "Subir capa"))
                                        .clicked()
                                {
                                    let cmd = ReorderLayerCommand::new(scene_id, z_idx, z_idx + 1);
                                    if history.execute(Box::new(cmd), project).is_ok()
                                        && is_active
                                    {
                                        self.active_layer_idx = z_idx + 1;
                                    }
                                    ui.close();
                                }
                                if z_idx > 0
                                    && ui
                                        .button(lang.t("Move Layer Down", "Bajar capa"))
                                        .clicked()
                                {
                                    let cmd = ReorderLayerCommand::new(scene_id, z_idx, z_idx - 1);
                                    if history.execute(Box::new(cmd), project).is_ok()
                                        && is_active
                                    {
                                        self.active_layer_idx = z_idx - 1;
                                    }
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .button(lang.t(
                                        "Import Background Image...",
                                        "Importar imagen de fondo...",
                                    ))
                                    .clicked()
                                {
                                    actions.request_import_background = true;
                                    ui.close();
                                }
                                if ui
                                    .button(lang.t(
                                        "Import Guide Image...",
                                        "Importar imagen guía...",
                                    ))
                                    .clicked()
                                {
                                    actions.request_import_guide = true;
                                    ui.close();
                                }
                                ui.separator();
                                let lock_txt = if layer.locked {
                                    lang.t("Unlock Layer", "Desbloquear capa")
                                } else {
                                    lang.t("Lock Layer", "Bloquear capa")
                                };
                                if ui.button(lock_txt).clicked() {
                                    let cmd = UpdateLayerStateCommand::new(
                                        scene_id,
                                        layer.id,
                                        LayerStateChange::Locked(!layer.locked),
                                    );
                                    let _ = history.execute(Box::new(cmd), project);
                                    ui.close();
                                }
                                let vis_txt = if layer.visible {
                                    lang.t("Hide Layer", "Ocultar capa")
                                } else {
                                    lang.t("Show Layer", "Mostrar capa")
                                };
                                if ui.button(vis_txt).clicked() {
                                    let cmd = UpdateLayerStateCommand::new(
                                        scene_id,
                                        layer.id,
                                        LayerStateChange::Visible(!layer.visible),
                                    );
                                    let _ = history.execute(Box::new(cmd), project);
                                    ui.close();
                                }
                                if layers_snapshot.len() > 1
                                    && ui
                                        .button(lang.t("Delete Layer", "Eliminar capa"))
                                        .clicked()
                                {
                                    let cmd = RemoveLayerCommand::new(scene_id, layer.id);
                                    let _ = history.execute(Box::new(cmd), project);
                                    ui.close();
                                }
                            });
                            }

                            // Fixed 3-column flat vector icon toggles (Visibility, Lock, Outline).
                            let vis_rect = Rect::from_center_size(
                                pos2(row_icons_left + LAYER_ICON_COL_WIDTH * 0.5, row_rect.center().y),
                                vec2(20.0, 20.0),
                            );
                            let lock_rect = Rect::from_center_size(
                                pos2(row_icons_left + LAYER_ICON_COL_WIDTH * 1.5, row_rect.center().y),
                                vec2(20.0, 20.0),
                            );
                            let out_rect = Rect::from_center_size(
                                pos2(row_icons_left + LAYER_ICON_COL_WIDTH * 2.5, row_rect.center().y),
                                vec2(20.0, 20.0),
                            );

                            let is_visible = layer.visible;
                            if layer_icon_toggle_button(
                                ui,
                                vis_rect,
                                ui.scope_id().with(("layer_vis", layer.id)),
                                tokens,
                                if is_visible {
                                    lang.t("Hide layer", "Ocultar capa")
                                } else {
                                    lang.t("Show layer", "Mostrar capa")
                                },
                                |painter, center, hovered| {
                                    let color = if !is_visible {
                                        tokens.onion_prev
                                    } else if hovered {
                                        tokens.text_primary
                                    } else {
                                        tokens.text_secondary
                                    };
                                    paint_eye_icon(painter, center, color, is_visible);
                                },
                            ) {
                                let cmd = UpdateLayerStateCommand::new(
                                    scene_id,
                                    layer.id,
                                    LayerStateChange::Visible(!is_visible),
                                );
                                let _ = history.execute(Box::new(cmd), project);
                            }

                            let is_locked = layer.locked;
                            if layer_icon_toggle_button(
                                ui,
                                lock_rect,
                                ui.scope_id().with(("layer_lock", layer.id)),
                                tokens,
                                if is_locked {
                                    lang.t("Unlock layer", "Desbloquear capa")
                                } else {
                                    lang.t("Lock layer", "Bloquear capa")
                                },
                                |painter, center, hovered| {
                                    let color = if is_locked {
                                        tokens.accent
                                    } else if hovered {
                                        tokens.text_primary
                                    } else {
                                        tokens.text_muted
                                    };
                                    paint_lock_icon(painter, center, color, is_locked);
                                },
                            ) {
                                let cmd = UpdateLayerStateCommand::new(
                                    scene_id,
                                    layer.id,
                                    LayerStateChange::Locked(!is_locked),
                                );
                                let _ = history.execute(Box::new(cmd), project);
                            }

                            let is_outline = layer.outline_mode;
                            if layer_icon_toggle_button(
                                ui,
                                out_rect,
                                ui.scope_id().with(("layer_outline", layer.id)),
                                tokens,
                                if is_outline {
                                    lang.t("Disable outline mode", "Desactivar modo contorno")
                                } else {
                                    lang.t("Enable outline mode", "Activar modo contorno")
                                },
                                |painter, center, hovered| {
                                    let color = if is_outline {
                                        tokens.tween_accent
                                    } else if hovered {
                                        tokens.text_primary
                                    } else {
                                        tokens.text_muted
                                    };
                                    paint_outline_icon(painter, center, color, is_outline);
                                },
                            ) {
                                let cmd = UpdateLayerStateCommand::new(
                                    scene_id,
                                    layer.id,
                                    LayerStateChange::OutlineMode(!is_outline),
                                );
                                let _ = history.execute(Box::new(cmd), project);
                            }

                            // Row bottom & right hairline dividers.
                            row_painter.line_segment(
                                [row_rect.left_bottom(), row_rect.right_bottom()],
                                Stroke::new(1.0, divider),
                            );
                            row_painter.line_segment(
                                [row_rect.right_top(), row_rect.right_bottom()],
                                Stroke::new(1.0, divider),
                            );
                        }
                    });

                    // Right side: Horizontal scrollable frame ruler + grid + playhead.
                    egui::ScrollArea::horizontal()
                        .id_salt("timeline_horizontal_scroll")
                        .show(ui, |ui| {
                            let grid_w = grid_frames as f32 * FRAME_CELL_WIDTH;
                            let total_h =
                                RULER_HEIGHT + layers_snapshot.len() as f32 * LAYER_ROW_HEIGHT;
                            let (grid_rect, grid_resp) =
                                ui.allocate_exact_size(vec2(grid_w, total_h), Sense::click_and_drag());

                            let painter = ui.painter_at(grid_rect);
                            painter.rect_filled(grid_rect, CornerRadius::ZERO, tokens.bg_canvas);

                            // Ruler background & tick marks.
                            let ruler_rect = Rect::from_min_size(
                                grid_rect.min,
                                vec2(grid_w, RULER_HEIGHT),
                            );
                            painter.rect_filled(ruler_rect, CornerRadius::ZERO, tokens.bg_panel);
                            for f in 0..grid_frames {
                                let x = grid_rect.min.x + f as f32 * FRAME_CELL_WIDTH;
                                let is_major = f == 0 || (f + 1) % 5 == 0;
                                if is_major {
                                    painter.text(
                                        pos2(x + 3.0, ruler_rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        format!("{}", f + 1),
                                        egui::FontId::monospace(10.0),
                                        tokens.text_muted,
                                    );
                                }
                                painter.line_segment(
                                    [
                                        pos2(x, ruler_rect.bottom() - if is_major { 6.0 } else { 3.0 }),
                                        pos2(x, ruler_rect.bottom()),
                                    ],
                                    Stroke::new(1.0, divider),
                                );
                            }

                            // Handle playhead scrub / cell click.
                            if (grid_resp.clicked() || grid_resp.dragged())
                                && let Some(pos) = grid_resp.interact_pointer_pos()
                            {
                                let rel_x = (pos.x - grid_rect.min.x).max(0.0);
                                let target_frame =
                                    ((rel_x / FRAME_CELL_WIDTH).floor() as u32).min(grid_frames - 1);
                                if target_frame != *current_frame {
                                    *current_frame = target_frame;
                                    actions.scrub_to_frame = Some(target_frame);
                                }

                                let rel_y = pos.y - (grid_rect.min.y + RULER_HEIGHT);
                                if rel_y >= 0.0 && !layers_snapshot.is_empty() {
                                    let rev_row = (rel_y / LAYER_ROW_HEIGHT).floor() as usize;
                                    if rev_row < layers_snapshot.len() {
                                        self.active_layer_idx = layers_snapshot.len() - 1 - rev_row;
                                    }
                                }
                            }

                            // Draw layer rows (inverted Z-order: foreground len-1 at top).
                            for (ui_row, (z_idx, layer)) in
                                layers_snapshot.iter().enumerate().rev().enumerate()
                            {
                                let row_y = grid_rect.min.y
                                    + RULER_HEIGHT
                                    + ui_row as f32 * LAYER_ROW_HEIGHT;
                                let row_rect = Rect::from_min_size(
                                    pos2(grid_rect.min.x, row_y),
                                    vec2(grid_w, LAYER_ROW_HEIGHT),
                                );
                                if z_idx == self.active_layer_idx {
                                    painter.rect_filled(
                                        row_rect,
                                        CornerRadius::ZERO,
                                        Color32::from_rgba_unmultiplied(
                                            tokens.bg_elevated.r(),
                                            tokens.bg_elevated.g(),
                                            tokens.bg_elevated.b(),
                                            110,
                                        ),
                                    );
                                }

                                // Subtle vertical cell lines.
                                for f in 0..grid_frames {
                                    let x = grid_rect.min.x + f as f32 * FRAME_CELL_WIDTH;
                                    painter.line_segment(
                                        [pos2(x, row_rect.top()), pos2(x, row_rect.bottom())],
                                        Stroke::new(1.0, divider),
                                    );
                                }
                                painter.line_segment(
                                    [row_rect.left_bottom(), row_rect.right_bottom()],
                                    Stroke::new(1.0, divider),
                                );

                                // Render each keyframe span.
                                for (&start, kf) in &layer.keyframes {
                                    let x0 = grid_rect.min.x + start as f32 * FRAME_CELL_WIDTH;
                                    let x1 = grid_rect.min.x
                                        + (start + kf.duration) as f32 * FRAME_CELL_WIDTH;
                                    let span_rect = Rect::from_min_max(
                                        pos2(x0 + 1.0, row_rect.top() + 2.0),
                                        pos2(x1 - 1.0, row_rect.bottom() - 2.0),
                                    );

                                    if kf.tween.is_some() {
                                        painter.rect_filled(
                                            span_rect,
                                            CornerRadius::same(3),
                                            tokens.tween_band_fill(),
                                        );
                                        let mid_y = span_rect.center().y;
                                        painter.line_segment(
                                            [pos2(x0 + 9.0, mid_y), pos2(x1 - 5.0, mid_y)],
                                            Stroke::new(1.5, tokens.tween_accent),
                                        );
                                    } else {
                                        painter.rect_filled(
                                            span_rect,
                                            CornerRadius::same(3),
                                            tokens.bg_elevated,
                                        );
                                    }
                                    painter.rect_stroke(
                                        span_rect,
                                        CornerRadius::same(3),
                                        Stroke::new(1.0, divider),
                                        StrokeKind::Inside,
                                    );

                                    // Keyframe dot (● filled vs ○ blank).
                                    let dot_pos =
                                        pos2(x0 + FRAME_CELL_WIDTH * 0.5, span_rect.center().y);
                                    if kf.content.is_empty() {
                                        painter.circle_stroke(
                                            dot_pos,
                                            3.5,
                                            Stroke::new(1.4, tokens.text_secondary),
                                        );
                                    } else {
                                        painter.circle_filled(dot_pos, 3.8, tokens.text_primary);
                                    }

                                    // Audio waveform rendering (#4DB6AC) inside Audio layers.
                                    if let KeyframeContent::Audio(audio_kf) = &kf.content {
                                        for clip in &audio_kf.clips {
                                            if let Some(peaks) = waveforms.get(&clip.asset_id) {
                                                let bins = (span_rect.width() as usize).clamp(4, 512);
                                                let span_samples = fps
                                                    .frame_to_sample(kf.duration, sample_rate)
                                                    .max(1);
                                                let s0 = clip.trim_start_samples;
                                                let s1 = (s0 + span_samples).min(peaks.total_frames);
                                                let buckets = peaks.query_range(s0, s1, bins);
                                                let mid_y = span_rect.center().y;
                                                let half_h = span_rect.height() * 0.44;
                                                for (i, b) in buckets.iter().enumerate() {
                                                    let bx = span_rect.left()
                                                        + (i as f32 / buckets.len().max(1) as f32)
                                                            * span_rect.width();
                                                    let y_top = mid_y - b.max.abs().min(1.0) * half_h;
                                                    let y_bot = mid_y + b.min.abs().min(1.0) * half_h;
                                                    painter.line_segment(
                                                        [pos2(bx, y_top), pos2(bx, y_bot.max(y_top + 1.0))],
                                                        Stroke::new(1.0, tokens.audio_wave),
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            // Context menu on the frame grid.
                            grid_resp.context_menu(|ui| {
                                if let Some(layer_id) =
                                    active_layer_id(project, scene_idx, self.active_layer_idx)
                                {
                                    if ui.button(lang.t("Insert Frame (F5)", "Insertar Fotograma (F5)")).clicked() {
                                        let _ = history.execute(
                                            Box::new(InsertFrameCommand::new(
                                                scene_id,
                                                layer_id,
                                                *current_frame,
                                            )),
                                            project,
                                        );
                                        ui.close();
                                    }
                                    if ui.button(lang.t("Remove Frame (Shift+F5)", "Quitar Fotograma (Shift+F5)")).clicked() {
                                        let _ = history.execute(
                                            Box::new(RemoveFrameCommand::new(
                                                scene_id,
                                                layer_id,
                                                *current_frame,
                                            )),
                                            project,
                                        );
                                        ui.close();
                                    }
                                    if ui.button(lang.t("Insert Keyframe (F6)", "Insertar Clave (F6)")).clicked() {
                                        let _ = history.execute(
                                            Box::new(InsertKeyframeCommand::new(
                                                scene_id,
                                                layer_id,
                                                *current_frame,
                                            )),
                                            project,
                                        );
                                        ui.close();
                                    }
                                    if ui.button(lang.t("Insert Blank Keyframe (F7)", "Insertar Clave Vacío (F7)")).clicked() {
                                        let _ = history.execute(
                                            Box::new(InsertBlankKeyframeCommand::new(
                                                scene_id,
                                                layer_id,
                                                *current_frame,
                                            )),
                                            project,
                                        );
                                        ui.close();
                                    }
                                    let has_tween = project.scenes[scene_idx]
                                        .timeline
                                        .layers
                                        .get(self.active_layer_idx)
                                        .and_then(|l| l.keyframe_at(*current_frame))
                                        .is_some_and(|(_, kf)| kf.tween.is_some());
                                    let tween_label = if has_tween {
                                        lang.t("Remove Classic Tween", "Quitar Classic Tween")
                                    } else {
                                        lang.t("Create Classic Tween", "Crear Classic Tween")
                                    };
                                    if ui.button(tween_label).clicked() {
                                        let next = (!has_tween).then(TweenConfig::ease_in_out);
                                        let _ = history.execute(
                                            Box::new(SetTweenCommand::new(
                                                scene_id,
                                                layer_id,
                                                *current_frame,
                                                next,
                                            )),
                                            project,
                                        );
                                        ui.close();
                                    }
                                }
                            });

                            // Playhead vertical line + cap (#E5904D).
                            let ph_x = grid_rect.min.x
                                + (*current_frame as f32 + 0.5) * FRAME_CELL_WIDTH;
                            let cap_rect = Rect::from_center_size(
                                pos2(ph_x, ruler_rect.center().y),
                                vec2(10.0, 14.0),
                            );
                            painter.rect_filled(cap_rect, CornerRadius::same(2), tokens.accent);
                            painter.line_segment(
                                [pos2(ph_x, ruler_rect.bottom()), pos2(ph_x, grid_rect.bottom())],
                                Stroke::new(1.8, tokens.accent),
                            );
                        });
                });
            });

        actions
    }
}

fn active_layer_id(
    project: &Project,
    scene_idx: usize,
    layer_idx: usize,
) -> Option<celaryr_model::LayerId> {
    project
        .scenes
        .get(scene_idx)?
        .timeline
        .layers
        .get(layer_idx)
        .map(|l| l.id)
}

fn blend_short(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "N",
        BlendMode::Multiply => "Mul",
        BlendMode::Screen => "Scr",
        BlendMode::Add => "Add",
        BlendMode::Overlay => "Ovl",
        BlendMode::Darken => "Drk",
        BlendMode::Lighten => "Lgt",
    }
}

fn layer_icon_toggle_button(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    tokens: &ThemeTokens,
    tooltip: &str,
    paint_icon: impl FnOnce(&egui::Painter, egui::Pos2, bool),
) -> bool {
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip);
    let painter = ui.painter_at(rect);
    if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(4), tokens.bg_hover);
    }
    paint_icon(&painter, rect.center(), resp.hovered());
    resp.clicked()
}

fn truncate_text_to_width(
    painter: &egui::Painter,
    text: &str,
    font: &egui::FontId,
    max_width: f32,
) -> String {
    if max_width <= 4.0 {
        return String::new();
    }
    if painter
        .layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE)
        .size()
        .x
        <= max_width
    {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    let mut best = 0usize;
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push('…');
        let w = painter
            .layout_no_wrap(candidate, font.clone(), Color32::WHITE)
            .size()
            .x;
        if w <= max_width {
            best = mid;
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    if best == 0 {
        "…".to_string()
    } else {
        let mut out: String = chars[..best].iter().collect();
        out.push('…');
        out
    }
}
