//! Interactive Stage viewport embedded in the central `egui_dock` tab.
//!
//! Renders `EvaluatedScene` + `OnionSkinGhost`s via `celari-render` (`GpuRenderer` wgpu texture
//! when available, falling back automatically to `CpuRenderer` + `egui::TextureHandle`) and
//! overlays crisp Stage bounds, selection handles, Free Transform pivot, and live stroke previews.

use std::collections::HashMap;

use celari_model::CommandHistory;
use celari_model::elements::{DisplayElement, PathElement};
use celari_model::eval_types::OnionSkinConfig;
use celari_model::ids::{BitmapAssetId, SymbolId};
use celari_model::project::{ColorRef, ColorRgba8, Project};
use celari_render::{CpuRenderer, GpuRenderer, StageRenderOptions, unpremultiply_rgba8};
use celari_timeline::{evaluate_onion_skin, evaluate_scene};
use egui::epaint::StrokeKind;
use egui::{Color32, ColorImage, CornerRadius, CursorIcon, Pos2, Rect, Sense, Stroke, TextureOptions, Ui, pos2, vec2};
use kurbo::Point;
use peniko::ImageData;

use crate::app::{DEFAULT_JOIN_TOLERANCE_WORLD, can_join_selection, selection_arrange_bounds};
use crate::coords::StageViewportTransform;
use crate::i18n::Language;
use crate::shortcuts::ToolKind;
use crate::theme::ThemeTokens;
use crate::tools::{SelectedSegmentRef, ToolController, flatten_bezpath_for_preview};

/// Context-menu action triggered by right-clicking on the Stage canvas.
#[derive(Debug, Clone)]
pub enum StageContextAction {
    ConvertToSymbol,
    DuplicateSelection,
    BreakApartSymbol,
    JoinPaths,
    DeleteSelection,
    FillSelectionWithCurrentColor,
    ClearSelectionFill,
    StrokeSelectionWithCurrentColor,
    ClearSelectionStroke,
    SetSegmentStrokeColor {
        target: SelectedSegmentRef,
        color: ColorRef,
    },
    ResetSegmentStrokeColor {
        target: SelectedSegmentRef,
    },
    CloseSelectedPaths,
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
    SelectTool(ToolKind),
    InstantiateSymbolAt { symbol_id: SymbolId, world_pos: Point },
    InsertKeyframe,
    InsertBlankKeyframe,
    ToggleOnionSkin,
    ImportBackgroundImage,
    ImportGuideImage,
    OpenDocumentSettings,
}

/// Output of `StageViewport::show`.
#[derive(Debug, Default)]
pub struct StageShowResult {
    pub modified: bool,
    pub context_action: Option<StageContextAction>,
    pub dropped_library_at: Option<Point>,
}

enum ViewportBackend {
    Gpu {
        renderer: GpuRenderer,
        device: wgpu::Device,
        render_state_renderer: std::sync::Arc<egui::epaint::mutex::RwLock<egui_wgpu::Renderer>>,
        wgpu_texture: wgpu::Texture,
        wgpu_view: wgpu::TextureView,
        tex_id: egui::TextureId,
        width: u32,
        height: u32,
    },
    Cpu {
        renderer: CpuRenderer,
        tex_handle: Option<egui::TextureHandle>,
    },
}

/// Interactive Stage viewport state and renderer backend.
pub struct StageViewport {
    pub coords: StageViewportTransform,
    pub has_fitted_initially: bool,
    pub clip_to_stage: bool,
    pub show_guides: bool,
    context_menu_world_pt: Point,
    context_menu_segment: Option<SelectedSegmentRef>,
    backend: ViewportBackend,
}

impl StageViewport {
    /// Initializes the viewport with `GpuRenderer` if `egui_wgpu::RenderState` is available,
    /// falling back gracefully to `CpuRenderer` in headless or software environments.
    pub fn new(
        wgpu_state: Option<&egui_wgpu::RenderState>,
        stage_width: u32,
        stage_height: u32,
    ) -> Self {
        let coords = StageViewportTransform::new(stage_width, stage_height);

        if let Some(rs) = wgpu_state {
            match GpuRenderer::new_from_wgpu(rs.device.clone(), rs.queue.clone(), 64, 64) {
                Ok(renderer) => {
                    let init_w = 256u32;
                    let init_h = 256u32;
                    let (wgpu_texture, wgpu_view) =
                        create_viewport_wgpu_texture(&rs.device, init_w, init_h);
                    let tex_id = rs.renderer.write().register_native_texture(
                        &rs.device,
                        &wgpu_view,
                        wgpu::FilterMode::Linear,
                    );
                    return Self {
                        coords,
                        has_fitted_initially: false,
                        clip_to_stage: false,
                        show_guides: true,
                        context_menu_world_pt: Point::new(
                            f64::from(stage_width) * 0.5,
                            f64::from(stage_height) * 0.5,
                        ),
                        context_menu_segment: None,
                        backend: ViewportBackend::Gpu {
                            renderer,
                            device: rs.device.clone(),
                            render_state_renderer: rs.renderer.clone(),
                            wgpu_texture,
                            wgpu_view,
                            tex_id,
                            width: init_w,
                            height: init_h,
                        },
                    };
                }
                Err(err) => {
                    tracing::warn!("GPU viewport unavailable ({err}); falling back to CpuRenderer");
                }
            }
        }

        let cpu = CpuRenderer::new(64, 64).expect("64x64 CpuRenderer allocation cannot fail");
        Self {
            coords,
            has_fitted_initially: false,
            clip_to_stage: false,
            show_guides: true,
            context_menu_world_pt: Point::new(
                f64::from(stage_width) * 0.5,
                f64::from(stage_height) * 0.5,
            ),
            context_menu_segment: None,
            backend: ViewportBackend::Cpu {
                renderer: cpu,
                tex_handle: None,
            },
        }
    }

    pub fn is_gpu_active(&self) -> bool {
        matches!(self.backend, ViewportBackend::Gpu { .. })
    }

    /// Renders the Stage, handles zoom/pan & pointer tool input, and paints crisp UI overlays.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        tokens: &ThemeTokens,
        lang: Language,
        project: &mut Project,
        history: &mut CommandHistory,
        tools: &mut ToolController,
        bitmaps: &HashMap<BitmapAssetId, ImageData>,
        scene_idx: usize,
        active_layer_idx: usize,
        current_frame: u32,
        onion_skin: &OnionSkinConfig,
        space_pan_held: bool,
        is_playing: bool,
        library_drag_active: bool,
    ) -> StageShowResult {
        let mut modified = false;
        let mut context_action: Option<StageContextAction> = None;
        let mut dropped_library_at: Option<Point> = None;
        let avail_rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(avail_rect, Sense::click_and_drag());
        let rect = response.rect;

        self.coords.update_metrics(
            rect,
            ui.ctx().pixels_per_point(),
            project.settings.width,
            project.settings.height,
        );

        if !self.has_fitted_initially && rect.width() > 32.0 && rect.height() > 32.0 {
            self.coords.fit_stage(28.0);
            self.has_fitted_initially = true;
        }

        // Handle smooth cursor-centered zoom (scroll wheel / pinch).
        let hovered_pos = ui.input(|i| i.pointer.hover_pos());
        if response.hovered() {
            let (scroll_y, zoom_delta) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            if (zoom_delta - 1.0).abs() > 1e-4
                && let Some(cursor) = hovered_pos
            {
                self.coords.zoom_at_screen_pos(f64::from(zoom_delta), cursor);
            } else if scroll_y.abs() > 0.1
                && let Some(cursor) = hovered_pos
            {
                let factor = (1.0 + f64::from(scroll_y) * 0.0018).clamp(0.75, 1.35);
                self.coords.zoom_at_screen_pos(factor, cursor);
            }
        }

        // Handle Pan via Space + drag or Middle Mouse Button drag (Audit C-03).
        let middle_down = ui.input(|i| i.pointer.middle_down());
        let panning = space_pan_held || middle_down;
        if panning && response.hovered() {
            ui.ctx().set_cursor_icon(if response.dragged() {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        } else if !is_playing
            && response.hovered()
            && tools.active_tool == ToolKind::Subselection
            && tools.hovered_edge.is_some()
        {
            ui.ctx().set_cursor_icon(if tools.is_dragging() {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }

        let mut suppress_context_menu = false;
        if panning && response.dragged() {
            self.coords.pan_by_screen_delta(response.drag_delta());
        } else if library_drag_active {
            if let Some(pos) = ui.input(|i| i.pointer.latest_pos())
                && rect.contains(pos)
                && ui.input(|i| i.pointer.primary_released() || !i.pointer.primary_down())
            {
                dropped_library_at = Some(self.coords.screen_to_stage(pos));
            }
        } else if !is_playing && !panning {
            let shift = ui.input(|i| i.modifiers.shift);
            let now_secs = ui.input(|i| i.time);
            let tol = self.coords.screen_tolerance_to_stage(8.0);

            if tools.has_active_polyline() {
                if let Some(pos) = hovered_pos
                    && rect.contains(pos)
                {
                    tools.update_polyline_cursor(self.coords.screen_to_stage(pos), shift, tol);
                }
                if !ui.ctx().egui_wants_keyboard_input()
                    && ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    tools.cancel_polyline();
                }
            }

            let primary_pressed_on_stage =
                response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
            if primary_pressed_on_stage
                || (response.drag_started_by(egui::PointerButton::Primary)
                    && !tools.is_dragging()
                    && !tools.has_active_polyline())
            {
                if let Some(pos) = response.interact_pointer_pos().or(hovered_pos)
                    && rect.contains(pos)
                {
                    let world_pt = self.coords.screen_to_stage(pos);
                    modified |= tools.on_pointer_down(
                        world_pt,
                        shift,
                        tol,
                        project,
                        history,
                        scene_idx,
                        active_layer_idx,
                        current_frame,
                        now_secs,
                    );
                }
            }

            if response.dragged_by(egui::PointerButton::Primary)
                && let Some(pos) = response.interact_pointer_pos().or(hovered_pos)
            {
                let world_pt = self.coords.screen_to_stage(pos);
                tools.on_pointer_drag(
                    world_pt,
                    shift,
                    project,
                    scene_idx,
                    active_layer_idx,
                    current_frame,
                    now_secs,
                );
            }

            if response.drag_stopped_by(egui::PointerButton::Primary)
                || (tools.is_dragging() && ui.input(|i| i.pointer.primary_released()))
            {
                match tools.on_pointer_up(
                    shift,
                    project,
                    history,
                    scene_idx,
                    active_layer_idx,
                    current_frame,
                ) {
                    Ok(changed) => modified |= changed,
                    Err(err) => tracing::warn!("tool command failed: {err}"),
                }
            }

            if response.hovered()
                && !tools.is_dragging()
                && let Some(pos) = hovered_pos
            {
                let world_pt = self.coords.screen_to_stage(pos);
                tools.on_hover(world_pt, tol, project, scene_idx, active_layer_idx, current_frame);
            }

            // Right-click finishes an active polyline, or selects hovered element for context menu.
            if ui.input(|i| i.pointer.secondary_pressed())
                && let Some(pos) = hovered_pos
                && rect.contains(pos)
            {
                if tools.has_active_polyline() {
                    suppress_context_menu = true;
                    if tools.active_polyline_vertex_count() >= 2 {
                        match tools.finish_polyline(
                            false,
                            project,
                            history,
                            scene_idx,
                            active_layer_idx,
                            current_frame,
                        ) {
                            Ok(changed) => modified |= changed,
                            Err(err) => tracing::warn!("finish polyline failed: {err}"),
                        }
                    } else {
                        tools.cancel_polyline();
                    }
                } else {
                    let world_pt = self.coords.screen_to_stage(pos);
                    self.context_menu_world_pt = world_pt;
                    self.context_menu_segment = tools.hit_test_edge_at(
                        world_pt,
                        tol,
                        project,
                        scene_idx,
                        active_layer_idx,
                        current_frame,
                    );
                    if let Some(hit_id) =
                        tools.hit_test_at(world_pt, tol, project, scene_idx, active_layer_idx, current_frame)
                    {
                        if !tools.selected_ids.contains(&hit_id) {
                            tools.select_only(hit_id);
                        }
                        if tools.active_tool == ToolKind::Subselection
                            && self.context_menu_segment.is_some_and(|s| s.group_id == hit_id)
                        {
                            tools.selected_segment = self.context_menu_segment;
                        }
                    } else {
                        self.context_menu_segment = None;
                        tools.clear_selection();
                    }
                }
            }
        }

        // Context-aware right-click menu on the Stage canvas.
        let ctx_world_pt = self.context_menu_world_pt;
        let ctx_segment = self.context_menu_segment.or(tools.selected_segment);
        if !suppress_context_menu {
        response.context_menu(|ui| {
            ui.set_min_width(210.0);
            let active_els = project
                .scenes
                .get(scene_idx)
                .and_then(|s| s.timeline.layers.get(active_layer_idx))
                .and_then(|l| l.keyframe_at(current_frame))
                .and_then(|(_, kf)| kf.content.as_vector());

            let has_selection = !tools.selected_ids.is_empty();
            if has_selection {
                let mut has_vector = false;
                let mut has_open_vector = false;
                let mut has_symbol = false;
                if let Some(els) = active_els {
                    for el in els {
                        if !tools.selected_ids.contains(&el.id()) {
                            continue;
                        }
                        match el {
                            DisplayElement::VectorObject(g) => {
                                has_vector = true;
                                if g.shapes.iter().any(|s| {
                                    s.path.elements.len() >= 3
                                        && !s
                                            .path
                                            .elements
                                            .iter()
                                            .any(|e| matches!(e, PathElement::ClosePath))
                                }) {
                                    has_open_vector = true;
                                }
                            }
                            DisplayElement::SymbolInstance(_) => {
                                has_symbol = true;
                            }
                            _ => {}
                        }
                    }
                }

                if ui
                    .add(egui::Button::new(lang.t("Convert to Symbol...", "Convertir en Símbolo...")).shortcut_text("F8"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::ConvertToSymbol);
                    ui.close();
                }
                if ui
                    .add(egui::Button::new(lang.t("Duplicate", "Duplicar")).shortcut_text("Ctrl+D"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::DuplicateSelection);
                    ui.close();
                }
                if has_symbol
                    && ui
                        .add(egui::Button::new(lang.t("Break Apart Symbol", "Romper símbolo")).shortcut_text("Ctrl+B"))
                        .clicked()
                {
                    context_action = Some(StageContextAction::BreakApartSymbol);
                    ui.close();
                }

                if has_vector {
                    ui.separator();
                    if ui.button(lang.t("Fill with current color", "Rellenar con color actual")).clicked() {
                        context_action = Some(StageContextAction::FillSelectionWithCurrentColor);
                        ui.close();
                    }
                    if ui.button(lang.t("Remove fill", "Quitar relleno")).clicked() {
                        context_action = Some(StageContextAction::ClearSelectionFill);
                        ui.close();
                    }
                    if ui.button(lang.t("Apply current stroke color", "Aplicar color de trazo actual")).clicked() {
                        context_action = Some(StageContextAction::StrokeSelectionWithCurrentColor);
                        ui.close();
                    }
                    if ui.button(lang.t("Remove stroke", "Quitar trazo")).clicked() {
                        context_action = Some(StageContextAction::ClearSelectionStroke);
                        ui.close();
                    }
                    if let Some(seg_ref) = ctx_segment
                        && tools.selected_ids.contains(&seg_ref.group_id)
                    {
                        let seg_is_overridden = active_els
                            .and_then(|els| {
                                els.iter().find_map(|e| match e {
                                    DisplayElement::VectorObject(g) if g.id == seg_ref.group_id => {
                                        g.shapes
                                            .iter()
                                            .find(|s| s.id == seg_ref.shape_id)
                                            .and_then(|s| s.stroke.as_ref())
                                            .map(|st| st.segment_colors.contains_key(&seg_ref.segment_index))
                                    }
                                    _ => None,
                                })
                            })
                            .unwrap_or(false);
                        let seg_num = seg_ref.segment_index + 1;
                        ui.separator();
                        let apply_lbl = match lang {
                            Language::English => format!("Segment #{seg_num}: apply current stroke color"),
                            Language::Spanish => format!("Segmento #{seg_num}: color de trazo actual"),
                        };
                        if ui.button(apply_lbl).clicked() {
                            context_action = Some(StageContextAction::SetSegmentStrokeColor {
                                target: seg_ref,
                                color: tools.settings.stroke_color,
                            });
                            ui.close();
                        }
                        let transp_lbl = match lang {
                            Language::English => format!("Segment #{seg_num}: make transparent"),
                            Language::Spanish => format!("Segmento #{seg_num}: hacer transparente"),
                        };
                        if ui.button(transp_lbl).clicked() {
                            context_action = Some(StageContextAction::SetSegmentStrokeColor {
                                target: seg_ref,
                                color: ColorRef::Literal(ColorRgba8::TRANSPARENT),
                            });
                            ui.close();
                        }
                        if seg_is_overridden {
                            let reset_lbl = match lang {
                                Language::English => format!("Segment #{seg_num}: reset to base color"),
                                Language::Spanish => format!("Segmento #{seg_num}: restablecer al color base"),
                            };
                            if ui.button(reset_lbl).clicked() {
                                context_action = Some(StageContextAction::ResetSegmentStrokeColor {
                                    target: seg_ref,
                                });
                                ui.close();
                            }
                        }
                    }
                    if has_open_vector && ui.button(lang.t("Close shape", "Cerrar forma")).clicked() {
                        context_action = Some(StageContextAction::CloseSelectedPaths);
                        ui.close();
                    }
                    let layer_locked = project
                        .scenes
                        .get(scene_idx)
                        .and_then(|s| s.timeline.layers.get(active_layer_idx))
                        .is_some_and(|l| l.locked);
                    let can_join = !layer_locked
                        && active_els.is_some_and(|els| {
                            can_join_selection(
                                els,
                                &tools.selected_ids,
                                DEFAULT_JOIN_TOLERANCE_WORLD,
                            )
                        });
                    if can_join
                        && ui
                            .add(
                                egui::Button::new(lang.t(
                                    "Join Paths / Merge Vertices",
                                    "Unir trazos (fusionar vértices)",
                                ))
                                .shortcut_text("Ctrl+Shift+J"),
                            )
                            .clicked()
                    {
                        context_action = Some(StageContextAction::JoinPaths);
                        ui.close();
                    }
                }

                let (can_fwd, can_bwd) = project
                    .scenes
                    .get(scene_idx)
                    .and_then(|s| s.timeline.layers.get(active_layer_idx))
                    .filter(|l| !l.locked)
                    .and_then(|_| active_els)
                    .map(|els| selection_arrange_bounds(els, &tools.selected_ids))
                    .unwrap_or((false, false));
                ui.separator();
                ui.menu_button(lang.t("Arrange", "Ordenar"), |ui| {
                    ui.set_min_width(210.0);
                    if ui
                        .add_enabled(
                            can_fwd,
                            egui::Button::new(lang.t("Bring to Front", "Traer al frente"))
                                .shortcut_text("Ctrl+Shift+↑"),
                        )
                        .clicked()
                    {
                        context_action = Some(StageContextAction::BringToFront);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            can_fwd,
                            egui::Button::new(lang.t("Bring Forward", "Traer adelante"))
                                .shortcut_text("Ctrl+↑"),
                        )
                        .clicked()
                    {
                        context_action = Some(StageContextAction::BringForward);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            can_bwd,
                            egui::Button::new(lang.t("Send Backward", "Enviar atrás"))
                                .shortcut_text("Ctrl+↓"),
                        )
                        .clicked()
                    {
                        context_action = Some(StageContextAction::SendBackward);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            can_bwd,
                            egui::Button::new(lang.t("Send to Back", "Enviar al fondo"))
                                .shortcut_text("Ctrl+Shift+↓"),
                        )
                        .clicked()
                    {
                        context_action = Some(StageContextAction::SendToBack);
                        ui.close();
                    }
                });
                if ui
                    .add(egui::Button::new(lang.t("Free Transform", "Transformación Libre")).shortcut_text("Q"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::SelectTool(ToolKind::FreeTransform));
                    ui.close();
                }
                if has_vector
                    && ui
                        .add(egui::Button::new(lang.t("Edit Bézier Nodes", "Editar nodos Bézier")).shortcut_text("A"))
                        .clicked()
                {
                    context_action = Some(StageContextAction::SelectTool(ToolKind::Subselection));
                    ui.close();
                }

                ui.separator();
                if ui
                    .add(egui::Button::new(lang.t("Delete", "Eliminar")).shortcut_text(lang.t("Del", "Supr")))
                    .clicked()
                {
                    context_action = Some(StageContextAction::DeleteSelection);
                    ui.close();
                }
            } else {
                // Empty canvas context menu
                let mut syms: Vec<(SymbolId, String)> = project
                    .library
                    .symbols
                    .values()
                    .map(|s| (s.id, s.name.clone()))
                    .collect();
                syms.sort_by(|a, b| a.1.cmp(&b.1));
                if !syms.is_empty() {
                    ui.menu_button(lang.t("Instantiate symbol here", "Instanciar símbolo aquí"), |ui| {
                        for (sym_id, name) in syms {
                            if ui.button(&name).clicked() {
                                context_action = Some(StageContextAction::InstantiateSymbolAt {
                                    symbol_id: sym_id,
                                    world_pos: ctx_world_pt,
                                });
                                ui.close();
                            }
                        }
                    });
                    ui.separator();
                }

                if active_els.is_some_and(|els| !els.is_empty())
                    && ui.button(lang.t("Select All", "Seleccionar todo")).clicked()
                {
                    tools.select_all(project, scene_idx, active_layer_idx, current_frame);
                    ui.close();
                }
                if ui
                    .add(egui::Button::new(lang.t("Insert Keyframe", "Insertar fotograma clave")).shortcut_text("F6"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::InsertKeyframe);
                    ui.close();
                }
                if ui
                    .add(egui::Button::new(lang.t("Insert Blank Keyframe", "Insertar fotograma clave vacío")).shortcut_text("F7"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::InsertBlankKeyframe);
                    ui.close();
                }
                ui.separator();
                if ui.button(lang.t("Fit Stage", "Ajustar escenario")).clicked() {
                    self.coords.fit_stage(28.0);
                    ui.close();
                }
                if ui.button(lang.t("Zoom to 100%", "Zoom al 100%")).clicked() {
                    self.coords.reset_100();
                    ui.close();
                }
                if ui
                    .add(egui::Button::new(lang.t("Toggle Onion Skin", "Alternar Papel Cebolla")).shortcut_text("Alt+O"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::ToggleOnionSkin);
                    ui.close();
                }
                ui.checkbox(
                    &mut self.show_guides,
                    lang.t("Show Guide Layers", "Mostrar capas guía"),
                );
                ui.separator();
                if ui
                    .button(lang.t("Import Background Image...", "Importar imagen de fondo..."))
                    .clicked()
                {
                    context_action = Some(StageContextAction::ImportBackgroundImage);
                    ui.close();
                }
                if ui
                    .button(lang.t("Import Guide Image...", "Importar imagen guía..."))
                    .clicked()
                {
                    context_action = Some(StageContextAction::ImportGuideImage);
                    ui.close();
                }
                ui.separator();
                if ui
                    .add(egui::Button::new(lang.t("Document Properties...", "Propiedades del documento...")).shortcut_text("Ctrl+J"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::OpenDocumentSettings);
                    ui.close();
                }
            }
        });
        }

        // Render EvaluatedScene + OnionSkinGhosts into GPU or CPU viewport texture.
        let tex_id = self.render_scene_texture(
            ui.ctx(),
            tokens,
            project,
            bitmaps,
            scene_idx,
            current_frame,
            onion_skin,
        );

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, tokens.bg_canvas);

        let stage_rect = self.coords.stage_bounds_screen_rect();
        if project.settings.background_color.a < 255 {
            paint_transparency_checkerboard(&painter, stage_rect.intersect(rect));
        }

        if let Some(tid) = tex_id {
            painter.image(
                tid,
                rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        // Crisp 1px stage bounds & tool overlays drawn in logical screen space.
        painter.rect_stroke(
            stage_rect,
            CornerRadius::ZERO,
            Stroke::new(1.0, tokens.text_muted),
            StrokeKind::Outside,
        );

        self.paint_tool_overlays(&painter, tokens, tools, project, scene_idx, active_layer_idx, current_frame);

        if library_drag_active
            && let Some(pos) = ui.input(|i| i.pointer.latest_pos())
            && rect.contains(pos)
        {
            painter.rect_stroke(
                rect.shrink(1.0),
                CornerRadius::ZERO,
                Stroke::new(2.0, tokens.accent),
                StrokeKind::Inside,
            );
            painter.line_segment(
                [pos2(pos.x - 10.0, pos.y), pos2(pos.x + 10.0, pos.y)],
                Stroke::new(1.5, tokens.accent),
            );
            painter.line_segment(
                [pos2(pos.x, pos.y - 10.0), pos2(pos.x, pos.y + 10.0)],
                Stroke::new(1.5, tokens.accent),
            );
        }

        StageShowResult {
            modified,
            context_action,
            dropped_library_at,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_scene_texture(
        &mut self,
        ctx: &egui::Context,
        tokens: &ThemeTokens,
        project: &Project,
        bitmaps: &HashMap<BitmapAssetId, ImageData>,
        scene_idx: usize,
        current_frame: u32,
        onion_skin: &OnionSkinConfig,
    ) -> Option<egui::TextureId> {
        let [phys_w, phys_h] = self.coords.viewport_physical_size();
        let mut eval_scene = match evaluate_scene(project, scene_idx, current_frame) {
            Ok(scene) => scene,
            Err(err) => {
                tracing::warn!("evaluate_scene failed: {err}");
                return None;
            }
        };

        let ghosts = if onion_skin.enabled {
            evaluate_onion_skin(project, scene_idx, current_frame, onion_skin).unwrap_or_default()
        } else {
            Vec::new()
        };

        let viewport_affine = self.coords.stage_to_viewport_physical_affine();
        eval_scene.camera_transform = viewport_affine * eval_scene.camera_transform;

        let mut options = StageRenderOptions::editor_default();
        options.target_width = Some(phys_w);
        options.target_height = Some(phys_h);
        options.clip_to_stage = self.clip_to_stage;
        options.include_guides = self.show_guides;
        if project.settings.background_color.a < 255 {
            options.pasteboard_color = None;
            options.draw_stage_background = project.settings.background_color.a > 0;
        } else {
            options.pasteboard_color = Some(tokens.pasteboard_rgba8());
            options.draw_stage_background = true;
        }
        options.stage_border = None;

        let onion_slice = (!ghosts.is_empty()).then_some(ghosts.as_slice());

        match &mut self.backend {
            ViewportBackend::Gpu {
                renderer,
                device,
                render_state_renderer,
                wgpu_texture,
                wgpu_view,
                tex_id,
                width,
                height,
            } => {
                if *width != phys_w || *height != phys_h {
                    let (new_tex, new_view) = create_viewport_wgpu_texture(device, phys_w, phys_h);
                    *wgpu_texture = new_tex;
                    *wgpu_view = new_view;
                    *width = phys_w;
                    *height = phys_h;
                    render_state_renderer
                        .write()
                        .update_egui_texture_from_wgpu_texture(
                            device,
                            wgpu_view,
                            wgpu::FilterMode::Linear,
                            *tex_id,
                        );
                }

                if let Err(err) = renderer.render_to_texture_view_with_swatches(
                    wgpu_view,
                    phys_w,
                    phys_h,
                    &eval_scene,
                    onion_slice,
                    Some(bitmaps),
                    Some(&project.library.swatches),
                    &options,
                ) {
                    tracing::error!("GPU stage render failed: {err}");
                    return None;
                }
                Some(*tex_id)
            }
            ViewportBackend::Cpu {
                renderer,
                tex_handle,
            } => {
                let mut pixels = match renderer.render_to_premul_rgba8_with_swatches(
                    &eval_scene,
                    onion_slice,
                    Some(bitmaps),
                    Some(&project.library.swatches),
                    &options,
                ) {
                    Ok(p) => p,
                    Err(err) => {
                        tracing::error!("CPU stage render failed: {err}");
                        return None;
                    }
                };
                unpremultiply_rgba8(&mut pixels);
                let img =
                    ColorImage::from_rgba_unmultiplied([phys_w as usize, phys_h as usize], &pixels);
                let handle = tex_handle.get_or_insert_with(|| {
                    ctx.load_texture("celari_stage_cpu", img.clone(), TextureOptions::LINEAR)
                });
                handle.set(img, TextureOptions::LINEAR);
                Some(handle.id())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_tool_overlays(
        &self,
        painter: &egui::Painter,
        tokens: &ThemeTokens,
        tools: &ToolController,
        project: &Project,
        scene_idx: usize,
        active_layer_idx: usize,
        current_frame: u32,
    ) {
        let overlay = tools.build_overlay(project, scene_idx, active_layer_idx, current_frame);
        let accent = tokens.accent;

        // Selection bounding boxes.
        for bb in &overlay.selection_bounds {
            let min = self.coords.stage_to_screen(Point::new(bb.x0, bb.y0));
            let max = self.coords.stage_to_screen(Point::new(bb.x1, bb.y1));
            let srect = Rect::from_min_max(min, max);
            painter.rect_stroke(
                srect,
                CornerRadius::ZERO,
                Stroke::new(1.2, accent),
                StrokeKind::Outside,
            );
        }

        // Dashed muted guide for transparent stroke segments while editing.
        for tpath in &overlay.transparent_segment_paths {
            let subpaths = flatten_bezpath_for_preview(tpath, 0.75 / self.coords.zoom.max(0.1));
            for poly in subpaths {
                let spts: Vec<Pos2> = poly
                    .iter()
                    .map(|&p| self.coords.stage_to_screen(p))
                    .collect();
                paint_dashed_polyline(
                    painter,
                    &spts,
                    6.0,
                    5.0,
                    Stroke::new(1.5, tokens.text_muted),
                );
            }
        }

        // Crisp double highlight for the actively selected stroke segment.
        if let Some(spath) = &overlay.selected_segment_path {
            let subpaths = flatten_bezpath_for_preview(spath, 0.5 / self.coords.zoom.max(0.1));
            for poly in subpaths {
                if poly.len() >= 2 {
                    let spts: Vec<Pos2> = poly
                        .iter()
                        .map(|&p| self.coords.stage_to_screen(p))
                        .collect();
                    let halo = Color32::from_rgba_unmultiplied(
                        accent.r(),
                        accent.g(),
                        accent.b(),
                        160,
                    );
                    painter.add(egui::Shape::line(spts.clone(), Stroke::new(6.0, halo)));
                    painter.add(egui::Shape::line(spts, Stroke::new(2.0, Color32::WHITE)));
                }
            }
        }

        // Hovered curve edge highlight for direct curve bending (A).
        if let Some(edge) = &overlay.hovered_edge {
            let p = self.coords.stage_to_screen(edge.point);
            painter.circle_stroke(p, 5.5, Stroke::new(1.6, accent));
            painter.circle_filled(p, 2.0, accent);
        }

        // Free Transform handles & pivot point (Q).
        if let Some(ft) = &overlay.free_transform {
            let c: [Pos2; 4] = ft
                .corners_world
                .map(|p| self.coords.stage_to_screen(p));
            for i in 0..4 {
                painter.line_segment([c[i], c[(i + 1) % 4]], Stroke::new(1.2, accent));
            }
            let rot_pos = self.coords.stage_to_screen(ft.rotate_handle_world);
            let top_mid = self.coords.stage_to_screen(ft.edge_mids_world[0]);
            painter.line_segment([top_mid, rot_pos], Stroke::new(1.0, accent));
            painter.circle_filled(rot_pos, 4.5, accent);

            for pt in c {
                let hrect = Rect::from_center_size(pt, vec2(7.0, 7.0));
                painter.rect_filled(hrect, CornerRadius::same(1), Color32::WHITE);
                painter.rect_stroke(hrect, CornerRadius::same(1), Stroke::new(1.2, accent), StrokeKind::Outside);
            }
            for mid in ft.edge_mids_world {
                let mp = self.coords.stage_to_screen(mid);
                let hrect = Rect::from_center_size(mp, vec2(6.0, 6.0));
                painter.rect_filled(hrect, CornerRadius::same(1), Color32::WHITE);
                painter.rect_stroke(hrect, CornerRadius::same(1), Stroke::new(1.2, accent), StrokeKind::Outside);
            }
            // Pivot point handle.
            let piv = self.coords.stage_to_screen(ft.pivot_world);
            painter.circle_filled(piv, 5.0, Color32::WHITE);
            painter.circle_stroke(piv, 5.0, Stroke::new(1.6, accent));
        }

        // Subselection Bezier anchor, control nodes, and bendable line midpoints (A).
        for mid in &overlay.subselection_line_midpoints {
            let mp = self.coords.stage_to_screen(*mid);
            let r = 4.2;
            let diamond = vec![
                pos2(mp.x, mp.y - r),
                pos2(mp.x + r, mp.y),
                pos2(mp.x, mp.y + r),
                pos2(mp.x - r, mp.y),
            ];
            painter.add(egui::Shape::convex_polygon(
                diamond,
                Color32::WHITE,
                Stroke::new(1.3, tokens.onion_next),
            ));
        }
        for node in &overlay.subselection_nodes {
            let p = self.coords.stage_to_screen(node.world_pos);
            if let Some(anchor) = node.anchor_world_pos {
                let ap = self.coords.stage_to_screen(anchor);
                painter.line_segment([ap, p], Stroke::new(1.0, tokens.text_secondary));
                painter.circle_filled(p, 3.5, accent);
            } else {
                let r = Rect::from_center_size(p, vec2(6.5, 6.5));
                painter.rect_filled(r, CornerRadius::ZERO, Color32::WHITE);
                painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.2, accent), StrokeKind::Outside);
            }
        }
        if let Some(snap_pt) = overlay.live_weld_snap {
            let sp = self.coords.stage_to_screen(snap_pt);
            let snap_color = tokens.onion_next;
            painter.circle_filled(
                sp,
                8.0,
                Color32::from_rgba_unmultiplied(
                    snap_color.r(),
                    snap_color.g(),
                    snap_color.b(),
                    64,
                ),
            );
            painter.circle_stroke(sp, 8.0, Stroke::new(2.0, snap_color));
            painter.circle_filled(sp, 2.5, Color32::WHITE);
        }

        // Marquee rectangle.
        if let Some(mrect) = overlay.marquee_rect {
            let min = self.coords.stage_to_screen(Point::new(mrect.x0, mrect.y0));
            let max = self.coords.stage_to_screen(Point::new(mrect.x1, mrect.y1));
            let srect = Rect::from_min_max(min, max);
            painter.rect_filled(
                srect,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 32),
            );
            painter.rect_stroke(srect, CornerRadius::ZERO, Stroke::new(1.0, accent), StrokeKind::Inside);
        }

        let stroke_c32 =
            crate::theme::rgba8_to_color32(tools.settings.stroke_color.resolve(&project.library.swatches));
        let fill_c32 =
            crate::theme::rgba8_to_color32(tools.settings.fill_color.resolve(&project.library.swatches));
        let live_stroke_color = if stroke_c32.a() > 0 { stroke_c32 } else { accent };
        let preview_stroke_w = ((tools.settings.stroke_width * self.coords.zoom) as f32).max(1.25);

        // Live Pencil polyline preview.
        if overlay.live_stroke_points.len() >= 2 {
            let pts: Vec<Pos2> = overlay
                .live_stroke_points
                .iter()
                .map(|&p| self.coords.stage_to_screen(p))
                .collect();
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(preview_stroke_w, live_stroke_color),
            ));
            if let Some(snap_pt) = overlay.live_pencil_close_snap {
                let sp = self.coords.stage_to_screen(snap_pt);
                painter.circle_filled(
                    sp,
                    6.5,
                    Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 64),
                );
                painter.circle_stroke(sp, 6.5, Stroke::new(1.8, accent));
            }
        }

        // Live Polyline multi-segment rubber-band preview.
        if !overlay.live_polyline_points.is_empty() {
            let spts: Vec<Pos2> = overlay
                .live_polyline_points
                .iter()
                .map(|&p| self.coords.stage_to_screen(p))
                .collect();
            if spts.len() >= 3 {
                painter.add(egui::Shape::line(
                    spts[..spts.len() - 1].to_vec(),
                    Stroke::new(preview_stroke_w, live_stroke_color),
                ));
            }
            if spts.len() >= 2 {
                let last_a = spts[spts.len() - 2];
                let last_b = spts[spts.len() - 1];
                let rubber_color = Color32::from_rgba_unmultiplied(
                    live_stroke_color.r(),
                    live_stroke_color.g(),
                    live_stroke_color.b(),
                    185,
                );
                painter.line_segment([last_a, last_b], Stroke::new(preview_stroke_w.max(1.5), rubber_color));
                painter.line_segment([last_a, last_b], Stroke::new(1.0, accent));
            }
            let vertex_slice = if spts.len() > 1 {
                &spts[..spts.len() - 1]
            } else {
                &spts[..]
            };
            for &vp in vertex_slice {
                let r = Rect::from_center_size(vp, vec2(5.5, 5.5));
                painter.rect_filled(r, CornerRadius::ZERO, Color32::WHITE);
                painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.3, accent), StrokeKind::Outside);
            }
            if let Some(snap_pt) = overlay.live_polyline_close_snap {
                let sp = self.coords.stage_to_screen(snap_pt);
                painter.circle_filled(
                    sp,
                    7.0,
                    Color32::from_rgba_unmultiplied(
                        tokens.onion_next.r(),
                        tokens.onion_next.g(),
                        tokens.onion_next.b(),
                        64,
                    ),
                );
                painter.circle_stroke(sp, 7.0, Stroke::new(1.8, tokens.onion_next));
            }
        }

        // Live Brush or Primitive path preview.
        if let Some(path) = &overlay.live_preview_path {
            let subpaths = flatten_bezpath_for_preview(path, 0.5 / self.coords.zoom.max(0.1));
            let is_brush = tools.active_tool == ToolKind::Brush;
            let is_line = tools.active_tool == ToolKind::Line;
            let brush_c32 = if tools.settings.use_fill {
                fill_c32
            } else {
                live_stroke_color
            };
            for poly in subpaths {
                if poly.len() >= 2 {
                    let pts: Vec<Pos2> =
                        poly.iter().map(|&p| self.coords.stage_to_screen(p)).collect();
                    if is_brush {
                        painter.add(egui::Shape::line(pts.clone(), Stroke::new(2.0, brush_c32)));
                        painter.add(egui::Shape::line(pts, Stroke::new(1.0, accent)));
                    } else if tools.settings.use_stroke || is_line {
                        painter.add(egui::Shape::line(
                            pts.clone(),
                            Stroke::new(preview_stroke_w, live_stroke_color),
                        ));
                        if is_line
                            && let (Some(&first), Some(&last)) = (pts.first(), pts.last())
                        {
                            for ep in [first, last] {
                                let r = Rect::from_center_size(ep, vec2(5.0, 5.0));
                                painter.rect_filled(r, CornerRadius::ZERO, Color32::WHITE);
                                painter.rect_stroke(
                                    r,
                                    CornerRadius::ZERO,
                                    Stroke::new(1.2, accent),
                                    StrokeKind::Outside,
                                );
                            }
                        }
                    } else {
                        painter.add(egui::Shape::line(pts, Stroke::new(1.5, accent)));
                    }
                }
            }
        }

        // Live Eraser trail & tip circle.
        if !overlay.live_eraser_points.is_empty() {
            let r_px = (overlay.live_eraser_radius * self.coords.zoom) as f32;
            let pts: Vec<Pos2> = overlay
                .live_eraser_points
                .iter()
                .map(|&p| self.coords.stage_to_screen(p))
                .collect();
            if pts.len() >= 2 {
                painter.add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(2.0, tokens.onion_prev),
                ));
            }
            if let Some(&tip) = pts.last() {
                painter.circle_stroke(tip, r_px.max(3.0), Stroke::new(1.5, tokens.onion_prev));
            }
        }
    }
}

fn create_viewport_wgpu_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("celari-stage-viewport-tex"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// Paints a dashed polyline in screen space (used for visualizing transparent stroke segments).
fn paint_dashed_polyline(
    painter: &egui::Painter,
    pts: &[Pos2],
    dash_len: f32,
    gap_len: f32,
    stroke: Stroke,
) {
    if pts.len() < 2 {
        return;
    }
    let period = (dash_len + gap_len).max(1.0);
    let mut dist_accum = 0.0f32;
    for w in pts.windows(2) {
        let a = w[0];
        let b = w[1];
        let seg_vec = b - a;
        let seg_len = seg_vec.length();
        if seg_len <= 1e-4 {
            continue;
        }
        let dir = seg_vec / seg_len;
        let mut cursor = 0.0f32;
        while cursor < seg_len {
            let phase = (dist_accum + cursor) % period;
            if phase < dash_len {
                let end = (cursor + (dash_len - phase)).min(seg_len);
                painter.line_segment([a + dir * cursor, a + dir * end], stroke);
                cursor = end;
            } else {
                cursor = (cursor + (period - phase)).min(seg_len);
            }
        }
        dist_accum += seg_len;
    }
}

/// Paints a classic subtle checkerboard inside `stage_rect` to visualize transparent stage backgrounds.
fn paint_transparency_checkerboard(painter: &egui::Painter, stage_rect: Rect) {
    if !stage_rect.is_positive() {
        return;
    }
    let tile = 12.0f32;
    let light = Color32::from_rgb(0xD4, 0xD7, 0xDD);
    let dark = Color32::from_rgb(0xA8, 0xAE, 0xB8);
    painter.rect_filled(stage_rect, CornerRadius::ZERO, light);

    let cols = (stage_rect.width() / tile).ceil().min(200.0) as i32;
    let rows = (stage_rect.height() / tile).ceil().min(200.0) as i32;
    for r in 0..rows {
        let y0 = stage_rect.min.y + r as f32 * tile;
        let y1 = (y0 + tile).min(stage_rect.max.y);
        for c in 0..cols {
            if (r + c) % 2 == 0 {
                continue;
            }
            let x0 = stage_rect.min.x + c as f32 * tile;
            let x1 = (x0 + tile).min(stage_rect.max.x);
            painter.rect_filled(
                Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)),
                CornerRadius::ZERO,
                dark,
            );
        }
    }
}
