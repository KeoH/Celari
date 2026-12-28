//! Unified right dock panel (`264 px` default) with `[Propiedades | Biblioteca]`
//! segmented toggle, progressive disclosure, linked ColorSwatches, visual cubic Bezier
//! easing curve editor, F8 Convert to Symbol, and audio/bitmap import.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use celaryr_audio::WaveformPeaks;
use celaryr_model::elements::{
    BitmapInstance, ColorEffect, DisplayElement, FillStyle, GradientExtend, GradientStop,
    PathElement, StrokeCap, StrokeJoin, StrokeStyle, StrokeWidthPoint, SymbolInstance, SymbolKind,
    SymbolPlayback, TextAlignment, Transform2D, TweenConfig,
};
use celaryr_model::ids::{
    AudioAssetId, BitmapAssetId, ColorSwatchId, ExternalLibraryId, LayerId, SymbolId,
};
use celaryr_model::project::{BlendMode, ColorRef, ColorRgba8, ColorSwatch, FrameRate, Project};
use celaryr_model::timeline::{KeyframeContent, LayerKind};
use celaryr_model::{
    AddElementCommand, AddSwatchCommand, AssetStore, BreakApartSymbolInstanceCommand,
    CommandHistory, ConvertSelectionToSymbolCommand, DeleteSymbolCommand,
    DuplicateElementsCommand, ExtendLayerToFrameCommand, GroupElementsCommand, LayerStateChange,
    ReplaceKeyframeElementsCommand, SetTweenCommand, UngroupElementsCommand,
    UpdateElementAppearanceCommand, UpdateElementTransformCommand, UpdateLayerStateCommand,
    UpdateShapeStyleCommand, UpdateSwatchCommand, UpdateTextElementCommand,
};
use celaryr_render::{CpuRenderer, StageRenderOptions, unpremultiply_rgba8};
use celaryr_timeline::evaluate_scene;
use celaryr_vector::{EraserMode, GapCloseSize};
use egui::epaint::StrokeKind;
use egui::{
    Color32, ColorImage, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, TextureHandle,
    TextureOptions, Ui, pos2, vec2,
};
use kurbo::Shape;
use peniko::ImageData;

use crate::align::{
    AlignMode, DistributeMode, FlipAxis, apply_align_selection, apply_distribute_selection,
    apply_flip_selection,
};
use crate::app::{
    ArrangeDirection, DEFAULT_JOIN_TOLERANCE_WORLD, ImageFitMode, ImagePlacementRole,
    apply_arrange_selection, apply_join_selected_paths, can_join_selection,
    compute_image_stage_transform, selection_arrange_bounds,
};
use crate::i18n::{InspectorSectionsState, Language};
use crate::icons::{
    paint_align_bottom_icon, paint_align_center_h_icon, paint_align_center_v_icon,
    paint_align_left_icon, paint_align_right_icon, paint_align_top_icon, paint_bool_difference_icon,
    paint_bool_intersect_icon, paint_bool_union_icon, paint_bool_xor_icon,
    paint_bring_forward_icon, paint_bring_to_front_icon, paint_distribute_h_icon,
    paint_distribute_v_icon, paint_flip_h_icon, paint_flip_v_icon, paint_lock_icon,
    paint_send_backward_icon, paint_send_to_back_icon, paint_swap_colors_icon,
};
use crate::path_actions::{
    apply_boolean_combine, apply_convert_lines_to_fills, apply_offset_fill_selection,
    apply_optimize_selection, apply_smooth_selection, apply_straighten_selection,
};
use crate::shortcuts::ToolKind;
use crate::tablet::PressureCurve;
use crate::tools::{BrushPaintMode, FillKind, FreeTransformMode, LassoMode};
use celaryr_vector::{
    BooleanOp, BrushTipShape, NodeCornerMode, PolystarStyle, list_system_font_families,
};
use crate::theme::{
    ThemeTokens, color32_to_rgba8, format_hex_rgb, format_hex_rgba_label, rgba8_to_color32,
};
use crate::tools::{
    LineMode, SelectedSegmentRef, ToolController, element_local_bbox, element_world_bbox,
    selection_world_bbox,
};

/// Segmented tab inside the right Inspector dock panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Propiedades,
    Biblioteca,
}

/// Contextual sub-tabs inside the Properties view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PropertiesSubTab {
    #[default]
    Object,
    Tool,
    Layer,
    Document,
}

/// Returns the localized display name for a [`BlendMode`].
pub fn blend_mode_label(mode: BlendMode, lang: Language) -> &'static str {
    match mode {
        BlendMode::Normal => lang.t("Normal", "Normal"),
        BlendMode::Multiply => lang.t("Multiply", "Multiplicar"),
        BlendMode::Screen => lang.t("Screen", "Trama"),
        BlendMode::Add => lang.t("Add", "Añadir"),
        BlendMode::Overlay => lang.t("Overlay", "Superponer"),
        BlendMode::Darken => lang.t("Darken", "Oscurecer"),
        BlendMode::Lighten => lang.t("Lighten", "Aclarar"),
    }
}

/// Updates `tr.scale_x` / `tr.scale_y` to match a target world `W` and/or `H` computed from `local_bb`.
pub fn apply_transform_wh_update(
    tr: &mut Transform2D,
    local_bb: kurbo::Rect,
    new_w: Option<f64>,
    new_h: Option<f64>,
    lock_aspect: bool,
) {
    let lw = local_bb.width();
    let lh = local_bb.height();
    let sign_x = if tr.scale_x < 0.0 { -1.0 } else { 1.0 };
    let sign_y = if tr.scale_y < 0.0 { -1.0 } else { 1.0 };
    let old_w = (lw * tr.scale_x.abs()).max(1e-3);
    let old_h = (lh * tr.scale_y.abs()).max(1e-3);

    if let Some(target_w) = new_w
        && lw > 1e-3
        && target_w.is_finite()
        && target_w > 0.1
    {
        let ratio = target_w / old_w;
        tr.scale_x = sign_x * (target_w / lw).max(0.001);
        if lock_aspect && lh > 1e-3 {
            tr.scale_y = sign_y * ((old_h * ratio) / lh).max(0.001);
        }
    } else if let Some(target_h) = new_h
        && lh > 1e-3
        && target_h.is_finite()
        && target_h > 0.1
    {
        let ratio = target_h / old_h;
        tr.scale_y = sign_y * (target_h / lh).max(0.001);
        if lock_aspect && lw > 1e-3 {
            tr.scale_x = sign_x * ((old_w * ratio) / lw).max(0.001);
        }
    }
}

/// Item currently being dragged from the Library preview onto the Stage canvas.
#[derive(Debug, Clone)]
pub enum LibraryDragItem {
    Symbol {
        symbol_id: SymbolId,
        name: String,
        tex_id: Option<egui::TextureId>,
    },
    Bitmap {
        asset_id: BitmapAssetId,
        name: String,
        width: u32,
        height: u32,
        tex_id: Option<egui::TextureId>,
    },
}

/// A loaded external master `.clr` / `.clrlib` library opened for browsing & Authortime Sharing.
pub struct LoadedExternalLibrary {
    pub id: ExternalLibraryId,
    pub name: String,
    pub resolved_path: PathBuf,
    pub stored_path: String,
    pub project: Project,
    pub assets: AssetStore,
    pub bitmaps: HashMap<BitmapAssetId, ImageData>,
}

/// Which library is currently displayed in the Inspector's Biblioteca tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibraryViewSource {
    #[default]
    Local,
    External(ExternalLibraryId),
}

/// Actions requested from the Inspector that require App-level asset decoding or audio updates.
#[derive(Debug, Clone, Default)]
pub struct InspectorActions {
    pub import_audio: bool,
    pub import_bitmap: bool,
    pub import_background_image: bool,
    pub import_guide_image: bool,
    pub import_svg: bool,
    pub edit_symbol_in_place: Option<(SymbolId, Transform2D)>,
    pub break_apart_selection: bool,
    pub place_bitmap_role: Option<(BitmapAssetId, ImagePlacementRole, ImageFitMode)>,
    pub open_document_settings: bool,
    pub stage_resized: bool,
    pub open_external_library: bool,
    pub save_library_master: bool,
    pub import_external_symbol: Option<(ExternalLibraryId, SymbolId, bool, bool)>,
    pub import_external_palette: Option<(ExternalLibraryId, bool)>,
    pub sync_all_external_libraries: bool,
    pub sync_single_symbol: Option<SymbolId>,
    pub unlink_symbol: Option<SymbolId>,
    pub close_external_library: Option<ExternalLibraryId>,
    pub status_message: Option<String>,
    pub start_drag: Option<LibraryDragItem>,
    pub sections_changed: bool,
}

/// Target channel when clicking a color swatch tile in the Library palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SwatchApplyTarget {
    #[default]
    Fill,
    Stroke,
}

/// Right Inspector state.
pub struct InspectorPanel {
    pub active_tab: InspectorTab,
    pub props_subtab: PropertiesSubTab,
    props_subtab_pinned: bool,
    last_selection_ids: Vec<celaryr_model::ElementId>,
    last_active_tool: ToolKind,
    pub sections: InspectorSectionsState,
    pub lock_transform_aspect: bool,
    pub offset_amount_px: f64,
    pub smooth_strength: f64,
    pub optimize_tolerance: f64,
    system_fonts: Option<Vec<String>>,
    font_search: String,
    pub swatch_apply_target: SwatchApplyTarget,
    pub new_swatch_name: String,
    pub new_swatch_color: Color32,
    pub symbol_modal_open: bool,
    pub symbol_name_buf: String,
    pub symbol_kind: SymbolKind,
    pub lock_stage_aspect: bool,
    pub align_to_stage: bool,
    pub library_source: LibraryViewSource,
    pub external_import_linked: bool,
    pub external_search: String,
    symbol_thumbs: HashMap<SymbolId, (u64, TextureHandle)>,
    bitmap_thumbs: HashMap<BitmapAssetId, TextureHandle>,
    layer_name_edit_id: Option<LayerId>,
    layer_name_buf: String,
}

impl std::fmt::Debug for InspectorPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InspectorPanel")
            .field("active_tab", &self.active_tab)
            .field("swatch_apply_target", &self.swatch_apply_target)
            .field("symbol_modal_open", &self.symbol_modal_open)
            .field("symbol_thumbs_count", &self.symbol_thumbs.len())
            .field("bitmap_thumbs_count", &self.bitmap_thumbs.len())
            .finish()
    }
}

impl Default for InspectorPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl InspectorPanel {
    pub fn new() -> Self {
        Self {
            active_tab: InspectorTab::Propiedades,
            props_subtab: PropertiesSubTab::Tool,
            props_subtab_pinned: false,
            last_selection_ids: Vec::new(),
            last_active_tool: ToolKind::Selection,
            sections: InspectorSectionsState::default(),
            lock_transform_aspect: true,
            offset_amount_px: 4.0,
            smooth_strength: 0.55,
            optimize_tolerance: 1.5,
            system_fonts: None,
            font_search: String::new(),
            swatch_apply_target: SwatchApplyTarget::Fill,
            new_swatch_name: String::new(),
            new_swatch_color: Color32::from_rgb(0x4D, 0xB6, 0xAC),
            symbol_modal_open: false,
            symbol_name_buf: "Symbol_1".to_string(),
            symbol_kind: SymbolKind::Graphic,
            lock_stage_aspect: true,
            align_to_stage: false,
            library_source: LibraryViewSource::Local,
            external_import_linked: true,
            external_search: String::new(),
            symbol_thumbs: HashMap::new(),
            bitmap_thumbs: HashMap::new(),
            layer_name_edit_id: None,
            layer_name_buf: String::new(),
        }
    }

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
        waveforms: &HashMap<AudioAssetId, WaveformPeaks>,
        scene_idx: usize,
        layer_idx: usize,
        current_frame: u32,
    ) -> InspectorActions {
        self.show_with_visibility(
            ui,
            tokens,
            lang,
            project,
            history,
            tools,
            bitmaps,
            waveforms,
            scene_idx,
            layer_idx,
            current_frame,
            true,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_with_visibility(
        &mut self,
        ui: &mut Ui,
        tokens: &ThemeTokens,
        lang: Language,
        project: &mut Project,
        history: &mut CommandHistory,
        tools: &mut ToolController,
        bitmaps: &HashMap<BitmapAssetId, ImageData>,
        waveforms: &HashMap<AudioAssetId, WaveformPeaks>,
        scene_idx: usize,
        layer_idx: usize,
        current_frame: u32,
        show_properties: bool,
        show_library: bool,
    ) -> InspectorActions {
        self.show_with_external_libraries(
            ui,
            tokens,
            lang,
            project,
            history,
            tools,
            bitmaps,
            waveforms,
            &[],
            scene_idx,
            layer_idx,
            current_frame,
            show_properties,
            show_library,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_with_external_libraries(
        &mut self,
        ui: &mut Ui,
        tokens: &ThemeTokens,
        lang: Language,
        project: &mut Project,
        history: &mut CommandHistory,
        tools: &mut ToolController,
        bitmaps: &HashMap<BitmapAssetId, ImageData>,
        waveforms: &HashMap<AudioAssetId, WaveformPeaks>,
        external_libraries: &[LoadedExternalLibrary],
        scene_idx: usize,
        layer_idx: usize,
        current_frame: u32,
        show_properties: bool,
        show_library: bool,
    ) -> InspectorActions {
        let mut actions = InspectorActions::default();

        if !show_properties && !show_library {
            return actions;
        }

        if show_properties && show_library {
            // Top segmented control: [Properties | Library]
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 6.0) * 0.5;
                if ui
                    .add_sized(
                        [w, 26.0],
                        egui::Button::new(lang.t("Properties", "Propiedades"))
                            .selected(self.active_tab == InspectorTab::Propiedades),
                    )
                    .clicked()
                {
                    self.active_tab = InspectorTab::Propiedades;
                }
                if ui
                    .add_sized(
                        [w, 26.0],
                        egui::Button::new(lang.t("Library", "Biblioteca"))
                            .selected(self.active_tab == InspectorTab::Biblioteca),
                    )
                    .clicked()
                {
                    self.active_tab = InspectorTab::Biblioteca;
                }
            });
            ui.separator();
        } else if show_properties {
            self.active_tab = InspectorTab::Propiedades;
            ui.label(
                RichText::new(lang.t("Properties", "Propiedades"))
                    .strong()
                    .size(12.5)
                    .color(tokens.text_primary),
            );
            ui.separator();
        } else {
            self.active_tab = InspectorTab::Biblioteca;
            ui.label(
                RichText::new(lang.t("Library", "Biblioteca"))
                    .strong()
                    .size(12.5)
                    .color(tokens.text_primary),
            );
            ui.separator();
        }

        egui::ScrollArea::vertical()
            .id_salt("inspector_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| match self.active_tab {
                InspectorTab::Propiedades => {
                    self.show_properties(
                        ui,
                        tokens,
                        lang,
                        project,
                        history,
                        tools,
                        scene_idx,
                        layer_idx,
                        current_frame,
                        &mut actions,
                    );
                }
                InspectorTab::Biblioteca => {
                    self.show_library(
                        ui,
                        tokens,
                        lang,
                        project,
                        history,
                        tools,
                        bitmaps,
                        waveforms,
                        external_libraries,
                        scene_idx,
                        layer_idx,
                        current_frame,
                        &mut actions,
                    );
                }
            });

        // F8 Convert to Symbol Modal
        if self.symbol_modal_open {
            let mut open = self.symbol_modal_open;
            let mut confirm = false;
            egui::Window::new(lang.t("Convert to Symbol (F8)", "Convertir en Símbolo (F8)"))
                .id(egui::Id::NULL.with("celaryr_convert_symbol_window"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .show(ui.ctx(), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(lang.t("Name:", "Nombre:"));
                        let resp = ui.text_edit_singleline(&mut self.symbol_name_buf);
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            confirm = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(lang.t("Type:", "Tipo:"));
                        ui.selectable_value(&mut self.symbol_kind, SymbolKind::Graphic, "Graphic");
                        ui.selectable_value(
                            &mut self.symbol_kind,
                            SymbolKind::MovieClip,
                            "MovieClip",
                        );
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button(lang.t("Create Symbol", "Crear Símbolo")).clicked() {
                            confirm = true;
                        }
                        if ui.button(lang.t("Cancel", "Cancelar")).clicked() {
                            self.symbol_modal_open = false;
                        }
                    });
                });
            if confirm {
                if let Some((scene_id, layer_id)) =
                    scene_layer_ids(project, scene_idx, layer_idx)
                    && !tools.selected_ids.is_empty()
                {
                    let pivot = selection_world_bbox(
                        project,
                        scene_idx,
                        layer_idx,
                        current_frame,
                        &tools.selected_ids,
                    )
                    .map(|bb| [bb.center().x, bb.center().y])
                    .unwrap_or([
                        f64::from(project.settings.width) * 0.5,
                        f64::from(project.settings.height) * 0.5,
                    ]);
                    let sym_name = if self.symbol_name_buf.trim().is_empty() {
                        format!(
                            "{}_{}",
                            lang.t("Symbol", "Simbolo"),
                            project.library.symbols.len() + 1
                        )
                    } else {
                        self.symbol_name_buf.trim().to_string()
                    };
                    let cmd = ConvertSelectionToSymbolCommand::new(
                        scene_id,
                        layer_id,
                        current_frame,
                        tools.selected_ids.clone(),
                        sym_name.clone(),
                        self.symbol_kind,
                        pivot,
                    );
                    let instance_id = cmd.instance_id();
                    if history.execute(Box::new(cmd), project).is_ok() {
                        tools.select_only(instance_id);
                        tools.active_tool = ToolKind::Selection;
                        actions.status_message = Some(match lang {
                            Language::English => {
                                format!("Symbol '{sym_name}' created and saved to Library")
                            }
                            Language::Spanish => {
                                format!("Símbolo '{sym_name}' creado y guardado en Biblioteca")
                            }
                        });
                    }
                }
                self.symbol_modal_open = false;
            }
            if !open {
                self.symbol_modal_open = false;
            }
        }

        actions
    }

    pub fn ensure_system_fonts(&mut self) -> &[String] {
        if self.system_fonts.is_none() {
            self.system_fonts = Some(list_system_font_families());
        }
        self.system_fonts.as_deref().unwrap_or(&[])
    }

    #[allow(clippy::too_many_arguments)]
    fn show_properties(
        &mut self,
        ui: &mut Ui,
        tokens: &ThemeTokens,
        lang: Language,
        project: &mut Project,
        history: &mut CommandHistory,
        tools: &mut ToolController,
        scene_idx: usize,
        layer_idx: usize,
        current_frame: u32,
        actions: &mut InspectorActions,
    ) {
        // Non-intrusive contextual sub-tab auto-switch.
        let sel_changed = tools.selected_ids != self.last_selection_ids;
        let tool_changed = tools.active_tool != self.last_active_tool;
        if sel_changed {
            if !tools.selected_ids.is_empty() && !self.props_subtab_pinned {
                self.props_subtab = PropertiesSubTab::Object;
            } else if tools.selected_ids.is_empty()
                && self.props_subtab == PropertiesSubTab::Object
                && !self.props_subtab_pinned
            {
                self.props_subtab = PropertiesSubTab::Tool;
            }
            self.last_selection_ids = tools.selected_ids.clone();
        } else if tool_changed
            && tools.selected_ids.is_empty()
            && !self.props_subtab_pinned
            && !matches!(
                tools.active_tool,
                ToolKind::Selection | ToolKind::Subselection | ToolKind::FreeTransform
            )
        {
            self.props_subtab = PropertiesSubTab::Tool;
        }
        if tool_changed {
            self.last_active_tool = tools.active_tool;
        }

        // Contextual sub-tab bar: [ Object | Tool | Layer | Doc ]
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let btn_w = ((ui.available_width() - 6.0) * 0.25).max(46.0);
            for (tab, label) in [
                (PropertiesSubTab::Object, lang.t("Object", "Objeto")),
                (PropertiesSubTab::Tool, lang.t("Tool", "Herr.")),
                (PropertiesSubTab::Layer, lang.t("Layer", "Capa")),
                (PropertiesSubTab::Document, lang.t("Doc", "Doc")),
            ] {
                let selected = self.props_subtab == tab;
                let resp = ui.add_sized(
                    [btn_w, 22.0],
                    egui::Button::new(RichText::new(label).size(11.0).strong()).selected(selected),
                );
                let resp = if tab == PropertiesSubTab::Tool {
                    resp.on_hover_text(lang.t("Active Tool settings", "Ajustes de herramienta activa"))
                } else {
                    resp
                };
                if resp.clicked() {
                    self.props_subtab = tab;
                    self.props_subtab_pinned =
                        matches!(tab, PropertiesSubTab::Layer | PropertiesSubTab::Document);
                }
            }
        });
        ui.add_space(4.0);

        let used_colors = collect_project_custom_colors(project);
        let has_selected_vector = project
            .scenes
            .get(scene_idx)
            .and_then(|s| s.timeline.layers.get(layer_idx))
            .and_then(|l| l.keyframe_at(current_frame))
            .and_then(|(_, kf)| kf.content.as_vector())
            .is_some_and(|els| {
                els.iter().any(|e| {
                    tools.selected_ids.contains(&e.id())
                        && matches!(e, DisplayElement::VectorObject(_))
                })
            });

        // 1. Selected Element Properties (Object sub-tab)
        if self.props_subtab == PropertiesSubTab::Object && tools.selected_ids.is_empty() {
            section_card(ui, tokens, lang.t("OBJECT", "OBJETO"), |ui| {
                ui.label(
                    RichText::new(lang.t(
                        "No element selected on the Stage.",
                        "No hay ningún elemento seleccionado en el escenario.",
                    ))
                    .size(11.0)
                    .color(tokens.text_secondary),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.small_button(lang.t("Tool settings", "Herramienta")).clicked() {
                        self.props_subtab = PropertiesSubTab::Tool;
                    }
                    if ui.small_button(lang.t("Document", "Documento")).clicked() {
                        self.props_subtab = PropertiesSubTab::Document;
                        self.props_subtab_pinned = true;
                    }
                });
            });
        }
        if self.props_subtab == PropertiesSubTab::Object
            && let Some(primary_id) = tools.selected_ids.first().copied()
        {
            section_card(ui, tokens, lang.t("SELECTION", "SELECCIÓN"), |ui| {
                ui.horizontal(|ui| {
                    ui.label(match lang {
                        Language::English => format!("{} selected", tools.selected_ids.len()),
                        Language::Spanish => format!("{} seleccionado(s)", tools.selected_ids.len()),
                    });
                    if ui
                        .small_button(lang.t("Duplicate", "Duplicar"))
                        .on_hover_text(lang.t("Duplicate selection (Ctrl+D)", "Duplicar selección (Ctrl+D)"))
                        .clicked()
                        && let Some((scene_id, layer_id)) =
                            scene_layer_ids(project, scene_idx, layer_idx)
                    {
                        let before_len = project
                            .scenes
                            .get(scene_idx)
                            .and_then(|s| s.timeline.layers.get(layer_idx))
                            .and_then(|l| l.keyframe_at(current_frame))
                            .and_then(|(_, kf)| kf.content.as_vector())
                            .map(|els| els.len())
                            .unwrap_or(0);
                        let cmd = DuplicateElementsCommand::new(
                            scene_id,
                            layer_id,
                            current_frame,
                            tools.selected_ids.clone(),
                            [24.0, 24.0],
                        );
                        if history.execute(Box::new(cmd), project).is_ok()
                            && let Some(els) = project
                                .scenes
                                .get(scene_idx)
                                .and_then(|s| s.timeline.layers.get(layer_idx))
                                .and_then(|l| l.keyframe_at(current_frame))
                                .and_then(|(_, kf)| kf.content.as_vector())
                            && els.len() > before_len
                        {
                            tools.selected_ids =
                                els[before_len..].iter().map(|e| e.id()).collect();
                            actions.status_message = Some(
                                lang.t("Selection duplicated", "Selección duplicada").to_string(),
                            );
                        }
                    }
                    if ui
                        .small_button(lang.t("F8 Symbol", "F8 Símbolo"))
                        .on_hover_text(lang.t(
                            "Convert selection into a reusable Symbol (F8)",
                            "Convertir selección en Símbolo reutilizable (F8)",
                        ))
                        .clicked()
                    {
                        let count = project.library.symbols.len() + 1;
                        self.symbol_name_buf = format!("{}_{count}", lang.t("Symbol", "Simbolo"));
                        self.symbol_modal_open = true;
                    }
                });

                let (can_fwd, can_bwd, order_pos, can_join) = {
                    let layer = project
                        .scenes
                        .get(scene_idx)
                        .and_then(|s| s.timeline.layers.get(layer_idx));
                    let locked = layer.is_some_and(|l| l.locked);
                    let els = layer
                        .and_then(|l| l.keyframe_at(current_frame))
                        .and_then(|(_, kf)| kf.content.as_vector());
                    let (fwd, bwd) = if locked {
                        (false, false)
                    } else {
                        els.map(|e| selection_arrange_bounds(e, &tools.selected_ids))
                            .unwrap_or((false, false))
                    };
                    let join = !locked
                        && els.is_some_and(|e| {
                            can_join_selection(
                                e,
                                &tools.selected_ids,
                                DEFAULT_JOIN_TOLERANCE_WORLD,
                            )
                        });
                    let pos = if tools.selected_ids.len() == 1 {
                        els.and_then(|e| {
                            e.iter()
                                .position(|el| el.id() == primary_id)
                                .map(|idx| (idx + 1, e.len()))
                        })
                    } else {
                        None
                    };
                    (fwd, bwd, pos, join)
                };
                let mut arrange_req: Option<ArrangeDirection> = None;
                let (sel_vec_count, has_multi_shape_grp) = project
                    .scenes
                    .get(scene_idx)
                    .and_then(|s| s.timeline.layers.get(layer_idx))
                    .filter(|l| !l.locked)
                    .and_then(|l| l.keyframe_at(current_frame))
                    .and_then(|(_, kf)| kf.content.as_vector())
                    .map(|els| {
                        let vc = els
                            .iter()
                            .filter(|e| {
                                tools.selected_ids.contains(&e.id())
                                    && matches!(e, DisplayElement::VectorObject(_))
                            })
                            .count();
                        let multi = els.iter().any(|e| {
                            tools.selected_ids.contains(&e.id())
                                && matches!(e, DisplayElement::VectorObject(g) if g.shapes.len() > 1)
                        });
                        (vc, multi)
                    })
                    .unwrap_or((0, false));
                if can_join
                    && ui
                        .small_button(lang.t(
                            "Join Paths (Ctrl+Shift+J)",
                            "Unir trazos (Ctrl+Shift+J)",
                        ))
                        .on_hover_text(lang.t(
                            "Merge touching endpoints of selected open paths into a single shape",
                            "Fusiona los vértices cercanos de los trazos abiertos seleccionados en una sola forma",
                        ))
                        .clicked()
                {
                    let fill_on_close = tools.settings.build_fill();
                    match apply_join_selected_paths(
                        project,
                        history,
                        scene_idx,
                        layer_idx,
                        current_frame,
                        &mut tools.selected_ids,
                        fill_on_close,
                        DEFAULT_JOIN_TOLERANCE_WORLD,
                    ) {
                        Some((_, closed)) if closed > 0 => {
                            actions.status_message = Some(
                                lang.t(
                                    "Paths joined and closed into a single shape",
                                    "Trazos unidos y cerrados en una sola forma",
                                )
                                .to_string(),
                            );
                        }
                        Some(_) => {
                            actions.status_message = Some(
                                lang.t(
                                    "Vertices merged into a single path",
                                    "Vértices fusionados en un solo trazo",
                                )
                                .to_string(),
                            );
                        }
                        None => {}
                    }
                }

                let selected_el = project
                    .scenes
                    .get(scene_idx)
                    .and_then(|s| s.timeline.layers.get(layer_idx))
                    .and_then(|l| l.keyframe_at(current_frame))
                    .and_then(|(_, kf)| kf.content.as_vector())
                    .and_then(|els| els.iter().find(|e| e.id() == primary_id))
                    .cloned();

                // --- Accordion 1: Style ---
                if let Some(ref el) = selected_el {
                    let style_open_changed = collapsible_section_card(
                        ui,
                        tokens,
                        "insp_sec_style",
                        lang.t("STYLE", "ESTILO"),
                        &mut self.sections.style,
                        |ui| {
                    if let DisplayElement::VectorObject(group) = &el
                        && let Some(shape) = group.shapes.first()
                    {
                        if group.is_drawing_object {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(lang.t("Object Drawing", "Objeto de Dibujo"))
                                        .size(10.5)
                                        .strong()
                                        .color(tokens.accent),
                                );
                                if ui
                                    .small_button(lang.t("Break Apart (Ctrl+B)", "Combinar (Ctrl+B)"))
                                    .clicked()
                                {
                                    actions.break_apart_selection = true;
                                }
                            });
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(lang.t("Shape Style", "Estilo de forma"))
                                .size(11.0)
                                .color(tokens.text_secondary),
                        );
                        let mut new_fill = shape.fill.clone();
                        let mut new_stroke = shape.stroke.clone();
                        let mut fill_changed = false;
                        let mut stroke_toggled = false;
                        let mut stroke_color_changed = false;
                        let mut stroke_width_changed = false;
                        let mut stroke_cap_changed = false;
                        let mut stroke_join_changed = false;
                        let mut stroke_dash_changed = false;
                        let mut stroke_profile_changed = false;
                        let mut reset_all_segments = false;
                        let mut swapped_fill_stroke = false;
                        let mut segment_edit_target: Option<(usize, Option<ColorRef>)> = None;

                        // Fill toggle + Solid/Linear/Radial selector + Swap button
                        let mut has_fill = new_fill.is_some();
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut has_fill, lang.t("Fill", "Relleno")).changed() {
                                new_fill = has_fill.then(|| {
                                    let bb = shape.path.to_kurbo().bounding_box();
                                    let stage_bb = kurbo::Rect::new(
                                        0.0,
                                        0.0,
                                        f64::from(project.settings.width),
                                        f64::from(project.settings.height),
                                    );
                                    tools
                                        .settings
                                        .build_fill_for_bounds(bb, stage_bb)
                                        .unwrap_or(FillStyle::Solid(tools.settings.fill_color))
                                });
                                tools.settings.use_fill = has_fill;
                                fill_changed = true;
                            }
                            if let Some(FillStyle::Solid(ref mut fill_ref)) = new_fill {
                                let changed = color_ref_picker(
                                    ui,
                                    lang,
                                    ("sel_fill", group.id, shape.id),
                                    "",
                                    fill_ref,
                                    &project.library.swatches,
                                    &used_colors,
                                    true,
                                );
                                if changed {
                                    tools.settings.fill_color = *fill_ref;
                                    tools.settings.use_fill = true;
                                    fill_changed = true;
                                }
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_tool_button(
                                    ui,
                                    tokens,
                                    vec2(24.0, 20.0),
                                    true,
                                    lang.t(
                                        "Swap fill and stroke colors",
                                        "Intercambiar color de relleno y trazo",
                                    ),
                                    paint_swap_colors_icon,
                                ) {
                                    let f_col = match &new_fill {
                                        Some(FillStyle::Solid(c)) => *c,
                                        _ => tools.settings.fill_color,
                                    };
                                    let s_col = new_stroke
                                        .as_ref()
                                        .map(|s| s.color)
                                        .unwrap_or(tools.settings.stroke_color);
                                    if let Some(FillStyle::Solid(ref mut f)) = new_fill {
                                        *f = s_col;
                                    } else {
                                        new_fill = Some(FillStyle::Solid(s_col));
                                    }
                                    if let Some(ref mut st) = new_stroke {
                                        st.color = f_col;
                                    } else {
                                        let mut st = tools.settings.build_stroke().unwrap_or_else(|| {
                                            StrokeStyle::new(f_col, 3.0)
                                        });
                                        st.color = f_col;
                                        new_stroke = Some(st);
                                    }
                                    tools.settings.fill_color = s_col;
                                    tools.settings.stroke_color = f_col;
                                    tools.settings.use_fill = true;
                                    tools.settings.use_stroke = true;
                                    swapped_fill_stroke = true;
                                }
                            });
                        });

                        if has_fill {
                            let cur_kind = match &new_fill {
                                Some(FillStyle::LinearGradient { .. }) => FillKind::LinearGradient,
                                Some(FillStyle::RadialGradient { .. }) => FillKind::RadialGradient,
                                _ => FillKind::Solid,
                            };
                            let mut next_kind = cur_kind;
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut next_kind, FillKind::Solid, lang.t("Solid", "Sólido"));
                                ui.selectable_value(&mut next_kind, FillKind::LinearGradient, lang.t("Linear", "Lineal"));
                                ui.selectable_value(&mut next_kind, FillKind::RadialGradient, lang.t("Radial", "Radial"));
                            });
                            if next_kind != cur_kind {
                                let bb = shape.path.to_kurbo().bounding_box();
                                let existing_stops = match &new_fill {
                                    Some(FillStyle::LinearGradient { stops, .. })
                                    | Some(FillStyle::RadialGradient { stops, .. })
                                        if stops.len() >= 2 =>
                                    {
                                        stops.clone()
                                    }
                                    Some(FillStyle::Solid(c)) => vec![
                                        GradientStop { offset: 0.0, color: *c },
                                        GradientStop {
                                            offset: 1.0,
                                            color: ColorRef::Literal(ColorRgba8::new(0x3A, 0x5B, 0xA0, 255)),
                                        },
                                    ],
                                    _ => tools.settings.gradient_stops.clone(),
                                };
                                let existing_extend = match &new_fill {
                                    Some(FillStyle::LinearGradient { extend, .. })
                                    | Some(FillStyle::RadialGradient { extend, .. }) => *extend,
                                    _ => tools.settings.gradient_extend,
                                };
                                new_fill = Some(match next_kind {
                                    FillKind::Solid => FillStyle::Solid(
                                        existing_stops
                                            .first()
                                            .map(|s| s.color)
                                            .unwrap_or(tools.settings.fill_color),
                                    ),
                                    FillKind::LinearGradient => {
                                        let mid_y = (bb.y0 + bb.y1) * 0.5;
                                        FillStyle::LinearGradient {
                                            start: [bb.x0, mid_y],
                                            end: [bb.x1.max(bb.x0 + 16.0), mid_y],
                                            stops: existing_stops,
                                            extend: existing_extend,
                                        }
                                    }
                                    FillKind::RadialGradient => FillStyle::RadialGradient {
                                        center: [(bb.x0 + bb.x1) * 0.5, (bb.y0 + bb.y1) * 0.5],
                                        radius: (bb.width().max(bb.height()) * 0.5).max(16.0),
                                        focal_point: None,
                                        stops: existing_stops,
                                        extend: existing_extend,
                                    },
                                });
                                tools.settings.fill_kind = next_kind;
                                fill_changed = true;
                            }
                            match &mut new_fill {
                                Some(FillStyle::LinearGradient { stops, extend, .. })
                                | Some(FillStyle::RadialGradient { stops, extend, .. }) => {
                                    if paint_gradient_editor(
                                        ui,
                                        tokens,
                                        lang,
                                        ("sel_grad", group.id, shape.id),
                                        stops,
                                        extend,
                                        &project.library.swatches,
                                        &used_colors,
                                    ) {
                                        tools.settings.gradient_stops = stops.clone();
                                        tools.settings.gradient_extend = *extend;
                                        fill_changed = true;
                                    }
                                    if ui
                                        .small_button(lang.t("Edit handles (F)", "Editar tiradores (F)"))
                                        .clicked()
                                    {
                                        tools.active_tool = ToolKind::GradientTransform;
                                    }
                                }
                                _ => {}
                            }
                        }

                        // Stroke toggle + straight-alpha color picker + width presets/slider + cap/join
                        let mut has_stroke = new_stroke.is_some();
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut has_stroke, lang.t("Stroke", "Trazo")).changed() {
                                new_stroke = has_stroke.then(|| {
                                    tools.settings.build_stroke().unwrap_or_else(|| {
                                        StrokeStyle::new(tools.settings.stroke_color, 3.0)
                                    })
                                });
                                tools.settings.use_stroke = has_stroke;
                                stroke_toggled = true;
                            }
                            if let Some(ref mut st) = new_stroke {
                                let changed = color_ref_picker(
                                    ui,
                                    lang,
                                    ("sel_stroke", group.id, shape.id),
                                    "",
                                    &mut st.color,
                                    &project.library.swatches,
                                    &used_colors,
                                    true,
                                );
                                if changed {
                                    tools.settings.stroke_color = st.color;
                                    tools.settings.use_stroke = true;
                                    stroke_color_changed = true;
                                }
                            }
                        });

                        // Quick swatch strip targeting the selected shape/segment
                        let active_seg_for_shape = tools.selected_segment.filter(|seg| {
                            seg.group_id == group.id && seg.shape_id == shape.id
                        });
                        if let Some((quick_color, to_fill)) = paint_selection_quick_swatch_strip(
                            ui,
                            tokens,
                            lang,
                            new_fill.as_ref(),
                            new_stroke.as_ref(),
                            active_seg_for_shape,
                            &project.library.swatches,
                            &used_colors,
                        ) {
                            if to_fill {
                                new_fill = Some(FillStyle::Solid(quick_color));
                                tools.settings.fill_color = quick_color;
                                tools.settings.use_fill = true;
                                fill_changed = true;
                            } else if let Some(seg_ref) = active_seg_for_shape {
                                segment_edit_target = Some((seg_ref.segment_index, Some(quick_color)));
                                tools.settings.stroke_color = quick_color;
                            } else {
                                if let Some(ref mut st) = new_stroke {
                                    st.color = quick_color;
                                    stroke_color_changed = true;
                                } else {
                                    let mut st = tools.settings.build_stroke().unwrap_or_else(|| {
                                        StrokeStyle::new(quick_color, 3.0)
                                    });
                                    st.color = quick_color;
                                    new_stroke = Some(st);
                                    stroke_toggled = true;
                                }
                                tools.settings.stroke_color = quick_color;
                                tools.settings.use_stroke = true;
                            }
                        }

                        if let Some(ref mut st) = new_stroke {
                            ui.add_space(2.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                for preset in [1.0_f64, 2.0, 4.0, 8.0, 14.0, 24.0] {
                                    let selected = (st.width - preset).abs() < 0.35;
                                    let (chip_rect, chip_resp) =
                                        ui.allocate_exact_size(vec2(34.0, 22.0), Sense::click());
                                    let p = ui.painter_at(chip_rect);
                                    p.rect_filled(
                                        chip_rect,
                                        CornerRadius::same(4),
                                        if selected {
                                            tokens.bg_hover
                                        } else {
                                            tokens.bg_panel
                                        },
                                    );
                                    p.rect_stroke(
                                        chip_rect,
                                        CornerRadius::same(4),
                                        Stroke::new(
                                            if selected { 1.4 } else { 1.0 },
                                            if selected {
                                                tokens.accent
                                            } else {
                                                tokens.divider_color()
                                            },
                                        ),
                                        StrokeKind::Inside,
                                    );
                                    let line_w = (preset as f32 * 0.45).clamp(1.0, 10.0);
                                    let y = chip_rect.center().y;
                                    p.line_segment(
                                        [
                                            pos2(chip_rect.left() + 6.0, y),
                                            pos2(chip_rect.right() - 6.0, y),
                                        ],
                                        Stroke::new(line_w, tokens.text_primary),
                                    );
                                    if chip_resp
                                        .on_hover_text(format!("{preset:.0} px"))
                                        .clicked()
                                    {
                                        st.width = preset;
                                        tools.settings.stroke_width = preset;
                                        stroke_width_changed = true;
                                    }
                                }
                            });
                            if ui
                                .add(
                                    egui::Slider::new(&mut st.width, 0.5..=48.0)
                                        .text(lang.t("Width", "Grosor")),
                                )
                                .changed()
                            {
                                tools.settings.stroke_width = st.width;
                                stroke_width_changed = true;
                            }
                            if paint_cap_selector(ui, tokens, lang, &mut st.cap) {
                                tools.settings.stroke_cap = st.cap;
                                stroke_cap_changed = true;
                            }
                            if paint_join_selector(ui, tokens, lang, &mut st.join) {
                                tools.settings.stroke_join = st.join;
                                stroke_join_changed = true;
                            }
                            if paint_dash_presets(ui, tokens, lang, &mut st.dash_pattern) {
                                tools.settings.stroke_dash_pattern = st.dash_pattern.clone();
                                stroke_dash_changed = true;
                            }
                            if paint_width_profile_presets(ui, tokens, lang, &mut st.width_profile) {
                                tools.settings.stroke_width_profile = st.width_profile.clone();
                                stroke_profile_changed = true;
                            }
                            if ui
                                .small_button(lang.t("Width Tool (U)", "Herramienta de Anchura (U)"))
                                .clicked()
                            {
                                tools.active_tool = ToolKind::WidthTool;
                            }

                            // Per-Segment Stroke Color Editor
                            let seg_count = shape.path.to_kurbo().segments().count();
                            if let Some(seg) = tools.selected_segment
                                && seg.group_id == group.id
                                && seg.shape_id == shape.id
                                && seg.segment_index >= seg_count
                            {
                                tools.selected_segment = None;
                            }
                            if seg_count > 0 {
                                ui.add_space(4.0);
                                let active_seg_idx = tools
                                    .selected_segment
                                    .filter(|seg| {
                                        seg.group_id == group.id
                                            && seg.shape_id == shape.id
                                            && seg.segment_index < seg_count
                                    })
                                    .map(|seg| seg.segment_index);

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(match lang {
                                            Language::English => format!("Stroke Segments ({seg_count})"),
                                            Language::Spanish => format!("Segmentos del trazo ({seg_count})"),
                                        })
                                        .size(11.0)
                                        .color(tokens.text_secondary),
                                    );
                                    if !st.segment_colors.is_empty() {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button(lang.t("Reset", "Restablecer"))
                                                    .on_hover_text(lang.t(
                                                        "Clear all per-segment colors and restore base stroke color",
                                                        "Elimina los colores por segmento y restaura el color base",
                                                    ))
                                                    .clicked()
                                                {
                                                    reset_all_segments = true;
                                                }
                                            },
                                        );
                                    }
                                });

                                if let Some(seg_idx) = active_seg_idx {
                                    egui::Frame::NONE
                                        .fill(tokens.bg_panel)
                                        .stroke(Stroke::new(1.2, tokens.accent))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(egui::Margin::same(6))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(match lang {
                                                        Language::English => {
                                                            format!("Segment #{}", seg_idx + 1)
                                                        }
                                                        Language::Spanish => {
                                                            format!("Segmento #{}", seg_idx + 1)
                                                        }
                                                    })
                                                    .strong()
                                                    .size(11.0)
                                                    .color(tokens.accent),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .small_button("×")
                                                            .on_hover_text(lang.t(
                                                                "Deselect segment",
                                                                "Deseleccionar segmento",
                                                            ))
                                                            .clicked()
                                                        {
                                                            tools.selected_segment = None;
                                                        }
                                                        if st.segment_colors.contains_key(&seg_idx)
                                                            && ui
                                                                .small_button("↺")
                                                                .on_hover_text(lang.t(
                                                                    "Reset segment to base stroke color",
                                                                    "Restablecer segmento al color base",
                                                                ))
                                                                .clicked()
                                                        {
                                                            segment_edit_target =
                                                                Some((seg_idx, None));
                                                        }
                                                    },
                                                );
                                            });
                                            let mut seg_col = st.color_for_segment(seg_idx);
                                            if color_ref_picker(
                                                ui,
                                                lang,
                                                ("active_seg", group.id, shape.id, seg_idx),
                                                "",
                                                &mut seg_col,
                                                &project.library.swatches,
                                                &used_colors,
                                                true,
                                            ) {
                                                segment_edit_target =
                                                    Some((seg_idx, Some(seg_col)));
                                            }
                                        });
                                }

                                let default_open = seg_count <= 8
                                    || active_seg_idx.is_some()
                                    || !st.segment_colors.is_empty();
                                egui::CollapsingHeader::new(
                                    RichText::new(lang.t(
                                        "Edit each segment",
                                        "Editar cada segmento",
                                    ))
                                    .size(10.5)
                                    .color(tokens.text_secondary),
                                )
                                .id_salt(("seg_list", group.id, shape.id))
                                .default_open(default_open)
                                .show(ui, |ui| {
                                    let mut show_rows = |ui: &mut Ui| {
                                        for seg_idx in 0..seg_count {
                                            let is_sel = active_seg_idx == Some(seg_idx);
                                            let is_overridden =
                                                st.segment_colors.contains_key(&seg_idx);
                                            let effective_ref = st.color_for_segment(seg_idx);
                                            let resolved =
                                                effective_ref.resolve(&project.library.swatches);
                                            ui.push_id(
                                                ("seg_row", group.id, shape.id, seg_idx),
                                                |ui| {
                                                    ui.horizontal(|ui| {
                                                        if ui
                                                            .selectable_label(
                                                                is_sel,
                                                                RichText::new(format!(
                                                                    "#{}",
                                                                    seg_idx + 1
                                                                ))
                                                                .monospace()
                                                                .size(11.0),
                                                            )
                                                            .on_hover_text(lang.t(
                                                                "Highlight segment on stage",
                                                                "Resaltar segmento en el escenario",
                                                            ))
                                                            .clicked()
                                                        {
                                                            tools.selected_segment =
                                                                Some(SelectedSegmentRef {
                                                                    group_id: group.id,
                                                                    shape_id: shape.id,
                                                                    segment_index: seg_idx,
                                                                });
                                                        }

                                                        let mut srgba = resolved.to_u8_array();
                                                        if ui
                                                            .color_edit_button_srgba_unmultiplied(
                                                                &mut srgba,
                                                            )
                                                            .changed()
                                                        {
                                                            segment_edit_target = Some((
                                                                seg_idx,
                                                                Some(ColorRef::Literal(
                                                                    ColorRgba8::new(
                                                                        srgba[0],
                                                                        srgba[1],
                                                                        srgba[2],
                                                                        srgba[3],
                                                                    ),
                                                                )),
                                                            ));
                                                        }

                                                        let is_transp = resolved.a == 0;
                                                        if transparent_toggle_button(
                                                            ui,
                                                            tokens,
                                                            lang,
                                                            is_transp,
                                                        ) {
                                                            if is_transp {
                                                                segment_edit_target =
                                                                    Some((seg_idx, None));
                                                            } else {
                                                                segment_edit_target = Some((
                                                                    seg_idx,
                                                                    Some(ColorRef::Literal(
                                                                        ColorRgba8::TRANSPARENT,
                                                                    )),
                                                                ));
                                                            }
                                                        }

                                                        ui.label(
                                                            RichText::new(format_hex_rgba_label(
                                                                resolved,
                                                            ))
                                                            .monospace()
                                                            .size(10.0)
                                                            .color(if is_overridden {
                                                                tokens.text_primary
                                                            } else {
                                                                tokens.text_muted
                                                            }),
                                                        );

                                                        if is_overridden
                                                            && ui
                                                                .small_button("↺")
                                                                .on_hover_text(lang.t(
                                                                    "Reset to base color",
                                                                    "Restablecer al color base",
                                                                ))
                                                                .clicked()
                                                        {
                                                            segment_edit_target =
                                                                Some((seg_idx, None));
                                                        }
                                                    });
                                                },
                                            );
                                        }
                                    };

                                    if seg_count > 8 {
                                        egui::ScrollArea::vertical()
                                            .id_salt(("seg_scroll", group.id, shape.id))
                                            .max_height(180.0)
                                            .show(ui, show_rows);
                                    } else {
                                        show_rows(ui);
                                    }
                                });
                            }
                        }

                        // Close open path helper button
                        let is_closed = shape
                            .path
                            .elements
                            .iter()
                            .any(|e| matches!(e, PathElement::ClosePath));
                        if !is_closed
                            && shape.path.elements.len() >= 3
                            && ui
                                .small_button(lang.t("Close shape", "Cerrar forma"))
                                .on_hover_text(lang.t(
                                    "Closes the open path so it can be filled cleanly",
                                    "Cierra el trazado abierto para rellenarlo limpiamente",
                                ))
                                .clicked()
                            && let Some((scene_id, layer_id)) =
                                scene_layer_ids(project, scene_idx, layer_idx)
                            && let Some(mut updated_els) = project
                                .scenes
                                .get(scene_idx)
                                .and_then(|s| s.timeline.layers.get(layer_idx))
                                .and_then(|l| l.keyframe_at(current_frame))
                                .and_then(|(_, kf)| kf.content.as_vector())
                                .map(|els| els.to_vec())
                        {
                            for uel in &mut updated_els {
                                if let DisplayElement::VectorObject(ug) = uel
                                    && ug.id == group.id
                                    && let Some(us) = ug.shapes.iter_mut().find(|s| s.id == shape.id)
                                {
                                    us.path.elements.push(PathElement::ClosePath);
                                    if us.fill.is_none() && tools.settings.use_fill {
                                        us.fill = Some(FillStyle::Solid(tools.settings.fill_color));
                                    }
                                }
                            }
                            let cmd = ReplaceKeyframeElementsCommand::new(
                                scene_id,
                                layer_id,
                                current_frame,
                                updated_els,
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }

                        // Apply granular style edits to ALL shapes in ALL selected VectorObjects
                        // without clobbering unrelated fill/stroke channels across multi-selection.
                        let any_bulk_stroke_edit = stroke_toggled
                            || stroke_color_changed
                            || stroke_width_changed
                            || stroke_cap_changed
                            || stroke_join_changed
                            || stroke_dash_changed
                            || stroke_profile_changed
                            || reset_all_segments;

                        if (fill_changed || any_bulk_stroke_edit || swapped_fill_stroke)
                            && let Some((scene_id, layer_id)) =
                                scene_layer_ids(project, scene_idx, layer_idx)
                        {
                            let targets: Vec<(
                                celaryr_model::ElementId,
                                celaryr_model::ElementId,
                                Option<FillStyle>,
                                Option<StrokeStyle>,
                            )> = project
                                .scenes
                                .get(scene_idx)
                                .and_then(|s| s.timeline.layers.get(layer_idx))
                                .and_then(|l| l.keyframe_at(current_frame))
                                .and_then(|(_, kf)| kf.content.as_vector())
                                .map(|els| {
                                    els.iter()
                                        .filter(|e| tools.selected_ids.contains(&e.id()))
                                        .filter_map(|e| match e {
                                            DisplayElement::VectorObject(g) => Some(g),
                                            _ => None,
                                        })
                                        .flat_map(|g| {
                                            g.shapes.iter().map(move |s| {
                                                (g.id, s.id, s.fill.clone(), s.stroke.clone())
                                            })
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();

                            for (gid, sid, cur_fill, cur_stroke) in targets {
                                let next_fill = if fill_changed || swapped_fill_stroke {
                                    new_fill.clone()
                                } else {
                                    cur_fill
                                };
                                let next_stroke = if swapped_fill_stroke {
                                    new_stroke.clone()
                                } else if stroke_toggled {
                                    if let Some(ref proto) = new_stroke {
                                        Some(cur_stroke.unwrap_or_else(|| proto.clone()))
                                    } else {
                                        None
                                    }
                                } else if any_bulk_stroke_edit {
                                    match (cur_stroke, new_stroke.as_ref()) {
                                        (Some(mut st), Some(proto)) => {
                                            if stroke_color_changed {
                                                st.color = proto.color;
                                            }
                                            if stroke_width_changed {
                                                st.width = proto.width;
                                            }
                                            if stroke_cap_changed {
                                                st.cap = proto.cap;
                                            }
                                            if stroke_join_changed {
                                                st.join = proto.join;
                                            }
                                            if stroke_dash_changed {
                                                st.dash_pattern = proto.dash_pattern.clone();
                                            }
                                            if stroke_profile_changed {
                                                st.width_profile = proto.width_profile.clone();
                                            }
                                            if reset_all_segments {
                                                st.clear_all_segment_colors();
                                            }
                                            Some(st)
                                        }
                                        (None, Some(proto)) => Some(proto.clone()),
                                        (cur, None) => cur,
                                    }
                                } else {
                                    cur_stroke
                                };
                                let cmd = UpdateShapeStyleCommand::new(
                                    scene_id,
                                    layer_id,
                                    current_frame,
                                    gid,
                                    sid,
                                    next_fill,
                                    next_stroke,
                                );
                                let _ = history.execute(Box::new(cmd), project);
                            }
                        }

                        if let Some((seg_idx, maybe_color)) = segment_edit_target
                            && let Some((scene_id, layer_id)) =
                                scene_layer_ids(project, scene_idx, layer_idx)
                        {
                            let mut st = shape.stroke.clone().unwrap_or_else(|| {
                                tools.settings.build_stroke().unwrap_or_else(|| {
                                    StrokeStyle::new(tools.settings.stroke_color, 3.0)
                                })
                            });
                            match maybe_color {
                                Some(color) => st.set_segment_color(seg_idx, color),
                                None => st.clear_segment_color(seg_idx),
                            }
                            let cmd = UpdateShapeStyleCommand::new(
                                scene_id,
                                layer_id,
                                current_frame,
                                group.id,
                                shape.id,
                                shape.fill.clone(),
                                Some(st),
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                    }

                    if let DisplayElement::SymbolInstance(sym_inst) = &el {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(lang.t("Symbol Instance", "Instancia de Símbolo"))
                                .size(11.0)
                                .color(tokens.text_secondary),
                        );
                        if let Some(sym) = project.library.symbols.get(&sym_inst.symbol_id) {
                            ui.label(format!("{}: {}", lang.t("Symbol", "Símbolo"), sym.name));
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .small_button(lang.t("Edit Symbol", "Editar Símbolo"))
                                .on_hover_text(lang.t(
                                    "Opens this symbol for in-place editing (Esc to exit)",
                                    "Abre este símbolo para editarlo in situ (Esc para salir)",
                                ))
                                .clicked()
                            {
                                actions.edit_symbol_in_place =
                                    Some((sym_inst.symbol_id, sym_inst.transform));
                            }
                            if ui
                                .small_button(lang.t("Break Apart (Ctrl+B)", "Romper (Ctrl+B)"))
                                .on_hover_text(lang.t(
                                    "Decomposes the instance into editable vector shapes",
                                    "Descompone la instancia en formas vectoriales editables",
                                ))
                                .clicked()
                                && let Some((scene_id, layer_id)) =
                                    scene_layer_ids(project, scene_idx, layer_idx)
                            {
                                let cmd = BreakApartSymbolInstanceCommand::new(
                                    scene_id,
                                    layer_id,
                                    current_frame,
                                    primary_id,
                                );
                                if history.execute(Box::new(cmd), project).is_ok() {
                                    tools.clear_selection();
                                    actions.status_message = Some(
                                        lang.t(
                                            "Symbol instance broken apart into editable shapes",
                                            "Instancia de símbolo descompuesta en formas editables",
                                        )
                                        .to_string(),
                                    );
                                }
                            }
                        });
                        let mut playback = sym_inst.playback;
                        let mut first_frame = sym_inst.first_frame;
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(
                                    matches!(playback, SymbolPlayback::Loop),
                                    "Loop",
                                )
                                .clicked()
                            {
                                playback = SymbolPlayback::Loop;
                            }
                            if ui
                                .selectable_label(
                                    matches!(playback, SymbolPlayback::PlayOnce),
                                    "1x",
                                )
                                .clicked()
                            {
                                playback = SymbolPlayback::PlayOnce;
                            }
                            if ui
                                .selectable_label(
                                    matches!(playback, SymbolPlayback::SingleFrame { .. }),
                                    lang.t("Single", "Fijo"),
                                )
                                .clicked()
                            {
                                playback = SymbolPlayback::SingleFrame {
                                    frame: first_frame,
                                };
                            }
                        });
                        if let SymbolPlayback::SingleFrame { ref mut frame } = playback {
                            ui.add(egui::DragValue::new(frame).prefix(lang.t("Frame: ", "Fotograma: ")));
                        } else {
                            ui.add(egui::DragValue::new(&mut first_frame).prefix(lang.t("Start: ", "Inicio: ")));
                        }
                        if (playback != sym_inst.playback || first_frame != sym_inst.first_frame)
                            && let Some(els) = project
                                .scenes
                                .get_mut(scene_idx)
                                .and_then(|s| s.timeline.layers.get_mut(layer_idx))
                                .and_then(|l| l.keyframe_at_mut(current_frame))
                                .and_then(|(_, kf)| kf.content.as_vector_mut())
                            && let Some(DisplayElement::SymbolInstance(inst)) =
                                els.iter_mut().find(|e| e.id() == primary_id)
                        {
                            inst.playback = playback;
                            inst.first_frame = first_frame;
                        }

                        // Color Effects & Blend Mode (Animate parity)
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(lang.t("Color Effect & Blend", "Efecto de Color y Fusión"))
                                .size(11.0)
                                .color(tokens.text_secondary),
                        );
                        let mut new_effect = sym_inst.color_effect;
                        let mut new_blend = sym_inst.blend_mode;
                        let mut opacity_pct = (new_effect.alpha.clamp(0.0, 1.0) * 100.0).round();
                        let mut brightness_pct =
                            (new_effect.brightness.clamp(-1.0, 1.0) * 100.0).round();
                        let mut tint_pct = (new_effect.tint_amount.clamp(0.0, 1.0) * 100.0).round();
                        let mut app_changed = false;

                        if ui
                            .add(
                                egui::Slider::new(&mut opacity_pct, 0.0..=100.0)
                                    .suffix("%")
                                    .text(lang.t("Opacity", "Opacidad")),
                            )
                            .changed()
                        {
                            new_effect.alpha = opacity_pct / 100.0;
                            app_changed = true;
                        }
                        if ui
                            .add(
                                egui::Slider::new(&mut brightness_pct, -100.0..=100.0)
                                    .suffix("%")
                                    .text(lang.t("Brightness", "Brillo")),
                            )
                            .changed()
                        {
                            new_effect.brightness = brightness_pct / 100.0;
                            app_changed = true;
                        }
                        let mut has_tint = new_effect.tint_color.is_some();
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut has_tint, lang.t("Tint", "Tinte")).changed() {
                                new_effect.tint_color =
                                    has_tint.then_some(tools.settings.fill_color);
                                if has_tint && new_effect.tint_amount <= 0.0 {
                                    new_effect.tint_amount = 0.5;
                                    tint_pct = 50.0;
                                }
                                app_changed = true;
                            }
                            if let Some(ref mut tint_ref) = new_effect.tint_color
                                && color_ref_picker(
                                    ui,
                                    lang,
                                    ("sym_tint", sym_inst.id),
                                    "",
                                    tint_ref,
                                    &project.library.swatches,
                                    &used_colors,
                                    true,
                                )
                            {
                                app_changed = true;
                            }
                        });
                        if has_tint
                            && ui
                                .add(
                                    egui::Slider::new(&mut tint_pct, 0.0..=100.0)
                                        .suffix("%")
                                        .text(lang.t("Tint %", "Tinte %")),
                                )
                                .changed()
                        {
                            new_effect.tint_amount = tint_pct / 100.0;
                            app_changed = true;
                        }
                        ui.horizontal(|ui| {
                            ui.label(lang.t("Blend:", "Fusión:"));
                            egui::ComboBox::from_id_salt(("sym_blend", sym_inst.id))
                                .selected_text(blend_mode_label(new_blend, lang))
                                .show_ui(ui, |ui| {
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
                                            .selectable_label(new_blend == mode, blend_mode_label(mode, lang))
                                            .clicked()
                                        {
                                            new_blend = mode;
                                            app_changed = true;
                                        }
                                    }
                                });
                        });
                        if app_changed
                            && let Some((scene_id, layer_id)) =
                                scene_layer_ids(project, scene_idx, layer_idx)
                        {
                            let cmd = UpdateElementAppearanceCommand::new(
                                scene_id,
                                layer_id,
                                current_frame,
                                primary_id,
                                new_effect,
                                new_blend,
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                    }

                    if let DisplayElement::Text(text_el) = &el {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(lang.t("Text Element", "Elemento de Texto"))
                                .size(11.0)
                                .color(tokens.text_secondary),
                        );
                        let mut updated = text_el.clone();
                        let mut text_changed = false;
                        if ui
                            .add(egui::TextEdit::multiline(&mut updated.text).desired_rows(2))
                            .changed()
                        {
                            text_changed = true;
                        }
                        ui.horizontal(|ui| {
                            ui.label(lang.t("Font:", "Fuente:"));
                            if self.system_fonts.is_none() {
                                self.system_fonts = Some(list_system_font_families());
                            }
                            let fonts = self.system_fonts.as_deref().unwrap_or(&[]);
                            if searchable_font_picker(
                                ui,
                                lang,
                                ("sel_text_font", text_el.id),
                                &mut updated.font_family,
                                &mut self.font_search,
                                fonts,
                            ) {
                                text_changed = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            for preset in ["Sans", "Serif", "Monospace"] {
                                if ui
                                    .selectable_label(
                                        updated.font_family.eq_ignore_ascii_case(preset),
                                        preset,
                                    )
                                    .clicked()
                                {
                                    updated.font_family = preset.to_string();
                                    text_changed = true;
                                }
                            }
                        });
                        if ui
                            .add(
                                egui::Slider::new(&mut updated.font_size, 6.0..=240.0)
                                    .text(lang.t("Size", "Tamaño")),
                            )
                            .changed()
                        {
                            text_changed = true;
                        }
                        if color_ref_picker(
                            ui,
                            lang,
                            ("sel_text_col", text_el.id),
                            lang.t("Color", "Color"),
                            &mut updated.color,
                            &project.library.swatches,
                            &used_colors,
                            true,
                        ) {
                            text_changed = true;
                        }
                        ui.horizontal(|ui| {
                            ui.label(lang.t("Align:", "Alineación:"));
                            for (mode, lbl) in [
                                (TextAlignment::Left, "L"),
                                (TextAlignment::Center, "C"),
                                (TextAlignment::Right, "R"),
                            ] {
                                if ui
                                    .selectable_label(updated.alignment == mode, lbl)
                                    .clicked()
                                    && updated.alignment != mode
                                {
                                    updated.alignment = mode;
                                    text_changed = true;
                                }
                            }
                        });
                        let mut has_wrap = updated.max_width.is_some();
                        ui.horizontal(|ui| {
                            if ui
                                .checkbox(&mut has_wrap, lang.t("Wrap width", "Ancho ajuste"))
                                .changed()
                            {
                                updated.max_width = has_wrap.then_some(320.0);
                                text_changed = true;
                            }
                            if let Some(ref mut mw) = updated.max_width
                                && ui
                                    .add(egui::DragValue::new(mw).range(20.0..=2000.0).speed(4.0))
                                    .changed()
                            {
                                text_changed = true;
                            }
                        });
                        if ui
                            .small_button(lang.t("Break Apart (Ctrl+B)", "Romper en curvas (Ctrl+B)"))
                            .clicked()
                        {
                            actions.break_apart_selection = true;
                        }
                        if text_changed
                            && let Some((scene_id, layer_id)) =
                                scene_layer_ids(project, scene_idx, layer_idx)
                        {
                            let cmd = UpdateTextElementCommand::new(
                                scene_id,
                                layer_id,
                                current_frame,
                                primary_id,
                                updated,
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                    }

                    if let DisplayElement::BitmapInstance(bmp) = &el {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(lang.t("Image / Bitmap", "Imagen / Bitmap"))
                                .size(11.0)
                                .color(tokens.text_secondary),
                        );
                        if let Some(meta) = project.library.bitmap_assets.get(&bmp.asset_id).cloned() {
                            ui.label(
                                RichText::new(format!("{} ({}×{} px)", meta.name, meta.width, meta.height))
                                    .size(11.0)
                                    .color(tokens.text_muted),
                            );
                            ui.horizontal_wrapped(|ui| {
                                for (mode, label) in [
                                    (ImageFitMode::Contain, lang.t("Fit", "Ajustar")),
                                    (ImageFitMode::Cover, lang.t("Fill", "Rellenar")),
                                    (ImageFitMode::Stretch, lang.t("Stretch", "Estirar")),
                                    (ImageFitMode::OriginalCentered, "1:1"),
                                ] {
                                    if ui.small_button(label).clicked()
                                        && let Some((scene_id, layer_id)) =
                                            scene_layer_ids(project, scene_idx, layer_idx)
                                    {
                                        let tr = compute_image_stage_transform(
                                            meta.width,
                                            meta.height,
                                            project.settings.width,
                                            project.settings.height,
                                            mode,
                                        );
                                        let cmd = UpdateElementTransformCommand::new(
                                            scene_id,
                                            layer_id,
                                            current_frame,
                                            primary_id,
                                            tr,
                                        );
                                        let _ = history.execute(Box::new(cmd), project);
                                    }
                                }
                            });
                        }

                        let mut new_effect = bmp.color_effect;
                        let mut new_blend = bmp.blend_mode;
                        let mut opacity_pct = (new_effect.alpha.clamp(0.0, 1.0) * 100.0).round();
                        let mut brightness_pct = (new_effect.brightness.clamp(-1.0, 1.0) * 100.0).round();
                        let mut app_changed = false;

                        if ui
                            .add(
                                egui::Slider::new(&mut opacity_pct, 0.0..=100.0)
                                    .suffix("%")
                                    .text(lang.t("Opacity", "Opacidad")),
                            )
                            .changed()
                        {
                            new_effect.alpha = opacity_pct / 100.0;
                            app_changed = true;
                        }
                        if ui
                            .add(
                                egui::Slider::new(&mut brightness_pct, -100.0..=100.0)
                                    .suffix("%")
                                    .text(lang.t("Brightness", "Brillo")),
                            )
                            .changed()
                        {
                            new_effect.brightness = brightness_pct / 100.0;
                            app_changed = true;
                        }
                        ui.horizontal(|ui| {
                            ui.label(lang.t("Blend:", "Fusión:"));
                            egui::ComboBox::from_id_salt(("bmp_blend", bmp.id))
                                .selected_text(blend_mode_label(new_blend, lang))
                                .show_ui(ui, |ui| {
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
                                            .selectable_label(new_blend == mode, blend_mode_label(mode, lang))
                                            .clicked()
                                        {
                                            new_blend = mode;
                                            app_changed = true;
                                        }
                                    }
                                });
                        });
                        if app_changed
                            && let Some((scene_id, layer_id)) =
                                scene_layer_ids(project, scene_idx, layer_idx)
                        {
                            let cmd = UpdateElementAppearanceCommand::new(
                                scene_id,
                                layer_id,
                                current_frame,
                                primary_id,
                                new_effect,
                                new_blend,
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                    }
                        },
                    );
                    actions.sections_changed |= style_open_changed;

                    // --- Accordion 2: Transform ---
                    if let Some(mut tr) = el.transform().copied() {
                        let orig = tr;
                        let local_bb = element_local_bbox(&el, project);
                        let world_bb = element_world_bbox(&el, project);
                        let mut cur_w = world_bb.width().max(0.0);
                        let mut cur_h = world_bb.height().max(0.0);
                        let mut tr_changed = false;
                        let tr_open_changed = collapsible_section_card(
                            ui,
                            tokens,
                            "insp_sec_transform",
                            lang.t("TRANSFORM", "TRANSFORMACIÓN"),
                            &mut self.sections.transform,
                            |ui| {
                                egui::Grid::new("sel_transform_grid")
                                    .num_columns(2)
                                    .spacing([8.0, 4.0])
                                    .show(ui, |ui| {
                                        ui.label("X / Y");
                                        ui.horizontal(|ui| {
                                            tr_changed |= ui
                                                .add(
                                                    egui::DragValue::new(&mut tr.x)
                                                        .speed(1.0)
                                                        .prefix("X: "),
                                                )
                                                .changed();
                                            tr_changed |= ui
                                                .add(
                                                    egui::DragValue::new(&mut tr.y)
                                                        .speed(1.0)
                                                        .prefix("Y: "),
                                                )
                                                .changed();
                                        });
                                        ui.end_row();

                                        ui.label("W / H");
                                        ui.horizontal(|ui| {
                                            let w_resp = ui.add(
                                                egui::DragValue::new(&mut cur_w)
                                                    .range(0.1..=16384.0)
                                                    .speed(1.0)
                                                    .prefix("W: "),
                                            );
                                            let h_resp = ui.add(
                                                egui::DragValue::new(&mut cur_h)
                                                    .range(0.1..=16384.0)
                                                    .speed(1.0)
                                                    .prefix("H: "),
                                            );
                                            if w_resp.changed() {
                                                apply_transform_wh_update(
                                                    &mut tr,
                                                    local_bb,
                                                    Some(cur_w),
                                                    None,
                                                    self.lock_transform_aspect,
                                                );
                                                tr_changed = true;
                                            } else if h_resp.changed() {
                                                apply_transform_wh_update(
                                                    &mut tr,
                                                    local_bb,
                                                    None,
                                                    Some(cur_h),
                                                    self.lock_transform_aspect,
                                                );
                                                tr_changed = true;
                                            }
                                            let locked = self.lock_transform_aspect;
                                            if icon_tool_button(
                                                ui,
                                                tokens,
                                                vec2(20.0, 20.0),
                                                true,
                                                lang.t(
                                                    "Lock aspect ratio",
                                                    "Bloquear proporción",
                                                ),
                                                |p, c, col| {
                                                    paint_lock_icon(
                                                        p,
                                                        c,
                                                        if locked { tokens.accent } else { col },
                                                        locked,
                                                    );
                                                },
                                            ) {
                                                self.lock_transform_aspect = !locked;
                                            }
                                        });
                                        ui.end_row();

                                        ui.label(lang.t("Scale", "Escala"));
                                        ui.horizontal(|ui| {
                                            let mut sx_pct = tr.scale_x * 100.0;
                                            let mut sy_pct = tr.scale_y * 100.0;
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut sx_pct)
                                                        .speed(1.0)
                                                        .suffix("%"),
                                                )
                                                .changed()
                                            {
                                                tr.scale_x = sx_pct / 100.0;
                                                tr_changed = true;
                                            }
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut sy_pct)
                                                        .speed(1.0)
                                                        .suffix("%"),
                                                )
                                                .changed()
                                            {
                                                tr.scale_y = sy_pct / 100.0;
                                                tr_changed = true;
                                            }
                                        });
                                        ui.end_row();

                                        ui.label(lang.t("Rotation", "Rotación"));
                                        let mut deg = tr.rotation.to_degrees();
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut deg)
                                                    .speed(1.0)
                                                    .suffix("°"),
                                            )
                                            .changed()
                                        {
                                            tr.rotation = deg.to_radians();
                                            tr_changed = true;
                                        }
                                        ui.end_row();

                                        ui.label(lang.t("Skew", "Sesgo"));
                                        ui.horizontal(|ui| {
                                            let mut skx = tr.skew_x.atan().to_degrees();
                                            let mut sky = tr.skew_y.atan().to_degrees();
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut skx)
                                                        .range(-85.0..=85.0)
                                                        .speed(0.5)
                                                        .prefix("X: ")
                                                        .suffix("°"),
                                                )
                                                .changed()
                                            {
                                                tr.skew_x = skx.to_radians().tan();
                                                tr_changed = true;
                                            }
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut sky)
                                                        .range(-85.0..=85.0)
                                                        .speed(0.5)
                                                        .prefix("Y: ")
                                                        .suffix("°"),
                                                )
                                                .changed()
                                            {
                                                tr.skew_y = sky.to_radians().tan();
                                                tr_changed = true;
                                            }
                                        });
                                        ui.end_row();
                                    });

                                ui.add_space(2.0);
                                let pivot_resp = egui::CollapsingHeader::new(
                                    RichText::new(lang.t("Pivot", "Pivote"))
                                        .size(10.5)
                                        .color(tokens.text_secondary),
                                )
                                .id_salt("insp_sec_pivot")
                                .open(Some(self.sections.pivot))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        tr_changed |= ui
                                            .add(
                                                egui::DragValue::new(&mut tr.pivot_x)
                                                    .speed(1.0)
                                                    .prefix("PX: "),
                                            )
                                            .changed();
                                        tr_changed |= ui
                                            .add(
                                                egui::DragValue::new(&mut tr.pivot_y)
                                                    .speed(1.0)
                                                    .prefix("PY: "),
                                            )
                                            .changed();
                                    });
                                });
                                if pivot_resp.header_response.clicked() {
                                    self.sections.pivot = !self.sections.pivot;
                                    actions.sections_changed = true;
                                }
                            },
                        );
                        actions.sections_changed |= tr_open_changed;
                        if (tr_changed || tr != orig)
                            && let Some((scene_id, layer_id)) =
                                scene_layer_ids(project, scene_idx, layer_idx)
                        {
                            let cmd = UpdateElementTransformCommand::new(
                                scene_id,
                                layer_id,
                                current_frame,
                                primary_id,
                                tr,
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                    }

                    // --- Accordion 3: Align & Order ---
                    let align_open_changed = collapsible_section_card(
                        ui,
                        tokens,
                        "insp_sec_align_order",
                        lang.t("ALIGN & ORDER", "ALINEAR Y ORDEN"),
                        &mut self.sections.align_order,
                        |ui| {
                            ui.horizontal(|ui| {
                                let order_label = match order_pos {
                                    Some((pos, total)) => match lang {
                                        Language::English => format!("Order {pos}/{total}"),
                                        Language::Spanish => format!("Orden {pos}/{total}"),
                                    },
                                    None => lang.t("Order", "Orden").to_string(),
                                };
                                ui.label(
                                    RichText::new(order_label)
                                        .size(11.0)
                                        .color(tokens.text_secondary),
                                );
                                if icon_tool_button(
                                    ui,
                                    tokens,
                                    vec2(24.0, 22.0),
                                    can_fwd,
                                    lang.t(
                                        "Bring to Front (Ctrl+Shift+↑)",
                                        "Traer al frente (Ctrl+Shift+↑)",
                                    ),
                                    paint_bring_to_front_icon,
                                ) {
                                    arrange_req = Some(ArrangeDirection::BringToFront);
                                }
                                if icon_tool_button(
                                    ui,
                                    tokens,
                                    vec2(24.0, 22.0),
                                    can_fwd,
                                    lang.t("Bring Forward (Ctrl+↑)", "Traer adelante (Ctrl+↑)"),
                                    paint_bring_forward_icon,
                                ) {
                                    arrange_req = Some(ArrangeDirection::BringForward);
                                }
                                if icon_tool_button(
                                    ui,
                                    tokens,
                                    vec2(24.0, 22.0),
                                    can_bwd,
                                    lang.t("Send Backward (Ctrl+↓)", "Enviar atrás (Ctrl+↓)"),
                                    paint_send_backward_icon,
                                ) {
                                    arrange_req = Some(ArrangeDirection::SendBackward);
                                }
                                if icon_tool_button(
                                    ui,
                                    tokens,
                                    vec2(24.0, 22.0),
                                    can_bwd,
                                    lang.t(
                                        "Send to Back (Ctrl+Shift+↓)",
                                        "Enviar al fondo (Ctrl+Shift+↓)",
                                    ),
                                    paint_send_to_back_icon,
                                ) {
                                    arrange_req = Some(ArrangeDirection::SendToBack);
                                }
                            });
                            if let Some(dir) = arrange_req {
                                apply_arrange_selection(
                                    project,
                                    history,
                                    scene_idx,
                                    layer_idx,
                                    current_frame,
                                    &tools.selected_ids,
                                    dir,
                                );
                            }

                            if sel_vec_count >= 2 || has_multi_shape_grp {
                                ui.horizontal(|ui| {
                                    if sel_vec_count >= 2
                                        && ui
                                            .small_button(lang.t("Group (Ctrl+G)", "Agrupar (Ctrl+G)"))
                                            .clicked()
                                        && let Some((scene_id, layer_id)) =
                                            scene_layer_ids(project, scene_idx, layer_idx)
                                    {
                                        let cmd = GroupElementsCommand::new(
                                            scene_id,
                                            layer_id,
                                            current_frame,
                                            tools.selected_ids.clone(),
                                        );
                                        let gid = cmd.grouped_id();
                                        if history.execute(Box::new(cmd), project).is_ok() {
                                            tools.select_only(gid);
                                        }
                                    }
                                    if has_multi_shape_grp
                                        && ui
                                            .small_button(lang.t("Ungroup", "Desagrupar"))
                                            .on_hover_text(lang.t(
                                                "Ungroup selected objects (Ctrl+Shift+G)",
                                                "Desagrupar objetos seleccionados (Ctrl+Shift+G)",
                                            ))
                                            .clicked()
                                        && let Some((scene_id, layer_id)) =
                                            scene_layer_ids(project, scene_idx, layer_idx)
                                    {
                                        let before_ids: HashSet<celaryr_model::ElementId> = project
                                            .scenes
                                            .get(scene_idx)
                                            .and_then(|s| s.timeline.layers.get(layer_idx))
                                            .and_then(|l| l.keyframe_at(current_frame))
                                            .and_then(|(_, kf)| kf.content.as_vector())
                                            .map(|els| els.iter().map(|e| e.id()).collect())
                                            .unwrap_or_default();
                                        let cmd = UngroupElementsCommand::new(
                                            scene_id,
                                            layer_id,
                                            current_frame,
                                            tools.selected_ids.clone(),
                                        );
                                        if history.execute(Box::new(cmd), project).is_ok()
                                            && let Some(els) = project
                                                .scenes
                                                .get(scene_idx)
                                                .and_then(|s| s.timeline.layers.get(layer_idx))
                                                .and_then(|l| l.keyframe_at(current_frame))
                                                .and_then(|(_, kf)| kf.content.as_vector())
                                        {
                                            tools.selected_ids = els
                                                .iter()
                                                .map(|e| e.id())
                                                .filter(|id| !before_ids.contains(id))
                                                .collect();
                                        }
                                    }
                                });
                            }

                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(lang.t("Align", "Alinear"))
                                        .size(11.0)
                                        .color(tokens.text_secondary),
                                );
                                ui.checkbox(&mut self.align_to_stage, lang.t("Stage", "Escenario"))
                                    .on_hover_text(lang.t(
                                        "Align relative to Stage bounds",
                                        "Alinear respecto al tamaño del escenario",
                                    ));
                            });
                            let to_stage = self.align_to_stage;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
                                let align_items: [(AlignMode, &str, &str, fn(&egui::Painter, Pos2, Color32)); 6] = [
                                    (AlignMode::Left, "Align Left", "Alinear a la izquierda", paint_align_left_icon),
                                    (AlignMode::CenterH, "Align Center Horizontally", "Centrar horizontalmente", paint_align_center_h_icon),
                                    (AlignMode::Right, "Align Right", "Alinear a la derecha", paint_align_right_icon),
                                    (AlignMode::Top, "Align Top", "Alinear arriba", paint_align_top_icon),
                                    (AlignMode::CenterV, "Align Center Vertically", "Centrar verticalmente", paint_align_center_v_icon),
                                    (AlignMode::Bottom, "Align Bottom", "Alinear abajo", paint_align_bottom_icon),
                                ];
                                for (mode, tip_en, tip_es, paint_fn) in align_items {
                                    if icon_tool_button(
                                        ui,
                                        tokens,
                                        vec2(26.0, 24.0),
                                        true,
                                        lang.t(tip_en, tip_es),
                                        paint_fn,
                                    ) {
                                        apply_align_selection(
                                            project,
                                            history,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            &tools.selected_ids,
                                            mode,
                                            to_stage,
                                        );
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = vec2(4.0, 3.0);
                                if icon_tool_button(
                                    ui,
                                    tokens,
                                    vec2(26.0, 24.0),
                                    true,
                                    lang.t("Flip Horizontally", "Voltear horizontalmente"),
                                    paint_flip_h_icon,
                                ) {
                                    apply_flip_selection(
                                        project,
                                        history,
                                        scene_idx,
                                        layer_idx,
                                        current_frame,
                                        &tools.selected_ids,
                                        FlipAxis::Horizontal,
                                    );
                                }
                                if icon_tool_button(
                                    ui,
                                    tokens,
                                    vec2(26.0, 24.0),
                                    true,
                                    lang.t("Flip Vertically", "Voltear verticalmente"),
                                    paint_flip_v_icon,
                                ) {
                                    apply_flip_selection(
                                        project,
                                        history,
                                        scene_idx,
                                        layer_idx,
                                        current_frame,
                                        &tools.selected_ids,
                                        FlipAxis::Vertical,
                                    );
                                }
                                if tools.selected_ids.len() >= 3 {
                                    ui.separator();
                                    if icon_tool_button(
                                        ui,
                                        tokens,
                                        vec2(26.0, 24.0),
                                        true,
                                        lang.t(
                                            "Distribute Horizontally",
                                            "Distribuir horizontalmente",
                                        ),
                                        paint_distribute_h_icon,
                                    ) {
                                        apply_distribute_selection(
                                            project,
                                            history,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            &tools.selected_ids,
                                            DistributeMode::Horizontal,
                                        );
                                    }
                                    if icon_tool_button(
                                        ui,
                                        tokens,
                                        vec2(26.0, 24.0),
                                        true,
                                        lang.t(
                                            "Distribute Vertically",
                                            "Distribuir verticalmente",
                                        ),
                                        paint_distribute_v_icon,
                                    ) {
                                        apply_distribute_selection(
                                            project,
                                            history,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            &tools.selected_ids,
                                            DistributeMode::Vertical,
                                        );
                                    }
                                }
                            });
                        },
                    );
                    actions.sections_changed |= align_open_changed;

                    // --- Accordion 4: Path & Boolean ---
                    if has_selected_vector {
                        let pb_open_changed = collapsible_section_card(
                            ui,
                            tokens,
                            "insp_sec_path_boolean",
                            lang.t("PATH & BOOLEAN", "TRAZO Y BOOLEANAS"),
                            &mut self.sections.path_boolean,
                            |ui| {
                                ui.horizontal(|ui| {
                                    if ui
                                        .small_button(lang.t("Smooth", "Suavizar"))
                                        .clicked()
                                        && apply_smooth_selection(
                                            project,
                                            history,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            &tools.selected_ids,
                                            self.smooth_strength,
                                        )
                                    {
                                        actions.status_message = Some(
                                            lang.t("Path smoothed", "Trazo suavizado").to_string(),
                                        );
                                    }
                                    ui.add(
                                        egui::DragValue::new(&mut self.smooth_strength)
                                            .range(0.05..=1.0)
                                            .speed(0.02),
                                    )
                                    .on_hover_text(lang.t("Smoothing strength", "Fuerza de suavizado"));
                                    if ui
                                        .small_button(lang.t("Straighten", "Enderezar"))
                                        .clicked()
                                        && apply_straighten_selection(
                                            project,
                                            history,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            &tools.selected_ids,
                                        )
                                    {
                                        actions.status_message = Some(
                                            lang.t("Path straightened", "Trazo enderezado")
                                                .to_string(),
                                        );
                                    }
                                });
                                ui.horizontal(|ui| {
                                    if ui
                                        .small_button(lang.t("Optimize", "Optimizar"))
                                        .clicked()
                                        && let Some((before, after)) = apply_optimize_selection(
                                            project,
                                            history,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            &tools.selected_ids,
                                            self.optimize_tolerance,
                                        )
                                    {
                                        actions.status_message = Some(match lang {
                                            Language::English => {
                                                format!("Optimized: {before} → {after} segments")
                                            }
                                            Language::Spanish => {
                                                format!("Optimizado: {before} → {after} segmentos")
                                            }
                                        });
                                    }
                                    ui.add(
                                        egui::DragValue::new(&mut self.optimize_tolerance)
                                            .range(0.25..=10.0)
                                            .speed(0.1)
                                            .suffix(" px"),
                                    )
                                    .on_hover_text(lang.t("Optimize tolerance", "Tolerancia de optimización"));
                                });
                                ui.horizontal(|ui| {
                                    if ui
                                        .small_button(lang.t("Expand", "Expandir"))
                                        .on_hover_text(lang.t(
                                            "Expand fill outward by distance",
                                            "Expandir relleno hacia afuera",
                                        ))
                                        .clicked()
                                    {
                                        apply_offset_fill_selection(
                                            project,
                                            history,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            &tools.selected_ids,
                                            self.offset_amount_px.abs(),
                                        );
                                    }
                                    if ui
                                        .small_button(lang.t("Inset", "Contraer"))
                                        .on_hover_text(lang.t(
                                            "Inset fill inward by distance",
                                            "Contraer relleno hacia adentro",
                                        ))
                                        .clicked()
                                    {
                                        apply_offset_fill_selection(
                                            project,
                                            history,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            &tools.selected_ids,
                                            -self.offset_amount_px.abs(),
                                        );
                                    }
                                    ui.add(
                                        egui::DragValue::new(&mut self.offset_amount_px)
                                            .range(0.5..=64.0)
                                            .speed(0.5)
                                            .suffix(" px"),
                                    );
                                });
                                if ui
                                    .small_button(lang.t("Lines → Fill", "Líneas a Relleno"))
                                    .on_hover_text(lang.t(
                                        "Convert strokes into filled shapes",
                                        "Convertir trazos en formas rellenas",
                                    ))
                                    .clicked()
                                    && apply_convert_lines_to_fills(
                                        project,
                                        history,
                                        scene_idx,
                                        layer_idx,
                                        current_frame,
                                        &tools.selected_ids,
                                    )
                                {
                                    actions.status_message = Some(
                                        lang.t(
                                            "Converted lines to fills",
                                            "Líneas convertidas en relleno",
                                        )
                                        .to_string(),
                                    );
                                }
                                if sel_vec_count >= 2 {
                                    ui.add_space(2.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing = vec2(4.0, 3.0);
                                        ui.label(
                                            RichText::new(lang.t("Boolean:", "Booleanas:"))
                                                .size(11.0)
                                                .color(tokens.text_secondary),
                                        );
                                        let bool_items: [(BooleanOp, &str, &str, fn(&egui::Painter, Pos2, Color32)); 4] = [
                                            (BooleanOp::Union, "Union", "Unión", paint_bool_union_icon),
                                            (BooleanOp::Difference, "Punch / Subtract", "Perforar / Restar", paint_bool_difference_icon),
                                            (BooleanOp::Intersection, "Intersect", "Intersección", paint_bool_intersect_icon),
                                            (BooleanOp::Xor, "Exclude (XOR)", "Excluir (XOR)", paint_bool_xor_icon),
                                        ];
                                        for (op, tip_en, tip_es, paint_fn) in bool_items {
                                            if icon_tool_button(
                                                ui,
                                                tokens,
                                                vec2(26.0, 24.0),
                                                true,
                                                lang.t(tip_en, tip_es),
                                                paint_fn,
                                            ) && apply_boolean_combine(
                                                project,
                                                history,
                                                scene_idx,
                                                layer_idx,
                                                current_frame,
                                                &mut tools.selected_ids,
                                                op,
                                            ) {
                                                actions.status_message = Some(
                                                    lang.t(
                                                        "Boolean operation applied",
                                                        "Operación booleana aplicada",
                                                    )
                                                    .to_string(),
                                                );
                                            }
                                        }
                                    });
                                }
                            },
                        );
                        actions.sections_changed |= pb_open_changed;
                    }
                }
            });
        }

        // 2. Active Tool Card (only shows options relevant to active_tool)
        if self.props_subtab == PropertiesSubTab::Tool {
        section_card(
            ui,
            tokens,
            &format!(
                "{} · {}",
                lang.t("TOOL", "HERRAMIENTA"),
                tools.active_tool.label_for(lang).to_uppercase()
            ),
            |ui| {
                let shows_colors = matches!(
                    tools.active_tool,
                    ToolKind::Pen
                        | ToolKind::Pencil
                        | ToolKind::Brush
                        | ToolKind::Line
                        | ToolKind::Oval
                        | ToolKind::Rectangle
                        | ToolKind::Polystar
                        | ToolKind::InkBottle
                ) || (tools.active_tool == ToolKind::Selection && !has_selected_vector);
                if shows_colors {
                    if matches!(
                        tools.active_tool,
                        ToolKind::Pen
                            | ToolKind::Pencil
                            | ToolKind::Brush
                            | ToolKind::Line
                            | ToolKind::Oval
                            | ToolKind::Rectangle
                            | ToolKind::Polystar
                    ) {
                        ui.checkbox(
                            &mut tools.settings.object_drawing,
                            lang.t("Object Drawing (J)", "Dibujo de Objetos (J)"),
                        )
                        .on_hover_text(lang.t(
                            "Off = Merge Drawing (Animate default: shapes fuse/cut/split). On = isolated objects.",
                            "Desactivado = Dibujo Combinado (por defecto en Animate: las formas se fusionan/cortan/dividen). Activado = objetos aislados.",
                        ));
                    }
                    if has_selected_vector {
                        ui.label(
                            RichText::new(lang.t(
                                "Default for new shapes",
                                "Estilo para nuevas formas",
                            ))
                            .size(10.5)
                            .color(tokens.text_muted),
                        );
                    }
                    // A. Interactive Live Visual Stroke Preview Box
                    paint_visual_stroke_preview(
                        ui,
                        tokens,
                        lang,
                        tools,
                        &project.library.swatches,
                        project.settings.background_color,
                    );
                    ui.add_space(4.0);

                    // B. Compact Color Rows (Stroke + Swap, then Fill)
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut tools.settings.use_stroke, lang.t("Stroke", "Trazo"));
                        if tools.settings.use_stroke {
                            color_ref_picker(
                                ui,
                                lang,
                                "tool_stroke",
                                "",
                                &mut tools.settings.stroke_color,
                                &project.library.swatches,
                                &used_colors,
                                true,
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_tool_button(
                                ui,
                                tokens,
                                vec2(24.0, 20.0),
                                true,
                                lang.t(
                                    "Swap stroke and fill colors",
                                    "Intercambiar color de trazo y relleno",
                                ),
                                paint_swap_colors_icon,
                            ) {
                                std::mem::swap(
                                    &mut tools.settings.stroke_color,
                                    &mut tools.settings.fill_color,
                                );
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut tools.settings.use_fill, lang.t("Fill", "Relleno"));
                        if tools.settings.use_fill {
                            color_ref_picker(
                                ui,
                                lang,
                                "tool_fill",
                                "",
                                &mut tools.settings.fill_color,
                                &project.library.swatches,
                                &used_colors,
                                true,
                            );
                        }
                    });

                    // C. Inline Quick Palette Swatch Strip
                    paint_quick_swatch_strip(
                        ui,
                        tokens,
                        lang,
                        tools,
                        &project.library.swatches,
                        &used_colors,
                    );

                    // D. Visual Thickness Presets Row & Fine Slider
                    if tools.active_tool == ToolKind::Brush {
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (min_w, max_w) in
                                [(1.0_f64, 4.0_f64), (2.0, 8.0), (3.0, 14.0), (6.0, 24.0), (10.0, 36.0)]
                            {
                                let selected = (tools.settings.brush_config.min_width - min_w).abs()
                                    < 0.4
                                    && (tools.settings.brush_config.max_width - max_w).abs() < 0.8;
                                let (chip_rect, chip_resp) =
                                    ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
                                let p = ui.painter_at(chip_rect);
                                p.rect_filled(
                                    chip_rect,
                                    CornerRadius::same(4),
                                    if selected {
                                        tokens.bg_hover
                                    } else {
                                        tokens.bg_panel
                                    },
                                );
                                p.rect_stroke(
                                    chip_rect,
                                    CornerRadius::same(4),
                                    Stroke::new(
                                        if selected { 1.4 } else { 1.0 },
                                        if selected {
                                            tokens.accent
                                        } else {
                                            tokens.divider_color()
                                        },
                                    ),
                                    StrokeKind::Inside,
                                );
                                let r = (max_w as f32 * 0.22).clamp(1.8, 7.5);
                                p.circle_filled(chip_rect.center(), r, tokens.text_primary);
                                if chip_resp
                                    .on_hover_text(format!("{min_w:.0}–{max_w:.0} px"))
                                    .clicked()
                                {
                                    tools.settings.brush_config.min_width = min_w;
                                    tools.settings.brush_config.max_width = max_w;
                                }
                            }
                        });
                    } else if tools.settings.use_stroke {
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for preset in [1.0_f64, 2.0, 4.0, 8.0, 14.0, 24.0] {
                                let selected = (tools.settings.stroke_width - preset).abs() < 0.35;
                                let (chip_rect, chip_resp) =
                                    ui.allocate_exact_size(vec2(34.0, 22.0), Sense::click());
                                let p = ui.painter_at(chip_rect);
                                p.rect_filled(
                                    chip_rect,
                                    CornerRadius::same(4),
                                    if selected {
                                        tokens.bg_hover
                                    } else {
                                        tokens.bg_panel
                                    },
                                );
                                p.rect_stroke(
                                    chip_rect,
                                    CornerRadius::same(4),
                                    Stroke::new(
                                        if selected { 1.4 } else { 1.0 },
                                        if selected {
                                            tokens.accent
                                        } else {
                                            tokens.divider_color()
                                        },
                                    ),
                                    StrokeKind::Inside,
                                );
                                let line_w = (preset as f32 * 0.45).clamp(1.0, 10.0);
                                let y = chip_rect.center().y;
                                p.line_segment(
                                    [pos2(chip_rect.left() + 6.0, y), pos2(chip_rect.right() - 6.0, y)],
                                    Stroke::new(line_w, tokens.text_primary),
                                );
                                if chip_resp
                                    .on_hover_text(format!("{preset:.0} px"))
                                    .clicked()
                                {
                                    tools.settings.stroke_width = preset;
                                }
                            }
                        });
                        ui.add(
                            egui::Slider::new(&mut tools.settings.stroke_width, 0.5..=48.0)
                                .text(lang.t("Width", "Grosor")),
                        );

                        // E. Visual Cap & Join Selectors
                        paint_cap_selector(ui, tokens, lang, &mut tools.settings.stroke_cap);
                        if !matches!(tools.active_tool, ToolKind::Oval)
                            && !(tools.active_tool == ToolKind::Line
                                && tools.settings.line_mode == LineMode::Single)
                        {
                            paint_join_selector(ui, tokens, lang, &mut tools.settings.stroke_join);
                        }
                        paint_dash_presets(
                            ui,
                            tokens,
                            lang,
                            &mut tools.settings.stroke_dash_pattern,
                        );
                        paint_width_profile_presets(
                            ui,
                            tokens,
                            lang,
                            &mut tools.settings.stroke_width_profile,
                        );
                    }
                }

                match tools.active_tool {
                    ToolKind::PaintBucket => {
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut tools.settings.fill_kind,
                                FillKind::Solid,
                                lang.t("Solid", "Sólido"),
                            );
                            ui.selectable_value(
                                &mut tools.settings.fill_kind,
                                FillKind::LinearGradient,
                                lang.t("Linear", "Lineal"),
                            );
                            ui.selectable_value(
                                &mut tools.settings.fill_kind,
                                FillKind::RadialGradient,
                                lang.t("Radial", "Radial"),
                            );
                        });
                        if tools.settings.fill_kind == FillKind::Solid {
                            color_ref_picker(
                                ui,
                                lang,
                                "tool_bucket_fill",
                                lang.t("Fill", "Relleno"),
                                &mut tools.settings.fill_color,
                                &project.library.swatches,
                                &used_colors,
                                true,
                            );
                        } else {
                            paint_gradient_editor(
                                ui,
                                tokens,
                                lang,
                                "tool_bucket_grad",
                                &mut tools.settings.gradient_stops,
                                &mut tools.settings.gradient_extend,
                                &project.library.swatches,
                                &used_colors,
                            );
                            ui.checkbox(
                                &mut tools.settings.lock_fill,
                                lang.t("Lock Fill (stage coords)", "Bloquear Relleno (escenario)"),
                            );
                        }
                        paint_quick_swatch_strip(
                            ui,
                            tokens,
                            lang,
                            tools,
                            &project.library.swatches,
                            &used_colors,
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(lang.t("Gap closing", "Cierre de huecos"))
                                .size(11.0)
                                .color(tokens.text_secondary),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for preset in [
                                GapCloseSize::None,
                                GapCloseSize::Small,
                                GapCloseSize::Medium,
                                GapCloseSize::Large,
                            ] {
                                ui.selectable_value(
                                    &mut tools.settings.gap_close,
                                    preset,
                                    gap_close_label(preset, lang),
                                );
                            }
                        });
                        ui.label(
                            RichText::new(lang.t(
                                "Click inside a shape or area enclosed by strokes.",
                                "Haz clic dentro de una forma o área rodeada de trazos.",
                            ))
                            .size(11.0)
                            .color(tokens.text_muted),
                        );
                    }
                    ToolKind::Pencil => {
                        ui.checkbox(
                            &mut tools.settings.auto_close_pencil,
                            lang.t("Auto-close & fill strokes", "Auto-cerrar y rellenar trazos"),
                        );
                        ui.add(
                            egui::Slider::new(&mut tools.settings.pencil_config.smoothing, 0.0..=0.95)
                                .text(lang.t("Stabilizer", "Estabilizador")),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut tools.settings.pencil_config.fit_accuracy,
                                0.2..=4.0,
                            )
                            .text(lang.t("Bézier fit", "Ajuste Bézier")),
                        );
                    }
                    ToolKind::Brush => {
                        ui.label(
                            RichText::new(lang.t("Paint mode", "Modo de pintado"))
                                .size(11.0)
                                .color(tokens.text_secondary),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for (mode, en, es) in [
                                (BrushPaintMode::Normal, "Normal", "Normal"),
                                (BrushPaintMode::Behind, "Behind", "Detrás"),
                                (BrushPaintMode::Fills, "Fills", "Rellenos"),
                                (BrushPaintMode::Selection, "Selection", "Selección"),
                                (BrushPaintMode::Inside, "Inside", "Interior"),
                            ] {
                                ui.selectable_value(
                                    &mut tools.settings.brush_paint_mode,
                                    mode,
                                    lang.t(en, es),
                                );
                            }
                        });
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(lang.t("Tip shape", "Punta"))
                                .size(11.0)
                                .color(tokens.text_secondary),
                        );
                        ui.horizontal(|ui| {
                            let is_circle =
                                matches!(tools.settings.brush_config.tip_shape, BrushTipShape::Circle);
                            let is_calli = matches!(
                                tools.settings.brush_config.tip_shape,
                                BrushTipShape::Calligraphic { .. }
                            );
                            let is_square =
                                matches!(tools.settings.brush_config.tip_shape, BrushTipShape::Square);
                            if ui
                                .selectable_label(is_circle, lang.t("Round", "Redonda"))
                                .clicked()
                            {
                                tools.settings.brush_config.tip_shape = BrushTipShape::Circle;
                            }
                            if ui
                                .selectable_label(is_calli, lang.t("Calligraphic", "Caligráfica"))
                                .clicked()
                                && !is_calli
                            {
                                tools.settings.brush_config.tip_shape =
                                    BrushTipShape::calligraphic_default();
                            }
                            if ui
                                .selectable_label(is_square, lang.t("Square", "Cuadrada"))
                                .clicked()
                            {
                                tools.settings.brush_config.tip_shape = BrushTipShape::Square;
                            }
                        });
                        if let BrushTipShape::Calligraphic {
                            ref mut angle_rad,
                            ref mut roundness,
                        } = tools.settings.brush_config.tip_shape
                        {
                            let mut deg = angle_rad.to_degrees();
                            if ui
                                .add(
                                    egui::Slider::new(&mut deg, -90.0..=90.0)
                                        .suffix("°")
                                        .text(lang.t("Nib angle", "Ángulo")),
                                )
                                .changed()
                            {
                                *angle_rad = deg.to_radians();
                            }
                            ui.add(
                                egui::Slider::new(roundness, 0.15..=1.0)
                                    .text(lang.t("Roundness", "Redondez")),
                            );
                        }
                        ui.add(
                            egui::Slider::new(&mut tools.settings.brush_config.min_width, 0.5..=24.0)
                                .text(lang.t("Min width", "Ancho mín.")),
                        );
                        ui.add(
                            egui::Slider::new(&mut tools.settings.brush_config.max_width, 1.0..=64.0)
                                .text(lang.t("Max width", "Ancho máx.")),
                        );
                        ui.add(
                            egui::Slider::new(&mut tools.settings.brush_config.smoothing, 0.0..=0.95)
                                .text(lang.t("Stabilizer", "Estabilizador")),
                        );
                        ui.add(
                            egui::Slider::new(&mut tools.settings.brush_config.lazy_radius, 0.0..=40.0)
                                .text(lang.t("Lazy radius", "Radio lazo")),
                        );
                        ui.checkbox(
                            &mut tools.settings.brush_config.lock_size_to_zoom,
                            lang.t("Lock size to zoom", "Tamaño relativo al zoom"),
                        );
                        ui.checkbox(
                            &mut tools.settings.brush_config.clean_self_intersections,
                            lang.t("Clean self-intersections", "Limpiar auto-intersecciones"),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(if tools.tablet.has_hardware_pressure() {
                                lang.t("Pressure (stylus detected)", "Presión (lápiz detectado)")
                            } else {
                                lang.t("Pressure & tablet", "Presión y tableta")
                            })
                            .size(11.0)
                            .color(tokens.text_secondary),
                        );
                        ui.checkbox(
                            &mut tools.settings.tablet_settings.use_pressure,
                            lang.t("Use pressure", "Usar presión"),
                        );
                        if tools.settings.tablet_settings.use_pressure {
                            ui.horizontal(|ui| {
                                ui.selectable_value(
                                    &mut tools.settings.tablet_settings.pressure_curve,
                                    PressureCurve::Soft,
                                    lang.t("Soft", "Suave"),
                                );
                                ui.selectable_value(
                                    &mut tools.settings.tablet_settings.pressure_curve,
                                    PressureCurve::Linear,
                                    lang.t("Linear", "Lineal"),
                                );
                                ui.selectable_value(
                                    &mut tools.settings.tablet_settings.pressure_curve,
                                    PressureCurve::Firm,
                                    lang.t("Firm", "Firme"),
                                );
                            });
                            ui.checkbox(
                                &mut tools.settings.tablet_settings.mouse_velocity_pressure,
                                lang.t("Mouse velocity fallback", "Simular con velocidad"),
                            );
                            ui.checkbox(
                                &mut tools.settings.tablet_settings.use_tilt,
                                lang.t("Tilt controls nib angle", "Inclinación controla ángulo"),
                            );
                        }
                    }
                    ToolKind::Rectangle => {
                        ui.checkbox(
                            &mut tools.settings.rect_lock_corners,
                            lang.t("Lock corners", "Bloquear esquinas"),
                        );
                        if tools.settings.rect_lock_corners {
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut tools.settings.rect_corner_radius,
                                        0.0..=64.0,
                                    )
                                    .text(lang.t("Corner radius", "Radio esquina")),
                                )
                                .changed()
                            {
                                tools.settings.rect_corner_radii =
                                    [tools.settings.rect_corner_radius; 4];
                            }
                        } else {
                            egui::Grid::new("rect_corner_radii_grid")
                                .num_columns(2)
                                .spacing([6.0, 4.0])
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut tools.settings.rect_corner_radii[0])
                                            .range(0.0..=120.0)
                                            .prefix("TL: "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut tools.settings.rect_corner_radii[1])
                                            .range(0.0..=120.0)
                                            .prefix("TR: "),
                                    );
                                    ui.end_row();
                                    ui.add(
                                        egui::DragValue::new(&mut tools.settings.rect_corner_radii[3])
                                            .range(0.0..=120.0)
                                            .prefix("BL: "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut tools.settings.rect_corner_radii[2])
                                            .range(0.0..=120.0)
                                            .prefix("BR: "),
                                    );
                                    ui.end_row();
                                });
                        }
                    }
                    ToolKind::Oval => {
                        ui.add(
                            egui::Slider::new(&mut tools.settings.oval_start_angle_deg, 0.0..=360.0)
                                .suffix("°")
                                .text(lang.t("Start angle", "Ángulo inicio")),
                        );
                        ui.add(
                            egui::Slider::new(&mut tools.settings.oval_end_angle_deg, 0.0..=360.0)
                                .suffix("°")
                                .text(lang.t("End angle", "Ángulo fin")),
                        );
                        let mut inner_pct = (tools.settings.oval_inner_radius * 100.0).round();
                        if ui
                            .add(
                                egui::Slider::new(&mut inner_pct, 0.0..=95.0)
                                    .suffix("%")
                                    .text(lang.t("Inner radius", "Radio interior")),
                            )
                            .changed()
                        {
                            tools.settings.oval_inner_radius = inner_pct / 100.0;
                        }
                        if ui.small_button(lang.t("Reset", "Restablecer")).clicked() {
                            tools.settings.oval_start_angle_deg = 0.0;
                            tools.settings.oval_end_angle_deg = 360.0;
                            tools.settings.oval_inner_radius = 0.0;
                        }
                    }
                    ToolKind::Polystar => {
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut tools.settings.polystar.style,
                                PolystarStyle::Polygon,
                                lang.t("Polygon", "Polígono"),
                            );
                            ui.selectable_value(
                                &mut tools.settings.polystar.style,
                                PolystarStyle::Star,
                                lang.t("Star", "Estrella"),
                            );
                        });
                        ui.add(
                            egui::Slider::new(&mut tools.settings.polystar.sides, 3..=32)
                                .text(lang.t("Sides", "Lados")),
                        );
                        if tools.settings.polystar.style == PolystarStyle::Star {
                            ui.add(
                                egui::Slider::new(
                                    &mut tools.settings.polystar.star_point_size,
                                    0.05..=0.95,
                                )
                                .text(lang.t("Point size", "Puntas")),
                            );
                        }
                    }
                    ToolKind::Text => {
                        ui.horizontal(|ui| {
                            ui.label(lang.t("Font:", "Fuente:"));
                            if self.system_fonts.is_none() {
                                self.system_fonts = Some(list_system_font_families());
                            }
                            let fonts = self.system_fonts.as_deref().unwrap_or(&[]);
                            searchable_font_picker(
                                ui,
                                lang,
                                "tool_text_font",
                                &mut tools.settings.text_font_family,
                                &mut self.font_search,
                                fonts,
                            );
                        });
                        ui.horizontal(|ui| {
                            for preset in ["Sans", "Serif", "Monospace"] {
                                if ui
                                    .selectable_label(
                                        tools
                                            .settings
                                            .text_font_family
                                            .eq_ignore_ascii_case(preset),
                                        preset,
                                    )
                                    .clicked()
                                {
                                    tools.settings.text_font_family = preset.to_string();
                                }
                            }
                        });
                        ui.add(
                            egui::Slider::new(&mut tools.settings.text_font_size, 8.0..=200.0)
                                .text(lang.t("Size", "Tamaño")),
                        );
                        ui.horizontal(|ui| {
                            ui.label(lang.t("Align:", "Alineación:"));
                            ui.selectable_value(
                                &mut tools.settings.text_alignment,
                                TextAlignment::Left,
                                "L",
                            );
                            ui.selectable_value(
                                &mut tools.settings.text_alignment,
                                TextAlignment::Center,
                                "C",
                            );
                            ui.selectable_value(
                                &mut tools.settings.text_alignment,
                                TextAlignment::Right,
                                "R",
                            );
                        });
                        color_ref_picker(
                            ui,
                            lang,
                            "tool_text_fill",
                            lang.t("Color", "Color"),
                            &mut tools.settings.fill_color,
                            &project.library.swatches,
                            &used_colors,
                            true,
                        );
                    }
                    ToolKind::Eraser => {
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(
                                &mut tools.settings.eraser_mode,
                                EraserMode::Normal,
                                lang.t("Normal", "Normal"),
                            );
                            ui.selectable_value(
                                &mut tools.settings.eraser_mode,
                                EraserMode::FillsOnly,
                                lang.t("Fills", "Rellenos"),
                            );
                            ui.selectable_value(
                                &mut tools.settings.eraser_mode,
                                EraserMode::StrokesOnly,
                                lang.t("Strokes", "Trazos"),
                            );
                            ui.selectable_value(
                                &mut tools.settings.eraser_mode,
                                EraserMode::SelectedFillsOnly,
                                lang.t("Selected Fills", "Rellenos sel."),
                            );
                            ui.selectable_value(
                                &mut tools.settings.eraser_mode,
                                EraserMode::Inside,
                                lang.t("Inside", "Interior"),
                            );
                        });
                        ui.add(
                            egui::Slider::new(&mut tools.settings.eraser_radius, 2.0..=64.0)
                                .text(lang.t("Radius", "Radio")),
                        );
                    }
                    ToolKind::Selection => {
                        ui.label(
                            RichText::new(lang.t(
                                "Select, move, or bend edges directly.",
                                "Selecciona, mueve o curva bordes directamente.",
                            ))
                            .size(11.0)
                            .color(tokens.text_secondary),
                        )
                        .on_hover_text(lang.t(
                            "Drag unselected edges or vertices to reshape directly (Animate-style). Click to select, drag selected objects to move. Double-click Merge strokes/fills for connected selection.",
                            "Arrastra bordes o vértices no seleccionados para deformar directamente (estilo Animate). Clic para seleccionar, arrastra objetos seleccionados para moverlos. Doble clic en dibujo combinado selecciona cadena conectada.",
                        ));
                    }
                    ToolKind::Subselection => {
                        if !tools.selected_nodes.is_empty() {
                            ui.label(
                                RichText::new(match lang {
                                    Language::English => {
                                        format!("{} node(s) selected", tools.selected_nodes.len())
                                    }
                                    Language::Spanish => {
                                        format!("{} nodo(s) seleccionado(s)", tools.selected_nodes.len())
                                    }
                                })
                                .size(11.0)
                                .color(tokens.accent),
                            );
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
                                for (mode, en, es) in [
                                    (NodeCornerMode::Corner, "Corner", "Esquina"),
                                    (NodeCornerMode::Smooth, "Smooth", "Suave"),
                                    (NodeCornerMode::Symmetric, "Symmetric", "Simétrico"),
                                ] {
                                    if ui.small_button(lang.t(en, es)).clicked() {
                                        tools.convert_selected_nodes(
                                            mode, project, history, scene_idx, layer_idx, current_frame,
                                        );
                                    }
                                }
                                if ui
                                    .small_button(lang.t("Delete Nodes", "Borrar nodos"))
                                    .clicked()
                                {
                                    tools.delete_selected_nodes(
                                        project, history, scene_idx, layer_idx, current_frame,
                                    );
                                }
                            });
                        }
                        ui.label(
                            RichText::new(lang.t(
                                "Edit anchors & Bézier handles (Alt breaks tangent).",
                                "Edita nodos y manejadores Bézier (Alt rompe tangente).",
                            ))
                            .size(11.0)
                            .color(tokens.text_secondary),
                        )
                        .on_hover_text(lang.t(
                            "Drag anchors/handles (Alt breaks tangent), marquee-select nodes, double-click anchor for corner↔smooth, or pull any segment to curve it.",
                            "Arrastra nodos/manejadores (Alt rompe tangente), selecciona varios con marquesina, doble clic alterna esquina↔suave, o tira de un segmento para curvarlo.",
                        ));
                    }
                    ToolKind::Pen => {
                        if tools.has_active_pen() {
                            let ncount = tools.active_pen_node_count();
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                if ui
                                    .add_enabled(
                                        ncount >= 2,
                                        egui::Button::new(lang.t("Finish (Enter)", "Terminar (Enter)")).small(),
                                    )
                                    .clicked()
                                {
                                    let _ = tools.finish_pen(
                                        false, project, history, scene_idx, layer_idx, current_frame,
                                    );
                                }
                                if ui
                                    .add_enabled(
                                        ncount >= 2,
                                        egui::Button::new(lang.t("Close", "Cerrar")).small(),
                                    )
                                    .clicked()
                                {
                                    let _ = tools.finish_pen(
                                        true, project, history, scene_idx, layer_idx, current_frame,
                                    );
                                }
                                if ui.small_button(lang.t("Undo point", "Deshacer punto")).clicked() {
                                    tools.pop_pen_node();
                                }
                                if ui.small_button(lang.t("Cancel", "Cancelar")).clicked() {
                                    tools.cancel_pen();
                                }
                            });
                        }
                        ui.label(
                            RichText::new(lang.t(
                                "Click = corner, drag = curve (Alt breaks tangent).",
                                "Clic = esquina, arrastre = curva (Alt rompe tangente).",
                            ))
                            .size(11.0)
                            .color(tokens.text_secondary),
                        )
                        .on_hover_text(lang.t(
                            "Click for corner, click+drag for smooth Bézier (Alt breaks tangent). Click existing segment to add node, or anchor to delete.",
                            "Clic = esquina, clic+arrastrar = curva suave (Alt rompe tangente). Clic en segmento añade nodo; en ancla lo borra.",
                        ));
                    }
                    ToolKind::Lasso => {
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut tools.settings.lasso_mode,
                                LassoMode::Freehand,
                                lang.t("Freehand", "Mano alzada"),
                            );
                            ui.selectable_value(
                                &mut tools.settings.lasso_mode,
                                LassoMode::Polygon,
                                lang.t("Polygon", "Poligonal"),
                            );
                        });
                        ui.label(
                            RichText::new(lang.t(
                                "Draw a freehand or polygonal loop around objects to select them (Shift adds to selection).",
                                "Traza un lazo libre o poligonal alrededor de los objetos para seleccionarlos (Shift suma).",
                            ))
                            .size(11.0)
                            .color(tokens.text_secondary),
                        );
                    }
                    ToolKind::Eyedropper => {
                        ui.checkbox(
                            &mut tools.settings.eyedropper_auto_switch_bucket,
                            lang.t("Switch to Paint Bucket after fill", "Cambiar a Bote al muestrear relleno"),
                        );
                        ui.label(
                            RichText::new(lang.t(
                                "Click any shape on the Stage to sample its fill, stroke color, width, cap and join.",
                                "Haz clic en una forma para copiar su relleno, color de trazo, grosor, remate y unión.",
                            ))
                            .size(11.0)
                            .color(tokens.text_secondary),
                        );
                    }
                    ToolKind::InkBottle => {
                        ui.label(
                            RichText::new(lang.t(
                                "Click any vector shape to apply the current stroke style without changing its fill.",
                                "Haz clic en una forma vectorial para aplicar el trazo actual sin alterar su relleno.",
                            ))
                            .size(11.0)
                            .color(tokens.text_secondary),
                        );
                    }
                    ToolKind::GradientTransform => {
                        ui.checkbox(
                            &mut tools.settings.lock_fill,
                            lang.t("Lock Fill (stage coords)", "Bloquear Relleno (escenario)"),
                        );
                        ui.label(
                            RichText::new(lang.t(
                                "Select a shape with a gradient fill and drag its Start/End or Center/Radius handles on the Stage.",
                                "Selecciona una forma con degradado y arrastra sus tiradores de Inicio/Fin o Centro/Radio en el escenario.",
                            ))
                            .size(11.0)
                            .color(tokens.text_secondary),
                        );
                    }
                    ToolKind::WidthTool => {
                        paint_width_profile_presets(
                            ui,
                            tokens,
                            lang,
                            &mut tools.settings.stroke_width_profile,
                        );
                        ui.label(
                            RichText::new(lang.t(
                                "Drag any stroke edge to widen or pinch it. Hold Alt to adjust one side asymmetrically.",
                                "Arrastra cualquier borde del trazo para ensanchar o estrechar. Mantén Alt para ajustar un solo lado.",
                            ))
                            .size(11.0)
                            .color(tokens.text_secondary),
                        );
                    }
                    ToolKind::FreeTransform => {
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut tools.settings.free_transform_mode,
                                FreeTransformMode::Standard,
                                lang.t("Standard", "Estándar"),
                            );
                            ui.selectable_value(
                                &mut tools.settings.free_transform_mode,
                                FreeTransformMode::Envelope,
                                lang.t("Envelope", "Envolvente"),
                            );
                        });
                        ui.label(
                            RichText::new(lang.t(
                                "Drag edges to skew, corners to scale (multi-select supported), or switch to Envelope to distort corners.",
                                "Arrastra bordes para sesgar, esquinas para escalar (admite multiselección) o activa Envolvente para distorsionar esquinas.",
                            ))
                            .size(11.0)
                            .color(tokens.text_secondary),
                        );
                    }
                    ToolKind::Line => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(lang.t("Mode:", "Modo:"))
                                    .size(11.0)
                                    .color(tokens.text_secondary),
                            );
                            if ui
                                .selectable_label(
                                    tools.settings.line_mode == LineMode::Single,
                                    lang.t("Single", "Simple"),
                                )
                                .clicked()
                                && tools.settings.line_mode != LineMode::Single
                            {
                                if tools.has_active_polyline() {
                                    if tools.active_polyline_vertex_count() >= 2 {
                                        let _ = tools.finish_polyline(
                                            false,
                                            project,
                                            history,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                        );
                                    } else {
                                        tools.cancel_polyline();
                                    }
                                }
                                tools.settings.line_mode = LineMode::Single;
                            }
                            if ui
                                .selectable_label(
                                    tools.settings.line_mode == LineMode::Polyline,
                                    lang.t("Polyline", "Multilínea"),
                                )
                                .clicked()
                            {
                                tools.settings.line_mode = LineMode::Polyline;
                            }
                        });
                        if tools.has_active_polyline() {
                            let vcount = tools.active_polyline_vertex_count();
                            ui.add_space(3.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                if ui
                                    .add_enabled(
                                        vcount >= 2,
                                        egui::Button::new(
                                            lang.t("Finish (Enter)", "Terminar (Enter)"),
                                        )
                                        .small(),
                                    )
                                    .clicked()
                                {
                                    let _ = tools.finish_polyline(
                                        false,
                                        project,
                                        history,
                                        scene_idx,
                                        layer_idx,
                                        current_frame,
                                    );
                                }
                                if ui
                                    .add_enabled(
                                        vcount >= 3,
                                        egui::Button::new(lang.t("Close", "Cerrar")).small(),
                                    )
                                    .clicked()
                                {
                                    let _ = tools.finish_polyline(
                                        true,
                                        project,
                                        history,
                                        scene_idx,
                                        layer_idx,
                                        current_frame,
                                    );
                                }
                                if ui
                                    .small_button(lang.t("Undo point", "Deshacer punto"))
                                    .clicked()
                                {
                                    tools.pop_polyline_vertex();
                                }
                                if ui.small_button(lang.t("Cancel", "Cancelar")).clicked() {
                                    tools.cancel_polyline();
                                }
                            });
                        }
                        ui.add_space(2.0);
                        let hint = match tools.settings.line_mode {
                            LineMode::Single => lang.t(
                                "Hold Shift for 45° snap. Use Subselection (A) to bend the line into a curve.",
                                "Mantén Shift para ángulos de 45°. Usa Subselección (A) para curvar la línea.",
                            ),
                            LineMode::Polyline => lang.t(
                                "Click to add points. Double-click, right-click or Enter to finish; click start to close; Backspace removes last point.",
                                "Clic para añadir puntos. Doble clic, clic der. o Enter para terminar; clic en el inicio para cerrar; Retroceso quita el último punto.",
                            ),
                        };
                        ui.label(
                            RichText::new(hint)
                                .size(11.0)
                                .color(tokens.text_secondary),
                        );
                    }
                }
            },
        );
        }

        // 2b. Active Layer Card (accessible even when the layer is locked)
        if self.props_subtab == PropertiesSubTab::Layer {
        let active_layer_snap = project.scenes.get(scene_idx).and_then(|s| {
            let total_frames = s.timeline.total_frames().max(1);
            let l = s.timeline.layers.get(layer_idx)?;
            let bmp_info = l
                .keyframe_at(current_frame)
                .and_then(|(_, kf)| kf.content.as_vector())
                .and_then(|els| {
                    els.iter().find_map(|el| match el {
                        DisplayElement::BitmapInstance(b) => Some((b.id, b.asset_id)),
                        _ => None,
                    })
                });
            Some((
                s.id,
                l.id,
                l.name.clone(),
                l.kind,
                l.visible,
                l.locked,
                l.opacity,
                l.total_frames(),
                total_frames,
                bmp_info,
            ))
        });
        if let Some((
            scene_id,
            layer_id,
            layer_name,
            layer_kind,
            layer_visible,
            layer_locked,
            layer_opacity,
            layer_total_frames,
            scene_total_frames,
            bmp_info,
        )) = active_layer_snap
        {
            section_card(ui, tokens, lang.t("ACTIVE LAYER", "CAPA ACTIVA"), |ui| {
                let name_edit_id = ui.make_persistent_id(("inspector_active_layer_name", layer_id));
                let has_focus = ui.ctx().memory(|m| m.has_focus(name_edit_id));
                if self.layer_name_edit_id != Some(layer_id) || !has_focus {
                    self.layer_name_edit_id = Some(layer_id);
                    self.layer_name_buf = layer_name.clone();
                }
                ui.horizontal(|ui| {
                    let edit_w = (ui.available_width() - 56.0).max(80.0);
                    let te = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.layer_name_buf)
                                .id(name_edit_id)
                                .desired_width(edit_w),
                        )
                        .on_hover_text(lang.t(
                            "Layer name (Enter to rename)",
                            "Nombre de la capa (Enter para renombrar)",
                        ));
                    if te.lost_focus() {
                        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                        if !esc {
                            let trimmed = self.layer_name_buf.trim().to_string();
                            if !trimmed.is_empty() && trimmed != layer_name {
                                let cmd = UpdateLayerStateCommand::new(
                                    scene_id,
                                    layer_id,
                                    LayerStateChange::Name(trimmed),
                                );
                                let _ = history.execute(Box::new(cmd), project);
                            } else {
                                self.layer_name_buf = layer_name.clone();
                            }
                        } else {
                            self.layer_name_buf = layer_name.clone();
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let vis_lbl = if layer_visible { "👁" } else { "—" };
                        if ui
                            .small_button(vis_lbl)
                            .on_hover_text(lang.t("Show / hide layer", "Mostrar / ocultar capa"))
                            .clicked()
                        {
                            let cmd = UpdateLayerStateCommand::new(
                                scene_id,
                                layer_id,
                                LayerStateChange::Visible(!layer_visible),
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                        let lock_lbl = if layer_locked { "🔒" } else { "🔓" };
                        if ui
                            .small_button(lock_lbl)
                            .on_hover_text(lang.t("Lock / unlock layer", "Bloquear / desbloquear capa"))
                            .clicked()
                        {
                            let cmd = UpdateLayerStateCommand::new(
                                scene_id,
                                layer_id,
                                LayerStateChange::Locked(!layer_locked),
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                    });
                });

                if matches!(layer_kind, LayerKind::Normal | LayerKind::Guide) {
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(
                                layer_kind == LayerKind::Normal,
                                lang.t("Normal", "Normal"),
                            )
                            .on_hover_text(lang.t(
                                "Rendered in editor and included in exports",
                                "Visible en el editor e incluida al exportar",
                            ))
                            .clicked()
                            && layer_kind != LayerKind::Normal
                        {
                            let cmd = UpdateLayerStateCommand::new(
                                scene_id,
                                layer_id,
                                LayerStateChange::Kind(LayerKind::Normal),
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                        if ui
                            .selectable_label(
                                layer_kind == LayerKind::Guide,
                                lang.t("Guide (no export)", "Guía (no exporta)"),
                            )
                            .on_hover_text(lang.t(
                                "Visible for drawing/tracing in editor, excluded from PNG/video exports",
                                "Visible para dibujar/calcar en el editor, excluida de exportaciones PNG/video",
                            ))
                            .clicked()
                            && layer_kind != LayerKind::Guide
                        {
                            let cmd = UpdateLayerStateCommand::new(
                                scene_id,
                                layer_id,
                                LayerStateChange::Kind(LayerKind::Guide),
                            );
                            let _ = history.execute(Box::new(cmd), project);
                        }
                    });
                }

                let mut op_pct = (layer_opacity.clamp(0.0, 1.0) * 100.0).round();
                if ui
                    .add(
                        egui::Slider::new(&mut op_pct, 0.0..=100.0)
                            .suffix("%")
                            .text(lang.t("Opacity", "Opacidad")),
                    )
                    .changed()
                {
                    let cmd = UpdateLayerStateCommand::new(
                        scene_id,
                        layer_id,
                        LayerStateChange::Opacity(op_pct / 100.0),
                    );
                    let _ = history.execute(Box::new(cmd), project);
                }

                if layer_total_frames < scene_total_frames
                    && ui
                        .add_sized(
                            vec2(ui.available_width(), 22.0),
                            egui::Button::new(match lang {
                                Language::English => {
                                    format!("Extend to scene ({scene_total_frames}f)")
                                }
                                Language::Spanish => {
                                    format!("Extender a la escena ({scene_total_frames}f)")
                                }
                            }),
                        )
                        .clicked()
                {
                    let cmd = ExtendLayerToFrameCommand::new(
                        scene_id,
                        layer_id,
                        scene_total_frames,
                    );
                    let _ = history.execute(Box::new(cmd), project);
                }

                if let Some((bmp_el_id, asset_id)) = bmp_info
                    && let Some(meta) = project.library.bitmap_assets.get(&asset_id).cloned()
                {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(lang.t("Image fit", "Ajuste de imagen"))
                            .size(10.5)
                            .color(tokens.text_secondary),
                    );
                    ui.horizontal_wrapped(|ui| {
                        for (mode, label) in [
                            (ImageFitMode::Contain, lang.t("Fit", "Ajustar")),
                            (ImageFitMode::Cover, lang.t("Fill", "Rellenar")),
                            (ImageFitMode::Stretch, lang.t("Stretch", "Estirar")),
                            (ImageFitMode::OriginalCentered, "1:1"),
                        ] {
                            if ui.small_button(label).clicked() {
                                let tr = compute_image_stage_transform(
                                    meta.width,
                                    meta.height,
                                    project.settings.width,
                                    project.settings.height,
                                    mode,
                                );
                                let cmd = UpdateElementTransformCommand::new(
                                    scene_id,
                                    layer_id,
                                    current_frame,
                                    bmp_el_id,
                                    tr,
                                );
                                let _ = history.execute(Box::new(cmd), project);
                            }
                        }
                    });
                }
            });
        }

        // 3. Keyframe / Classic Tween + Visual Cubic Bezier Easing Curve Editor
        let kf_tween = project
            .scenes
            .get(scene_idx)
            .and_then(|s| s.timeline.layers.get(layer_idx))
            .and_then(|l| l.keyframe_at(current_frame))
            .map(|(_, kf)| kf.tween.clone());
        if let Some(current_tween_opt) = kf_tween {
            section_card(ui, tokens, lang.t("TWEENING · EASE CURVE", "INTERPOLACIÓN · CURVA EASE"), |ui| {
                let mut enabled = current_tween_opt.is_some();
                if ui.checkbox(&mut enabled, lang.t("Classic Tween enabled", "Classic Tween activo")).changed()
                    && let Some((scene_id, layer_id)) =
                        scene_layer_ids(project, scene_idx, layer_idx)
                {
                    let next = enabled.then(TweenConfig::ease_in_out);
                    let _ = history.execute(
                        Box::new(SetTweenCommand::new(
                            scene_id,
                            layer_id,
                            current_frame,
                            next,
                        )),
                        project,
                    );
                }

                if let Some(mut tween) = current_tween_opt {
                    let orig_tween = tween.clone();
                    ui.horizontal(|ui| {
                        if ui.small_button(lang.t("Linear", "Lineal")).clicked() {
                            tween = TweenConfig::linear();
                        }
                        if ui.small_button("In").clicked() {
                            tween = TweenConfig::ease_in();
                        }
                        if ui.small_button("Out").clicked() {
                            tween = TweenConfig::ease_out();
                        }
                        if ui.small_button("In-Out").clicked() {
                            tween = TweenConfig::ease_in_out();
                        }
                    });
                    ui.add(
                        egui::DragValue::new(&mut tween.extra_rotations)
                            .range(-10..=10)
                            .prefix(lang.t("Extra spins: ", "Giros extra: ")),
                    );

                    draw_bezier_ease_editor(ui, tokens, &mut tween);

                    if tween != orig_tween
                        && let Some((scene_id, layer_id)) =
                            scene_layer_ids(project, scene_idx, layer_idx)
                    {
                        let _ = history.execute(
                            Box::new(SetTweenCommand::new(
                                scene_id,
                                layer_id,
                                current_frame,
                                Some(tween),
                            )),
                            project,
                        );
                    }
                }
            });
        }
        }

        // 4. Stage Card
        if self.props_subtab == PropertiesSubTab::Document {
        section_card(ui, tokens, lang.t("STAGE", "ESCENARIO"), |ui| {
            let ratio_text = crate::document_dialog::format_aspect_ratio(
                project.settings.width,
                project.settings.height,
            );
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{}×{} px",
                        project.settings.width, project.settings.height
                    ))
                    .monospace()
                    .size(11.0)
                    .color(tokens.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(ratio_text)
                            .monospace()
                            .size(10.5)
                            .color(tokens.accent),
                    );
                });
            });

            ui.horizontal(|ui| {
                let prev_w = project.settings.width.max(16);
                let prev_h = project.settings.height.max(16);
                let ratio = f64::from(prev_w) / f64::from(prev_h);

                let w_resp = ui.add(
                    egui::DragValue::new(&mut project.settings.width)
                        .range(16..=7680)
                        .prefix("W: "),
                );
                let h_resp = ui.add(
                    egui::DragValue::new(&mut project.settings.height)
                        .range(16..=4320)
                        .prefix("H: "),
                );
                if w_resp.changed() {
                    if self.lock_stage_aspect {
                        project.settings.height = (f64::from(project.settings.width) / ratio)
                            .round()
                            .clamp(16.0, 4320.0) as u32;
                    }
                    actions.stage_resized = true;
                } else if h_resp.changed() {
                    if self.lock_stage_aspect {
                        project.settings.width = (f64::from(project.settings.height) * ratio)
                            .round()
                            .clamp(16.0, 7680.0) as u32;
                    }
                    actions.stage_resized = true;
                }

                let lock_txt = if self.lock_stage_aspect { "🔒" } else { "🔓" };
                if ui
                    .selectable_label(self.lock_stage_aspect, lock_txt)
                    .on_hover_text(lang.t("Lock aspect ratio", "Bloquear relación de aspecto"))
                    .clicked()
                {
                    self.lock_stage_aspect = !self.lock_stage_aspect;
                }
            });

            ui.horizontal(|ui| {
                ui.label("FPS:");
                for (label, preset) in [
                    ("12", FrameRate::FPS_12),
                    ("23.98", FrameRate::FPS_23_976),
                    ("24", FrameRate::FPS_24),
                    ("30", FrameRate::FPS_30),
                    ("60", FrameRate::FPS_60),
                ] {
                    if ui
                        .selectable_label(project.settings.fps == preset, label)
                        .clicked()
                    {
                        project.settings.fps = preset;
                    }
                }
            });

            ui.horizontal(|ui| {
                ui.label(lang.t("BG:", "Fondo:"));
                let mut transparent = project.settings.background_color.a == 0;
                ui.add_enabled_ui(!transparent, |ui| {
                    let mut c32 = rgba8_to_color32(project.settings.background_color);
                    if ui.color_edit_button_srgba(&mut c32).changed() {
                        project.settings.background_color = color32_to_rgba8(c32);
                    }
                    ui.label(
                        RichText::new(if transparent {
                            "Transp.".to_string()
                        } else {
                            format_hex_rgb(c32)
                        })
                        .monospace()
                        .size(11.0)
                        .color(tokens.text_secondary),
                    );
                });
                if ui
                    .checkbox(&mut transparent, "Transp.")
                    .on_hover_text(lang.t("Transparent background for sprites / alpha", "Fondo transparente para sprites / alfa"))
                    .changed()
                {
                    project.settings.background_color.a = if transparent { 0 } else { 255 };
                }
            });

            ui.add_space(4.0);
            if ui
                .add_sized(
                    vec2(ui.available_width(), 24.0),
                    egui::Button::new(lang.t("Background Image...", "Imagen de fondo...")),
                )
                .clicked()
            {
                actions.import_background_image = true;
            }
            ui.add_space(3.0);
            if ui
                .add_sized(
                    vec2(ui.available_width(), 24.0),
                    egui::Button::new(lang.t("Guide Image...", "Imagen guía...")),
                )
                .clicked()
            {
                actions.import_guide_image = true;
            }
            ui.add_space(4.0);
            if ui
                .add_sized(
                    vec2(ui.available_width(), 24.0),
                    egui::Button::new(lang.t("Document Settings... (Ctrl+J)", "Configurar documento... (Ctrl+J)")),
                )
                .clicked()
            {
                actions.open_document_settings = true;
            }
        });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn show_library(
        &mut self,
        ui: &mut Ui,
        tokens: &ThemeTokens,
        lang: Language,
        project: &mut Project,
        history: &mut CommandHistory,
        tools: &mut ToolController,
        bitmaps: &HashMap<BitmapAssetId, ImageData>,
        waveforms: &HashMap<AudioAssetId, WaveformPeaks>,
        external_libraries: &[LoadedExternalLibrary],
        scene_idx: usize,
        layer_idx: usize,
        current_frame: u32,
        actions: &mut InspectorActions,
    ) {
        // Ensure active LibraryViewSource still points to an open library.
        if let LibraryViewSource::External(ext_id) = self.library_source
            && !external_libraries.iter().any(|l| l.id == ext_id)
        {
            self.library_source = LibraryViewSource::Local;
        }

        // 0. Master / External Libraries Selector Card
        let has_linked_assets = project
            .library
            .symbols
            .values()
            .any(|s| s.source_link.is_some())
            || project
                .library
                .swatches
                .values()
                .any(|sw| sw.source_link.is_some());

        section_card(ui, tokens, lang.t("MASTER LIBRARIES", "BIBLIOTECAS MAESTRAS"), |ui| {
            let local_lib_label = lang.t("Project Library", "Biblioteca del proyecto");
            let current_label = match self.library_source {
                LibraryViewSource::Local => local_lib_label.to_string(),
                LibraryViewSource::External(id) => external_libraries
                    .iter()
                    .find(|l| l.id == id)
                    .map(|l| format!("🔗 {}", l.name))
                    .unwrap_or_else(|| local_lib_label.to_string()),
            };

            egui::ComboBox::from_id_salt("celaryr_library_source_combo")
                .selected_text(RichText::new(current_label).size(11.5))
                .width(ui.available_width() - 4.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.library_source,
                        LibraryViewSource::Local,
                        local_lib_label,
                    );
                    if !external_libraries.is_empty() {
                        ui.separator();
                        for ext in external_libraries {
                            ui.selectable_value(
                                &mut self.library_source,
                                LibraryViewSource::External(ext.id),
                                format!("🔗 {}", ext.name),
                            );
                        }
                    }
                });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .small_button(lang.t("+ Open external...", "+ Abrir externa..."))
                    .on_hover_text(lang.t(
                        "Open a .clr or .clrlib file as a reusable master library",
                        "Abrir un archivo .clr o .clrlib como biblioteca maestra reutilizable",
                    ))
                    .clicked()
                {
                    actions.open_external_library = true;
                }
                if ui
                    .small_button(lang.t("Save master...", "Guardar maestra..."))
                    .on_hover_text(lang.t(
                        "Export this library as a master library file (.clrlib)",
                        "Exportar esta biblioteca como archivo maestro (.clrlib)",
                    ))
                    .clicked()
                {
                    actions.save_library_master = true;
                }
            });

            if has_linked_assets {
                ui.add_space(3.0);
                if ui
                    .add_sized(
                        vec2(ui.available_width(), 22.0),
                        egui::Button::new(lang.t("↻ Sync linked assets", "↻ Sincronizar enlazados")),
                    )
                    .on_hover_text(lang.t(
                        "Updates all linked symbols and swatches from their master files",
                        "Actualiza todos los símbolos y colores vinculados desde sus archivos maestros",
                    ))
                    .clicked()
                {
                    actions.sync_all_external_libraries = true;
                }
            }
        });

        // If viewing an External Library, show its read-only asset browser instead of the local library.
        if let LibraryViewSource::External(ext_id) = self.library_source
            && let Some(ext) = external_libraries.iter().find(|l| l.id == ext_id)
        {
            self.show_external_library_browser(ui, tokens, lang, project, ext, actions);
            return;
        }

        // 1. Visual Linked Color Palette (Swatches)
        section_card(ui, tokens, lang.t("COLOR PALETTE", "PALETA DE COLORES"), |ui| {
            // Active target toggle + live Fill / Stroke chips
            let fill_c32 = rgba8_to_color32(tools.settings.fill_color.resolve(&project.library.swatches));
            let stroke_c32 =
                rgba8_to_color32(tools.settings.stroke_color.resolve(&project.library.swatches));

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(lang.t("Apply to:", "Aplicar a:"))
                        .size(11.0)
                        .color(tokens.text_secondary),
                );
                let fill_selected = self.swatch_apply_target == SwatchApplyTarget::Fill;
                if color_chip_toggle(ui, tokens, lang.t("Fill", "Relleno"), fill_c32, fill_selected) {
                    self.swatch_apply_target = SwatchApplyTarget::Fill;
                }
                let stroke_selected = self.swatch_apply_target == SwatchApplyTarget::Stroke;
                if color_chip_toggle(ui, tokens, lang.t("Stroke", "Trazo"), stroke_c32, stroke_selected) {
                    self.swatch_apply_target = SwatchApplyTarget::Stroke;
                }
            });

            ui.add_space(6.0);

            let mut swatches: Vec<ColorSwatch> =
                project.library.swatches.values().cloned().collect();
            swatches.sort_by(|a, b| a.name.cmp(&b.name));
            let used_colors = collect_project_custom_colors(project);

            let tile_size = 28.0_f32;
            let spacing = 6.0_f32;
            let cols = ((ui.available_width() + spacing) / (tile_size + spacing))
                .floor()
                .max(4.0) as usize;

            // Dedicated Transparent swatch tile in Library palette
            ui.horizontal(|ui| {
                let transp_ref = ColorRef::Literal(ColorRgba8::TRANSPARENT);
                let is_active = match self.swatch_apply_target {
                    SwatchApplyTarget::Fill => tools.settings.fill_color == transp_ref,
                    SwatchApplyTarget::Stroke => tools.settings.stroke_color == transp_ref,
                };
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(tile_size, tile_size), Sense::click());
                paint_transparent_swatch_rect(ui.painter_at(rect), rect, CornerRadius::same(6));
                let border = if is_active {
                    Stroke::new(2.0, tokens.accent)
                } else if resp.hovered() {
                    Stroke::new(1.5, tokens.text_primary)
                } else {
                    Stroke::new(1.0, tokens.divider_color())
                };
                ui.painter_at(rect).rect_stroke(
                    rect,
                    CornerRadius::same(6),
                    border,
                    StrokeKind::Inside,
                );
                let target_name = match self.swatch_apply_target {
                    SwatchApplyTarget::Fill => lang.t("Fill", "Relleno"),
                    SwatchApplyTarget::Stroke => lang.t("Stroke", "Trazo"),
                };
                let tip = match lang {
                    Language::English => format!("Transparent — Click: apply to {target_name}"),
                    Language::Spanish => format!("Transparente — Clic: aplicar a {target_name}"),
                };
                if resp.on_hover_text(tip).clicked() {
                    let is_fill = self.swatch_apply_target == SwatchApplyTarget::Fill;
                    if is_fill {
                        tools.settings.fill_color = transp_ref;
                        tools.settings.use_fill = true;
                    } else {
                        tools.settings.stroke_color = transp_ref;
                        tools.settings.use_stroke = true;
                    }
                    apply_swatch_to_selection(
                        project,
                        history,
                        tools,
                        scene_idx,
                        layer_idx,
                        current_frame,
                        transp_ref,
                        is_fill,
                    );
                }
                ui.label(
                    RichText::new(lang.t("Transparent", "Transparente"))
                        .size(11.0)
                        .color(tokens.text_secondary),
                );
            });
            ui.add_space(4.0);

            if swatches.is_empty() && used_colors.is_empty() {
                ui.label(
                    RichText::new(lang.t(
                        "No saved colors. Add one below.",
                        "Sin colores guardados. Añade uno abajo.",
                    ))
                    .size(11.0)
                    .color(tokens.text_muted),
                );
            } else {
                for row in swatches.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = spacing;
                        for sw in row {
                            let c32 = rgba8_to_color32(sw.color);
                            let is_active = match self.swatch_apply_target {
                                SwatchApplyTarget::Fill => {
                                    tools.settings.fill_color == ColorRef::Swatch(sw.id)
                                }
                                SwatchApplyTarget::Stroke => {
                                    tools.settings.stroke_color == ColorRef::Swatch(sw.id)
                                }
                            };

                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(tile_size, tile_size), Sense::click());
                            let painter = ui.painter_at(rect);
                            painter.rect_filled(rect, CornerRadius::same(6), c32);
                            let border = if is_active {
                                Stroke::new(2.0, tokens.accent)
                            } else if resp.hovered() {
                                Stroke::new(1.5, tokens.text_primary)
                            } else {
                                Stroke::new(1.0, tokens.divider_color())
                            };
                            painter.rect_stroke(
                                rect,
                                CornerRadius::same(6),
                                border,
                                StrokeKind::Inside,
                            );

                            let target_name = match self.swatch_apply_target {
                                SwatchApplyTarget::Fill => lang.t("Fill", "Relleno"),
                                SwatchApplyTarget::Stroke => lang.t("Stroke", "Trazo"),
                            };
                            let tip = match lang {
                                Language::English => format!(
                                    "{} ({})\nClick: apply to {}\nRight-click: edit",
                                    sw.name,
                                    format_hex_rgb(c32),
                                    target_name,
                                ),
                                Language::Spanish => format!(
                                    "{} ({})\nClic: aplicar a {}\nClic derecho: editar",
                                    sw.name,
                                    format_hex_rgb(c32),
                                    target_name,
                                ),
                            };
                            let resp = resp.on_hover_text(tip);

                            if resp.clicked() {
                                let is_fill = self.swatch_apply_target == SwatchApplyTarget::Fill;
                                if is_fill {
                                    tools.settings.fill_color = ColorRef::Swatch(sw.id);
                                    tools.settings.use_fill = true;
                                } else {
                                    tools.settings.stroke_color = ColorRef::Swatch(sw.id);
                                    tools.settings.use_stroke = true;
                                }
                                apply_swatch_to_selection(
                                    project,
                                    history,
                                    tools,
                                    scene_idx,
                                    layer_idx,
                                    current_frame,
                                    ColorRef::Swatch(sw.id),
                                    is_fill,
                                );
                            }

                            let mut sw_edit = sw.clone();
                            resp.context_menu(|ui| {
                                ui.set_min_width(170.0);
                                ui.label(RichText::new(&sw_edit.name).strong().size(12.0));
                                ui.horizontal(|ui| {
                                    ui.label("Color:");
                                    let mut edit_c32 = rgba8_to_color32(sw_edit.color);
                                    if ui.color_edit_button_srgba(&mut edit_c32).changed() {
                                        sw_edit.color = color32_to_rgba8(edit_c32);
                                        let _ = history.execute(
                                            Box::new(UpdateSwatchCommand::new(sw_edit.clone())),
                                            project,
                                        );
                                    }
                                    ui.label(
                                        RichText::new(format_hex_rgb(edit_c32))
                                            .monospace()
                                            .size(11.0),
                                    );
                                });
                                ui.separator();
                                if ui.button(lang.t("Apply to Fill", "Aplicar a Relleno")).clicked() {
                                    tools.settings.fill_color = ColorRef::Swatch(sw_edit.id);
                                    tools.settings.use_fill = true;
                                    apply_swatch_to_selection(
                                        project,
                                        history,
                                        tools,
                                        scene_idx,
                                        layer_idx,
                                        current_frame,
                                        ColorRef::Swatch(sw_edit.id),
                                        true,
                                    );
                                    ui.close();
                                }
                                if ui.button(lang.t("Apply to Stroke", "Aplicar a Trazo")).clicked() {
                                    tools.settings.stroke_color = ColorRef::Swatch(sw_edit.id);
                                    tools.settings.use_stroke = true;
                                    apply_swatch_to_selection(
                                        project,
                                        history,
                                        tools,
                                        scene_idx,
                                        layer_idx,
                                        current_frame,
                                        ColorRef::Swatch(sw_edit.id),
                                        false,
                                    );
                                    ui.close();
                                }
                            });
                        }
                    });
                    ui.add_space(4.0);
                }

                if !used_colors.is_empty() {
                    if !swatches.is_empty() {
                        ui.separator();
                    }
                    ui.label(
                        RichText::new(lang.t("In use in shapes", "En uso en figuras"))
                            .size(11.0)
                            .color(tokens.text_secondary),
                    );
                    ui.add_space(4.0);
                    for row in used_colors.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = spacing;
                            for &c in row {
                                let c32 = rgba8_to_color32(c);
                                let color_ref = ColorRef::Literal(c);
                                let is_active = match self.swatch_apply_target {
                                    SwatchApplyTarget::Fill => {
                                        tools.settings.fill_color == color_ref
                                    }
                                    SwatchApplyTarget::Stroke => {
                                        tools.settings.stroke_color == color_ref
                                    }
                                };
                                let (rect, resp) = ui.allocate_exact_size(
                                    vec2(tile_size, tile_size),
                                    Sense::click(),
                                );
                                let painter = ui.painter_at(rect);
                                painter.rect_filled(rect, CornerRadius::same(6), c32);
                                let border = if is_active {
                                    Stroke::new(2.0, tokens.accent)
                                } else if resp.hovered() {
                                    Stroke::new(1.5, tokens.text_primary)
                                } else {
                                    Stroke::new(1.0, tokens.divider_color())
                                };
                                painter.rect_stroke(
                                    rect,
                                    CornerRadius::same(6),
                                    border,
                                    StrokeKind::Inside,
                                );

                                let hex = c.to_hex_rgb();
                                let target_name = match self.swatch_apply_target {
                                    SwatchApplyTarget::Fill => lang.t("Fill", "Relleno"),
                                    SwatchApplyTarget::Stroke => lang.t("Stroke", "Trazo"),
                                };
                                let tip = match lang {
                                    Language::English => format!(
                                        "{hex} (In use)\nClick: apply to {target_name}\nRight-click: save to palette"
                                    ),
                                    Language::Spanish => format!(
                                        "{hex} (En uso)\nClic: aplicar a {target_name}\nClic derecho: guardar en paleta"
                                    ),
                                };
                                let resp = resp.on_hover_text(tip);
                                if resp.clicked() {
                                    let is_fill =
                                        self.swatch_apply_target == SwatchApplyTarget::Fill;
                                    if is_fill {
                                        tools.settings.fill_color = color_ref;
                                        tools.settings.use_fill = true;
                                    } else {
                                        tools.settings.stroke_color = color_ref;
                                        tools.settings.use_stroke = true;
                                    }
                                    apply_swatch_to_selection(
                                        project,
                                        history,
                                        tools,
                                        scene_idx,
                                        layer_idx,
                                        current_frame,
                                        color_ref,
                                        is_fill,
                                    );
                                }
                                resp.context_menu(|ui| {
                                    ui.set_min_width(185.0);
                                    ui.horizontal(|ui| {
                                        let (sw_rect, _) = ui
                                            .allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                                        ui.painter_at(sw_rect).rect_filled(
                                            sw_rect,
                                            CornerRadius::same(2),
                                            c32,
                                        );
                                        ui.label(RichText::new(&hex).monospace().strong().size(12.0));
                                    });
                                    ui.separator();
                                    if ui
                                        .button(lang.t("Apply to Fill", "Aplicar a Relleno"))
                                        .clicked()
                                    {
                                        tools.settings.fill_color = color_ref;
                                        tools.settings.use_fill = true;
                                        apply_swatch_to_selection(
                                            project,
                                            history,
                                            tools,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            color_ref,
                                            true,
                                        );
                                        ui.close();
                                    }
                                    if ui
                                        .button(lang.t("Apply to Stroke", "Aplicar a Trazo"))
                                        .clicked()
                                    {
                                        tools.settings.stroke_color = color_ref;
                                        tools.settings.use_stroke = true;
                                        apply_swatch_to_selection(
                                            project,
                                            history,
                                            tools,
                                            scene_idx,
                                            layer_idx,
                                            current_frame,
                                            color_ref,
                                            false,
                                        );
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui
                                        .button(lang.t(
                                            "Save to Palette (Linked)",
                                            "Guardar en paleta (vinculado)",
                                        ))
                                        .clicked()
                                    {
                                        let swatch = ColorSwatch {
                                            id: ColorSwatchId::new(),
                                            name: hex.clone(),
                                            color: c,
                                            source_link: None,
                                        };
                                        let _ = history.execute(
                                            Box::new(AddSwatchCommand::new(swatch)),
                                            project,
                                        );
                                        ui.close();
                                    }
                                });
                            }
                        });
                        ui.add_space(4.0);
                    }
                }
            }

            ui.separator();
            ui.horizontal(|ui| {
                ui.color_edit_button_srgba(&mut self.new_swatch_color);
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_swatch_name)
                        .desired_width(110.0)
                        .hint_text(lang.t("Name", "Nombre")),
                );
                if ui
                    .button(lang.t("+ Add", "+ Añadir"))
                    .on_hover_text(lang.t("Save linked color to palette", "Guardar color vinculado en la paleta"))
                    .clicked()
                {
                    let swatch = ColorSwatch {
                        id: ColorSwatchId::new(),
                        name: if self.new_swatch_name.trim().is_empty() {
                            format_hex_rgb(self.new_swatch_color)
                        } else {
                            self.new_swatch_name.trim().to_string()
                        },
                        color: color32_to_rgba8(self.new_swatch_color),
                        source_link: None,
                    };
                    let _ = history.execute(Box::new(AddSwatchCommand::new(swatch)), project);
                }
            });
            if ui
                .small_button(lang.t("Save active color", "Guardar color activo"))
                .on_hover_text(lang.t(
                    "Adds the current Fill/Stroke color to the palette",
                    "Añade el color actual de Relleno/Trazo a la paleta",
                ))
                .clicked()
            {
                let active_c = match self.swatch_apply_target {
                    SwatchApplyTarget::Fill => fill_c32,
                    SwatchApplyTarget::Stroke => stroke_c32,
                };
                let swatch = ColorSwatch {
                    id: ColorSwatchId::new(),
                    name: format!("Color {}", project.library.swatches.len() + 1),
                    color: color32_to_rgba8(active_c),
                    source_link: None,
                };
                let _ = history.execute(Box::new(AddSwatchCommand::new(swatch)), project);
            }
        });

        // 2. Symbols with Live Rendered Thumbnails
        section_card(ui, tokens, lang.t("SYMBOLS", "SÍMBOLOS"), |ui| {
            let mut syms: Vec<(SymbolId, String, SymbolKind)> = project
                .library
                .symbols
                .values()
                .map(|s| (s.id, s.name.clone(), s.kind))
                .collect();
            syms.sort_by(|a, b| a.1.cmp(&b.1));

            // Evict thumbnails of deleted symbols.
            self.symbol_thumbs
                .retain(|id, _| project.library.symbols.contains_key(id));

            if syms.is_empty() {
                ui.label(
                    RichText::new(lang.t(
                        "Use F8 or right-click a selection to create a symbol.",
                        "Usa F8 o clic derecho sobre una selección para crear un símbolo.",
                    ))
                    .size(11.0)
                    .color(tokens.text_muted),
                );
            } else {
                let thumb_bg = color32_to_rgba8(tokens.bg_panel);
                for (sym_id, name, kind) in syms {
                    let tex_id = self.get_or_render_symbol_thumb(
                        ui.ctx(),
                        project,
                        bitmaps,
                        sym_id,
                        thumb_bg,
                    );
                    let kind_tag = match kind {
                        SymbolKind::Graphic => lang.t("Graphic", "Gráfico"),
                        SymbolKind::MovieClip => "Clip",
                    };

                    egui::Frame::NONE
                        .fill(tokens.bg_panel)
                        .stroke(Stroke::new(1.0, tokens.divider_color()))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                // Visual preview thumbnail (64x48) — press & drag onto Stage to instantiate
                                let (thumb_rect, thumb_resp) = ui.allocate_exact_size(
                                    vec2(64.0, 48.0),
                                    Sense::click_and_drag(),
                                );
                                let painter = ui.painter_at(thumb_rect);
                                painter.rect_filled(
                                    thumb_rect,
                                    CornerRadius::same(4),
                                    tokens.bg_canvas,
                                );
                                if let Some(tid) = tex_id {
                                    painter.image(
                                        tid,
                                        thumb_rect.shrink(1.0),
                                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                }
                                let thumb_border = if thumb_resp.hovered() || thumb_resp.dragged() {
                                    Stroke::new(1.5, tokens.accent)
                                } else {
                                    Stroke::new(1.0, tokens.divider_color())
                                };
                                painter.rect_stroke(
                                    thumb_rect,
                                    CornerRadius::same(4),
                                    thumb_border,
                                    StrokeKind::Inside,
                                );
                                if thumb_resp.drag_started_by(egui::PointerButton::Primary) {
                                    actions.start_drag = Some(LibraryDragItem::Symbol {
                                        symbol_id: sym_id,
                                        name: name.clone(),
                                        tex_id,
                                    });
                                }
                                thumb_resp
                                    .on_hover_cursor(egui::CursorIcon::Grab)
                                    .on_hover_text(lang.t(
                                        "Drag onto the stage to place an instance",
                                        "Arrastra al escenario para colocar una instancia",
                                    ));

                                ui.vertical(|ui| {
                                    let link_info = project
                                        .library
                                        .symbols
                                        .get(&sym_id)
                                        .and_then(|s| s.source_link.as_ref())
                                        .map(|link| {
                                            project
                                                .library
                                                .external_library(link.library_id)
                                                .map(|lib| format!("{} ({})", lib.name, lib.path))
                                                .unwrap_or_else(|| {
                                                    lang.t("External library", "Biblioteca externa")
                                                        .to_string()
                                                })
                                        });
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&name)
                                                .strong()
                                                .size(12.0)
                                                .color(tokens.text_primary),
                                        );
                                        if let Some(ref info) = link_info {
                                            ui.label(
                                                RichText::new("🔗")
                                                    .size(11.0)
                                                    .color(tokens.accent),
                                            )
                                            .on_hover_text(format!(
                                                "{}: {info}",
                                                lang.t("Linked to", "Enlazado a")
                                            ));
                                        }
                                    });
                                    ui.label(
                                        RichText::new(kind_tag)
                                            .size(10.5)
                                            .color(tokens.text_muted),
                                    );
                                    ui.horizontal(|ui| {
                                        if ui
                                            .small_button(lang.t("Place", "Instanciar"))
                                            .on_hover_text(lang.t(
                                                "Place a new instance on the stage",
                                                "Colocar una nueva instancia en el escenario",
                                            ))
                                            .clicked()
                                            && let Some((scene_id, layer_id)) =
                                                scene_layer_ids(project, scene_idx, layer_idx)
                                        {
                                            let (px, py) = next_instance_position(
                                                project,
                                                scene_idx,
                                                layer_idx,
                                                current_frame,
                                            );
                                            let inst = SymbolInstance {
                                                id: celaryr_model::ElementId::new(),
                                                symbol_id: sym_id,
                                                transform: Transform2D {
                                                    x: px,
                                                    y: py,
                                                    ..Transform2D::IDENTITY
                                                },
                                                color_effect: ColorEffect::default(),
                                                playback: SymbolPlayback::Loop,
                                                first_frame: 0,
                                                blend_mode: BlendMode::Normal,
                                            };
                                            let inst_id = inst.id;
                                            let cmd = AddElementCommand::new(
                                                scene_id,
                                                layer_id,
                                                current_frame,
                                                DisplayElement::SymbolInstance(inst),
                                            );
                                            if history.execute(Box::new(cmd), project).is_ok() {
                                                tools.select_only(inst_id);
                                                tools.active_tool = ToolKind::Selection;
                                                actions.status_message = Some(match lang {
                                                    Language::English => format!(
                                                        "Instance of '{name}' added to stage"
                                                    ),
                                                    Language::Spanish => format!(
                                                        "Instancia de '{name}' añadida al escenario"
                                                    ),
                                                });
                                            }
                                        }
                                        if link_info.is_some() {
                                            if ui
                                                .small_button("↻")
                                                .on_hover_text(lang.t(
                                                    "Sync this symbol from its master library",
                                                    "Sincronizar este símbolo desde su biblioteca maestra",
                                                ))
                                                .clicked()
                                            {
                                                actions.sync_single_symbol = Some(sym_id);
                                            }
                                            if ui
                                                .small_button("⊘")
                                                .on_hover_text(lang.t(
                                                    "Unlink from master library (make local)",
                                                    "Desvincular de la biblioteca maestra (hacer local)",
                                                ))
                                                .clicked()
                                            {
                                                actions.unlink_symbol = Some(sym_id);
                                            }
                                        }
                                        if ui
                                            .small_button("×")
                                            .on_hover_text(lang.t(
                                                "Delete symbol from Library",
                                                "Eliminar símbolo de la Biblioteca",
                                            ))
                                            .clicked()
                                        {
                                            let _ = history.execute(
                                                Box::new(DeleteSymbolCommand::new(sym_id)),
                                                project,
                                            );
                                        }
                                    });
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            }
        });

        // 3. Audio Assets with Mini Waveform Previews
        section_card(ui, tokens, "AUDIO", |ui| {
            if ui
                .button(lang.t(
                    "Import Audio (WAV/MP3/OGG/FLAC)...",
                    "Importar Audio (WAV/MP3/OGG/FLAC)...",
                ))
                .clicked()
            {
                actions.import_audio = true;
            }
            let mut audio_list: Vec<_> = project.library.audio_assets.values().cloned().collect();
            audio_list.sort_by(|a, b| a.name.cmp(&b.name));
            if !audio_list.is_empty() {
                ui.add_space(4.0);
            }
            for meta in audio_list {
                egui::Frame::NONE
                    .fill(tokens.bg_panel)
                    .stroke(Stroke::new(1.0, tokens.divider_color()))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("♪ {}", meta.name))
                                .strong()
                                .size(11.5)
                                .color(tokens.text_primary),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{:.2}s · {} Hz · {} ch",
                                meta.duration_secs, meta.sample_rate, meta.channels
                            ))
                            .size(10.5)
                            .color(tokens.text_muted),
                        );
                        ui.add_space(3.0);
                        paint_audio_waveform_preview(ui, tokens, waveforms.get(&meta.id));
                    });
                ui.add_space(4.0);
            }
        });

        // 4. Bitmap Assets with Image Thumbnails
        section_card(ui, tokens, lang.t("IMAGES / BITMAPS", "IMÁGENES / BITMAPS"), |ui| {
            if ui
                .button(lang.t("Import Image (PNG/JPG/WebP)...", "Importar Imagen (PNG/JPG/WebP)..."))
                .clicked()
            {
                actions.import_bitmap = true;
            }
            self.bitmap_thumbs
                .retain(|id, _| project.library.bitmap_assets.contains_key(id));

            let mut imgs: Vec<_> = project.library.bitmap_assets.values().cloned().collect();
            imgs.sort_by(|a, b| a.name.cmp(&b.name));
            if !imgs.is_empty() {
                ui.add_space(4.0);
            }
            for meta in imgs {
                let tex_id = self.get_or_load_bitmap_thumb(ui.ctx(), meta.id, bitmaps);
                egui::Frame::NONE
                    .fill(tokens.bg_panel)
                    .stroke(Stroke::new(1.0, tokens.divider_color()))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (thumb_rect, thumb_resp) = ui.allocate_exact_size(
                                vec2(64.0, 48.0),
                                Sense::click_and_drag(),
                            );
                            let painter = ui.painter_at(thumb_rect);
                            painter.rect_filled(
                                thumb_rect,
                                CornerRadius::same(4),
                                tokens.bg_canvas,
                            );
                            if let Some(tid) = tex_id {
                                let fit = aspect_fit_rect(
                                    thumb_rect.shrink(2.0),
                                    meta.width as f32,
                                    meta.height as f32,
                                );
                                painter.image(
                                    tid,
                                    fit,
                                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            }
                            let thumb_border = if thumb_resp.hovered() || thumb_resp.dragged() {
                                Stroke::new(1.5, tokens.accent)
                            } else {
                                Stroke::new(1.0, tokens.divider_color())
                            };
                            painter.rect_stroke(
                                thumb_rect,
                                CornerRadius::same(4),
                                thumb_border,
                                StrokeKind::Inside,
                            );
                            if thumb_resp.drag_started_by(egui::PointerButton::Primary) {
                                actions.start_drag = Some(LibraryDragItem::Bitmap {
                                    asset_id: meta.id,
                                    name: meta.name.clone(),
                                    width: meta.width,
                                    height: meta.height,
                                    tex_id,
                                });
                            }
                            thumb_resp
                                .on_hover_cursor(egui::CursorIcon::Grab)
                                .on_hover_text(lang.t(
                                    "Drag onto the stage to place the image",
                                    "Arrastra al escenario para colocar la imagen",
                                ));

                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(&meta.name)
                                        .strong()
                                        .size(11.5)
                                        .color(tokens.text_primary),
                                );
                                ui.label(
                                    RichText::new(format!("{}×{} px", meta.width, meta.height))
                                        .size(10.5)
                                        .color(tokens.text_muted),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    if ui.small_button(lang.t("Place", "Colocar")).clicked()
                                        && let Some((scene_id, layer_id)) =
                                            scene_layer_ids(project, scene_idx, layer_idx)
                                    {
                                        let bmp = BitmapInstance {
                                            id: celaryr_model::ElementId::new(),
                                            asset_id: meta.id,
                                            transform: Transform2D::IDENTITY,
                                            color_effect: ColorEffect::default(),
                                            blend_mode: BlendMode::Normal,
                                        };
                                        let bmp_id = bmp.id;
                                        let cmd = AddElementCommand::new(
                                            scene_id,
                                            layer_id,
                                            current_frame,
                                            DisplayElement::BitmapInstance(bmp),
                                        );
                                        if history.execute(Box::new(cmd), project).is_ok() {
                                            tools.select_only(bmp_id);
                                            tools.active_tool = ToolKind::Selection;
                                        }
                                    }
                                    if ui
                                        .small_button(lang.t("BG", "Fondo"))
                                        .on_hover_text(lang.t(
                                            "Place as locked background layer (exported)",
                                            "Colocar como capa de fondo bloqueada (se exporta)",
                                        ))
                                        .clicked()
                                    {
                                        actions.place_bitmap_role = Some((
                                            meta.id,
                                            ImagePlacementRole::Background,
                                            ImageFitMode::Cover,
                                        ));
                                    }
                                    if ui
                                        .small_button(lang.t("Guide", "Guía"))
                                        .on_hover_text(lang.t(
                                            "Place as locked guide layer at 40% opacity (not exported)",
                                            "Colocar como capa guía bloqueada al 40% de opacidad (no se exporta)",
                                        ))
                                        .clicked()
                                    {
                                        actions.place_bitmap_role = Some((
                                            meta.id,
                                            ImagePlacementRole::Guide,
                                            ImageFitMode::Contain,
                                        ));
                                    }
                                });
                            });
                        });
                    });
                ui.add_space(4.0);
            }
        });
    }

    fn show_external_library_browser(
        &mut self,
        ui: &mut Ui,
        tokens: &ThemeTokens,
        lang: Language,
        project: &Project,
        ext: &LoadedExternalLibrary,
        actions: &mut InspectorActions,
    ) {
        section_card(ui, tokens, lang.t("MASTER BROWSER", "EXPLORADOR MAESTRO"), |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&ext.name)
                        .strong()
                        .size(12.0)
                        .color(tokens.accent),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button(lang.t("Close", "Cerrar"))
                        .on_hover_text(lang.t(
                            "Close this external library from view",
                            "Cerrar esta biblioteca externa de la vista",
                        ))
                        .clicked()
                    {
                        actions.close_external_library = Some(ext.id);
                    }
                });
            });

            ui.label(
                RichText::new(&ext.stored_path)
                    .monospace()
                    .size(10.0)
                    .color(tokens.text_muted),
            );
            ui.add_space(4.0);

            ui.checkbox(
                &mut self.external_import_linked,
                lang.t("Import linked (Master)", "Importar enlazado (Maestra)"),
            )
            .on_hover_text(lang.t(
                "When enabled, the imported symbol keeps a link to this master file so future changes can be synced.",
                "Si está activo, el símbolo importado guarda enlace a este archivo maestro para poder sincronizar cambios futuros.",
            ));

            ui.add_space(4.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.external_search)
                    .desired_width(ui.available_width())
                    .hint_text(lang.t("Search symbol...", "Buscar símbolo...")),
            );

            if !ext.project.library.swatches.is_empty() {
                ui.add_space(4.0);
                if ui
                    .small_button(match lang {
                        Language::English => format!(
                            "Import color palette ({})",
                            ext.project.library.swatches.len()
                        ),
                        Language::Spanish => format!(
                            "Importar paleta de colores ({})",
                            ext.project.library.swatches.len()
                        ),
                    })
                    .on_hover_text(lang.t(
                        "Imports all color swatches from this master library into the current project",
                        "Importa todas las muestras de color de esta biblioteca maestra al proyecto actual",
                    ))
                    .clicked()
                {
                    actions.import_external_palette =
                        Some((ext.id, self.external_import_linked));
                }
            }
        });

        section_card(ui, tokens, lang.t("SYMBOLS IN MASTER", "SÍMBOLOS EN MAESTRA"), |ui| {
            let query = self.external_search.trim().to_lowercase();
            let mut syms: Vec<(SymbolId, String, SymbolKind)> = ext
                .project
                .library
                .symbols
                .values()
                .filter(|s| query.is_empty() || s.name.to_lowercase().contains(&query))
                .map(|s| (s.id, s.name.clone(), s.kind))
                .collect();
            syms.sort_by(|a, b| a.1.cmp(&b.1));

            if syms.is_empty() {
                ui.label(
                    RichText::new(lang.t(
                        "No matching symbols in this library.",
                        "No hay símbolos que coincidan en esta biblioteca.",
                    ))
                    .size(11.0)
                    .color(tokens.text_muted),
                );
                return;
            }

            let linked_lib_id = project
                .library
                .external_libraries
                .iter()
                .find(|l| l.id == ext.id || l.path == ext.stored_path)
                .map(|l| l.id);

            for (sym_id, name, kind) in syms {
                let already_linked = linked_lib_id
                    .and_then(|lid| project.library.find_linked_symbol(lid, sym_id))
                    .is_some();
                let kind_tag = match kind {
                    SymbolKind::Graphic => lang.t("Graphic", "Gráfico"),
                    SymbolKind::MovieClip => "Clip",
                };

                egui::Frame::NONE
                    .fill(tokens.bg_panel)
                    .stroke(Stroke::new(1.0, tokens.divider_color()))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&name)
                                    .strong()
                                    .size(12.0)
                                    .color(tokens.text_primary),
                            );
                            if already_linked {
                                ui.label(
                                    RichText::new(lang.t("🔗 Linked", "🔗 Enlazado"))
                                        .size(10.0)
                                        .color(tokens.accent),
                                );
                            }
                        });
                        ui.label(
                            RichText::new(kind_tag)
                                .size(10.5)
                                .color(tokens.text_muted),
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .small_button(lang.t("Import", "Importar"))
                                .on_hover_text(lang.t(
                                    "Imports the symbol (and its dependencies) into the project library",
                                    "Importa el símbolo (y sus dependencias) a la biblioteca del proyecto",
                                ))
                                .clicked()
                            {
                                actions.import_external_symbol = Some((
                                    ext.id,
                                    sym_id,
                                    self.external_import_linked,
                                    false,
                                ));
                            }
                            if ui
                                .small_button(lang.t("+ Stage", "+ Escenario"))
                                .on_hover_text(lang.t(
                                    "Imports the symbol and places an instance in the current scene",
                                    "Importa el símbolo y coloca una instancia en la escena actual",
                                ))
                                .clicked()
                            {
                                actions.import_external_symbol = Some((
                                    ext.id,
                                    sym_id,
                                    self.external_import_linked,
                                    true,
                                ));
                            }
                        });
                    });
                ui.add_space(4.0);
            }
        });
    }

    fn get_or_render_symbol_thumb(
        &mut self,
        ctx: &egui::Context,
        project: &Project,
        bitmaps: &HashMap<BitmapAssetId, ImageData>,
        symbol_id: SymbolId,
        bg: celaryr_model::project::ColorRgba8,
    ) -> Option<egui::TextureId> {
        let key_hash = symbol_preview_hash(project, symbol_id, bg);
        if let Some((cached_hash, handle)) = self.symbol_thumbs.get(&symbol_id)
            && *cached_hash == key_hash
        {
            return Some(handle.id());
        }
        let img = render_symbol_thumbnail(project, symbol_id, bitmaps, 128, 96, bg)?;
        let handle = ctx.load_texture(
            format!("celaryr_sym_thumb_{symbol_id}"),
            img,
            TextureOptions::LINEAR,
        );
        let id = handle.id();
        self.symbol_thumbs.insert(symbol_id, (key_hash, handle));
        Some(id)
    }

    fn get_or_load_bitmap_thumb(
        &mut self,
        ctx: &egui::Context,
        asset_id: BitmapAssetId,
        bitmaps: &HashMap<BitmapAssetId, ImageData>,
    ) -> Option<egui::TextureId> {
        if let Some(handle) = self.bitmap_thumbs.get(&asset_id) {
            return Some(handle.id());
        }
        let img_data = bitmaps.get(&asset_id)?;
        let raw = img_data.data.data();
        let expected = (img_data.width as usize)
            .saturating_mul(img_data.height as usize)
            .saturating_mul(4);
        if raw.len() < expected || img_data.width == 0 || img_data.height == 0 {
            return None;
        }
        let color_img = ColorImage::from_rgba_unmultiplied(
            [img_data.width as usize, img_data.height as usize],
            &raw[..expected],
        );
        let handle = ctx.load_texture(
            format!("celaryr_bmp_thumb_{asset_id}"),
            color_img,
            TextureOptions::LINEAR,
        );
        let id = handle.id();
        self.bitmap_thumbs.insert(asset_id, handle);
        Some(id)
    }
}

fn paint_visual_stroke_preview(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    tools: &mut ToolController,
    swatches: &HashMap<ColorSwatchId, ColorSwatch>,
    stage_bg: celaryr_model::project::ColorRgba8,
) {
    let w = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 68.0), Sense::click_and_drag());
    if resp.dragged() {
        let dx = f64::from(resp.drag_delta().x) * 0.25;
        if tools.active_tool == ToolKind::Brush {
            let next_max = (tools.settings.brush_config.max_width + dx).clamp(1.0, 64.0);
            tools.settings.brush_config.max_width = next_max;
            if tools.settings.brush_config.min_width > next_max {
                tools.settings.brush_config.min_width = next_max;
            }
        } else {
            tools.settings.stroke_width = (tools.settings.stroke_width + dx).clamp(0.5, 48.0);
        }
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal).on_hover_text(
        lang.t(
            "Drag horizontally to resize stroke",
            "Arrastra horizontalmente para ajustar el grosor",
        ),
    );

    let painter = ui.painter_at(rect);
    if stage_bg.a < 255 {
        let cell = 8.0_f32;
        let c1 = Color32::from_rgb(0x2B, 0x30, 0x3B);
        let c2 = Color32::from_rgb(0x3B, 0x42, 0x52);
        let cols = (rect.width() / cell).ceil() as usize;
        let rows = (rect.height() / cell).ceil() as usize;
        for r in 0..rows {
            for c in 0..cols {
                let x0 = rect.left() + c as f32 * cell;
                let y0 = rect.top() + r as f32 * cell;
                let tile = Rect::from_min_max(
                    pos2(x0, y0),
                    pos2((x0 + cell).min(rect.right()), (y0 + cell).min(rect.bottom())),
                );
                painter.rect_filled(tile, CornerRadius::ZERO, if (r + c) % 2 == 0 { c1 } else { c2 });
            }
        }
    } else {
        painter.rect_filled(rect, CornerRadius::same(6), rgba8_to_color32(stage_bg));
    }

    let stroke_c32 = rgba8_to_color32(tools.settings.stroke_color.resolve(swatches));
    let fill_c32 = rgba8_to_color32(tools.settings.fill_color.resolve(swatches));
    let max_vis_w = rect.height() * 0.56;
    let vis_w = (tools.settings.stroke_width as f32).clamp(0.8, max_vis_w);
    let inner = rect.shrink2(vec2(22.0, 14.0));

    let badge_text = match tools.active_tool {
        ToolKind::Brush => {
            let min_w = tools.settings.brush_config.min_width;
            let max_w = tools.settings.brush_config.max_width;
            let brush_c = if tools.settings.use_fill {
                fill_c32
            } else {
                stroke_c32
            };
            let steps = 28usize;
            let mut upper = Vec::with_capacity(steps + 1);
            let mut lower = Vec::with_capacity(steps + 1);
            let p0 = pos2(inner.left(), inner.center().y + 5.0);
            let p1 = pos2(inner.left() + inner.width() * 0.35, inner.top() - 6.0);
            let p2 = pos2(inner.left() + inner.width() * 0.65, inner.bottom() + 6.0);
            let p3 = pos2(inner.right(), inner.center().y - 5.0);
            let eval_cubic = |t: f32| -> Pos2 {
                let u = 1.0 - t;
                pos2(
                    u * u * u * p0.x
                        + 3.0 * u * u * t * p1.x
                        + 3.0 * u * t * t * p2.x
                        + t * t * t * p3.x,
                    u * u * u * p0.y
                        + 3.0 * u * u * t * p1.y
                        + 3.0 * u * t * t * p2.y
                        + t * t * t * p3.y,
                )
            };
            let eval_tan = |t: f32| -> egui::Vec2 {
                let u = 1.0 - t;
                let tx = 3.0 * u * u * (p1.x - p0.x)
                    + 6.0 * u * t * (p2.x - p1.x)
                    + 3.0 * t * t * (p3.x - p2.x);
                let ty = 3.0 * u * u * (p1.y - p0.y)
                    + 6.0 * u * t * (p2.y - p1.y)
                    + 3.0 * t * t * (p3.y - p2.y);
                let v = vec2(tx, ty);
                let len = v.length().max(1e-4);
                v / len
            };
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let c = eval_cubic(t);
                let tan = eval_tan(t);
                let normal = vec2(-tan.y, tan.x);
                let pressure = (std::f32::consts::PI * t).sin().max(0.0);
                let half_w = ((min_w + (max_w - min_w) * f64::from(pressure)) as f32 * 0.5)
                    .clamp(0.6, max_vis_w * 0.5);
                upper.push(c + normal * half_w);
                lower.push(c - normal * half_w);
            }
            for i in 0..steps {
                let quad = vec![upper[i], upper[i + 1], lower[i + 1], lower[i]];
                painter.add(egui::Shape::convex_polygon(quad, brush_c, Stroke::NONE));
            }
            Some(format!("{min_w:.0}–{max_w:.0} px"))
        }
        ToolKind::Line => {
            if tools.settings.line_mode == LineMode::Polyline {
                let mid_y = inner.center().y;
                let pts = [
                    pos2(inner.left() + 6.0, mid_y + 10.0),
                    pos2(inner.left() + inner.width() * 0.34, mid_y - 12.0),
                    pos2(inner.left() + inner.width() * 0.66, mid_y + 10.0),
                    pos2(inner.right() - 6.0, mid_y - 10.0),
                ];
                let seg_w = vis_w.min(14.0);
                if tools.settings.stroke_cap == StrokeCap::Square {
                    let ext = seg_w * 0.5;
                    let d0 = (pts[1] - pts[0]).normalized();
                    let d1 = (pts[3] - pts[2]).normalized();
                    let mut draw_pts = pts.to_vec();
                    draw_pts[0] -= d0 * ext;
                    draw_pts[3] += d1 * ext;
                    painter.add(egui::Shape::line(draw_pts, Stroke::new(seg_w, stroke_c32)));
                } else {
                    painter.add(egui::Shape::line(pts.to_vec(), Stroke::new(seg_w, stroke_c32)));
                }
                if tools.settings.stroke_cap == StrokeCap::Round {
                    painter.circle_filled(pts[0], seg_w * 0.5, stroke_c32);
                    painter.circle_filled(pts[3], seg_w * 0.5, stroke_c32);
                }
                for ep in pts {
                    painter.circle_filled(ep, 2.2, Color32::WHITE);
                    painter.circle_stroke(
                        ep,
                        2.2,
                        Stroke::new(1.0, Color32::from_rgb(0x18, 0x1B, 0x22)),
                    );
                }
            } else {
                let p0 = pos2(inner.left() + 6.0, inner.center().y);
                let p1 = pos2(inner.right() - 6.0, inner.center().y);
                let (d0, d1) = match tools.settings.stroke_cap {
                    StrokeCap::Butt => (p0, p1),
                    StrokeCap::Round => (p0, p1),
                    StrokeCap::Square => {
                        let ext = vis_w * 0.5;
                        (pos2(p0.x - ext, p0.y), pos2(p1.x + ext, p1.y))
                    }
                };
                painter.line_segment([d0, d1], Stroke::new(vis_w, stroke_c32));
                if tools.settings.stroke_cap == StrokeCap::Round {
                    painter.circle_filled(p0, vis_w * 0.5, stroke_c32);
                    painter.circle_filled(p1, vis_w * 0.5, stroke_c32);
                }
                for ep in [p0, p1] {
                    painter.circle_filled(ep, 2.2, Color32::WHITE);
                    painter.circle_stroke(ep, 2.2, Stroke::new(1.0, Color32::from_rgb(0x18, 0x1B, 0x22)));
                }
            }
            Some(format!("{:.1} px", tools.settings.stroke_width))
        }
        ToolKind::Rectangle => {
            if !tools.settings.use_stroke && !tools.settings.use_fill {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    lang.t("No stroke / fill", "Sin trazo ni relleno"),
                    egui::FontId::proportional(11.0),
                    tokens.text_muted,
                );
                None
            } else {
                let r = Rect::from_center_size(
                    rect.center(),
                    vec2(inner.width().min(92.0), (rect.height() - 26.0).max(22.0)),
                );
                let cr = (tools.settings.rect_corner_radius as f32 * 0.5).clamp(0.0, r.height() * 0.5);
                if tools.settings.use_fill {
                    painter.rect_filled(r, CornerRadius::same(cr as u8), fill_c32);
                }
                if tools.settings.use_stroke {
                    painter.rect_stroke(
                        r,
                        CornerRadius::same(cr as u8),
                        Stroke::new(vis_w.min(18.0), stroke_c32),
                        StrokeKind::Middle,
                    );
                }
                tools
                    .settings
                    .use_stroke
                    .then(|| format!("{:.1} px", tools.settings.stroke_width))
            }
        }
        ToolKind::Oval => {
            if !tools.settings.use_stroke && !tools.settings.use_fill {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    lang.t("No stroke / fill", "Sin trazo ni relleno"),
                    egui::FontId::proportional(11.0),
                    tokens.text_muted,
                );
                None
            } else {
                let rx = (inner.width() * 0.36).min(48.0);
                let ry = ((rect.height() - 24.0) * 0.5).max(12.0);
                let center = rect.center();
                let segs = 32usize;
                let pts: Vec<Pos2> = (0..segs)
                    .map(|i| {
                        let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
                        pos2(center.x + a.cos() * rx, center.y + a.sin() * ry)
                    })
                    .collect();
                if tools.settings.use_fill {
                    painter.add(egui::Shape::convex_polygon(pts.clone(), fill_c32, Stroke::NONE));
                }
                if tools.settings.use_stroke {
                    let mut closed = pts;
                    if let Some(&first) = closed.first() {
                        closed.push(first);
                    }
                    painter.add(egui::Shape::line(closed, Stroke::new(vis_w.min(18.0), stroke_c32)));
                }
                tools
                    .settings
                    .use_stroke
                    .then(|| format!("{:.1} px", tools.settings.stroke_width))
            }
        }
        _ => {
            if !tools.settings.use_stroke && !tools.settings.use_fill {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    lang.t("No stroke / fill", "Sin trazo ni relleno"),
                    egui::FontId::proportional(11.0),
                    tokens.text_muted,
                );
                None
            } else {
                if tools.settings.use_stroke {
                    let p0 = pos2(inner.left(), inner.center().y + 6.0);
                    let p1 = pos2(inner.left() + inner.width() * 0.33, inner.top() - 8.0);
                    let p2 = pos2(inner.left() + inner.width() * 0.67, inner.bottom() + 8.0);
                    let p3 = pos2(inner.right(), inner.center().y - 6.0);
                    let steps = 28usize;
                    let mut pts = Vec::with_capacity(steps + 1);
                    for i in 0..=steps {
                        let t = i as f32 / steps as f32;
                        let u = 1.0 - t;
                        pts.push(pos2(
                            u * u * u * p0.x
                                + 3.0 * u * u * t * p1.x
                                + 3.0 * u * t * t * p2.x
                                + t * t * t * p3.x,
                            u * u * u * p0.y
                                + 3.0 * u * u * t * p1.y
                                + 3.0 * u * t * t * p2.y
                                + t * t * t * p3.y,
                        ));
                    }
                    if tools.settings.stroke_cap == StrokeCap::Square {
                        let ext = vis_w * 0.5;
                        let d0 = (pts[1] - pts[0]).normalized();
                        let d1 = (pts[steps] - pts[steps - 1]).normalized();
                        pts[0] -= d0 * ext;
                        pts[steps] += d1 * ext;
                    }
                    painter.add(egui::Shape::line(pts, Stroke::new(vis_w, stroke_c32)));
                    if tools.settings.stroke_cap == StrokeCap::Round {
                        painter.circle_filled(p0, vis_w * 0.5, stroke_c32);
                        painter.circle_filled(p3, vis_w * 0.5, stroke_c32);
                    }
                }
                if tools.settings.use_fill {
                    let dot = pos2(rect.left() + 12.0, rect.bottom() - 12.0);
                    painter.circle_filled(dot, 5.5, fill_c32);
                    painter.circle_stroke(dot, 5.5, Stroke::new(1.0, tokens.divider_color()));
                }
                tools
                    .settings
                    .use_stroke
                    .then(|| format!("{:.1} px", tools.settings.stroke_width))
            }
        }
    };

    if let Some(txt) = badge_text {
        let pill_pos = pos2(rect.right() - 6.0, rect.top() + 5.0);
        let galley = painter.layout_no_wrap(txt, egui::FontId::monospace(9.5), tokens.text_primary);
        let pill_rect = Rect::from_min_size(
            pos2(pill_pos.x - galley.size().x - 8.0, pill_pos.y),
            vec2(galley.size().x + 8.0, galley.size().y + 3.0),
        );
        painter.rect_filled(
            pill_rect,
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(19, 21, 26, 195),
        );
        painter.galley(pill_rect.min + vec2(4.0, 1.5), galley, tokens.text_primary);
    }

    let border_color = if resp.hovered() || resp.dragged() {
        tokens.accent
    } else {
        tokens.divider_color()
    };
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, border_color),
        StrokeKind::Inside,
    );
}

/// Collects all unique opaque custom (`ColorRef::Literal`) colors currently used by shapes
/// across all scenes, layers, keyframes, and library symbols, excluding colors already stored
/// as saved swatches in `project.library.swatches`.
pub fn collect_project_custom_colors(project: &Project) -> Vec<ColorRgba8> {
    let saved_colors: HashSet<ColorRgba8> = project
        .library
        .swatches
        .values()
        .map(|s| s.color)
        .collect();
    let mut seen: HashSet<ColorRgba8> = HashSet::new();
    let mut out: Vec<ColorRgba8> = Vec::new();

    let mut push_ref = |c_ref: ColorRef| {
        if let ColorRef::Literal(c) = c_ref
            && c.a > 0
            && !saved_colors.contains(&c)
            && seen.insert(c)
        {
            out.push(c);
        }
    };

    let mut collect_from_shape = |shape: &celaryr_model::elements::VectorShape| {
        match &shape.fill {
            Some(FillStyle::Solid(c_ref)) => push_ref(*c_ref),
            Some(FillStyle::LinearGradient { stops, .. })
            | Some(FillStyle::RadialGradient { stops, .. }) => {
                for stop in stops {
                    push_ref(stop.color);
                }
            }
            None => {}
        }
        if let Some(stroke) = &shape.stroke {
            push_ref(stroke.color);
            for &seg_color in stroke.segment_colors.values() {
                push_ref(seg_color);
            }
        }
    };

    let mut collect_from_timeline = |timeline: &celaryr_model::timeline::Timeline| {
        for layer in &timeline.layers {
            for kf in layer.keyframes.values() {
                if let KeyframeContent::Vector(elements) = &kf.content {
                    for el in elements {
                        match el {
                            DisplayElement::VectorObject(group) => {
                                for shape in &group.shapes {
                                    collect_from_shape(shape);
                                }
                            }
                            DisplayElement::PlanarCanvas(sg) => {
                                for shape in sg.faces.iter().chain(sg.edges.iter()) {
                                    collect_from_shape(shape);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    };

    for scene in &project.scenes {
        collect_from_timeline(&scene.timeline);
    }

    let mut symbols: Vec<_> = project.library.symbols.values().collect();
    symbols.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.0.cmp(&b.id.0)));
    for sym in symbols {
        collect_from_timeline(&sym.timeline);
    }

    out
}

fn paint_quick_swatch_strip(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    tools: &mut ToolController,
    swatches: &HashMap<ColorSwatchId, ColorSwatch>,
    used_colors: &[ColorRgba8],
) {
    if swatches.is_empty() && used_colors.is_empty() {
        return;
    }
    let mut sorted: Vec<&ColorSwatch> = swatches.values().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let fill_primary = matches!(tools.active_tool, ToolKind::Brush | ToolKind::PaintBucket);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        let entries = sorted
            .into_iter()
            .map(|sw| (ColorRef::Swatch(sw.id), sw.color, sw.name.clone()))
            .chain(used_colors.iter().map(|&c| {
                let hex = c.to_hex_rgb();
                let label = match lang {
                    Language::English => format!("{hex} (In use)"),
                    Language::Spanish => format!("{hex} (En uso)"),
                };
                (ColorRef::Literal(c), c, label)
            }));
        for (color_ref, color, label) in entries {
            let is_stroke = tools.settings.stroke_color == color_ref;
            let is_fill = tools.settings.fill_color == color_ref;
            let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, CornerRadius::same(4), rgba8_to_color32(color));
            let border = if is_stroke || is_fill {
                Stroke::new(1.8, tokens.accent)
            } else if resp.hovered() {
                Stroke::new(1.2, tokens.text_primary)
            } else {
                Stroke::new(1.0, tokens.divider_color())
            };
            painter.rect_stroke(rect, CornerRadius::same(4), border, StrokeKind::Inside);

            let tip = if fill_primary {
                match lang {
                    Language::English => format!("{label} — Click: Fill · Right-click: Stroke"),
                    Language::Spanish => format!("{label} — Clic: Relleno · Clic der.: Trazo"),
                }
            } else {
                match lang {
                    Language::English => format!("{label} — Click: Stroke · Right-click: Fill"),
                    Language::Spanish => format!("{label} — Clic: Trazo · Clic der.: Relleno"),
                }
            };
            let resp = resp.on_hover_text(tip);
            let shift = ui.input(|i| i.modifiers.shift);
            if resp.clicked() {
                let to_fill = if fill_primary { !shift } else { shift };
                if to_fill {
                    tools.settings.fill_color = color_ref;
                    tools.settings.use_fill = true;
                } else {
                    tools.settings.stroke_color = color_ref;
                    tools.settings.use_stroke = true;
                }
            } else if resp.secondary_clicked() {
                let to_fill = !fill_primary;
                if to_fill {
                    tools.settings.fill_color = color_ref;
                    tools.settings.use_fill = true;
                } else {
                    tools.settings.stroke_color = color_ref;
                    tools.settings.use_stroke = true;
                }
            }
        }
    });
}

fn paint_cap_selector(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    cap: &mut StrokeCap,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(lang.t("Cap", "Extremo"))
                .size(11.0)
                .color(tokens.text_secondary),
        );
        ui.spacing_mut().item_spacing.x = 4.0;
        for (value, tip) in [
            (StrokeCap::Butt, lang.t("Butt", "Plano")),
            (StrokeCap::Round, lang.t("Round", "Redondo")),
            (StrokeCap::Square, lang.t("Square", "Cuadrado")),
        ] {
            let selected = *cap == value;
            let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 24.0), Sense::click());
            let p = ui.painter_at(rect);
            p.rect_filled(
                rect,
                CornerRadius::same(4),
                if selected {
                    tokens.bg_hover
                } else {
                    tokens.bg_panel
                },
            );
            p.rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(
                    if selected { 1.4 } else { 1.0 },
                    if selected {
                        tokens.accent
                    } else {
                        tokens.divider_color()
                    },
                ),
                StrokeKind::Inside,
            );
            let y = rect.center().y;
            let start = pos2(rect.left() + 6.0, y);
            let end = pos2(rect.right() - 12.0, y);
            let bar_w = 8.0_f32;
            match value {
                StrokeCap::Butt => {
                    p.line_segment([start, end], Stroke::new(bar_w, tokens.text_primary));
                }
                StrokeCap::Round => {
                    p.line_segment([start, end], Stroke::new(bar_w, tokens.text_primary));
                    p.circle_filled(end, bar_w * 0.5, tokens.text_primary);
                }
                StrokeCap::Square => {
                    p.line_segment(
                        [start, pos2(end.x + bar_w * 0.5, y)],
                        Stroke::new(bar_w, tokens.text_primary),
                    );
                }
            }
            p.circle_filled(end, 1.8, tokens.accent);
            if resp.on_hover_text(tip).clicked() && *cap != value {
                *cap = value;
                changed = true;
            }
        }
    });
    changed
}

fn paint_join_selector(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    join: &mut StrokeJoin,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(lang.t("Join", "Unión"))
                .size(11.0)
                .color(tokens.text_secondary),
        );
        ui.spacing_mut().item_spacing.x = 4.0;
        for (value, tip) in [
            (StrokeJoin::Miter, lang.t("Miter", "Inglete")),
            (StrokeJoin::Round, lang.t("Round", "Redonda")),
            (StrokeJoin::Bevel, lang.t("Bevel", "Bisel")),
        ] {
            let selected = *join == value;
            let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 24.0), Sense::click());
            let p = ui.painter_at(rect);
            p.rect_filled(
                rect,
                CornerRadius::same(4),
                if selected {
                    tokens.bg_hover
                } else {
                    tokens.bg_panel
                },
            );
            p.rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(
                    if selected { 1.4 } else { 1.0 },
                    if selected {
                        tokens.accent
                    } else {
                        tokens.divider_color()
                    },
                ),
                StrokeKind::Inside,
            );
            let corner = pos2(rect.left() + 12.0, rect.top() + 8.0);
            let right_end = pos2(rect.right() - 7.0, corner.y);
            let bot_end = pos2(corner.x, rect.bottom() - 5.0);
            let fg = tokens.text_primary;
            let hw = 3.2_f32;
            match value {
                StrokeJoin::Miter => {
                    let poly_outer = vec![
                        pos2(corner.x - hw, corner.y - hw),
                        pos2(right_end.x, corner.y - hw),
                        pos2(right_end.x, corner.y + hw),
                        pos2(corner.x + hw, corner.y + hw),
                    ];
                    let poly_down = vec![
                        pos2(corner.x - hw, corner.y - hw),
                        pos2(corner.x + hw, corner.y - hw),
                        pos2(corner.x + hw, bot_end.y),
                        pos2(corner.x - hw, bot_end.y),
                    ];
                    p.add(egui::Shape::convex_polygon(poly_outer, fg, Stroke::NONE));
                    p.add(egui::Shape::convex_polygon(poly_down, fg, Stroke::NONE));
                }
                StrokeJoin::Round => {
                    p.line_segment([corner, right_end], Stroke::new(hw * 2.0, fg));
                    p.line_segment([corner, bot_end], Stroke::new(hw * 2.0, fg));
                    p.circle_filled(corner, hw, fg);
                }
                StrokeJoin::Bevel => {
                    let horiz = vec![
                        pos2(corner.x, corner.y - hw),
                        pos2(right_end.x, corner.y - hw),
                        pos2(right_end.x, corner.y + hw),
                        pos2(corner.x, corner.y + hw),
                    ];
                    let vert = vec![
                        pos2(corner.x - hw, corner.y),
                        pos2(corner.x + hw, corner.y),
                        pos2(corner.x + hw, bot_end.y),
                        pos2(corner.x - hw, bot_end.y),
                    ];
                    let chamfer = vec![
                        pos2(corner.x - hw, corner.y),
                        pos2(corner.x, corner.y - hw),
                        pos2(corner.x + hw, corner.y + hw),
                    ];
                    p.add(egui::Shape::convex_polygon(horiz, fg, Stroke::NONE));
                    p.add(egui::Shape::convex_polygon(vert, fg, Stroke::NONE));
                    p.add(egui::Shape::convex_polygon(chamfer, fg, Stroke::NONE));
                }
            }
            p.circle_filled(corner, 1.4, tokens.accent);
            if resp.on_hover_text(tip).clicked() && *join != value {
                *join = value;
                changed = true;
            }
        }
    });
    changed
}

fn collapsible_section_card(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    id_salt: &str,
    title: &str,
    is_open: &mut bool,
    body: impl FnOnce(&mut Ui),
) -> bool {
    let mut toggled = false;
    egui::Frame::NONE
        .fill(tokens.bg_elevated)
        .stroke(Stroke::new(1.0, tokens.divider_color()))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            let w = ui.available_width();
            ui.set_width(w);
            ui.set_max_width(w);
            let resp = egui::CollapsingHeader::new(
                RichText::new(title)
                    .size(10.5)
                    .strong()
                    .color(tokens.text_muted),
            )
            .id_salt(id_salt)
            .open(Some(*is_open))
            .show(ui, |ui| {
                ui.add_space(2.0);
                body(ui);
            });
            if resp.header_response.clicked() {
                *is_open = !*is_open;
                toggled = true;
            }
        });
    ui.add_space(5.0);
    toggled
}

fn icon_tool_button(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    size: egui::Vec2,
    enabled: bool,
    tooltip: &str,
    paint_fn: impl FnOnce(&egui::Painter, Pos2, Color32),
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let bg = if !enabled {
        Color32::TRANSPARENT
    } else if resp.is_pointer_button_down_on() {
        tokens.bg_hover
    } else if resp.hovered() {
        tokens.bg_hover
    } else {
        tokens.bg_panel
    };
    let border = if enabled && resp.hovered() {
        tokens.accent
    } else {
        tokens.divider_color()
    };
    let fg = if enabled {
        if resp.hovered() {
            tokens.accent
        } else {
            tokens.text_primary
        }
    } else {
        tokens.text_muted
    };
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(4), bg);
    p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, border), StrokeKind::Inside);
    paint_fn(&p, rect.center(), fg);
    resp.on_hover_text(tooltip).clicked() && enabled
}

fn searchable_font_picker<Id: Hash + Copy + std::fmt::Debug>(
    ui: &mut Ui,
    lang: Language,
    id_salt: Id,
    current_family: &mut String,
    search: &mut String,
    families: &[String],
) -> bool {
    let mut changed = false;
    let display = if current_family.trim().is_empty() {
        "Sans"
    } else {
        current_family.as_str()
    };
    egui::ComboBox::from_id_salt(id_salt)
        .selected_text(display)
        .width(150.0)
        .show_ui(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(search)
                    .hint_text(lang.t("Filter fonts...", "Filtrar fuentes..."))
                    .desired_width(170.0),
            );
            ui.separator();
            let q = search.trim().to_ascii_lowercase();
            egui::ScrollArea::vertical()
                .max_height(200.0)
                .show(ui, |ui| {
                    for fam in families {
                        if !q.is_empty() && !fam.to_ascii_lowercase().contains(&q) {
                            continue;
                        }
                        let selected = current_family.eq_ignore_ascii_case(fam);
                        if ui.selectable_label(selected, fam).clicked() && !selected {
                            *current_family = fam.clone();
                            changed = true;
                        }
                    }
                });
        });
    changed
}

fn section_card(ui: &mut Ui, tokens: &ThemeTokens, title: &str, body: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE
        .fill(tokens.bg_elevated)
        .stroke(Stroke::new(1.0, tokens.divider_color()))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            let w = ui.available_width();
            ui.set_width(w);
            ui.set_max_width(w);
            ui.label(
                RichText::new(title)
                    .size(11.0)
                    .strong()
                    .color(tokens.text_muted),
            );
            ui.add_space(4.0);
            body(ui);
        });
    ui.add_space(6.0);
}

fn paint_transparent_swatch_rect(painter: egui::Painter, rect: Rect, radius: CornerRadius) {
    let cell = (rect.width().min(rect.height()) * 0.25).max(3.5);
    let c1 = Color32::from_rgb(0xE2, 0xE5, 0xEC);
    let c2 = Color32::from_rgb(0x9E, 0xA6, 0xB5);
    painter.rect_filled(rect, radius, c1);
    let cols = (rect.width() / cell).ceil() as usize;
    let rows = (rect.height() / cell).ceil() as usize;
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 0 {
                continue;
            }
            let x0 = rect.left() + c as f32 * cell;
            let y0 = rect.top() + r as f32 * cell;
            let tile = Rect::from_min_max(
                pos2(x0, y0),
                pos2((x0 + cell).min(rect.right()), (y0 + cell).min(rect.bottom())),
            );
            painter.rect_filled(tile, CornerRadius::ZERO, c2);
        }
    }
    let inset = 2.0_f32;
    painter.line_segment(
        [
            pos2(rect.left() + inset, rect.bottom() - inset),
            pos2(rect.right() - inset, rect.top() + inset),
        ],
        Stroke::new(1.8, Color32::from_rgb(0xE0, 0x5A, 0x6D)),
    );
}

fn transparent_toggle_button(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    is_transparent: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
    let painter = ui.painter_at(rect);
    paint_transparent_swatch_rect(painter.clone(), rect, CornerRadius::same(3));
    let border = if is_transparent {
        Stroke::new(1.8, tokens.accent)
    } else if resp.hovered() {
        Stroke::new(1.3, tokens.text_primary)
    } else {
        Stroke::new(1.0, tokens.divider_color())
    };
    painter.rect_stroke(rect, CornerRadius::same(3), border, StrokeKind::Inside);
    resp.on_hover_text(lang.t("Transparent", "Transparente"))
        .clicked()
}

#[allow(clippy::too_many_arguments)]
fn paint_selection_quick_swatch_strip(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    cur_fill: Option<&FillStyle>,
    cur_stroke: Option<&StrokeStyle>,
    active_seg: Option<SelectedSegmentRef>,
    swatches: &HashMap<ColorSwatchId, ColorSwatch>,
    used_colors: &[ColorRgba8],
) -> Option<(ColorRef, bool)> {
    let mut picked: Option<(ColorRef, bool)> = None;
    let mut sorted: Vec<&ColorSwatch> = swatches.values().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let active_stroke_ref = if let Some(seg) = active_seg {
        cur_stroke.map(|st| st.color_for_segment(seg.segment_index))
    } else {
        cur_stroke.map(|st| st.color)
    };
    let active_fill_ref = match cur_fill {
        Some(FillStyle::Solid(c)) => Some(*c),
        _ => None,
    };

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);

        // Transparent tile first
        let transp_ref = ColorRef::Literal(ColorRgba8::TRANSPARENT);
        let (trect, tresp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
        paint_transparent_swatch_rect(ui.painter_at(trect), trect, CornerRadius::same(4));
        let t_active = active_stroke_ref == Some(transp_ref) || active_fill_ref == Some(transp_ref);
        let t_border = if t_active {
            Stroke::new(1.8, tokens.accent)
        } else if tresp.hovered() {
            Stroke::new(1.2, tokens.text_primary)
        } else {
            Stroke::new(1.0, tokens.divider_color())
        };
        ui.painter_at(trect)
            .rect_stroke(trect, CornerRadius::same(4), t_border, StrokeKind::Inside);
        let t_tip = if let Some(seg) = active_seg {
            match lang {
                Language::English => format!(
                    "Transparent — Click: Segment #{} · Right-click/Shift: Fill",
                    seg.segment_index + 1
                ),
                Language::Spanish => format!(
                    "Transparente — Clic: Segmento #{} · Clic der./Shift: Relleno",
                    seg.segment_index + 1
                ),
            }
        } else {
            lang.t(
                "Transparent — Click: Stroke · Right-click/Shift: Fill",
                "Transparente — Clic: Trazo · Clic der./Shift: Relleno",
            )
            .to_string()
        };
        let tresp = tresp.on_hover_text(t_tip);
        let shift = ui.input(|i| i.modifiers.shift);
        if tresp.clicked() {
            picked = Some((transp_ref, shift));
        } else if tresp.secondary_clicked() {
            picked = Some((transp_ref, true));
        }

        let entries = sorted
            .into_iter()
            .map(|sw| (ColorRef::Swatch(sw.id), sw.color, sw.name.clone()))
            .chain(used_colors.iter().map(|&c| {
                let hex = format_hex_rgba_label(c);
                let label = match lang {
                    Language::English => format!("{hex} (In use)"),
                    Language::Spanish => format!("{hex} (En uso)"),
                };
                (ColorRef::Literal(c), c, label)
            }));
        for (color_ref, color, label) in entries {
            let is_active =
                active_stroke_ref == Some(color_ref) || active_fill_ref == Some(color_ref);
            let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, CornerRadius::same(4), rgba8_to_color32(color));
            let border = if is_active {
                Stroke::new(1.8, tokens.accent)
            } else if resp.hovered() {
                Stroke::new(1.2, tokens.text_primary)
            } else {
                Stroke::new(1.0, tokens.divider_color())
            };
            painter.rect_stroke(rect, CornerRadius::same(4), border, StrokeKind::Inside);

            let tip = if let Some(seg) = active_seg {
                match lang {
                    Language::English => format!(
                        "{label} — Click: Segment #{} · Right-click/Shift: Fill",
                        seg.segment_index + 1
                    ),
                    Language::Spanish => format!(
                        "{label} — Clic: Segmento #{} · Clic der./Shift: Relleno",
                        seg.segment_index + 1
                    ),
                }
            } else {
                match lang {
                    Language::English => format!("{label} — Click: Stroke · Right-click/Shift: Fill"),
                    Language::Spanish => format!("{label} — Clic: Trazo · Clic der./Shift: Relleno"),
                }
            };
            let resp = resp.on_hover_text(tip);
            let shift = ui.input(|i| i.modifiers.shift);
            if resp.clicked() {
                picked = Some((color_ref, shift));
            } else if resp.secondary_clicked() {
                picked = Some((color_ref, true));
            }
        }
    });
    picked
}

#[allow(clippy::too_many_arguments)]
fn color_ref_picker(
    ui: &mut Ui,
    lang: Language,
    id_salt: impl egui::AsIdSalt,
    label: &str,
    color_ref: &mut ColorRef,
    swatches: &HashMap<ColorSwatchId, ColorSwatch>,
    used_colors: &[ColorRgba8],
    allow_transparent: bool,
) -> bool {
    ui.push_id(id_salt, |ui| {
        let mut changed = false;
        ui.horizontal(|ui| {
            if !label.is_empty() {
                ui.label(label);
            }
            let resolved = color_ref.resolve(swatches);
            let mut srgba = resolved.to_u8_array();
            if ui.color_edit_button_srgba_unmultiplied(&mut srgba).changed() {
                *color_ref = ColorRef::Literal(ColorRgba8::new(
                    srgba[0], srgba[1], srgba[2], srgba[3],
                ));
                changed = true;
            }
            if allow_transparent {
                let is_transp = resolved.a == 0;
                let (trect, tresp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                paint_transparent_swatch_rect(ui.painter_at(trect), trect, CornerRadius::same(3));
                let border = if is_transp {
                    Stroke::new(1.8, ui.visuals().selection.stroke.color)
                } else if tresp.hovered() {
                    Stroke::new(1.3, ui.visuals().widgets.hovered.fg_stroke.color)
                } else {
                    Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
                };
                ui.painter_at(trect).rect_stroke(
                    trect,
                    CornerRadius::same(3),
                    border,
                    StrokeKind::Inside,
                );
                if tresp
                    .on_hover_text(lang.t("Set transparent", "Hacer transparente"))
                    .clicked()
                    && !is_transp
                {
                    *color_ref = ColorRef::Literal(ColorRgba8::TRANSPARENT);
                    changed = true;
                }
            }
            let updated_resolved = color_ref.resolve(swatches);
            let tag = match color_ref {
                ColorRef::Literal(_) => format_hex_rgba_label(updated_resolved),
                ColorRef::Swatch(id) => swatches
                    .get(id)
                    .map(|s| format!("🔗 {}", s.name))
                    .unwrap_or_else(|| "🔗 Swatch".to_string()),
            };
            egui::ComboBox::from_id_salt("swatch_combo")
                .width(86.0)
                .selected_text(RichText::new(tag).size(11.0))
                .show_ui(ui, |ui| {
                    if allow_transparent {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                            paint_transparent_swatch_rect(
                                ui.painter_at(r),
                                r,
                                CornerRadius::same(2),
                            );
                            if ui
                                .selectable_label(
                                    updated_resolved.a == 0,
                                    lang.t("Transparent", "Transparente"),
                                )
                                .clicked()
                            {
                                *color_ref = ColorRef::Literal(ColorRgba8::TRANSPARENT);
                                changed = true;
                            }
                        });
                        if !swatches.is_empty() || !used_colors.is_empty() {
                            ui.separator();
                        }
                    }
                    let mut sorted: Vec<&ColorSwatch> = swatches.values().collect();
                    sorted.sort_by(|a, b| a.name.cmp(&b.name));
                    for sw in sorted {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                            ui.painter_at(r).rect_filled(
                                r,
                                CornerRadius::same(2),
                                rgba8_to_color32(sw.color),
                            );
                            if ui
                                .selectable_label(*color_ref == ColorRef::Swatch(sw.id), &sw.name)
                                .clicked()
                            {
                                *color_ref = ColorRef::Swatch(sw.id);
                                changed = true;
                            }
                        });
                    }
                    if !used_colors.is_empty() {
                        if !swatches.is_empty() {
                            ui.separator();
                        }
                        ui.label(
                            RichText::new(lang.t("In use", "En uso"))
                                .size(10.5)
                                .weak(),
                        );
                        for &c in used_colors {
                            ui.horizontal(|ui| {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                                ui.painter_at(r).rect_filled(
                                    r,
                                    CornerRadius::same(2),
                                    rgba8_to_color32(c),
                                );
                                if ui
                                    .selectable_label(
                                        *color_ref == ColorRef::Literal(c),
                                        format_hex_rgba_label(c),
                                    )
                                    .clicked()
                                {
                                    *color_ref = ColorRef::Literal(c);
                                    changed = true;
                                }
                            });
                        }
                    }
                    if !allow_transparent && swatches.is_empty() && used_colors.is_empty() {
                        ui.label(
                            RichText::new(lang.t("No palette colors yet", "Sin colores en paleta"))
                                .size(11.0)
                                .weak(),
                        );
                    }
                });
        });
        changed
    })
    .inner
}

fn draw_bezier_ease_editor(ui: &mut Ui, tokens: &ThemeTokens, tween: &mut TweenConfig) {
    let size = vec2(150.0, 120.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let inner = rect.shrink(12.0);
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(6), tokens.bg_panel);
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, tokens.divider_color()),
        StrokeKind::Inside,
    );

    let to_screen = |pt: [f64; 2]| -> Pos2 {
        pos2(
            inner.left() + pt[0] as f32 * inner.width(),
            inner.bottom() - pt[1] as f32 * inner.height(),
        )
    };
    let from_screen = |p: Pos2| -> [f64; 2] {
        [
            f64::from(((p.x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0)),
            f64::from(((inner.bottom() - p.y) / inner.height().max(1.0)).clamp(-0.25, 1.25)),
        ]
    };

    let p0 = to_screen([0.0, 0.0]);
    let p1 = to_screen(tween.p1);
    let p2 = to_screen(tween.p2);
    let p3 = to_screen([1.0, 1.0]);

    // Interactive dragging of nearest control point P1 or P2.
    if (response.dragged() || response.clicked())
        && let Some(ptr) = response.interact_pointer_pos()
    {
        if ptr.distance(p1) <= ptr.distance(p2) {
            tween.p1 = from_screen(ptr);
        } else {
            tween.p2 = from_screen(ptr);
        }
    }

    // Diagonal reference line.
    painter.line_segment([p0, p3], Stroke::new(1.0, tokens.divider_color()));

    // Sample cubic Bezier curve.
    let mut curve_pts = Vec::with_capacity(25);
    for i in 0..=24 {
        let t = i as f64 / 24.0;
        let inv = 1.0 - t;
        let x = 3.0 * inv * inv * t * tween.p1[0]
            + 3.0 * inv * t * t * tween.p2[0]
            + t * t * t;
        let y = 3.0 * inv * inv * t * tween.p1[1]
            + 3.0 * inv * t * t * tween.p2[1]
            + t * t * t;
        curve_pts.push(to_screen([x, y]));
    }
    painter.add(egui::Shape::line(
        curve_pts,
        Stroke::new(2.0, tokens.tween_accent),
    ));

    // Handle arms & draggable dots.
    painter.line_segment([p0, p1], Stroke::new(1.0, tokens.text_muted));
    painter.line_segment([p3, p2], Stroke::new(1.0, tokens.text_muted));
    painter.circle_filled(p1, 5.0, tokens.accent);
    painter.circle_filled(p2, 5.0, tokens.accent);
}

fn scene_layer_ids(
    project: &Project,
    scene_idx: usize,
    layer_idx: usize,
) -> Option<(celaryr_model::SceneId, celaryr_model::LayerId)> {
    let scene = project.scenes.get(scene_idx)?;
    let layer = scene.timeline.layers.get(layer_idx)?;
    Some((scene.id, layer.id))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_swatch_to_selection(
    project: &mut Project,
    history: &mut CommandHistory,
    tools: &ToolController,
    scene_idx: usize,
    layer_idx: usize,
    current_frame: u32,
    color_ref: ColorRef,
    is_fill: bool,
) {
    if tools.selected_ids.is_empty() {
        return;
    }
    let Some((scene_id, layer_id)) = scene_layer_ids(project, scene_idx, layer_idx) else {
        return;
    };

    // If applying a stroke color while a specific segment is selected, update only that segment.
    if !is_fill
        && let Some(seg) = tools.selected_segment
        && tools.selected_ids.contains(&seg.group_id)
    {
        let found = project
            .scenes
            .get(scene_idx)
            .and_then(|s| s.timeline.layers.get(layer_idx))
            .and_then(|l| l.keyframe_at(current_frame))
            .and_then(|(_, kf)| kf.content.as_vector())
            .and_then(|els| {
                els.iter().find_map(|e| match e {
                    DisplayElement::VectorObject(g) if g.id == seg.group_id => g
                        .shapes
                        .iter()
                        .find(|s| s.id == seg.shape_id)
                        .map(|s| (s.fill.clone(), s.stroke.clone())),
                    _ => None,
                })
            });
        if let Some((cur_fill, cur_stroke)) = found {
            let mut st = cur_stroke.unwrap_or_else(|| {
                tools
                    .settings
                    .build_stroke()
                    .unwrap_or_else(|| StrokeStyle::new(color_ref, 3.0))
            });
            st.set_segment_color(seg.segment_index, color_ref);
            let cmd = UpdateShapeStyleCommand::new(
                scene_id,
                layer_id,
                current_frame,
                seg.group_id,
                seg.shape_id,
                cur_fill,
                Some(st),
            );
            let _ = history.execute(Box::new(cmd), project);
            return;
        }
    }

    let targets: Vec<(
        celaryr_model::ElementId,
        celaryr_model::ElementId,
        Option<FillStyle>,
        Option<StrokeStyle>,
    )> = project
        .scenes
        .get(scene_idx)
        .and_then(|s| s.timeline.layers.get(layer_idx))
        .and_then(|l| l.keyframe_at(current_frame))
        .and_then(|(_, kf)| kf.content.as_vector())
        .map(|els| {
            els.iter()
                .filter(|e| tools.selected_ids.contains(&e.id()))
                .filter_map(|e| match e {
                    DisplayElement::VectorObject(g) => Some(g),
                    _ => None,
                })
                .flat_map(|g| {
                    g.shapes
                        .iter()
                        .map(move |s| (g.id, s.id, s.fill.clone(), s.stroke.clone()))
                })
                .collect()
        })
        .unwrap_or_default();

    for (gid, sid, cur_fill, cur_stroke) in targets {
        let (next_fill, next_stroke) = if is_fill {
            (Some(FillStyle::Solid(color_ref)), cur_stroke)
        } else {
            let mut st = cur_stroke.unwrap_or_else(|| {
                tools
                    .settings
                    .build_stroke()
                    .unwrap_or_else(|| StrokeStyle::new(color_ref, 3.0))
            });
            st.color = color_ref;
            (cur_fill, Some(st))
        };
        let cmd = UpdateShapeStyleCommand::new(
            scene_id,
            layer_id,
            current_frame,
            gid,
            sid,
            next_fill,
            next_stroke,
        );
        let _ = history.execute(Box::new(cmd), project);
    }
}

/// Computes a non-overlapping placement position for a newly instantiated symbol,
/// starting at the stage center and cascading by `(+28, +28)` if another element is already there.
fn next_instance_position(
    project: &Project,
    scene_idx: usize,
    layer_idx: usize,
    current_frame: u32,
) -> (f64, f64) {
    let mut x = f64::from(project.settings.width) * 0.5;
    let mut y = f64::from(project.settings.height) * 0.5;
    let existing: Vec<(f64, f64)> = project
        .scenes
        .get(scene_idx)
        .and_then(|s| s.timeline.layers.get(layer_idx))
        .and_then(|l| l.keyframe_at(current_frame))
        .and_then(|(_, kf)| kf.content.as_vector())
        .map(|els| {
            els.iter()
                .filter_map(|e| e.transform().map(|t| (t.x, t.y)))
                .collect()
        })
        .unwrap_or_default();

    for _ in 0..16 {
        let occupied = existing
            .iter()
            .any(|&(ex, ey)| (ex - x).hypot(ey - y) < 12.0);
        if !occupied {
            break;
        }
        x += 28.0;
        y += 28.0;
    }
    (x, y)
}

fn color_chip_toggle(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    label: &str,
    chip_color: Color32,
    selected: bool,
) -> bool {
    let desired = vec2(74.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let painter = ui.painter_at(rect);
    let bg = if selected {
        Color32::from_rgba_unmultiplied(tokens.accent.r(), tokens.accent.g(), tokens.accent.b(), 36)
    } else if resp.hovered() {
        tokens.bg_hover
    } else {
        tokens.bg_panel
    };
    let stroke = if selected {
        Stroke::new(1.2, tokens.accent)
    } else {
        Stroke::new(1.0, tokens.divider_color())
    };
    painter.rect_filled(rect, CornerRadius::same(5), bg);
    painter.rect_stroke(rect, CornerRadius::same(5), stroke, StrokeKind::Inside);

    let chip_rect = Rect::from_min_size(pos2(rect.left() + 6.0, rect.center().y - 6.0), vec2(12.0, 12.0));
    painter.rect_filled(chip_rect, CornerRadius::same(3), chip_color);
    painter.rect_stroke(
        chip_rect,
        CornerRadius::same(3),
        Stroke::new(1.0, tokens.divider_color()),
        StrokeKind::Inside,
    );

    let text_color = if selected {
        tokens.text_primary
    } else {
        tokens.text_secondary
    };
    painter.text(
        pos2(chip_rect.right() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(11.0),
        text_color,
    );
    resp.clicked()
}

fn aspect_fit_rect(bounds: Rect, src_w: f32, src_h: f32) -> Rect {
    if src_w <= 0.0 || src_h <= 0.0 || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return bounds;
    }
    let scale = (bounds.width() / src_w).min(bounds.height() / src_h);
    let w = src_w * scale;
    let h = src_h * scale;
    Rect::from_center_size(bounds.center(), vec2(w, h))
}

fn paint_audio_waveform_preview(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    peaks: Option<&WaveformPeaks>,
) {
    let w = ui.available_width().max(80.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(4), tokens.bg_canvas);
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, tokens.divider_color()),
        StrokeKind::Inside,
    );

    let mid_y = rect.center().y;
    painter.line_segment(
        [pos2(rect.left() + 2.0, mid_y), pos2(rect.right() - 2.0, mid_y)],
        Stroke::new(1.0, tokens.divider_color()),
    );

    let Some(peaks) = peaks else {
        return;
    };
    if peaks.total_frames == 0 {
        return;
    }
    let inner = rect.shrink2(vec2(3.0, 3.0));
    let bins = (inner.width() / 2.0).floor().clamp(8.0, 120.0) as usize;
    let buckets = peaks.query_range(0, peaks.total_frames, bins);
    let half_h = inner.height() * 0.5;
    let step_x = inner.width() / bins.max(1) as f32;

    for (i, b) in buckets.iter().enumerate() {
        let x = inner.left() + (i as f32 + 0.5) * step_x;
        let y_top = mid_y - b.max.clamp(0.0, 1.0) * half_h;
        let y_bot = mid_y - b.min.clamp(-1.0, 0.0) * half_h;
        painter.line_segment(
            [pos2(x, y_top.min(mid_y - 0.5)), pos2(x, y_bot.max(mid_y + 0.5))],
            Stroke::new(1.4, tokens.audio_wave),
        );
    }
}

fn symbol_preview_hash(
    project: &Project,
    symbol_id: SymbolId,
    bg: celaryr_model::project::ColorRgba8,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    symbol_id.hash(&mut hasher);
    bg.r.hash(&mut hasher);
    bg.g.hash(&mut hasher);
    bg.b.hash(&mut hasher);
    bg.a.hash(&mut hasher);
    if let Some(sym) = project.library.symbols.get(&symbol_id) {
        format!("{sym:?}").hash(&mut hasher);
    }
    let mut sw: Vec<_> = project.library.swatches.values().collect();
    sw.sort_by_key(|s| s.id);
    for s in sw {
        s.id.hash(&mut hasher);
        s.color.r.hash(&mut hasher);
        s.color.g.hash(&mut hasher);
        s.color.b.hash(&mut hasher);
        s.color.a.hash(&mut hasher);
    }
    hasher.finish()
}

/// Renders a crisp, aspect-fitted CPU preview thumbnail of a library [`Symbol`] at frame 0.
pub(crate) fn render_symbol_thumbnail(
    project: &Project,
    symbol_id: SymbolId,
    bitmaps: &HashMap<BitmapAssetId, ImageData>,
    thumb_w: u32,
    thumb_h: u32,
    bg: celaryr_model::project::ColorRgba8,
) -> Option<ColorImage> {
    if !project.library.symbols.contains_key(&symbol_id) || thumb_w == 0 || thumb_h == 0 {
        return None;
    }

    let inst = SymbolInstance {
        id: celaryr_model::ElementId::new(),
        symbol_id,
        transform: Transform2D::IDENTITY,
        color_effect: ColorEffect::default(),
        playback: SymbolPlayback::SingleFrame { frame: 0 },
        first_frame: 0,
        blend_mode: BlendMode::Normal,
    };
    let inst_el = DisplayElement::SymbolInstance(inst);
    let local_bb = element_local_bbox(&inst_el, project);

    let mut temp = Project::new_default();
    temp.settings.width = thumb_w;
    temp.settings.height = thumb_h;
    temp.settings.background_color = bg;
    temp.library = project.library.clone();
    if let Some(kf) = temp.scenes[0].timeline.layers[0].keyframes.get_mut(&0) {
        kf.content = celaryr_model::timeline::KeyframeContent::Vector(vec![inst_el]);
    }

    let mut eval = evaluate_scene(&temp, 0, 0).ok()?;

    let pad = 8.0;
    let avail_w = (f64::from(thumb_w) - pad * 2.0).max(8.0);
    let avail_h = (f64::from(thumb_h) - pad * 2.0).max(8.0);
    let src_w = local_bb.width().max(1.0);
    let src_h = local_bb.height().max(1.0);
    let scale = (avail_w / src_w).min(avail_h / src_h).clamp(1e-3, 100.0);
    let cx = local_bb.center().x;
    let cy = local_bb.center().y;

    let fit_affine = kurbo::Affine::translate((f64::from(thumb_w) * 0.5, f64::from(thumb_h) * 0.5))
        * kurbo::Affine::scale(scale)
        * kurbo::Affine::translate((-cx, -cy));
    eval.camera_transform = fit_affine;

    let mut options = StageRenderOptions::editor_default();
    options.target_width = Some(thumb_w);
    options.target_height = Some(thumb_h);
    options.pasteboard_color = Some(bg);
    options.stage_border = None;

    let mut cpu = CpuRenderer::new(thumb_w, thumb_h).ok()?;
    let mut pixels = cpu
        .render_to_premul_rgba8_with_swatches(
            &eval,
            None,
            Some(bitmaps),
            Some(&project.library.swatches),
            &options,
        )
        .ok()?;
    unpremultiply_rgba8(&mut pixels);
    Some(ColorImage::from_rgba_unmultiplied(
        [thumb_w as usize, thumb_h as usize],
        &pixels,
    ))
}

fn gap_close_label(size: GapCloseSize, lang: Language) -> &'static str {
    match size {
        GapCloseSize::None => lang.t("None", "Ninguno"),
        GapCloseSize::Small => lang.t("Small", "Pequeño"),
        GapCloseSize::Medium => lang.t("Medium", "Medio"),
        GapCloseSize::Large => lang.t("Large", "Grande"),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_gradient_editor<Id: Hash + Copy + std::fmt::Debug>(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    id_salt: Id,
    stops: &mut Vec<GradientStop>,
    extend: &mut GradientExtend,
    swatches: &HashMap<ColorSwatchId, ColorSwatch>,
    used_colors: &[ColorRgba8],
) -> bool {
    let mut changed = false;
    // Preview strip
    let strip_w = ui.available_width().max(80.0);
    let (rect, _) = ui.allocate_exact_size(vec2(strip_w, 16.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let segments = 24usize;
    let mut sorted = stops.clone();
    sorted.sort_by(|a, b| a.offset.partial_cmp(&b.offset).unwrap_or(std::cmp::Ordering::Equal));
    for i in 0..segments {
        let t = (i as f32 + 0.5) / segments as f32;
        let col = sample_gradient_stop_color(&sorted, t, swatches);
        let x0 = rect.left() + (i as f32 / segments as f32) * rect.width();
        let x1 = rect.left() + ((i + 1) as f32 / segments as f32) * rect.width();
        painter.rect_filled(
            Rect::from_min_max(pos2(x0, rect.top()), pos2(x1, rect.bottom())),
            CornerRadius::ZERO,
            rgba8_to_color32(col),
        );
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(1.0, tokens.divider_color()),
        StrokeKind::Inside,
    );

    // Stop rows
    let mut remove_idx: Option<usize> = None;
    let can_remove = stops.len() > 2;
    for (idx, stop) in stops.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let mut pct = (stop.offset.clamp(0.0, 1.0) * 100.0).round();
            if ui
                .add(egui::DragValue::new(&mut pct).range(0.0..=100.0).suffix("%"))
                .changed()
            {
                stop.offset = pct / 100.0;
                changed = true;
            }
            if color_ref_picker(
                ui,
                lang,
                (id_salt, idx),
                "",
                &mut stop.color,
                swatches,
                used_colors,
                true,
            ) {
                changed = true;
            }
            if can_remove && ui.small_button("×").clicked() {
                remove_idx = Some(idx);
            }
        });
    }
    if let Some(i) = remove_idx {
        stops.remove(i);
        changed = true;
    }

    ui.horizontal(|ui| {
        if ui.small_button(lang.t("+ Stop", "+ Parada")).clicked() {
            let mid_col = sample_gradient_stop_color(&sorted, 0.5, swatches);
            stops.push(GradientStop {
                offset: 0.5,
                color: ColorRef::Literal(mid_col),
            });
            stops.sort_by(|a, b| a.offset.partial_cmp(&b.offset).unwrap_or(std::cmp::Ordering::Equal));
            changed = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (mode, label) in [
                (GradientExtend::Reflect, lang.t("Ref", "Ref")),
                (GradientExtend::Repeat, lang.t("Rep", "Rep")),
                (GradientExtend::Pad, lang.t("Pad", "Pad")),
            ] {
                if ui.selectable_label(*extend == mode, label).clicked() && *extend != mode {
                    *extend = mode;
                    changed = true;
                }
            }
        });
    });

    if changed {
        stops.sort_by(|a, b| a.offset.partial_cmp(&b.offset).unwrap_or(std::cmp::Ordering::Equal));
    }
    changed
}

fn sample_gradient_stop_color(
    sorted_stops: &[GradientStop],
    t: f32,
    swatches: &HashMap<ColorSwatchId, ColorSwatch>,
) -> ColorRgba8 {
    let Some(first) = sorted_stops.first() else {
        return ColorRgba8::WHITE;
    };
    if sorted_stops.len() == 1 || t <= first.offset {
        return first.color.resolve(swatches);
    }
    let last = sorted_stops[sorted_stops.len() - 1].clone();
    if t >= last.offset {
        return last.color.resolve(swatches);
    }
    for pair in sorted_stops.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        if t >= a.offset && t <= b.offset {
            let span = (b.offset - a.offset).max(1e-6);
            let u = ((t - a.offset) / span).clamp(0.0, 1.0);
            let ca = a.color.resolve(swatches);
            let cb = b.color.resolve(swatches);
            let lerp = |x: u8, y: u8| -> u8 {
                (f32::from(x) + (f32::from(y) - f32::from(x)) * u).round() as u8
            };
            return ColorRgba8::new(lerp(ca.r, cb.r), lerp(ca.g, cb.g), lerp(ca.b, cb.b), lerp(ca.a, cb.a));
        }
    }
    last.color.resolve(swatches)
}

fn paint_dash_presets(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    dash_pattern: &mut Vec<f64>,
) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            RichText::new(lang.t("Dash:", "Guiones:"))
                .size(11.0)
                .color(tokens.text_secondary),
        );
        let presets: [(&str, &[f64]); 4] = [
            (lang.t("Solid", "Continua"), &[]),
            (lang.t("Dashed", "Discontinua"), &[12.0, 8.0]),
            (lang.t("Dotted", "Punteada"), &[2.0, 6.0]),
            (lang.t("Dash-Dot", "Guion-Punto"), &[14.0, 6.0, 2.0, 6.0]),
        ];
        for (idx, (tip, pat)) in presets.iter().enumerate() {
            let selected = dash_pattern.as_slice() == *pat;
            let (rect, resp) = ui.allocate_exact_size(vec2(46.0, 22.0), Sense::click());
            let p = ui.painter_at(rect);
            let bg = if resp.hovered() {
                tokens.bg_hover
            } else {
                tokens.bg_panel
            };
            let border = if selected {
                tokens.accent
            } else {
                tokens.divider_color()
            };
            p.rect_filled(rect, CornerRadius::same(4), bg);
            p.rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(if selected { 1.4 } else { 1.0 }, border),
                StrokeKind::Inside,
            );
            let y = rect.center().y;
            let x0 = rect.left() + 6.0;
            let x1 = rect.right() - 6.0;
            let fg = if selected {
                tokens.accent
            } else {
                tokens.text_primary
            };
            let st = Stroke::new(2.0, fg);
            match idx {
                0 => {
                    p.line_segment([pos2(x0, y), pos2(x1, y)], st);
                }
                1 => {
                    let mut x = x0;
                    while x < x1 - 1.0 {
                        let xe = (x + 7.5).min(x1);
                        p.line_segment([pos2(x, y), pos2(xe, y)], st);
                        x += 12.0;
                    }
                }
                2 => {
                    let mut x = x0 + 1.5;
                    while x < x1 {
                        p.circle_filled(pos2(x, y), 1.4, fg);
                        x += 6.2;
                    }
                }
                _ => {
                    p.line_segment([pos2(x0, y), pos2(x0 + 10.0, y)], st);
                    p.circle_filled(pos2(x0 + 15.0, y), 1.3, fg);
                    p.line_segment([pos2(x0 + 20.0, y), pos2(x1, y)], st);
                }
            }
            if resp.on_hover_text(*tip).clicked() && !selected {
                *dash_pattern = pat.to_vec();
                changed = true;
            }
        }
    });
    changed
}

fn paint_width_profile_presets(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    lang: Language,
    profile: &mut Vec<StrokeWidthPoint>,
) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            RichText::new(lang.t("Profile:", "Perfil:"))
                .size(11.0)
                .color(tokens.text_secondary),
        );
        let presets = [
            (lang.t("Uniform", "Uniforme"), Vec::new()),
            (lang.t("Spindle", "Huso"), StrokeStyle::profile_taper_both()),
            (lang.t("Taper End", "Punta Fin"), StrokeStyle::profile_taper_end()),
            (
                lang.t("Taper Start", "Punta Inicio"),
                StrokeStyle::profile_taper_start(),
            ),
        ];
        for (idx, (tip, prof)) in presets.into_iter().enumerate() {
            let selected = *profile == prof;
            let (rect, resp) = ui.allocate_exact_size(vec2(46.0, 22.0), Sense::click());
            let p = ui.painter_at(rect);
            let bg = if resp.hovered() {
                tokens.bg_hover
            } else {
                tokens.bg_panel
            };
            let border = if selected {
                tokens.accent
            } else {
                tokens.divider_color()
            };
            p.rect_filled(rect, CornerRadius::same(4), bg);
            p.rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(if selected { 1.4 } else { 1.0 }, border),
                StrokeKind::Inside,
            );
            let cy = rect.center().y;
            let x0 = rect.left() + 5.0;
            let x1 = rect.right() - 5.0;
            let xm = (x0 + x1) * 0.5;
            let h = 4.2;
            let fg = if selected {
                tokens.accent
            } else {
                tokens.text_primary
            };
            let poly = match idx {
                0 => vec![
                    pos2(x0, cy - 2.6),
                    pos2(x1, cy - 2.6),
                    pos2(x1, cy + 2.6),
                    pos2(x0, cy + 2.6),
                ],
                1 => vec![
                    pos2(x0, cy),
                    pos2(xm, cy - h),
                    pos2(x1, cy),
                    pos2(xm, cy + h),
                ],
                2 => vec![
                    pos2(x0, cy - h),
                    pos2(x1, cy),
                    pos2(x0, cy + h),
                ],
                _ => vec![
                    pos2(x0, cy),
                    pos2(x1, cy - h),
                    pos2(x1, cy + h),
                ],
            };
            p.add(egui::Shape::convex_polygon(poly, fg, Stroke::NONE));
            if resp.on_hover_text(tip).clicked() && !selected {
                *profile = prof;
                changed = true;
            }
        }
    });
    changed
}
