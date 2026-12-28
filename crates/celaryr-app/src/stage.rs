//! Interactive Stage viewport embedded in the central `egui_dock` tab.
//!
//! Renders `EvaluatedScene` + `OnionSkinGhost`s via `celaryr-render` (`GpuRenderer` wgpu texture
//! when available, falling back automatically to `CpuRenderer` + `egui::TextureHandle`) and
//! overlays crisp Stage bounds, selection handles, Free Transform pivot, and live stroke previews.

use std::collections::HashMap;

use celaryr_model::CommandHistory;
use celaryr_model::elements::{DisplayElement, PathElement, Transform2D};
use celaryr_model::eval_types::{EvaluatedDrawable, OnionSkinConfig};
use celaryr_model::ids::{BitmapAssetId, ElementId, SymbolId};
use celaryr_model::project::{ColorRef, ColorRgba8, Project};
use celaryr_model::UpdateTextElementCommand;
use celaryr_render::{CpuRenderer, GpuRenderer, StageRenderOptions, unpremultiply_rgba8};
use celaryr_timeline::{evaluate_onion_skin, evaluate_scene};
use egui::epaint::StrokeKind;
use egui::{Color32, ColorImage, CornerRadius, CursorIcon, Pos2, Rect, Sense, Stroke, TextureOptions, Ui, pos2, vec2};
use kurbo::Point;
use peniko::ImageData;

use crate::align::FlipAxis;
use crate::app::{DEFAULT_JOIN_TOLERANCE_WORLD, can_join_selection, selection_arrange_bounds};
use crate::coords::StageViewportTransform;
use crate::i18n::Language;
use crate::shortcuts::ToolKind;
use crate::snap::ruler_tick_step;
use celaryr_vector::BooleanOp;
use crate::theme::ThemeTokens;
use crate::tools::{
    SelectedSegmentRef, StageCursorHint, ToolController, flatten_bezpath_for_preview,
};

/// Parent scene reference used to render a dimmed background while editing a symbol in place.
#[derive(Debug, Clone, Copy)]
pub struct SymbolParentContext {
    pub parent_scene_idx: usize,
    pub parent_frame: u32,
    pub instance_transform: Transform2D,
}

#[derive(Debug, Clone)]
struct InlineTextEdit {
    element_id: ElementId,
    text: String,
    original_text: String,
    needs_focus: bool,
    opened_this_frame: bool,
}

const RULER_SIZE: f32 = 18.0;

#[derive(Debug, Clone, Copy)]
struct ActiveGuideDrag {
    horizontal: bool,
    index: usize,
}

/// Context-menu action triggered by right-clicking on the Stage canvas.
#[derive(Debug, Clone)]
pub enum StageContextAction {
    ConvertToSymbol,
    DuplicateSelection,
    CopySelection,
    CutSelection,
    Paste,
    PasteInPlace,
    GroupSelection,
    UngroupSelection,
    FlipSelection(FlipAxis),
    CombineBoolean(BooleanOp),
    SmoothSelection,
    StraightenSelection,
    OptimizeSelection,
    ConvertLinesToFills,
    ExpandFill(f64),
    BreakApartSymbol,
    EditSymbolInPlace {
        symbol_id: SymbolId,
        instance_transform: celaryr_model::Transform2D,
    },
    ImportSvg,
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
    pub show_symbol_context: bool,
    pub invert_zoom_wheel: bool,
    pub snap_tolerance_px: f64,
    context_menu_world_pt: Point,
    context_menu_segment: Option<SelectedSegmentRef>,
    last_rotate_angle: Option<f64>,
    active_guide_drag: Option<ActiveGuideDrag>,
    inline_text_edit: Option<InlineTextEdit>,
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
                        show_symbol_context: true,
                        invert_zoom_wheel: false,
                        snap_tolerance_px: 8.0,
                        context_menu_world_pt: Point::new(
                            f64::from(stage_width) * 0.5,
                            f64::from(stage_height) * 0.5,
                        ),
                        context_menu_segment: None,
                        last_rotate_angle: None,
                        active_guide_drag: None,
                        inline_text_edit: None,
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
            show_symbol_context: true,
            invert_zoom_wheel: false,
            snap_tolerance_px: 8.0,
            context_menu_world_pt: Point::new(
                f64::from(stage_width) * 0.5,
                f64::from(stage_height) * 0.5,
            ),
            context_menu_segment: None,
            last_rotate_angle: None,
            active_guide_drag: None,
            inline_text_edit: None,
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
        self.show_with_context(
            ui,
            tokens,
            lang,
            project,
            history,
            tools,
            bitmaps,
            scene_idx,
            active_layer_idx,
            current_frame,
            onion_skin,
            space_pan_held,
            is_playing,
            library_drag_active,
            None,
        )
    }

    /// Renders the Stage with optional dimmed parent scene context during in-place symbol editing.
    #[allow(clippy::too_many_arguments)]
    pub fn show_with_context(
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
        symbol_parent_ctx: Option<SymbolParentContext>,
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
        tools.viewport_zoom = self.coords.zoom;
        tools.alt_held = ui.input(|i| i.modifiers.alt);
        tools.tablet.update_from_egui(ui.ctx());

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
                let dir = if self.invert_zoom_wheel { -1.0 } else { 1.0 };
                let factor = (1.0 + f64::from(scroll_y) * dir * 0.0018).clamp(0.75, 1.35);
                self.coords.zoom_at_screen_pos(factor, cursor);
            }
        }

        // Handle Pan via Space + drag / Middle Mouse drag, and Canvas Rotation via Shift + Space/Middle drag.
        let shift_held = ui.input(|i| i.modifiers.shift);
        let middle_down = ui.input(|i| i.pointer.middle_down());
        let panning = space_pan_held || middle_down;
        let rotating_view = panning && shift_held;
        if !rotating_view {
            self.last_rotate_angle = None;
        }
        let mut cursor_cue: Option<(Pos2, StageCursorHint)> = None;
        if panning && response.hovered() {
            ui.ctx().set_cursor_icon(if response.dragged() {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        } else if !is_playing && response.hovered() && let Some(pos) = hovered_pos {
            let wp = self.coords.screen_to_stage(pos);
            let htol = self
                .coords
                .screen_tolerance_to_stage(self.snap_tolerance_px.clamp(2.0, 24.0));
            let hint = tools.hover_cursor_hint(
                wp,
                htol,
                project,
                scene_idx,
                active_layer_idx,
                current_frame,
            );
            let icon = match hint {
                StageCursorHint::Default => CursorIcon::Default,
                StageCursorHint::Move => CursorIcon::Move,
                StageCursorHint::Grab => CursorIcon::Grab,
                StageCursorHint::Grabbing => CursorIcon::Grabbing,
                StageCursorHint::Crosshair | StageCursorHint::AddPoint => CursorIcon::Crosshair,
                StageCursorHint::ResizeNwSe => CursorIcon::ResizeNwSe,
                StageCursorHint::ResizeNeSw => CursorIcon::ResizeNeSw,
                StageCursorHint::ResizeHorizontal => CursorIcon::ResizeHorizontal,
                StageCursorHint::ResizeVertical => CursorIcon::ResizeVertical,
                StageCursorHint::Rotate => CursorIcon::Alias,
                StageCursorHint::Skew => CursorIcon::ResizeColumn,
                StageCursorHint::BendCurve | StageCursorHint::MoveVertex => CursorIcon::Grab,
                StageCursorHint::TextBeam => CursorIcon::Text,
            };
            ui.ctx().set_cursor_icon(icon);
            if matches!(
                hint,
                StageCursorHint::BendCurve
                    | StageCursorHint::MoveVertex
                    | StageCursorHint::Rotate
                    | StageCursorHint::Skew
                    | StageCursorHint::AddPoint
            ) {
                cursor_cue = Some((pos, hint));
            }
        }

        // Handle ruler drag-to-create guide and existing guide dragging (when rulers/guides enabled).
        let mut guide_handled = false;
        let ruler_top_rect = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + RULER_SIZE));
        let ruler_left_rect = Rect::from_min_max(rect.min, pos2(rect.min.x + RULER_SIZE, rect.max.y));
        if !is_playing && !panning {
            if let Some(drag) = self.active_guide_drag {
                guide_handled = true;
                ui.ctx().set_cursor_icon(if drag.horizontal {
                    CursorIcon::ResizeVertical
                } else {
                    CursorIcon::ResizeHorizontal
                });
                if let Some(pos) = response.interact_pointer_pos().or(hovered_pos) {
                    let wp = self.coords.screen_to_stage(pos);
                    if drag.horizontal {
                        if let Some(g) = tools.snap.guides_y.get_mut(drag.index) {
                            *g = wp.y;
                        }
                    } else if let Some(g) = tools.snap.guides_x.get_mut(drag.index) {
                        *g = wp.x;
                    }
                }
                if response.drag_stopped_by(egui::PointerButton::Primary)
                    || ui.input(|i| i.pointer.primary_released())
                {
                    if let Some(pos) = hovered_pos.or_else(|| response.interact_pointer_pos()) {
                        let out_of_stage = (drag.horizontal && tools.snap.show_rulers && pos.y < ruler_top_rect.max.y)
                            || (!drag.horizontal && tools.snap.show_rulers && pos.x < ruler_left_rect.max.x)
                            || !rect.contains(pos);
                        if out_of_stage {
                            if drag.horizontal && drag.index < tools.snap.guides_y.len() {
                                tools.snap.guides_y.remove(drag.index);
                            } else if !drag.horizontal && drag.index < tools.snap.guides_x.len() {
                                tools.snap.guides_x.remove(drag.index);
                            }
                        }
                    }
                    self.active_guide_drag = None;
                }
            } else if tools.snap.show_rulers
                && ui.input(|i| i.pointer.primary_pressed())
                && let Some(pos) = hovered_pos
                && rect.contains(pos)
            {
                if ruler_top_rect.contains(pos) && pos.x > ruler_left_rect.max.x {
                    let wp = self.coords.screen_to_stage(pos);
                    tools.snap.show_guides = true;
                    tools.snap.guides_y.push(wp.y);
                    self.active_guide_drag = Some(ActiveGuideDrag {
                        horizontal: true,
                        index: tools.snap.guides_y.len() - 1,
                    });
                    guide_handled = true;
                } else if ruler_left_rect.contains(pos) && pos.y > ruler_top_rect.max.y {
                    let wp = self.coords.screen_to_stage(pos);
                    tools.snap.show_guides = true;
                    tools.snap.guides_x.push(wp.x);
                    self.active_guide_drag = Some(ActiveGuideDrag {
                        horizontal: false,
                        index: tools.snap.guides_x.len() - 1,
                    });
                    guide_handled = true;
                }
            } else if tools.snap.show_guides
                && tools.active_tool == ToolKind::Selection
                && !tools.is_dragging()
                && self.coords.rotation_rad.abs() < 1e-3
                && let Some(pos) = hovered_pos
                && rect.contains(pos)
            {
                let wp = self.coords.screen_to_stage(pos);
                let g_tol = self.coords.screen_tolerance_to_stage(5.0);
                let hit_h = tools
                    .snap
                    .guides_y
                    .iter()
                    .position(|&y| (y - wp.y).abs() <= g_tol);
                let hit_v = tools
                    .snap
                    .guides_x
                    .iter()
                    .position(|&x| (x - wp.x).abs() <= g_tol);
                if let Some(idx) = hit_h {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
                    if ui.input(|i| i.pointer.primary_pressed()) {
                        self.active_guide_drag = Some(ActiveGuideDrag {
                            horizontal: true,
                            index: idx,
                        });
                        guide_handled = true;
                    }
                } else if let Some(idx) = hit_v {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    if ui.input(|i| i.pointer.primary_pressed()) {
                        self.active_guide_drag = Some(ActiveGuideDrag {
                            horizontal: false,
                            index: idx,
                        });
                        guide_handled = true;
                    }
                }
            }
        }

        let mut suppress_context_menu = false;
        if guide_handled {
            // Guide interaction consumed pointer input for this frame.
        } else if rotating_view && response.dragged() {
            if let Some(pos) = response.interact_pointer_pos().or(hovered_pos) {
                let c = rect.center();
                let ang = f64::from(pos.y - c.y).atan2(f64::from(pos.x - c.x));
                if let Some(prev) = self.last_rotate_angle {
                    self.coords.rotate_by(ang - prev);
                }
                self.last_rotate_angle = Some(ang);
            }
        } else if panning && response.dragged() {
            self.last_rotate_angle = None;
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
            let tol = self
                .coords
                .screen_tolerance_to_stage(self.snap_tolerance_px.clamp(2.0, 24.0));

            if tools.active_tool == ToolKind::Selection
                && response.double_clicked()
                && let Some(pos) = response.interact_pointer_pos().or(hovered_pos)
            {
                let world_pt = self.coords.screen_to_stage(pos);
                if let Some(id) =
                    tools.hit_test_at(world_pt, tol, project, scene_idx, active_layer_idx, current_frame)
                    && let Some(hit_el) = project
                        .scenes
                        .get(scene_idx)
                        .and_then(|s| s.timeline.layers.get(active_layer_idx))
                        .and_then(|l| l.keyframe_at(current_frame))
                        .and_then(|(_, kf)| kf.content.as_vector())
                        .and_then(|els| els.iter().find(|e| e.id() == id))
                        .cloned()
                {
                    match hit_el {
                        DisplayElement::SymbolInstance(inst) => {
                            context_action = Some(StageContextAction::EditSymbolInPlace {
                                symbol_id: inst.symbol_id,
                                instance_transform: inst.transform,
                            });
                        }
                        DisplayElement::Text(text_el) => {
                            self.inline_text_edit = Some(InlineTextEdit {
                                element_id: text_el.id,
                                text: text_el.text.clone(),
                                original_text: text_el.text,
                                needs_focus: true,
                                opened_this_frame: true,
                            });
                        }
                        DisplayElement::VectorObject(group) if !group.is_drawing_object => {
                            tools.select_merge_connected_at(
                                world_pt,
                                tol,
                                project,
                                scene_idx,
                                active_layer_idx,
                                current_frame,
                            );
                        }
                        _ => {}
                    }
                }
            }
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
            if tools.has_active_pen() {
                if let Some(pos) = hovered_pos
                    && rect.contains(pos)
                {
                    tools.update_pen_cursor(self.coords.screen_to_stage(pos), tol);
                }
                if !ui.ctx().egui_wants_keyboard_input()
                    && ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    tools.cancel_pen();
                }
            }
            if tools.has_active_poly_lasso()
                && !ui.ctx().egui_wants_keyboard_input()
                && ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                tools.cancel_poly_lasso();
            }

            let primary_pressed_on_stage =
                response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
            if primary_pressed_on_stage
                || (response.drag_started_by(egui::PointerButton::Primary)
                    && !tools.is_dragging()
                    && !tools.has_active_polyline()
                    && !tools.has_active_pen()
                    && !tools.has_active_poly_lasso())
            {
                if let Some(pos) = response.interact_pointer_pos().or(hovered_pos)
                    && rect.contains(pos)
                {
                    let world_pt = self.coords.screen_to_stage(pos);
                    let tool_changed = tools.on_pointer_down(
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
                    modified |= tool_changed;
                    // Auto-open inline text editor when Text tool creates a new TextElement.
                    if tool_changed
                        && tools.active_tool == ToolKind::Text
                        && let Some(tid) = tools.selected_ids.first().copied()
                        && let Some(DisplayElement::Text(text_el)) = project
                            .scenes
                            .get(scene_idx)
                            .and_then(|s| s.timeline.layers.get(active_layer_idx))
                            .and_then(|l| l.keyframe_at(current_frame))
                            .and_then(|(_, kf)| kf.content.as_vector())
                            .and_then(|els| els.iter().find(|e| e.id() == tid))
                    {
                        self.inline_text_edit = Some(InlineTextEdit {
                            element_id: text_el.id,
                            text: text_el.text.clone(),
                            original_text: text_el.text.clone(),
                            needs_focus: true,
                            opened_this_frame: true,
                        });
                    }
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
                } else if tools.has_active_pen() {
                    suppress_context_menu = true;
                    if tools.active_pen_node_count() >= 2 {
                        match tools.finish_pen(
                            false,
                            project,
                            history,
                            scene_idx,
                            active_layer_idx,
                            current_frame,
                        ) {
                            Ok(changed) => modified |= changed,
                            Err(err) => tracing::warn!("finish pen failed: {err}"),
                        }
                    } else {
                        tools.cancel_pen();
                    }
                } else if tools.has_active_poly_lasso() {
                    suppress_context_menu = true;
                    tools.finish_poly_lasso(shift, project, scene_idx, active_layer_idx, current_frame);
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
                let mut vector_count = 0usize;
                let mut has_multi_shape_group = false;
                if let Some(els) = active_els {
                    for el in els {
                        if !tools.selected_ids.contains(&el.id()) {
                            continue;
                        }
                        match el {
                            DisplayElement::VectorObject(g) => {
                                has_vector = true;
                                vector_count += 1;
                                if g.shapes.len() > 1 {
                                    has_multi_shape_group = true;
                                }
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
                    .add(egui::Button::new(lang.t("Copy", "Copiar")).shortcut_text("Ctrl+C"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::CopySelection);
                    ui.close();
                }
                if ui
                    .add(egui::Button::new(lang.t("Cut", "Cortar")).shortcut_text("Ctrl+X"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::CutSelection);
                    ui.close();
                }
                if ui
                    .add(egui::Button::new(lang.t("Duplicate", "Duplicar")).shortcut_text("Ctrl+D"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::DuplicateSelection);
                    ui.close();
                }
                if vector_count >= 2
                    && ui
                        .add(egui::Button::new(lang.t("Group", "Agrupar")).shortcut_text("Ctrl+G"))
                        .clicked()
                {
                    context_action = Some(StageContextAction::GroupSelection);
                    ui.close();
                }
                if has_multi_shape_group
                    && ui
                        .add(
                            egui::Button::new(lang.t("Ungroup", "Desagrupar"))
                                .shortcut_text("Ctrl+Shift+G"),
                        )
                        .clicked()
                {
                    context_action = Some(StageContextAction::UngroupSelection);
                    ui.close();
                }
                if ui
                    .add(egui::Button::new(lang.t("Convert to Symbol...", "Convertir en Símbolo...")).shortcut_text("F8"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::ConvertToSymbol);
                    ui.close();
                }
                if has_symbol
                    && let Some(inst) = active_els.and_then(|els| {
                        els.iter().find_map(|e| match e {
                            DisplayElement::SymbolInstance(s)
                                if tools.selected_ids.contains(&s.id) =>
                            {
                                Some(s)
                            }
                            _ => None,
                        })
                    })
                    && ui
                        .button(lang.t("Edit Symbol in Place", "Editar símbolo in situ"))
                        .clicked()
                {
                    context_action = Some(StageContextAction::EditSymbolInPlace {
                        symbol_id: inst.symbol_id,
                        instance_transform: inst.transform,
                    });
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
                    ui.separator();
                    if ui
                        .button(lang.t("Flip Horizontal", "Voltear horizontalmente"))
                        .clicked()
                    {
                        context_action = Some(StageContextAction::FlipSelection(FlipAxis::Horizontal));
                        ui.close();
                    }
                    if ui
                        .button(lang.t("Flip Vertical", "Voltear verticalmente"))
                        .clicked()
                    {
                        context_action = Some(StageContextAction::FlipSelection(FlipAxis::Vertical));
                        ui.close();
                    }
                });
                if has_vector {
                    ui.menu_button(lang.t("Modify Path", "Modificar trazo"), |ui| {
                        if ui.button(lang.t("Smooth", "Suavizar")).clicked() {
                            context_action = Some(StageContextAction::SmoothSelection);
                            ui.close();
                        }
                        if ui.button(lang.t("Straighten", "Enderezar")).clicked() {
                            context_action = Some(StageContextAction::StraightenSelection);
                            ui.close();
                        }
                        if ui.button(lang.t("Optimize Curves", "Optimizar curvas")).clicked() {
                            context_action = Some(StageContextAction::OptimizeSelection);
                            ui.close();
                        }
                        if ui
                            .button(lang.t("Convert Lines to Fills", "Convertir líneas en relleno"))
                            .clicked()
                        {
                            context_action = Some(StageContextAction::ConvertLinesToFills);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(lang.t("Expand Fill (+4 px)", "Expandir relleno (+4 px)")).clicked() {
                            context_action = Some(StageContextAction::ExpandFill(4.0));
                            ui.close();
                        }
                        if ui.button(lang.t("Inset Fill (-4 px)", "Contraer relleno (-4 px)")).clicked() {
                            context_action = Some(StageContextAction::ExpandFill(-4.0));
                            ui.close();
                        }
                    });
                }
                if vector_count >= 2 {
                    ui.menu_button(lang.t("Combine Objects", "Combinar objetos"), |ui| {
                        for (op, en, es) in [
                            (BooleanOp::Union, "Union", "Unión"),
                            (BooleanOp::Difference, "Punch (Subtract)", "Perforar (Restar)"),
                            (BooleanOp::Intersection, "Intersect", "Intersección"),
                            (BooleanOp::Xor, "Xor (Crop Overlap)", "Xor (Excluir cruce)"),
                        ] {
                            if ui.button(lang.t(en, es)).clicked() {
                                context_action = Some(StageContextAction::CombineBoolean(op));
                                ui.close();
                            }
                        }
                    });
                }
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

                if ui
                    .add(egui::Button::new(lang.t("Paste", "Pegar")).shortcut_text("Ctrl+V"))
                    .clicked()
                {
                    context_action = Some(StageContextAction::Paste);
                    ui.close();
                }
                if ui
                    .add(
                        egui::Button::new(lang.t("Paste in Place", "Pegar in situ"))
                            .shortcut_text("Ctrl+Shift+V"),
                    )
                    .clicked()
                {
                    context_action = Some(StageContextAction::PasteInPlace);
                    ui.close();
                }
                ui.separator();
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
                    .button(lang.t("Import SVG...", "Importar SVG..."))
                    .clicked()
                {
                    context_action = Some(StageContextAction::ImportSvg);
                    ui.close();
                }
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
            symbol_parent_ctx,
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

        // Crisp 1px stage bounds (supports rotated/flipped views) & tool overlays in logical screen space.
        let stage_quad = self.coords.stage_bounds_screen_quad();
        for i in 0..4 {
            painter.line_segment(
                [stage_quad[i], stage_quad[(i + 1) % 4]],
                Stroke::new(1.0, tokens.text_muted),
            );
        }

        // Optional Stage grid & user guides.
        if tools.snap.show_grid {
            self.paint_stage_grid(&painter, tokens, tools.snap.grid_size);
        }
        if tools.snap.show_guides {
            self.paint_user_guides(&painter, tokens, tools);
        }

        self.paint_tool_overlays(&painter, tokens, tools, project, scene_idx, active_layer_idx, current_frame);

        if let Some((ptr, hint)) = cursor_cue {
            paint_cursor_cue_badge(&painter, ptr + vec2(14.0, 14.0), hint, tokens);
        }

        // Inline Text editing overlay on Stage.
        if let Some(mut edit) = self.inline_text_edit.take() {
            let target_el = project
                .scenes
                .get(scene_idx)
                .and_then(|s| s.timeline.layers.get(active_layer_idx))
                .and_then(|l| l.keyframe_at(current_frame))
                .and_then(|(_, kf)| kf.content.as_vector())
                .and_then(|els| els.iter().find(|e| e.id() == edit.element_id))
                .and_then(|el| match el {
                    DisplayElement::Text(t) => Some(t.clone()),
                    _ => None,
                });
            if let Some(mut text_el) = target_el {
                let anchor = self
                    .coords
                    .stage_to_screen(Point::new(text_el.transform.x, text_el.transform.y));
                let mut commit = false;
                let mut cancel = false;
                egui::Area::new(egui::Id::NULL.with("celaryr_inline_text_area"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(anchor)
                    .show(ui.ctx(), |ui| {
                        egui::Frame::NONE
                            .fill(tokens.bg_elevated)
                            .stroke(Stroke::new(1.5, tokens.accent))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::same(4))
                            .show(ui, |ui| {
                                let te = ui.add(
                                    egui::TextEdit::multiline(&mut edit.text)
                                        .desired_width(180.0)
                                        .desired_rows(2),
                                );
                                if edit.needs_focus {
                                    te.request_focus();
                                    edit.needs_focus = false;
                                }
                                let ctrl_enter = ui.input(|i| {
                                    (i.modifiers.ctrl || i.modifiers.command)
                                        && i.key_pressed(egui::Key::Enter)
                                });
                                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                                if ctrl_enter {
                                    commit = true;
                                } else if esc {
                                    cancel = true;
                                } else if !edit.opened_this_frame && te.lost_focus() {
                                    commit = true;
                                }
                            });
                    });
                if cancel {
                    // Discard edits without modifying the model.
                } else if commit {
                    if edit.text != edit.original_text
                        && let Some(scene) = project.scenes.get(scene_idx)
                        && let Some(layer) = scene.timeline.layers.get(active_layer_idx)
                    {
                        text_el.text = edit.text;
                        let cmd = UpdateTextElementCommand::new(
                            scene.id,
                            layer.id,
                            current_frame,
                            text_el.id,
                            text_el,
                        );
                        if history.execute(Box::new(cmd), project).is_ok() {
                            modified = true;
                        }
                    }
                } else {
                    edit.opened_this_frame = false;
                    self.inline_text_edit = Some(edit);
                }
            }
        }

        if tools.snap.show_rulers {
            self.paint_rulers(&painter, rect, tokens);
        }

        // Compact clickable HUD badge when the canvas view is rotated or horizontally flipped.
        if self.coords.rotation_rad.abs() > 1e-3 || self.coords.flip_x {
            let mut parts = Vec::new();
            if self.coords.rotation_rad.abs() > 1e-3 {
                parts.push(format!("{:.0}°", self.coords.rotation_rad.to_degrees()));
            }
            if self.coords.flip_x {
                parts.push(lang.t("Flip H", "Espejo H").to_string());
            }
            parts.push(lang.t("Reset", "Restab.").to_string());
            let label = parts.join(" · ");
            let badge_rect = Rect::from_min_size(
                pos2(rect.max.x - 154.0, rect.min.y + if tools.snap.show_rulers { RULER_SIZE + 8.0 } else { 8.0 }),
                vec2(146.0, 22.0),
            );
            let badge_resp = ui.interact(
                badge_rect,
                ui.scope_id().with("stage_view_reset_badge"),
                Sense::click(),
            );
            painter.rect_filled(
                badge_rect,
                CornerRadius::same(5),
                Color32::from_rgba_unmultiplied(
                    tokens.bg_elevated.r(),
                    tokens.bg_elevated.g(),
                    tokens.bg_elevated.b(),
                    220,
                ),
            );
            painter.rect_stroke(
                badge_rect,
                CornerRadius::same(5),
                Stroke::new(1.0, if badge_resp.hovered() { tokens.accent } else { tokens.divider_color() }),
                StrokeKind::Inside,
            );
            painter.text(
                badge_rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(10.5),
                tokens.text_primary,
            );
            if badge_resp.clicked() {
                self.coords.reset_rotation();
                self.coords.flip_x = false;
            }
        }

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
        symbol_parent_ctx: Option<SymbolParentContext>,
    ) -> Option<egui::TextureId> {
        let [phys_w, phys_h] = self.coords.viewport_physical_size();
        let mut eval_scene = match evaluate_scene(project, scene_idx, current_frame) {
            Ok(scene) => scene,
            Err(err) => {
                tracing::warn!("evaluate_scene failed: {err}");
                return None;
            }
        };

        // Dimmed parent scene context behind the active symbol during in-place editing.
        if self.show_symbol_context
            && let Some(pctx) = symbol_parent_ctx
            && let Ok(mut parent_eval) =
                evaluate_scene(project, pctx.parent_scene_idx, pctx.parent_frame)
        {
            let inst_aff = pctx.instance_transform.to_affine();
            if inst_aff.determinant().abs() > 1e-9 {
                let inv_inst = inst_aff.inverse();
                for layer in &mut parent_eval.layers {
                    layer.opacity *= 0.25;
                    for drawable in &mut layer.drawables {
                        match drawable {
                            EvaluatedDrawable::Vector { transform, .. }
                            | EvaluatedDrawable::Bitmap { transform, .. } => {
                                *transform = inv_inst * *transform;
                            }
                        }
                    }
                }
                parent_eval.layers.append(&mut eval_scene.layers);
                eval_scene.layers = parent_eval.layers;
            }
        }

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
                    ctx.load_texture("celaryr_stage_cpu", img.clone(), TextureOptions::LINEAR)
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

        // Selection bounding boxes (Object Drawings, Symbols, Groups, Bitmaps, Text).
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

        // Merge Drawing selected fills: soft translucent contour band + dashed perimeter (Animate-style).
        for fpath in &overlay.merge_selected_fills {
            let subpaths = flatten_bezpath_for_preview(fpath, 0.75 / self.coords.zoom.max(0.1));
            let tint = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 64);
            for poly in subpaths {
                if poly.len() >= 3 {
                    let spts: Vec<Pos2> = poly
                        .iter()
                        .map(|&p| self.coords.stage_to_screen(p))
                        .collect();
                    painter.add(egui::Shape::line(spts.clone(), Stroke::new(5.0, tint)));
                    paint_dashed_polyline(
                        painter,
                        &spts,
                        4.0,
                        3.5,
                        Stroke::new(1.2, accent),
                    );
                }
            }
        }

        // Merge Drawing selected strokes: dashed dual accent/white highlight.
        for spath in &overlay.merge_selected_strokes {
            let subpaths = flatten_bezpath_for_preview(spath, 0.75 / self.coords.zoom.max(0.1));
            for poly in subpaths {
                if poly.len() >= 2 {
                    let spts: Vec<Pos2> = poly
                        .iter()
                        .map(|&p| self.coords.stage_to_screen(p))
                        .collect();
                    paint_dashed_polyline(
                        painter,
                        &spts,
                        5.0,
                        4.0,
                        Stroke::new(2.2, accent),
                    );
                    paint_dashed_polyline(
                        painter,
                        &spts,
                        2.5,
                        6.5,
                        Stroke::new(1.2, Color32::WHITE),
                    );
                }
            }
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

        // Hovered curve edge highlight for direct curve bending (A / V).
        if let Some(edge) = &overlay.hovered_edge {
            let p = self.coords.stage_to_screen(edge.point);
            painter.circle_stroke(p, 5.5, Stroke::new(1.6, accent));
            painter.circle_filled(p, 2.0, accent);
        }

        // Hovered vertex highlight for Animate-style corner/endpoint dragging in Selection (V).
        if let Some(vpt) = overlay.hovered_vertex {
            let p = self.coords.stage_to_screen(vpt);
            let r = Rect::from_center_size(p, vec2(8.0, 8.0));
            painter.rect_filled(
                r,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 64),
            );
            painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.6, accent), StrokeKind::Outside);
        }

        // Live smart snap guide lines.
        for g in &overlay.live_smart_guides {
            let a = self.coords.stage_to_screen(g.a);
            let b = self.coords.stage_to_screen(g.b);
            paint_dashed_polyline(
                painter,
                &[a, b],
                5.0,
                4.0,
                Stroke::new(1.0, tokens.audio_wave),
            );
        }

        // Free Transform handles & pivot point (Q).
        if let Some(ft) = &overlay.free_transform {
            let c: [Pos2; 4] = ft
                .corners_world
                .map(|p| self.coords.stage_to_screen(p));
            for i in 0..4 {
                if ft.envelope_mode {
                    paint_dashed_polyline(
                        painter,
                        &[c[i], c[(i + 1) % 4]],
                        5.0,
                        4.0,
                        Stroke::new(1.3, tokens.audio_wave),
                    );
                } else {
                    painter.line_segment([c[i], c[(i + 1) % 4]], Stroke::new(1.2, accent));
                }
            }
            if !ft.envelope_mode {
                let rot_pos = self.coords.stage_to_screen(ft.rotate_handle_world);
                let top_mid = self.coords.stage_to_screen(ft.edge_mids_world[0]);
                painter.line_segment([top_mid, rot_pos], Stroke::new(1.0, accent));
                painter.circle_filled(rot_pos, 4.5, accent);
            }

            for pt in c {
                let hrect = Rect::from_center_size(pt, vec2(if ft.envelope_mode { 8.5 } else { 7.0 }, if ft.envelope_mode { 8.5 } else { 7.0 }));
                painter.rect_filled(hrect, CornerRadius::same(1), if ft.envelope_mode { tokens.audio_wave } else { Color32::WHITE });
                painter.rect_stroke(hrect, CornerRadius::same(1), Stroke::new(1.2, if ft.envelope_mode { Color32::WHITE } else { accent }), StrokeKind::Outside);
            }
            if !ft.envelope_mode {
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
                let is_sel = overlay.selected_nodes.contains(&node.node_ref);
                let r = Rect::from_center_size(p, vec2(if is_sel { 7.5 } else { 6.5 }, if is_sel { 7.5 } else { 6.5 }));
                painter.rect_filled(r, CornerRadius::ZERO, if is_sel { accent } else { Color32::WHITE });
                painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.2, if is_sel { Color32::WHITE } else { accent }), StrokeKind::Outside);
            }
        }
        // Live Pen nodes, handles, close ring, and +/- hover cue.
        for &(anchor, h_in, h_out) in &overlay.live_pen_nodes {
            let ap = self.coords.stage_to_screen(anchor);
            if let Some(hi) = h_in {
                let hip = self.coords.stage_to_screen(hi);
                painter.line_segment([ap, hip], Stroke::new(1.0, tokens.text_secondary));
                painter.circle_filled(hip, 3.2, accent);
            }
            if let Some(ho) = h_out {
                let hop = self.coords.stage_to_screen(ho);
                painter.line_segment([ap, hop], Stroke::new(1.0, tokens.text_secondary));
                painter.circle_filled(hop, 3.2, accent);
            }
            let r = Rect::from_center_size(ap, vec2(6.0, 6.0));
            painter.rect_filled(r, CornerRadius::ZERO, Color32::WHITE);
            painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.3, accent), StrokeKind::Outside);
        }
        if let Some(snap_pt) = overlay.live_pen_close_snap {
            let sp = self.coords.stage_to_screen(snap_pt);
            painter.circle_stroke(sp, 7.5, Stroke::new(1.8, tokens.onion_next));
        }
        if let Some((cue_pt, is_add)) = overlay.pen_hover_cue {
            let cp = self.coords.stage_to_screen(cue_pt) + vec2(10.0, -10.0);
            painter.circle_filled(cp, 6.5, tokens.bg_elevated);
            painter.circle_stroke(cp, 6.5, Stroke::new(1.2, accent));
            painter.text(
                cp,
                egui::Align2::CENTER_CENTER,
                if is_add { "+" } else { "−" },
                egui::FontId::monospace(11.0),
                accent,
            );
        }
        // Live Lasso loop preview.
        if overlay.live_lasso_points.len() >= 2 {
            let lpts: Vec<Pos2> = overlay
                .live_lasso_points
                .iter()
                .map(|&p| self.coords.stage_to_screen(p))
                .collect();
            paint_dashed_polyline(painter, &lpts, 5.0, 4.0, Stroke::new(1.3, accent));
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

        // Gradient Transform (F) gizmo overlay.
        if let Some(gizmo) = &overlay.gradient_gizmo {
            let s = self.coords.stage_to_screen(gizmo.start_world);
            let e = self.coords.stage_to_screen(gizmo.end_world);
            if gizmo.is_radial {
                let rad_px = (e - s).length().max(4.0);
                paint_dashed_polyline(
                    painter,
                    &(0..=32)
                        .map(|i| {
                            let a = (i as f32 / 32.0) * std::f32::consts::TAU;
                            pos2(s.x + a.cos() * rad_px, s.y + a.sin() * rad_px)
                        })
                        .collect::<Vec<_>>(),
                    5.0,
                    4.0,
                    Stroke::new(1.2, accent),
                );
                painter.line_segment([s, e], Stroke::new(1.2, accent));
                painter.circle_filled(s, 5.0, Color32::WHITE);
                painter.circle_stroke(s, 5.0, Stroke::new(1.6, accent));
                let rrect = Rect::from_center_size(e, vec2(8.0, 8.0));
                painter.rect_filled(rrect, CornerRadius::same(1), accent);
                painter.rect_stroke(rrect, CornerRadius::same(1), Stroke::new(1.2, Color32::WHITE), StrokeKind::Outside);
                if let Some(fw) = gizmo.focal_world {
                    let f = self.coords.stage_to_screen(fw);
                    painter.line_segment([s, f], Stroke::new(1.0, tokens.audio_wave));
                    painter.circle_filled(f, 4.0, tokens.audio_wave);
                    painter.circle_stroke(f, 4.0, Stroke::new(1.2, Color32::WHITE));
                }
            } else {
                painter.line_segment([s, e], Stroke::new(1.6, accent));
                painter.circle_filled(s, 5.5, Color32::WHITE);
                painter.circle_stroke(s, 5.5, Stroke::new(1.8, accent));
                let erect = Rect::from_center_size(e, vec2(9.0, 9.0));
                painter.rect_filled(erect, CornerRadius::same(1), accent);
                painter.rect_stroke(erect, CornerRadius::same(1), Stroke::new(1.4, Color32::WHITE), StrokeKind::Outside);
            }
        }

        // Width Tool (U) handles overlay.
        for wh in &overlay.width_handles {
            let spine = self.coords.stage_to_screen(wh.spine_world);
            let left = self.coords.stage_to_screen(wh.left_world);
            let right = self.coords.stage_to_screen(wh.right_world);
            painter.line_segment([left, right], Stroke::new(1.2, accent));
            painter.circle_filled(spine, 3.8, accent);
            painter.circle_stroke(spine, 3.8, Stroke::new(1.0, Color32::WHITE));
            painter.circle_filled(left, 4.2, Color32::WHITE);
            painter.circle_stroke(left, 4.2, Stroke::new(1.4, accent));
            painter.circle_filled(right, 4.2, Color32::WHITE);
            painter.circle_stroke(right, 4.2, Stroke::new(1.4, accent));
        }
    }

    fn paint_stage_grid(&self, painter: &egui::Painter, tokens: &ThemeTokens, base_grid: f64) {
        let mut step = base_grid.max(4.0);
        while step * self.coords.zoom < 10.0 {
            step *= 2.0;
        }
        let w = self.coords.stage_width;
        let h = self.coords.stage_height;
        let col = Color32::from_rgba_unmultiplied(
            tokens.text_muted.r(),
            tokens.text_muted.g(),
            tokens.text_muted.b(),
            52,
        );
        let stroke = Stroke::new(1.0, col);
        let mut x = step;
        while x < w {
            painter.line_segment(
                [
                    self.coords.stage_to_screen(Point::new(x, 0.0)),
                    self.coords.stage_to_screen(Point::new(x, h)),
                ],
                stroke,
            );
            x += step;
        }
        let mut y = step;
        while y < h {
            painter.line_segment(
                [
                    self.coords.stage_to_screen(Point::new(0.0, y)),
                    self.coords.stage_to_screen(Point::new(w, y)),
                ],
                stroke,
            );
            y += step;
        }
    }

    fn paint_user_guides(
        &self,
        painter: &egui::Painter,
        tokens: &ThemeTokens,
        tools: &ToolController,
    ) {
        let col = Color32::from_rgba_unmultiplied(
            tokens.audio_wave.r(),
            tokens.audio_wave.g(),
            tokens.audio_wave.b(),
            175,
        );
        let stroke = Stroke::new(1.0, col);
        let w = self.coords.stage_width;
        let h = self.coords.stage_height;
        for &gx in &tools.snap.guides_x {
            painter.line_segment(
                [
                    self.coords.stage_to_screen(Point::new(gx, -h * 0.5)),
                    self.coords.stage_to_screen(Point::new(gx, h * 1.5)),
                ],
                stroke,
            );
        }
        for &gy in &tools.snap.guides_y {
            painter.line_segment(
                [
                    self.coords.stage_to_screen(Point::new(-w * 0.5, gy)),
                    self.coords.stage_to_screen(Point::new(w * 1.5, gy)),
                ],
                stroke,
            );
        }
    }

    fn paint_rulers(&self, painter: &egui::Painter, rect: Rect, tokens: &ThemeTokens) {
        let bg = Color32::from_rgba_unmultiplied(
            tokens.bg_panel.r(),
            tokens.bg_panel.g(),
            tokens.bg_panel.b(),
            235,
        );
        let top_rect = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + RULER_SIZE));
        let left_rect = Rect::from_min_max(rect.min, pos2(rect.min.x + RULER_SIZE, rect.max.y));
        painter.rect_filled(top_rect, CornerRadius::ZERO, bg);
        painter.rect_filled(left_rect, CornerRadius::ZERO, bg);

        let div_stroke = Stroke::new(1.0, tokens.divider_color());
        painter.line_segment(
            [pos2(top_rect.min.x, top_rect.max.y), top_rect.max],
            div_stroke,
        );
        painter.line_segment(
            [pos2(left_rect.max.x, left_rect.min.y), left_rect.max],
            div_stroke,
        );

        let step = ruler_tick_step(self.coords.zoom);
        let font = egui::FontId::monospace(8.5);
        let tick_stroke = Stroke::new(1.0, tokens.text_muted);

        if self.coords.rotation_rad.abs() < 1e-3 {
            let w0 = self.coords.screen_to_stage(pos2(rect.min.x + RULER_SIZE, rect.min.y));
            let w1 = self.coords.screen_to_stage(pos2(rect.max.x, rect.max.y));
            let min_x = w0.x.min(w1.x);
            let max_x = w0.x.max(w1.x);
            let mut x = (min_x / step).floor() * step;
            while x <= max_x {
                let sx = self.coords.stage_to_screen(Point::new(x, 0.0)).x;
                if sx >= rect.min.x + RULER_SIZE && sx <= rect.max.x {
                    painter.line_segment(
                        [pos2(sx, top_rect.max.y - 6.0), pos2(sx, top_rect.max.y)],
                        tick_stroke,
                    );
                    painter.text(
                        pos2(sx + 2.0, top_rect.min.y + 1.0),
                        egui::Align2::LEFT_TOP,
                        format!("{x:.0}"),
                        font.clone(),
                        tokens.text_muted,
                    );
                }
                x += step;
            }

            let min_y = w0.y.min(w1.y);
            let max_y = w0.y.max(w1.y);
            let mut y = (min_y / step).floor() * step;
            while y <= max_y {
                let sy = self.coords.stage_to_screen(Point::new(0.0, y)).y;
                if sy >= rect.min.y + RULER_SIZE && sy <= rect.max.y {
                    painter.line_segment(
                        [pos2(left_rect.max.x - 6.0, sy), pos2(left_rect.max.x, sy)],
                        tick_stroke,
                    );
                    painter.text(
                        pos2(left_rect.min.x + 2.0, sy + 1.0),
                        egui::Align2::LEFT_TOP,
                        format!("{y:.0}"),
                        font.clone(),
                        tokens.text_muted,
                    );
                }
                y += step;
            }
        }

        // Top-left corner cap
        let corner = Rect::from_min_size(rect.min, vec2(RULER_SIZE, RULER_SIZE));
        painter.rect_filled(corner, CornerRadius::ZERO, tokens.bg_elevated);
        painter.rect_stroke(corner, CornerRadius::ZERO, div_stroke, StrokeKind::Inside);
    }
}

fn create_viewport_wgpu_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("celaryr-stage-viewport-tex"),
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

fn paint_cursor_cue_badge(
    painter: &egui::Painter,
    center: Pos2,
    hint: StageCursorHint,
    tokens: &ThemeTokens,
) {
    let bg = Color32::from_rgba_unmultiplied(
        tokens.bg_elevated.r(),
        tokens.bg_elevated.g(),
        tokens.bg_elevated.b(),
        225,
    );
    painter.circle_filled(center, 7.0, bg);
    painter.circle_stroke(center, 7.0, Stroke::new(1.0, tokens.accent));
    let s = Stroke::new(1.25, tokens.accent);
    match hint {
        StageCursorHint::BendCurve => {
            let pts = vec![
                pos2(center.x - 3.8, center.y + 2.0),
                pos2(center.x - 1.5, center.y - 1.8),
                pos2(center.x + 1.5, center.y - 1.8),
                pos2(center.x + 3.8, center.y + 2.0),
            ];
            painter.add(egui::Shape::line(pts, s));
        }
        StageCursorHint::MoveVertex => {
            let pts = vec![
                pos2(center.x - 3.0, center.y - 3.0),
                pos2(center.x - 3.0, center.y + 2.5),
                pos2(center.x + 3.0, center.y + 2.5),
            ];
            painter.add(egui::Shape::line(pts, s));
        }
        StageCursorHint::Rotate => {
            let r = 3.5;
            let pts: Vec<Pos2> = (0..=8)
                .map(|i| {
                    let a = -0.4 + (i as f32 / 8.0) * std::f32::consts::PI * 1.45;
                    pos2(center.x + r * a.cos(), center.y + r * a.sin())
                })
                .collect();
            painter.add(egui::Shape::line(pts, s));
        }
        StageCursorHint::Skew => {
            painter.line_segment(
                [pos2(center.x - 3.8, center.y - 2.0), pos2(center.x + 3.8, center.y - 2.0)],
                s,
            );
            painter.line_segment(
                [pos2(center.x - 3.8, center.y + 2.0), pos2(center.x + 3.8, center.y + 2.0)],
                s,
            );
        }
        StageCursorHint::AddPoint => {
            painter.line_segment([pos2(center.x - 3.0, center.y), pos2(center.x + 3.0, center.y)], s);
            painter.line_segment([pos2(center.x, center.y - 3.0), pos2(center.x, center.y + 3.0)], s);
        }
        _ => {}
    }
}
